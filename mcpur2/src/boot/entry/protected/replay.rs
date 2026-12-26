//! Batch execution of already linked, reference-admitted FP07 fixtures.
//! This has no supervisor, migration or OS admission path.
use super::*;

const BANK: usize = Fabric::MAX_IMAGE;
const LR: usize = 14;
const LIMIT: usize = 16;

struct Local {
    off: usize,
    len: usize,
    spill: bool,
}

struct Argument {
    lane: usize,
    width: usize,
    ptr: bool,
    max: u64,
}

struct Layout {
    start: usize,
    end: usize,
    size: usize,
    locals: Vec<Local>,
    args: Vec<Argument>,
}

fn read(r: &mut &[u8]) -> Option<usize> {
    usize::try_from(u64::from_le_bytes(r.split_off(..8)?.try_into().ok()?)).ok()
}

// TC144 v1, direct register-only calls. Read the linked entry's ANKATY1
// signature, leaving general structural type checking to the linker.
fn signatures(mut r: &[u8], layouts: &mut [Layout], size: usize) -> Option<()> {
    let total = r.len();
    if read(&mut r)? != 144 || read(&mut r)? != 1 || read(&mut r)? != total {
        return None;
    }
    let modules = read(&mut r)?;
    let mut frames = layouts.iter_mut();
    let mut base = 0usize;
    for _ in 0..modules {
        if read(&mut r)? != base {
            return None;
        }
        let end = base.checked_add(read(&mut r)?)?;
        let count = read(&mut r)?;
        let sites = read(&mut r)?;
        let bytes = read(&mut r)?;
        let mut entries = r.split_off(..count.checked_mul(16)?)?;
        for _ in 0..sites {
            r.split_off(..112)?;
            let n = read(&mut r)?;
            if n > 8 {
                return None;
            }
            r.split_off(..8 + 96 * n)?;
        }
        let types = r.split_off(..bytes)?;
        let mut hdr = types.strip_prefix(b"ANKATY1\0")?;
        if read(&mut hdr)? != 6 || read(&mut hdr)? != bytes {
            return None;
        }
        read(&mut hdr)?;
        let n = read(&mut hdr)?;
        let funcs = types.get(bytes.checked_sub(n.checked_mul(944)?)?..)?;
        for _ in 0..count {
            let f = frames.next()?;
            if base.checked_add(read(&mut entries)?)? != f.start || f.end > end {
                return None;
            }
            let id = read(&mut entries)?;
            if id >= n {
                return None;
            }
            let mut fun = &funcs[id * 944 + 72..];
            let argc = read(&mut fun)?;
            if argc > 8 {
                return None;
            }
            fun.split_off(..96)?;
            let mut lane = 0usize;
            for _ in 0..argc {
                let mut arg = fun.split_off(..96)?;
                let kind = read(&mut arg)?;
                let ptr = read(&mut arg)? != 0;
                if ptr {
                    lane = lane.next_multiple_of(2);
                }
                let width = if ptr || kind == 19 { 2 } else { 1 };
                let max = match kind {
                    16 => u16::MAX as u64,
                    17 => u32::MAX as u64,
                    _ => u64::MAX,
                };
                f.args.push(Argument {
                    lane,
                    width,
                    ptr,
                    max,
                });
                lane += width;
                if lane > 8 {
                    return None;
                }
            }
        }
        base = end;
    }
    (r.is_empty() && (modules == 0 || (frames.next().is_none() && base == size))).then_some(())
}

pub struct Replay {
    code: Fabric,
    layouts: Vec<Layout>,
}

struct Call {
    index: usize,
    scope: usize,
    base: usize,
    lr: u64,
    fp: u64,
    args: [u64; 8],
    tags: [Option<Pointer>; 6],
}

fn locate<'a>(
    frames: &[Call],
    layouts: &'a [Layout],
    p: Pointer,
) -> Result<(&'a Local, usize), Failure> {
    let f = frames
        .iter()
        .rev()
        .find(|a| a.scope == p.local / 256)
        .ok_or(Failure::Authority)?;
    let x = layouts[f.index]
        .locals
        .get(p.local % 256)
        .ok_or(Failure::Authority)?;
    if p.position > x.len {
        return Err(Failure::Authority);
    }
    Ok((x, f.base + x.off + p.position))
}

impl Replay {
    pub fn load(bytes: &[u8], size: usize) -> Option<Self> {
        if size == 0 || size % 4 != 0 || size > 32768 || bytes.len() > 65536 {
            return None;
        }
        let mut r = bytes.get(size.next_multiple_of(8)..)?;
        if read(&mut r)? != 1345400887 || read(&mut r)? != 7 || read(&mut r)? != size {
            return None;
        }
        let count = read(&mut r)?;
        if count > LIMIT {
            return None;
        }
        let mut layouts = Vec::new();
        let mut pc = 0;
        for index in 0..count {
            let start = read(&mut r)?;
            let end = read(&mut r)?;
            let len = read(&mut r)?;
            let n = read(&mut r)?;
            if start != pc
                || end > size
                || end < start + 8
                || end % 4 != 0
                || len > BANK
                || len % 16 != 0
                || n > 256
                || bytes[start..start + 4] != (0xb0000000 | index as u32).to_le_bytes()
            {
                return None;
            }
            pc = end;
            let mut locals = Vec::new();
            let mut used = [false; BANK];
            for _ in 0..n {
                let off = read(&mut r)?;
                let width = read(&mut r)?;
                let align = read(&mut r)?;
                let flags = read(&mut r)?;
                if off > len
                    // Also admit aligned 32-byte scalar result buffers.
                    || !((1..=16).contains(&width) || (width == 32 && align == 16 && flags == 1))
                    || off + width > len
                    || !align.is_power_of_two()
                    || align > 16
                    || off % align != 0
                    || (flags != 1 && !(flags == 3 && width == 16 && align == 16))
                    || used[off..off + width].contains(&true)
                {
                    return None;
                }
                used[off..off + width].fill(true);
                locals.push(Local {
                    off,
                    len: width,
                    spill: flags == 3,
                });
            }
            layouts.push(Layout {
                start,
                end,
                size: len,
                locals,
                args: vec![],
            });
        }
        if pc != size || r.split_off(..24)? != [0; 24] {
            return None;
        }
        signatures(r, &mut layouts, size)?;
        // A private fixed execution window above the ordinary stack banks.
        // Never exposed to a controller or relocated into a 4 KiB slot.
        let mut code = Fabric::new(4, true);
        code.origin = 0x10000;
        code.images = std::array::from_fn(|_| crate::Image::clean(size));
        code.images[0].store(0..size, &bytes[..size]);
        Some(Self { code, layouts })
    }

    pub fn run(&mut self, inputs: [u64; 10]) -> Result<[u64; 6], Failure> {
        let mut c = Cpu::new(0, self.code.generation());
        let mut stack = user_stack(0);
        stack.images[0] = crate::Image::clean(BANK);
        c.registers[..10].copy_from_slice(&inputs);
        c.registers[SP] = 0x2000;
        c.frame = Some(Frame {
            owner: 1,
            generation: stack.generation(),
            parent_fp: 0,
            kinds: [None; 6],
            spill: [None; 2],
        });
        let mut frames: Vec<Call> = vec![];
        let mut entering = Some(0usize);
        let mut leaving = false;
        let mut spills = [None; 256];
        let mut path = 0u64;
        for steps in 1..=1_000_000u64 {
            let mut step = c.fetch(&mut self.code).map_err(Failure::Fetch)?;
            let w = step.word;
            let op = w >> 26;
            let d = ((w >> 22) & 15) as usize;
            let s = ((w >> 18) & 15) as usize;
            let t = ((w >> 14) & 15) as usize;
            let k = (w & 0x3ffff) as usize;
            let pc = c.pc as usize;
            path = path.rotate_left(7) ^ c.pc;
            if let Some(index) = entering.take() {
                let l = &self.layouts[index];
                if pc != l.start
                    || w != 0xb0000000 | index as u32
                    || frames.len() >= LIMIT
                    || c.registers[SP] < (BANK + l.size) as u64
                {
                    return Err(Failure::Stack);
                }
                for arg in &l.args {
                    if arg.ptr {
                        let p = c.frame.as_ref().unwrap().get(&c, arg.lane)?;
                        locate(&frames, &self.layouts, p)?;
                    } else if c.registers[arg.lane] > arg.max
                        || (arg.lane..arg.lane + arg.width).any(|r| c.tagged(r))
                    {
                        return Err(Failure::Authority);
                    }
                }
                c.registers[SP] -= l.size as u64;
                frames.push(Call {
                    index,
                    scope: steps as usize,
                    base: c.registers[SP] as usize - BANK,
                    lr: c.registers[LR],
                    fp: c.registers[FP],
                    args: c.registers[..8].try_into().unwrap(),
                    tags: c.frame.as_ref().unwrap().kinds,
                });
                c.registers[FP] = c.registers[SP];
                c.pc += 4;
                continue;
            }
            let a = frames.last().ok_or(Failure::Authority)?;
            let l = &self.layouts[a.index];
            if leaving {
                if op != 56 {
                    return Err(Failure::Destination);
                }
                common::execute(&mut c, &self.code, &mut step)?;
                leaving = false;
                continue;
            }
            if !(l.start..l.end).contains(&pc) || (op < 48 && d > 12) {
                return Err(Failure::Destination);
            }
            match op {
                45 if s == 0 && k < l.locals.len() => c.install(
                    d,
                    Pointer {
                        local: a.scope * 256 + k,
                        position: 0,
                    },
                )?,
                51 if s == 0 && d <= 10 => {
                    let &Argument {
                        lane,
                        width: n,
                        ptr,
                        ..
                    } = l.args.get(k).ok_or(Failure::Authority)?;
                    if ptr {
                        let p = a.tags[lane / 2].ok_or(Failure::Authority)?;
                        locate(&frames, &self.layouts, p)?;
                        c.install(d, p)?;
                    } else {
                        for i in 0..n {
                            c.clear_kind(d + i);
                            c.registers[d + i] = a.args[lane + i];
                        }
                    }
                }
                39..=43 => {
                    let frame = c.frame.as_ref().unwrap();
                    let mut p = frame.get(&c, s)?;
                    let (x, off) = locate(&frames, &self.layouts, p)?;
                    match op {
                        39 if !c.tagged(t) && w & 0x3fff == 0 => {
                            p.position = p
                                .position
                                .checked_add_signed(c.registers[t] as isize)
                                .filter(|&v| v <= x.len)
                                .ok_or(Failure::Authority)?;
                            c.install(d, p)?;
                        }
                        40 | 41 if x.spill && p.position == 0 && k == 0 => {
                            if op == 41 {
                                let q = frame.get(&c, d)?;
                                locate(&frames, &self.layouts, q)?;
                                let mut bytes = [0; 16];
                                bytes[..8].copy_from_slice(&c.registers[d].to_le_bytes());
                                bytes[8..].copy_from_slice(&c.registers[d + 1].to_le_bytes());
                                transfer(&mut stack, off, 16, Some(&bytes))?;
                                spills[off / 16] = Some(q);
                            } else {
                                let q = spills[off / 16].ok_or(Failure::Authority)?;
                                locate(&frames, &self.layouts, q)?;
                                let bytes = transfer(&mut stack, off, 16, None)?;
                                let pair = q.words(frame.generation);
                                if bytes[..8] != pair[0].to_le_bytes()
                                    || bytes[8..] != pair[1].to_le_bytes()
                                {
                                    return Err(Failure::Authority);
                                }
                                c.install(d, q)?;
                            }
                        }
                        42 | 43 if !x.spill && k < 4 => {
                            let n = 1 << k;
                            if p.position + n > x.len || off % n != 0 || (op == 43 && c.tagged(d)) {
                                return Err(Failure::Authority);
                            }
                            if op == 43 {
                                transfer(
                                    &mut stack,
                                    off,
                                    n,
                                    Some(&c.registers[d].to_le_bytes()[..n]),
                                )?;
                            } else {
                                if !stack.images[0].initialized[off..off + n].iter().all(|b| *b) {
                                    return Err(Failure::Authority);
                                }
                                let mut bytes = [0; 8];
                                bytes[..n].copy_from_slice(&transfer(&mut stack, off, n, None)?);
                                c.clear_kind(d);
                                c.registers[d] = u64::from_le_bytes(bytes);
                            }
                        }
                        _ => return Err(Failure::Authority),
                    }
                }
                46 if w == 0xb8000000 && pc + 4 < l.end => {
                    if self.code.images[0].data[pc + 4..pc + 8] != 0xe0000000u32.to_le_bytes() {
                        return Err(Failure::Destination);
                    }
                    let span = a.base..a.base + l.size;
                    stack.images[0].data[span.clone()].fill(0);
                    stack.images[0].initialized[span].fill(false);
                    spills[a.base / 16..(a.base + l.size) / 16].fill(None);
                    for kind in &mut c.frame.as_mut().unwrap().kinds {
                        if kind.is_some_and(|p| p.local / 256 == a.scope) {
                            *kind = None;
                        }
                    }
                    c.registers[FP] = a.fp;
                    c.registers[LR] = a.lr;
                    c.registers[SP] += l.size as u64;
                    frames.pop();
                    if frames.is_empty() {
                        if !c.returns.is_empty() || c.registers[FP..] != [0, 0, 0x2000] {
                            return Err(Failure::Authority);
                        }
                        return Ok([
                            c.pc + 4,
                            steps,
                            path,
                            c.registers[0],
                            c.registers[1],
                            c.registers[2],
                        ]);
                    }
                    leaving = true;
                }
                48 | 50 => {
                    common::execute(&mut c, &self.code, &mut step)?;
                    if op == 50 {
                        entering = Some(
                            self.layouts
                                .iter()
                                .position(|l| l.start as u64 == c.pc)
                                .ok_or(Failure::Destination)?,
                        );
                    }
                    continue;
                }
                1..=11 | 14 | 16 | 17 | 21 | 22 => {
                    if (op != 22 && c.tagged(s))
                        || (op < 16 && (w & 0x3fff != 0 || (op != 10 && c.tagged(t))))
                    {
                        return Err(Failure::Authority);
                    }
                    if !matches!(op, 9 | 21) {
                        c.clear_kind(d);
                    }
                    if matches!(op, 5 | 8 | 14) {
                        let (x, y) = (c.registers[s], c.registers[t]);
                        let v = match op {
                            5 => x ^ y,
                            8 => ((x as i64) >> (y & 63)) as u64,
                            _ => x.checked_div(y).ok_or(Failure::Overflow)?,
                        };
                        if op != 14 {
                            c.flags = Flags {
                                n: v >> 63 != 0,
                                z: v == 0,
                                ..Flags::default()
                            };
                        }
                        c.registers[d] = v;
                    } else {
                        common::execute(&mut c, &self.code, &mut step)?;
                        continue;
                    }
                }
                _ => return Err(Failure::Handler(w)),
            }
            c.pc += 4;
        }
        Err(Failure::Exhausted)
    }
}

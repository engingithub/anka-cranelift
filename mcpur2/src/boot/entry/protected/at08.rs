//! Isolated PAT1 differential board. Only the fixed AT08 register forms
//! are admitted. No general guest mapping or new boot authority.
use super::*;
const BASE: usize = Fabric::MAX_IMAGE - 64;
const CELL: usize = BASE / 16;
const ROOT: usize = CELL + 1;
const NULL: u64 = u64::MAX;
const ADDRESS: u64 = 0x8000 + BASE as u64 + 16;

#[derive(Clone, Copy)]
struct Op {
    kind: u32,
    width: usize,
}
impl Op {
    fn decode(w: u32) -> Result<Self, &'static str> {
        let typed = w & (1 << 18) != 0;
        let sub = w & 63;
        let kind = if typed { sub } else { sub >> 2 };
        let width = if typed { 16 } else { 1usize << (sub & 3) };
        let cas = matches!(kind, 3 | 4);
        let rd = if kind == 1 { 15 } else { 4 };
        let src = if kind == 0 { 15 } else { 6 };
        let extra = if cas || typed && matches!(kind, 5 | 6) {
            8
        } else {
            15
        };
        let flag = if cas { 12 } else { 15 };
        let expected = (54 << 26)
            | (rd << 22)
            | ((typed as u32) << 18)
            | (src << 14)
            | (extra << 10)
            | (flag << 6)
            | sub;
        if w != expected || kind >= if typed { 10 } else { 15 } {
            return Err("encoding");
        }
        Ok(Self { kind, width })
    }
    fn store(self) -> u32 {
        let selector = if self.width == 16 {
            (1 << 18) | 1
        } else {
            4 + self.width.trailing_zeros()
        };
        (54 << 26) | (15 << 22) | (6 << 14) | (15 << 10) | (15 << 6) | selector
    }
    fn mask(self) -> u64 {
        u64::MAX >> (64 - 8 * self.width.min(8))
    }
    fn compute(self, old: u64, y: u64, x: u64) -> Result<u64, &'static str> {
        let k = self.kind;
        if self.width == 16 {
            if k < 5 {
                return Ok(y);
            }
            if old == NULL {
                return Err("ArithmeticOperandKind");
            }
            let pos = match k {
                5 | 6 => y.checked_mul(x).filter(|_| x != 0).and_then(|d| {
                    if k == 5 {
                        old.checked_add(d)
                    } else {
                        old.checked_sub(d)
                    }
                }),
                _ => {
                    let a = ADDRESS + old;
                    (match k {
                        7 => a & y,
                        8 => a | y,
                        _ => a ^ y,
                    })
                    .checked_sub(ADDRESS)
                }
            };
            return pos.filter(|v| *v <= 32).ok_or("InvalidSpan");
        }
        let sign = 1u64 << (8 * self.width - 1);
        let n = match k {
            0..=4 => y,
            5 => old.wrapping_add(y),
            6 => old.wrapping_sub(y),
            7 => old & y,
            8 => old | y,
            9 => old ^ y,
            10 => !(old & y),
            11 => ((old ^ sign).min(y ^ sign)) ^ sign,
            12 => ((old ^ sign).max(y ^ sign)) ^ sign,
            13 => old.min(y),
            14 => old.max(y),
            _ => unreachable!(),
        };
        Ok(n & self.mask())
    }
}
fn reference(v: u64) -> Option<Pointer> {
    if v == NULL {
        return None;
    }
    assert!(v <= 32);
    Some(Pointer {
        local: ROOT,
        position: v as usize,
    })
}
fn install(c: &mut Cpu, r: usize, v: u64) {
    if let Some(p) = reference(v) {
        c.install(r, p).unwrap()
    } else {
        c.clear_kind(r);
        c.registers[r..r + 2].fill(0)
    }
}
fn capture(c: &Cpu, r: usize) -> u64 {
    if !c.tagged(r) {
        assert_eq!(c.registers[r..r + 2], [0, 0]);
        return NULL;
    }
    let p = c.frame.as_ref().unwrap().get(c, r).unwrap();
    assert_eq!(Some(p), reference(p.position as u64));
    p.position as u64
}
struct Board {
    cpu: Cpu,
    code: Fabric,
    stack: Fabric,
    width: usize,
    grant: u8,
    rank: u64,
    writer: u64,
    writes: u64,
}
impl Board {
    fn read(&mut self) -> u64 {
        let bytes = transfer(&mut self.stack, BASE, self.width, None).unwrap();
        if self.width == 16 {
            let p = self.cpu.frame.as_ref().unwrap().spill[0];
            let words = p.map_or([0, 0], |p| p.words(self.stack.generation()));
            assert_eq!(bytes, words.map(u64::to_le_bytes).concat());
            let value = p.map_or(NULL, |p| p.position as u64);
            assert_eq!(p, reference(value));
            value
        } else {
            assert!(self.cpu.frame.as_ref().unwrap().spill[0].is_none());
            let mut v = [0; 8];
            v[..self.width].copy_from_slice(&bytes);
            u64::from_le_bytes(v)
        }
    }
    // Exclusive board borrow spans both Fabric transfers and the tag update.
    fn write(&mut self, value: u64) {
        let tag = if self.width == 16 {
            reference(value)
        } else {
            None
        };
        let bytes = if self.width == 16 {
            tag.map_or([0, 0], |p| p.words(self.stack.generation()))
                .map(u64::to_le_bytes)
                .concat()
        } else {
            value.to_le_bytes()[..self.width].to_vec()
        };
        transfer(&mut self.stack, BASE, self.width, Some(&bytes)).unwrap();
        self.cpu.frame.as_mut().unwrap().spill[0] = tag;
        self.writer = self.rank + 1;
        self.writes += 1;
    }
    fn step(&mut self) -> Result<(), &'static str> {
        let op = Op::decode(self.cpu.fetch(&mut self.code).unwrap().word)?;
        let k = op.kind;
        let typed = op.width == 16;
        let cas = matches!(k, 3 | 4);
        let need = match k {
            0 => 9,
            1 => 10,
            _ => 11,
        };
        let f = self.cpu.frame.as_ref().ok_or("frame")?;
        if self.width != op.width
            || self.grant & need != need
            || f.owner != 1
            || f.generation != self.stack.generation()
            || f.get(&self.cpu, 0)
                != Ok(Pointer {
                    local: CELL,
                    position: 0,
                })
        {
            return Err("authority");
        }
        let y = if k == 0 {
            0
        } else if typed && k < 5 {
            capture(&self.cpu, 6)
        } else {
            assert!(!self.cpu.tagged(6));
            self.cpu.registers[6] & op.mask()
        };
        let x = if typed && cas {
            capture(&self.cpu, 8)
        } else {
            assert!(!self.cpu.tagged(8));
            self.cpu.registers[8] & op.mask()
        };
        let old = if k == 1 { 0 } else { self.read() };
        let hit = old == x;
        if k != 0 && (!cas || hit) {
            self.write(op.compute(old, y, x)?)
        }
        if k != 1 {
            if typed {
                install(&mut self.cpu, 4, old)
            } else {
                self.cpu.clear_kind(4);
                self.cpu.registers[4] = old
            }
        }
        if cas {
            self.cpu.registers[12] = hit as u64
        }
        self.rank += 1;
        self.cpu.pc += 4;
        Ok(())
    }
}
pub fn run(word: u32, initial: u64, y: u64, x: u64) -> Result<String, &'static str> {
    let op = Op::decode(word)?;
    let typed = op.width == 16;
    let cas = matches!(op.kind, 3 | 4);
    if typed
        && [
            initial,
            if op.kind < 5 { y } else { 0 },
            if cas { x } else { 0 },
        ]
        .iter()
        .any(|&v| v != NULL && v > 32)
    {
        return Err("referent");
    }
    let code = Fabric::sealed_code(&[op.store(), word].map(u32::to_le_bytes).concat()).unwrap();
    let mut stack = user_stack(0);
    stack.origin = 0x8000;
    stack.images[0].initialized[BASE..].fill(false);
    let mut cpu = Cpu::new(0, code.generation());
    cpu.registers[FP] = 0x8000 + BASE as u64;
    cpu.registers[SP] = cpu.registers[FP];
    cpu.frame = Some(Frame {
        owner: 1,
        generation: stack.generation(),
        parent_fp: 0,
        kinds: [None; 6],
        spill: [None; 2],
    });
    cpu.install(
        0,
        Pointer {
            local: CELL,
            position: 0,
        },
    )
    .unwrap();
    install(&mut cpu, 2, 0);
    if typed {
        install(&mut cpu, 6, initial)
    } else {
        cpu.registers[6] = initial
    }
    let mut b = Board {
        cpu,
        code,
        stack,
        width: op.width,
        grant: 11,
        rank: 0,
        writer: 0,
        writes: 0,
    };
    b.step()?;
    if typed && op.kind < 5 {
        install(&mut b.cpu, 6, y)
    } else {
        b.cpu.clear_kind(6);
        b.cpu.registers[6] = y
    }
    if typed && cas {
        install(&mut b.cpu, 8, x)
    } else {
        b.cpu.registers[8] = x
    }
    b.cpu.registers[12] = 9;
    let before = (
        b.cpu.clone(),
        b.stack.images()[0].clone(),
        b.rank,
        b.writer,
        b.writes,
    );
    let result = b.step();
    let show = |v: u64| {
        if typed && v == NULL {
            "null".to_owned()
        } else {
            v.to_string()
        }
    };
    let mut old = "-".to_owned();
    let mut flag = old.clone();
    let status = match result {
        Ok(()) => {
            assert_eq!(b.cpu.pc, 8);
            if op.kind == 1 {
                assert_eq!(before.0.registers, b.cpu.registers);
                assert_eq!(
                    before.0.frame.unwrap().kinds,
                    b.cpu.frame.as_ref().unwrap().kinds
                );
            } else {
                old = show(if typed {
                    capture(&b.cpu, 4)
                } else {
                    assert!(!b.cpu.tagged(4));
                    b.cpu.registers[4]
                })
            }
            if cas {
                flag = b.cpu.registers[12].to_string()
            } else {
                assert_eq!(b.cpu.registers[12], 9)
            }
            "ok"
        }
        Err(e) => {
            assert_eq!(
                before,
                (
                    b.cpu.clone(),
                    b.stack.images()[0].clone(),
                    b.rank,
                    b.writer,
                    b.writes
                )
            );
            e
        }
    };
    assert_eq!(
        &b.stack.images()[0].data[BASE + op.width..],
        &before.1.data[BASE + op.width..]
    );
    Ok(format!(
        "{status}\t{old}\t{flag}\t{}\t{}\t{}\t{}",
        show(b.read()),
        b.rank,
        b.writer,
        b.writes
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limited_to_fixture() {
        let w = 0xd903ffc0u32;
        let mut code = Fabric::sealed_code(&w.to_le_bytes()).unwrap();
        let mut cpu = Cpu::new(0, code.generation());
        assert_eq!(cpu.run(&mut code, 1).stop, Stop::UnsupportedInstruction(w));
        for bad in [w ^ (1 << 19), w | 63, w ^ (1 << 22), w ^ 64, 0] {
            assert_eq!(run(bad, 0, 0, 0), Err("encoding"));
        }
        assert_eq!(run(0xd907ffc0, 33, 0, 0), Err("referent"));
    }

    #[test]
    fn typed_terminal_effects() {
        assert_eq!(
            run(0xd905a303, NULL, 8, NULL).unwrap(),
            "ok\tnull\t1\t8\t2\t2\t2"
        );
        assert_eq!(
            run(0xd905a303, 32, 8, NULL).unwrap(),
            "ok\t32\t0\t32\t2\t1\t1"
        );
        assert_eq!(
            run(0xd905a3c5, 16, 3, 8).unwrap(),
            "InvalidSpan\t-\t-\t16\t1\t1\t1"
        );
    }
}

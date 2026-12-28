//! Flt2dec builds a prefix of caller-owned Parts. The table contains
//! one protected pointer per element. A cell holds the rustc discriminant
//! and active scalar fields, plus a tagged byte pointer at offset 32 for
//! Copy. Never read inactive bytes or export a pointer into a local frame.
use super::super::{Data, PartOp};
use super::*;
use PartOp::*;

fn branch(a: &mut Asm64) -> i32 {
    let at = a.here();
    a.bcc(Cond::Al, 0);
    at
}
fn bind(a: &mut Asm64, site: i32, cond: Cond) -> Result<(), String> {
    let here = a.here();
    patch(a, site, cond, here)
}
fn read(a: &mut Asm64, base: u8, off: i32, r: u8, width: u64) {
    a.movi(12, off);
    a.padd(10, base, 12);
    a.pread(r, 10, width);
}
fn write(a: &mut Asm64, base: u8, off: i32, r: u8, width: u64) {
    a.movi(12, off);
    a.padd(10, base, 12);
    a.pwrite(r, 10, width);
}

fn table(a: &mut Asm64, index: u32, min: i32) {
    a.parg(0, index);
    a.parg(2, index + 1);
    alu::constant(a, 12, i64::MAX / 24);
    a.cmp(2, 12);
    guard_view(a, Cond::Ule);
    a.cmpi(2, min);
    guard_view(a, Cond::Uge);
    check_span(a, 0, 16);
}

fn slice(a: &mut Asm64, op: PartOp) -> Result<(), String> {
    table(
        a,
        match op {
            Range => 2,
            RangeTo => 1,
            _ => 0,
        },
        0,
    );
    if op == Assume {
        // The constructor deliberately leaves the payload untouched.
        // Verify the complete requested prefix, including Copy bounds.
        a.movi(4, 0);
        let again = a.here();
        a.cmp(4, 2);
        let end = branch(a);
        a.movi(12, 16);
        a.mul(12, 4, 12);
        a.padd(6, 0, 12);
        a.pload(6, 6, 0);
        a.pread(8, 6, 2);
        a.cmpi(8, 2);
        guard_view(a, Cond::Ule);
        let scalar = branch(a);
        read(a, 6, 16, 8, 8);
        a.pload(6, 6, 32);
        a.cmpi(8, 0);
        guard_view(a, Cond::Ge);
        a.padd(10, 6, 8);
        bind(a, scalar, Cond::Ne)?;
        a.addi(4, 4, 1);
        a.bcc(Cond::Al, again - a.here());
        bind(a, end, Cond::Eq)?;
        return Ok(());
    }
    match op {
        Prefix | RangeTo => {
            a.parg(4, if op == Prefix { 2 } else { 0 });
            a.cmp(4, 2);
            guard_view(a, Cond::Ule);
            a.mov(2, 4);
        }
        Range | Offset => {
            let index = if op == Range { 0 } else { 2 };
            a.parg(4, index);
            a.parg(6, index + 1);
            if op == Range {
                a.cmp(6, 4);
                guard_view(a, Cond::Uge);
                a.sub(6, 6, 4);
            }
            a.cmp(4, 2);
            guard_view(a, Cond::Ule);
            a.sub(2, 2, 4);
            a.cmp(6, 2);
            guard_view(a, Cond::Ule);
            a.movi(12, 16);
            a.mul(12, 4, 12);
            a.padd(0, 0, 12);
            a.mov(2, 6);
        }
        _ => unreachable!(),
    }
    Ok(())
}

// Read the source before publishing its discriminant. R0 is the
// indirect result and R2 the input, both protected.
fn new_part(a: &mut Asm64) -> Result<(), String> {
    a.pread(4, 2, 2);
    a.cmpi(4, 2);
    guard_view(a, Cond::Ule);
    let copy = branch(a);
    a.cmpi(4, 1);
    let num = branch(a);
    read(a, 2, 8, 6, 8);
    write(a, 0, 8, 6, 8);
    let zero_done = branch(a);
    bind(a, num, Cond::Eq)?;
    read(a, 2, 2, 6, 2);
    write(a, 0, 2, 6, 2);
    let num_done = branch(a);
    bind(a, copy, Cond::Eq)?;
    a.pload(6, 2, 32);
    read(a, 2, 16, 8, 8);
    a.cmpi(8, 0);
    guard_view(a, Cond::Ge);
    a.padd(10, 6, 8);
    a.pstore(6, 0, 32);
    write(a, 0, 16, 8, 8);
    bind(a, zero_done, Cond::Al)?;
    bind(a, num_done, Cond::Al)?;
    a.pwrite(4, 0, 2);
    Ok(())
}

#[derive(Default)]
struct Program<'a> {
    storage: Vec<usize>,
    sites: Vec<(u64, u32)>,
    calls: Vec<(&'a str, u64)>,
    packets: BTreeMap<u64, u32>,
    signatures: BTreeMap<&'a str, (Vec<u64>, u64)>,
}
impl<'a> Program<'a> {
    fn slot(&mut self, size: usize) -> u32 {
        self.storage.push(size);
        self.storage.len() as u32 + 1
    }
    fn call(
        &mut self,
        a: &mut Asm64,
        data: &Data,
        imports: &'a Imports,
        key: &str,
        packet: Option<u32>,
    ) -> Result<(), String> {
        let id = data
            .part_calls
            .get(key)
            .ok_or_else(|| format!("missing part helper {key}"))?;
        let (symbol, params, out, hidden) = imports.get(id).ok_or("missing part import")?;
        let (tags, _, bytes) = layout(params, *hidden, indirect_result(out), out)?;
        // These instructions place each lane explicitly. Reject a changed
        // helper ABI even when its packet happens to have the same size.
        const PTR: u64 = 1001;
        let expected: (&[u64], u64) = match key {
            "decode" => (&[PTR, 1], 3),
            "determine_sign" => (&[1, PTR, 1], PTR),
            "estimate_max_buf_len" => (&[1], 1),
            "call_mut" if params.len() == 4 => (&[PTR, PTR, PTR, PTR, 1, 1], 3),
            "call_mut" => (&[PTR, PTR, PTR, PTR, 1], 3),
            "digits_to_dec_str" => (&[PTR, 1, 1, 1, PTR, 1], PTR),
            "digits_to_exp_str" => (&[PTR, 1, 1, 1, 1, PTR, 1], PTR),
            "to_exact_fixed_str" | "to_shortest_str" => (&[PTR, 1, 1, 1, PTR, 1, PTR, 1], 3),
            "to_exact_exp_str" => (&[PTR, 1, 1, 1, 1, PTR, 1, PTR, 1], 3),
            "to_shortest_exp_str" => (&[PTR, 1, 1, 1, 1, 1, PTR, 1, PTR, 1], 3),
            "pad_formatted_parts" => (&[PTR, PTR], 1),
            _ => return Err("unsupported Part helper".into()),
        };
        if *hidden || (tags.as_slice(), out.tag()) != expected {
            return Err(format!("unexpected {key} signature"));
        }
        if let Some(slot) = packet {
            if bytes == 0 || bytes != self.storage[slot as usize - 2] {
                return Err("invalid part packet".into());
            }
            a.plocal(10, slot);
            self.packets.insert(a.here() as u64 * 4, slot);
        } else {
            if bytes != 0 {
                return Err("missing part packet".into());
            }
            a.movi(10, 0);
            a.movi(11, 0);
        }
        self.signatures.insert(symbol, (tags, out.tag()));
        self.calls.push((symbol, a.here() as u64 * 4));
        a.call(0);
        Ok(())
    }
}
pub(crate) fn emit(
    op: PartOp,
    name: &str,
    params: &[Option<Scalar>],
    ret: &Returns,
    hidden: bool,
    imports: &Imports,
    data: &Data,
) -> Result<Vec<u8>, String> {
    let mut code = Asm64::new();
    let a = &mut code;
    let mut p = Program::default();
    let (export, _, _) = layout(params, hidden, indirect_result(ret), ret)?;
    a.pframe(0);
    match op {
        Distance => {
            // Both positions are already element indices within one table.
            table(a, 0, 0);
            a.cmp(3, 2);
            guard_view(a, Cond::Ule);
            a.cmp(3, 4);
            guard_view(a, Cond::Uge);
            a.sub(0, 3, 4);
        }
        Advance | CastConst => {
            let width = match ret {
                Returns::NonNullStep(IterKind::Pointers) => 8,
                Returns::NonNullStep(IterKind::Parts) => 24,
                _ => return Err("invalid protected table step".into()),
            };
            let physical = |a: &mut Asm64, reg| {
                if width == 8 {
                    cursor_alignment(a, reg, 8);
                    alu::constant(a, 12, i64::MAX / 2);
                    a.cmp(reg, 12);
                    guard_view(a, Cond::Ule);
                    a.add(12, reg, reg);
                } else {
                    a.mov(12, reg);
                    part_offset(a);
                }
            };
            // R2 and R3 hold logical byte offsets. PADD uses physical bytes.
            a.cmpi(3, 0);
            guard_view(a, Cond::Ge);
            a.cmp(2, 3);
            guard_view(a, Cond::Ule);
            physical(a, 3);
            a.padd(8, 0, 12);
            if op == Advance {
                a.sub(8, 3, 2);
                a.movi(12, width);
                a.udiv(8, 8, 12);
                a.cmp(5, 8);
                guard_view(a, Cond::Ule);
                a.mul(12, 5, 12);
                a.add(2, 2, 12);
            }
            physical(a, 2);
            a.padd(0, 0, 12);
        }
        Uninit => {
            a.movi(4, 3);
            a.pwrite(4, 0, 2);
        }
        New => new_part(a)?,
        CloneFormatted => {
            for off in [0, 8, 16, 24] {
                read(a, 2, off, 4, 8);
                write(a, 0, off, 4, 8)
            }
            for off in [32, 48] {
                a.pload(4, 2, off);
                a.pstore(4, 0, off);
            }
        }
        Assume | Offset | Prefix | Range | RangeTo => slice(a, op)?,
        Common { exp, exact } => common(a, &mut p, data, imports, params, exp, exact)?,
        Digits { exp } => digits(a, &mut p, data, exp)?,
        Float { exp, exact } => float(a, &mut p, data, imports, exp, exact)?,
    }
    a.punframe();
    a.ret();
    let object = typed_calls(
        &a.to_bytes(),
        &Frame::with_storage(1, 1, &p.storage)?,
        name,
        &p.calls,
        &export,
        |s| &p.signatures[s].0,
        |s| {
            if s == name {
                ret.tag()
            } else {
                p.signatures[s].1
            }
        },
    )?;
    data::attach(object, data, &p.sites, Some(&p.packets), None)
}

// Keep both backing arrays alive through pad_formatted_parts.
fn common<'a>(
    a: &mut Asm64,
    p: &mut Program<'a>,
    data: &Data,
    imports: &'a Imports,
    params: &[Option<Scalar>],
    exp: bool,
    exact: bool,
) -> Result<(), String> {
    let Some(Scalar::Ref { bits, .. }) = params[1] else {
        return Err("expected float reference".into());
    };
    let output = p.slot(64);
    let scratch = p.slot(if exact { 1024 } else { 32 });
    let n = if exp { 6 } else { 4 };
    let slots = p.slot(n * 16);
    let packet = Some(p.slot(if exp && !exact { 64 } else { 48 }));
    for i in 0..n {
        a.plocal(0, p.slot(48));
        a.movi(4, 3);
        a.pwrite(4, 0, 2);
        a.plocal(2, slots);
        a.pstore(0, 2, (16 * i) as i32);
    }
    a.plocal(0, output);
    a.parg(2, 1);
    a.pread(2, 2, u64::from(bits / 8));
    a.parg(4, 2);
    a.mov(3, 4);
    let len_lane = if exp && !exact {
        a.movi(4, 0);
        a.movi(5, 0);
        a.parg(6, 3);
        a.plocal(8, scratch);
        packet_store(a, packet, 8, 8, true)?;
        10
    } else {
        a.parg(4, 3);
        extend(a, 4, 16, false);
        if exp {
            a.parg(6, 4);
            a.mov(5, 6)
        }
        a.plocal(6, scratch);
        8
    };
    a.movi(8, if exact { 1024 } else { 17 });
    packet_store(a, packet, len_lane, 8, false)?;
    a.plocal(8, slots);
    packet_store(a, packet, len_lane + 2, 8, true)?;
    a.movi(8, n as i32);
    packet_store(a, packet, len_lane + 4, 8, false)?;
    let key = match (exp, exact) {
        (false, false) => "to_shortest_str",
        (false, true) => "to_exact_fixed_str",
        (true, false) => "to_shortest_exp_str",
        (true, true) => "to_exact_exp_str",
    };
    p.call(a, data, imports, key, packet)?;
    a.parg(0, 0);
    a.plocal(2, output);
    p.call(a, data, imports, "pad_formatted_parts", None)
}

// Home 0 counts the initialized prefix. R0 holds Copy's protected
// base, R2 the length, zero count or exponent magnitude.
fn start(a: &mut Asm64) {
    a.movi(4, 0);
    store(a, Home::Scalar(0), 4);
}
fn push(a: &mut Asm64, ti: u32, tag: i32) -> Result<(), String> {
    load(a, Home::Scalar(0), 4)?;
    a.parg(6, ti + 1);
    a.cmp(4, 6);
    guard_view(a, Cond::Ult);
    a.parg(6, ti);
    a.movi(12, 16);
    a.mul(12, 4, 12);
    a.padd(6, 6, 12);
    a.pload(6, 6, 0);
    write_part(a, tag);
    a.addi(4, 4, 1);
    store(a, Home::Scalar(0), 4);
    Ok(())
}

// R6 names the destination cell. Copy takes R0:R1 and R2, Zero takes R2.
fn write_part(a: &mut Asm64, tag: i32) {
    match tag {
        0 => write(a, 6, 8, 2, 8),
        1 => write(a, 6, 2, 2, 2),
        2 => {
            a.pstore(0, 6, 32);
            write(a, 6, 16, 2, 8);
        }
        _ => unreachable!(),
    }
    a.movi(8, tag);
    a.pwrite(8, 6, 2);
}
fn text(a: &mut Asm64, p: &mut Program, data: &Data, ti: u32, s: &str) -> Result<(), String> {
    let (&id, _) = data
        .local
        .iter()
        .find(|(_, (bytes, file, _))| bytes == s.as_bytes() && file.is_none())
        .ok_or_else(|| format!("missing Part literal {s:?}"))?;
    literal(data, a, &mut p.sites, id, 0);
    a.movi(2, s.len() as i32);
    push(a, ti, 2)
}
fn either(
    a: &mut Asm64,
    p: &mut Program,
    data: &Data,
    ti: u32,
    upper: u32,
    lo: &str,
    hi: &str,
) -> Result<(), String> {
    a.parg(4, upper);
    a.cmpi(4, 0);
    let lower = branch(a);
    text(a, p, data, ti, hi)?;
    let end = branch(a);
    bind(a, lower, Cond::Eq)?;
    text(a, p, data, ti, lo)?;
    bind(a, end, Cond::Al)
}
fn exponent(a: &mut Asm64, r: u8) {
    a.parg(r, 2);
    extend(a, r, 16, true);
}
fn digits(a: &mut Asm64, p: &mut Program, data: &Data, exp: bool) -> Result<(), String> {
    let ti = if exp { 5 } else { 4 };
    table(a, ti, if exp { 6 } else { 4 });
    a.parg(0, 0);
    a.parg(2, 1);
    check_span(a, 0, 1);
    a.cmpi(2, 0);
    guard_view(a, Cond::Gt);
    a.pread(4, 0, 1);
    a.cmpi(4, 48);
    guard_view(a, Cond::Gt);
    start(a);
    if exp {
        a.movi(2, 1);
        push(a, ti, 2)?;
        a.parg(4, 1);
        a.cmpi(4, 1);
        let more = branch(a);
        a.parg(4, 3);
        a.cmpi(4, 1);
        let single = branch(a);
        bind(a, more, Cond::Gt)?;
        text(a, p, data, ti, ".")?;
        a.parg(0, 0);
        a.movi(4, 1);
        a.padd(0, 0, 4);
        a.parg(2, 1);
        a.addi(2, 2, -1);
        push(a, ti, 2)?;
        a.parg(2, 3);
        a.parg(4, 1);
        a.cmp(2, 4);
        let full = branch(a);
        a.sub(2, 2, 4);
        push(a, ti, 0)?;
        bind(a, single, Cond::Ule)?;
        bind(a, full, Cond::Ule)?;
        // Widen before subtracting one, including i16::MIN.
        exponent(a, 2);
        a.cmpi(2, 1);
        let positive = branch(a);
        either(a, p, data, ti, 4, "e-", "E-")?;
        exponent(a, 4);
        a.movi(2, 1);
        a.sub(2, 2, 4);
        let end = branch(a);
        bind(a, positive, Cond::Ge)?;
        either(a, p, data, ti, 4, "e", "E")?;
        exponent(a, 2);
        a.addi(2, 2, -1);
        bind(a, end, Cond::Al)?;
        push(a, ti, 1)?;
    } else {
        exponent(a, 4);
        a.cmpi(4, 0);
        let positive = branch(a);
        text(a, p, data, ti, "0.")?;
        exponent(a, 4);
        a.movi(2, 0);
        a.sub(2, 2, 4);
        push(a, ti, 0)?;
        a.parg(0, 0);
        a.parg(2, 1);
        push(a, ti, 2)?;
        a.parg(4, 1);
        exponent(a, 6);
        a.sub(4, 4, 6);
        let pad = branch(a);
        bind(a, positive, Cond::Gt)?;
        a.cmp(4, 2);
        let whole = branch(a);
        a.mov(2, 4);
        push(a, ti, 2)?;
        text(a, p, data, ti, ".")?;
        exponent(a, 4);
        a.parg(0, 0);
        a.padd(0, 0, 4);
        a.parg(2, 1);
        a.sub(2, 2, 4);
        push(a, ti, 2)?;
        a.mov(4, 2);
        bind(a, pad, Cond::Al)?;
        a.parg(2, 3);
        a.cmp(2, 4);
        let full = branch(a);
        a.sub(2, 2, 4);
        push(a, ti, 0)?;
        let done = branch(a);
        bind(a, whole, Cond::Uge)?;
        push(a, ti, 2)?;
        exponent(a, 4);
        a.sub(2, 4, 2);
        push(a, ti, 0)?;
        a.parg(2, 3);
        a.cmpi(2, 0);
        let integer = branch(a);
        text(a, p, data, ti, ".")?;
        a.parg(2, 3);
        push(a, ti, 0)?;
        bind(a, integer, Cond::Eq)?;
        bind(a, done, Cond::Al)?;
        bind(a, full, Cond::Ule)?;
    }
    a.parg(0, ti);
    load(a, Home::Scalar(0), 2)
}

// Return branches to exponential notation when R6 (visible exponent)
// is outside the half-open decimal interval.
fn bounds(a: &mut Asm64) -> [i32; 2] {
    a.parg(4, 3);
    extend(a, 4, 16, true);
    a.cmp(4, 6);
    let low = branch(a);
    a.parg(4, 4);
    extend(a, 4, 16, true);
    a.cmp(6, 4);
    [low, branch(a)]
}
fn outside(a: &mut Asm64, [low, high]: [i32; 2]) -> Result<(), String> {
    bind(a, low, Cond::Gt)?;
    bind(a, high, Cond::Ge)
}
fn limit(a: &mut Asm64, exp: bool) -> Result<(), String> {
    alu::constant(a, 8, 32768);
    if !exp {
        a.parg(4, 3);
        a.cmp(4, 8);
        let max = branch(a);
        a.mov(8, 4);
        bind(a, max, Cond::Uge)?;
    }
    a.movi(4, 0);
    a.sub(8, 4, 8);
    Ok(())
}

fn float<'a>(
    a: &mut Asm64,
    p: &mut Program<'a>,
    data: &Data,
    imports: &'a Imports,
    exp: bool,
    exact: bool,
) -> Result<(), String> {
    let bi = if !exp {
        4
    } else if exact {
        5
    } else {
        6
    };
    let ti = bi + 2;
    table(a, ti, if exp { 6 } else { 4 });
    a.parg(0, bi);
    a.parg(2, bi + 1);
    check_span(a, 0, 1);
    if !exact {
        a.cmpi(2, 17);
        guard_view(a, Cond::Uge)
    }
    if exp {
        a.parg(4, 3);
        if exact {
            a.cmpi(4, 0);
            guard_view(a, Cond::Ne)
        } else {
            extend(a, 4, 16, true);
            a.parg(6, 4);
            extend(a, 6, 16, true);
            a.cmp(4, 6);
            guard_view(a, Cond::Le)
        }
    }
    let decoded = p.slot(48);
    a.plocal(0, decoded);
    a.parg(2, 1);
    p.call(a, data, imports, "decode", None)?;
    a.parg(0, 2);
    a.plocal(2, decoded);
    a.pread(4, 2, 1);
    a.movi(12, 8);
    a.padd(2, 2, 12);
    p.call(a, data, imports, "determine_sign", None)?;
    a.parg(6, 0);
    a.pstore(0, 6, 32);
    write(a, 6, 0, 2, 8);
    write(a, 6, 8, 2, 8);
    start(a);
    // FullDecoded uses the bool niche in Decoded at offset 26.
    a.plocal(6, decoded);
    read(a, 6, 34, 4, 1);
    a.cmpi(4, 4);
    guard_view(a, Cond::Ule);
    let zero = branch(a);
    a.cmpi(4, 2);
    let nan = branch(a);
    let inf = branch(a);
    let packet = Some(p.slot(16));
    let tuple = p.slot(48);
    if exact {
        read(a, 6, 32, 0, 2);
        extend(a, 0, 16, true);
        p.call(a, data, imports, "estimate_max_buf_len", None)?;
        if exp {
            a.parg(4, 3);
            a.cmp(4, 0);
            let max = branch(a);
            a.mov(0, 4);
            bind(a, max, Cond::Uge)?
        }
        a.parg(4, bi + 1);
        a.cmp(4, 0);
        guard_view(a, Cond::Uge);
        packet_store(a, packet, 8, 0, false)?;
        limit(a, exp)?;
        packet_store(a, packet, 9, 8, false)?;
    } else {
        a.parg(8, bi + 1);
        packet_store(a, packet, 8, 8, false)?
    }
    // Delegate finite digits to the instantiated FnMut strategy.
    a.plocal(0, tuple);
    a.plocal(2, p.slot(16));
    a.plocal(4, decoded);
    a.movi(12, 8);
    a.padd(4, 4, 12);
    a.parg(6, bi);
    p.call(a, data, imports, "call_mut", packet)?;
    a.plocal(6, tuple);
    a.pload(0, 6, 32);
    read(a, 6, 8, 2, 8);
    read(a, 6, 16, 3, 2);
    extend(a, 3, 16, true);
    let rounded = if exact && !exp {
        limit(a, false)?;
        a.cmp(3, 8);
        Some(branch(a))
    } else {
        None
    };
    a.parg(8, ti + 1);
    packet_store(a, packet, 8, 8, false)?;
    let mut complete = vec![];
    if exp && !exact {
        a.addi(6, 3, -1);
        let range = bounds(a);
        a.movi(4, 0);
        a.parg(6, ti);
        p.call(a, data, imports, "digits_to_dec_str", packet)?;
        complete.push(branch(a));
        outside(a, range)?;
        a.movi(4, 0);
    } else {
        a.parg(4, 3)
    }
    if exp {
        a.parg(6, bi - 1);
        a.mov(5, 6);
    }
    a.parg(6, ti);
    p.call(
        a,
        data,
        imports,
        if exp {
            "digits_to_exp_str"
        } else {
            "digits_to_dec_str"
        },
        packet,
    )?;
    complete.push(branch(a));
    let mut special = vec![];
    bind(a, nan, Cond::Eq)?;
    text(a, p, data, ti, "NaN")?;
    special.push(branch(a));
    bind(a, inf, Cond::Gt)?;
    text(a, p, data, ti, "inf")?;
    special.push(branch(a));
    bind(a, zero, Cond::Eq)?;
    if let Some(site) = rounded {
        bind(a, site, Cond::Le)?
    }
    if exp && !exact {
        a.movi(6, 0);
        let range = bounds(a);
        text(a, p, data, ti, "0")?;
        special.push(branch(a));
        outside(a, range)?;
        either(a, p, data, ti, 5, "0e0", "0E0")?;
    } else {
        let integral = i32::from(exp);
        a.parg(2, 3);
        a.cmpi(2, integral);
        let short = branch(a);
        text(a, p, data, ti, "0.")?;
        a.parg(2, 3);
        a.addi(2, 2, -integral);
        push(a, ti, 0)?;
        if exp {
            either(a, p, data, ti, 4, "e0", "E0")?
        }
        special.push(branch(a));
        bind(a, short, Cond::Eq)?;
        if exp {
            either(a, p, data, ti, 4, "0e0", "0E0")?
        } else {
            text(a, p, data, ti, "0")?
        }
    }
    for site in special {
        bind(a, site, Cond::Al)?
    }
    a.parg(0, ti);
    load(a, Home::Scalar(0), 2)?;
    for site in complete {
        bind(a, site, Cond::Al)?
    }
    // Formatted holds two protected views. PtrSlots tracks logical
    // pointer bytes separately from the physical tagged table.
    a.parg(6, 0);
    a.pstore(0, 6, 48);
    write(a, 6, 24, 2, 8);
    a.movi(12, 8);
    a.mul(2, 2, 12);
    write(a, 6, 16, 2, 8);
    Ok(())
}

// A local [Part; N] is copied in three-word chunks. The first word
// includes padding and Zero has no third word. Match the complete
// construction before replacing those loads with active-field copies.
pub(super) struct LocalTable {
    pub first: Inst,
    pub store: Inst,
    pub table: StackSlot,
    entries: Vec<(StackSlot, i32)>,
    pub last: Inst,
    cells: u32,
}

impl LocalTable {
    pub fn find(
        f: &Function,
        store: Inst,
        defs: &BTreeMap<(StackSlot, i32), Option<Value>>,
    ) -> Option<Self> {
        let d = &f.dfg;
        let D::StackStore {
            stack_slot: dest,
            offset,
            arg,
            ..
        } = d.insts[store]
        else {
            return None;
        };
        if i32::from(offset) != 16 {
            return None;
        }
        let iconst = |v| {
            let i = d.value_def(d.resolve_aliases(v)).inst()?;
            let D::UnaryImm {
                opcode: O::Iconst,
                imm,
            } = d.insts[i]
            else {
                return None;
            };
            Some(imm.bits())
        };
        let mut first = d.value_def(d.resolve_aliases(arg)).inst()?;
        let D::StackLoad {
            opcode: O::StackAddr,
            stack_slot: table,
            offset,
        } = d.insts[first]
        else {
            return None;
        };
        let size = f.sized_stack_slots[table].size;
        let n = size / 24;
        if i32::from(offset) != 0
            || n == 0
            || size != 24 * n
            || n > 4080 / 48
            || iconst((*defs.get(&(dest, 24))?)?)? != i64::from(n)
        {
            return None;
        }
        // The address feeding Formatted must be the only use outside
        // the element constructors. Reject aliases and direct stack reads.
        if (*defs.get(&(dest, 16))?)? != arg {
            return None;
        }
        let mut addresses = 0;
        let mut uses = 0;
        for b in f.layout.blocks() {
            for i in f.layout.block_insts(b) {
                match d.insts[i] {
                    D::StackLoad {
                        stack_slot,
                        opcode: O::StackAddr,
                        ..
                    } if stack_slot == table => addresses += 1,
                    D::StackLoad { stack_slot, .. } | D::StackStore { stack_slot, .. }
                        if stack_slot == table =>
                    {
                        return None;
                    }
                    _ => {}
                }
                uses += d
                    .inst_values(i)
                    .filter(|&v| d.resolve_aliases(v) == d.resolve_aliases(arg))
                    .count();
            }
        }
        if addresses != n + 1 || uses != 1 {
            return None;
        }
        let last = f.layout.prev_inst(first)?;
        let mut entries = Vec::new();
        for index in (0..n).rev() {
            let mut prev = || {
                first = f.layout.prev_inst(first)?;
                Some(first)
            };
            let mut words = [None; 3];
            let mut addr = None;
            for k in (0..3).rev() {
                let D::Store {
                    opcode: O::Store,
                    flags,
                    offset,
                    args: [v, p],
                } = d.insts[prev()?]
                else {
                    return None;
                };
                if !flags.notrap()
                    || i32::from(offset) != 8 * k as i32
                    || d.value_type(v) != types::I64
                    || addr.is_some_and(|x| x != p)
                {
                    return None;
                }
                addr = Some(p);
                words[k] = Some(v);
            }
            let mut src = None;
            for k in (0..3).rev() {
                let i = prev()?;
                let D::StackLoad {
                    opcode: O::StackLoad,
                    stack_slot,
                    offset,
                } = d.insts[i]
                else {
                    return None;
                };
                if words[k] != Some(d.first_result(i))
                    || i32::from(offset) != 8 * k as i32
                    || src.is_some_and(|s| s != stack_slot)
                {
                    return None;
                }
                src = Some(stack_slot);
            }
            let add = prev()?;
            let D::Binary {
                opcode: O::Iadd,
                args: [p, off],
            } = d.insts[add]
            else {
                return None;
            };
            let base = prev()?;
            let D::StackLoad {
                opcode: O::StackAddr,
                stack_slot,
                offset,
            } = d.insts[base]
            else {
                return None;
            };
            if addr != Some(d.first_result(add))
                || p != d.first_result(base)
                || stack_slot != table
                || i32::from(offset) != 0
                || off != d.first_result(prev()?)
                || iconst(off)? != i64::from(index * 24)
            {
                return None;
            }
            let slot = src?;
            let tag = (*defs.get(&(slot, 0))?)?;
            if f.sized_stack_slots[slot].size != 24 || d.value_type(tag) != types::I16 {
                return None;
            }
            let tag = iconst(tag)?;
            if !matches!(tag, 0 | 2) {
                return None;
            }
            entries.push((slot, tag as i32));
        }
        entries.reverse();
        Some(Self {
            first,
            last,
            store,
            table,
            entries,
            cells: 0,
        })
    }

    pub fn allocate(&mut self, base: u32, storage: &mut Vec<usize>) {
        self.cells = base + 1 + storage.len() as u32;
        storage.extend(std::iter::repeat_n(48, self.entries.len()));
    }

    // Formatted stores a tagged table at byte 48 and its logical
    // pointer-byte bound at byte 16. The next store sets the count.
    pub fn publish(&self, a: &mut Asm64, table: Home, dest: Home) -> Result<(), String> {
        result_address(a, table, 0)?;
        result_address(a, dest, 6)?;
        a.pstore(0, 6, 48);
        a.movi(2, (self.entries.len() * 8) as i32);
        write(a, 6, 16, 2, 8);
        Ok(())
    }

    pub fn build(
        &self,
        a: &mut Asm64,
        stack: &BTreeMap<(StackSlot, i64, i64), Home>,
        table: Home,
    ) -> Result<(), String> {
        for (index, &(src, tag)) in self.entries.iter().enumerate() {
            let field = |off, len| {
                stack
                    .get(&(src, off, len))
                    .copied()
                    .ok_or("missing active Part field")
            };
            let Home::Scalar(_) = field(0, 2)? else {
                return Err("invalid Part tag".into());
            };
            let payload = field(8, 8)?;
            if tag == 2 {
                let Home::Slice(view) = payload else {
                    return Err("unprotected Part bytes".into());
                };
                let len = field(16, 8)?;
                view.address(a, 0, len, 1)?;
                load(a, len, 2)?;
            } else {
                load(a, payload, 2)?;
            }
            a.plocal(6, self.cells + index as u32);
            write_part(a, tag);
            result_address(a, table, 8)?;
            a.pstore(6, 8, index as i32 * 16);
        }
        Ok(())
    }
}

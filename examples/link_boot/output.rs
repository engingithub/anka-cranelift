//! Restricted scalar CLIF -> AOM path. The inputs are 64-bit registers.
//! No host instruction bytes, ABI prologue or native object enter ankald.
use super::*;
use anka::anka64::isa::{R10, R11, R12, R3, R6, R7, R8};
use std::collections::BTreeMap;

fn number(s: &str) -> i32 {
    let n = s.replace('_', "");
    match n.strip_prefix("0x") {
        Some(hex) => i32::from_str_radix(hex, 16).unwrap(),
        None => n.parse().unwrap(),
    }
}

// Only admit the pinned, straight-through blocks with one common failure
// successor. Every comparison must be consumed before flags can change.
fn lower(ir: &str) -> Asm64 {
    let mut lines = ir.lines().map(str::trim);
    assert_eq!(
        lines.next(),
        Some("function u0:0(i64, i64) -> i8 uext system_v {")
    );
    assert_eq!(lines.next(), Some("block0(v0: i64, v1: i64):"));
    let mut labels = BTreeMap::new();
    for pass in 0..2 {
        let mut a = Asm64::new();
        let mut regs = BTreeMap::from([("v0", R0), ("v1", R1)]);
        let mut condition = None;
        let mut next = None;
        let mut returned = false;
        let mut closed = false;
        for line in lines.clone() {
            assert!(!closed);
            let tokens: Vec<_> = line
                .split_whitespace()
                .map(|t| t.trim_end_matches(','))
                .collect();
            if next.is_some() {
                assert!(line.ends_with(':'));
            }
            if condition.is_some() {
                assert!(matches!(tokens[0], "brif" | "return"));
            }
            if returned {
                assert!(line.ends_with(':') || line == "}");
            }
            match tokens.as_slice() {
                ["nop"] => {}
                ["jump", target] => next = Some(*target),
                [label] if label.ends_with(':') => {
                    let name = label.trim_end_matches(':');
                    assert!(returned || next.take() == Some(name));
                    returned = false;
                    if pass == 0 {
                        assert!(labels.insert(name, a.here()).is_none());
                    }
                }
                [dst, "=", "iconst.i64", n] => {
                    let r = regs.len() as u8;
                    assert!(r <= 5 && regs.insert(dst, r).is_none());
                    a.movi(r, number(n));
                }
                [dst, "=", "isub", lhs, rhs] => {
                    let r = regs.len() as u8;
                    assert!(r <= 5);
                    a.sub(r, regs[lhs], regs[rhs]);
                    assert!(regs.insert(dst, r).is_none());
                }
                [dst, "=", "icmp.i64", "ule", lhs, rhs] => {
                    a.cmp(regs[lhs], regs[rhs]);
                    condition = Some(*dst);
                }
                ["brif", flag, yes, no] => {
                    assert_eq!(condition.take(), Some(*flag));
                    next = Some(*yes);
                    let dest = if pass == 0 { 0 } else { labels[no] };
                    a.bcc(Cond::Ugt, dest - a.here());
                }
                [dst, "=", "iconst.i8", n] => {
                    assert!(matches!(*n, "0" | "1"));
                    a.movi(R0, number(n));
                    assert!(regs.insert(dst, R0).is_none());
                }
                ["return", value] => {
                    if let Some(flag) = condition.take() {
                        assert_eq!(*value, flag);
                        // MOVI preserves comparison flags.
                        a.movi(R0, 0);
                        a.bcc(Cond::Ugt, 2);
                        a.movi(R0, 1);
                    } else {
                        assert_eq!(regs[value], R0);
                    }
                    a.ret();
                    returned = true;
                }
                ["}"] if returned => closed = true,
                _ => panic!("unsupported scalar CLIF: {line}"),
            }
        }
        assert!(closed);
        if pass == 1 {
            return a;
        }
    }
    unreachable!()
}

fn put(bytes: &mut [u8], off: usize, value: u64) {
    bytes[off..off + 8].copy_from_slice(&value.to_le_bytes());
}

pub fn policy() -> Vec<u8> {
    let mut bytes = object(
        "output_fits",
        lower(include_str!("../../mcpur2/evidence/output.clif")),
    );
    let base = AomModule::parse(&bytes).unwrap().header.symbol_offset as usize;
    put(&mut bytes, base + 120, 2);
    put(&mut bytes, base + 128, 1);
    put(&mut bytes, base + 136, 1);
    AomModule::parse(&bytes).unwrap();
    bytes
}

// Append a typed import and a CALL_PC22 relocation to the vector AOM.
pub fn caller(mut bytes: Vec<u8>, callee: &[u8], pc: i32) -> Vec<u8> {
    let base = AomModule::parse(callee).unwrap().header.symbol_offset as usize;
    let index = bytes.len();
    bytes.extend_from_slice(&callee[base..base + AOM_SYMBOL_SIZE as usize]);
    put(&mut bytes, index + 72, AOM_BINDING_IMPORT);
    put(&mut bytes, index + 88, AOM_SECTION_UNDEFINED);
    let reloc = bytes.len() as u64;
    words(
        &mut bytes,
        &[
            AOM_SECTION_CODE,
            pc as u64 * 4,
            4,
            AOM_RELOC_CALL_PC22,
            1,
            0,
        ],
    );
    let end = bytes.len() as u64;
    for (at, value) in [(24, end), (88, 2), (96, reloc), (104, 1)] {
        put(&mut bytes, at, value);
    }
    AomModule::parse(&bytes).unwrap();
    bytes
}

pub fn request(a: &mut Asm64, data: u16, count: i32) {
    a.movi(R4, data.into());
    a.pwrite(R4, R8, 2);
    a.movi(R6, count);
    a.movi(R0, 8);
    a.trap(7);
}

// Emit twice for forward labels. The start of the normal scheduler is
// the fall-through destination for every other event and syscall.
pub fn console(a: &mut Asm64) -> i32 {
    let mut skip = 0;
    let mut deny = 0;
    for pass in 0..2 {
        let mut scratch = Asm64::new();
        let v = if pass == 0 { &mut scratch } else { &mut *a };
        let base = v.here();
        v.movi(R7, 0x9020);
        v.ld(R2, R7, 0);
        v.cmpi(R2, 7);
        v.bcc(Cond::Ne, base + skip - v.here());
        v.ld(R2, R7, 16);
        v.cmpi(R2, 0);
        v.bcc(Cond::Ne, base + skip - v.here());
        v.ld(R2, R7, 8);
        v.cmpi(R2, 8);
        v.bcc(Cond::Ne, base + skip - v.here());
        v.movi(R10, 0xa000);
        v.ld(R0, R10, 40); // bytes used, initialized by startup
        v.ld(R1, R7, 72); // requested length
        v.mov(R11, R1);
        let call = v.here();
        v.call(0);
        v.cmpi(R0, 0);
        v.bcc(Cond::Eq, base + deny - v.here());
        v.ld(R2, R7, 80); // readable prefix of the tagged local
        v.cmp(R11, R2);
        v.bcc(Cond::Ugt, base + deny - v.here());
        v.mov(R0, R11);
        v.cmpi(R11, 0);
        v.bcc(Cond::Ne, 2);
        v.eret();
        v.movi(R12, 0x9080);
        let poll = v.here();
        v.ld(R2, R7, 32);
        v.cmpi(R2, 0);
        v.bcc(Cond::Eq, poll - v.here());
        v.ld(R3, R12, 0);
        v.st(R3, R7, 40);
        v.addi(R12, R12, 8);
        v.subi(R11, R11, 1);
        v.bcc(Cond::Ne, poll - v.here());
        v.ld(R2, R10, 40);
        v.addv(R2, R2, R0);
        v.st(R2, R10, 40);
        v.eret();
        deny = v.here() - base;
        v.movi(R0, -1);
        v.eret();
        skip = v.here() - base;
        if pass == 1 {
            return call;
        }
    }
    unreachable!()
}

// First interop pattern: a single i32 argument forwarded to an imported
// C function. Require the entire CLIF shape before selecting the sequence.
pub fn rust_call(linker: &[u8], c: &[u8]) -> Vec<u8> {
    link_call(
        linker,
        include_str!("../../mcpur2/evidence/caller.clif"),
        c,
        "i32",
    )
}

fn unary(name: &str, asm: Asm64) -> Vec<u8> {
    let mut bytes = object(name, asm);
    let base = AomModule::parse(&bytes).unwrap().header.symbol_offset as usize;
    put(&mut bytes, base + 120, 1);
    put(&mut bytes, base + 128, 1);
    bytes
}

// Only fold an i64 constant into ADDI when the signed 18-bit immediate
// represents it exactly. The caller and callee both use the full R0 lane.
fn lower_add(ir: &str) -> Asm64 {
    let tokens = ir.split_whitespace().collect::<Vec<_>>();
    let ["function", "u0:0(i64)", "->", "i64", "system_v", "{", "block0(v0:", "i64):", "nop", "jump", "block1", "block1:", "v2", "=", "iconst.i64", imm, "v3", "=", "iadd.i64", "v0,", "v2", "return", "v3", "}"] =
        tokens.as_slice()
    else {
        panic!("expected a unary i64 wrapping add");
    };
    let value = number(imm);
    assert!(
        (-131072..=131071).contains(&value),
        "ADDI immediate out of range"
    );
    let mut a = Asm64::new();
    a.addi(R0, R0, value);
    a.ret();
    a
}

pub fn rust_pair(linker: &[u8], ir: &str, leaf: &str) -> Vec<u8> {
    let bump = unary("bump", lower_add(leaf));
    link_call(linker, ir, &bump, "i64")
}

fn link_call(linker: &[u8], ir: &str, callee: &[u8], width: &str) -> Vec<u8> {
    let expected = "function u0:0(i32) -> i32 system_v { sig0 = (i32) -> i32 system_v fn0 = u0:1 sig0 block0(v0: i32): nop jump block1 block1: v2 = call fn0(v0) jump block2 block2: return v2 }";
    assert_eq!(
        ir.split_whitespace().collect::<Vec<_>>().join(" "),
        expected.replace("i32", width)
    );
    let module = AomModule::parse(callee).unwrap();
    assert_eq!(module.symbols[0].name, "bump");
    assert_eq!(module.symbols[0].parameter_types, vec![1]);
    assert_eq!(module.symbols[0].return_type, 1);
    let mut a = Asm64::new();
    a.subi(SP, SP, 16);
    a.st(14, SP, 8);
    let pc = a.here();
    a.call(0);
    a.ld(14, SP, 8);
    a.addi(SP, SP, 16);
    a.ret();
    let rust = caller(unary("rust_call", a), callee, pc);
    let mut entry = Asm64::new();
    entry.movi(R0, 41);
    entry.call(0);
    entry.halt();
    let entry = caller(object("entry", entry), &rust, 1);
    assert!(run_ankald(linker, &[&entry, &rust], "entry").is_err());
    let u = run_ankald(linker, &[&entry, &rust, callee], "entry").unwrap();
    let mut k = Asm64::new();
    k.st(SP, SP, -8);
    k.eret();
    k.movi(R1, 0x9000);
    for (disp, value) in [(0, 0x2000), (8, 7), (16, u.entry as i32)] {
        k.movi(R2, value);
        k.st(R2, R1, disp);
    }
    let kernel = object("kernel", k);
    let k = run_ankald(linker, &[&kernel], "kernel").unwrap();
    let mut rom = b"MCP2ROM1".to_vec();
    words(&mut rom, &[k.code_size, 8, 0, u.code_size]);
    for image in [&k, &u] {
        rom.extend_from_slice(&image.bytes[..image.code_size as usize]);
    }
    rom
}

#[cfg(test)]
mod tests {
    use super::*;
    const IR: &str = include_str!("../../mcpur2/evidence/output.clif");

    #[test]
    fn clif_controls_code_and_rejects_unsupported_changes() {
        let bytes = lower(IR).to_bytes();
        assert_ne!(bytes, lower(&IR.replace("4096", "2048")).to_bytes());
        assert_eq!(bytes.len(), 60);
        for changed in [
            IR.replace("ule", "sle"),
            IR.replace("isub", "iadd"),
            IR.replace("brif v4, block2", "brif v4, block3"),
            IR.replace("block2, block4", "block2, missing"),
            IR.replace("v12 = icmp", "v12 = load"),
        ] {
            assert!(std::panic::catch_unwind(|| lower(&changed)).is_err());
        }
    }

    #[test]
    fn vector_import_matches_scalar_leaf() {
        let leaf = policy();
        let mut v = Asm64::new();
        v.st(SP, SP, -8);
        let pc = console(&mut v);
        let handler = caller(object("vector", v), &leaf, pc);
        let parsed = AomModule::parse(&handler).unwrap();
        let export = AomModule::parse(&leaf).unwrap();
        assert_eq!(parsed.symbols[1].name, "output_fits");
        assert_eq!(parsed.symbols[1].parameter_types, vec![1, 1]);
        assert_eq!(
            parsed.symbols[1].parameter_types,
            export.symbols[0].parameter_types
        );
        assert_eq!(parsed.relocations.len(), 1);
        assert_eq!(parsed.relocations[0].offset, 0x3c);
        assert_eq!(parsed.relocations[0].kind, AOM_RELOC_CALL_PC22);
    }
}

//! Build-time only. Bootstrap Anka's guest ankald and ask it to select
//! each entry symbol. No linker or Anka runtime is part of MCPUR-2.
use anka::anka64::{
    ankald::run_ankald,
    aom::*,
    dev_compiler::{bootstrap_extended_ccb, compile_c_with_extended_ccb},
    isa::{Asm64, R0, R1, R2, SP},
};
fn words(out: &mut Vec<u8>, fields: &[u64]) {
    out.extend(fields.iter().flat_map(|v| v.to_le_bytes()));
}

// Scalar AOM with a single exported function and no literals or imports.
fn object(name: &str, asm: Asm64) -> Vec<u8> {
    let code = asm.to_bytes();
    let size = code.len() as u64;
    let symbols = (AOM_HEADER_SIZE + size).next_multiple_of(8);
    let end = symbols + AOM_SYMBOL_SIZE;
    let mut out = AOM_MAGIC.to_vec();
    words(
        &mut out,
        &[
            AOM_VERSION,
            AOM_HEADER_SIZE,
            end,
            AOM_HEADER_SIZE,
            size,
            4,
            symbols,
            0,
            8,
            symbols,
            1,
            end,
            0,
        ],
    );
    out.extend(code);
    out.resize(symbols as usize, 0);
    words(&mut out, &[name.len() as u64]);
    out.extend_from_slice(name.as_bytes());
    out.resize(symbols as usize + 72, 0);
    words(
        &mut out,
        &[
            AOM_BINDING_EXPORT,
            AOM_SYMBOL_FUNCTION,
            AOM_SECTION_CODE,
            0,
            0,
            1,
            0,
        ],
    );
    out.resize(end as usize, 0);
    AomModule::parse(&out).unwrap();
    out
}

fn main() {
    let cc = bootstrap_extended_ccb().unwrap();
    let linker = compile_c_with_extended_ccb(
        &cc,
        include_bytes!("../../anka/userspace/system/compiler/ankald.c"),
    )
    .unwrap();
    let mut guard = Asm64::new();
    guard.halt(); // Wrongly entering at zero must never reach the syscall.
    let mut user = Asm64::new();
    user.trap(7);
    user.addi(R0, R0, 2);
    user.halt();
    let u = run_ankald(
        &linker.bytes,
        &[&object("guard", guard), &object("user", user)],
        "user",
    )
    .unwrap();

    let mut service = Asm64::new();
    service.st(SP, SP, -8);
    service.movi(R0, 40);
    service.eret();
    let mut reset = Asm64::new();
    reset.movi(R1, 0x9000);
    reset.movi(R2, 0x2000);
    reset.st(R2, R1, 0);
    reset.movi(R2, 7);
    reset.st(R2, R1, 8);
    reset.movi(R2, i32::try_from(u.entry).unwrap());
    reset.st(R2, R1, 16);
    let service = object("service", service);
    let reset = object("reset", reset);
    let k = run_ankald(&linker.bytes, &[&service, &reset], "reset").unwrap();
    let v = run_ankald(&linker.bytes, &[&service, &reset], "service").unwrap();
    assert_eq!(k.bytes, v.bytes);
    assert_eq!(k.code_size, v.code_size);
    println!(
        "AOM v{AOM_VERSION} kernel={} reset={} vector={} user={} entry={}",
        k.code_size, k.entry, v.entry, u.code_size, u.entry
    );
    let mut rom = b"MCP2ROM1".to_vec();
    words(&mut rom, &[k.code_size, k.entry, v.entry, u.code_size]);
    rom.extend_from_slice(&k.bytes[..k.code_size as usize]);
    rom.extend_from_slice(&u.bytes[..u.code_size as usize]);
    if let Some(path) = std::env::args_os().nth(1) {
        std::fs::write(path, rom).unwrap();
    } else {
        assert_eq!(rom, std::fs::read("mcpur2/evidence/boot.rom").unwrap());
    }
}

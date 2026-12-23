//! Build-time only. Bootstrap Anka's guest ankald and ask it to select
//! each entry symbol. No linker or Anka runtime is part of MCPUR-2.
use anka::anka64::{
    ankald::run_ankald,
    aom::*,
    dev_compiler::{bootstrap_extended_ccb, compile_c_with_extended_ccb},
    isa::{Asm64, Cond, R0, R1, R2, R4, R5, SP},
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
    let mut args = std::env::args_os().skip(1);
    let path = args.next();
    if path.as_deref() == Some(std::ffi::OsStr::new("--policy")) {
        let destination = args.next().map(std::path::PathBuf::from);
        assert!(args.next().is_none());
        for allowed in [1, 2] {
            let (user, service) = policy(allowed);
            let rom = link(&linker.bytes, user, service);
            let name = format!("policy-{allowed}.rom");
            if let Some(dir) = &destination {
                std::fs::write(dir.join(name), rom).unwrap();
            } else {
                assert_eq!(
                    rom,
                    std::fs::read(format!("mcpur2/evidence/{name}")).unwrap()
                );
            }
        }
        return;
    }
    let mut user = Asm64::new();
    user.trap(7);
    user.addi(R0, R0, 2);
    user.halt();
    let mut service = Asm64::new();
    service.st(SP, SP, -8);
    service.movi(R0, 40);
    service.eret();
    let rom = link(&linker.bytes, user, service);
    if let Some(path) = path {
        std::fs::write(path, rom).unwrap();
    } else {
        assert_eq!(rom, std::fs::read("mcpur2/evidence/boot.rom").unwrap());
    }
}

// The two builds differ only at the argument comparison. The kernel
// sees the event through read-only ports, never the user's live bank.
fn policy(allowed: i32) -> (Asm64, Asm64) {
    let mut user = Asm64::new();
    for (request, result) in [(1, R4), (2, R5)] {
        user.movi(R0, request);
        user.trap(7);
        user.addi(result, R0, 0);
    }
    user.halt();

    let mut service = Asm64::new();
    service.st(SP, SP, -8);
    service.movi(R1, 0x9020);
    service.ld(R2, R1, 0);
    service.cmpi(R2, 7);
    service.bcc(Cond::Ne, 6); // PC 16 -> denial at 40
    service.ld(R2, R1, 8);
    service.cmpi(R2, allowed);
    service.bcc(Cond::Ne, 3); // PC 28 -> denial at 40
    service.addi(R0, R2, 40);
    service.eret();
    service.movi(R0, -1);
    service.eret();
    (user, service)
}

fn link(linker: &[u8], user: Asm64, service: Asm64) -> Vec<u8> {
    let mut guard = Asm64::new();
    guard.halt(); // Wrongly entering at zero must never reach the syscall.
    let u = run_ankald(
        linker,
        &[&object("guard", guard), &object("user", user)],
        "user",
    )
    .unwrap();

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
    let k = run_ankald(linker, &[&service, &reset], "reset").unwrap();
    let v = run_ankald(linker, &[&service, &reset], "service").unwrap();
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
    rom
}

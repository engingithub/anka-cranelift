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

fn console_write(asm: &mut Asm64, bytes: &[u8]) {
    asm.movi(R1, 0x9040);
    for &byte in bytes {
        asm.ld(R2, R1, 0);
        asm.cmpi(R2, 0);
        asm.bcc(Cond::Eq, -2);
        asm.movi(R0, i32::from(byte));
        asm.st(R0, R1, 8);
    }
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
    if path.as_deref() == Some(std::ffi::OsStr::new("--nested")) {
        use anka::anka64::{
            dev_compiler::compile_c_to_aom_stage3,
            isa::{decode, disassemble},
        };
        let cc2 = compile_c_with_extended_ccb(
            &cc,
            include_bytes!("../../anka/userspace/system/compiler/ankacc2_stage3.c"),
        )
        .unwrap();
        let module =
            compile_c_to_aom_stage3(&cc2.bytes, include_bytes!("../mcpur2/examples/nested.c"))
                .unwrap();
        let linked = run_ankald(&linker.bytes, &[&module.bytes], "nested").unwrap();
        // The module comes first in both links. Resolve the exported offset
        // with ankald and verify the placement before using relative calls.
        let start = i32::try_from(linked.code_size / 4).unwrap();
        let target = i32::try_from(linked.entry / 4).unwrap();
        let mut user = Asm64::new();
        user.movi(R0, 40);
        user.call(target - start - user.here());
        user.trap(7);
        user.halt();
        let user = object("caller", user);
        let u = run_ankald(&linker.bytes, &[&module.bytes, &user], "caller").unwrap();
        let mut kernel = Asm64::new();
        kernel.st(SP, SP, -8);
        kernel.subi(SP, SP, 16); // leave the vector's first save intact
        kernel.movi(R1, 0x9028);
        kernel.ld(R0, R1, 0);
        kernel.subi(R0, R0, 2);
        kernel.call(target - start - kernel.here());
        kernel.addi(SP, SP, 16);
        kernel.eret();
        let reset_pc = (start + kernel.here()) as u64 * 4;
        kernel.movi(R0, 39); // exercise the opposite branch before launch
        kernel.call(target - start - kernel.here());
        kernel.cmpi(R0, 1);
        kernel.bcc(Cond::Eq, 2);
        kernel.halt();
        kernel.movi(R1, 0x9000);
        kernel.movi(R2, 0x2000);
        kernel.st(R2, R1, 0);
        kernel.movi(R2, 7);
        kernel.st(R2, R1, 8);
        kernel.movi(R2, u.entry.try_into().unwrap());
        kernel.st(R2, R1, 16);
        let kernel = object("handler", kernel);
        let k = run_ankald(&linker.bytes, &[&module.bytes, &kernel], "handler").unwrap();
        let mut rom = b"MCP2ROM1".to_vec();
        words(&mut rom, &[k.code_size, reset_pc, k.entry, u.code_size]);
        for image in [&k, &u] {
            assert_eq!(image.entry, linked.code_size);
            assert_eq!(
                &image.bytes[..image.entry as usize],
                &linked.bytes[..linked.code_size as usize]
            );
            rom.extend_from_slice(&image.bytes[..image.code_size as usize]);
        }
        println!(
            "AOM v{AOM_VERSION} kernel={} reset={reset_pc} vector={} user={} entry={} nested={}",
            k.code_size, k.entry, u.code_size, u.entry, linked.entry
        );
        for (i, w) in linked.bytes[..linked.code_size as usize]
            .chunks_exact(4)
            .enumerate()
        {
            let w = u32::from_le_bytes(w.try_into().unwrap());
            println!("{:04x} {w:08x} {}", i * 4, disassemble(&decode(w)));
        }
        if let Some(file) = args.next() {
            std::fs::write(file, rom).unwrap();
        } else {
            assert_eq!(rom, std::fs::read("mcpur2/evidence/nested.rom").unwrap());
        }
        assert!(args.next().is_none());
        return;
    }
    if path.as_deref() == Some(std::ffi::OsStr::new("--console")) {
        let mut user = Asm64::new();
        user.movi(R0, 42);
        user.halt();
        let mut handler = Asm64::new();
        handler.st(SP, SP, -8);
        handler.movi(R1, 0x9020);
        handler.ld(R2, R1, 0);
        handler.cmpi(R2, 256);
        handler.bcc(Cond::Eq, 2);
        handler.eret();
        console_write(&mut handler, b"timer\n");
        handler.eret();
        let rom = link_contexts(&linker.bytes, user, handler, None, false, true);
        if let Some(file) = args.next() {
            std::fs::write(file, rom).unwrap();
        } else {
            assert_eq!(rom, std::fs::read("mcpur2/evidence/console.rom").unwrap());
        }
        assert!(args.next().is_none());
        return;
    }
    let isolated = path.as_deref() == Some(std::ffi::OsStr::new("--processes"));
    if isolated || path.as_deref() == Some(std::ffi::OsStr::new("--timer")) {
        let mut first = Asm64::new();
        first.movi(R0, 40);
        if isolated {
            first.st(R0, SP, -8);
            first.ld(R0, SP, -8);
        }
        first.addi(R0, R0, 2);
        first.halt();
        let mut second = Asm64::new();
        second.movi(R0, 99);
        if isolated {
            second.st(R0, SP, -8);
            second.ld(R0, SP, -8);
        }
        second.halt();
        let mut handler = Asm64::new();
        handler.st(SP, SP, -8);
        handler.movi(R1, 0x9020);
        handler.ld(R2, R1, 0);
        handler.cmpi(R2, 256);
        handler.bcc(Cond::Ne, 8); // Other causes return without switching.
        handler.movi(R0, 1);
        handler.st(R0, R1, 16); // Request the alternate slot.
        handler.ld(R2, R1, 16); // Current slot until ERET commits.
        handler.cmpi(R2, 0);
        handler.bcc(Cond::Ne, 3); // Only slot zero rearms.
        handler.movi(R0, if isolated { 4 } else { 2 });
        handler.st(R0, R1, 24); // Count ERET and the second task’s instructions.
        handler.eret();
        let rom = link_contexts(&linker.bytes, first, handler, Some(second), isolated, false);
        let target = args.next();
        assert!(args.next().is_none());
        if let Some(file) = target {
            std::fs::write(file, rom).unwrap();
        } else {
            assert_eq!(
                rom,
                std::fs::read(if isolated {
                    "mcpur2/evidence/processes.rom"
                } else {
                    "mcpur2/evidence/timer.rom"
                })
                .unwrap()
            );
        }
        return;
    }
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
    link_contexts(linker, user, service, None, false, false)
}

fn link_contexts(
    linker: &[u8],
    user: Asm64,
    service: Asm64,
    second: Option<Asm64>,
    isolated: bool,
    console: bool,
) -> Vec<u8> {
    let mut guard = Asm64::new();
    guard.halt();
    let mut objects = vec![object("guard", guard), object("user", user)];
    let mut peer = None;
    if let Some(other) = second {
        let module = object("other", other);
        if isolated {
            peer = Some(run_ankald(linker, &[&objects[0], &module], "other").unwrap());
        } else {
            objects.push(module);
        }
    }
    let inputs = objects.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let u = run_ankald(linker, &inputs, "user").unwrap();
    let mut reset = Asm64::new();
    if console {
        console_write(&mut reset, b"Anka64 dev v1\n");
    }
    reset.movi(R1, 0x9000);
    if console {
        reset.movi(R2, 1);
        reset.st(R2, R1, 56);
    }
    reset.movi(R2, 0x2000);
    reset.st(R2, R1, 0);
    reset.movi(R2, 7);
    reset.st(R2, R1, 8);
    if let Some(other) = &peer {
        reset.movi(R2, i32::try_from(other.entry).unwrap());
        reset.st(R2, R1, 24);
        reset.movi(R2, 2);
        reset.st(R2, R1, 56);
    } else if inputs.len() == 3 {
        let other = run_ankald(linker, &inputs, "other").unwrap();
        assert_eq!(other.bytes, u.bytes);
        reset.movi(R2, i32::try_from(other.entry).unwrap());
        reset.st(R2, R1, 24);
        reset.movi(R2, 1);
        reset.st(R2, R1, 56);
    }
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
    let mut rom = if isolated { b"MCP2ROM2" } else { b"MCP2ROM1" }.to_vec();
    words(&mut rom, &[k.code_size, k.entry, v.entry, u.code_size]);
    if let Some(other) = &peer {
        words(&mut rom, &[other.code_size]);
        println!("peer={} entry={}", other.code_size, other.entry);
    }
    rom.extend_from_slice(&k.bytes[..k.code_size as usize]);
    rom.extend_from_slice(&u.bytes[..u.code_size as usize]);
    if let Some(other) = peer {
        rom.extend_from_slice(&other.bytes[..other.code_size as usize]);
    }
    rom
}

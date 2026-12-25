//! Build-time only. Bootstrap Anka's guest ankald and ask it to select
//! each entry symbol. No linker or Anka runtime is part of MCPUR-2.
#[path = "link_boot/admission.rs"]
mod admission;
#[path = "link_boot/output.rs"]
mod output;
#[path = "link_boot/shell.rs"]
mod shell;
#[path = "link_boot/storage.rs"]
mod storage;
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

// Independent producer for the MCP2ROM3 board contract (ADR 0007).
// All data copying and section clearing below execute as guest instructions.
// Guest-owned one-entry run queue. BSS +16 holds generation << 8,
// +24 holds the queued dispatch command and +32 holds wait status.
fn scheduler(v: &mut Asm64, immediate: bool) {
    use anka::anka64::isa::R3;

    v.movi(R1, 0x9020);
    v.ld(R2, R1, 0);
    v.movi(R3, 0xa000);
    v.ld(R4, R3, 16);
    v.cmpi(R2, 256);
    v.bcc(Cond::Ne, 6);
    let dequeue = v.here();
    v.ld(R5, R3, 24);
    v.st(R5, R1, 64);
    v.movi(R5, 0);
    v.st(R5, R3, 24);
    v.eret();

    // The slot register is protected. A child cannot impersonate init
    // by supplying the spawn request number as its exit status.
    v.ld(R5, R1, 16);
    v.cmpi(R5, 1);
    v.bcc(Cond::Ne, 9);
    v.movi(R0, 2); // illegal instruction
    v.cmpi(R2, 7);
    v.bcc(Cond::Ne, 2);
    v.ld(R0, R1, 8); // normal exit
    v.st(R0, R3, 32);
    v.addi(R5, R4, 5); // stop and return to parent
    v.st(R5, R1, 64);
    v.eret();

    v.ld(R0, R1, 8);
    v.cmpi(R0, 2);
    v.bcc(Cond::Ne, 7);
    v.addi(R5, R4, 4); // wait, reclaim and advance lifetime
    v.st(R5, R1, 64);
    v.addi(R4, R4, 256);
    v.st(R4, R3, 16);
    v.ld(R0, R3, 32);
    v.eret();

    v.addv(R5, R4, R0); // entry selector 1 or 3
    v.st(R5, R1, 64);
    v.addi(R5, R4, 2);
    v.st(R5, R3, 24);
    v.movi(R0, 2); // next request is wait
    v.movi(R5, i32::from(immediate));
    v.cmpi(R5, 1);
    v.bcc(Cond::Eq, dequeue - v.here());
    v.movi(R5, 1);
    v.st(R5, R1, 24); // timer expires after ERET
    v.eret();
}

fn handoff(
    linker: &[u8],
    protected: bool,
    policy: Option<bool>,
    integrated: bool,
    disk: Option<storage::Boot>,
) -> Vec<u8> {
    use anka::anka64::isa::{R3, R6};
    let mut guard = Asm64::new();
    guard.halt();
    let mut init = Asm64::new();
    if policy.is_some() {
        init.pframe(0);
        if integrated {
            init.plocal(8, 0);
            output::request(&mut init, u16::from_le_bytes(*b"I\n"), 2);
            output::request(&mut init, u16::from_le_bytes(*b"X!"), 4097);
            output::request(&mut init, u16::from_le_bytes(*b"Y!"), 17);
        }
        init.movi(R0, 1);
        init.trap(7);
        init.plocal(R2, 0);
        init.trap(7);
        init.pwrite(R0, R2, 8);
        init.movi(R0, 3);
        init.trap(7);
        init.trap(7);
        init.pread(R6, R2, 8);
        init.addv(R0, R0, R6);
        if integrated {
            init.movi(10, 0);
            init.addv(10, R0, 10);
            output::request(&mut init, u16::from_le_bytes(*b"K\n"), 2);
            init.movi(R0, 0);
            init.addv(R0, 10, R0);
        }
        init.punframe();
    } else if protected {
        // Two 16-byte locals. The second is a typed pointer spill cell.
        init.pframe(0);
        init.plocal(R2, 0);
        init.plocal(R4, 1);
        init.movi(R6, 40);
        init.pwrite(R6, R2, 8);
        init.pstore(R2, R4, 0);
        init.movi(R2, 0); // destroy the register tag before entering the kernel
        init.trap(7);
        init.pload(R2, R4, 0);
        init.pread(R6, R2, 8);
        init.addv(R0, R0, R6);
        init.punframe();
    } else {
        init.movi(R0, 0);
        init.trap(7);
    }
    init.halt();
    if policy.is_some() {
        init.eret(); // separate child bank, PC 0, privileged opcode
        init.movi(R0, 40); // second entry at PC 4
        init.trap(7);
        init.halt();
    }
    let u = run_ankald(
        linker,
        &[&object("guard", guard), &object("init", init)],
        "init",
    )
    .unwrap();

    let mut vector = Asm64::new();
    vector.st(SP, SP, -8);
    let call = integrated.then(|| output::console(&mut vector));
    if let Some(immediate) = policy {
        scheduler(&mut vector, immediate);
    } else {
        vector.movi(R1, 0x9020);
        vector.ld(R2, R1, 0);
        vector.movi(R3, 0xa000);
        vector.cmpi(R2, 256);
        vector.bcc(Cond::Ne, 5);
        vector.ld(R4, R3, 16); // first BSS word counts actual timer deliveries
        vector.addi(R4, R4, 1);
        vector.st(R4, R3, 16);
        vector.eret();
        vector.cmpi(R2, 7);
        vector.bcc(Cond::Eq, 2);
        vector.halt();
        vector.ld(R0, R3, 0);
        vector.ld(R4, R3, 16);
        vector.addv(R0, R0, R4);
        vector.eret();
    }
    let mut start = Asm64::new();
    // R6 is the read-only handoff address. No initial stack is assumed.
    start.ld(R2, R6, 40);
    start.cmpi(
        R2,
        if disk.is_some() {
            5
        } else if integrated {
            4
        } else if policy.is_some() {
            3
        } else if protected {
            2
        } else {
            1
        },
    );
    start.bcc(Cond::Eq, 2);
    start.halt();
    start.ld(SP, R6, 144);
    start.ld(R3, R6, 112);
    start.addi(R4, R6, 160);
    start.ld(R5, R6, 120);
    let copy = start.here();
    start.ld(R2, R4, 0);
    start.st(R2, R3, 0);
    start.addi(R4, R4, 8);
    start.addi(R3, R3, 8);
    start.subi(R5, R5, 8);
    start.bcc(Cond::Ne, copy - start.here());
    start.ld(R5, R6, 128);
    start.movi(R2, 0);
    let clear = start.here();
    start.st(R2, R3, 0);
    start.addi(R3, R3, 8);
    start.subi(R5, R5, 8);
    start.bcc(Cond::Ne, clear - start.here());
    if integrated {
        console_write(&mut start, b"Anka64\n");
    }
    start.ld(R1, R6, 96);
    start.ld(R2, R6, 24);
    start.st(R2, R1, 80); // install vector before arming the timer
    if let Some(mode) = disk {
        storage::startup(&mut start, mode);
    }
    if protected {
        // High bits name the expected generation. Exercise retirement
        // and reuse before admitting the new image to the user domain.
        for command in [0x101, 0x102, 0x103, 0x104, 0x105, 0x201, 0x202, 0x203] {
            start.movi(R2, command);
            start.st(R2, R1, 88);
        }
    }
    start.movi(R2, 0x2000);
    start.st(R2, R1, 0);
    start.movi(R2, 7);
    start.st(R2, R1, 8);
    if policy.is_some() {
        start.ld(R3, R6, 112);
        start.movi(R2, 256);
        start.st(R2, R3, 16);
    } else {
        start.movi(R2, 1);
        start.st(R2, R1, 56);
    }
    start.ld(R2, R6, 136);
    start.st(R2, R1, 16);

    let start = object("startup", start);
    let vector = object("vector", vector);
    let mut modules = vec![vector, start];
    if let Some(offset) = call {
        let policy = output::policy();
        let vector = modules.remove(0);
        modules.insert(0, output::caller(vector, &policy, offset));
        modules.push(policy);
    }
    let inputs: Vec<_> = modules.iter().map(Vec::as_slice).collect();
    let k = run_ankald(linker, &inputs, "startup").unwrap();
    let v = run_ankald(linker, &inputs, "vector").unwrap();
    assert_eq!(v.bytes, k.bytes);
    let mut rom = b"MCP2ROM3".to_vec();
    words(
        &mut rom,
        &[
            k.code_size,
            k.entry,
            v.entry,
            u.code_size,
            if disk.is_some() {
                5
            } else if integrated {
                4
            } else if policy.is_some() {
                3
            } else if protected {
                2
            } else {
                1
            },
            1,
            if disk.is_some() {
                255
            } else if integrated {
                127
            } else if policy.is_some() {
                63
            } else if protected {
                31
            } else {
                15
            },
            0x1000,
            0x3000,
            0x5000,
            0x7000,
            0x9000,
            0x1000,
            0xa000,
            16,
            32,
            u.entry,
            0x4000,
            if policy.is_some() { 0x10000 } else { 0xc000 },
            if protected { 1 } else { 41 },
            0x1234,
        ],
    );
    rom.extend_from_slice(&k.bytes[..k.code_size as usize]);
    rom.extend_from_slice(&u.bytes[..u.code_size as usize]);
    println!(
        "AOM v{AOM_VERSION} kernel={} reset={} vector={} init={} entry={}",
        k.code_size, k.entry, v.entry, u.code_size, u.entry
    );
    rom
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
    if path.as_deref() == Some(std::ffi::OsStr::new("--shell")) {
        let rom = shell::build(&linker.bytes);
        if let Some(path) = args.next() {
            std::fs::write(path, rom).unwrap();
        } else {
            assert_eq!(rom, std::fs::read("mcpur2/evidence/shell.rom").unwrap());
        }
        return;
    }
    if path.as_deref() == Some(std::ffi::OsStr::new("--storage")) {
        let dir = args.next().map(std::path::PathBuf::from);
        let cc2 = compile_c_with_extended_ccb(
            &cc,
            include_bytes!("../../anka/userspace/system/compiler/ankacc2_stage3.c"),
        )
        .unwrap();
        let archive = storage::archive(&linker.bytes, &cc2.bytes);
        use storage::Boot::*;
        for (name, mode) in [
            ("install", Install),
            ("upgrade", Upgrade),
            ("verify", Verify),
        ] {
            let mut rom = handoff(&linker.bytes, true, Some(false), true, Some(mode));
            rom.extend_from_slice(&archive);
            let file = format!("storage-{name}.rom");
            if let Some(dir) = &dir {
                std::fs::write(dir.join(file), rom).unwrap();
            } else {
                assert_eq!(
                    rom,
                    std::fs::read(std::path::Path::new("mcpur2/evidence").join(file)).unwrap()
                );
            }
        }
        return;
    }
    if path.as_deref() == Some(std::ffi::OsStr::new("--admission")) {
        admission::build(&linker.bytes, args.next().map(std::path::PathBuf::from));
        return;
    }
    let integrated = path.as_deref() == Some(std::ffi::OsStr::new("--integrated"));
    let policy = match path.as_deref().and_then(|p| p.to_str()) {
        Some("--schedule" | "--integrated") => Some(false),
        Some("--immediate") => Some(true),
        _ => None,
    };
    let protected = policy.is_some() || path.as_deref() == Some(std::ffi::OsStr::new("--fabric"));
    if protected || path.as_deref() == Some(std::ffi::OsStr::new("--handoff")) {
        let rom = handoff(&linker.bytes, protected, policy, integrated, None);
        if let Some(file) = args.next() {
            std::fs::write(file, rom).unwrap();
        } else {
            assert_eq!(
                rom,
                std::fs::read(if integrated {
                    "mcpur2/evidence/integrated.rom"
                } else if policy == Some(false) {
                    "mcpur2/evidence/schedule.rom"
                } else if policy == Some(true) {
                    "mcpur2/evidence/immediate.rom"
                } else if protected {
                    "mcpur2/evidence/fabric.rom"
                } else {
                    "mcpur2/evidence/handoff.rom"
                })
                .unwrap()
            );
        }
        assert!(args.next().is_none());
        return;
    }
    if path.as_deref() == Some(std::ffi::OsStr::new("--rust-pair")) {
        let dir = std::path::PathBuf::from(args.next().expect("CLIF directory"));
        assert!(args.next().is_none());
        let caller = std::fs::read_to_string(dir.join("caller.clif")).unwrap();
        let leaf = std::fs::read_to_string(dir.join("bump.clif")).unwrap();
        let rom = output::rust_pair(&linker.bytes, &caller, &leaf);
        std::fs::write(dir.join("rust-pair.rom"), rom).unwrap();
        return;
    }
    if path.as_deref() == Some(std::ffi::OsStr::new("--rust-call")) {
        let cc2 = compile_c_with_extended_ccb(
            &cc,
            include_bytes!("../../anka/userspace/system/compiler/ankacc2_stage3.c"),
        )
        .unwrap();
        let c = anka::anka64::dev_compiler::compile_c_to_aom_stage3(
            &cc2.bytes,
            include_bytes!("../mcpur2/examples/bump.c"),
        )
        .unwrap();
        let rom = output::rust_call(&linker.bytes, &c.bytes);
        if let Some(file) = args.next() {
            std::fs::write(file, rom).unwrap();
        } else {
            assert_eq!(rom, std::fs::read("mcpur2/evidence/rust-call.rom").unwrap());
        }
        return;
    }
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
            let (user, service) = self::policy(allowed);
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

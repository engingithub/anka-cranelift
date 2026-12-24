use super::{
    boot_linked,
    schedule::{NAME, PARAMS},
    typed_module, Frame,
};
use anka::anka64::{
    ankald_bridge,
    aom::AomModule,
    core::StepResult,
    desc::Sem,
    isa::{decode, disassemble, Asm64, R0, R8, SP},
    os::scheduler_reference,
};
use std::{fs, path::PathBuf};

fn caller() -> Vec<u8> {
    let mut a = Asm64::new();
    a.pframe(0);
    a.plocal(R0, 0);
    a.pwrite(R8, R0, 8);
    let site = (a.here() * 4) as u64;
    a.call(0);
    a.punframe();
    a.ret();
    typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[(NAME, site)],
        &[],
        PARAMS,
    )
    .unwrap()
}

#[test]
fn linked_scheduler() {
    let out = PathBuf::from(std::env::var_os("ANKA_SCHEDULE_DIR").unwrap());
    let binary = fs::read(out.join("is_schedulable.aom")).unwrap();
    let module = AomModule::parse(&binary).unwrap();
    assert_eq!(module.symbols.len(), 1);
    let symbol = &module.symbols[0];
    assert!(
        symbol.is_export()
            && symbol.name == NAME
            && symbol.parameter_types == PARAMS
            && symbol.return_type == 1
    );
    let mut listing = String::new();
    for (i, w) in module.code.chunks_exact(4).enumerate() {
        let op = decode(u32::from_le_bytes(w.try_into().unwrap()));
        assert!(!op.is_illegal() && op.desc.semantics != Sem::Nop);
        listing += &format!("{:04x}  {:08x}  {}\n", 4 * i, op.raw, disassemble(&op));
    }
    fs::write(out.join("is_schedulable.asm"), listing).unwrap();
    let main = caller();
    fs::write(out.join("schedule-caller.aom"), &main).unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let top = Frame::independent().stack_top() + Frame::fixture().size_bytes();
    let mut traces = String::new();
    for reverse in [true, false] {
        let (left, right, name) = if reverse {
            (&binary, &main, "predicate-first")
        } else {
            (&main, &binary, "process-first")
        };
        let image = ankald_bridge::link_pair(&linker, left, right).unwrap();
        assert_eq!(image.code_size, 204);
        assert_eq!(image.lit_start, 208);
        let entry = image.entry;
        assert_eq!(entry, if reverse { 180 } else { 0 });
        let leaf = if reverse { 0 } else { 24 };
        if reverse {
            assert_eq!(image.bytes[..180], module.code[..]);
        }
        fs::write(out.join(format!("{name}.bin")), &image.bytes).unwrap();
        let mut oracle = boot_linked(top, &image).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for n in 0..512u64 {
            let mut b = [0u8; 8];
            b[0] = (n & 3) as u8;
            for i in 1..8 {
                b[i] = ((n >> (i + 1)) & 1) as u8;
            }
            let word = u64::from_le_bytes(b);
            let expected = scheduler_reference(&mut oracle.processes[0], word) as u64;
            assert_eq!(expected, u64::from(n == 0));
            let mut k = boot_linked(top, &image).unwrap();
            let c = &mut k.processes[0].core;
            c.r[R8 as usize] = word;
            let mut trace = vec![];
            while c.pc != entry + 20 {
                assert!(trace.len() < 60);
                trace.push(c.pc.to_string());
                if (leaf..leaf + 180).contains(&c.pc) {
                    seen.insert(c.pc);
                }
                let step = c.step(&mut k.fabric);
                assert!(
                    matches!(step, StepResult::Continue),
                    "{name} {n}: {step:?} pc={}",
                    c.pc
                );
            }
            assert_eq!(c.r[0], expected);
            assert_eq!(c.frame_observation().unwrap().1, 0);
            assert_eq!(c.r[SP as usize], top);
            traces += &format!("{name} {word} {expected} {}\n", trace.join(","));
        }
        assert_eq!(seen.len(), 45);
        // Reuse the positive path and erase authority without changing
        // either pointer word. Each field read must fail at its own PC.
        let mut faults = 0;
        for pc in seen {
            let i = pc as usize;
            let op = decode(u32::from_le_bytes(
                image.bytes[i..i + 4].try_into().unwrap(),
            ));
            if op.desc.semantics != Sem::PointerRead {
                continue;
            }
            let mut k = boot_linked(top, &image).unwrap();
            let c = &mut k.processes[0].core;
            c.r[R8 as usize] = 0;
            for _ in 0..60 {
                if c.pc == pc {
                    break;
                }
                assert!(matches!(c.step(&mut k.fabric), StepResult::Continue));
            }
            assert_eq!(c.pc, pc);
            let pair = op.rs1 as usize;
            assert_ne!(c.frame_observation().unwrap().0 & (1 << (pair / 2)), 0);
            c.write_register(pair, c.r[pair]);
            let before = (c.r, c.frame_observation());
            let (obj, off) = c.address_map.resolve(top - 4096).unwrap();
            let addr = k.fabric.translate(obj, off).unwrap();
            let stack = k.fabric.read_physical(addr, 4096).to_vec();
            let fault = c.step(&mut k.fabric);
            assert!(
                matches!(fault,StepResult::Fault(ref f) if f.pc==Some(pc) && f.reason==anka::anka64::state::FaultReason::ControlFlowViolation)
            );
            assert_eq!(c.pc, pc);
            assert_eq!(before, (c.r, c.frame_observation()));
            assert_eq!(stack, k.fabric.read_physical(addr, 4096));
            faults += 1;
        }
        assert_eq!(faults, 8);
        println!(
            "PASS: {name} all 512 Rust oracle results, all 45 instructions, frame retirement and 8 tag faults"
        );
    }
    fs::write(out.join("schedule.tsv"), traces).unwrap();
}

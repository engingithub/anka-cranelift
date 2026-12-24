// The test adapter is built only in the isolated C03 test package.
use super::{advance, boot_linked, typed_module, wait, Frame};
use anka::anka64::{
    ankald_bridge,
    aom::AomModule,
    core::StepResult,
    desc::Sem,
    isa::{decode, Asm64, R0, R2, R4, R5, R6, R8, R9, SP},
    os::{wait_reference, ProcessResult},
};

fn caller() -> (Vec<u8>, u64, u64) {
    let mut a = Asm64::new();
    a.pframe(0);
    // Input scalars R8 and R9 are supplied by the test, never pointer bits.
    a.plocal(R0, 0);
    a.pwrite(R8, R0, 8);
    a.movi(R4, 8);
    a.padd(R6, R0, R4);
    a.pwrite(R9, R6, 8);
    a.plocal(R2, 2);
    a.movi(R5, 77);
    a.pwrite(R5, R2, 8);
    let site = (a.here() * 4) as u64;
    a.call(0);
    a.plocal(R2, 2);
    a.pread(R5, R2, 8);
    a.punframe();
    let stop = (a.here() * 4) as u64;
    a.ret();
    let object = typed_module(
        &a.to_bytes(),
        &Frame::independent(),
        "main",
        &[(wait::NAME, site)],
        &[],
        wait::PARAMS,
    )
    .unwrap();
    (object, site, stop)
}

#[test]
fn linked_wait_result() {
    let path = std::env::var_os("ANKA_WAIT_DIR").unwrap();
    let bytes = std::fs::read(std::path::Path::new(&path).join("encode_wait_result.aom")).unwrap();
    let parsed = AomModule::parse(&bytes).unwrap();
    assert_eq!(parsed.symbols.len(), 1);
    let export = &parsed.symbols[0];
    assert_eq!(export.name, wait::NAME);
    assert!(export.is_export());
    assert_eq!(export.parameter_types, wait::PARAMS);
    assert_eq!(export.return_type, 1);
    let mut listing = String::new();
    for (i, word) in parsed.code.chunks_exact(4).enumerate() {
        let insn = decode(u32::from_le_bytes(word.try_into().unwrap()));
        assert!(!insn.is_illegal());
        assert_ne!(insn.desc.semantics, Sem::Nop);
        listing.push_str(&format!(
            "{:04x}  {:08x}  {}\n",
            4 * i,
            insn.raw,
            anka::anka64::isa::disassemble(&insn)
        ));
    }
    let linker = ankald_bridge::bootstrap().unwrap();
    std::fs::write(
        std::path::Path::new(&path).join("encode_wait_result.asm"),
        listing,
    )
    .unwrap();
    let (main, site, stop) = caller();
    let top = Frame::independent().stack_top() + Frame::fixture().size_bytes();
    for reverse in [false, true] {
        let (left, right) = if reverse {
            (&bytes, &main)
        } else {
            (&main, &bytes)
        };
        let image = ankald_bridge::link_pair(&linker, left, right).unwrap();
        let child = if reverse {
            0
        } else {
            AomModule::parse(&main).unwrap().code.len() as u64
        };
        for (d, payload) in [
            (0, 0),
            (0, 42),
            (0, 1 << 63),
            (0, u64::MAX),
            (1, 99),
            (2, 99),
            (3, 99),
            (4, 0),
            (1 << 32, 0),
            (u64::MAX, 0),
        ] {
            let mut k = boot_linked(top, &image).unwrap();
            let cpu = &mut k.processes[0].core;
            let fabric = &mut k.fabric;
            cpu.r[R8 as usize] = d;
            cpu.r[R9 as usize] = payload;
            let mut called = false;
            for _ in 0..80 {
                if cpu.pc == image.entry + stop {
                    break;
                }
                if cpu.pc == image.entry + site {
                    advance(cpu, fabric, child).unwrap();
                    called = true;
                } else {
                    let pc = cpu.pc;
                    let result = cpu.step(fabric);
                    assert!(matches!(result, StepResult::Continue), "pc={pc} {result:?}");
                }
            }
            assert!(called);
            assert_eq!(cpu.pc, image.entry + stop);
            assert_eq!(cpu.frame_observation().unwrap().1, 0);
            assert_eq!(cpu.r[SP as usize], top);
            let expected = match d {
                0 => wait_reference(&ProcessResult::Exited(payload)),
                1 => wait_reference(&ProcessResult::SupervisorFault),
                2 => wait_reference(&ProcessResult::ProtectionFault),
                3 => wait_reference(&ProcessResult::Forced),
                _ => (u64::MAX, 77),
            };
            assert_eq!((cpu.r[0], cpu.r[R5 as usize]), expected);
        }
        println!("PASS: reverse={reverse}, all variants, boundary exit codes, invalid inputs and frame retirement");
    }
}

#[test]
fn lost_pointer_tags_fault_before_access() {
    use anka::anka64::state::FaultReason;
    let path = std::env::var_os("ANKA_WAIT_DIR").unwrap();
    let bytes = std::fs::read(std::path::Path::new(&path).join("encode_wait_result.aom")).unwrap();
    let linker = ankald_bridge::bootstrap().unwrap();
    let (main, _, _) = caller();
    let image = ankald_bridge::link_pair(&linker, &main, &bytes).unwrap();
    let child = AomModule::parse(&main).unwrap().code.len() as u64;
    let top = Frame::independent().stack_top() + Frame::fixture().size_bytes();
    for (op, pair) in [
        (Sem::PointerRead, R0),
        (Sem::PointerRead, R6),
        (Sem::PointerWrite, R2),
    ] {
        let mut k = boot_linked(top, &image).unwrap();
        let cpu = &mut k.processes[0].core;
        cpu.r[R8 as usize] = 0;
        cpu.r[R9 as usize] = 42;
        let fabric = &mut k.fabric;
        let (obj, offset) = cpu.address_map.resolve(top - 4096).unwrap();
        let physical = fabric.translate(obj, offset).unwrap();
        let mut observed = false;
        for _ in 0..60 {
            let pc = cpu.pc as usize;
            let insn = decode(u32::from_le_bytes(
                image.bytes[pc..pc + 4].try_into().unwrap(),
            ));
            if cpu.pc >= child && insn.desc.semantics == op && insn.rs1 == pair {
                let before = cpu.r;
                let (tags, depth) = cpu.frame_observation().unwrap();
                assert_eq!(depth, 2);
                let mask = 1 << (pair / 2);
                assert_ne!(tags & mask, 0);
                // Leave the address words unchanged but drop the authority.
                cpu.write_register(pair as usize, before[pair as usize]);
                let stack = fabric.read_physical(physical, 4096).to_vec();
                let result = cpu.step(fabric);
                assert!(
                    matches!(&result,StepResult::Fault(f) if f.reason==FaultReason::ControlFlowViolation && f.pc==Some(pc as u64)),
                    "{result:?}"
                );
                assert_eq!(cpu.pc, pc as u64);
                assert_eq!(cpu.r, before);
                assert_eq!(cpu.frame_observation(), Some((tags & !mask, depth)));
                assert_eq!(fabric.read_physical(physical, 4096), stack);
                observed = true;
                break;
            }
            assert!(matches!(cpu.step(fabric), StepResult::Continue));
        }
        assert!(observed);
    }
}

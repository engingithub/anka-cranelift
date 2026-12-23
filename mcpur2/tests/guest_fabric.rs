use mcpur2::boot::entry::{Cause, DevelopmentBoard, Failure, Machine, Phase};
const ROM: &[u8] = include_bytes!("../evidence/fabric.rom");
const K: usize = 176;
const U: usize = K + 256;
fn board() -> DevelopmentBoard {
    DevelopmentBoard {
        devices: 31,
        ..Default::default()
    }
}
fn patch(bytes: &mut [u8], offset: usize, word: u32) {
    bytes[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
}
fn run_to(m: &mut Machine, pc: u64) {
    for _ in 0..100 {
        m.deliver_pending().unwrap();
        if m.phase() == Phase::User && m.active().unwrap().0.pc == pc {
            return;
        }
        m.step().unwrap();
    }
    panic!("did not reach {pc}");
}
fn launch(bytes: &[u8]) -> Machine {
    board().reset(bytes).unwrap().enter(64).unwrap().1
}

#[test]
fn spill_through_trap() {
    let (trace, mut m) = board().reset(ROM).unwrap().enter(64).unwrap();
    assert_eq!(
        trace
            .iter()
            .filter_map(|t| t.store)
            .filter_map(|(a, v)| (a == 0x9058).then_some(v))
            .collect::<Vec<_>>(),
        [257, 258, 259, 260, 261, 513, 514, 515]
    );
    m.step().unwrap();
    assert_eq!(m.deliver_pending(), Ok(Some(Cause::Timer)));
    let (h, c) = m.saved().unwrap();
    assert_eq!(
        (h.code_generation, h.stack_generation, c.registers[15]),
        (2, Some(2), 0x1fe0)
    );
    run_to(&mut m, 32);
    assert_eq!(
        &m.user_stack().unwrap()[0xff0..0xff8],
        &0x200000001u64.to_le_bytes()
    );
    m.step().unwrap();
    let (h, c) = m.saved().unwrap();
    assert_eq!(h.cause, Cause::Trap(7));
    assert!(!c.tagged(2) && c.tagged(4));
    assert!(!m.active().unwrap().0.tagged(4));
    run_to(&mut m, 36);
    let c = m.active().unwrap().0;
    assert!(c.tagged(4) && !c.tagged(2));
    assert_eq!(c.registers[0], 2);
    m.step().unwrap();
    assert!(m.active().unwrap().0.tagged(2));
    run_to(&mut m, 52);
    let c = m.active().unwrap().0;
    assert_eq!(
        (c.registers[0], c.registers[13], c.registers[15]),
        (42, 0, 8192)
    );
    assert!(!c.tagged(2) && !c.tagged(4));
    assert!(m.user_stack().unwrap().iter().all(|b| *b == 0));
    assert_eq!(m.step().unwrap().after, Phase::Halted);
}

#[test]
fn no_implicit_map_or_device_upgrade() {
    assert!(DevelopmentBoard::default().reset(ROM).is_err());
    assert!(board()
        .reset(include_bytes!("../evidence/handoff.rom"))
        .is_err());
    for (pc, op) in [
        (0xa0, 0x58800201),
        (0xa8, 0x58800101),
        (0xa8, 0x58800103),
        (0xb8, 0x58800105),
        (0xc8, 0x58800101),
        (0xdc, 0x58800000),
    ] {
        let mut b = ROM.to_vec();
        patch(&mut b, K + pc, op);
        assert!(board().reset(&b).unwrap().enter(64).is_err(), "{pc}");
    }
}

#[test]
fn reject_wrong_kind_or_scope() {
    for (pc, op) in [
        (4, 0xb0000001),  // no such manifest
        (8, 0xb4c00000),  // odd register pair
        (8, 0xb4800002),  // unknown local
        (16, 0x84009058), // supervisor command from user
        (16, 0x843ffff8), // scalar stack alias
        (16, 0xb8000000), // early unframe
        (16, 0x98800000), // PMOV from untagged zero words
        (16, 0x58c00000), // same bits written to high lane destroy the tag
        (20, 0xad900003), // payload access through typed spill cell
        (24, 0xa4900010), // one past spill
        (24, 0xa4900008), // split spill
        (24, 0xa4900001), // unaligned
        (24, 0xa493fff0), // before cell
        (24, 0xa0900000), // no stored pointer
        (36, 0xa0900010), // load crosses end
        (40, 0x60008000), // tagged pair used as integer operand
        (48, 0xf8000000), // skip frame retirement
    ] {
        let mut b = ROM.to_vec();
        patch(&mut b, U + pc, op);
        let mut m = launch(&b);
        for _ in 0..60 {
            m.deliver_pending().unwrap();
            let before = m.user_stack().unwrap().to_vec();
            let at = m.active().unwrap().0.pc;
            if m.step().is_err() {
                assert_eq!(m.user_stack().unwrap(), before);
                assert_eq!(
                    at,
                    if pc == 16 && op == 0x58c00000 {
                        20
                    } else {
                        pc as u64
                    }
                );
                break;
            }
        }
        assert_eq!(
            m.phase(),
            Phase::Quarantine(Failure::Authority),
            "{pc:x} {op:x}"
        );
    }
}

#[test]
fn result_lane_removes_authority() {
    // PLOCAL R0 is live at capture. ERET exports R0=2, never a pointer.
    let mut b = ROM.to_vec();
    patch(&mut b, U + 28, 0xb4000000);
    let mut m = launch(&b);
    run_to(&mut m, 32);
    assert!(m.active().unwrap().0.tagged(0));
    run_to(&mut m, 36);
    assert!(!m.active().unwrap().0.tagged(0));
}

#[test]
fn service_revocation_quarantines_saved_event() {
    let mut b = ROM.to_vec();
    // R1 already addresses the event aperture. Revoke the current map
    // in the trap handler, then try ERET against the old saved event.
    patch(&mut b, K + 52, 0x58000204);
    patch(&mut b, K + 56, 0x84040038);
    patch(&mut b, K + 60, 0xe8000000);
    let mut m = launch(&b);
    run_to(&mut m, 32);
    m.step().unwrap();
    let captured = m.saved().unwrap().0;
    for _ in 0..10 {
        m.step().unwrap();
    }
    assert!(m.step().is_err());
    assert_eq!(m.saved().unwrap().0, captured);
    assert!(m.active().is_none());
}

#[test]
fn arithmetic_respects_local_width_and_alignment() {
    for width in 0..4 {
        let size = 1 << width;
        for delta in [0, 1, 8, 15, 16, 17, 0x3ffff] {
            let mut bytes = ROM.to_vec();
            // MOVI R6,delta. PADD R2,R2,R6. PREAD R8,R2,width.
            patch(&mut bytes, U + 16, 0x59800000 | delta);
            patch(&mut bytes, U + 20, 0x9c898000);
            patch(&mut bytes, U + 24, 0xaa080000 | width);
            let mut m = launch(&bytes);
            run_to(&mut m, 20);
            let add = m.step();
            if delta > 16 {
                assert_eq!(add, Err(Failure::Authority));
                continue;
            }
            assert!(add.is_ok());
            let read = m.step();
            assert_eq!(
                read.is_ok(),
                delta + size <= 16 && delta % size == 0,
                "{width} {delta}"
            );
        }
    }
}

#[test]
fn move_carries_kind_and_scalar_export_cannot_read_pointer() {
    let mut b = ROM.to_vec();
    patch(&mut b, U + 28, 0x98080000); // PMOV R0,R2
    patch(&mut b, K + 52, 0x80040008); // LD R0,[R1+8] tries to read a tagged argument
    let mut m = launch(&b);
    run_to(&mut m, 32);
    assert!(m.active().unwrap().0.tagged(0));
    m.step().unwrap();
    for _ in 0..8 {
        m.step().unwrap();
    }
    assert_eq!(m.step(), Err(Failure::Authority));
    assert!(m.saved().unwrap().1.tagged(0));
}

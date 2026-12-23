use mcpur2::boot::entry::{
    rom::{Error, Rom},
    Cause, DevelopmentBoard, Phase,
};
const ROM: &[u8] = include_bytes!("../evidence/handoff.rom");
const K: usize = 176;
const INIT: usize = K + 192;

fn field(offset: usize, value: u64) -> Vec<u8> {
    let mut bytes = ROM.to_vec();
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    bytes
}
fn patch(offset: usize, word: u32) -> Vec<u8> {
    let mut bytes = ROM.to_vec();
    bytes[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
    bytes
}

#[test]
fn two_cold_boot_patterns_and_timer() {
    let mut previous = None;
    for fill in [0xa5, 0x5a] {
        let board = DevelopmentBoard {
            ram_fill: fill,
            ..Default::default()
        };
        let (mut trace, mut m) = board.reset(ROM).unwrap().enter(48).unwrap();
        let expected = [41u64, 0x1234, 0, 0, 0, 0]
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(m.kernel_data().unwrap(), expected);
        assert_eq!(trace[3].instruction.write, Some((15, 0x4000)));
        let writes = trace.iter().filter_map(|t| t.store).collect::<Vec<_>>();
        assert_eq!(
            writes,
            [
                (0xa000, 41),
                (0xa008, 0x1234),
                (0xa010, 0),
                (0xa018, 0),
                (0xa020, 0),
                (0xa028, 0),
                (0x9050, 0),
                (0x9000, 0x2000),
                (0x9008, 7),
                (0x9038, 1),
                (0x9010, 4)
            ]
        );
        assert_eq!(m.deliver_pending(), Ok(None));
        trace.push(m.step().unwrap());
        assert_eq!(m.deliver_pending(), Ok(Some(Cause::Timer)));
        let (header, _) = m.saved().unwrap();
        assert_eq!((header.handler.trap_pc, header.return_pc), (0, 8));
        assert!(!m.active().unwrap().1);
        for _ in 0..10 {
            trace.push(m.step().unwrap());
        }
        assert_eq!(m.phase(), Phase::User);
        assert_eq!(m.kernel_data().unwrap()[16], 1);
        assert_eq!(m.active().unwrap().0.registers[0], 0);
        assert_eq!(m.deliver_pending(), Ok(None));
        trace.push(m.step().unwrap());
        assert_eq!(m.saved().unwrap().0.cause, Cause::Trap(7));
        for _ in 0..12 {
            trace.push(m.step().unwrap());
        }
        let (cpu, enabled) = m.active().unwrap();
        assert!(enabled);
        assert_eq!((cpu.pc, cpu.registers[0]), (12, 42));
        trace.push(m.step().unwrap());
        assert_eq!(trace.len(), 73);
        assert_eq!(m.phase(), Phase::Halted);
        if let Some(prior) = previous {
            assert_eq!(trace, prior);
        }
        previous = Some(trace);
    }
}

#[test]
fn guest_copies_seed_and_observes_real_expiry() {
    let bytes = field(160, 70);
    let (_, mut m) = DevelopmentBoard::default()
        .reset(&bytes)
        .unwrap()
        .enter(48)
        .unwrap();
    for _ in 0..24 {
        m.deliver_pending().unwrap();
        m.step().unwrap();
    }
    assert_eq!(m.active().unwrap().0.registers[0], 71);
    // Change only the guest timer interval. The syscall now sees zero ticks.
    let bytes = patch(K + 0xb0, 0x58800064);
    let (_, mut m) = DevelopmentBoard::default()
        .reset(&bytes)
        .unwrap()
        .enter(48)
        .unwrap();
    for _ in 0..14 {
        assert_eq!(m.deliver_pending(), Ok(None));
        m.step().unwrap();
    }
    assert_eq!(m.kernel_data().unwrap()[16], 0);
    assert_eq!(m.active().unwrap().0.registers[0], 41);
}

#[test]
fn board_authority_is_external() {
    assert!(Rom::reset(ROM).is_err());
    assert!(DevelopmentBoard {
        devices: 7,
        ..Default::default()
    }
    .reset(&field(56, 7))
    .is_err());
    assert!(DevelopmentBoard::default()
        .reset(include_bytes!("../evidence/boot.rom"))
        .is_err());
    for (epoch, devices) in [(0, 15), (2, 15), (1, 7), (1, 14), (1, 31)] {
        let board = DevelopmentBoard {
            epoch,
            devices,
            ..Default::default()
        };
        assert!(board.reset(ROM).is_err());
    }
    for (i, n) in [(40, 2), (48, 0), (48, 2), (56, 7), (56, 31)] {
        assert!(DevelopmentBoard::default().reset(&field(i, n)).is_err());
    }
}

#[test]
fn reject_map_and_image_before_reset() {
    for n in 0..ROM.len() {
        assert!(DevelopmentBoard::default().reset(&ROM[..n]).is_err());
    }
    let mut long = ROM.to_vec();
    long.push(0);
    assert!(DevelopmentBoard::default().reset(&long).is_err());
    for (i, v) in [
        (0, 0),
        (8, 0),
        (8, u64::MAX),
        (16, 72),
        (24, 4),
        (24, 192),
        (32, 12),
        (64, 0),
        (72, 0x2000),
        (80, 0x3000),
        (88, 0x8000),
        (96, 0x7000),
        (104, 0),
        (112, 0x9000),
        (112, u64::MAX),
        (120, 0),
        (128, u64::MAX),
        (136, 8),
        (136, 16),
        (144, 0x3000),
        (152, 0xbfff),
    ] {
        assert!(
            DevelopmentBoard::default().reset(&field(i, v)).is_err(),
            "offset {i}"
        );
    }
    // Matching a board-declared offset cannot bypass image bounds.
    let board = DevelopmentBoard {
        init_pc: 16,
        ..Default::default()
    };
    assert!(board.reset(&field(136, 16)).is_err());
}

#[test]
fn startup_must_establish_stack_sections_and_vector() {
    for (pc, op) in [
        (0x54, 0x58000000), // skip establishing SP
        (0x64, 0x808c0000), // read uninitialized RAM
        (0x68, 0x848c0001), // misaligned copy
        (0x68, 0x848c0030), // past section end
        (0x68, 0x84980000), // overwrite read-only table
        (0x84, 0x58800000), // omit BSS stores
        (0x98, 0x58800004), // substitute vector
        (0x9c, 0x58800000), // arm timer without vector
        (0xa0, 0x84840050), // reinstall vector
        (0xb4, 0x84840018), // stage unauthorized peer
        (0xb8, 0x58800008), // substitute valid but wrong init PC
    ] {
        let rom = DevelopmentBoard::default()
            .reset(&patch(K + pc, op))
            .unwrap();
        let result = rom.enter_observed(
            100,
            |_| true,
            |t| {
                assert_ne!(t.after, Phase::User);
                if pc <= 0x9c {
                    assert!(
                        !matches!(t.store, Some((0x9050 | 0x9038, _))),
                        "unexpected vector or timer publication at {pc:x}"
                    );
                }
            },
        );
        assert!(
            matches!(result, Err(Error::Device | Error::Entry)),
            "pc {pc:x}"
        );
    }
}

#[test]
fn user_cannot_access_handoff_or_kernel_data() {
    for address in [0x9050, 0x9100, 0xa000, 0xa010] {
        for op in [0x80000000, 0x84000000] {
            let (_, mut m) = DevelopmentBoard::default()
                .reset(&patch(INIT + 4, op | address))
                .unwrap()
                .enter(48)
                .unwrap();
            let before = m.kernel_data().unwrap().to_vec();
            assert!(m.step().is_err());
            assert_eq!(m.kernel_data().unwrap(), before);
            assert!(m.saved().is_none());
        }
    }
}

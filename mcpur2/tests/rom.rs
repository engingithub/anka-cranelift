//! Exercise only the public board interface and the actual linked ROM.
use mcpur2::{
    boot::{
        entry::{
            rom::{Error, Rom, MAX_ROM},
            Failure, Phase,
        },
        BootError, SP,
    },
    cpu::{Flags, Stop},
};

const BYTES: &[u8] = include_bytes!("../evidence/boot.rom");
const K: usize = 40;
const U: usize = K + 40;
fn change(at: usize, word: u32) -> Vec<u8> {
    let mut bytes = BYTES.to_vec();
    bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
    bytes
}

#[test]
fn linked_round_trip() {
    let (trace, mut m) = Rom::reset(BYTES).unwrap().enter(7).unwrap();
    assert_eq!(trace.len(), 7);
    assert_eq!(trace[0].instruction.address, 0x100c);
    assert!(trace[..6].iter().all(|t| t.after == Phase::Reset));
    assert_eq!(trace[6].after, Phase::User);
    assert_eq!(
        trace.iter().filter_map(|t| t.store).collect::<Vec<_>>(),
        [(0x9000, 0x2000), (0x9008, 7), (0x9010, 4)]
    );
    let (cpu, enabled) = m.active().unwrap();
    let mut regs = [0; 16];
    regs[SP] = 0x2000;
    assert_eq!(cpu.registers, regs);
    assert_eq!(cpu.flags, Flags::default());
    assert!(enabled && m.saved().is_none());
    assert!(m.user_stack().unwrap().iter().all(|b| *b == 0));
    assert_eq!(cpu.pc, 4);
    for (physical, phase) in [
        (0x5004, Phase::Vector),
        (0x1000, Phase::Service),
        (0x1004, Phase::Service),
        (0x1008, Phase::User),
    ] {
        let t = m.step().unwrap();
        assert_eq!((t.instruction.address, t.after), (physical, phase));
    }
    assert!(m.saved().is_none());
    assert_eq!(m.step().unwrap().instruction.write, Some((0, 42)));
    assert_eq!(m.step().unwrap().after, Phase::Halted);
}

#[test]
fn guest_controls_entry() {
    // Change only the MOVI that supplies the commit value.
    let (_, mut m) = Rom::reset(&change(K + 32, 0x58800000))
        .unwrap()
        .enter(7)
        .unwrap();
    assert_eq!(m.active().unwrap().0.pc, 0);
    assert_eq!(m.step().unwrap().after, Phase::Halted);
    let (_, m) = Rom::reset(&change(K + 16, 0x58801800))
        .unwrap()
        .enter(7)
        .unwrap();
    assert_eq!(m.active().unwrap().0.registers[SP], 0x1800);
    assert_eq!(
        Rom::reset(&change(K + 36, 0xf8000000))
            .unwrap()
            .enter(7)
            .err(),
        Some(Error::Halted)
    );
    for budget in 0..7 {
        assert_eq!(
            Rom::reset(BYTES).unwrap().enter(budget).err(),
            Some(Error::Budget)
        );
    }
}

#[test]
fn malformed_rom_fails_before_reset() {
    for end in 0..BYTES.len() {
        assert!(Rom::reset(&BYTES[..end]).is_err());
    }
    let mut trailing = BYTES.to_vec();
    trailing.push(0);
    assert!(Rom::reset(&trailing).is_err());
    assert!(Rom::reset(&vec![0; MAX_ROM + 1]).is_err());
    for (at, value) in [
        (0, 0),
        (8, 0),
        (8, 39),
        (32, 0),
        (32, 17),
        (8, u64::MAX),
        (32, u64::MAX),
    ] {
        let mut bytes = BYTES.to_vec();
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
        assert_eq!(
            Rom::reset(&bytes).err(),
            Some(Error::Boot(BootError::Image))
        );
    }
    for (at, reason) in [(16, BootError::ResetPc), (24, BootError::TrapPc)] {
        for value in [2, 40, u32::MAX] {
            assert_eq!(
                Rom::reset(&change(at, value)).err(),
                Some(Error::Boot(reason))
            );
        }
    }
}

#[test]
fn reset_rejects_bad_device_writes() {
    for (offset, word, reason) in [
        (12, 0x58409001, Error::Device), // unmapped MMIO
        (16, 0x58801000, Error::Stack),
        (16, 0x58802001, Error::Stack),
        (20, 0x84840010, Error::Device), // commit before configuration
        (24, 0x58800100, Error::Device),
        (28, 0x84840000, Error::Device), // duplicate SP
        (32, 0x58800002, Error::Entry),
        (32, 0x58800010, Error::Entry),
        (36, 0xe8000000, Error::Instruction(0xe8000000)),
    ] {
        assert_eq!(
            Rom::reset(&change(K + offset, word))
                .unwrap()
                .enter(7)
                .err(),
            Some(reason)
        );
    }
}

#[test]
fn user_cannot_relaunch() {
    let store = 0x84840010;
    let (_, mut m) = Rom::reset(&change(U + 4, store)).unwrap().enter(7).unwrap();
    assert_eq!(
        m.step(),
        Err(Failure::User(Stop::UnsupportedInstruction(store)))
    );
    assert!(m.active().is_none());
}

#[test]
fn cli_uses_one_budget() {
    let run = |budget: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_mcpur2"))
            .args(["--rom", "evidence/boot.rom", "--budget", budget])
            .output()
            .unwrap()
    };
    for budget in ["0", "6", "7", "12"] {
        assert_eq!(run(budget).status.code(), Some(3));
    }
    let output = run("13");
    assert!(output.status.success());
    assert_eq!(output.stdout, include_bytes!("../evidence/boot.txt"));
}

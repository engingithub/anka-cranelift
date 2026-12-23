use mcpur2::{
    cpu::{Cpu, Flags, Stop, SMOKE},
    Access, Fabric, Fault, Image, Port,
};
use std::process::Command;

fn code(words: &[u32]) -> Fabric {
    let image: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    Fabric::sealed_code(&image).unwrap()
}

#[test]
fn sealed_image_has_no_synthetic_authority() {
    assert_eq!(Fabric::sealed_code(&[]), Err(Fault::Range));
    assert_eq!(Fabric::sealed_code(&[0; 4097]), Err(Fault::Range));
    assert!(Fabric::sealed_code(&[0; 4096]).is_ok());
    let mut f = Fabric::sealed_code(&SMOKE).unwrap();
    assert_eq!(f.images()[0].data, SMOKE);
    assert!(f.images()[0].initialized.iter().all(|v| *v));
    assert!(!f.images()[0].tags.contains(&true));
    assert_eq!(f.images()[1], Image::clean(SMOKE.len()));
    for p in [Port::Cpu, Port::Dma] {
        assert_eq!(f.issue(p, 1, Access::Write, 0, 4), Err(Fault::Denied));
    }
}

#[test]
fn smoke_runs_through_fabric_once() {
    let mut f = Fabric::sealed_code(&SMOKE).unwrap();
    let mut cpu = Cpu::new(0, 1);
    let report = cpu.run(&mut f, 3);
    assert_eq!(report.stop, Stop::Halted);
    assert_eq!(
        (cpu.registers[0], cpu.pc, cpu.flags),
        (42, 8, Flags::default())
    );
    assert_eq!(&cpu.registers[1..], &[0; 15]);
    assert_eq!(report.steps.len(), 3);
    for (i, step) in report.steps.iter().enumerate() {
        assert_eq!(step.pc, 4 * i as u64);
        assert_eq!(step.address, 0x1000 + 4 * i);
        assert_eq!(step.ticket, i as u64 + 1);
        assert_eq!(step.word, [0x58000028, 0x40000002, 0xf8000000][i]);
    }
    assert_eq!(f.ticket(Port::Cpu), None);
    let prior = f.clone();
    let again = cpu.run(&mut f, 10);
    assert_eq!(again.stop, Stop::Halted);
    assert!(again.steps.is_empty());
    assert_eq!(f, prior);
}

#[test]
fn budget_never_fetches_the_next_word() {
    let mut f = Fabric::sealed_code(&SMOKE).unwrap();
    let prior = f.clone();
    let mut cpu = Cpu::new(0, 1);
    assert_eq!(cpu.run(&mut f, 0).stop, Stop::BudgetExhausted);
    assert_eq!(f, prior);
    assert_eq!(cpu.run(&mut f, 2).stop, Stop::BudgetExhausted);
    assert_eq!((cpu.pc, cpu.registers[0]), (8, 42));
    let last = cpu.run(&mut f, 1);
    assert_eq!(last.stop, Stop::Halted);
    assert_eq!(last.steps[0].ticket, 3);
}

#[test]
fn fetch_faults_are_precise() {
    let mut f = Fabric::sealed_code(&SMOKE).unwrap();
    for (pc, g, reason) in [
        (2, 1, Stop::MisalignedFetch),
        (12, 1, Stop::FetchFault(Fault::Range)),
        (u64::MAX - 3, 1, Stop::FetchFault(Fault::Range)),
        (0, 2, Stop::FetchFault(Fault::Stale)),
    ] {
        let mut cpu = Cpu::new(pc, g);
        let before = cpu.clone();
        assert_eq!(cpu.run(&mut f, 1).stop, reason);
        assert_eq!(cpu, before);
        assert_eq!(f.ticket(Port::Cpu), None);
    }
    let mut cpu = Cpu::new(0, 1);
    let mut data = Fabric::new(4, false);
    assert_eq!(cpu.run(&mut data, 1).stop, Stop::FetchFault(Fault::Denied));
    let outstanding = f.issue(Port::Cpu, 1, Access::Read, 0, 1).unwrap();
    assert_eq!(cpu.run(&mut f, 1).stop, Stop::FetchFault(Fault::Busy));
    assert_eq!(f.ticket(Port::Cpu), Some(outstanding));
    let mut f = Fabric::sealed_code(&SMOKE).unwrap();
    cpu.run(&mut f, 1);
    f.revoke();
    assert_eq!(cpu.run(&mut f, 2).stop, Stop::FetchFault(Fault::Stale));
    assert_eq!((cpu.pc, cpu.registers[0]), (4, 40));
}

#[test]
fn truncated_and_unsupported_words_do_not_commit() {
    for (mut f, reason) in [
        (
            Fabric::sealed_code(&SMOKE[..7]).unwrap(),
            Stop::FetchFault(Fault::Range),
        ),
        (
            code(&[0x58000028, 0x00000000]),
            Stop::UnsupportedInstruction(0),
        ),
    ] {
        let mut cpu = Cpu::new(0, 1);
        let report = cpu.run(&mut f, 4);
        assert_eq!(report.stop, reason);
        assert_eq!(report.steps.len(), 1);
        assert_eq!((cpu.pc, cpu.registers[0]), (4, 40));
        assert_eq!(f.ticket(Port::Cpu), None);
    }
}

#[test]
fn immediate_limits_and_distinct_registers() {
    // movi r15,-131072; addi r4,r15,131071; addi r4,r4,-1; halt
    let mut f = code(&[0x5bc20000, 0x413dffff, 0x4113ffff, 0xf8000000]);
    let mut cpu = Cpu::new(0, 1);
    assert_eq!(cpu.run(&mut f, 4).stop, Stop::Halted);
    assert_eq!(cpu.registers[15], (-131072i64) as u64);
    assert_eq!(cpu.registers[4], u64::MAX - 1);
    assert_eq!(
        cpu.flags,
        Flags {
            z: false,
            n: true,
            c: true,
            v: false
        }
    );
}

#[test]
fn arithmetic_flags_survive_movi_and_halt() {
    for (input, imm, result, z, n, c, v) in [
        (u64::MAX, 1, 0, true, false, true, false),
        (i64::MAX as u64, 1, 1 << 63, false, true, false, true),
        (1 << 63, 0x3ffff, i64::MAX as u64, false, false, true, true),
    ] {
        let mut cpu = Cpu::new(0, 1);
        cpu.registers[0] = input;
        let mut f = code(&[0x40000000 | imm, 0x58400000, 0xf8000000]);
        assert_eq!(cpu.run(&mut f, 3).stop, Stop::Halted);
        assert_eq!(cpu.registers[0], result);
        assert_eq!(cpu.flags, Flags { z, n, c, v });
    }
}

#[test]
fn executable_matches_archived_smoke_and_distinguishes_stops() {
    let exe = env!("CARGO_BIN_EXE_mcpur2");
    let smoke = Command::new(exe).output().unwrap();
    assert!(smoke.status.success());
    assert_eq!(smoke.stdout, include_bytes!("../evidence/cpu-smoke.txt"));
    let budget = Command::new(exe).args(["--budget", "2"]).output().unwrap();
    assert_eq!(budget.status.code(), Some(3));
    assert!(String::from_utf8(budget.stdout)
        .unwrap()
        .contains("BudgetExhausted steps=2 PC=8 R0=42"));
    for option in ["--budget", "--unknown"] {
        assert_eq!(
            Command::new(exe)
                .arg(option)
                .output()
                .unwrap()
                .status
                .code(),
            Some(2)
        );
    }
}

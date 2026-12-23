//! The guest picks the result path. No host decision or injected result.
use mcpur2::boot::entry::{rom::Rom, Failure, Machine, Phase};
use mcpur2::cpu::Stop;

const FIRST: &[u8] = include_bytes!("../evidence/policy-1.rom");
const SECOND: &[u8] = include_bytes!("../evidence/policy-2.rom");
const K: usize = 40;
const U: usize = K + 76;

fn start(image: &[u8]) -> Machine {
    let (reset, m) = Rom::reset(image).unwrap().enter(7).unwrap();
    assert_eq!(reset[0].instruction.pc, 48);
    m
}

fn patch(bytes: &mut [u8], at: usize, word: u32) {
    bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
}

#[test]
fn only_guest_comparison_changes() {
    assert_eq!(FIRST.len(), SECOND.len());
    let differences: Vec<_> = (0..FIRST.len())
        .filter(|&i| FIRST[i] != SECOND[i])
        .collect();
    assert_eq!(differences, [K + 24]);
    for (image, expected) in [(FIRST, [41, u64::MAX]), (SECOND, [u64::MAX, 42])] {
        let mut m = start(image);
        for (i, result) in expected.into_iter().enumerate() {
            let request = i as u64 + 1;
            assert_eq!(m.step().unwrap().instruction.write, Some((0, request)));
            let mut caller = m.active().unwrap().0.clone();
            assert_eq!(m.step().unwrap().after, Phase::Vector);
            let (h, saved) = m.saved().unwrap();
            assert_eq!(saved, &caller);
            assert_eq!(
                (h.cause.code(), h.event, h.return_pc, h.user_domain),
                (7, request, caller.pc + 4, 2)
            );
            assert_ne!(h.handler.domain, h.user_domain);
            m.post_timer();
            let mut path = vec![0, 4, 8, 12, 16, 20, 24, 28];
            path.extend(if result == u64::MAX {
                [40, 44]
            } else {
                [32, 36]
            });
            for pc in path {
                assert!(!m.active().unwrap().1);
                let t = m.step().unwrap();
                assert_eq!(t.instruction.pc, pc);
                if pc == 8 {
                    assert_eq!(t.instruction.write, Some((2, 7)));
                }
                if pc == 20 {
                    assert_eq!(t.instruction.write, Some((2, request)));
                }
            }
            caller.pc += 4;
            caller.registers[0] = result;
            assert_eq!(m.phase(), Phase::User);
            assert_eq!(m.active(), Some((&caller, true)));
            assert!(m.saved().is_none() && m.timer_pending());
            assert_eq!(m.step().unwrap().instruction.write, Some((4 + i, result)));
        }
        let r = &m.active().unwrap().0.registers;
        assert_eq!([r[4], r[5]], expected);
        assert_eq!(m.step().unwrap().after, Phase::Halted);
    }
}

#[test]
fn missing_handler_has_no_fallback() {
    let mut bytes = FIRST.to_vec();
    patch(&mut bytes, K, 0xf8000000);
    let mut m = start(&bytes);
    m.step().unwrap();
    m.step().unwrap();
    let why = Failure::Handler(0xf8000000);
    assert_eq!(m.step(), Err(why));
    assert_eq!(m.phase(), Phase::Quarantine(why));
    assert_eq!(m.saved().unwrap().1.registers[0], 1);
    assert_eq!(m.step(), Err(why));
}

#[test]
fn reject_unbound_or_out_of_range_reads() {
    for (trap, offset) in [(8, 8), (7, 1), (7, 16)] {
        let mut bytes = FIRST.to_vec();
        patch(&mut bytes, U + 8, 0xe4000000 | trap);
        patch(&mut bytes, K + 8, 0x80840000 | offset);
        let mut m = start(&bytes);
        for _ in 0..4 {
            m.step().unwrap();
        }
        assert_eq!(m.step(), Err(Failure::Authority));
        assert!(m.saved().is_some() && m.active().is_none());
    }
    let mut bytes = FIRST.to_vec();
    patch(&mut bytes, U + 4, 0x80809020); // LD in user mode
    assert_eq!(
        start(&bytes).step(),
        Err(Failure::User(Stop::UnsupportedInstruction(0x80809020)))
    );
}

#[test]
fn unknown_trap_skips_argument_and_cannot_export() {
    let mut bytes = FIRST.to_vec();
    patch(&mut bytes, U + 8, 0xe4000008);
    let mut m = start(&bytes);
    for _ in 0..7 {
        m.step().unwrap();
    }
    assert_eq!(m.active().unwrap().0.pc, 40);
    assert_eq!(m.step().unwrap().instruction.write, Some((0, u64::MAX)));
    assert_eq!(m.step().unwrap().after, Phase::User);
    assert_eq!(m.active().unwrap().0.registers[0], 1);
}

#[test]
fn signed_comparison_and_relative_branch() {
    let mut bytes = FIRST.to_vec();
    patch(&mut bytes, K + 12, 0x540bffff); // CMPi R2,-1
    patch(&mut bytes, K + 16, 0xc07fffff); // B.NE -1
    let mut m = start(&bytes);
    for _ in 0..6 {
        m.step().unwrap();
    }
    let flags = m.active().unwrap().0.flags;
    assert!(!flags.z && !flags.n && !flags.c && !flags.v);
    m.step().unwrap();
    assert_eq!(m.active().unwrap().0.pc, 12);
    patch(&mut bytes, K + 12, 0x54080007);
    patch(&mut bytes, K + 16, 0xc0000006); // B.EQ +6
    let mut m = start(&bytes);
    for _ in 0..7 {
        m.step().unwrap();
    }
    let cpu = m.active().unwrap().0;
    assert!(cpu.flags.z && cpu.flags.c);
    assert_eq!(cpu.pc, 40);
}

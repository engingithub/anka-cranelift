use mcpur2::boot::entry::{rom::Rom, Cause, DevelopmentBoard, Phase};
const ROM: &[u8] = include_bytes!("../evidence/integrated.rom");
const HEADER: usize = 176;
const USER: usize = HEADER + 724;
fn patch(bytes: &mut [u8], at: usize, word: u32) {
    bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
}

#[test]
fn console_and_processes() {
    for fill in [0, 0xff] {
        let mut bytes = Vec::new();
        let board = DevelopmentBoard {
            ram_fill: fill,
            ..DevelopmentBoard::kernel()
        };
        let (_, mut m) = board
            .reset(ROM)
            .unwrap()
            .enter_with_sink(101, |b| {
                bytes.push(b);
                true
            })
            .unwrap();
        assert_eq!(bytes, b"Anka64\n");
        let mut replies = vec![];
        let mut timers = 0;
        let mut child = vec![];
        let mut calls = 0;
        for _ in 101..526 {
            if m.deliver_pending().unwrap() == Some(Cause::Timer) {
                timers += 1;
            }
            let phase = m.phase();
            let t = m.step().unwrap();
            m.drain_tx(|b| {
                bytes.push(b);
                true
            });
            if t.after == Phase::Vector && m.context_slot() == 1 {
                child.push(m.saved().unwrap().0.cause);
            }
            if phase == Phase::Service && t.instruction.pc == 0x298 {
                calls += 1;
            }
            if phase == Phase::Service && t.after == Phase::User && m.context_slot() == 0 {
                let cpu = m.active().unwrap().0;
                if [32, 52, 72, 140].contains(&cpu.pc) {
                    assert!(cpu.tagged(8));
                    replies.push((cpu.registers[0], bytes.len()));
                }
                if cpu.pc == 140 {
                    assert_eq!(cpu.registers[10], 42);
                }
            }
            if t.after == Phase::User && m.context_slot() == 0 && m.active().unwrap().0.pc == 152 {
                assert_eq!(m.active().unwrap().0.registers[0], 42);
            }
        }
        assert_eq!(m.phase(), Phase::Halted);
        assert_eq!(calls, 4);
        assert_eq!(replies, [(2, 9), (u64::MAX, 9), (u64::MAX, 9), (2, 11)]);
        assert_eq!(timers, 2);
        assert_eq!(child, [Cause::Illegal, Cause::Trap(7)]);
        assert_eq!(bytes, b"Anka64\nI\nK\n");
        assert_eq!(m.kernel_data().unwrap()[40..48], 4u64.to_le_bytes());
    }
}

#[test]
fn bad_handler_or_untagged_buffer_cannot_print() {
    assert!(DevelopmentBoard::schedule().reset(ROM).is_err());
    for (pc, word) in [
        (HEADER, 0xf8000000),
        (USER + 20, 0x5a000001),
        (USER + 20, 0xb6000001),
    ] {
        let mut image = ROM.to_vec();
        patch(&mut image, pc, word);
        let (_, mut m) = DevelopmentBoard::kernel()
            .reset(&image)
            .unwrap()
            .enter(101)
            .unwrap();
        let mut bytes = vec![];
        for _ in 0..80 {
            if m.step().is_err() {
                break;
            }
            m.drain_tx(|b| {
                bytes.push(b);
                true
            });
        }
        assert!(matches!(m.phase(), Phase::Quarantine(_)));
        assert!(bytes.is_empty());
    }
}

#[test]
fn initialized_prefix_checked_before_first_byte() {
    let mut image = ROM.to_vec();
    patch(&mut image, USER + 20, 0x59800003); // only two initialized bytes
    let (_, mut m) = DevelopmentBoard::kernel()
        .reset(&image)
        .unwrap()
        .enter(101)
        .unwrap();
    let mut bytes = vec![];
    for _ in 0..80 {
        m.step().unwrap();
        m.drain_tx(|b| {
            bytes.push(b);
            true
        });
        if m.phase() == Phase::User && m.active().unwrap().0.pc == 32 {
            assert_eq!(m.active().unwrap().0.registers[0], u64::MAX);
            assert!(bytes.is_empty());
            return;
        }
    }
    panic!("missing denial");
}

#[test]
fn rust_calls_c_and_restores_stack() {
    let (_, mut m) = Rom::reset(include_bytes!("../evidence/rust-call.rom"))
        .unwrap()
        .enter(7)
        .unwrap();
    for _ in 0..40 {
        let c = m.active().unwrap().0;
        if c.pc == 8 {
            assert_eq!(
                (c.registers[0], c.registers[15], c.call_depth()),
                (42, 8192, 0)
            );
            assert_eq!(m.step().unwrap().after, Phase::Halted);
            return;
        }
        m.step().unwrap();
    }
    panic!("no C result");
}

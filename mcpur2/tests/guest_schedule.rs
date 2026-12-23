use mcpur2::boot::entry::{Cause, DevelopmentBoard, Phase};

const TIMER: &[u8] = include_bytes!("../evidence/schedule.rom");
const DIRECT: &[u8] = include_bytes!("../evidence/immediate.rom");

#[test]
fn guest_selects_policy_and_reuses_child_slot() {
    assert_eq!(TIMER.iter().zip(DIRECT).filter(|(a, b)| a != b).count(), 1);
    for (image, timers) in [(TIMER, 2), (DIRECT, 0)] {
        let mut m = DevelopmentBoard::schedule()
            .reset(image)
            .unwrap()
            .enter(65)
            .unwrap()
            .1;
        let init = m.context_id();
        let mut children = vec![];
        let mut events = vec![];
        let mut commands = vec![];
        let mut ticks = 0;
        for _ in 0..200 {
            if m.deliver_pending().unwrap() == Some(Cause::Timer) {
                ticks += 1;
            }
            if m.phase() == Phase::User && m.context_slot() == 1 {
                let id = m.context_id();
                assert_ne!(id, init);
                if children.last() != Some(&id) {
                    children.push(id);
                }
            }
            let t = m.step().unwrap();
            if let Some((0x9060, cmd)) = t.store {
                commands.push(cmd);
            }
            if t.after == Phase::Vector && m.context_slot() == 1 {
                events.push(m.saved().unwrap().0.cause);
            }
            if t.after == Phase::Halted {
                assert_eq!(t.instruction.pc, 52);
                break;
            }
            if t.after == Phase::User && m.context_slot() == 0 {
                let c = m.active().unwrap().0;
                if c.pc == 24 {
                    assert_eq!(c.registers[0], 2);
                }
                if c.pc == 40 {
                    assert_eq!(c.registers[0], 40);
                    assert!(c.tagged(2));
                }
                if c.pc == 52 {
                    assert_eq!(c.registers[0], 42);
                    assert!(!c.tagged(2));
                }
            }
        }
        assert_eq!(m.phase(), Phase::Halted);
        assert_eq!(m.context_id(), init);
        assert_eq!(ticks, timers);
        assert_eq!(children.len(), 2);
        assert_eq!(events, [Cause::Illegal, Cause::Trap(7)]);
        assert_eq!(
            commands,
            [0x101, 0x102, 0x105, 0x104, 0x203, 0x202, 0x205, 0x204]
        );
        assert_eq!(
            &m.kernel_data().unwrap()[16..32],
            &[0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }
}

#[test]
fn board_grant_is_explicit() {
    for devices in [15, 31] {
        assert!(DevelopmentBoard {
            devices,
            ..DevelopmentBoard::schedule()
        }
        .reset(TIMER)
        .is_err());
    }
    for offset in [32, 40, 56, 152] {
        let mut bytes = TIMER.to_vec();
        bytes[offset] ^= 4;
        assert!(DevelopmentBoard::schedule().reset(&bytes).is_err());
    }
}

#[test]
fn guest_exit_status_is_data_not_a_process_command() {
    let mut bytes = DIRECT.to_vec();
    let child = bytes.len() - 16;
    // MOVI R0, 1 supplies the same value as init's first spawn syscall.
    // It must be collected as status without allocating a third child.
    bytes[child + 4..child + 8].copy_from_slice(&0x58000001u32.to_le_bytes());
    let mut m = DevelopmentBoard::schedule()
        .reset(&bytes)
        .unwrap()
        .enter(65)
        .unwrap()
        .1;
    for _ in 0..160 {
        m.step().unwrap();
        if m.phase() == Phase::User && m.context_slot() == 0 && m.active().unwrap().0.pc == 52 {
            assert_eq!(m.active().unwrap().0.registers[0], 3);
            return;
        }
    }
    panic!("init did not receive the changed status");
}

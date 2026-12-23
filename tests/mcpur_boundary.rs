//! MCPUR2.01 baseline. Execute instructions without the hosted process loop.
//! The legacy constructor and trusted fixture setup are not a boot path.
use anka::anka64::{
    core::{Anka64Core, StepResult},
    fabric::Fabric,
    isa::Asm64,
    state::{AgentId, EventCause, ObjectKind, Permissions, Privilege},
};

fn machine() -> (Anka64Core, Fabric) {
    let mut fabric = Fabric::new(4096);
    let user = fabric.create_domain();
    let mut core = Anka64Core::new(AgentId(1), user);
    assert_eq!(core.privilege, Privilege::User);
    assert!(core.interrupts_enabled);
    let mut asm = Asm64::new();
    asm.trap(0);
    asm.halt(); // continuation
    asm.halt(); // hosted trap gate
    asm.eret(); // interrupt handler
    let text = fabric.alloc_object("text", 4096, ObjectKind::Memory);
    assert!(fabric.place_object(text, 0));
    assert!(fabric.initialize_object(text, 0, &asm.to_bytes()));
    assert!(fabric.seal_object(text));
    fabric.grant(user, text, 0, 4096, Permissions::RX).unwrap();
    core.address_map.add(0, 4096, text);
    (core, fabric)
}

#[test]
fn halt_at_vector_does_not_dispatch_or_return_by_itself() {
    let (mut core, mut fabric) = machine();
    core.trap_vector = 8;
    assert!(matches!(core.step(&mut fabric), StepResult::Continue));
    assert!(matches!(core.step(&mut fabric), StepResult::Halted));
    assert!(core.halted);
    assert_eq!(core.pc, 8);
    assert_eq!(core.privilege, Privilege::Supervisor);
    assert_eq!(core.event_frames.len(), 1);
    assert_eq!(core.event_frames[0].cause, EventCause::Syscall);
    assert_eq!(core.event_frames[0].return_pc, 4);
}

#[test]
fn explicit_timer_delivery_can_run_guest_eret_before_interrupted_trap() {
    let (mut core, mut fabric) = machine();
    core.trap_vector = 12;
    core.post_timer_interrupt();
    assert!(core.deliver_pending());
    assert_eq!(core.pc, 12);
    assert_eq!(core.event_frames[0].cause, EventCause::TimerInterrupt);
    assert_eq!(core.event_frames[0].return_pc, 0);
    assert!(!core.pending.timer);
    assert!(matches!(core.step(&mut fabric), StepResult::Continue));
    assert_eq!(core.privilege, Privilege::User);
    assert!(core.interrupts_enabled);
    assert_eq!(core.pc, 0);
    assert!(core.event_frames.is_empty());
    assert!(matches!(core.step(&mut fabric), StepResult::Continue));
    assert_eq!(core.event_frames[0].cause, EventCause::Syscall);
    assert_eq!(core.event_frames[0].return_pc, 4);
}

// Compare arbitration at matching architectural boundaries. The legacy
// handler contains just ERET. MCPUR-2 also executes its private stack store.
#[test]
fn interrupt_schedules_match_reference() {
    use mcpur2::{
        boot::{entry::Cause, Board, SP},
        cpu::Flags,
    };
    let mut handler = Asm64::new();
    handler.st(SP as u8, SP as u8, -8);
    handler.eret();
    let mut user = Asm64::new();
    user.trap(0);
    user.halt();
    // All 4^4 posting schedules. Each round offers neither source,
    // timer only, device only or both, with pending bits carried forward.
    for schedule in 0..256 {
        let (mut r, mut ram) = machine();
        r.trap_vector = 12;
        let b = Board::provision(&handler.to_bytes(), 1).unwrap();
        let d = b.descriptor();
        let mut regs = [0; 16];
        regs[SP] = 0x2000;
        let mut m = b
            .launch(d, &user.to_bytes(), regs, Flags::default(), true)
            .unwrap();
        for round in 0..4 {
            let posts = (schedule >> (2 * round)) & 3;
            if posts & 1 != 0 {
                r.post_timer_interrupt();
                m.post_timer();
            }
            if posts & 2 != 0 {
                r.post_device_interrupt();
                m.post_device();
            }
            let selected = m.deliver_pending().unwrap();
            assert_eq!(r.deliver_pending(), selected.is_some());
            assert_eq!(
                (r.pending.timer, r.pending.device),
                (m.timer_pending(), m.device_pending())
            );
            if let Some(cause) = selected {
                let reference = match cause {
                    Cause::Timer => EventCause::TimerInterrupt,
                    Cause::Device => EventCause::DeviceInterrupt,
                    _ => panic!("unexpected syscall"),
                };
                assert_eq!(r.event_frames[0].cause, reference);
                assert_eq!(r.event_frames[0].return_pc, m.saved().unwrap().0.return_pc);
                assert!(matches!(r.step(&mut ram), StepResult::Continue));
                m.step().unwrap();
                m.step().unwrap();
                let (cpu, enabled) = m.active().unwrap();
                assert_eq!((r.pc, r.interrupts_enabled), (cpu.pc, enabled));
            }
        }
    }
}

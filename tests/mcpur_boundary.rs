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

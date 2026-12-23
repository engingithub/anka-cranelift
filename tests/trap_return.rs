//! SH04 characterization of the public legacy CPU at Anka b1c0b09.
//! The harness can inject trusted mutations. Guest code has no such API.
use anka::anka64::{
    core::{Anka64Core, StepResult},
    fabric::Fabric,
    isa::Asm64,
    state::{AgentId, FaultReason, ObjectId, ObjectKind, Permissions, Privilege},
};

fn in_handler() -> (Fabric, Anka64Core, ObjectId) {
    let mut fabric = Fabric::new(8192);
    let domain = fabric.create_domain();
    let mut core = Anka64Core::new(AgentId(1), domain);
    let mut user = Asm64::new();
    user.trap(0);
    user.eret(); // A second ERET after the first consumes its event.
    let mut handler = Asm64::new();
    handler.eret();
    let mut map = |base, code: Asm64| {
        let object = fabric.alloc_object("text", 4096, ObjectKind::Memory);
        assert!(fabric.place_object(object, base));
        assert!(fabric.initialize_object(object, 0, &code.to_bytes()));
        assert!(fabric.seal_object(object));
        fabric
            .grant(domain, object, 0, 4096, Permissions::RX)
            .unwrap();
        core.address_map.add(base, 4096, object);
        object
    };
    let caller = map(0, user);
    map(4096, handler);
    core.trap_vector = 4096;
    core.interrupts_enabled = true;
    assert!(matches!(core.step(&mut fabric), StepResult::Continue));
    assert_eq!(core.privilege, Privilege::Supervisor);
    assert_eq!(core.pc, 4096);
    assert_eq!(core.event_frames.len(), 1);
    (fabric, core, caller)
}

#[test]
fn revoked_continuation_faults_on_fetch_after_eret() {
    let (mut fabric, mut core, caller) = in_handler();
    fabric.revoke(caller);
    assert!(matches!(core.step(&mut fabric), StepResult::Continue));
    assert!(core.event_frames.is_empty());
    assert_eq!(core.pc, 4);
    assert_eq!(core.privilege, Privilege::User);
    assert!(matches!(core.step(&mut fabric), StepResult::Fault(f)
        if f.reason == FaultReason::StaleGeneration && f.object == caller));
    assert_eq!(core.pc, 4);
}

#[test]
fn tampering_rejects_before_pop_and_replay_cannot_pop_again() {
    let (mut fabric, mut core, _) = in_handler();
    let saved = core.event_frames[0].clone();
    core.post_timer_interrupt();
    core.event_frames[0].return_privilege = Privilege::Supervisor;
    let words = core.r;
    assert!(matches!(core.step(&mut fabric), StepResult::Fault(f)
        if f.reason == FaultReason::ControlFlowViolation));
    assert_eq!(core.r, words);
    assert_eq!(core.pc, 4096);
    assert_eq!(core.privilege, Privilege::Supervisor);
    assert!(!core.interrupts_enabled);
    assert_eq!(core.event_frames.len(), 1);
    core.event_frames[0] = saved;
    assert!(matches!(core.step(&mut fabric), StepResult::Continue));
    assert_eq!(core.pc, 4);
    assert_eq!(core.privilege, Privilege::User);
    assert!(core.interrupts_enabled && core.pending.timer);
    assert!(core.event_frames.is_empty());
    assert!(matches!(core.step(&mut fabric), StepResult::Fault(f)
        if f.reason == FaultReason::ControlFlowViolation));
    assert_eq!(core.pc, 4);
    assert!(core.event_frames.is_empty());
    assert!(core.pending.timer);
}

#[test]
fn injected_user_mode_with_intact_frame_characterizes_current_gate() {
    let (mut fabric, mut core, _) = in_handler();
    // This inconsistent state is injected by the harness. A normal user
    // ERET has no saved image and is covered by the replay test above.
    core.privilege = Privilege::User;
    assert!(matches!(core.step(&mut fabric), StepResult::Continue));
    assert_eq!(core.pc, 4);
    assert!(core.event_frames.is_empty());
    assert_eq!(core.privilege, Privilege::User);
}

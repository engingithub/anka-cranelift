//! SH03 characterization of the public, legacy Rust core. No host syscall
//! dispatch. Revisit these expectations when a standalone profile exists.
use anka::anka64::{
    core::{Anka64Core, StepResult},
    fabric::Fabric,
    isa::{Asm64, R0, SP},
    state::{AgentId, FaultReason, ObjectKind, Permissions, Privilege},
};

fn first_store(mapped: bool) {
    let mut fabric = Fabric::new(0x4000);
    let user = fabric.create_domain();
    let mut core = Anka64Core::new(AgentId(1), user);
    let mut asm = Asm64::new();
    asm.trap(0);
    asm.halt(); // User continuation at PC+4.
    asm.st(R0, SP, -8); // First supervisor instruction at PC+8.
    asm.eret();
    let code = fabric.alloc_object("code", 4096, ObjectKind::Memory);
    assert!(fabric.place_object(code, 0));
    assert!(fabric.initialize_object(code, 0, &asm.to_bytes()));
    assert!(fabric.seal_object(code));
    fabric.grant(user, code, 0, 4096, Permissions::RX).unwrap();
    core.address_map.add(0, 4096, code);
    let stack = fabric.alloc_object("caller", 4096, ObjectKind::Memory);
    assert!(fabric.place_object(stack, 4096));
    if mapped {
        fabric.grant(user, stack, 0, 4096, Permissions::RW).unwrap();
        core.address_map.add(4096, 4096, stack);
    }
    core.trap_vector = 8;
    core.write_register(SP as usize, 8192);
    core.write_register(R0 as usize, u64::MAX);
    core.flags.c = true;
    core.interrupts_enabled = true;

    assert!(matches!(core.step(&mut fabric), StepResult::Continue));
    assert_eq!(core.pc, 8);
    assert_eq!(core.event_frames[0].return_pc, 4);
    assert_eq!(core.privilege, Privilege::Supervisor);
    assert_eq!(core.domain, user);
    assert!(core.flags.c);
    assert!(!core.interrupts_enabled);
    core.post_timer_interrupt(); // Must survive both a fault and a valid ERET.
    let result = core.step(&mut fabric);
    if mapped {
        assert!(matches!(result, StepResult::Continue));
        assert_eq!(fabric.read_physical(8184, 8), &[255; 8]);
        assert!(matches!(core.step(&mut fabric), StepResult::Continue));
        assert_eq!(core.pc, 4);
        assert_eq!(core.privilege, Privilege::User);
        assert!(core.interrupts_enabled);
        assert!(core.event_frames.is_empty());
    } else {
        assert!(
            matches!(result, StepResult::Fault(f) if f.reason == FaultReason::TranslationFault)
        );
        assert_eq!(fabric.read_physical(8184, 8), &[0; 8]);
        assert_eq!(core.pc, 8);
        assert_eq!(core.privilege, Privilege::Supervisor);
        assert!(!core.interrupts_enabled);
        assert_eq!(core.event_frames.len(), 1);
    }
    assert!(core.pending.timer);
}

#[test]
fn supervisor_store_reaches_the_inherited_user_stack() {
    first_store(true);
}

#[test]
fn unmapped_user_stack_faults_before_eret() {
    first_store(false);
}

// The same assembler inputs as the legacy probe. The supervisor vector
// is in a separate sealed object. Return remains outside MCPUR2.05.
#[test]
fn standalone_entry_uses_only_the_kernel_bank() {
    use mcpur2::{
        boot::{entry::Phase, Board},
        cpu::Flags,
    };
    let mut asm = Asm64::new();
    asm.trap(0);
    asm.halt();
    asm.st(R0, SP, -8);
    asm.eret();
    let bytes = asm.to_bytes();
    for mapped in [true, false] {
        let b = Board::provision(&bytes, 1).unwrap();
        let mut d = b.descriptor();
        d.trap_pc = 8;
        let mut regs = [0; 16];
        regs[SP as usize] = 8192;
        regs[0] = u64::MAX;
        let mut m = b
            .launch(
                d,
                &bytes[..8],
                regs,
                Flags {
                    c: true,
                    ..Default::default()
                },
                mapped,
            )
            .unwrap();
        let stack = m.user_stack().map(<[u8]>::to_vec);
        assert_eq!(m.step().unwrap().after, Phase::Vector);
        m.post_timer();
        let st = m.step().unwrap();
        assert_eq!(st.after, Phase::Service);
        assert_eq!(st.store, Some((0x3ff8, 0)));
        assert_eq!(m.user_stack(), stack.as_deref());
        let (header, caller) = m.saved().unwrap();
        assert_eq!(header.return_pc, 4);
        assert_eq!(caller.registers, regs);
        assert!(caller.flags.c && m.timer_pending());
        assert_eq!(m.active().unwrap().0.pc, 12);
    }
}

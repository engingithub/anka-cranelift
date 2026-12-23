//! SH02 probes of the reference CPU, independent of the proposed Kleis policy.
//! The harness controls Fabric mutations. These are fault injections, not
//! claims that a process can issue a privileged revoke or destroy operation.
use anka::anka64::{
    core::{Anka64Core, StepResult},
    fabric::Fabric,
    isa::{Asm64, SP},
    state::{AgentId, FaultReason, ObjectKind, Permissions, Privilege},
};

#[derive(Clone, Copy)]
enum Case {
    Live,
    Missing,
    OtherDomain,
    SwitchOnly,
    RevokedVector,
    RevokedCallerText,
    LostDomain,
    ShortGrant,
}

fn trap(case: Case) -> Option<FaultReason> {
    let mut fabric = Fabric::new(0x4000);
    let user = fabric.create_domain();
    let kernel = fabric.create_domain();
    let mut core = Anka64Core::new(AgentId(1), user);
    let mut caller = Asm64::new();
    caller.trap(0);
    let mut vector = Asm64::new();
    // Match the first instruction of the hosted process_trap page.
    if matches!(case, Case::SwitchOnly) {
        vector.eret();
    } else {
        vector.halt();
    }
    let mut page = |name: &str, base, program: Asm64| {
        let obj = fabric.alloc_object(name, 4096, ObjectKind::Memory);
        assert!(fabric.place_object(obj, base));
        assert!(fabric.initialize_object(obj, 0, &program.to_bytes()));
        assert!(fabric.seal_object(obj));
        obj
    };
    let code = page("caller", 0, caller);
    let handler = page("vector", 4096, vector);
    fabric.grant(user, code, 0, 4096, Permissions::RX).unwrap();
    if !matches!(case, Case::Missing) {
        let owner = if matches!(case, Case::OtherDomain | Case::SwitchOnly) {
            kernel
        } else {
            user
        };
        let length = if matches!(case, Case::ShortGrant) {
            3
        } else {
            4096
        };
        fabric
            .grant(owner, handler, 0, length, Permissions::RX)
            .unwrap();
    }
    core.address_map.add(0, 4096, code);
    core.address_map.add(4096, 4096, handler);
    core.trap_vector = 4096;
    // Deliberately unmapped. A successful HALT fetch says nothing about a
    // real handler's first stack access.
    core.write_register(SP as usize, 0xdead_0000);
    assert!(matches!(core.step(&mut fabric), StepResult::Continue));
    assert_eq!(core.pc, 4096);
    assert_eq!(core.privilege, Privilege::Supervisor);
    assert_eq!(core.domain, user);
    assert_eq!(core.r[SP as usize], 0xdead_0000);
    assert_eq!(core.event_frames.len(), 1);
    match case {
        Case::RevokedVector => fabric.revoke(handler),
        Case::RevokedCallerText => fabric.revoke(code),
        // Isolate the saved-domain check. The vector is already mapped
        // and executable in the new domain, so ERET can be fetched.
        Case::SwitchOnly => core.domain = kernel,
        Case::LostDomain => fabric.destroy_domain(user),
        _ => {}
    }
    let result = core.step(&mut fabric);
    assert_eq!(core.event_frames.len(), 1);
    match result {
        StepResult::Halted => None,
        StepResult::Fault(f) => {
            if matches!(case, Case::SwitchOnly) {
                assert_eq!(core.pc, 4096);
                assert_eq!(core.privilege, Privilege::Supervisor);
                assert_eq!(core.domain, kernel);
            } else {
                assert_eq!(f.object, handler);
            }
            Some(f.reason)
        }
        StepResult::Continue => panic!("expected the hosted HALT vector or a fetch fault"),
    }
}

#[test]
fn hosted_vector_is_a_separate_object_from_caller_text() {
    assert_eq!(trap(Case::Live), None);
    assert_eq!(trap(Case::RevokedCallerText), None);
    assert_eq!(
        trap(Case::RevokedVector),
        Some(FaultReason::StaleGeneration)
    );
}

#[test]
fn raising_privilege_does_not_install_another_domains_grants() {
    for case in [Case::Missing, Case::OtherDomain, Case::LostDomain] {
        assert_eq!(trap(case), Some(FaultReason::NoCapability));
    }
    assert_eq!(trap(Case::ShortGrant), Some(FaultReason::WrongPermission));
}

#[test]
fn switching_only_the_domain_leaves_eret_unable_to_restore_the_caller() {
    assert_eq!(
        trap(Case::SwitchOnly),
        Some(FaultReason::ControlFlowViolation)
    );
}

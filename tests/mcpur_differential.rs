//! MCPUR2.03. Only the reference harness depends on both machines.
//! Observe every instruction boundary, including failed attempts.
use anka::anka64::{
    core::{Anka64Core, StepResult},
    fabric::Fabric as Reference,
    state::{AccessKind, AgentId, FaultReason, ObjectKind, Permissions, Privilege},
};
use mcpur2::{
    cpu::{Cpu, Stop, SMOKE},
    Access, Fabric, Fault, Port,
};
use std::fmt::Write;

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Continue,
    Halt,
    Alignment,
    Outside,
    Illegal,
    Denied,
}

fn compare(bytes: &[u8], pc: u64, regs: [u64; 16], expected: Event) -> String {
    let n = bytes.len() as u64;
    let mut ram = Reference::new(4096);
    let domain = ram.create_domain();
    let mut r = Anka64Core::new(AgentId(1), domain);
    let text = ram.alloc_object("text", n, ObjectKind::Memory);
    assert!(ram.place_object(text, 0));
    assert!(ram.initialize_object(text, 0, bytes));
    let exec = expected != Event::Denied;
    let rights = if exec {
        assert!(ram.seal_object(text));
        Permissions::RX
    } else {
        Permissions::READ
    };
    ram.grant(domain, text, 0, n, rights).unwrap();
    r.address_map.add(0, n, text);
    let mut f = if exec {
        Fabric::sealed_code(bytes).unwrap()
    } else {
        // Same bytes in a non-executable data object on both machines.
        let mut data = Fabric::new(bytes.len(), false);
        let t = data
            .issue(Port::Cpu, data.generation(), Access::Write, 0, bytes.len())
            .unwrap();
        data.prepare(t).unwrap();
        data.finish(t, Some(bytes)).unwrap();
        data
    };
    assert_eq!(f.images()[0].data, bytes);
    let images = f.images().clone();
    let mut c = Cpu::new(pc, f.generation());
    c.registers = regs;
    r.r = regs;
    r.pc = pc;
    let mut trace = String::new();
    // One extra attempt for falling off the end of a straight-line program.
    for _ in 0..=bytes.len() / 4 {
        let at = r.pc;
        let before = (r.r, r.flags);
        let result = r.step(&mut ram);
        let report = c.run(&mut f, 1);
        let reference = match result {
            StepResult::Continue => Event::Continue,
            StepResult::Halted => Event::Halt,
            StepResult::Fault(rec) => {
                // Reference Fabric transactions carry an object offset but
                // no instruction PC. The core PC is checked independently.
                if expected == Event::Denied {
                    assert_eq!(rec.pc, None);
                    assert_eq!(rec.offset, at);
                    assert_eq!(rec.object, text);
                } else {
                    assert_eq!(rec.pc, Some(at));
                }
                assert_eq!(rec.kind, AccessKind::Fetch);
                assert_eq!(rec.length, 4);
                match rec.reason {
                    FaultReason::WrongPermission => Event::Denied,
                    FaultReason::AlignmentFault => Event::Alignment,
                    FaultReason::TranslationFault => Event::Outside,
                    FaultReason::IllegalInstruction => Event::Illegal,
                    other => panic!("unexpected reference fault at {at}: {other:?}"),
                }
            }
        };
        let candidate = match report.stop {
            Stop::BudgetExhausted => Event::Continue,
            Stop::Halted => Event::Halt,
            Stop::FetchFault(Fault::Denied) => Event::Denied,
            Stop::MisalignedFetch => Event::Alignment,
            Stop::FetchFault(Fault::Range) => Event::Outside,
            // Only classify a word as illegal when the reference decoder
            // agrees. A valid unimplemented opcode must fail comparison.
            Stop::UnsupportedInstruction(word) if reference == Event::Illegal => {
                assert_eq!(word.to_le_bytes(), bytes[at as usize..][..4]);
                Event::Illegal
            }
            other => panic!("at {at}: reference {reference:?}, candidate {other:?}"),
        };
        assert_eq!(reference, candidate, "pc={at} image={bytes:x?}");
        let committed = matches!(reference, Event::Continue | Event::Halt);
        assert_eq!(report.steps.len(), usize::from(committed));
        if let Some(step) = report.steps.first() {
            assert_eq!(step.pc, at);
            assert_eq!(step.word.to_le_bytes(), bytes[at as usize..][..4]);
        }
        assert_eq!(c.pc, r.pc);
        assert_eq!(c.registers, r.r, "pc={at} image={bytes:x?}");
        let flags = |x: anka::anka64::core::Flags| [x.z, x.n, x.c, x.v];
        assert_eq!(
            [c.flags.z, c.flags.n, c.flags.c, c.flags.v],
            flags(r.flags),
            "pc={at} image={bytes:x?}"
        );
        assert_eq!(r.halted, reference == Event::Halt);
        assert_eq!(r.privilege, Privilege::User);
        assert!(r.event_frames.is_empty() && !r.pending.any_pending() && r.interrupts_enabled);
        assert_eq!(ram.read_physical(0, n), bytes);
        assert_eq!(f.images(), &images);
        assert!(f.ticket(Port::Cpu).is_none());
        writeln!(
            trace,
            "pc={at} {reference:?} next={} r0={} zncv={:01}{:01}{:01}{:01}",
            r.pc, r.r[0], r.flags.z as u8, r.flags.n as u8, r.flags.c as u8, r.flags.v as u8
        )
        .unwrap();
        if reference != Event::Continue {
            assert_eq!(reference, expected);
            assert_eq!(r.pc, at);
            assert_eq!(r.r, before.0);
            assert_eq!(flags(r.flags), flags(before.1));
            return trace;
        }
    }
    panic!("missing terminal event: {trace}");
}

#[test]
fn boundaries() {
    let mut trace = String::new();
    for (name, image, pc, end) in [
        ("smoke", &SMOKE[..], 0, Event::Halt),
        ("data", &SMOKE[..], 4, Event::Denied),
        ("misaligned", &SMOKE[..], 2, Event::Alignment),
        ("fallthrough", &SMOKE[..8], 0, Event::Outside),
        ("partial", &SMOKE[..10], 0, Event::Outside),
        (
            "illegal",
            &[40, 0, 0, 88, 1, 0, 0, 0][..],
            0,
            Event::Illegal,
        ),
        ("entry", &SMOKE[..], 4, Event::Halt),
    ] {
        writeln!(trace, "[{name}]").unwrap();
        trace.push_str(&compare(image, pc, [0; 16], end));
    }
    assert_eq!(trace, include_str!("../mcpur2/evidence/differential.txt"));
}

#[test]
fn register_matrix() {
    for rd in 0..16u32 {
        for rs in 0..16u32 {
            for (value, imm) in [
                (0, -131072i32),
                (u64::MAX, 1),
                (i64::MAX as u64, 1),
                (i64::MIN as u64, -1),
                (1, 131071),
                (0, 0),
            ] {
                let mut regs = std::array::from_fn(|i| 100 + i as u64);
                regs[rs as usize] = value;
                let field = imm as u32 & 0x3ffff;
                let words = [
                    0x40000000 | rd << 22 | rs << 18 | field,
                    0x58000000 | rs << 22 | field,
                    0xf8000000,
                ];
                let image = words
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>();
                compare(&image, 0, regs, Event::Halt);
            }
        }
    }
}

/// A valid reference ADD sits outside the scalar profile. This control
/// must fail at the decoder boundary, never compare as an illegal word.
#[test]
#[should_panic(expected = "reference Continue, candidate UnsupportedInstruction")]
fn valid_but_unimplemented_is_a_difference() {
    let mut asm = anka::anka64::isa::Asm64::new();
    asm.add(1, 2, 3);
    asm.halt();
    compare(&asm.to_bytes(), 0, [0; 16], Event::Halt);
}

#[test]
fn fabric_offset_is_not_a_trap_pc() {
    let mut ram = Reference::new(4096);
    let domain = ram.create_domain();
    let mut core = Anka64Core::new(AgentId(1), domain);
    let data = ram.alloc_object("data", 12, ObjectKind::Memory);
    assert!(ram.place_object(data, 0));
    assert!(ram.initialize_object(data, 0, &SMOKE));
    ram.grant(domain, data, 0, 12, Permissions::READ).unwrap();
    core.address_map.add(0x8000, 12, data);
    core.pc = 0x8004;
    let StepResult::Fault(record) = core.step(&mut ram) else {
        panic!("expected a denied fetch")
    };
    assert_eq!(record.kind, AccessKind::Fetch);
    assert_eq!(record.reason, FaultReason::WrongPermission);
    assert_eq!(record.object, data);
    assert_eq!(record.offset, 4);
    assert_eq!(record.pc, None);
    assert_eq!(core.pc, 0x8004);
}

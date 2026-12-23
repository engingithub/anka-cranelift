//! The guest body is unchanged. Only the argument in the caller varies.
use anka::anka64::{
    core::{Anka64Core, StepResult},
    fabric::Fabric,
    state::{AgentId, ObjectKind, Permissions},
};
use mcpur2::boot::entry::rom::Rom;

#[test]
fn compiled_user_body_matches_mcpur_at_every_boundary() {
    for argument in [39, 40, 41] {
        let mut rom = include_bytes!("../mcpur2/evidence/nested.rom").to_vec();
        let user = 40 + 420;
        rom[user + 340] = argument;
        let (_, mut machine) = Rom::reset(&rom).unwrap().enter(70).unwrap();
        let mut ram = Fabric::new(8192);
        let domain = ram.create_domain();
        let mut r = Anka64Core::new(AgentId(1), domain);
        let code = &rom[user..];
        let n = code.len() as u64;
        let text = ram.alloc_object("text", n, ObjectKind::Memory);
        assert!(ram.place_object(text, 0));
        assert!(ram.initialize_object(text, 0, code));
        assert!(ram.seal_object(text));
        ram.grant(domain, text, 0, n, Permissions::RX).unwrap();
        r.address_map.add(0, n, text);
        let stack = ram.alloc_object("stack", 4096, ObjectKind::Memory);
        assert!(ram.place_object(stack, 4096));
        assert!(ram.initialize_object(stack, 0, &[0; 4096]));
        ram.grant(domain, stack, 0, 4096, Permissions::RW).unwrap();
        r.address_map.add(4096, 4096, stack);
        r.pc = 340;
        r.r[15] = 8192;
        for _ in 0..100 {
            if r.pc == 348 {
                break;
            } // TRAP uses a deliberately different supervisor ABI
            let pc = r.pc;
            let result = r.step(&mut ram);
            assert!(matches!(result, StepResult::Continue), "{pc:x}: {result:?}");
            let trace = machine.step().unwrap();
            let c = machine.active().unwrap().0;
            assert_eq!(trace.instruction.pc, pc);
            assert_eq!(c.pc, r.pc, "at {pc:x}");
            assert_eq!(c.registers, r.r, "at {pc:x}");
            assert_eq!(c.call_depth(), r.return_stack.len());
            assert_eq!(
                [c.flags.z, c.flags.n, c.flags.c, c.flags.v],
                [r.flags.z, r.flags.n, r.flags.c, r.flags.v],
                "at {pc:x}"
            );
            assert_eq!(
                machine.user_stack().unwrap(),
                ram.read_physical(4096, 4096),
                "at {pc:x}"
            );
        }
        assert_eq!(r.pc, 348);
        assert_eq!(r.r[0], if argument == 40 { 42 } else { 1 });
    }
}

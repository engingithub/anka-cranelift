// External consumer of Anka's public CPU and Fabric APIs. No hosted Kernel.
use anka::anka64::{
    core::{Anka64Core, StepResult},
    fabric::Fabric,
    isa::{Asm64, SP},
    state::*,
};

fn map(f: &mut Fabric, c: &mut Anka64Core, base: u64, pa: u64, data: &[u8], rx: bool) {
    let size = data.len() as u64;
    let o = f.alloc_object("audit", size, ObjectKind::Memory);
    assert!(f.place_object(o, pa) && f.initialize_object(o, 0, data));
    if rx {
        assert!(f.seal_object(o));
    }
    f.grant(
        c.domain,
        o,
        0,
        size,
        if rx { Permissions::RX } else { Permissions::RW },
    )
    .unwrap();
    c.address_map.add(base, size, o);
}

fn job(f: &mut Fabric, slot: u64, image: &[u8]) -> Anka64Core {
    let domain = f.create_domain();
    let agent = AgentId(slot);
    f.register_agent(agent, AgentKind::Cpu(CoreId(slot)), domain);
    let mut c = Anka64Core::new(agent, domain);
    let pa = slot * 0x4000;
    let mut handler = Asm64::new();
    handler.eret();
    map(f, &mut c, 0, pa, image, true);
    map(f, &mut c, 0x8000, pa + 4096, &[0; 4096], false);
    map(f, &mut c, 0x4000, pa + 8192, &handler.to_bytes(), true);
    c.trap_vector = 0x4000;
    c.r[SP as usize] = 0x9000;
    c.r[8] = 40 + slot;
    c.r[9] = 80 + slot;
    c.admit_frame_image(f, &image[..76], &image[80..], 0x8000, 0x9000)
        .unwrap();
    c
}

fn step(c: &mut Anka64Core, f: &mut Fabric) {
    let pc = c.pc;
    let result = c.step(f);
    assert!(
        matches!(result, StepResult::Continue),
        "{pc:#x}: {result:?}"
    );
}

fn main() {
    let image = std::fs::read("user.bin").unwrap();
    let mut f = Fabric::new(65536);
    let mut jobs = [job(&mut f, 1, &image), job(&mut f, 2, &image)];
    assert_ne!(jobs[0].domain, jobs[1].domain);
    let mut saved = Vec::new();
    for (c, target) in jobs.iter_mut().zip([24, 32]) {
        // Both locals written, neither read yet. Keep both interrupts outstanding.
        for _ in 0..16 {
            if c.pc == 60 {
                break;
            }
            step(c, &mut f);
        }
        assert_eq!(c.pc, 60);
        assert_eq!(c.frame_observation(), Some((6, 2)));
        assert_eq!(c.return_stack.len(), 1);
        assert_eq!(c.return_stack[0].target, target);
        saved.push((c.r, c.return_stack.clone()));
        c.post_timer_interrupt();
        assert!(c.deliver_pending());
        assert_eq!(
            (c.pc, c.privilege, c.event_frames.len()),
            (0x4000, Privilege::Supervisor, 1)
        );
        assert!(c.frame_observation().is_none() && c.return_stack.is_empty());
    }
    // Resume FIFO so a global LIFO would restore the wrong job.
    for (c, (regs, returns)) in jobs.iter_mut().zip(saved) {
        step(c, &mut f); // encoded ERET
        assert_eq!(
            (c.pc, c.privilege, c.event_frames.len()),
            (60, Privilege::User, 0)
        );
        assert_eq!(c.r, regs);
        assert_eq!(c.return_stack, returns);
        assert_eq!(c.frame_observation(), Some((6, 2)));
        for _ in 0..4 {
            step(c, &mut f);
        } // PREAD twice, PUNFRAME, RET
        assert_eq!(c.pc, returns[0].target);
        assert_eq!((c.r[10], c.r[6]), (regs[8], regs[9]));
        assert!(c.return_stack.is_empty());
        assert_eq!(c.frame_observation().unwrap().1, 1);
        if c.pc == 24 {
            step(c, &mut f);
        }
        step(c, &mut f);
        assert_eq!((c.pc, c.r[1]), (36, regs[8]));
        step(c, &mut f); // TRAP, no host syscall
        assert_eq!(
            (c.pc, c.privilege, c.event_frames.len()),
            (0x4000, Privilege::Supervisor, 1)
        );
        println!(
            "return={} caller={} callee={} trap={:#x}",
            returns[0].target, c.r[10], c.r[6], c.pc
        );
    }
}

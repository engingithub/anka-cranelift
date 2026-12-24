// Run in a temporary copy of os.rs, independent of the compiled guest.
pub fn k4_oracle() {
    fn invoke(k: &mut Kernel, slot: usize, op: u64, arg: u64, data: u64) {
        let c = &mut k.processes[slot].core;
        c.pc = 0;
        c.r[..3].copy_from_slice(&[op, arg, data]);
        assert!(matches!(
            c.step(&mut k.fabric),
            super::core::StepResult::Continue
        ));
        assert_eq!(c.event_frames.len(), 1);
        k.handle_syscall(slot);
    }
    for early in [false, true] {
        let mut k = Kernel::new(Fabric::new(0x400000));
        let rom = k.fabric.alloc_object("trap", 8, ObjectKind::Memory);
        assert!(k.fabric.place_object(rom, 0x4000));
        assert!(k
            .fabric
            .initialize_object(rom, 0, &[0, 0, 0, 0xe4, 0, 0, 0, 0xf8]));
        assert!(k.fabric.seal_object(rom));
        let mut keys = vec![];
        for _ in 0..2 {
            let d = k.fabric.create_domain();
            let mut c = Anka64Core::new(AgentId(0), d);
            k.fabric.grant(d, rom, 0, 8, Permissions::RX).unwrap();
            c.address_map.add(0, 8, rom);
            keys.push(k.spawn(c));
        }
        let h = k.install_lifecycle(0, keys[1].clone());
        assert_eq!(h.as_u64(), 0);
        let pid = k.processes[0].pid;
        invoke(&mut k, 1, SYS_SEND, pid, 42);
        assert_eq!(k.processes[1].core.r[0], 0);
        if early {
            k.finish_process(1, ProcessResult::Exited(37));
        }
        invoke(&mut k, 0, SYS_WAIT, h.as_u64(), 0);
        if !early {
            assert!(!k.processes[0].is_schedulable());
            k.finish_process(1, ProcessResult::Exited(37));
            k.wake_waiters();
        }
        assert!(k.processes[0].is_schedulable());
        assert_eq!(&k.processes[0].core.r[..2], &[0, 37]);
        invoke(&mut k, 0, SYS_WAIT, h.as_u64(), 0);
        assert_eq!(&k.processes[0].core.r[..2], &[u64::MAX, 0]);
        for result in [[42, 1], [0, 0]] {
            invoke(&mut k, 0, SYS_RECV, 0, 0);
            assert_eq!(&k.processes[0].core.r[..2], &result);
            assert!(k.processes[0].is_schedulable());
        }
    }
}

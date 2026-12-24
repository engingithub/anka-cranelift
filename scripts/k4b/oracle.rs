// Only appended to the temporary reference kernel.
pub fn k4p_retire(k: &mut Kernel) {
    k.processes[0].core.retire_all_pointer_frames(&mut k.fabric);
}

// A retained tag is not proof of authority. Check the live scope and its
// owner through Anka's own scoped-pointer table, including after PUNFRAME.
pub fn k4p_live(c: &Anka64Core, f: &Fabric) -> u8 {
    let mut mask = 0;
    for pair in 0..6 {
        if let Ok(Some(pointer)) = c.authenticated_pointer(f, pair * 2) {
            if f.scoped_pointers
                .read_span(pointer, c.domain.0, c.context_identity(), 8)
                .is_ok()
            {
                mask |= 1 << pair;
            }
        }
    }
    mask
}
pub fn k4b_id(c: &Anka64Core) -> (u64, DomainId, u64) {
    c.native_syscall_identity().unwrap()
}
pub fn k4b_reply(c: &mut Anka64Core, words: [u64; 6]) {
    for (r, w) in words.into_iter().enumerate() {
        c.write_syscall_result(r, w);
    }
}
// Exercise the unmodified syscall dispatcher and wakeup checks independently
// of the two-bank projection. Only the receiver runs guest code here.
pub fn k4b_oracle(k: &mut Kernel, args: [u64; 6], first: bool, revoke: bool) -> (bool, [u64; 6]) {
    use native_events::{ChannelKind, Policy, POST};
    k.configure_native_events(
        Policy::parse(include_str!("../../config/native-events.conf")).unwrap(),
    )
    .unwrap();
    let owner = ProcessKey {
        slot: 0,
        generation: k.processes[0].generation,
    };
    let d = k.fabric.create_domain();
    let agent = AgentId(k.next_agent);
    k.next_agent += 1;
    k.fabric.register_agent(agent, AgentKind::Cpu(CoreId(0)), d);
    let sender = k.spawn(Anka64Core::new(agent, d));
    let grant = k.native_create(owner, ChannelKind::Ordered).unwrap();
    let post = k.native_delegate(owner, grant, sender, POST).unwrap();
    assert_eq!((grant, post), (2, 3));
    if first {
        assert_eq!(k.native_post(sender, post, 77).unwrap(), 1);
    }
    let c = &mut k.processes[0].core;
    c.r[..6].copy_from_slice(&args);
    c.r[8] = 41;
    c.r[9] = 81;
    k.run_process(0, 100);
    let blocked = k.processes[0].native_wait.is_some();
    if blocked {
        assert!(!k.processes[0].is_schedulable());
        if revoke {
            k.native_revoke_grant(grant).unwrap();
        }
        assert_eq!(k.native_post(sender, post, 77).unwrap(), 1);
    }
    assert!(k.processes[0].is_schedulable());
    let c = &k.processes[0].core;
    assert_eq!(c.pc, 68);
    (blocked, c.r[..6].try_into().unwrap())
}

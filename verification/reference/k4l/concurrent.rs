// Included inside os::tests only in the disposable hosted source tree.
// Observe the kernel at its boundaries. Do not schedule or grant from a hook.
pub(crate) fn k43_log(line: String) {
    use std::io::Write;
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(std::env::var("K43_TRACE").unwrap())
        .unwrap();
    writeln!(out, "{line}").unwrap();
}

pub(super) fn k43_state(k: &Kernel, label: &str) {
    k43_log(format!(
        "STATE {label} objects={} domains={} agents={} next={} free_stack={} free_trap={}",
        k.fabric.objects.len(),
        k.fabric.domains.len(),
        k.fabric.agents.len(),
        k.next_phys,
        k.free_stack_extents.len(),
        k.free_trap_extents.len()
    ));
    for (slot, p) in k.processes.iter().enumerate() {
        let c = &p.core;
        k43_log(format!(
            "PROC {slot}:{} {:?} pid={} parent={:?} result={:?} pending={} frames={} returns={} waiting={} runnable={}",
            p.generation,
            p.state,
            p.pid,
            p.parent,
            p.result,
            c.pending.any_pending(),
            c.event_frames.len(),
            c.return_stack.len(),
            p.waiting_on.is_some(),
            p.is_schedulable()
        ));
        if p.state != ProcessState::Running && p.state != ProcessState::Zombie {
            continue;
        }
        k43_log(format!(
            "CORE {slot} domain={} agent={} pc={} sp={} vector={} mode={:?}",
            c.domain.0, c.agent.0, c.pc, c.r[SP as usize], c.trap_vector, c.privilege
        ));
        for (v, n, obj, off) in c.address_map.k43_entries() {
            let o = &k.fabric.objects[&obj];
            k43_log(format!(
                "MAP {slot} {v} {n} {} {} {off} {}",
                obj.0,
                o.generation.0,
                k.fabric.physical_base(obj).unwrap()
            ));
        }
        for entry in &k.fabric.domains[&c.domain].capabilities {
            let a = &entry.cap;
            k43_log(format!(
                "CAP {slot} {} {} {} {} {} {}",
                a.object().0,
                a.generation().0,
                a.offset(),
                a.length(),
                a.permissions().0,
                k.fabric.validate(a)
            ));
        }
        if let Some(r) = &p.resources {
            k43_log(format!(
                "OWN {slot} {} {} {} {} {} {}",
                r.stack_obj.0,
                r.stack_extent.base,
                r.stack_extent.size,
                r.trap_obj.0,
                r.trap_extent.base,
                r.trap_extent.size
            ));
        }
        for (i, h) in k.lifecycle_tables[slot].iter().enumerate() {
            k43_log(format!(
                "HANDLE {slot} {} {}:{} {}",
                LifecycleHandle::new(i as u32, h.slot_generation).as_u64(),
                h.child.slot,
                h.child.generation,
                h.collected
            ));
        }
    }
}

// Use the P84b1 descriptor helpers. Child A reads a delegated value.
// Yields make overlap deterministic even with a large quantum. Each child
// does useful work after its sibling has been published.
fn k43_child(yields: usize, read: bool, fault: bool) -> Vec<u8> {
    let mut a = Asm64::new();
    for _ in 0..yields {
        a.movi(R0, SYS_YIELD as i32);
        a.trap(0);
    }
    let mut bytes = a.to_bytes();
    if fault {
        bytes.extend(child_fault_program());
    } else if read {
        let mut c = Asm64::new();
        c.movi(R1, 0x14000);
        c.ld(R1, R1, 0);
        c.movi(R0, SYS_EXIT as i32);
        c.trap(0);
        bytes.extend(c.to_bytes());
    } else {
        bytes.extend(child_exit_code(22));
    }
    bytes
}

fn k43_spawn(a: &mut Asm64, addr: i32, size: usize, layout: i32, shared: bool) {
    a.movi(R1, addr);
    a.movi(R2, size as i32);
    a.movi(R3, 0);
    a.movi(R4, 0xc000);
    a.movi(R5, shared as i32);
    a.movi(R6, 0xc028);
    a.movi(R7, shared as i32);
    a.movi(R8, layout);
    a.movi(R0, SYS_SPAWN as i32);
    a.trap(0);
}

fn k43_wait(a: &mut Asm64, reg: u8) {
    a.mov(R1, reg);
    a.movi(R0, SYS_WAIT as i32);
    a.trap(0);
}

#[test]
fn k43_concurrent() {
    let num = |key| std::env::var(key).unwrap().parse::<usize>().unwrap();
    let quantum = num("K43_QUANTUM");
    let rounds = num("K43_ROUNDS");
    let stack = num("K43_STACK") as u64;
    let fault = num("K43_FAULT") != 0;
    let reverse = num("K43_REVERSE") != 0;
    let memory = num("K43_MEMORY");
    let mut fabric = Fabric::new(memory);
    let (mut core, dom, text, _, _, _) = ext_spawn_setup(&mut fabric);
    let b = fabric.alloc_object("second", 0x4000, ObjectKind::Memory);
    assert!(fabric.place_object(b, 0x40000));
    fabric.grant(dom, b, 0, 0x4000, Permissions::RWS);
    core.address_map.add(0x10000, 0x4000, b);
    let first = k43_child(if reverse { 4 } else { 12 }, true, false);
    let second = k43_child(if reverse { 12 } else { 1 }, false, fault);
    fabric.write_physical(0x10000, &first);
    fabric.write_physical(0x40000, &second);
    fabric.write_physical(0x20000, &11u64.to_le_bytes());
    write_spawn_grant(&mut fabric, 0x30000, 0x8000, 0, 0x4000, 1);
    write_spawn_map(&mut fabric, 0x30028, 0x14000, 0x8000, 0, 0x4000);
    write_spawn_layout(&mut fabric, 0x30050, 0x8000, 0x18000, stack, 0x1c000);
    write_spawn_layout(&mut fabric, 0x30080, 0x4000, 0x18000, stack, 0x1d000);
    // Deliberately overlapping stack and code. Rejection must allocate nothing.
    write_spawn_layout(&mut fabric, 0x300b0, 0x8000, 0x8000, stack, 0x1c000);
    let mut a = Asm64::new();
    for addr in [0x4000, 0x10000] {
        a.movi(R1, addr);
        a.movi(R0, SYS_SEAL as i32);
        a.trap(0);
    }
    k43_spawn(&mut a, 0x4000, first.len(), 0xc0b0, true);
    a.mov(R12, R0);
    k43_spawn(&mut a, 0x4000, first.len(), 0xc050, true);
    a.mov(R9, R0);
    k43_spawn(&mut a, 0x10000, second.len(), 0xc080, false);
    a.mov(R10, R0);
    // Wait on the slower child. The other zombie retains resources until WAIT.
    k43_wait(&mut a, if reverse { R10 } else { R9 });
    k43_wait(&mut a, if reverse { R9 } else { R10 });
    k43_spawn(&mut a, 0x4000, first.len(), 0xc050, true);
    a.mov(R11, R0);
    k43_wait(&mut a, R9); // replay the old handle while its slot is occupied
    k43_wait(&mut a, R11);
    a.movi(R0, SYS_EXIT as i32);
    a.trap(0);
    fabric.write_physical(0, &a.to_bytes());
    install_trap_handler(&mut fabric, 0, 0x4000);
    seal_code_object(&mut fabric, text, dom);
    let mut k = Kernel::new(fabric);
    k.next_phys = 0x80000;
    k.spawn(core);
    k43_log(format!(
        "POLICY quantum={quantum} rounds={rounds} stack={stack} memory={} reverse={reverse} fault={fault}",
        k.fabric.mem_size()
    ));
    k43_state(&k, "boot");
    k.run(quantum, rounds);
    k43_state(&k, "final");
    assert_eq!(k.processes.len(), 3);
    assert_eq!(k.processes[0].exit_code, 11);
    assert_eq!(k.processes[0].core.r[R12 as usize], u64::MAX);
    assert_eq!(k.processes[0].state, ProcessState::Zombie);
    assert!(
        k.processes[1..]
            .iter()
            .all(|p| p.state == ProcessState::Free)
    );
    assert_eq!(k.fabric.domain_count(), 1);
    assert_eq!(k.fabric.objects.len(), 5);
    assert_eq!(k.next_phys, 0x80000 + 2 * (stack + 0x1000));
    assert!(k.next_phys <= memory as u64);
}

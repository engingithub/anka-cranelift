"""Exercise interrupt arbitration between TC156 update and scalar publication."""
from pathlib import Path
import runpy

stage = runpy.run_path(str(Path(__file__).with_name("audit-hi01-initial-authority.py")))

# Only instrument the arithmetic arm, after checked_bit_field returned successfully.
STORE = "let result=core.checked_bit_field(&mut self.fabric,dst,w[4],(w[1]!=7).then_some(w[6]),w[5],w[7])?;"
PUBLISH = "core.write_syscall_result(0,result);return Ok(());"
ANCHOR = STORE + "\n                    " + PUBLISH
WATCH = """
                    #[cfg(test)]
                    if w[1] == 9 {
                        super::HI02_IRQ.with(|probe| {
                            let Some((mode, hits)) = probe.get() else { return };
                            assert_eq!(hits, 0);
                            assert_eq!(result, 3);
                            assert_eq!(core.r[0], SYS_AGGREGATE);
                            assert_eq!(core.protected_syscall_image(), Some((w,k)));
                            assert_eq!(core.event_frames.len(), 1);
                            assert!(!core.interrupts_enabled);
                            let id = core.native_syscall_identity().unwrap();
                            assert_eq!(core.pending.timer, mode == 4);
                            assert!(!core.pending.device);
                            // Read through the ordinary checked interface before publication.
                            assert_eq!(core.checked_bit_field(&mut self.fabric, dst, w[4], None, 0, 0), Ok(4));
                            if mode & 1 != 0 { core.post_timer_interrupt(); }
                            if mode & 2 != 0 { core.post_device_interrupt(); }
                            let pending = (core.pending.timer, core.pending.device);
                            assert!(!core.deliver_pending());
                            assert_eq!((core.pending.timer, core.pending.device), pending);
                            assert_eq!(core.native_syscall_identity(), Some(id));
                            assert_eq!(core.protected_syscall_image(), Some((w,k)));
                            probe.set(Some((mode, hits + 1)));
                        });
                    }
                    """
STATE = """
#[cfg(test)]
std::thread_local! {
    static HI02_IRQ: std::cell::Cell<Option<(u8,usize)>> = std::cell::Cell::new(None);
}
"""
TEST = """
    // Modes 0..3 inject a pending-bit mask, 4 observes a HALT tick,
    // and 5 leaves the HALT tick alone without the in-handler observation.
    fn hi02_increment(mode: u8) {
        use crate::anka64::pointer_frames::{FrameManifest, LocalStorage, ValidatedPointerProgram};
        let mut f = Fabric::new(0x400000);
        let (mut c, domain, text, _, _) = create_process(&mut f, CPU0, "tc156", 0, 0x10000, 0x20000);
        let mut a = Asm64::new();
        a.pframe(0);
        a.plocal(R2, 0);
        // Register the local, narrow to the unit, assign 3, post-increment, then read through the guest ABI.
        let descriptor = 3 | (8 << 13);
        let mut returns = Vec::new();
        for (op, size, arithmetic, value, flags) in
            [(0,8,0,0,0), (1,0,0,8,0), (8,descriptor,0,3,0), (9,descriptor,21,1,2), (7,descriptor,0,0,0)] {
            a.movi(R0,SYS_AGGREGATE as i32);
            a.movi(R1,op); a.movi(R4,size); a.movi(R5,arithmetic);
            a.movi(R6,value); a.movi(R7,flags); a.trap(0);
            returns.push(a.here() as u64 * 4);
            if op == 1 { a.pmov(R2,R0); }
            if op == 9 { a.mov(R8,R0); }
        }
        let exit = a.here() as u64 * 4;
        a.punframe(); a.ret();
        let bytes = a.to_bytes();
        f.write_physical(0,&bytes);
        install_trap_handler(&mut f,0,0x4000);
        seal_code_object(&mut f,text,domain);
        f.register_agent(CPU0,AgentKind::Cpu(CoreId(CPU0.0)),domain);
        let program = ValidatedPointerProgram::validate(&bytes,vec![FrameManifest {
            entry:0, end:bytes.len() as u64, size:16, exits:vec![exit],
            locals:vec![LocalStorage {offset:0,length:8,alignment:8,writable:true,pointer_slot:false}],
        }]).unwrap();
        c.admit_pointer_program(&mut f,program,0,0x20000,0x24000).unwrap();
        let mut k = Kernel::new(f);
        let slot = k.spawn(c).slot;
        for i in 0..3 {
            k.run_process(slot,32);
            let c = &k.processes[slot].core;
            assert_eq!(c.pc,returns[i]);
            match i {
                0 => assert_eq!(c.r[0],0),
                1 => assert!(c.authenticated_pointer(&k.fabric,R0).unwrap().is_some()),
                _ => assert_eq!(c.r[0],3),
            }
        }
        let ptr = k.processes[slot].core.authenticated_pointer(&k.fabric,R2).unwrap().unwrap();
        k.run_process(slot,6);
        assert_eq!(k.processes[slot].core.pc,returns[3]-4);
        // With period two the timer fires on the supervisor HALT after TRAP.
        if mode >= 4 { k.fabric.configure_timer(2); }
        HI02_IRQ.with(|probe| probe.set((mode != 5).then_some((mode,0))));
        k.run_process(slot,2);
        HI02_IRQ.with(|probe| assert_eq!(probe.take(),(mode != 5).then_some((mode,1))));
        let mut pending = (mode & 1 != 0 || mode >= 4, mode & 2 != 0);
        loop {
            let c = &k.processes[slot].core;
            assert_eq!((c.pc,c.r[0]),(returns[3],3));
            assert!(c.interrupts_enabled && c.event_frames.is_empty());
            assert_eq!(c.authenticated_pointer(&k.fabric,R2).unwrap(),Some(ptr));
            assert_eq!((c.pending.timer,c.pending.device),pending);
            if pending == (false,false) { break; }
            k.run_process(slot,1);
            let bits = &k.processes[slot].core.pending;
            // No committed instruction between return and service. One source per boundary.
            assert_eq!(bits.timer as u8 + bits.device as u8 + 1, pending.0 as u8 + pending.1 as u8);
            assert!(!bits.timer || pending.0);
            assert!(!bits.device || pending.1);
            pending = (bits.timer,bits.device);
        }
        for _ in 0..32 {
            if k.processes[slot].core.pc == returns[4] { break; }
            k.run_process(slot,1);
        }
        let c = &k.processes[slot].core;
        assert_eq!((c.pc,c.r[8],c.r[0]),(returns[4],3,4));
        assert!(c.event_frames.is_empty() && k.processes[slot].result.is_none());
    }

    #[test] fn hi02_tc156_plain_tick() { hi02_increment(5); }
    #[test] fn hi02_tc156_control() { hi02_increment(0); }
    #[test] fn hi02_tc156_post_timer() { hi02_increment(1); }
    #[test] fn hi02_tc156_post_device() { hi02_increment(2); }
    #[test] fn hi02_tc156_post_both() { hi02_increment(3); }
    #[test] fn hi02_tc156_halt_tick() { hi02_increment(4); }
"""

if __name__ == "__main__":
    filters = ["hi02_tc156_" + name for name in
               ("control", "post_timer", "post_device", "post_both", "halt_tick", "plain_tick")]
    filters += ["tc156_masked_access_", "tc156_denials_", "p107_event_nested_interrupt_",
                "p107_event_syscall_exports_", "p91d_timer_and_device_simultaneous"]
    stage["run"]([("os", "p82_spawn_wait_single", TEST)], filters,
                 edits=[("os/structures", ANCHOR, STORE + WATCH + PUBLISH),
                        ("os", "#[cfg(test)]\nmod tests {", STATE + "\n#[cfg(test)]\nmod tests {")])

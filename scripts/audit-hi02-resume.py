"""Run the shared-code experiment with protected timer suspension and NE147."""
import json
from pathlib import Path
import runpy
import subprocess
import tempfile

SHARED = runpy.run_path(str(Path(__file__).with_name("audit-hi02-shared-exec.py")))
TEST = """
    #[test]
    fn hi02_delayed_resume() {
        use crate::anka64::os::native_events::{Control,PAUSE,RESUME,FORCE_END};
        use crate::anka64::state::FaultReason;
        for case in ["withdraw","regrant","retire"] {
            HI02_TAG.with(|x|x.set(true));
            let mut f=Fabric::new(0x400000);
            let (core,parent,text,code,_)=lifecycle_test_setup(&mut f);
            let bytes=child_exit_code(42);
            f.write_physical(0x010000,&bytes);
            let mut asm=Asm64::new();
            asm.movi(R1,0x10000); asm.movi(R0,SYS_SEAL as i32); asm.trap(0);
            for _ in 0..3 { emit_spawn_default(&mut asm,0x10000,bytes.len() as i32,0); }
            asm.movi(R1,0); asm.movi(R0,SYS_EXIT as i32); asm.trap(0);
            f.write_physical(0,&asm.to_bytes());
            install_trap_handler(&mut f,0,0x4000);
            seal_code_object(&mut f,text,parent);
            let mut k=Kernel::new(f);
            k.next_phys=0x040000;
            let holder=k.spawn(core);
            let spawn_next=|k:&mut Kernel| {
                let key=k.next_process_key();
                for _ in 0..100 {
                    k.run_process(holder.slot,1);
                    if k.validate_process_key(&key).is_some() {break;}
                }
                assert_eq!(k.validate_message_destination(&key),Some(key.slot));
                let core=&k.processes[key.slot].core;
                assert_eq!(core.address_map.resolve(core.pc),Some((code,0)));
                let ids=k.fabric.domains[&core.domain].capabilities.iter()
                    .filter(|e|e.cap.object()==code && e.cap.permissions().contains(Permissions::EXECUTE))
                    .map(|e|e.authority_id.unwrap()).collect::<Vec<_>>();
                assert_eq!(ids.len(),1);
                (key,core.domain,ids[0])
            };
            let (a,da,old)=spawn_next(&mut k);
            let (b,db,bid)=spawn_next(&mut k);
            let generation=k.fabric.objects[&code].generation;
            let suspend=|k:&mut Kernel,key:ProcessKey| {
                let ctl=k.native_grant_control(holder,key,PAUSE|RESUME|FORCE_END).unwrap();
                let slot=key.slot;
                k.processes[slot].core.enable_protected_context().unwrap();
                k.run_process(slot,1);
                let core=&mut k.processes[slot].core;
                assert_eq!((core.pc,core.r[R1 as usize]),(4,42));
                core.post_timer_interrupt();
                assert!(core.deliver_pending());
                // Stop at the same boundary as run_process before its synchronous handler.
                core.halted=true;
                core.write_register(R1 as usize,99);
                k.native_control(holder,ctl,Control::Pause).unwrap();
                assert!(!k.processes[slot].is_schedulable());
                k.run_process(slot,1);
                assert_eq!(k.processes[slot].core.event_frames.len(),1);
                ctl
            };
            let resume=|k:&mut Kernel,key:ProcessKey,ctl| {
                k.native_control(holder,ctl,Control::Resume).unwrap();
                assert!(k.processes[key.slot].is_schedulable());
                k.handle_async_interrupt(key.slot);
                let core=&k.processes[key.slot].core;
                assert!(core.event_frames.is_empty());
                assert_eq!((core.pc,core.r[R1 as usize]),(4,42));
            };
            let ctl=suspend(&mut k,a);
            assert!(k.fabric.remove_by_authority_id(da,old));
            assert!(k.fabric.find_authorizing_cap(da,code,4,4,Permissions::EXECUTE).is_none());
            k.run_process(b.slot,1);
            assert_eq!(k.processes[b.slot].core.pc,4);
            if case=="retire" {
                k.native_control(holder,ctl,Control::ForceEnd).unwrap();
                assert_eq!(k.processes[a.slot].result,Some(ProcessResult::Forced));
                assert!(k.native_control(holder,ctl,Control::Resume).is_err());
                k.reclaim_process(a.slot);
                assert!(k.validate_process_key(&a).is_none());
                assert!(!k.fabric.domains.contains_key(&da));
            }
            let (c,dc,cid)=spawn_next(&mut k);
            HI02_TAG.with(|x|x.set(false));
            assert!(da!=db && db!=dc && da!=dc);
            assert!(old!=bid && bid!=cid && old!=cid);
            assert!(!k.fabric.remove_by_authority_id(da,old));
            assert!(!k.fabric.remove_by_authority_id(dc,old));
            assert!(k.fabric.has_authority_id(dc,cid) && k.fabric.has_authority_id(db,bid));
            let outcome=if case=="retire" {
                assert_eq!(a.slot,c.slot);
                assert_eq!(a.generation.checked_add(1),Some(c.generation));
                assert!(k.validate_process_key(&a).is_none());
                assert!(k.processes[c.slot].core.event_frames.is_empty());
                let fresh=suspend(&mut k,c);
                assert_ne!(fresh,ctl);
                assert!(k.native_control(holder,ctl,Control::Resume).is_err());
                assert!(k.native_control(holder,ctl,Control::ForceEnd).is_err());
                assert!(k.native_grant_control(holder,a,RESUME).is_err());
                assert!(!k.processes[c.slot].is_schedulable());
                assert_eq!(k.processes[c.slot].core.event_frames.len(),1);
                assert_eq!(k.processes[c.slot].core.r[R1 as usize],99);
                resume(&mut k,c,fresh);
                "old control rejected after reuse"
            } else {
                assert_ne!(a.slot,c.slot);
                if case=="regrant" {
                    let source=HI02_SOURCE.with(|x|x.get().unwrap());
                    let fresh=k.fabric.alloc_authority_id().unwrap();
                    k.fabric.derive_from_authority_id(parent,source,da,0,bytes.len() as u64,
                        Permissions::RX,fresh).unwrap();
                    assert_ne!(fresh,old);
                    assert!(!k.fabric.remove_by_authority_id(da,old));
                }
                resume(&mut k,a,ctl);
                if case=="withdraw" {
                    let core=&mut k.processes[a.slot].core;
                    let StepResult::Fault(f)=core.step(&mut k.fabric) else {panic!("expected denied fetch")};
                    assert_eq!(f.kind,AccessKind::Fetch);
                    assert_eq!(f.reason,FaultReason::NoCapability);
                    assert_eq!(f.object,code);
                    assert_eq!(core.pc,4);
                    k.run_process(a.slot,1);
                    assert_eq!(k.processes[a.slot].result,Some(ProcessResult::ProtectionFault));
                    "restored PC 4, fetch denied"
                } else {
                    k.run_process(a.slot,32);
                    assert_eq!(k.processes[a.slot].result,Some(ProcessResult::Exited(42)));
                    "restored PC 4, exited 42"
                }
            };
            for key in [b,c] {
                k.run_process(key.slot,32);
                assert_eq!(k.processes[key.slot].result,Some(ProcessResult::Exited(42)));
            }
            assert_eq!(k.fabric.objects[&code].generation,generation);
            println!("RESUME {case} A={outcome} B=42 C=42 slots={:?}",[a.slot,b.slot,c.slot]);
        }
    }
"""


def run(work):
    pins, env = SHARED["stage"](work, TEST)
    filters = ["hi02_delayed_resume", "ne147_atomic_wait_pause_wake_and_revocation",
               "ne147_wait_cannot_resume_replaced_or_corrupted_trap", "p82_stale_handle_after_slot_reuse",
               "p107_event_wrong_domain_tampered_header_and_replay_are_no_ops",
               "p107_event_context_identity_rejects_other_thread_but_allows_cpu_migration"]
    cmd = ["cargo", "test", "--release", "--offline", "--locked", "--lib", "--",
           "--test-threads=1", "--nocapture", *filters]
    proc = subprocess.run(cmd, cwd=work, env=env, text=True, stdout=subprocess.PIPE)
    if proc.returncode or f"{len(filters)} passed;" not in proc.stdout:
        raise SystemExit(proc.stdout)
    traces = [s.split("RESUME ")[1] for s in proc.stdout.splitlines() if "RESUME " in s]
    if len(traces) != 3 or not all(f in proc.stdout for f in filters):
        raise SystemExit(proc.stdout)
    print(json.dumps(dict(inputs=pins, command=cmd, traces=traces, passed=len(filters)),
                     sort_keys=True, indent=2))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="hi02-resume-") as tmp:
        run(Path(tmp))

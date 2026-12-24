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

    #[test]
    fn hi02_saved_call_reuse() {
        use crate::anka64::os::native_events::{Control,PAUSE,RESUME,FORCE_END};
        HI02_TAG.with(|x|x.set(true));
        let mut f=Fabric::new(0x400000);
        let (core,_,text,code,_)=lifecycle_test_setup(&mut f);
        let parent=core.domain;
        // Two call sites share a callee. A stops in the first, C in the second.
        let mut child=Asm64::new();
        child.pframe(0); child.call(5); child.call(4);
        child.trap(0); child.punframe(); child.ret();
        child.pframe(1); child.plocal(R4,0); child.movi(R12,42); child.pwrite(R12,R4,1);
        child.pread(R1,R4,1); child.movi(R0,SYS_EXIT as i32); child.punframe(); child.ret();
        let mut image=child.to_bytes();
        assert_eq!(image.len(),56);
        // Version 7 frame table, one writable byte in the callee, no trailing data.
        image.extend([1345400887u64,7,56,2, 0,24,16,0, 24,56,16,1,0,1,1,1, 0,0,0]
            .into_iter().flat_map(u64::to_le_bytes));
        let offset=0x4000-image.len() as u64;
        let base=0x10000+offset;
        f.write_physical(base,&image);
        let mut asm=Asm64::new();
        asm.movi(R1,0x10000); asm.movi(R0,SYS_SEAL as i32); asm.trap(0);
        for _ in 0..3 { emit_spawn_default(&mut asm,base as i32,56,56); }
        f.write_physical(0,&asm.to_bytes());
        install_trap_handler(&mut f,0,0x4000);
        seal_code_object(&mut f,text,parent);
        let mut k=Kernel::new(f);
        k.next_phys=0x040000;
        let holder=k.spawn(core);
        let spawn=|k:&mut Kernel| {
            let key=k.next_process_key();
            for _ in 0..100 {
                k.run_process(holder.slot,1);
                if k.validate_process_key(&key).is_some() {break;}
            }
            assert_eq!(k.validate_message_destination(&key),Some(key.slot));
            let core=&k.processes[key.slot].core;
            assert_eq!(core.address_map.resolve(0),Some((code,offset)));
            assert!(core.return_stack.is_empty() && core.event_frames.is_empty());
            assert_eq!(core.diagnostic_frame_usage(),(0,0));
            assert!(core.diagnostic_pointer_words(R4).is_none());
            (key,core.domain)
        };
        let suspend=|k:&mut Kernel,key:ProcessKey,steps,ret| {
            let ctl=k.native_grant_control(holder,key,PAUSE|RESUME|FORCE_END).unwrap();
            k.run_process(key.slot,steps);
            let core=&mut k.processes[key.slot].core;
            assert_eq!(core.pc,40);
            assert_eq!(core.diagnostic_frame_usage(),(2,1));
            assert_eq!(core.return_stack.len(),1);
            assert_eq!(core.return_stack[0].target,ret);
            let p=core.authenticated_pointer(&k.fabric,R4).unwrap().unwrap();
            core.post_timer_interrupt();
            assert!(core.deliver_pending());
            assert!(core.return_stack.is_empty() && core.diagnostic_pointer_words(R4).is_none());
            core.halted=true;
            k.native_control(holder,ctl,Control::Pause).unwrap();
            assert!(!k.processes[key.slot].is_schedulable());
            (ctl,p)
        };
        let (a,da)=spawn(&mut k);
        let (b,_)=spawn(&mut k);
        let generation=k.fabric.objects[&code].generation;
        let (old,p)=suspend(&mut k,a,6,8);
        let id=k.fabric.domains[&da].capabilities.iter().find(|e|e.cap.object()==code &&
            e.cap.permissions().contains(Permissions::EXECUTE)).unwrap().authority_id.unwrap();
        assert!(k.fabric.remove_by_authority_id(da,id));
        assert!(k.fabric.find_authorizing_cap(da,code,offset+40,4,Permissions::EXECUTE).is_none());
        assert!(k.fabric.scoped_pointer_backing(p,da).is_ok());
        k.run_process(b.slot,32);
        assert_eq!(k.processes[b.slot].result,Some(ProcessResult::Exited(42)));
        k.native_control(holder,old,Control::ForceEnd).unwrap();
        k.reclaim_process(a.slot);
        assert!(!k.fabric.domains.contains_key(&da));
        assert!(k.fabric.scoped_pointers.add(p,da.0,0).is_err());
        let (c,dc)=spawn(&mut k);
        HI02_TAG.with(|x|x.set(false));
        assert_eq!(a.slot,c.slot);
        assert_eq!(a.generation.checked_add(1),Some(c.generation));
        assert_ne!(da,dc);
        let (fresh,q)=suspend(&mut k,c,15,12);
        assert_ne!(p,q);
        assert!(k.fabric.scoped_pointer_backing(p,dc).is_err());
        assert!(k.fabric.scoped_pointer_backing(q,dc).is_ok());
        assert!(k.native_control(holder,old,Control::Resume).is_err());
        assert!(!k.processes[c.slot].is_schedulable());
        k.native_control(holder,fresh,Control::Resume).unwrap();
        k.handle_async_interrupt(c.slot);
        let core=&k.processes[c.slot].core;
        assert_eq!(core.pc,40);
        assert_eq!(core.return_stack.len(),1);
        assert_eq!(core.return_stack[0].target,12);
        assert_eq!(core.diagnostic_frame_usage(),(2,1));
        assert_eq!(core.authenticated_pointer(&k.fabric,R4).unwrap(),Some(q));
        k.run_process(c.slot,4);
        assert_eq!(k.processes[c.slot].core.pc,12);
        assert!(k.processes[c.slot].core.return_stack.is_empty());
        assert!(k.fabric.scoped_pointer_backing(q,dc).is_err());
        k.run_process(c.slot,8);
        assert_eq!(k.processes[c.slot].result,Some(ProcessResult::Exited(42)));
        assert_eq!(k.fabric.objects[&code].generation,generation);
        println!("RESUME saved-call A=retired return=8 pointer=retired B=42 C=42 return=12 slot={}",c.slot);
    }
"""


def run(work):
    pins, env = SHARED["stage"](work, TEST)
    filters = ["hi02_delayed_resume", "hi02_saved_call_reuse", "ne147_atomic_wait_pause_wake_and_revocation",
               "ne147_wait_cannot_resume_replaced_or_corrupted_trap", "p82_stale_handle_after_slot_reuse",
               "p107_event_wrong_domain_tampered_header_and_replay_are_no_ops",
               "p107_event_context_identity_rejects_other_thread_but_allows_cpu_migration"]
    cmd = ["cargo", "test", "--release", "--offline", "--locked", "--lib", "--",
           "--test-threads=1", "--nocapture", *filters]
    proc = subprocess.run(cmd, cwd=work, env=env, text=True, stdout=subprocess.PIPE)
    if proc.returncode or f"{len(filters)} passed;" not in proc.stdout:
        raise SystemExit(proc.stdout)
    traces = [s.split("RESUME ")[1] for s in proc.stdout.splitlines() if "RESUME " in s]
    if len(traces) != 4 or not all(f in proc.stdout for f in filters):
        raise SystemExit(proc.stdout)
    print(json.dumps(dict(inputs=pins, command=cmd, traces=traces, passed=len(filters)),
                     sort_keys=True, indent=2))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="hi02-resume-") as tmp:
        run(Path(tmp))

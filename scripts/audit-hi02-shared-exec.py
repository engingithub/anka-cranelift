"""Compare ordinary spawn and an opt-in exact-ID experiment in disposable Anka sources."""
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
HI = runpy.run_path(str(ROOT / "scripts/audit-hi01.py"))

SEAL = "self.fabric.grant(domain, object, 0, obj_size, Permissions::RX);"
TAG = """if HI02_TAG.with(|x| x.get()) {
            let id=self.fabric.alloc_authority_id().unwrap();
            HI02_SOURCE.with(|x|x.set(Some(id)));
            self.fabric.grant_with_authority_id(domain,object,0,obj_size,Permissions::RX,id).unwrap();
        } else { """ + SEAL + """ }"""
DERIVE = """self.fabric.derive(
            child_dom, &code_parent, code_offset, code_size, Permissions::RX,
        )"""
EXACT = """(if HI02_TAG.with(|x| x.get()) {
            let parent=HI02_SOURCE.with(|x|x.get().unwrap());
            let id=self.fabric.alloc_authority_id().unwrap();
            self.fabric.derive_from_authority_id(domain,parent,child_dom,
                code_offset,code_size,Permissions::RX,id)
        } else { """ + DERIVE + """ })"""

TEST = """
    #[test]
    fn hi02_shared_exec() {
        use crate::anka64::state::FaultReason;
        for case in 0..=7 {
            HI02_TAG.with(|x|x.set(case!=0));
            let mut f=Fabric::new(0x400000);
            let (core,parent,text,code,_)=lifecycle_test_setup(&mut f);
            let bytes=child_exit_code(42);
            f.write_physical(0x010000,&bytes);
            let mut asm=Asm64::new();
            asm.movi(R1,0x10000); asm.movi(R0,SYS_SEAL as i32); asm.trap(0);
            for _ in 0..2 { emit_spawn_default(&mut asm,0x10000,bytes.len() as i32,0); }
            asm.movi(R1,0); asm.movi(R0,SYS_EXIT as i32); asm.trap(0);
            f.write_physical(0,&asm.to_bytes());
            install_trap_handler(&mut f,0,0x4000);
            seal_code_object(&mut f,text,parent);
            let mut k=Kernel::new(f);
            k.next_phys=0x040000;
            k.spawn(core);
            // Schedule only the parent until both children have been published.
            for _ in 0..100 {
                k.run_process(0,1);
                if k.processes.len()==3 {break;}
            }
            HI02_TAG.with(|x|x.set(false));
            assert_eq!(k.processes.len(),3);
            let a=k.processes[1].core.domain;
            let b=k.processes[2].core.domain;
            assert!(a!=b && a!=parent && b!=parent);
            for p in &k.processes[1..] {
                assert_eq!(p.core.address_map.resolve(p.core.pc),Some((code,0)));
            }
            let generation=k.fabric.objects[&code].generation;
            let rx=|f:&Fabric,d|f.domains[&d].capabilities.iter()
                .filter(|e|e.cap.object()==code && e.cap.permissions().contains(Permissions::EXECUTE))
                .map(|e|e.authority_id).collect::<Vec<_>>();
            let ids=rx(&k.fabric,b);
            assert_eq!(ids.len(),1);
            assert_eq!(rx(&k.fabric,a).len(),1);
            if case==0 {
                assert_eq!(rx(&k.fabric,a),vec![None]);
                assert_eq!(ids,vec![None]);
                // Adding and dropping a tagged copy leaves the original RX.
                let id=k.fabric.alloc_authority_id().unwrap();
                k.fabric.grant_with_authority_id(a,code,0,bytes.len() as u64,Permissions::RX,id).unwrap();
                assert!(k.fabric.remove_by_authority_id(a,id));
                assert_eq!(rx(&k.fabric,a),vec![None]);
            } else {
                let source=rx(&k.fabric,parent)[0].unwrap();
                let old=rx(&k.fabric,a)[0].unwrap();
                assert_ne!(old,ids[0].unwrap());
                assert!(!k.fabric.remove_by_authority_id(b,old));
                let add=|f:&mut Fabric| {
                    let fresh=f.alloc_authority_id().unwrap();
                    assert_ne!(fresh,old);
                    f.derive_from_authority_id(parent,source,a,0,bytes.len() as u64,Permissions::RX,fresh).unwrap();
                    fresh
                };
                match case {
                    4=>assert!(k.fabric.remove_by_authority_id(parent,source)),
                    5=>k.fabric.revoke(code),
                    _=>{
                        if case==2 {add(&mut k.fabric);}
                        if case==7 {
                            let read=k.fabric.alloc_authority_id().unwrap();
                            k.fabric.derive_from_authority_id(parent,source,a,0,bytes.len() as u64,
                                Permissions::READ,read).unwrap();
                        }
                        if case==6 {
                            k.run_process(1,1);
                            assert_eq!(k.processes[1].core.r[R1 as usize],42);
                        }
                        assert!(k.fabric.remove_by_authority_id(a,old));
                        if case==7 {
                            assert!(k.fabric.find_authorizing_cap(a,code,0,4,Permissions::READ).is_some());
                            assert!(k.fabric.find_authorizing_cap(a,code,0,4,Permissions::EXECUTE).is_none());
                        }
                        if case==3 {
                            let fresh=add(&mut k.fabric);
                            assert!(!k.fabric.remove_by_authority_id(a,old));
                            assert_eq!(rx(&k.fabric,a),vec![Some(fresh)]);
                        }
                    }
                }
            }
            assert_eq!(rx(&k.fabric,b),ids);
            assert_eq!(k.fabric.objects[&code].generation==generation,case!=5);
            for slot in 1..=2 {
                let denied=case==5 || (slot==1 && matches!(case,1|6|7));
                if denied {
                    let c=&mut k.processes[slot].core;
                    let pc=c.pc;
                    let StepResult::Fault(fault)=c.step(&mut k.fabric) else {panic!("expected denied fetch")};
                    assert_eq!(pc,if case==6 {4}else{0});
                    assert_eq!(fault.object,code);
                    assert_eq!(fault.kind,AccessKind::Fetch);
                    assert_eq!(fault.reason,if case==5 {FaultReason::StaleGeneration}else if case==7 {FaultReason::WrongPermission}else{FaultReason::NoCapability});
                    assert_eq!(c.pc,pc);
                }
                k.run_process(slot,32);
                let expected=if denied {ProcessResult::ProtectionFault}else{ProcessResult::Exited(42)};
                assert_eq!(k.processes[slot].result,Some(expected));
            }
            println!("SHARED {case} A={:?} B={:?}",k.processes[1].result,k.processes[2].result);
        }
    }

"""


def stage(work, test):
    for name in HI["TREES"]:
        shutil.copytree(HI["ANKA"] / name, work / name)
    for name in HI["FILES"]:
        (work / name).parent.mkdir(exist_ok=True)
        shutil.copyfile(HI["ANKA"] / name, work / name)
    pins = HI["pin"](work)
    if pins != HI["pin"](HI["ANKA"]):
        raise SystemExit("Anka inputs changed during staging")
    path = work / "src/anka64/os.rs"
    src = path.read_text()
    anchor = "    #[test]\n    fn p82_spawn_wait_single()"
    if src.count(SEAL) != 1 or src.count(DERIVE) != 2 or src.count(anchor) != 1:
        raise SystemExit("Review seal, default and extended spawn anchors")
    src = src.replace(SEAL, TAG).replace(DERIVE, EXACT, 1).replace(anchor, test + anchor)
    path.write_text(src + """
#[cfg(test)]
std::thread_local! {
    static HI02_SOURCE: std::cell::Cell<Option<crate::anka64::state::AuthorityId>> = std::cell::Cell::new(None);
    static HI02_TAG: std::cell::Cell<bool> = std::cell::Cell::new(false);
}
""")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ANKA_", "CARGO_", "RUST"))}
    env["CARGO_TARGET_DIR"] = str(work / "target")
    return pins, env


def run(work):
    pins, env = stage(work, TEST)
    cmd = ["cargo", "test", "--release", "--offline", "--locked", "--lib", "--",
           "--test-threads=1", "--nocapture", "hi02_shared_exec", "p82_spawn_", "p92a_drop_",
           "s6_child_authority_derived_from_parent", "p93a_9_sender_drop_", "p93a_10_sender_death_"]
    proc = subprocess.run(cmd, cwd=work, env=env, text=True, stdout=subprocess.PIPE)
    if proc.returncode:
        print(proc.stdout)
        proc.check_returncode()
    traces = [s.split("SHARED ")[1] for s in proc.stdout.splitlines() if "SHARED " in s]
    if len(traces) != 8 or "9 passed;" not in proc.stdout:
        raise SystemExit(proc.stdout)
    print(json.dumps(dict(inputs=pins, command=cmd, traces=traces, passed=9), sort_keys=True, indent=2))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="hi02-shared-") as tmp:
        run(Path(tmp))

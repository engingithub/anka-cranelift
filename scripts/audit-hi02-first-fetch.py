"""Inject deterministic post-admission events only in a disposable Anka build."""
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
HI = runpy.run_path(str(ROOT / "scripts/audit-hi01.py"))
STORAGE = "os/compiler_retry/publication/consumer/published/storage"

HOOK = """
#[cfg(test)]
std::thread_local! {
    pub(crate) static MODE: std::cell::Cell<u8> = std::cell::Cell::new(0);
    pub(crate) static CHANGE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    pub(crate) static IDS: std::cell::Cell<Option<(super::state::AgentId,super::state::ObjectId,super::state::ObjectId)>> = std::cell::Cell::new(None);
    pub(crate) static TRACE: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
}
"""
EVENT = """
        #[cfg(test)]
        if admitted && gated {
            MODE.with(|mode| {
                if mode.get()==0 {return;}
                let core=&kernel.processes[target.unwrap().slot].core;
                let entry=core.address_map.resolve(core.pc).unwrap().0;
                let app=artifact.key.object;
                assert_ne!(entry,app);
                IDS.with(|ids|assert!(ids.replace(Some((core.agent,entry,app))).is_none()));
                match mode.get() {
                    1|5=>{},
                    2=>CHANGE.with(|f|f.borrow_mut().take().unwrap()()),
                    3=>kernel.fabric.revoke(entry),
                    4=>kernel.fabric.revoke(app),
                    _=>unreachable!()
                }
            });
        }
"""
TRACE = """
        #[cfg(test)]
        super::dev_runner::IDS.with(|ids|{
            if let Some((agent,_,app))=ids.get() {
                if agent==self.agent && super::dev_runner::MODE.with(|m|m.get()==5)
                    && self.address_map.resolve(self.pc).unwrap().0==app {
                    assert_eq!(super::dev_runner::TRACE.with(|t|t.borrow().len()),1);
                    fabric.revoke(app);
                }
            }
        });
        let fetched=self.fetch_word(fabric);
        #[cfg(test)]
        super::dev_runner::IDS.with(|ids|{
            if let Some((agent,entry,app))=ids.get() {
                if agent!=self.agent {return;}
                let obj=self.address_map.resolve(self.pc).unwrap().0;
                let region=if obj==app {"app"}else if obj==entry {"launcher"}else{"other"};
                let status=match &fetched {
                    Ok(_)=>"ok".to_string(),
                    Err(StepResult::Fault(f))=>format!("{:?}",f.reason),
                    _=>panic!("unexpected fetch result")
                };
                super::dev_runner::TRACE.with(|t|t.borrow_mut().push(format!("{region}/{status}")));
            }
        });
        match fetched {
"""
TEST = """
#[test]
fn hi02_first_fetch() {
    use crate::anka64::dev_runner::{MODE,CHANGE,IDS,TRACE};
    use std::sync::Arc;
    for case in 1..=5 {
        let(mut k,_,_t,mut s,mut p)=returning();
        let before=charge(&k);
        let policy=Arc::new(Mutex::new(ExecutePolicy::new(p.manifest,p.bytes.clone(),7)));
        let view=k.retrieve_stored_compiler_image(&mut s,p.manifest,caller(),read_limits(),&mut p).unwrap();
        MODE.with(|m|m.set(case));
        if case==2 {
            let q=policy.clone();
            CHANGE.with(|f|*f.borrow_mut()=Some(Box::new(move||q.try_lock().unwrap().valid=false)));
        }
        let run=view.launch(policy.as_ref(),0,config()).unwrap();
        let result=run.execution().child_result.clone();
        drop(run);
        MODE.with(|m|m.set(0));
        assert!(IDS.with(|ids|ids.take()).is_some());
        let trace=TRACE.with(|t|t.take());
        assert_eq!(policy.lock().unwrap().valid,case!=2);
        assert_eq!(k.stored_launch_revision(),1);
        assert_eq!(charge(&k),before);
        println!("HI02 {case} {result:?} {}",trace.join(","));
        if case<=2 {
            assert_eq!(result,ProcessResult::Exited(42));
            assert!(trace.iter().any(|x|x=="app/ok"));
        } else {
            assert_eq!(result,ProcessResult::ProtectionFault);
            match case {
                3=>assert_eq!(trace,["launcher/StaleGeneration"]),
                4=>assert_eq!(trace,["launcher/ok"]),
                5=>assert_eq!(trace,["launcher/ok","app/StaleGeneration"]),
                _=>unreachable!()
            }
        }
    }
}
"""


def insert(path, anchor, replacement):
    src = path.read_text()
    if src.count(anchor) != 1:
        raise ValueError(f"Review anchor in {path.name}")
    path.write_text(src.replace(anchor, replacement))


def run(work):
    for name in HI["TREES"]:
        shutil.copytree(HI["ANKA"] / name, work / name)
    for name in HI["FILES"]:
        (work / name).parent.mkdir(exist_ok=True)
        shutil.copyfile(HI["ANKA"] / name, work / name)
    pins = HI["pin"](work)
    if pins != HI["pin"](HI["ANKA"]):
        raise SystemExit("Anka changed during staging")
    src = work / "src/anka64"
    runner = src / "dev_runner.rs"
    anchor = "        let attached = if !admitted"
    insert(runner, anchor, EVENT + anchor)
    insert(src / "core.rs", "        match self.fetch_word(fabric) {\n", TRACE)
    for path, extra in [(runner, HOOK), (src / STORAGE / "tests/retrieval/launch.rs", TEST)]:
        with path.open("a") as stream:
            stream.write(extra)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ANKA_", "RUST", "CARGO_"))}
    env["CARGO_TARGET_DIR"] = str(work / "target")
    cmd = ["cargo", "test", "--release", "--offline", "--locked", "--lib", "--",
           "--test-threads=1", "--nocapture", "hi02_first_fetch", "sr110_live_kernel_"]
    proc = subprocess.run(cmd, cwd=work, env=env, text=True, stdout=subprocess.PIPE)
    if proc.returncode:
        print(proc.stdout)
    proc.check_returncode()
    traces = [line.split("HI02 ")[1] for line in proc.stdout.splitlines() if "HI02 " in line]
    if len(traces) != 5 or "8 passed;" not in proc.stdout:
        raise SystemExit("Review test selection")
    if traces[0][2:] != traces[1][2:]:
        raise SystemExit("Policy change altered the control trace")
    print(json.dumps(dict(inputs=pins, command=cmd, traces=traces, passed=8), sort_keys=True, indent=2))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="hi02-fetch-") as tmp:
        run(Path(tmp))

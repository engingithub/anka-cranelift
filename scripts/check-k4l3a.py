"""Capture hosted general-kernel launches in a disposable copy of local Anka."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "verification/reference"))
from k4l.verify_concurrent import verify, controls

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT.parent / "anka"
PROBE = ROOT / "verification/reference/k4l/concurrent.rs"
# quantum, round budget, stack bytes per child, RAM bytes, reverse, fault
CASES = {
    "slow-a": (64, 128, 4096, 8388608, False, False),
    "slow-b": (4, 192, 8192, 4194304, True, False),
    "fault-b": (8, 128, 4096, 4194304, False, True),
}


def instrument(src):
    with (src / "core.rs").open("a") as f:
        f.write("""
#[cfg(test)]
impl AddressMap {
    pub(crate) fn k43_entries(&self) -> impl Iterator<Item=(u64,u64,ObjectId,u64)> + '_ {
        self.entries.iter().map(|e|(e.virt_base,e.size,e.object,e.obj_offset))
    }
}
""")
    path = src / "os.rs"
    text = path.read_text()

    def after(anchor, code, count=1):
        nonlocal text
        if text.count(anchor) != count:
            raise ValueError(f"review anchor: {anchor}")
        text = text.replace(anchor, anchor + "\n" + code + "\n")

    after("mod tests {", PROBE.read_text())
    after("pub fn run(&mut self, quantum: usize, max_rounds: usize) {",
          'tests::k43_log(format!("RUN {quantum} {max_rounds}"));')
    after("fn run_process(&mut self, idx: usize, quantum: usize) {", """
        let p=&self.processes[idx];
        tests::k43_log(format!("TURN {}:{} {} {} {}",idx,p.generation,quantum,p.core.pc,p.core.event_frames.len()));
    """)
    after("fn handle_spawn(&mut self, idx: usize) {",
          'tests::k43_state(self,"request");')
    after("let handle = self.install_lifecycle(idx, child_key);",
          'tests::k43_state(self,"publish");', 2)
    after("let raw_handle = self.processes[idx].core.r[R1 as usize];",
          'tests::k43_log(format!("WAIT {idx} {raw_handle}"));')
    after("// Child still running — block the parent",
          'tests::k43_log(format!("BLOCK {idx} {child_idx}"));')
    after("self.processes[slot].result = Some(result);", """
        tests::k43_log(format!("EXIT {slot}:{} {:?}",self.processes[slot].generation,self.processes[slot].result.as_ref().unwrap()));
    """)
    after("fn resume_from_trap(&mut self, idx: usize) {", """
        if idx==0 {
            let c=&self.processes[idx].core;
            tests::k43_log(format!("RESUME {idx} {} {} {}",c.r[0],c.r[1],c.event_frames.len()));
        }
    """)
    after("fn reclaim_process(&mut self, slot: usize) {",
          'tests::k43_state(self,"reap-request");')
    after("// --- Advance generation: Free(g+1) or Retired ---",
          'tests::k43_log(format!("RELEASE {slot} {} {}", self.fabric.objects.len(),self.fabric.domain_count()));')
    path.write_text(text.replace("mod tests {", "pub(crate) mod tests {", 1))
    # Capture actual fetched words separately from scheduler turns.
    core = src / "core.rs"
    anchor = "Ok(word) => self.execute_fetched(fabric, word),"
    if core.read_text().count(anchor) != 1:
        raise ValueError("review instruction fetch")
    core.write_text(core.read_text().replace(anchor, """
        Ok(word) => {
            super::os::tests::k43_log(format!("FETCH {} {} {:08x}",self.domain.0,self.pc,word));
            self.execute_fetched(fabric,word)
        },"""))
    # Observe the existing upstream service-settlement test unchanged.
    events = src / "os/native_events/tests.rs"
    contents = events.read_text()
    start = contents.index("fn ne147_wait_collection_is_deferred_until_service_settlement()")
    end = contents.index("\n}", start)
    test = contents[start:end]
    for label, anchor in [
        ("unsettled", "k.native_settle_operation(service,job,OperationAction::CancelNoEffect).unwrap();"),
        ("settled", "assert!(k.processes[parent.slot].is_schedulable());"),
    ]:
        if test.count(anchor) != 1:
            raise ValueError(f"review NE147 {label}")
        test = test.replace(anchor, f'crate::anka64::os::tests::k43_state(&k,"{label}");\n    ' + anchor)
    events.write_text(contents[:start]+test+contents[end:])


def capture(work, out):
    for name in ("src", "config", "examples", "theories", "userspace", "scripts"):
        shutil.copytree(SOURCE/name, work/name)
    for name in ("Cargo.toml", "Cargo.lock", "LICENSE"):
        shutil.copyfile(SOURCE/name, work/name)
    src = work/"src/anka64"
    with (out/"upstream.sha256").open("w") as manifest:
        for name in ("os.rs", "core.rs", "core/addressing.rs", "fabric.rs", "state.rs",
                     "os/application_entry.rs", "os/native_events.rs", "guest_compiler.rs",
                     "os/native_events/tests.rs", "isa.rs"):
            print(hashlib.sha256((src/name).read_bytes()).hexdigest(),
                  " src/anka64/" + name, file=manifest)
    instrument(src)
    env = {k: v for k, v in os.environ.items() if not k.startswith("ANKA_")}
    env["CARGO_TARGET_DIR"] = str(work/"target")
    for name, policy in [*CASES.items(), ("settlement", ())]:
        path = out/(name+".trace")
        for key, val in zip("QUANTUM ROUNDS STACK MEMORY REVERSE FAULT".split(), policy):
            env["K43_"+key] = str(int(val))
        env["K43_TRACE"] = str(path)
        test = ("anka64::os::native_events::tests::ne147_wait_collection_is_deferred_until_service_settlement"
                if not policy else "anka64::os::tests::k43_concurrent")
        p = subprocess.run(["cargo", "test", "--offline", "--locked", "--lib", "--",
                            test, "--exact"], cwd=work,
                           env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        if p.returncode or "1 passed; 0 failed" not in p.stdout:
            raise SystemExit(p.stdout)
        print(f"Captured {name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record", type=Path, help="save a new candidate directory for review")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="k4l3a-") as tmp:
        work = Path(tmp)
        out = work / "observed"
        out.mkdir()
        capture(work, out)
        for case, policy in CASES.items():
            trace = (out / (case+".trace")).read_text()
            verify(trace, policy)
            controls(trace, policy)
        verify((out/"settlement.trace").read_text(), None)
        if args.record:
            shutil.copytree(out, args.record)
            return
        expected = ROOT / "docs/evidence/k4l3a"
        for name in sorted({f.name for f in out.iterdir()} | {f.name for f in expected.iterdir()}):
            if (out/name).read_bytes() != (expected/name).read_bytes():
                raise SystemExit(f"Review K4L.3a drift in {name}")
        print("PASS K4L.3a hosted schedules, settlement and trace controls")


if __name__ == "__main__":
    main()

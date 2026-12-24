"""Observe existing Anka tests in a disposable source copy. No live boot or provider."""
import argparse
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BASE = runpy.run_path(str(ROOT / "scripts/audit-hi01.py"))
ANKA = BASE["ANKA"]
FILTERS = ("hb110_", "hb117_", "su116_", "rr110_", "sr110_", "p93h3_", "p108_input_bridge_")
SUITES = ("setup/test_login", "setup/test_holder_login", "setup/test_publication",
          "enrollment_provider/test_boot_authority", "setup/test_boot", "setup/test_boot_observation")
CASES = {
    "p93h3_registered_bytecode_runs_through_vlb_and_sys_spawn": ["developer"],
    "sr110_live_kernel_launches_stored_bytes_and_retains_charge_until_drop": ["allowed"],
    "sr110_live_kernel_default_policy_denies_without_consuming_admission": ["default-deny"],
    "sr110_live_kernel_commit_revocation_stale_time_and_unwind_refund":
        ["revoked", "stale-time", "unwind"],
}


def observe(work):
    """Only add observations in the staged copy. Fail if a source anchor moves."""
    def before(file, anchor, code):
        p = work / "src/anka64" / file
        s = p.read_text()
        if s.count(anchor) != 1:
            raise ValueError(f"Review observation point {file}: {anchor}")
        p.write_text(s.replace(anchor, code + "\n" + anchor))

    # The fixture also runs a large guest compiler. Record just the first
    # request and first decoded word in each domain during this runner call.
    core = work / "src/anka64/core.rs"
    with core.open("a") as f:
        f.write("""
thread_local! {
    static HI01: std::cell::RefCell<Option<std::collections::BTreeSet<(u64,bool)>>> =
        const { std::cell::RefCell::new(None) };
}
pub(crate) struct Hi01;
impl Hi01 {
    pub(crate) fn start(enabled:bool, gated:bool) -> Self {
        if enabled {
            HI01.with(|state| *state.borrow_mut() = Some(Default::default()));
            eprintln!("HI01 begin {}",gated);
        }
        Self
    }
    pub(crate) fn prepared(domain:u64, pc:u64) {
        if HI01.with(|state| state.borrow().is_some()) {
            eprintln!("HI01 prepared {} {}",domain,pc);
        }
    }
    fn fetch(domain:u64, pc:u64, success:bool) {
        if HI01.with(|state| state.borrow_mut().as_mut().is_some_and(|s| s.insert((domain,success)))) {
            eprintln!("HI01 {} {} {}",if success {"fetched"} else {"request"},domain,pc);
        }
    }
}
impl Drop for Hi01 {
    fn drop(&mut self) { HI01.with(|state| *state.borrow_mut()=None); }
}
""")
    before("dev_runner.rs", "    let gated=admit.is_some();",
           '    let _hi01=super::core::Hi01::start(admit.is_some() || std::env::var_os("HI01_DEV").is_some(),admit.is_some());')
    before("os.rs", "        let key = self.spawn(core);",
           '        super::core::Hi01::prepared(core.domain.0,core.pc);')
    before("dev_runner.rs", "        let admitted = if gated {",
           '        if gated { eprintln!("HI01 check {}",target.is_some()); }')
    before("dev_runner.rs", "        let attached = if !admitted {",
           '        if gated { eprintln!("HI01 result {}",admitted); }')
    before("core.rs", "        match self.fabric_read(fabric, self.pc, 0, Width::Word, AccessKind::Fetch) {",
           '        Hi01::fetch(self.domain.0,self.pc,false);')
    before("core.rs", "        let insn = decode(word);",
           '        Hi01::fetch(self.domain.0,self.pc,true);')
    before("os/compiler_retry/publication/consumer/published/storage/launch.rs",
           "                    Ok(())\n                })();",
           '                    eprintln!("HI01 commit {}",state.revision);')


def analyze(case, body):
    prepared = [row[1:] for row in body if row[0] == "prepared"]
    if len(prepared) != 2 or prepared[0][0] == prepared[1][0]:
        raise ValueError(f"{case}: expected supervisor and child in distinct domains: {prepared}")
    child, pc = prepared[1]
    events = [row for row in body if row[0] not in ("request", "fetched") or row[1] == child]
    expected = {
        "developer": ["prepared", "prepared"],
        "allowed": ["prepared", "prepared", "check", "commit", "result"],
        "unwind": ["prepared", "prepared", "check"],
    }.get(case, ["prepared", "prepared", "check", "result"])
    prefix = events[:len(expected)]
    if [r[0] for r in prefix] != expected or any(
        r == ["check", "false"] or (r[0] == "commit" and r != ["commit", "1"]) or
        (r[0] == "result" and r[1] != str(case == "allowed").lower()) for r in prefix
    ):
        raise ValueError(f"{case}: incorrect admission order {events[:8]}")
    tail = events[len(expected):]
    if case in ("developer", "allowed"):
        if tail[:2] != [["request", child, pc], ["fetched", child, pc]]:
            raise ValueError(f"{case}: first child fetch missing")
    elif tail:
        raise ValueError(f"{case}: unexpected event after rejection {tail[:2]}")
    return {"case": case, "supervisor_domain": int(prepared[0][0]), "child_domain": int(child),
            "initial_pc": int(pc), "order": [" ".join(r) for r in events[:len(expected)+2]],
            "child_fetch_observed": bool(tail)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--loopback", action="store_true", help="also run isolated Python TLS and provider tests")
    args = parser.parse_args()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ANKA_", "RUST", "CARGO_", "PYTHON"))}
    with tempfile.TemporaryDirectory(prefix="hi01-boot-") as tmp:
        work = Path(tmp)
        for name in BASE["TREES"]:
            shutil.copytree(ANKA / name, work / name)
        for name in BASE["FILES"]:
            (work / name).parent.mkdir(exist_ok=True)
            shutil.copyfile(ANKA / name, work / name)
        snapshot = json.loads((ROOT / "docs/evidence/hi01/default.json").read_text())
        pins = BASE["pin"](work)
        if pins != BASE["pin"](ANKA) or pins != snapshot["inputs"]:
            raise SystemExit("Review HI01 input drift and re-pin the inventory before tracing.")
        env["CARGO_TARGET_DIR"] = str(work / "target")

        def run(cmd):
            proc = subprocess.run(cmd, cwd=work, env=env, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT, text=True)
            if proc.returncode:
                raise SystemExit(proc.stdout[-1800:])
            return proc.stdout

        report = {"source": pins["src"], "rustc": run(["rustc", "-V"]).strip()}
        cargo = ["cargo", "test", "--release", "--offline", "--locked", "--lib"]
        baseline = run([*cargo, "--", "--test-threads=1", *FILTERS])
        passed = [s.split(" ... ")[0].split("::")[-1] for s in baseline.splitlines()
                  if s.startswith("test ") and s.endswith(" ... ok")]
        if not all(any(f in name for name in passed) for f in FILTERS) or not set(CASES) <= set(passed):
            raise SystemExit("Missing baseline coverage")
        report["rust_passed"] = sorted(passed)
        report["ignored"] = sorted(s.split(" ... ")[0].split("::")[-1] for s in baseline.splitlines()
                                   if s.startswith("test ") and " ... ignored" in s)
        if args.loopback:
            report["fixtures"] = {}
            for suite in SUITES:
                text = run(["python3", "-B", "scripts/"+suite+".py", "-v"])
                names = [s.split()[0] for s in text.splitlines() if s.startswith("test_") and s.endswith(" ... ok")]
                if not names or not text.rstrip().endswith("OK"):
                    raise SystemExit(f"Check {suite}: no passing fixtures or suite skipped")
                report["fixtures"][suite] = names
        observe(work)
        report["runs"] = []
        for test, cases in CASES.items():
            env.pop("HI01_DEV", None)
            if cases == ["developer"]:
                env["HI01_DEV"] = "1"
            text = run([*cargo, test, "--", "--nocapture", "--test-threads=1"])
            parts = text.split("HI01 begin ")[1:]
            if "test result: ok. 1 passed;" not in text or len(parts) != len(cases):
                raise SystemExit(f"{test}: {len(parts)} launches, expected {len(cases)}\n{text[-900:]}")
            for case, part in zip(cases, parts):
                if part.splitlines()[0] != str(case != "developer").lower():
                    raise SystemExit("Unexpected launch profile")
                events = [s.split("HI01 ", 1)[1].split() for s in part.splitlines() if "HI01 " in s]
                report["runs"].append(analyze(case, events))
        print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()

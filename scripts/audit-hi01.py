"""HI01 compiler observations. Run in a temporary copy of the current Anka files."""
import argparse
from collections import Counter
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ANKA = Path(__file__).resolve().parents[2] / "anka"
TREES = ("src", "config", "examples", "theories", "userspace", "scripts")
FILES = ("Cargo.toml", "Cargo.lock", "LICENSE", "docs/HARDWARE_INTERFACE_COMPLETENESS.md")
TYPES = set("""Anka64Core AddressMap Fabric FabricTimer DeviceController DeviceRegistry
BlockController NicController PhysicalPlacementManager ValidatedPointerProgram
ScopedPointers ScopedPointer PointerCells""".split())
SPAN = re.compile(r"// scope \d+ at src/anka64/([\w/]+\.rs):(\d+):(\d+): (\d+):(\d+)$")
CALL = re.compile(r"^(.+?) = ([\w:]+)\((.*)\) -> ")
LOCAL = re.compile(r"(_\d+): (?:&(?:mut )?)?(?:\w+::)*(\w+)\b")
TYPE = re.compile(r"\b(?:%s)\b" % "|".join(sorted(TYPES)))
# A field projected from a typed local or from a typed parent place in MIR.
FIELD = re.compile(r"(?:\(\*)?(_\d+)\)?\.\d+:")
NESTED = re.compile(r": (?:\w+::)*(\w+)\)\)?\.\d+:")
NEEDED = {
    "prepare_process": {"select_pointer_process_launcher", "admit_pointer_program"},
    "run_process_with_exit_stop": {"step", "deliver_pending"},
    "tick_devices": {"post_device_interrupt", "post_timer_interrupt"},
    "resume_from_trap": {"event_return"},
    "reclaim_process": {"retire_all_pointer_frames", "destroy_domain"},
    "drain_completions": {"write_syscall_result"},
}


def pin(root, names=TREES + FILES):
    result = {}
    for name in names:
        p = root / name
        files = sorted(x for x in p.rglob("*") if x.is_file()) if p.is_dir() else [p]
        h = hashlib.sha256()
        for x in files:
            h.update(x.relative_to(root).as_posix().encode() + b"\0")
            h.update(hashlib.sha256(x.read_bytes()).digest())
        result[name] = h.hexdigest()
    return result


def scan(mir, root):
    """Produce source observations, not a call graph or a count of runtime effects.

    Use the type of each MIR local and projected parent. Keep mutable borrows
    distinct from assignments since helpers can mutate through an alias.
    Preserve both direct and out-of-module evidence for later route review.
    """
    lines, rows = {}, set()
    caller = None
    for raw in mir:
        if raw.startswith("fn "):
            caller = re.sub(r"<impl at .*?>::", "", raw[3:].split("(", 1)[0])
            local = dict(LOCAL.findall(raw.split(" -> ", 1)[0]))
            continue
        if raw.startswith("}"):
            caller = None
        if not caller:
            continue
        stmt = raw.strip()
        if stmt.startswith("let "):
            local.update(LOCAL.findall(stmt.split(";", 1)[0]))
            continue
        if "// scope " not in raw:
            continue
        location = SPAN.search(stmt)
        if not location:
            continue
        file, start, col, end, stop = location.groups()
        os_path = file == "os.rs" or file.startswith("os/")
        stmt = stmt[:location.start()].strip()
        call = CALL.match(re.sub(r"<impl ([\w:]+)>", r"\1", stmt))
        kind, target = "", ""
        if call:
            _, path, args = call.groups()
            owner = path.split("::")[-2:-1]
            args_types = {local.get(v) for v in re.findall(r"\b_\d+\b", args)}
            if owner and owner[0] in TYPES:
                kind, target = "call", path
            elif args_types & TYPES:
                kind, target = "passes-machine-value", path
            elif os_path and ("::Kernel::" in path or "Device" in path or "dispatch::Driver" in path):
                kind, target = "route", path
        if not kind and os_path and " = " in stmt:
            lhs, rhs = stmt.split(" = ", 1)
            def fields(expr):
                return ({local.get(v) for v in FIELD.findall(expr)} |
                        set(NESTED.findall(expr))) & TYPES
            writes, reads = fields(lhs), fields(rhs)
            if writes:
                kind, target = "field-write", "+".join(sorted(writes))
            elif reads or TYPE.search(rhs) and re.search(r"\.\d+:", rhs):
                kind = "borrow-mut" if rhs.startswith("&mut ") else "read/borrow"
                target = "+".join(sorted(reads or set(TYPE.findall(rhs))))
            elif " -> " in rhs and re.match(r"(?:move |copy )?_\d+\(", rhs):
                kind, target = "indirect", "unresolved"
        if not kind:
            continue
        if file not in lines:
            lines[file] = (root / "src/anka64" / file).read_text().splitlines()
        a, c, b, d = map(int, (start, col, end, stop))
        src = lines[file][a-1:b]
        if not src:
            raise ValueError((file, a, b, len(lines[file])))
        src[-1] = src[-1][:d-1]
        src[0] = src[0][c-1:]
        snippet = " ".join(" ".join(src).split())[:140].rstrip()
        rows.add(("os" if os_path else "related", file, a, c, b, d, caller, kind, target, snippet))
    return sorted(rows)


def check(rows):
    calls = {}
    for group, file, _, _, _, _, caller, kind, target, snippet in rows:
        if file == "os.rs" and kind == "call":
            fn = caller.split("::{closure")[0].split("::")[-1]
            calls.setdefault(fn, set()).add(target.split("::")[-1])
    for fn, required in NEEDED.items():
        missing = required - calls.get(fn, set())
        if missing:
            raise SystemExit(f"Missing HI01 witnesses in {fn}: {missing}")
    for fn, field in [("prepare_process", "trap_vector"), ("resume_from_trap", "pc"),
                      ("resume_from_trap", "halted"), ("run_process_with_exit_stop", "halted")]:
        if not any(r[1] == "os.rs" and r[6].endswith("::"+fn) and r[7] == "field-write"
                   and "."+field in r[9] for r in rows):
            raise SystemExit(f"Missing HI01 field write: {fn}.{field}")
    for name in ("commit_file_reference", "commit_stdio_reference"):
        if not any(r[0] == "os" and r[7] == "call" and r[8].endswith("::"+name) for r in rows):
            raise SystemExit("Missing protected result path: "+name)


def regressions(work, env):
    """Build separate integration tests without touching the source crate's manifest."""
    filters = ("p82_ p84b p91d_ p91e_ p92f p107_event_ p107_frame_ p108_input_ p93g3_").split()
    repo = Path(__file__).resolve().parents[1]
    probe = work / "probes"
    (probe / "tests").mkdir(parents=True)
    shutil.copytree(repo / "mcpur2/src", probe / "board/src")
    shutil.copyfile(repo / "mcpur2/Cargo.toml", probe / "board/Cargo.toml")
    shutil.copyfile(work / "Cargo.lock", probe / "Cargo.lock")
    for name in ("kernel_authority", "trap_entry", "trap_return"):
        shutil.copyfile(repo / f"tests/{name}.rs", probe / f"tests/{name}.rs")
    (probe / "Cargo.toml").write_text(
        '[package]\nname="hi01-tests"\nversion="0.1.0"\nedition="2021"\n'
        '[dependencies]\nanka={path=".."}\nmcpur2={path="board"}\n')
    results = []
    for cwd, args in [(work, ["--locked", "--lib", "--", *filters]), (probe, [])]:
        test = subprocess.run(["cargo", "+nightly", "test", "--offline", *args],
                              env=env, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                              text=True)
        if test.returncode:
            raise SystemExit(test.stdout)
        results.extend(line for line in test.stdout.splitlines()
                       if line.startswith("test ") and line.endswith(" ... ok"))
    for name in [*filters, "revoked_continuation_faults_on_fetch_after_eret",
                 "supervisor_store_reaches_the_inherited_user_stack",
                 "raising_privilege_does_not_install_another_domains_grants"]:
        if not any(name in line for line in results):
            raise SystemExit(f"Missing passing test for {name}")
    return "\n".join(sorted(results)) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test", action="store_true", help="run default-profile kernel and SH02–04 tests")
    parser.add_argument("--dispatch", action="store_true", help="also enable the hosted qemu-kernel feature")
    parser.add_argument("output", type=Path, help="new output directory outside Anka")
    args = parser.parse_args()
    if args.test and args.dispatch:
        parser.error("run --test only on the default build")
    out = args.output.resolve()
    if ANKA.resolve() in (out, *out.parents) or out.exists():
        parser.error("choose a new directory outside Anka")
    def git(*cmd):
        return subprocess.check_output(["git", "-C", ANKA, *cmd], text=True).strip()

    head = git("rev-parse", "HEAD")
    env = {k:v for k,v in os.environ.items() if not k.startswith(("ANKA_", "CARGO_", "RUST"))}
    with tempfile.TemporaryDirectory(prefix="hi01-") as tmp:
        work = Path(tmp)
        for name in TREES:
            shutil.copytree(ANKA / name, work / name)
        for name in FILES:
            (work / name).parent.mkdir(exist_ok=True)
            shutil.copyfile(ANKA / name, work / name)
        pins = pin(work)
        if pins != pin(ANKA) or head != git("rev-parse", "HEAD"):
            raise SystemExit("Anka changed during staging. Repeat the inventory.")
        env["CARGO_TARGET_DIR"] = str(work / "target")
        rustc = subprocess.check_output(["rustc", "+nightly", "-Vv"], cwd=work, env=env, text=True)
        cmd = ["cargo", "+nightly", "rustc", "--lib", "--offline", "--locked",
               "--", "-Zmir-include-spans=yes", "--emit=mir"]
        if args.dispatch:
            cmd[cmd.index("--"):cmd.index("--")] = ["--features", "qemu-kernel"]
        run = subprocess.run(cmd, cwd=work, env=env, stderr=subprocess.PIPE, text=True)
        if run.returncode:
            raise SystemExit(run.stderr)
        mir, = (work / "target/debug/deps").glob("anka-*.mir")
        with mir.open() as stream:
            rows = scan(stream, work)
        check(rows)
        summary = {"head":head, "inputs":pins, "rustc":rustc, "command":cmd,
                   "config":{p.name:hashlib.sha256(p.read_bytes()).hexdigest()
                             for p in sorted((work/"config").glob("*.conf"))},
                   "counts":dict(Counter((r[0]+"/"+r[7]) for r in rows))}
        summary["os_calls"] = dict(Counter(r[8].split("::")[-2] for r in rows
                                          if r[0] == "os" and r[7] == "call"))
        summary["os_files_with_observations"] = len({r[1] for r in rows if r[0] == "os"})
        summary["os_targets"] = len({r[8] for r in rows if r[0] == "os" and r[7] == "call"})
        test_report = regressions(work, env) if args.test else None
        out.mkdir(parents=True)
        if test_report:
            (out/"passed.txt").write_text(test_report)

        with (out/"sites.tsv").open("w",newline="") as f:
            writer = csv.writer(f, delimiter="\t", lineterminator="\n")
            writer.writerow("group file line column end_line end_column caller kind target source".split())
            writer.writerows(rows)
        summary["sites_sha256"] = hashlib.sha256((out/"sites.tsv").read_bytes()).hexdigest()
        (out/"snapshot.json").write_text(json.dumps(summary, indent=2, sort_keys=True)+"\n")
        print(summary["counts"])


if __name__ == "__main__":
    main()

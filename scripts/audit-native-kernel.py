"""Inventory selected real Anka kernel bodies with the host Cranelift backend."""
import argparse
import hashlib
import re
import runpy
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TOOLCHAIN = "+nightly-x86_64-apple-darwin"
REV = "e7d44143a12a526488e4f0c0d7ea8e62a4fe9354"
METHODS = {
    "Kernel": """boot run run_process_with_exit_stop handle_syscall
        handle_protected_buffer_write handle_protected_buffer_read
        resume_from_trap validate_process_key handle_wait wake_waiters finish_process""",
    "Process": "is_schedulable",
    "": "encode_wait_result classify_halt",
}
# These dependencies identify boundaries to port. Check actual calls, not declarations.
REQUIRED = {
    "resume_from_trap": {"event_return"},
    "handle_syscall": {"handle_protected_buffer_write", "handle_wait"},
    "write closure": {"output_fits", "syscall_read_span", "execute_read", "read_heap_bytes"},
    "wake_waiters": {"encode_wait_result"},
}


LAUNCH = """handle_spawn create_child create_child_with_env prepare_process spawn
    install_lifecycle resolve_lifecycle reclaim_process terminate_orphans
    alloc_stack_extent alloc_trap_extent"""


def launch_inventory(selected):
    # Compare opcode families to the restricted K4 scalar lowering. Even
    # matching families require a separate ABI, type and provenance check.
    scalar = set("nop jump brif return store load iconst iadd isub icmp stack_addr".split())
    print("\n## Launch dependencies and K4 scalar lowering gaps\n")
    print("| Kernel body | Outside scalar opcode families | Direct call targets (leaf names) |")
    print("|---|---|---|")
    for name in LAUNCH.split() + ["handle_wait", "wake_waiters", "finish_process"]:
        text = selected[name].read_text()
        head, body = text.split("\nblock", 1)
        names = dict(re.findall(r"^    (fn\d+) = .*? ~ [^\n)]*::(\w+)\)", head, re.M))
        calls = {names.get(f, "?") for f in re.findall(r"\bcall (fn\d+)\(", body)}
        ops = set()
        for line in body.splitlines():
            line = line.partition(";")[0].strip()
            if not line or line.startswith(("block", "}", "@")) or " -> " in line:
                continue
            op = line.split(" = ")[-1].split()[0].split(".")[0]
            if op.isidentifier():
                ops.add(op)
        print(f"| `{name}` | {', '.join(sorted(ops - scalar)) or '—'} | {', '.join(sorted(calls)) or '—'} |")


def inventory(path, label):
    body = path.read_text()
    header = re.search(r"^function [^(]+(\(.*) \{$", body, re.M)
    blocks = re.split(r"^block\d+[^\n]*:", body, flags=re.M)
    if not header or len(blocks) < 2 or not body.rstrip().endswith("}"):
        raise ValueError(f"Incomplete CLIF for {label}")
    names = dict(re.findall(r"^    (fn\d+) = .*? ~ [^\n)]*::(\w+)\)", blocks[0], re.M))
    calls = re.findall(r"\bcall (fn\d+)\(", "\n".join(blocks[1:]))
    targets = {names.get(fn, "?") for fn in calls}
    missing = REQUIRED.get(label, set()) - targets
    if missing:
        raise ValueError(f"Review changed dependencies of {label}: {sorted(missing)}")
    return f"| `{label}` | `{header[1]}` | {len(blocks)-1} | {len(calls)} |"


def report(target, warnings):
    directory, = (target / "debug/deps").glob("anka-*.clif")
    obj = directory.with_suffix(".o")
    if not obj.stat().st_size:
        raise ValueError("Missing host object")
    files = [p for p in directory.glob("*4anka6anka642os*.opt.clif")]
    print(f"Host object format: {subprocess.check_output(['file', '-b', obj], text=True).strip()}")
    print(f"\nFilename length diagnostics in the full dump: {warnings}")
    print("\n| Body in os.rs | Host signature | Blocks | Direct call sites |\n|---|---|---:|---:|")
    selected = {}
    for owner, methods in METHODS.items():
        suffix = f"{len(owner)}{owner}" if owner else "2os"
        for name in methods.split():
            matches = [p for p in files if p.name.startswith("_RNv") and
                       p.name.endswith(f"{suffix}{len(name)}{name}.opt.clif")]
            if len(matches) != 1:
                raise ValueError(f"Expected one {owner}::{name}, got {len(matches)}")
            selected[name] = matches[0]
    closure, = [p for p in files if p.name.startswith("_RNC") and
                "6Kernel29handle_protected_buffer_write0" in p.name]
    selected["write closure"] = closure
    for name, path in selected.items():
        print(inventory(path, name))
    return selected


def check_c03(stage, selected):
    probe = runpy.run_path(str(ROOT / "scripts/check-c03.py"))
    probe["prepare_codegen"](stage)
    reader = ROOT / "compiler/reader"
    (stage / "src").mkdir()
    shutil.copyfile(reader / "main.rs", stage / "src/main.rs")
    shutil.copyfile(reader / "Cargo.toml.in", stage / "Cargo.toml")
    shutil.copyfile(reader / "Cargo.lock", stage / "Cargo.lock")
    opts = ["--offline", "--locked", "--quiet"]
    subprocess.run(["cargo", "test", *opts], cwd=stage, check=True, stdout=sys.stderr)
    args = [arg for name, path in selected.items()
            for arg in (name, str(path).removesuffix(".opt.clif"))]
    result = subprocess.check_output(["cargo", "run", *opts, "--", *args], cwd=stage, text=True)
    print(f"\n## C03 textual compatibility at Wasmtime `{probe['REVISION']}`\n")
    print("| Body | Verified optimized blocks | Verified unoptimized blocks |\n|---|---:|---|")
    print(result)
    print("CLIF verification only. No Anka machine code was generated.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--anka", type=Path, default=ROOT.parent / "anka")
    parser.add_argument("--check-c03", action="store_true",
                        help="also compare both IR stages with the patched Wasmtime reader")
    parser.add_argument("--launch", action="store_true", help="include K4L.3 launch dependencies")
    args = parser.parse_args()
    if args.launch:
        METHODS["Kernel"] += " " + LAUNCH
    repo = args.anka.resolve()
    version = subprocess.check_output(["rustc", TOOLCHAIN, "-Vv"], cwd=repo, text=True)
    if REV not in version:
        raise SystemExit(f"Audit requires rustc {REV}")
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
    dirty = subprocess.check_output(["git", "status", "--porcelain"], cwd=repo)
    print("# Host Cranelift inventory for the native kernel audit\n")
    print(f"Anka `{head}` ({'modified' if dirty else 'clean'} checkout), rustc `{REV}`\n")
    for source in ["Cargo.lock", "src/anka64/os.rs", "src/anka64/os/application_run.rs",
                   "src/anka64/core.rs", "src/anka64/hosted_boot.rs"]:
        print(f"- `{source}` SHA-256 `{hashlib.sha256((repo/source).read_bytes()).hexdigest()}`")
    print()
    with tempfile.TemporaryDirectory(prefix="anka-kernel-") as tmp:
        build = subprocess.run(["cargo", TOOLCHAIN, "rustc", "--offline", "--locked",
                                "--lib", "--target-dir", tmp, "--", "-Zcodegen-backend=cranelift",
                                "-Cpanic=abort", "-Cdebuginfo=0", "--emit=mir,obj,llvm-ir"],
                               cwd=repo, stderr=subprocess.PIPE, text=True)
        if build.returncode:
            raise SystemExit(build.stderr[-4000:])
        selected = report(Path(tmp), build.stderr.count("File name too long"))
        if args.launch:
            launch_inventory(selected)
        if args.check_c03:
            with tempfile.TemporaryDirectory(prefix="anka-reader-") as stage:
                check_c03(Path(stage), selected)
    print("\nSelected .opt.clif bodies only. Counts are static and exclude indirect calls.")
    print("See the [audit](Native-kernel-audit.md) for scope and limitations.")


if __name__ == "__main__":
    main()

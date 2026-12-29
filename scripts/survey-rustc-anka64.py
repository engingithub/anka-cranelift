"""Survey isolated Anka64 mono items without publishing any library."""
import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
from collections import Counter, defaultdict

ROOT = Path(__file__).resolve().parents[1]
DONE = "error: Anka64 diagnostic survey complete, no output"
KEY = ("profile", "phase", "role", "shape", "category", "semantics", "evidence")


def classify(row):
    """Diagnostic evidence wins. A signature suggests obligations, never proves a cause."""
    why = row["error"].lower()
    if row["status"] == "ok":
        return "lowered", "", ""
    if re.search(r"exceeds .*limit|exhausted|too many|frame overflow", why):
        return "resource", "", "diagnostic"
    if "opcode" in why or "wide integer" in why:
        return "instruction", "", "diagnostic"
    if row["phase"] == "import":
        return "unresolved import", "unknown", "CLIF only"
    if row["phase"] in ("definition", "call"):
        types = {"inputs": row["inputs"], "result": row["result"]}.get(
            row["role"], row["inputs"] + " " + row["result"])
        hints = [label for pattern, label in (
            (r"\bfn\s*\(", "callable"),
            (r"\bdyn\s", "trait object"),
            (r"\b(?:Arguments|Argument|Formatter)\b", "formatting"),
            (r"\b(?:Option|Result|ControlFlow)\s*<", "variant"),
            (r"\b(?:IterMut|Iter|Enumerate|Chars|Utf8Chunks|Zip)\b", "iterator"),
            (r"\bstr\b|\[[^;\]]+\]", "slice metadata"),
            (r"&(?:'\w+ )?mut\b", "mutable borrow"),
            (r"&(?!('\w+ )?mut\b)", "shared borrow"),
            (r"\*mut\b", "raw writable"),
            (r"\*const\b|\bNonNull<", "raw pointer"),
        ) if re.search(pattern, types)]
        return "ABI", " + ".join(hints) or "unknown", "type hint" if hints else "unknown"
    # Static symbols may themselves contain words like "span" or "escape".
    if why.startswith("unsupported static "):
        return "storage", "static definition", "diagnostic"
    if why == "nested static allocation":
        return "storage", "nested allocation", "diagnostic"
    if why == "invalid block argument home":
        return "control flow", "block argument", "diagnostic"
    if why == "recursive import unsupported":
        return "import", "recursion", "diagnostic"
    if why == "expected tracked caller location":
        return "call", "caller location", "diagnostic"
    if why == "requires fixed immutable storage":
        return "storage", "immutable allocation", "diagnostic"
    if why == "unknown local copy":
        return "stack", "local copy", "diagnostic"
    for pattern, label in (
        ("as integer|as one word", "authority as integer"),
        ("escap|stale|lifetime", "lifetime"),
        ("read.only|writable|permission|write authority", "write permission"),
        ("bounds|out of range|span|alignment", "bounds or alignment"),
        ("formatter|format |template", "formatting"),
        ("callback|function pointer|callable|indirect call", "callable"),
        ("vtable|trait object|invalid dynamic receiver cell", "trait object"),
        ("unprotected byte load", "reference transport"),
        ("slice|metadata", "slice metadata"),
        ("record|aggregate", "aggregate fields"),
        ("cursor|offset|thin pointer", "cursor"),
        ("opaque nonnull byte access", "opaque projection"),
        ("protected nonnull|typed nonnull|raw cast argument|missing nonnull descriptor", "reference transport"),
        ("protected iterator|iterator base|mismatched iterator", "iterator"),
        ("string table|optional string slot|protected descriptor|tagged raw payload", "descriptor"),
        ("partial protected field|protected value in partially initialized field|incompatible protected result destination", "aggregate fields"),
        ("protected copy|invalid protected load|erased cell|indirect result field|interior scalar read", "aggregate fields"),
        ("pointer|reference|authority|borrow", "reference transport"),
    ):
        if re.search(pattern, why):
            return "protection", label, "diagnostic"
    if "constant" in why or "static" in why or row["phase"] == "static":
        return "storage", "unknown", "diagnostic"
    if "stack" in why or "spill" in why:
        return "stack", "unknown", "diagnostic"
    return "unclassified", "unknown", "unknown"


def parse(profile, log):
    rows, seen = [], set()
    total = row = None
    complete = False
    for line in log.splitlines():
        if line == DONE:
            complete = True
        if not line.startswith("ANKA_SURVEY\t"):
            continue
        _, event, *fields = line.split("\t")
        if complete:
            raise ValueError("events after completion")
        if event == "count" and total is None:
            total = int(fields[0])
        elif event == "begin" and row is None and total is not None:
            cgu, index, item = fields
            if (cgu, index) in seen:
                raise ValueError("duplicate CGU item")
            seen.add((cgu, index))
            row = dict(profile=profile, cgu=cgu, index=index, item=item,
                       phase="static", role="", shape="static", inputs="", result="",
                       callee="", error="")
        elif row is None:
            raise ValueError(f"unexpected {event} outside item")
        elif event in ("definition", "call"):
            role, name, shape, inputs, result = fields
            row.update(phase="lowering" if event == "definition" else "call",
                       callee="" if event == "definition" else name, role=role,
                       shape=shape, inputs=inputs, result=result)
        elif event == "import":
            name, signature = fields
            row.update(phase="import", callee=name, shape="CLIF " + signature,
                       inputs="", result="")
        elif event == "rejected":
            row.update(phase="definition", role=fields[0])
        elif event == "error":
            row["error"] = fields[0]
        elif event == "end":
            status, = fields
            if status != ("failed" if row["error"] else "ok"):
                raise ValueError(f"unaccounted compiler failure for {row['item']}")
            row["status"] = status
            row["category"], row["semantics"], row["evidence"] = classify(row)
            rows.append(row)
            row = None
        else:
            raise ValueError(f"unexpected survey event {event}")
    if not complete or row is not None or not total or total != len(rows):
        raise ValueError(f"incomplete {profile} survey ({len(rows)}/{total})")
    return rows


def report(out, rows):
    groups = defaultdict(list)
    for row in rows:
        if row["status"] == "failed":
            groups[tuple(row[k] for k in KEY)].append(row)
    with (out / "items.csv").open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    with (out / "groups.csv").open("w", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["count", *KEY, "example", "callee", "diagnostic"])
        for key, members in sorted(groups.items(), key=lambda p: (-len(p[1]), p[0])):
            first = members[0]
            writer.writerow([len(members), *key, first["item"], first["callee"], first["error"]])
    # Keep definitions and their call sites distinguishable while exposing
    # how many failures may share one protection obligation across shapes.
    columns = ("profile", "category", "semantics", "evidence")
    totals = Counter(tuple(r[k] for k in columns) for r in rows if r["status"] == "failed")
    with (out / "semantics.csv").open("w", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["count", *columns])
        for key, n in sorted(totals.items(), key=lambda p: (-p[1], p[0])):
            writer.writerow([n, *key])
    for profile in sorted({row["profile"] for row in rows}):
        selected = [r for r in rows if r["profile"] == profile]
        failed = [r for r in selected if r["status"] == "failed"]
        print(f"{profile}  {len(selected)-len(failed)}/{len(selected)} lowered, "
              f"{len(failed)} failed")
        largest = Counter(tuple(r[k] for k in KEY) for r in failed)
        for key, n in largest.most_common(5):
            _, phase, role, shape, category, semantics, evidence = key
            print(f"  {n:5}  {phase} {role}  {category} {semantics} ({evidence})  {shape}")


def survey_std(work, out, plugin, rs):
    """Let Cargo resolve the pinned PAT1 std dependencies in a private tree."""
    tree = rs["TREE"]
    host = rs["BUILD"] / "host/bin"
    cargo = work / "std-cargo"
    cargo.mkdir()
    shutil.copytree(tree / ".cargo", cargo / ".cargo")
    (cargo / "vendor").symlink_to(tree / "vendor")
    shutil.copytree(tree / "library", cargo / "library")
    pat = ROOT / "compiler/rs01/pat1"
    subprocess.run(["patch", "-s", "-F", "0", "-p1", "-i", pat / "platform.patch"],
                   cwd=cargo / "library", check=True)
    (cargo / "Cargo.toml").write_text(
        '[package]\nname="anka-std-survey"\nversion="0.0.0"\nedition="2024"\n'
        '[lib]\npath="lib.rs"\n[workspace]\n')
    (cargo / "lib.rs").write_text("")
    # Only std emits survey events. Host build scripts use bootstrap rustc.
    # Dependency rlibs carry metadata, never guest machine code.
    wrapper = cargo / "choose-rustc"
    wrapper.write_text(r"""#!/bin/bash
set -eu
compiler=$1
shift
target=no
args=()
for arg in "$@"; do
    case "$arg" in
        --print*|-vV) exec "$compiler" "$@" ;;
        --target|--target=*) target=yes ;;
        --error-format=*|--json=*) continue ;;
    esac
    args+=("$arg")
done
if [[ $target == no ]]; then exec "$ANKA_HOST_RUSTC" "$@"; fi
if [[ ${1:-} == --crate-name && ${2:-} == std ]]; then
    exec "$compiler" "${args[@]}" >"$ANKA_STD_LOG" 2>&1
fi
exec "$compiler" "$@" -Zno-codegen
""")
    wrapper.chmod(0o755)
    log = out / "std.log"
    env = dict(os.environ, RUSTC=str(rs["STAGE1"]), RUSTC_WRAPPER=str(wrapper),
               ANKA_HOST_RUSTC=str(host / "rustc"), RUSTC_BOOTSTRAP="1", ANKA_TC144="1",
               CARGO_HOME=str(cargo / "home"), CARGO_INCREMENTAL="0",
               CARGO_TARGET_DIR=str(cargo / "target"), ANKA_STD_LOG=str(log),
               __CARGO_TESTS_ONLY_SRC_ROOT=str(cargo / "library"),
               CARGO_ENCODED_RUSTFLAGS=f"-Zunstable-options\x1f-Zcodegen-backend={plugin}")
    env.pop("ANKA_RS02_CLIF", None)
    with (out / "std-cargo.log").open("wb") as stream:
        result = subprocess.run([host / "cargo", "build", "--offline", "-Zbuild-std=std,panic_abort",
                                 "--target", pat / "anka64-unknown-none.json"], cwd=cargo, env=env,
                                stdout=stream, stderr=subprocess.STDOUT)
    archives = (cargo / "target").glob("**/libstd-*.rlib")
    if result.returncode == 0 or not log.exists() or any(archives):
        raise RuntimeError(f"expected a diagnostic std build, see {out / 'std-cargo.log'}")
    return parse("std", log.read_text())


def baseline(rows):
    # CGUs, crate hashes and item order can change between workspaces.
    # Keep duplicate names, including identical items in different profiles.
    names = defaultdict(list)
    failures = defaultdict(list)
    for row in rows:
        profile, item = row["profile"], row["item"]
        names[profile].append(item)
        if row["status"] != "ok":
            failures[profile].append(item)
    return {profile: {
        "items": len(items),
        "inventory": hashlib.sha256(json.dumps(sorted(items)).encode()).hexdigest(),
        "failures": sorted(failures[profile]),
    } for profile, items in names.items()}


def check_baseline(rows, expected):
    current = baseline(rows)
    if current.keys() != expected.keys():
        raise RuntimeError(f"changed survey profiles {current.keys() ^ expected.keys()}")
    for profile, old in expected.items():
        new = current[profile]
        if (new["items"], new["inventory"]) != (old["items"], old["inventory"]):
            raise RuntimeError(f"{profile} item inventory changed, review items.csv")
        regressions = Counter(new["failures"]) - Counter(old["failures"])
        if regressions:
            raise RuntimeError(f"{profile} lowering regressions {regressions.most_common(10)}")
    print("PASS foundation and std lowering gate", flush=True)


def survey(work, out, smoke, alloc=False, std=False):
    base = runpy.run_path(str(ROOT / "scripts/check-rs02.py"))
    rs = base["RS"]
    rs["verify_core"]()
    version = rs["run"](work, "-Vv")
    if f'commit-hash: {rs["REV"]}' not in version.splitlines():
        raise SystemExit("Run bash scripts/build-rs01.sh first")
    (out / "rustc.txt").write_text(version + "\n")
    build = work / "out"
    build.mkdir()
    plugin = base["backend"](work, build, survey=True)
    flags = [rs["STAGE1"], "-Zunstable-options", f"-Zcodegen-backend={plugin}",
             "--target", rs["TARGET"], "--edition=2024", "--crate-type=rlib",
             f'--remap-path-prefix={rs["TREE"]}=/rustc/{rs["REV"]}']
    library = rs["TREE"] / "library"
    core = ["--crate-name=core", library / "core/src/lib.rs"]
    builtins = ["--crate-name=compiler_builtins", "--extern", "core=libcore.rmeta",
                "--cfg", 'feature="compiler-builtins"',
                library / "compiler-builtins/compiler-builtins/src/lib.rs"]
    metadata = [*flags, "-Zalways-encode-mir", "-O", "--emit=metadata"]
    base["run"]([*metadata, *core], build)
    if smoke:
        base["run"]([*metadata, *builtins], build)
        profiles = {"smoke": ["--extern", "core=libcore.rmeta", "--extern",
                              "compiler_builtins=libcompiler_builtins.rmeta",
                              ROOT / "compiler/rs02/survey_smoke.rs"]}
    else:
        floats = [*builtins, "--cfg", "f128_enabled", "--cfg", "f16_enabled"]
        profiles = {"core": core, "compiler_builtins": floats,
                    "compiler_builtins_mem": [*floats, "--cfg", 'feature="mem"']}
        if alloc or std:
            # Keep the debug dependency MIR separate from the optimized
            # core metadata used by the historical builtins profiles.
            deps = build / "alloc-deps"
            deps.mkdir()
            debug = [*flags, "-Zalways-encode-mir", "--emit=metadata"]
            base["run"]([*debug, *core], deps)
            base["run"]([*debug, *floats], deps)
            profiles["alloc"] = ["--crate-name=alloc", "-Ldependency=alloc-deps",
                                 "--extern", "core=alloc-deps/libcore.rmeta",
                                 "--extern", "compiler_builtins=alloc-deps/libcompiler_builtins.rmeta",
                                 library / "alloc/src/lib.rs"]
    env = dict(os.environ, ANKA_TC144="1")
    env.pop("ANKA_RS02_CLIF", None)
    rows = []
    for profile, args in profiles.items():
        print(f"Surveying {profile}", flush=True)
        log = out / f"{profile}.log"
        dest = build / f"{profile}.rlib"
        units = 3 if profile == "alloc" else 16
        with log.open("wb") as stream:
            result = subprocess.run([*flags, f"-Ccodegen-units={units}", "--emit=link",
                                     *args, "-o", dest], cwd=build, env=env,
                                    stdout=stream, stderr=subprocess.STDOUT)
        if result.returncode != 1 or dest.exists():
            raise RuntimeError(f"unexpected survey exit {result.returncode}, see {log}")
        rows.extend(parse(profile, log.read_text()))
    if smoke:
        expected = Counter({("lowering", "ok"): 2, ("definition", "failed"): 2,
                            ("call", "failed"): 1})
        if (Counter((r["phase"], r["status"]) for r in rows) != expected
                or {r["callee"] for r in rows if r["phase"] == "call"} != {"rejected"}
                or len({r["shape"] for r in rows if r["status"] == "failed"}) != 1):
            raise RuntimeError("unexpected smoke diagnostics")
    if std:
        print("Surveying std (PAT1)", flush=True)
        rows.extend(survey_std(work, out, plugin, rs))
    report(out, rows)
    if std:
        path = ROOT / "compiler/rs031/survey-baseline.json"
        check_baseline(rows, json.loads(path.read_text()))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--alloc", action="store_true", help="diagnostic subset through alloc, skip std gate")
    modes.add_argument("--std", action="store_true",
                       help="run the default foundation and std gate")
    modes.add_argument("--smoke", action="store_true", help="only survey five fixture items")
    args = parser.parse_args()
    parent = ROOT / "target/abi-survey"
    parent.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="smoke." if args.smoke else "run.", dir=parent))
    print(f"Survey directory  {out}", flush=True)
    with tempfile.TemporaryDirectory(prefix="anka-survey-") as temp:
        survey(Path(temp).resolve(), out, args.smoke, args.alloc, not (args.smoke or args.alloc))

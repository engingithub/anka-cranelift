"""Follow HI01 call targets and first uses of mutable MIR temporaries, offline."""
import argparse
from collections import Counter, defaultdict
import csv
import difflib
import io
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BASE = ROOT / "docs/evidence/hi01"
HI = runpy.run_path(str(ROOT / "scripts/audit-hi01.py"))
OUT = ROOT / "docs/evidence/hi02"
SPAN = HI["SPAN"]
IMPL = re.compile(r"<impl at src/anka64/([\w/]+\.rs):(\d+):[^>]+>")
ASSIGN = re.compile(r"^(_\d+) = &mut ")
ARG = re.compile(r"\b(?:move|copy) (_\d+)\b")
WHOLE = re.compile(r"\.\d+: (?:\w+::)*(Anka64Core|Fabric|DeviceRegistry|DeviceController|ScopedPointers)\)$")


def bodies(lines):
    header = None
    for line in lines:
        if line.startswith("fn "):
            header, statements = line.strip(), []
        elif header and line.startswith("}"):
            if statements:
                yield header, statements
            header = None
        elif header and "// scope " in line:
            m = SPAN.search(line)
            if m:
                statements.append((m.groups(), line[:m.start()].strip()))


def call_name(rhs):
    # Trait signatures can contain their own parentheses before the arguments.
    expr, arrow, _ = rhs.partition(" -> [")
    if arrow and expr.endswith(")"):
        depth = 0
        for i in range(len(expr) - 1, -1, -1):
            depth += (expr[i] == ")") - (expr[i] == "(")
            if depth == 0:
                return expr[:i]
    return ""


def first_uses(statements):
    # Report syntactic consumers, without claiming path feasibility. A local
    # with several definitions is ambiguous even if only one path can run.
    uses = defaultdict(set)
    definitions = Counter()
    for loc, stmt in statements:
        lhs, _, rhs = stmt.partition(" = ")
        if re.fullmatch(r"_\d+", lhs):
            definitions[lhs] += 1
        for local in ARG.findall(stmt):
            call = call_name(rhs)
            uses[local].add((loc[1], call or "transfer"))
    for loc, stmt in statements:
        m = ASSIGN.match(stmt)
        if m:
            var = m[1]
            if definitions[var] != 1:
                yield loc, "multiple definitions"
            else:
                yield loc, ";".join(f"{n}:{t}" for n,t in sorted(uses[var])) or "no move/copy"


def analyze(lines, work, sites):
    names, edges, direct = defaultdict(set), defaultdict(set), defaultdict(set)
    methods = set()
    local_uses, whole = defaultdict(set), set()
    files = {}
    for header, statements in bodies(lines):
        raw = header[3:].split("(", 1)[0]
        name = re.sub(r"<impl at .*?>::", "", raw)
        method = name.split("::")[-1]
        path = statements[0][0][0]
        impl = IMPL.search(raw)
        ident = (path, name, statements[0][0][1])
        if impl:
            path = impl[1]
            if path not in files:
                files[path] = (work / "src/anka64" / path).read_text().splitlines()
            line = files[path][int(impl[2])-1]
            owner = re.search(r"\bimpl(?:<[^>]*>)?\s+(\w+)",line)
            if owner:
                key = owner[1] + "::" + method
                names[key].add(ident)
                methods.add(key)
        else:
            names[name].add(ident)
        for loc, stmt in statements:
            if " = " in stmt:
                lhs, rhs = stmt.split(" = ",1)
                m = WHOLE.search(lhs)
                if m and (loc[0] == "os.rs" or loc[0].startswith("os/")):
                    whole.add((loc[0],int(loc[1]),name,m[1]))
            call = HI["CALL"].match(re.sub(r"<impl ([\w:]+)>", r"\1",stmt))
            if call:
                target = call[2]
                if target.split("::")[-2:-1] and target.split("::")[-2] in HI["TYPES"]:
                    direct[ident].add("::".join(target.split("::")[-2:]))
                else:
                    edges[ident].add(target)
        if any(loc[0]=="os.rs" or loc[0].startswith("os/") for loc,_ in statements):
            for loc, use in first_uses(statements):
                local_uses[(name,*loc)].add(use)

    def resolve(target):
        # Only follow unambiguous inherent methods or exact free functions.
        parts = target.split("::")
        key = "::".join(parts[-2:])
        return names.get(target, set()) or (names[key] if key in methods else set())

    def effects(start):
        todo, seen, result = [start], set(), set()
        while todo:
            caller = todo.pop()
            if caller in seen:
                continue
            seen.add(caller)
            result.update(direct[caller])
            for t in edges[caller]:
                found = resolve(t)
                if len(found)==1:
                    todo.extend(found)
        return result

    targets = {}
    uses = []
    for i, row in enumerate(sites, 2):
        if row["group"] != "os":
            continue
        kind, target = row["kind"], row["target"]
        if kind == "borrow-mut":
            loc = tuple(row[k] for k in ("caller","file","line","column","end_line","end_column"))
            if not local_uses[loc]:
                raise ValueError(f"Unmatched borrow at current line {i}")
            uses.append([i, row["file"],row["line"],target,"|".join(sorted(local_uses[loc]))])
        elif kind in {"route","passes-machine-value"}:
            targets.setdefault((kind,target), []).append(i)
    summary = []
    for (kind,target), ids in sorted(targets.items()):
        found = resolve(target)
        if len(found) != 1:
            raise ValueError(f"Review ambiguous or missing {target}: {found}")
        node, = found
        summary.append([kind,target,",".join(map(str,ids)),f"{node[0]}:{node[2]}",
                        node[1],",".join(sorted(direct[node])),
                        ",".join(sorted(effects(node)-direct[node]))])
    return summary, uses, sorted(whole)


def table(header, rows):
    out = io.StringIO()
    writer = csv.writer(out, delimiter="\t", lineterminator="\n")
    writer.writerow(header.split())
    for row in rows:
        writer.writerow(["-" if v == "" else v for v in row])
    return out.getvalue()


def collect(work):
    receipt = json.loads((BASE / "default.json").read_text())
    for name in HI["TREES"]:
        shutil.copytree(HI["ANKA"] / name, work / name)
    for name in HI["FILES"]:
        (work / name).parent.mkdir(exist_ok=True)
        shutil.copyfile(HI["ANKA"] / name, work / name)
    pins = HI["pin"](work)
    if pins != HI["pin"](HI["ANKA"]):
        raise SystemExit("Anka inputs changed during staging")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ANKA_", "CARGO_", "RUST"))}
    env["CARGO_TARGET_DIR"] = str(work / "target")
    cmd = ["cargo", "+nightly", "rustc", "--lib", "--offline", "--locked",
           "--", "-Zmir-include-spans=yes", "--emit=mir"]
    if cmd != receipt["command"]:
        raise SystemExit("Review HI01 compiler flags")
    subprocess.run(cmd, cwd=work, env=env, check=True)
    mir, = (work / "target/debug/deps").glob("anka-*.mir")
    with mir.open() as stream:
        rows = HI["scan"](stream, work)
    original = (BASE / "sites.tsv").read_text()
    out = io.StringIO()
    out.write(original.splitlines(True)[0])
    csv.writer(out, delimiter="\t", lineterminator="\n").writerows(rows)
    current = out.getvalue()
    delta = "".join(difflib.unified_diff(
        original.splitlines(True), current.splitlines(True), "sites.tsv", "current.tsv"))
    with mir.open() as stream:
        helpers, uses, whole = analyze(stream, work, csv.DictReader(io.StringIO(current), delimiter="\t"))
    return {
        "indirect-inputs.json": json.dumps(pins, sort_keys=True, indent=2) + "\n",
        "indirect.diff": delta,
        "helpers.tsv": table("kind target current_lines first_span body direct_methods additional_via_helpers", helpers),
        "borrows.tsv": table("current_line file line type consumers", uses),
        "replacements.tsv": table("file line caller type", whole),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="hi02-") as tmp:
        tables = collect(Path(tmp))
    for name, content in tables.items():
        path = OUT / name
        if args.record:
            path.write_text(content)
        elif path.read_text() != content:
            raise SystemExit(f"Review changed evidence for {path}")
        print(name, len(content.splitlines()) - int(name.endswith(".tsv")))


if __name__ == "__main__":
    main()

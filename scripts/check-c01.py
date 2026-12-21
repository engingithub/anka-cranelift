"""Run C01 with Kleis 1.0.0 and verify both the outcome and each example name."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
THEORIES = ROOT / "theories"
SUITES = [
    ("allocation_policy", 3, 4), ("live_pairs", 4, 4),
    ("register_pressure", 3, 5), ("spill_slot", 5, 14),
    ("pstore", 7, 16), ("pload", 7, 18), ("pread", 8, 10),
    ("pmov", 7, 10), ("punframe", 6, 13), ("acceptance", 4, 3),
]


def run(path, count, negative=False, mutant=None):
    titles = re.findall(r'^example "([^"]+)"', path.read_text(), re.M)
    if len(set(titles)) != count or len(titles) != count:
        raise SystemExit(f"Unexpected example list in {path}")
    result = subprocess.run(
        ["kleis", "test", str(path.relative_to(ROOT))], cwd=ROOT, timeout=120,
        env=dict(os.environ, KLEIS_ROOT=str(ROOT.parent / "kleis")),
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    )
    out = result.stdout
    passed = re.findall(r"^✅ (.+)$", out, re.M)
    failed = re.findall(r"^❌ (.+)\n\s*Assertion disproved by Z3\.", out, re.M)
    if negative or mutant:
        expected = titles if negative else [mutant]
        ok = (result.returncode == 1 and failed == expected
              and passed == [t for t in titles if t not in expected])
    else:
        ok = result.returncode == 0 and not failed and passed == titles + [f"{count} examples passed"]
    if not ok:
        raise SystemExit(f"Unexpected result for {path}\n{out[:3000]}")


def mutate(filename, old, new, suite, witness):
    # Same depth as theories/ so relative imports still reach sibling Anka.
    with tempfile.TemporaryDirectory(dir=ROOT) as tmp:
        for path in THEORIES.glob("*.kleis"):
            shutil.copyfile(path, Path(tmp) / path.name)
        path = Path(tmp) / filename
        source = path.read_text()
        if source.count(old) != 1:
            raise SystemExit(f"Mutation target changed in {filename}")
        path.write_text(source.replace(old, new))
        count = next(n for name, n, _ in SUITES if name == suite)
        run(Path(tmp) / (suite + ".kleis"), count, mutant=witness)
        print("Mutation detected by", witness)


if __name__ == "__main__":
    subprocess.run(["kleis", "--version"], check=True)
    for name, pos, neg in SUITES:
        run(THEORIES / (name + ".kleis"), pos)
        run(THEORIES / (name + "_false_witnesses.kleis"), neg, negative=True)
        print(f"{name}: {pos} passed, {neg} disproved")
    mutate("pstore.kleis", "(tag=bvconst(1,8)) ∧ repr107_components",
           "repr107_components", "pmov",
           "C01.8 ordinary moves reproduce both words but cannot spill the pointer")
    mutate("acceptance.kleis", "bvult(r,bvconst(6,64))", "bvult(r,bvconst(8,64))",
           "acceptance", "C01.10 scalar registers exclude both pointer lanes and scratch")

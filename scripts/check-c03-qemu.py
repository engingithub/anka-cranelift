"""Exercise C03.13 modules with a matching Anka64 QEMU development kernel."""
import argparse
import itertools
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
QEMU = ROOT.parent / "anka-qemu"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", type=Path, default=QEMU / "build/qemu-out/qemu-system-anka64")
    parser.add_argument("--ankald", type=Path, default=QEMU / "build/ankald.bin")
    parser.add_argument("--packager", type=Path, default=QEMU / "qemu/application.py")
    parser.add_argument("--modules", type=Path, default=ROOT / "target/c03.13")
    args = parser.parse_args()
    modules = [args.modules / name for name in ("sum.aom", "first.aom", "second.aom")]
    for path in [*modules, args.qemu, args.ankald, args.packager]:
        if not path.is_file():
            parser.error(f"missing file {path}")
    with tempfile.TemporaryDirectory() as folder:
        for i, order in enumerate(itertools.permutations(modules)):
            bundle = Path(folder) / f"application-{i}"
            subprocess.run([sys.executable, args.packager, bundle, args.ankald, *order],
                           check=True)
            result = subprocess.run(
                [args.qemu.resolve(), "-machine", "anka64-test", "-cpu", "anka64",
                 "-accel", "tcg", "-nodefaults", "-display", "none", "-kernel", bundle],
                env=dict(os.environ, ANKA_KERNEL="linked"), timeout=60,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            )
            names = " ".join(m.name for m in order)
            exits = re.findall(r"^Anka64 KERNEL EXIT code=(\S+)", result.stdout, re.M)
            if result.returncode or exits != ["164"]:
                sys.exit(f"{names} expected guest exit 164, QEMU status {result.returncode}\n"
                         f"{result.stdout}")
            print(f"PASS {names} guest exit 164")


if __name__ == "__main__":
    main()

"""Replay the linked Anka64Core corpus. Run scripts/check-rs03.py first."""
from collections import Counter
from hashlib import sha256
import os
from pathlib import Path
import re
import runpy
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/rs03"
QEMU = ROOT.parent / "anka-qemu"
MCPU = ROOT / "mcpur2"
EVIDENCE = ROOT / "docs/evidence/fp07/images.tsv"
ENV = {k: v for k, v in os.environ.items() if not k.startswith("ANKA_")}


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def group(name):
    if name.startswith("widths-"):
        return "widths"
    if name.startswith("fp03_"):
        return "FP03"
    if name.startswith(("via_", "call_", "rust_", "c_")):
        return "FP06"
    if "_to_" in name or re.fullmatch(r"(?:__ankaW_)?[hsdq][iu](?:size|\d+)", name):
        return "FP05"
    if name.startswith(("add", "sub", "mul", "div", "fused")):
        return "FP04"
    if "relay" in name or name.endswith("_swap"):
        return "transport"
    if "via" in name:
        return "NonZero"
    return "FP02"


def code_size(image):
    offset = image.index(struct.pack("<QQ", 1345400887, 7))
    size, = struct.unpack_from("<Q", image, offset + 16)
    require((size + 7) & ~7 == offset, "invalid v7 code boundary")
    return size


def machines(exe, image, size, data):
    commands = {
        "QEMU": [exe, "-M", "anka64-linked", "-cpu", "anka64", "-accel", "tcg",
                 "-display", "none", "-nodefaults", "-kernel", image],
        "MCPUR2": [MCPU / "target/release/examples/fp07", image, str(size)],
    }
    for label, cmd in commands.items():
        env = dict(ENV, ANKA_FP07="1", ANKA_CODE_SIZE=str(size)) if label == "QEMU" else ENV
        result = subprocess.run(cmd, input=data, capture_output=True, timeout=180, env=env)
        yield label, result


def controls(exe, path):
    image = path.read_bytes()
    size = code_size(image)
    data = b" ".join(path.with_suffix(".tsv").read_bytes().split()[:10]) + b"\n"
    # Replace PLOCAL r4 with MOVI r4,0. Redirect the final read to untouched local 2.
    require(struct.unpack_from("<I", image, 4)[0] == 0xb5000000 and
            struct.unpack_from("<I", image, 28)[0] == 0xb5000000, "c_forward changed")
    with tempfile.TemporaryDirectory() as tmp:
        for name, bad, reasons in [
            ("truncated", image[:-8], (b"Invalid standalone", b"invalid linked")),
            ("untagged", image[:4] + struct.pack("<I", 0x59000000) + image[8:],
             (b"missing tag", b"Authority")),
            ("uninitialized", image[:28] + struct.pack("<I", 0xb5000002) + image[32:],
             (b"uninitialized", b"Authority")),
        ]:
            p = Path(tmp) / name
            p.write_bytes(bad)
            for label, res in machines(exe, p, size, data):
                require(res.returncode > 0 and not res.stdout and
                        reasons[0 if label == "QEMU" else 1] in res.stderr,
                        f"{label} {name}: unexpected outcome {res.stderr[:300]}")
        # The one 32-byte result cell must stay scalar and aligned.
        quad = path.with_name("widths-__ankaF128Status_quad.bin")
        original = quad.read_bytes()
        code = code_size(original)
        record = struct.pack("<QQQ", 32, 16, 1)
        require(original[code:].count(record) == 1, "unexpected result cell layout")
        index = original.index(record, code)
        for layout in [(31, 16, 1), (32, 8, 1), (32, 16, 3)]:
            invalid = bytearray(original)
            struct.pack_into("<QQQ", invalid, index, *layout)
            p = Path(tmp) / "invalid-cell"
            p.write_bytes(invalid)
            for label, res in machines(exe, p, code, data):
                reason = b"Invalid standalone" if label == "QEMU" else b"invalid linked"
                require(res.returncode > 0 and not res.stdout and reason in res.stderr,
                        f"{label} accepted {layout} or failed for a different reason")
    # The first typed call from main consumes R0 as an f32.
    single = path.with_name("via_s.bin")
    invalid = b"100000000 0 0 0 0 0 0 0 0 0\n"
    for label, res in machines(exe, single, code_size(single.read_bytes()), invalid):
        reason = b"argument lane" if label == "QEMU" else b"Authority"
        require(res.returncode > 0 and not res.stdout and reason in res.stderr,
                f"{label} accepted a noncanonical f32 lane or failed for a different reason")
    print("PASS both machines rejected truncation, missing tag, uninitialized read, invalid result cells and excess f32 bits")


def replay(exe, path, rows, image):
    data = bytearray()
    expected = []
    for row in rows.splitlines():
        fields = row.split()
        require(14 <= len(fields) <= 16, f"invalid reference row in {path}")
        data.extend(b" ".join(fields[:10]) + b"\n")
        expected.append(fields[10:])
    require(expected, f"empty {path}")
    for label, res in machines(exe, path, code_size(image), bytes(data)):
        prefix = f"{label} {path.stem}"
        require(res.returncode == 0, f"{prefix} failed {res.stderr[:400]}")
        actual = res.stdout.splitlines()
        require(len(actual) == len(expected), f"{prefix} row count {len(actual)}")
        for i, (line, want) in enumerate(zip(actual, expected), 1):
            got = line.split()
            if len(got) != 6 or got[:len(want)] != want:
                raise SystemExit(f"{prefix} row {i}: {got} expected {want}")
    return len(expected), sum(int(row[1], 16) for row in expected)


def main():
    board = runpy.run_path(str(QEMU / "qemu/check-standalone.py"))
    board["check_link"]()
    subprocess.run(["cargo", "build", "--offline", "--locked", "--release",
                    "--target-dir", "target", "--example", "fp07"], cwd=MCPU, check=True)
    manifest = {}
    for line in (OUT / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split("  ", 1)
        manifest[name] = digest

    def verified(path):
        data = path.read_bytes()
        require(sha256(data).hexdigest() == manifest.get(path.relative_to(OUT).as_posix()),
                f"stale or modified {path}")
        return data

    images = sorted(OUT / key for key in manifest if key.startswith("fp07/") and key.endswith(".bin"))
    require(len(images) == 210, "rebuild reference corpus with python3 -Bu scripts/check-rs03.py")
    counts, cases, steps = Counter(), Counter(), Counter()
    report = ["suite\timage\tcases\tsteps\timage_sha256\tvectors_sha256"]
    for path in images:
        suite = group(path.stem)
        image = verified(path)
        rows = verified(path.with_suffix(".tsv"))
        if suite == "FP06":
            require(image == verified(OUT / "fp06" / path.name), f"changed FP06 image {path}")
        n, retired = replay(board["EXE"], path, rows, image)
        counts[suite] += 1
        cases[suite] += n
        steps[suite] += retired
        report.append(f"{suite}\t{path.name}\t{n}\t{retired}\t{sha256(image).hexdigest()}\t"
                      f"{sha256(rows).hexdigest()}")
    controls(board["EXE"], OUT / "fp07/c_forward.bin")
    for suite in sorted(counts):
        print(f"PASS {suite} {counts[suite]} images, {cases[suite]} cases, {steps[suite]} steps")
    require(counts == dict(FP02=32, FP03=3, FP04=20, FP05=108, FP06=12, NonZero=12, transport=5, widths=18),
            "unexpected suite composition")
    sweep = cases["FP05"] == 1_000_634
    require(cases == dict(FP02=134096, FP03=4, FP04=73984, FP05=1_000_634 if sweep else 20444,
                          FP06=533, NonZero=1136, transport=29, widths=544), "unexpected vector counts")
    # Keep generated evidence outside the RS03 reference manifest.
    target = ROOT / "target/fp07"
    target.mkdir(exist_ok=True)
    output = target / "images.tsv"
    output.write_text("\n".join(report) + "\n")
    if not sweep and EVIDENCE.exists():
        require(output.read_bytes() == EVIDENCE.read_bytes(), f"review changed corpus in {output}")
    print(f"PASS Anka64Core / standalone QEMU / MCPUR2: {sum(counts.values())} images, "
          f"{sum(cases.values())} cases, {sum(steps.values())} instructions per machine")


if __name__ == "__main__":
    main()

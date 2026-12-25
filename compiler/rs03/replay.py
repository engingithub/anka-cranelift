from pathlib import Path
import runpy


def execute(root, out):
    board = runpy.run_path(str(root.parent / "anka-qemu/qemu/check-standalone.py"))
    board["check_link"]()

    def launch(limit, value, user="user.bin", failure=None):
        opts = dict(SUPERVISOR=out / f"quota{limit}.bin", VECTOR=12,
                    R0=0, R1=0, R4=0, R5=0, USED=0, REVOKE=0)
        opts.update({f"BOOT{i}": 0 for i in range(8)})
        return board["run"](out / user, 0, d=0, payload=value, code_size=288,
                            failure=failure, **{"ANKA_"+k: str(v) for k, v in opts.items()})

    events = [
        ["null 1"],
        ["alloc 257 0", "null 1", "free 257 0", "alloc 258 0", "free 258 0"],
        ["alloc 257 0", "alloc 258 1", "free 258 1", "free 257 0", "alloc 259 0", "free 259 0"],
    ]
    rows = []
    for limit in range(3):
        for value in [0, 73, 2**63, 2**64-1]:
            trace = launch(limit, value)
            steps = sum(line.startswith("STEP ") for line in trace)
            result = value if limit else 1
            expected = ["HEAP "+e for e in events[limit]] + [f"EXIT 24 {steps} {result} 0"]
            if [line for line in trace if not line.startswith("STEP ")] != expected:
                raise RuntimeError(trace)
            name = f"run-{limit}-{value}.txt"
            (out / name).write_text("\n".join(trace)+"\n")
            rows.append(f"{name} {limit} {value} {result}\n")
    (out / "runs.tsv").write_text("".join(rows))
    image = (out / "user.bin").read_bytes()
    faults = [
        ("stale_read", {224: 0xa9e00003}, 224, "retired heap"),
        ("stale_write", {224: 0xada00003}, 224, "retired heap"),
        ("short_extent", {48: 0x58400004}, 96, "heap bounds"),
        ("lost_tag", {164: 0x58c00000}, 16448, "heap tag"),
        ("bad_request", {60: 0x59000001}, 16448, "heap event"),
        # Re-submit the retired R2:R3 at the next trap instead of allocating.
        ("double_free", {172: 0x58000016, 176: 0x58400000, 180: 0x59000000,
                         184: 0x59400000}, 16448, "retired heap"),
    ]
    rows = []
    for label, changes, pc, reason in faults:
        data = bytearray(image)
        for site, word in changes.items():
            data[site:site+4] = word.to_bytes(4, "little")
        name = label + ".bin"
        (out / name).write_bytes(data)
        # Find the matching ERET after the mutated instruction.
        order = [int(s.split()[1]) for s in (out / "run-1-73.txt").read_text().splitlines()
                 if s.startswith("STEP ")]
        steps = order.index(pc, order.index(max(changes)))
        if label == "double_free":
            steps += 1  # free dispatch takes one extra instruction
        launch(1, 73, name, f"pc={pc} steps={steps} {reason}")
        rows.append(f"{name} {pc} {steps} {reason}\n")
    (out / "faults.tsv").write_text("".join(rows))
    print("PASS standalone QEMU 12 heap runs and 6 fault controls", flush=True)

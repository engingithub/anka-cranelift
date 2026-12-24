"""Build the K4L.2 hardware diagnostic. No host-issued child IDs."""
from pathlib import Path
import struct
import sys


def assemble():
    words = [0x5b005000]  # movi r12, #0x5000
    labels = {}
    branches = []

    def put(slot, value):
        words.extend([0x58000000 | value, 0x84300000 | slot * 8])

    def copy(src, dst):
        words.extend([0x80300000 | src * 8, 0x84300000 | dst * 8])

    def compare_zero(slot):
        words.extend([0x80300000 | slot * 8, 0x58400000, 0x24004000])

    def branch_ne(label):
        branches.append((len(words), label))
        words.append(0)

    def command(op, accept=True):
        put(64, op)
        compare_zero(75)
        # An unexpected result executes an illegal supervisor instruction.
        words.extend([0xc0400002 if accept else 0xc0000002, 0xffffffff])

    compare_zero(0)
    branch_ne("event")
    for i in range(3):
        copy(76+i, 65+i)
    for slot, wrong in [(65, 2), (66, 1), (67, 2)]:
        put(slot, wrong)
        command(1, False)
        copy(slot+11, slot)
    command(1)
    copy(75, 68)
    command(1, False)
    command(4, False)
    command(8)
    command(8, False)
    put(68, 0)

    labels["allocate"] = len(words)
    command(1)
    copy(75, 68)
    put(69, 0)
    put(70, 77)  # past RX
    put(71, 5)
    command(2, False)
    put(70, 76)
    put(71, 7)  # amplification
    command(2, False)
    put(71, 5)
    command(2)
    copy(75, 85)
    command(2, False)
    copy(83, 72)  # stale grant on second allocation
    put(73, 0)
    command(3, False)
    copy(85, 72)
    put(73, 4096)
    command(3, False)
    put(73, 0)
    command(3)
    command(3, False)
    command(4, False)
    put(69, 80)
    put(70, 344)
    command(2, False)  # metadata is never executable
    put(71, 1)
    command(2)
    copy(75, 86)
    put(73, 80)
    command(3, False)  # code grant cannot map metadata
    copy(86, 72)
    command(3)
    put(74, 48)
    command(4, False)
    put(74, 0)
    command(4)
    copy(75, 87)
    command(5, False)
    copy(87, 72)
    command(6, False)
    command(5)
    command(5, False)
    command(8, False)
    copy(84, 72)
    command(6, False)
    copy(87, 72)
    command(7, False)
    put(64, 6)
    words.append(0xffffffff)  # dispatch cannot fall through

    labels["event"] = len(words)
    command(6, False)
    copy(68, 72)
    command(7, False)
    copy(87, 72)
    command(7)
    command(7, False)
    compare_zero(84)
    branch_ne("done")
    copy(85, 83)
    copy(87, 84)
    put(68, 0)
    branches.append((len(words), "allocate"))
    words.append(0xc3c00000)
    labels["done"] = len(words)
    words.append(0xf8000000)
    for index, label in branches:
        words[index] = (words[index] or 0xc0400000) | ((labels[label]-index) & 0x3fffff)
    return struct.pack(f"<{len(words)}I", *words)


if __name__ == "__main__":
    path = Path(__file__).resolve().parents[1] / "docs/evidence/k4l2/launch.bin"
    if sys.argv[1:] == ["--write"]:
        path.write_bytes(assemble())
    elif path.read_bytes() != assemble():
        raise SystemExit("K4L.2 supervisor differs from source")

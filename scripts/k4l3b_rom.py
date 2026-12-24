"""Assemble supervisor diagnostics. All resource IDs come from the device."""
from pathlib import Path
import struct
import sys

ROOT = Path(__file__).resolve().parents[1] / "docs/evidence/k4l3b"
HALT, TRAP, ERET, BAD = 0xf8000000, 0xe4000000, 0xe8000000, 0xffffffff


class Rom:
    def __init__(self, limits, events=()):
        self.limits = limits
        self.words = [0x5b005000]  # movi r12, 0x5000
        self.patches = []
        self.labels = {}
        self.blobs = {}
        for i, name in enumerate(events, 1):
            self.words += [0x80300000 | (21*8), 0x58400000 | i, 0x24004000]
            self.patches.append((len(self.words), name))
            self.words.append(0xc0000000)
        for i, n in enumerate(limits):
            self.check(17+i, n)
        self.put(1, 1)

    def put(self, slot, value):
        if isinstance(value, str):
            self.patches.append((len(self.words), value))
            value = 0
        self.words.extend([0x58000000 | value, 0x84300000 | slot*8])

    def copy(self, src, dst):
        self.words.extend([0x80300000 | src*8, 0x84300000 | dst*8])

    def check(self, slot, value, equal=True):
        self.words.extend([0x80300000 | slot*8, 0x58400000 | value, 0x24004000,
                           0xc0000002 if equal else 0xc0400002, BAD])

    def cmd(self, op, ok=True, save=None):
        self.put(0, op)
        self.check(11, 0, not ok)
        if save is not None:
            self.copy(11, save)

    def create(self, slot, length=64, code=None):
        if code:
            self.blobs[code] = PROGRAMS[code]
            length = len(self.blobs[code])*4
        self.put(4, code or 0)
        self.put(5, length)
        self.put(7, 5 if code else 3)
        self.cmd(2, save=slot)

    def map(self, obj, base, length, rights, ok=True, offset=0):
        self.copy(obj, 3)
        for i, v in enumerate([offset, length, base, rights], 4):
            self.put(i, v)
        self.cmd(3, ok)

    def stage(self, slot, ok=True):
        self.put(4, 0x6040)
        self.put(6, 0x2000)
        self.cmd(4, ok, slot)

    def bind(self, domain, bank):
        self.copy(domain, 2)
        self.copy(bank, 8)

    def dispatch(self, stage, timer, resume=False):
        self.put(21, stage)
        self.put(10, timer)
        self.put(0, 7 if resume else 6)
        if resume:
            self.words.append(ERET)
        self.words.append(BAD)

    def event(self, label, cause, value):
        self.labels[label] = len(self.words)
        self.check(12, cause)
        self.check(15, value)
        self.copy(13, 9)

    def free(self, *objects):
        for slot in objects:
            self.copy(slot, 3)
            self.cmd(10)

    def build(self):
        self.words.append(HALT)
        for name, program in self.blobs.items():
            self.labels[name] = len(self.words)
            self.words.extend(program)
        for i, key in self.patches:
            dest = self.labels[key]
            self.words[i] |= dest-i if self.words[i] == 0xc0000000 else dest*4
        if len(self.words) > 1024:
            raise ValueError("supervisor ROM overflow")
        return struct.pack(f"<{len(self.words)}I", *self.words)


# Both images execute at 0x2000. SP-8 is private even with identical VAs.
PROGRAMS = {
    "A": [0x5840000b, 0x847ffff8, 0x58400000, 0x807ffff8, TRAP],
    "B": [0x807ffff8, TRAP, 0x58805000, 0x84480000],  # try the supervisor port
    "gap": [0x5840002a],  # fall through beyond the executable extent
    "split": [0x807ffff8, 0x58807000, 0x80480000, TRAP],
}


def switches():
    r = Rom((4, 2, 4, 2), ("timer", "b-trap", "a-trap", "b-fault"))
    r.put(1, 2)
    r.cmd(1, False)
    r.put(1, 1)
    for i, code in enumerate(("A", "B")):
        base = 24 + 4*i
        r.create(base, code=code)
        r.create(base+1)
        r.cmd(1, save=base+2)
        r.copy(base+2, 2)
        r.map(base, 0x2000, len(PROGRAMS[code])*4, 5)
        r.map(base+1, 0x6000, 64, 3)
        r.stage(base+3)
        r.copy(base+3, 8)
        r.cmd(6, False)
        r.cmd(5)
        r.cmd(5, False)
    r.bind(26, 31)
    r.cmd(6, False)
    r.bind(26, 27)
    r.dispatch(1, 2)
    r.event("timer", 1, 11)
    r.copy(13, 32)
    r.put(6, 0x6038)
    r.cmd(11, save=33)
    r.cmd(8, False)
    r.cmd(7, False)
    r.bind(30, 31)
    r.dispatch(2, 0)
    r.event("b-trap", 2, 0)
    r.copy(13, 34)
    r.copy(33, 9)
    r.cmd(12, False)  # another context cannot settle the read
    r.bind(26, 27)
    r.cmd(12)
    r.check(16, 11)
    r.cmd(12, False)
    r.copy(34, 9)
    r.cmd(7, False)
    r.copy(32, 9)
    r.dispatch(3, 0, True)
    r.event("a-trap", 2, 11)
    r.copy(32, 9)
    r.cmd(8, False)
    r.copy(13, 9)
    r.cmd(8)
    r.cmd(8, False)
    r.bind(30, 31)
    r.copy(34, 9)
    r.dispatch(4, 0, True)
    r.event("b-fault", 3, 0)
    r.cmd(7, False)
    r.cmd(8)
    r.free(24, 25, 28, 29)
    return r


def capacity(count):
    # Hit each limit independently. There is one more domain than bank.
    r = Rom((count+2, count+1, 2*count+2, count))
    r.create(22, code="A")
    for i in range(count+1):
        r.create(23+i)
    r.cmd(2, False)
    for i in range(count+1):
        r.cmd(1, save=30+i)
    r.cmd(1, False)
    for i in range(count+1):
        r.copy(30+i, 2)
        r.map(22, 0x2000, 20, 5)
        r.map(23+i, 0x6000, 64, 3)
        r.stage(40+i, i < count)
    r.map(22, 0x3000, 8, 1, False)
    r.cmd(9)
    for i in range(count):
        r.bind(30+i, 40+i)
        r.cmd(9)
    r.free(22, *range(23, 24+count))
    return r


def mappings():
    r = Rom((2, 1, 5, 1), ("gap-fault", "split-fault"))
    r.create(22, code="gap")
    r.create(23)
    r.cmd(1, save=24)
    r.copy(24, 2)
    r.map(22, 0x2000, 4, 3, False)
    r.map(23, 0x6000, 64, 5, False)
    r.map(23, 0x6000, 64, 3, False, 1)
    r.map(23, 0x1fff8, 64, 3, False)
    r.map(23, 0x6000, 64, 3)
    r.map(23, 0x6038, 8, 1, False)
    r.stage(None, False)
    r.map(22, 0x2000, 4, 5)
    r.cmd(10, False)
    r.stage(25)
    r.bind(24, 25)
    r.cmd(5)
    r.dispatch(1, 0)
    r.event("gap-fault", 3, 42)
    r.cmd(8)
    r.free(22, 23)
    r.create(26, code="split")
    r.create(27)
    r.cmd(1, save=28)
    r.copy(28, 2)
    r.map(22, 0x2000, 4, 5, False)
    r.map(26, 0x2000, 16, 5)
    r.map(27, 0x6000, 64, 3)
    r.map(27, 0x7000, 4, 1)
    r.map(27, 0x7004, 4, 1, offset=4)
    r.stage(29)
    r.bind(28, 25)
    r.cmd(5, False)
    r.bind(28, 29)
    r.cmd(5)
    r.dispatch(2, 0)
    r.event("split-fault", 3, 0)
    r.cmd(8)
    r.free(26, 27)
    return r


def main():
    cases = {"switch": switches(), "small": capacity(1), "large": capacity(3),
             "maps": mappings()}
    manifest = ""
    files = {}
    for name, r in cases.items():
        files[name+".bin"] = r.build()
        manifest += name+" "+" ".join(map(str, r.limits))+"\n"
    files["profiles.txt"] = manifest.encode()
    for name, data in files.items():
        if sys.argv[1:] == ["--write"]:
            ROOT.mkdir(exist_ok=True)
            (ROOT/name).write_bytes(data)
        elif (ROOT/name).read_bytes() != data:
            raise SystemExit(f"changed resource fixture {name}")


if __name__ == "__main__":
    main()

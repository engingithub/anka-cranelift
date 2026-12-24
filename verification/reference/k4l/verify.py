"""Check the K4L.1 witness independently of the recorded file digests."""
from struct import unpack

SUCCESS = ("callable", "single-step")
EARLY = ("no-exec", "stale", "bad-entry")
REJECT = ("no-rx", "no-read", "bad-layout")
CASES = SUCCESS + EARLY + REJECT + ("no-control", "mismatched-size")


def verify(directory):
    def read(name):
        return (directory / (name + ".bin")).read_bytes()

    supervisor, launcher, child = map(read, ("supervisor", "launcher", "child"))
    if (len(supervisor), len(launcher), len(child)) != (80, 16, 184):
        raise ValueError("TC123 geometry changed")
    if unpack("<8Q", read("control")) != (8192, 64, 64, 0, 4096, 16384, 20480, 0):
        raise ValueError("control block differs from explicit layout")

    # (domain, PC) disambiguates overlapping user addresses. HALT belongs
    # to the hosted trap rendezvous, outside the selected application code.
    words = {(0, 28672): 0xf8000000, (2, 20480): 0xf8000000}
    for domain, base, code in [(0, 0, supervisor), (2, 20496, launcher), (2, 0, child[:64])]:
        for pc in range(0, len(code), 4):
            words[domain, base + pc] = int.from_bytes(code[pc:pc+4], "little")

    for case in CASES:
        lines = (directory / (case + ".trace")).read_text().splitlines()

        def require(ok, what):
            if not ok:
                raise ValueError(f"{case}: {what}")

        def events(tag):
            return [s for s in lines if s.startswith(tag + " ")]

        require(lines[-1].endswith(" domains=0 placement_delta=0"), "resource leak")
        pcs = {0: [], 2: []}
        for row in events("FETCH"):
            _, d, p, w = row.split()
            d, p = int(d), int(p)
            require(words.get((d, p)) == int(w, 16), row)
            pcs[d].append(p)
        require(len(events("HANDLE")) == int(case in SUCCESS + ("mismatched-size",)),
                "wrong handle count")
        require(len(events("SPAWN")) == int(case not in EARLY + ("no-control",)),
                "unexpected SPAWN count")
        if case not in SUCCESS:
            require(not pcs[2], "unauthorized child fetch")
        if case in EARLY:
            require(not pcs[0] and not events("BOOT"), "early refusal executed code")
        elif case == "no-control":
            require(pcs[0] == [0, 4] and "EXIT 0 ProtectionFault" in lines,
                    "supervisor must fault loading its control block")
        elif case in REJECT:
            require(not events("DERIVE") and events("WAIT_RESULT") ==
                    ["WAIT_RESULT 18446744073709551615 0"], "invalid spawn result")
        else:
            require(events("HANDLE") == ["HANDLE 0 0 2 0"] and events("WAIT") == ["WAIT 0 0"],
                    "zero handle must resolve in parent table")
            require(events("FREE") == ["FREE 2 1", "FREE 0 1"], "reclamation order")
            if case == "mismatched-size":
                require("EXIT 2 ProtectionFault" in lines and events("WAIT_RESULT") ==
                        ["WAIT_RESULT 2 0"], "admission fault lost")
                continue
            require(events("DERIVE") == ["DERIVE 2 0 1 0 64 Permissions(5)",
                                         "DERIVE 2 0 1 64 120 Permissions(1)"], "authority")
            require(events("SPAWN") == ["SPAWN 0 [8192, 64, 64, 0, 0, 0, 0, 4120]"],
                    "explicit layout pointer")
            require(pcs[2] == [20496, *range(32, 60, 4), 20500, 20504, 20508, 20480],
                    "wrong launcher or protected entry")
            require(events("BLOCK") == ["BLOCK 0 2"] and events("WAIT_RESULT") ==
                    ["WAIT_RESULT 0 42"], "WAIT did not collect the selected child")

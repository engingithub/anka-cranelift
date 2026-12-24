"""Independent checks on observed kernel events before comparing pinned traces."""


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def verify(trace, policy):
    lines = trace.splitlines()

    def rows(prefix):
        return [line for line in lines if line.startswith(prefix + " ")]

    def ordered(*markers):
        pos = 0
        for marker in markers:
            pos = trace.index(marker, pos) + len(marker)

    if policy is None:
        ordered("WAIT 0 0", "BLOCK 0 1", "EXIT 1:0 Forced", "STATE unsettled",
                "waiting=true runnable=false", "HANDLE 0 0 1:0 false", "PROC 1:0 Zombie",
                "STATE reap-request", "HANDLE 0 0 1:0 true", "RELEASE 1",
                "RESUME 0 3 0 1", "STATE settled", "waiting=false runnable=true",
                "pc=132", "mode=User", "PROC 1:1 Free")
        require(len(rows("RESUME")) == len(rows("RELEASE")) == 1, "settlement replay")
        return

    q, rounds, stack, ram, reverse, fault = policy
    require(lines[0] == (f"POLICY quantum={q} rounds={rounds} stack={stack} memory={ram} "
                         f"reverse={str(reverse).lower()} fault={str(fault).lower()}"), "policy")
    require(rows("RUN") == [f"RUN {q} {rounds}"], "scheduler budget")
    require(rows("TURN") and all(int(r.split()[2]) == q for r in rows("TURN")), "quantum")
    base = 0x80000
    peak = base + 2*(stack+4096)
    require(peak <= ram, "RAM")
    states = rows("STATE")
    require([s.split()[1] for s in states] == [
        "boot", "request", "request", "publish", "request", "publish",
        "reap-request", "reap-request", "request", "publish", "reap-request", "final"
    ], "lifecycle order")
    require(states[1] == states[2], "denial allocated resources")
    require(states[5] == f"STATE publish objects=9 domains=3 agents=0 next={peak} free_stack=0 free_trap=0",
            "two live children")
    require(states[-1] == f"STATE final objects=5 domains=1 agents=0 next={peak} free_stack=2 free_trap=2",
            "reclamation")
    both = trace.split(states[5])[1].split("RESUME")[0].splitlines()
    for slot in (1, 2):
        require(any(s.startswith(f"PROC {slot}:0 Running ") and s.endswith("runnable=true")
                    for s in both), "child not live")
        require(f"HANDLE 0 {slot-1} {slot}:0 false" in both, "handle identity")
        obj = 5 + 2*(slot-1)
        phys = base + (slot-1)*(stack+4096)
        require(f"OWN {slot} {obj} {phys} {stack} {obj+1} {phys+stack} 4096" in both,
                "stack and trap isolation")
        require(f"MAP {slot} 98304 {stack} {obj} 0 0 {phys}" in both, "private stack map")
    require("MAP 1 81920 16384 2 0 0 131072" in both and
            "CAP 1 2 0 0 16384 1 true" in both, "delegated READ")
    require(not any(s.startswith(("CAP 2 2 ", "MAP 2 81920 ")) for s in both), "sibling leak")
    first_pc = {}
    for line in rows("FETCH"):
        _, domain, pc, word = line.split()
        first_pc.setdefault(int(domain), int(pc))
    require(first_pc == {0: 0, 1: 32768, 2: 16384, 3: 32768}, "entry points")
    a, b = "EXIT 1:0 Exited(11)", "EXIT 2:0 " + ("ProtectionFault" if fault else "Exited(22)")
    require(rows("EXIT") == ([a, b] if reverse else [b, a]) +
            ["EXIT 1:1 Exited(11)", "EXIT 0:0 Exited(11)"], "outcomes")
    slow, fast = (2, 1) if reverse else (1, 2)
    require(rows("RELEASE") == [f"RELEASE {slow} 7 2", f"RELEASE {fast} 5 1",
                                "RELEASE 1 5 1"], "release order")
    require(rows("BLOCK") == [f"BLOCK 0 {slow}", "BLOCK 0 1"], "blocking vs immediate WAIT")
    require(rows("WAIT") == [f"WAIT 0 {slow-1}", f"WAIT 0 {fast-1}",
                             "WAIT 0 0", "WAIT 0 4294967296"], "WAIT handles")
    results = ["0 11", "2 0" if fault else "0 22"]
    denied = 2**64-1
    pairs = ["0 16384", "0 65536", f"{denied} 16384", "0 16384", "1 65536",
             results[slow-1], results[fast-1], "4294967296 16384", f"{denied} 0", "0 11"]
    require(rows("RESUME") == [f"RESUME 0 {pair} 1" for pair in pairs], "parent results")
    ordered(states[5], b if not reverse else a, a if not reverse else b,
            "STATE reap-request", "PROC 1:0 Zombie", "PROC 2:0 Zombie",
            f"RELEASE {slow}", f"RELEASE {fast}", "HANDLE 0 4294967296 1:1 false",
            "WAIT 0 0", f"RESUME 0 {denied} 0", "WAIT 0 4294967296")
    reused = base + (slow-1)*(stack+4096)
    require(f"OWN 1 9 {reused} {stack} 10 {reused+stack} 4096" in lines, "extent reuse")


def controls(trace, policy):
    # Exercise the semantic checks with changed observations, independently
    # of the final byte comparison and without mutating any Anka source.
    for marker in ("RUN", "TURN", "HANDLE 0 1 2:0 false", "EXIT", "RELEASE",
                   "MAP 1 81920", "CAP 1 2", "FETCH 3 32768", "STATE final",
                   "RESUME 0 4294967296", "OWN 1 9"):
        # Remove all records matching the selected observation.
        changed = "\n".join(s for s in trace.splitlines() if not s.startswith(marker))
        try:
            verify(changed, policy)
        except ValueError:
            continue
        raise ValueError(f"unchecked observation: {marker}")

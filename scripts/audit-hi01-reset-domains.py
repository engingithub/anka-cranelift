"""Replay the existing reset-related contracts. Never execute inside Anka."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
UPSTREAM = ROOT.parent / "anka" / "theories"
MODELS = {
    "anka_multi_device_routing": (14, 5),
    "anka_multi_request_quiescence": (11, 5),
    "anka107_pointer_events": (30, 30),
    "anka109_reboot": (28, 22),
    "anka110_boot_identity": (57, 57),
    "anka110_hosted_boot": (35, 35),
    "anka110_persistence_protocol": (137, 108),
    "kernel_entry": (19, 7),
    "trap_entry": (15, 9),
    "trap_return": (19, 10),
    "teardown_identity": (8, 0),
    "teardown_reclamation": (9, 0),
    "teardown_handoff": (7, 0),
}


def load(name):
    return runpy.run_path(str(ROOT / "scripts" / ("check-" + name + ".py")))


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def audit(work):
    check = load("kernel-entry")["check"]
    for key in list(os.environ):
        if key.startswith(("ANKA_", "RUST", "CARGO_")):
            del os.environ[key]
    os.environ["KLEIS_ROOT"] = str(ROOT.parent / "kleis")
    report = {"models": {}, "files": {}}
    for folder in (UPSTREAM, ROOT / "theories"):
        shutil.copytree(folder, work / folder.parent.name)
    shutil.copytree(ROOT.parent / "kleis/stdlib", work / "anka/stdlib")
    for model, (positive, negative) in MODELS.items():
        source = UPSTREAM if model.startswith("anka") else ROOT / "theories"
        for suffix, count in [("", positive), ("_false_witnesses", negative)]:
            if count:
                file = model + suffix + ".kleis"
                staged = work / source.parent.name / file
                check(staged, count, negative=bool(suffix))
                if digest(staged) != digest(source / file):
                    raise SystemExit(f"Source changed during check: {file}")
                report["files"][file] = digest(staged)
        print(model, positive, negative, flush=True)
        report["models"][model] = dict(passed=positive, disproved=negative)

    entry = load("trap-entry")
    entry["explore"](entry["GRAPH"])
    ret = load("trap-return")
    ret["check_editor_net"](ret["GRAPH"], ret["MARKS"], ret["edges"], "service", ret["OBSERVE"])
    load("teardown-reclamation")["verify_editor"]()
    handoff = load("teardown-handoff")
    result = handoff["search"]()
    if result != json.loads((ROOT / "mcpur2/teardown-handoff.json").read_text()):
        raise SystemExit("FM15.07 handoff archive changed")
    handoff["negative_controls"](result["examples"])
    handoff["editor"](result["examples"])
    report["handoff"] = {k: result[k] for k in ("states", "edges", "ends", "reset_points")}
    for name in ("trap_entry", "trap_return", "teardown_reclamation", "teardown_handoff"):
        file = "graph-editor/" + name + ".kleis"
        report["files"][file] = digest(ROOT / "theories" / file)
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="new file for the JSON report")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="hi01-domains-") as tmp:
        report = audit(Path(tmp))
    if args.output:
        with args.output.open("x") as out:
            print(json.dumps(report, indent=2, sort_keys=True), file=out)
    print("Verified", len(report["models"]), "models and four Graph Editor nets")

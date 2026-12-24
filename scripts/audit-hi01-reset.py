"""Exercise installed boot up to reservation using Anka's disposable loopback fixture."""
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]


def probe():
    sys.path.insert(0, str(Path.cwd() / "scripts/setup"))
    import test_boot as fixture
    worker = fixture.target
    Session = worker.Session
    rows = []

    class Reset(fixture.Checks):
        def test_boundary(self):
            original_read = worker.w.read_file
            original_request = Session.request
            original_write = worker.w.write_new
            original_connect = worker.socket.create_connection
            original_check = Session.check
            initial = self.provider_state()
            browsers = self.events.count("login_browser")
            files = {"runtime": self.runtime, "selection": self.boot_root / "boot.json",
                     "provider_ca": self.boot_root / "ca.pem"}
            for name in ("installation.json", "enrollment.receipt", "holder.candidate", "machine.key"):
                files[name] = self.directory / name
            for image in ("bootstrap", "target"):
                for name in ("artifact.bytes", "artifact.record", "module.aom"):
                    files[image + "/" + name] = self.boot_root / image / name

            def read(path, *args, **kwargs):
                if path == files.get(case):
                    raise FileNotFoundError("fixture read denied")
                return original_read(path, *args, **kwargs)

            def check(session):
                if case == "clock_rollback":
                    session.last_wall += 60
                return original_check(session)

            def connect(address, *args, **kwargs):
                self.assertEqual(address, ("127.0.0.1", self.p["port"]))
                events.append("connect")
                if case == "offline":
                    raise ConnectionRefusedError("fixture offline")
                return original_connect(address, *args, **kwargs)

            def write(path, *args, **kwargs):
                if path.name == "intent.json":
                    events.append("intent_write")
                    if case == "intent_failure":
                        raise OSError("fixture storage failure")
                return original_write(path, *args, **kwargs)

            def request(session, action, body):
                events.append(action)
                if action == "boot-reserve":
                    intent = self.directory / ("boot-" + session.nonce.hex()) / "intent.json"
                    self.assertEqual(fixture.ep.parse(intent.read_bytes())["body"], body)
                result = original_request(session, action, body)
                events.append(result["status"])
                return result

            inspect = ["boot-inspect", "connect"]
            persist = inspect + ["boot_selection", "intent_write"]
            success = persist + ["boot-reserve", "connect", "boot_reserved"]
            for i, case in enumerate([*files, "zero_nonce", "clock_rollback", "offline",
                                      "intent_failure", "control"], 1):
                events = []
                nonce = bytes(32) if case == "zero_nonce" else bytes([i]) * 32
                session = Session.__new__(Session)
                try:
                    with patch.object(worker.w, "read_file", read), patch.object(Session, "check", check), \
                            patch.object(worker.socket, "create_connection", connect), \
                            patch.object(worker.w, "write_new", write), patch.object(Session, "request", request):
                        if case == "control":
                            session.__init__(self.directory, self.runtime, nonce)
                            self.assertEqual(session.phase, "reserved")
                        else:
                            error = {"offline": ConnectionRefusedError, "intent_failure": OSError,
                                     "zero_nonce": fixture.ep.Refused, "clock_rollback": fixture.ep.Refused}
                            with self.assertRaises(error.get(case, FileNotFoundError), msg=case):
                                session.__init__(self.directory, self.runtime, nonce)
                finally:
                    session.close()
                expected = {"offline": inspect, "intent_failure": persist, "control": success}
                self.assertEqual(events, expected.get(case, []), case)
                state = self.provider_state()
                self.assertEqual(state["attempts"], initial["attempts"])
                if case == "control":
                    self.assertEqual(state["boot_lane"]["slot"]["phase"], "reserved")
                    for key in ("remaining", "attempts_left"):
                        self.assertEqual(state["boot_lane"][key], initial["boot_lane"][key] - 1)
                else:
                    self.assertEqual(state, initial, case)
                self.assertEqual(self.events.count("login_browser"), browsers)
                rows.append(dict(case=case, events=events, reserved=case == "control"))

    result = unittest.TextTestRunner().run(unittest.TestSuite([Reset("test_boundary")]))
    if not result.wasSuccessful() or result.skipped or not rows:
        raise SystemExit(1)
    print(json.dumps(rows))


def main():
    base = runpy.run_path(str(ROOT / "scripts/audit-hi01.py"))
    expected = json.loads((ROOT / "docs/evidence/hi01/default.json").read_text())["inputs"]["scripts"]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ANKA_", "RUST", "CARGO_", "PYTHON"))}
    with tempfile.TemporaryDirectory(prefix="hi01-reset-") as tmp:
        work = Path(tmp)
        shutil.copytree(base["ANKA"] / "scripts", work / "scripts")
        if base["pin"](work, ("scripts",))["scripts"] != expected:
            raise SystemExit("Review upstream scripts drift before running the fixture")
        env["TMPDIR"] = tmp
        rows = subprocess.check_output([sys.executable, "-IB", str(Path(__file__).resolve()), "--fixture"],
                                       cwd=work, env=env, text=True)
        print(json.dumps(dict(scripts=expected, cases=json.loads(rows)), indent=2))


if __name__ == "__main__":
    if sys.argv[1:] == ["--fixture"] and Path.cwd().name.startswith("hi01-reset-"):
        probe()
    elif sys.argv[1:] == ["--loopback"]:
        main()
    else:
        raise SystemExit("Use --loopback for local disposable mTLS tests")

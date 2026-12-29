import csv
import io
from contextlib import redirect_stdout
from pathlib import Path
import runpy
import tempfile
import unittest

survey = runpy.run_path(str(Path(__file__).with_name("survey-rustc-anka64.py")))


def events(*lines):
    return "".join("ANKA_SURVEY\t" + line + "\n" for line in lines) + survey["DONE"]


class SurveyTests(unittest.TestCase):
    def test_repeated_items_and_distinct_semantics(self):
        lines = ["count\t3"]
        for i, t in enumerate(["&u64", "&u64", "&mut u64"]):
            lines.extend([f"begin\tunit{i}\t0\tduplicate",
                          f"definition\t\tduplicate\tRust (pointer) -> unit\t{t}\t()",
                          "rejected\tinputs", "error\tunsupported scalar ABI", "end\tfailed"])
        rows = survey["parse"]("core", events(*lines))
        with tempfile.TemporaryDirectory() as d, redirect_stdout(io.StringIO()):
            survey["report"](Path(d), rows)
            with (Path(d) / "groups.csv").open() as f:
                groups = list(csv.DictReader(f))
        self.assertEqual([(g["count"], g["semantics"], g["evidence"]) for g in groups],
                         [("2", "shared borrow", "type hint"), ("1", "mutable borrow", "type hint")])

    def test_foundation_gate(self):
        def row(item, ok=True, profile="std"):
            return dict(profile=profile, item=item, status="ok" if ok else "failed")
        rows = [row("f"), row("f", False), row("g", False), row("f", profile="core")]
        pinned = survey["baseline"](rows)
        check = survey["check_baseline"]
        check(list(reversed(rows)), pinned)
        check([row("f"), row("f"), row("g"), rows[-1]], pinned)
        for changed in (rows[-1:], rows[:-1], rows[1:], [row("h"), *rows[1:]],
                        [row("f", False), rows[1], row("g"), rows[-1]],
                        [*rows[:-1], row("f", False, "core")]):
            with self.assertRaises(RuntimeError):
                check(changed, pinned)

    def test_equal_totals_do_not_hide_a_new_failure(self):
        rows = [dict(profile="std", item=name, status=status)
                for name, status in [("a", "ok"), ("b", "failed")]]
        pinned = survey["baseline"](rows)
        rows[0]["status"], rows[1]["status"] = "failed", "ok"
        with self.assertRaisesRegex(RuntimeError, "std lowering regressions"):
            survey["check_baseline"](rows, pinned)

    def test_callee_and_unknown_import(self):
        rows = survey["parse"]("core", events(
            "count\t2", "begin\tcgu\t0\tf", "definition\t\tf\tcaller\t&str\t()",
            "call\tresult\tg\tcallee\t&mut u64\t*const u8", "error\tunsupported direct call ABI",
            "end\tfailed", "begin\tcgu\t1\th", "definition\t\th\tcaller\t&str\t()",
            "import\thelper\t(i64) system_v", "error\tunsupported direct call ABI", "end\tfailed"))
        self.assertEqual((rows[0]["shape"], rows[0]["semantics"]), ("callee", "raw pointer"))
        self.assertEqual(rows[1]["shape"], "CLIF (i64) system_v")
        self.assertEqual(rows[1]["semantics"], "unknown")

    def test_diagnostics(self):
        for why, expected in [
            ("escaping local reference", ("protection", "lifetime")),
            ("slice authority used as integer", ("protection", "authority as integer")),
            ("call frame exceeds local limit", ("resource", "")),
            ("unsupported call-path opcode load", ("instruction", "")),
            ("invalid dynamic receiver cell", ("protection", "trait object")),
            ("unprotected byte load", ("protection", "reference transport")),
            ("opaque NonNull byte access", ("protection", "opaque projection")),
            ("missing protected NonNull receiver cell", ("protection", "reference transport")),
            ("requires fixed immutable storage", ("storage", "immutable allocation")),
            ("invalid block argument home", ("control flow", "block argument")),
            ("recursive import unsupported", ("import", "recursion")),
            ("expected tracked caller location", ("call", "caller location")),
            ("unknown local copy", ("stack", "local copy")),
            ("incompatible protected descriptor", ("protection", "descriptor")),
            ("expected protected iterator", ("protection", "iterator")),
            ("invalid erased cell", ("protection", "aggregate fields")),
            ("unsupported static HTML_ESCAPES", ("storage", "static definition")),
            ("nested static allocation", ("storage", "nested allocation")),
            ("partial protected field", ("protection", "aggregate fields")),
            ("protected value in partially initialized field", ("protection", "aggregate fields")),
            ("incompatible protected result destination", ("protection", "aggregate fields")),
            ("missing NonNull descriptor", ("protection", "reference transport")),
            ("expected optional string slot", ("protection", "descriptor")),
            ("invalid protected load", ("protection", "aggregate fields")),
            ("unprotected or mismatched iterator", ("protection", "iterator")),
            ("novel diagnostic", ("unclassified", "unknown")),
        ]:
            row = dict(status="failed", phase="lowering", error=why)
            self.assertEqual(survey["classify"](row)[:2], expected)

    def test_result_groups(self):
        group = runpy.run_path(str(Path(__file__).with_name("group-guest-failures.py")))["result_key"]
        row = dict(profile="crate", phase="definition", role="result", result="Error",
                   shape="Rust (a) -> pair")
        self.assertEqual(group(row), ("crate", "Error", "pair"))
        self.assertEqual(group(dict(row, phase="call", shape="Rust (b) -> pair")), group(row))
        self.assertNotEqual(group(dict(row, profile="other")), group(row))
        self.assertNotEqual(group(dict(row, shape="Rust (a) -> direct")), group(row))
        self.assertIsNone(group(dict(row, role="inputs")))
        self.assertIsNone(group(dict(row, phase="lowering")))

    def test_return_modes(self):
        group = runpy.run_path(str(Path(__file__).with_name("group-guest-failures.py")))["return_mode"]
        row = dict(profile="crate", role="result", phase="call", result="Operator",
                   shape="Rust (Direct(a)) -> Indirect(meta=false,stack=false)/Memory(sized=true)/48@8")
        self.assertEqual(group(row), ("Indirect",))
        self.assertEqual(group(dict(row, shape="Rust () -> Pair/ScalarPair(a,b)")), ("Pair",))
        self.assertEqual(group(dict(row, shape="Rust () -> Direct/Scalar(a)")), ("Direct",))
        self.assertEqual(group(dict(row, shape="Rust () -> Unknown")), ("Other",))
        self.assertIsNone(group(dict(row, role="inputs")))

    def test_incomplete_and_duplicate(self):
        begin = "begin\tcgu\t0\tf"
        for log in [events("count\t1"), events("count\t1", begin, "end\tfailed"),
                    events("count\t1", begin, "end\tok").split(survey["DONE"])[0],
                    events("count\t2", begin, "end\tok", begin, "end\tok")]:
            with self.assertRaises(ValueError):
                survey["parse"]("core", log)


if __name__ == "__main__":
    unittest.main()

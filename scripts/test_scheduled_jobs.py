"""Scheduled jobs reach the end, compare survivors with the known ones and report a failure."""
import json
from pathlib import Path
import re
import runpy
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
RESULT = runpy.run_path(str(ROOT / "scripts/mutants-result"))
REPORT = runpy.run_path(str(ROOT / "scripts/report-scheduled-run"))
WORKFLOWS = ROOT / ".github/workflows"


def part(folder, number, missed=(), end="2026-12-28T16:00:00Z"):
    outcomes = [{"scenario": "Baseline", "summary": "Success"}]
    outcomes += [{"scenario": {"Mutant": {"name": "lib.rs:1:1: caught"}}, "summary": "CaughtMutant"}]
    outcomes += [{"scenario": {"Mutant": {"name": name}}, "summary": "MissedMutant"} for name in missed]
    totals = {"total_mutants": len(missed) + 1, "caught": 1, "timeout": 0, "unviable": 0, "missed": len(missed)}
    path = folder / f"mutants-{number}"
    path.mkdir()
    (path / "outcomes.json").write_text(json.dumps({"outcomes": outcomes, "end_time": end, **totals}))


class ScheduledJobs(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)
        self.known = self.folder / "known.txt"
        self.known.write_text("lib.rs: replace == with != in talk\n")

    def test_a_new_survivor_fails_and_a_known_one_passes(self):
        part(self.folder, 0, ["lib.rs:9:4: replace == with != in talk"])
        self.assertEqual(RESULT["check"](self.folder, 1, self.known)[1], 0)
        part(self.folder, 1, ["lib.rs:12:4: replace == with != in talk"])
        text, code = RESULT["check"](self.folder, 2, self.known)
        self.assertEqual(code, 1)
        self.assertIn("New survivors (1)", text)

    def test_a_run_that_stopped_halfway_fails(self):
        self.assertEqual(RESULT["check"](self.folder, 0, self.known)[1], 1)
        part(self.folder, 0)
        self.assertEqual(RESULT["check"](self.folder, 1, self.known)[1], 0)
        text, code = RESULT["check"](self.folder, 2, self.known)
        self.assertEqual(code, 1)
        self.assertIn("part 1 left no result", text)
        self.assertNotIn("Not among the survivors", text)
        part(self.folder, 1, end=None)
        text, code = RESULT["check"](self.folder, 2, self.known)
        self.assertEqual(code, 1)
        self.assertIn("part 1 stopped before the end", text)

    def test_a_result_that_is_cut_off_or_empty_fails_and_says_so(self):
        part(self.folder, 0, ["lib.rs:9:4: replace == with != in talk", "lib.rs:9:4: replace + with - in talk"])
        path = self.folder / "mutants-0/outcomes.json"
        whole = json.loads(path.read_text())
        none = {**whole, "outcomes": whole["outcomes"][:1], "total_mutants": 0}
        for content, reason in (
            (json.dumps({**whole, "outcomes": whole["outcomes"][:1]}), "part 0 lists 0 of its 3 mutants"),
            (path.read_text()[:40], "part 0 left an unreadable result"),
            ("", "part 0 left an unreadable result"),
            (json.dumps(none), "no mutants were tested"),
        ):
            path.write_text(content)
            text, code = RESULT["check"](self.folder, 1, self.known)
            self.assertEqual(code, 1)
            self.assertIn(reason, text)

    def test_the_workflow_runs_every_part(self):
        workflow = (WORKFLOWS / "mutants.yml").read_text()
        parts = json.loads(re.search(r"part: (\[.*\])", workflow)[1])
        self.assertEqual(parts, list(range(len(parts))))
        self.assertIn(f"matrix.part }}}}/{len(parts)} ", workflow)
        self.assertIn(f"mutants-result parts {len(parts)} ", workflow)

    def test_a_failed_scheduled_run_opens_one_issue(self):
        calls = []

        def gh(command, found=""):
            calls.append(command[2])
            return found if command[2] == "list" else ""

        for conclusion in ("failure", "cancelled", "timed_out"):
            REPORT["report"]("fuzz", conclusion, "https://example.org/1", gh)
            self.assertEqual(calls, ["list", "create"])
            calls.clear()
        REPORT["report"]("fuzz", "failure", "https://example.org/2", lambda command: gh(command, "7"))
        self.assertEqual(calls, ["list", "comment"])
        calls.clear()
        REPORT["report"]("fuzz", "success", "https://example.org/3", gh)
        self.assertEqual(calls, [])

    def test_every_scheduled_workflow_is_watched(self):
        watched = re.search(r"workflows: \[(.*)\]", (WORKFLOWS / "scheduled-failures.yml").read_text())[1].split(", ")
        texts = [path.read_text() for path in WORKFLOWS.glob("*.yml")]
        scheduled = [re.search(r"^name: (.*)$", text, re.MULTILINE)[1] for text in texts if "  schedule:\n" in text]
        self.assertEqual(sorted(watched), sorted(scheduled))


if __name__ == "__main__":
    unittest.main()

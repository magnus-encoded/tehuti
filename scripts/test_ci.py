"""The CI jobs together run every check, and `check` passes only when all of them did."""
from collections import Counter
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import unittest

ROOT = Path(__file__).resolve().parent.parent
SHARD = runpy.run_path(str(ROOT / "scripts/test-shard"))
WORKFLOW = (ROOT / ".github/workflows/check.yml").read_text()
REPORTED_SEPARATELY = {"check", "red-test", "pr-body"}


def jobs():
    body = WORKFLOW.split("\njobs:\n", 1)[1]
    parts = re.split(r"^  (\S.*)\n", body, flags=re.MULTILINE)[1:]
    names = [name.removesuffix(":") for name in parts[::2]]
    unreadable = [name for name in names if not re.fullmatch(r"[\w-]+", name)]
    if unreadable:
        raise ValueError(f"write each job as a bare name and a colon: {unreadable}")
    return dict(zip(names, parts[1::2]))


def result(results, *expected):
    environment = {**os.environ, "RESULTS": json.dumps(results)}
    return subprocess.run([ROOT / "scripts/ci-result", *expected], env=environment, capture_output=True).returncode


class ContinuousIntegration(unittest.TestCase):
    def test_every_test_target_runs_in_exactly_one_shard(self):
        files = {path.stem for path in ROOT.glob("crates/*/tests/*.rs")}
        folders = {path.parent.name for path in ROOT.glob("crates/*/tests/*/main.rs")}
        wanted = Counter(files | folders)
        wanted.update(["--lib", "--bins", "--doc"])
        for count in range(1, 7):
            commands = SHARD["shards"](SHARD["test_names"](), count)
            self.assertEqual(len(commands), count)
            arguments = [command for share in commands for command in share]
            self.assertEqual([command for command in arguments if command[0] != "test"], [["build", "--workspace", "--locked", "--examples"]])
            words = [word for command in arguments if command[0] == "test" for word in command[3:-2] if word != "--test"]
            self.assertEqual(Counter(words), wanted)

    def test_the_workflow_runs_every_shard(self):
        job = jobs()["tests"]
        numbers = json.loads(re.search(r"shard: (\[.*\])", job)[1])
        count = int(re.search(r"test-shard \S+ matrix\.shard \S+ (\d+)", job)[1])
        self.assertEqual(numbers, list(range(1, count + 1)))
        for number in numbers:
            self.assertIn(f"shard-{number}: ${{{{ steps.report.outputs.shard-{number} }}}}\n", job)
        self.assertIn(f"tests:{count} ", jobs()["check"])

    def test_the_result_job_fails_unless_every_job_passed(self):
        passed = {"result": "success"}
        self.assertEqual(result({"a": passed, "b": passed}, "a", "b"), 0)
        for ending in ("failure", "cancelled", "skipped", ""):
            self.assertNotEqual(result({"a": passed, "b": {"result": ending}}, "a", "b"), 0)
        self.assertNotEqual(result({"a": passed}, "a", "b"), 0)
        self.assertNotEqual(result({"a": passed, "b": passed}, "a"), 0)
        self.assertNotEqual(result({}), 0)

    def test_the_result_job_fails_unless_every_shard_reported(self):
        every = {"shard-1": "passed", "shard-2": "passed"}
        self.assertEqual(result({"a": {"result": "success", "outputs": every}}, "a:2"), 0)
        for reports in ({"shard-1": "passed"}, {**every, "shard-2": ""}, {}):
            self.assertNotEqual(result({"a": {"result": "success", "outputs": reports}}, "a:2"), 0)

    def test_the_result_job_needs_every_code_job(self):
        needs = re.search(r"needs: \[(.*)\]", jobs()["check"])[1]
        code_jobs = set(jobs()) - REPORTED_SEPARATELY
        self.assertEqual(set(needs.split(", ")), code_jobs)
        named = re.search(r"scripts/ci-result (.*)", jobs()["check"])[1]
        self.assertEqual({word.split(":")[0] for word in named.split()}, code_jobs)


if __name__ == "__main__":
    unittest.main()

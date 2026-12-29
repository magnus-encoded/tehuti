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
    parts = re.split(r"^  ([\w-]+):\n", body, flags=re.MULTILINE)[1:]
    return dict(zip(parts[::2], parts[1::2]))


def result(results):
    environment = {**os.environ, "RESULTS": json.dumps(results)}
    return subprocess.run([ROOT / "scripts/ci-result"], env=environment, capture_output=True).returncode


class ContinuousIntegration(unittest.TestCase):
    def test_every_test_target_runs_in_exactly_one_shard(self):
        files = {path.stem for path in ROOT.glob("crates/*/tests/*.rs")}
        folders = {path.parent.name for path in ROOT.glob("crates/*/tests/*/main.rs")}
        wanted = Counter(files | folders)
        wanted.update(["--lib", "--bins", "--examples", "--doc"])
        for count in range(1, 7):
            commands = SHARD["shards"](SHARD["test_names"](), count)
            self.assertEqual(len(commands), count)
            words = [word for share in commands for command in share for word in command if word != "--test"]
            self.assertEqual(Counter(words), wanted)

    def test_the_workflow_runs_every_shard(self):
        job = jobs()["tests"]
        numbers = json.loads(re.search(r"shard: (\[.*\])", job)[1])
        count = int(re.search(r"test-shard \S+ matrix\.shard \S+ (\d+)", job)[1])
        self.assertEqual(numbers, list(range(1, count + 1)))

    def test_the_result_job_fails_unless_every_job_passed(self):
        self.assertEqual(result({"a": {"result": "success"}, "b": {"result": "success"}}), 0)
        for ending in ("failure", "cancelled", "skipped", ""):
            self.assertNotEqual(result({"a": {"result": "success"}, "b": {"result": ending}}), 0)
        self.assertNotEqual(result({}), 0)

    def test_the_result_job_needs_every_code_job(self):
        needs = re.search(r"needs: \[(.*)\]", jobs()["check"])[1]
        self.assertEqual(set(needs.split(", ")), set(jobs()) - REPORTED_SEPARATELY)


if __name__ == "__main__":
    unittest.main()

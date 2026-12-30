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
        self.assertEqual({word.split(":")[0].removesuffix("?") for word in named.split()}, code_jobs)

    def test_check_needs_the_speech_job(self):
        named = re.search(r"scripts/ci-result (.*)", jobs()["check"])[1].split()
        self.assertIn("speech?", named)
        self.assertIn("speech-scope", named)
        self.assertIn("needs.speech-scope.outputs.run == 'true'", jobs()["speech"])
        passed = {"result": "success"}
        self.assertEqual(result({"speech-scope": passed, "speech": {"result": "skipped"}}, "speech-scope", "speech?"), 0)
        for ending in ("failure", "cancelled", ""):
            self.assertNotEqual(result({"speech-scope": passed, "speech": {"result": ending}}, "speech-scope", "speech?"), 0)
        self.assertNotEqual(result({"speech-scope": {"result": "failure"}, "speech": {"result": "skipped"}}, "speech-scope", "speech?"), 0)
        self.assertNotEqual(result({"speech-scope": passed}, "speech-scope", "speech?"), 0)

    def test_speech_job_runs_only_for_speech_changes(self):
        def scope(*files):
            return subprocess.run([ROOT / "scripts/speech-scope"], input="\n".join(files), capture_output=True, text=True, check=True).stdout

        for file in ("sidecars/speech/speech.py", "sidecars/speech/samples/noise.wav", "crates/compositor/src/speech/mod.rs", "crates/core/src/phrases.rs",
                     "crates/core/tests/speech_preview.rs", "crates/protocol/src/speech_templates.rs", "scripts/speech-engines", ".github/workflows/check.yml",
                     "crates/compositor/src/cli.rs", "crates/compositor/src/input_choice_store.rs", "crates/core/src/dictation.rs", "Cargo.lock"):
            self.assertTrue((ROOT / file).exists(), file)
            self.assertEqual(scope("README.md", file), "run=true\n", file)
        self.assertEqual(scope("README.md", "crates/core/src/menu.rs", "sidecars/other.py", "docs/speech.md"), "run=false\n")
        self.assertEqual(scope(), "run=false\n")

    def test_only_a_new_push_shares_a_group_with_an_older_run(self):
        head = WORKFLOW.split("\njobs:\n", 1)[0]
        condition = re.search(r"^concurrency:\n  group: check-\$\{\{ (.*) \}\}\n  cancel-in-progress: true$", head, flags=re.MULTILINE)[1]
        for github, python in (("&&", "and"), ("||", "or"), ("github.event_name", "name"), ("github.event.action", "action"), ("github.event.number", "number"), ("github.run_id", "run")):
            condition = condition.replace(github, python)
        functions = {"__builtins__": {}, "contains": lambda items, item: item in items, "fromJSON": json.loads, "format": lambda text, *words: text.format(*words)}

        def group(name, action="", number=None, run=0):
            return eval(condition, functions, {"name": name, "action": action, "number": number, "run": run})

        pushes = [group("pull_request", action, 7, run) for run, action in enumerate(("opened", "synchronize", "synchronize"), 1)]
        self.assertEqual(len(set(pushes)), 1)
        others = [group("pull_request", action, 7, run) for run, action in enumerate(("edited", "labeled", "unlabeled", "reopened"), 10)]
        others += [group("push", run=20), group("push", run=21), group("workflow_dispatch", run=22), group("pull_request", "opened", 8, 23)]
        self.assertEqual(len({pushes[0], *others}), len(others) + 1)


if __name__ == "__main__":
    unittest.main()

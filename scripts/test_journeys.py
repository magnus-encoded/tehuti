import os
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class Journeys(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.runner = self.root / "scripts/journeys"
        self.runner.parent.mkdir()
        shutil.copy(Path(__file__).with_name("journeys"), self.runner)
        self.journeys = self.root / "tests/journeys"
        self.journeys.mkdir(parents=True)
        self.output = self.root / "output"
        self.binary("tehuti", """[ "$1" = --version ] && echo 'tehuti 1.0 (012345678 unknown)'""")
        self.binary("tehuti-drive", """
case "$3" in
    start) mkdir "$(dirname "$2")" ;;
    scene) echo '{"level":"App","windows":[]}' ; exit 0 ;;
    shot) touch "$4" ;;
    press|stop) ;;
    *) exit 1 ;;
esac
echo '{}'
""")

    def binary(self, name, body):
        path = self.root / name
        path.write_text("#!/bin/sh\nset -e\n" + body)
        path.chmod(0o700)

    def journey(self, name, steps='{ scene = { "/level" = "App" } }', component="scripts/journeys", extra=""):
        (self.journeys / f"{name}.toml").write_text(
            f'intent = "Check the level"\ncomponents = ["{component}"]\nsteps = [{steps}]\n{extra}')

    def play(self):
        run = subprocess.run([self.runner, self.root, self.output], text=True, capture_output=True, timeout=20,
                             env={**os.environ, "JOURNEY_WAIT_SECONDS": "1"})
        self.assertTrue((self.output / "feature-map.json").exists(), run.stderr)
        self.report = json.loads((self.output / "feature-map.json").read_text())
        self.rows = self.report["journeys"]
        self.markdown = (self.output / "feature-map.md").read_text()
        return run

    def test_a_journey_that_misses_an_expectation_fails_and_names_the_step(self):
        self.journey("first", '{ press = "guide" }, { scene = { "/level" = "Columns" } }')
        self.journey("second")
        run = self.play()
        self.assertNotEqual(run.returncode, 0)
        self.assertRegex(run.stdout, "first failed step 2.*expected.*Columns.*found.*App")
        self.assertEqual(self.rows["first"]["failed_step"], 2)
        self.assertIn("Step 2", self.markdown)
        self.assertEqual(self.rows["second"]["result"], "passed")
        for picture in ["first/01.png", "first/02.png", "second/01.png"]:
            self.assertIn(picture, self.markdown)
            self.assertTrue((self.output / picture).exists())
            self.assertTrue((self.output / picture).with_suffix(".scene.json").exists())

    def test_every_shipped_journey_is_present(self):
        shipped = {path.stem for path in (Path(__file__).parent.parent / "tests/journeys").glob("*.toml")}
        self.assertEqual(shipped, {"open-an-app", "speak-a-command", "close-with-unsaved-work",
                                   "change-a-setting-and-restart", "first-run"})

    def test_restart_reuses_the_profile_and_names_the_stand_in(self):
        self.binary("ready", "echo ready")
        self.binary("tehuti-drive", """
case "$3" in
    start)
        mkdir "$(dirname "$2")"
        touch "$(dirname "$2")/session.log"
        shift 7
        if [ -f "$HOME/started" ]; then
            [ "$1" = --reuse ] && [ "$2" = "$(dirname "$HOME")/runtime" ] || exit 1
            shift 2
        fi
        [ "$1" = --speech-stand-in ] && [ -x "$2" ] || exit 1
        touch "$HOME/started" ;;
    stop) touch "$HOME/stopped" ;;
    scene) [ -f "$HOME/stopped" ] && echo '{"ready":true}' || echo '{}'; exit 0 ;;
    shot) touch "$4" ;;
    *) exit 1 ;;
esac
echo '{}'
""")
        self.journey("one", '{ restart = true }, { scene = { "/ready" = true } }',
                     extra='speech_stand_in = "ready"')
        run = self.play()
        self.assertEqual(run.returncode, 0, run.stdout)
        self.assertEqual(self.rows["one"]["speech_stand_in"], "ready")
        self.assertIn("Speech stand-in ready (no recognition)", self.markdown)

    def test_bad_restart_or_missing_stand_in_fails_before_start(self):
        self.journey("bad", '{ restart = false }, { scene = { "/windows" = [] } }')
        self.journey("missing", extra='speech_stand_in = "absent"')
        self.assertNotEqual(self.play().returncode, 0)
        self.assertIn("invalid restart", self.rows["bad"]["error"])
        self.assertIn("invalid speech stand-in", self.rows["missing"]["error"])

    def test_an_error_while_stopping_keeps_the_failed_step(self):
        self.journey("first", '{ press = "guide" }, { scene = { "/level" = "Columns" } }')
        drive = self.root / "tehuti-drive"
        drive.write_text(drive.read_text().replace("press|stop) ;;", "press) ;;"))
        run = self.play()
        self.assertRegex(run.stdout, "first failed step 2.*expected.*Columns.*found.*App")

    def test_the_map_carries_the_commit_and_every_journey(self):
        self.journey("one")
        self.journey("two")
        self.assertEqual(self.play().returncode, 0)
        self.assertEqual(self.report["commit"], "012345678")
        self.assertIn("012345678", self.markdown)
        self.assertEqual(set(self.rows), {"one", "two"})
        for name, row in self.rows.items():
            self.assertEqual(row["result"], "passed")
            self.assertEqual(row["intent"], "Check the level")
            self.assertEqual(row["components"], ["scripts/journeys"])
            self.assertEqual(row["pictures"], [f"{name}/01.png"])
        self.binary("tehuti-drive", "exit 1")
        self.assertNotEqual(self.play().returncode, 0)
        self.assertEqual({name: row["result"] for name, row in self.rows.items()},
                         {"one": "not run", "two": "not run"})

    def test_a_journey_with_a_missing_component_or_no_observation_is_rejected(self):
        self.journey("missing", component="absent.rs")
        self.journey("unfinished", '{ scene = { "/windows" = [] } }, { press = "A" }')
        self.journey("typo", extra="component = []")
        for command in ("key", "text", "unknown"):
            self.journey(command, f'{{ {command} = "x" }}, {{ scene = {{ "/windows" = [] }} }}')
        self.assertNotEqual(self.play().returncode, 0)
        reasons = {"missing": "missing component absent.rs", "unfinished": "missing observation after last action",
                   "typo": "unknown keys", "key": "unknown key key", "text": "unknown key text",
                   "unknown": "unknown key unknown"}
        self.assertEqual(self.rows.keys(), reasons.keys())
        for name, row in self.rows.items():
            self.assertIn(reasons[name], row["error"])
            self.assertEqual(row["result"], "not run")
            self.assertFalse(row["pictures"])

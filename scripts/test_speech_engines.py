"""A real-engine run fails on wrong text, text from silence, a missing answer and an unexpected route."""
import copy
from pathlib import Path
import runpy
import unittest

problems = runpy.run_path(str(Path(__file__).with_name("speech-engines")))["problems"]
HERE = ("whisper", "local", False)
COMMAND = {"sample": "close", "expected": {"kind": "runs", "phrase": "close tab"}, "transcript": "Close tab.", "preview": {"kind": "runs"},
           "run": {"engine": "whisper", "location": "local", "fallback": False}, "passed": True}
QUIET = {"sample": "quiet", "expected": {"kind": "nothing"}, "transcript": "", "preview": {"kind": "nothing"}, "run": None, "passed": True}


def changed(row, **values):
    return {**copy.deepcopy(row), **values}


class SpeechEngines(unittest.TestCase):
    def test_right_answers_from_the_expected_route_pass(self):
        self.assertEqual(problems([COMMAND, QUIET], ["close", "quiet"], [HERE]), [])

    def test_a_wrong_answer_fails_unless_it_is_a_known_miss(self):
        wrong = changed(COMMAND, transcript="those tap", preview={"kind": "types"}, passed=False)
        self.assertEqual(len(problems([wrong], ["close"], [HERE])), 1)
        self.assertEqual(problems([wrong], ["close"], [HERE], ["close"]), [])

    def test_text_from_silence_fails_even_as_a_known_miss(self):
        heard = changed(QUIET, transcript="thank you", run=COMMAND["run"], passed=False)
        self.assertEqual(len(problems([heard], ["quiet"], [HERE], ["quiet"])), 1)

    def test_a_missing_answer_or_row_fails(self):
        self.assertEqual(len(problems([changed(COMMAND, run=None, passed=False)], ["close"], [HERE], ["close"])), 1)
        self.assertEqual(len(problems([], ["close"], [HERE])), 1)
        self.assertEqual(len(problems([COMMAND], ["close", "quiet"], [HERE])), 1)
        self.assertEqual(len(problems([COMMAND], ["close"], [HERE, HERE])), 1)

    def test_a_right_answer_from_another_route_fails(self):
        self.assertEqual(len(problems([COMMAND], ["close"], [("whisper", "local", True)])), 1)
        fallback = changed(COMMAND, run={**COMMAND["run"], "fallback": True}, passed=False)
        self.assertEqual(problems([fallback], ["close"], [("whisper", "local", True)]), [])


if __name__ == "__main__":
    unittest.main()

import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent / "catalogue-gold"


SPEC = importlib.util.spec_from_file_location("catalogue_score", HERE / "score.py")
SCORER = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = SCORER
SPEC.loader.exec_module(SCORER)


class CatalogueGoldTests(unittest.TestCase):
    def score(self, cases=None, ranker="python3 baseline.py"):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "result.json"
            args = [sys.executable, str(HERE / "score.py"), "--ranker", ranker,
                    "--out", str(out)]
            if cases is not None:
                path = Path(tmp) / "cases.jsonl"
                path.write_text("".join(json.dumps({"kept_ok": [], **c}) + "\n" for c in cases))
                args += ["--cases", str(path)]
            run = subprocess.run(args, capture_output=True, text=True, check=True)
            result = json.loads(out.read_text())
            self.assertEqual(json.loads(run.stdout.splitlines()[-1]), result)
            return result, run.stdout

    def test_reports_difficulties_and_scores_abstention_and_acceptable_alternatives(self):
        cases = [
            {"app": "kate", "difficulty": "easy", "transcript": "save",
             "expected_action": "File > Save"},
            {"app": "kate", "difficulty": "paraphrase", "transcript": "persist",
             "expected_action": "File > Save"},
            {"app": "kate", "difficulty": "ambiguous", "transcript": "split",
             "expected_action": "View > Split Vertical",
             "kept_ok": ["View > Split Horizontal"]},
            {"app": "kate", "difficulty": "none", "transcript": "compile",
             "expected_action": None},
        ]
        with tempfile.TemporaryDirectory() as tmp:
            ranker = Path(tmp) / "ranker.py"
            ranker.write_text(
                'import json, sys\n'
                'q = json.load(sys.stdin)\n'
                'r = {"save": ["File > Save"], "persist": ["File > Open"], '
                '"split": ["View > Split Horizontal"], "compile": []}\n'
                'json.dump({"ranked": [{"action": a, "score": 1} for a in r[q["transcript"]]]}, sys.stdout)\n'
            )
            result, output = self.score(cases, f"{sys.executable} {ranker}")
        self.assertEqual(result["top1"], 0.5)
        self.assertEqual(result["kept_set"], 0.75)
        self.assertEqual(result["per_app"]["kate"]["cases"], 4)
        for difficulty, top1, kept in [
            ("easy", 1, 1), ("paraphrase", 0, 0),
            ("ambiguous", 0, 1), ("none", 1, 1),
        ]:
            self.assertEqual(result["per_difficulty"][difficulty],
                             {"cases": 1, "top1": top1, "kept_set": kept})
            self.assertIn(f"{difficulty}: top-1 {top1:.3f}", output)

    def test_known_latencies_use_nearest_rank(self):
        case = SCORER.parse_case({"app": "kate", "transcript": "save",
                                  "expected_action": "File > Save", "kept_ok": []})
        times = iter([0, 0.001, 1, 1.003, 2, 2.005, 3, 3.009])
        result = SCORER.evaluate([case] * 4, {"kate": ["File > Save"]},
                                 lambda *args: {"ranked": [{"action": "File > Save", "score": 1}]},
                                 clock=lambda: next(times))
        self.assertAlmostEqual(result["latency_ms_p50"], 3)
        self.assertAlmostEqual(result["latency_ms_p95"], 9)
        self.assertEqual(result["top1"], 1)
        self.assertEqual(result["kept_set"], 1)

    def test_malformed_gold_reports_line_before_running_ranker(self):
        valid = {"app": "kate", "transcript": "save", "expected_action": "File > Save", "kept_ok": []}
        invalid = ["{", "", "[]", json.dumps({**valid, "kept_ok": "Save"}),
                   json.dumps({**valid, "app": "../kate"}),
                   json.dumps({**valid, "expected_action": "unknown"}),
                   json.dumps({key: value for key, value in valid.items() if key != "kept_ok"})]
        for line in invalid:
            with self.subTest(line=line), tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / "cases.jsonl"
                path.write_text(json.dumps(valid) + "\n" + line + "\n")
                run = subprocess.run([sys.executable, str(HERE / "score.py"),
                                      "--ranker", "missing-ranker-command", "--cases", str(path)],
                                     capture_output=True, text=True)
                self.assertNotEqual(run.returncode, 0)
                self.assertIn(f"{path}:2:", run.stderr)
                self.assertNotIn("missing-ranker-command", run.stderr)

    def test_rejects_invalid_rankings(self):
        for ranked in [[{"action": "unknown", "score": 1}],
                       [{"action": "Save", "score": float("nan")}],
                       [{"action": "Save", "score": True}],
                       [{"action": "Save", "score": 1}, {"action": "Save", "score": 1}],
                       [{"action": "Save", "score": 1}, {"action": "Open", "score": 2}],
                       ["Save"]]:
            with self.subTest(ranked=ranked), self.assertRaises(ValueError):
                SCORER.ranking({"ranked": ranked}, ["Save", "Open"])

    def test_seed_requires_more_than_word_overlap(self):
        result, _ = self.score()
        self.assertEqual(result["cases"], 100)
        self.assertLess(result["top1"], 0.3)
        for app, scores in result["per_app"].items():
            self.assertEqual(scores["cases"], 50)
            self.assertLess(scores["top1"], 0.3)
            catalogue = set((HERE / "gold" / f"{app}.catalogue.txt").read_text().splitlines())
            cases = [json.loads(line) for line in
                     (HERE / "gold" / f"{app}.cases.jsonl").read_text().splitlines()]
            self.assertEqual(sum(c["difficulty"] == "none" for c in cases), 10)
            self.assertEqual(len({c["transcript"] for c in cases}), 50)
            self.assertEqual({c["difficulty"] for c in cases},
                             {"easy", "paraphrase", "ambiguous", "none"})
            for case in cases:
                if case["difficulty"] == "none":
                    self.assertIsNone(case["expected_action"])
                    self.assertFalse(case.get("kept_ok"))
                else:
                    self.assertIn(case["expected_action"], catalogue)
                    self.assertTrue(set(case.get("kept_ok", [])) <= catalogue)
                if case["difficulty"] == "ambiguous":
                    self.assertTrue(case["kept_ok"])


if __name__ == "__main__":
    unittest.main()

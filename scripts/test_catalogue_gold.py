import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent / "catalogue-gold"


class CatalogueGoldTests(unittest.TestCase):
    def score(self, cases=None, ranker="python3 baseline.py"):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "result.json"
            args = [sys.executable, str(HERE / "score.py"), "--ranker", ranker,
                    "--out", str(out)]
            if cases is not None:
                path = Path(tmp) / "cases.jsonl"
                path.write_text("".join(json.dumps(c) + "\n" for c in cases))
                args += ["--cases", str(path)]
            run = subprocess.run(args, capture_output=True, text=True, check=True)
            return json.loads(out.read_text()), run.stdout

    def test_reports_difficulties_and_scores_abstention_and_acceptable_alternatives(self):
        cases = [
            {"app": "kate", "difficulty": "easy", "transcript": "save",
             "expected_action": "File > Save"},
            {"app": "kate", "difficulty": "paraphrase", "transcript": "persist",
             "expected_action": "File > Save"},
            {"app": "kate", "difficulty": "ambiguous", "transcript": "split",
             "expected_action": "View > Split View > Split Vertical",
             "kept_ok": ["View > Split View > Split Horizontal"]},
            {"app": "kate", "difficulty": "none", "transcript": "compile",
             "expected_action": None},
        ]
        with tempfile.TemporaryDirectory() as tmp:
            ranker = Path(tmp) / "ranker.py"
            ranker.write_text(
                'import json, sys\n'
                'q = json.load(sys.stdin)\n'
                'r = {"save": ["File > Save"], "persist": ["File > Open…"], '
                '"split": ["View > Split View > Split Horizontal"], "compile": []}\n'
                'json.dump({"ranked": r[q["transcript"]]}, sys.stdout)\n'
            )
            result, output = self.score(cases, f"{sys.executable} {ranker}")
        self.assertEqual(result["top1"], 0.5)
        self.assertEqual(result["kept_set"], 0.75)
        self.assertEqual(result["per_app"]["kate"]["cases"], 4)
        for difficulty, top1, kept in [
            ("easy", 1, 1), ("paraphrase", 0, 0),
            ("ambiguous", 0, 1), ("none", 1, 1),
        ]:
            self.assertEqual({k: result["per_difficulty"][difficulty][k]
                              for k in ("cases", "top1", "kept_set")},
                             {"cases": 1, "top1": top1, "kept_set": kept})
            self.assertIn(f"{difficulty}: top-1 {top1:.3f}", output)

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
            self.assertEqual(sum(c["difficulty"] == "none" for c in cases),
                             {"dolphin": 13, "kate": 11}[app])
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
            snapshot = json.loads((HERE / "gold" / f"{app}.snapshot.json").read_text())
            run = subprocess.run([sys.executable, str(HERE / "build_catalogue.py"),
                                  str(HERE / "gold" / f"{app}.snapshot.json")],
                                 capture_output=True, text=True, check=True)
            self.assertEqual(catalogue, set(run.stdout.splitlines()))

    def test_catalogue_excludes_empty_top_level_menus_and_parents(self):
        entries = [
            {"menu_path": [], "label": "Zoom", "role": "menu"},
            {"menu_path": [], "label": "Magnify", "role": "menu item", "has_submenu": True},
            {"menu_path": [], "label": "Scale", "role": "menu item", "parent_role": "menu bar"},
            {"menu_path": [], "label": "Size", "role": "menu item", "parent_role": "popup menu"},
            {"menu_path": [], "label": "Save", "role": "menu item"},
            {"menu_path": ["View"], "label": "Scale", "role": "menu item"},
            {"menu_path": ["View", "Scale"], "label": "Larger", "role": "menu item"},
            {"menu_path": ["View"], "label": "Empty", "role": "menu"},
        ]
        with tempfile.TemporaryDirectory() as tmp:
            snapshot = Path(tmp) / "snapshot.json"
            snapshot.write_text(json.dumps([
                {"app": "editor", "destructive": False, **item} for item in entries]))
            run = subprocess.run([sys.executable, str(HERE / "build_catalogue.py"), str(snapshot)],
                                 capture_output=True, text=True, check=True)
        self.assertEqual(run.stdout.splitlines(), ["Save", "View > Empty", "View > Scale > Larger"])

    def test_sequential_scoring_stops_after_first_failed_call(self):
        with tempfile.TemporaryDirectory() as tmp:
            count = Path(tmp) / "calls"
            ranker = Path(tmp) / "fail.py"
            ranker.write_text(
                'from pathlib import Path\n'
                f'p=Path({str(count)!r})\n'
                'p.write_text(p.read_text()+"call\\n" if p.exists() else "call\\n")\n'
                'raise SystemExit("measurement failed")\n')
            run = subprocess.run([sys.executable, str(HERE / "score.py"),
                                  "--ranker", f"{sys.executable} {ranker}"],
                                 capture_output=True, text=True)
            self.assertNotEqual(run.returncode, 0)
            self.assertIn("measurement failed", run.stderr)
            self.assertEqual(count.read_text().splitlines(), ["call"])

    def test_invalid_catalogue_input_stops_before_any_call(self):
        cases = [{"app": "kate", "difficulty": "easy", "transcript": "save",
                  "expected_action": "File > Save"},
                 {"app": "kate", "difficulty": "easy", "transcript": "missing",
                  "expected_action": "Invalid menu container"}]
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "cases.jsonl"
            path.write_text("".join(json.dumps(case) + "\n" for case in cases))
            marker = Path(tmp) / "called"
            run = subprocess.run([sys.executable, str(HERE / "score.py"), "--cases", str(path),
                                  "--ranker", f"touch {marker}"], capture_output=True, text=True)
            self.assertNotEqual(run.returncode, 0)
            self.assertIn("invalid catalogue input", run.stderr)
            self.assertFalse(marker.exists())

    def test_probability_tail_retains_second_answer_but_run_gate_keeps_only_winner(self):
        cases = [{"app": "kate", "difficulty": "ambiguous", "transcript": text,
                  "expected_action": "File > Open…"} for text in ("uncertain", "certain", "floor")]
        with tempfile.TemporaryDirectory() as tmp:
            ranker = Path(tmp) / "ranker.py"
            ranker.write_text(
                'import json,sys\n'
                'q=json.load(sys.stdin)\n'
                'p={"uncertain": [0.6,0.35,0.05], "certain": [0.81,0.14,0.05], '
                '"floor": [0.6,0.04,0.04]}[q["transcript"]]\n'
                'probs=dict(zip(["File > Save","File > Open…","__none__"],p))\n'
                'if q["transcript"]=="floor": probs.update({"File > Close":0.24,"File > Reload":0.04,"File > Quit":0.04})\n'
                'json.dump({"ranked":["File > Save", "File > Open…"], "probabilities":probs},sys.stdout)\n')
            result, _ = self.score(cases, f"{sys.executable} {ranker}")
        self.assertEqual(result["top1"], 0)
        self.assertEqual(result["kept_set"], 0)
        self.assertAlmostEqual(result["retained_recall"], 1 / 3)
        self.assertEqual(result["per_app_difficulty"]["kate"]["ambiguous"]["cases"], 3)

    def test_jev_cli_ranks_joint_menu_probabilities_and_abstains(self):
        import os
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "typesafe_sdk.py").write_text(
                'from types import SimpleNamespace as S\n'
                'class Choice:\n'
                ' def __init__(self, **kwargs): pass\n'
                'class TypeSafeClient:\n'
                ' def __init__(self, **kwargs): pass\n'
                ' def __enter__(self): return self\n'
                ' def __exit__(self, *args): pass\n'
                ' def system_one(self, state, questions, model):\n'
                '  p={"File":0.6,"Edit":0.3,"none":0.1} if state["transcript"]=="save" else '
                '{"File":0.1,"Edit":0.1,"none":0.8}\n'
                '  return S(model="test",answers={"menu":S(probabilities=p),'
                '"File":S(probabilities={"0":0.4,"1":0.6}),'
                '"Edit":S(probabilities={"0":1.0})})\n')
            env = {**os.environ, "PYTHONPATH": tmp}
            for transcript, expected in (("save", ["File > Save", "Edit > Undo", "File > Open"]),
                                         ("missing", [])):
                run = subprocess.run([sys.executable, str(HERE / "jev.py")],
                    input=json.dumps({"app":"editor", "transcript":transcript,
                                      "actions":["File > Open", "File > Save", "Edit > Undo"]}),
                    capture_output=True, text=True, env=env, check=True)
                response = json.loads(run.stdout)
                self.assertEqual(response["ranked"], expected)
                self.assertAlmostEqual(sum(response["probabilities"].values()), 1)
                self.assertEqual(response["model"], "test")

    def test_frontier_cli_reads_structured_output_and_caps_calls(self):
        import os
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            cli = directory / "codex"
            cli.write_text('#!/usr/bin/env python3\nimport json,sys\n'
                'from pathlib import Path\n'
                'assert sys.stdin.read() == ""\n'
                'schema=json.loads(Path(sys.argv[sys.argv.index("--output-schema")+1]).read_text())\n'
                'assert schema["required"] == ["options"]\n'
                'item=schema["properties"]["options"]["items"]\n'
                'assert set(item["properties"]) == set(item["required"]) == {"path","probability"}\n'
                'assert schema["additionalProperties"] is item["additionalProperties"] is False\n'
                'Path(sys.argv[sys.argv.index("--output-last-message")+1]).write_text('
                'json.dumps({"options":[{"path":"File > Save","probability":0.9},{"path":"__none__","probability":0.1}]}))\n'
                'print(json.dumps({"type":"turn.completed","usage":{"input_tokens":10}}))\n')
            cli.chmod(0o755)
            ledger = directory / "run"
            env = {**os.environ, "PATH": tmp + os.pathsep + os.environ["PATH"],
                   "FRONTIER_RUN_DIR": str(ledger)}
            args = [sys.executable, str(HERE / "frontier.py")]
            request = json.dumps({"app":"editor","transcript":"save","actions":["File > Save"]})
            run = subprocess.run(args, input=request, capture_output=True, text=True, env=env, check=True)
            self.assertEqual(json.loads(run.stdout)["ranked"], ["File > Save"])
            self.assertTrue((ledger / "000.response.jsonl").is_file())
            for i in range(1, 100):
                (ledger / f"{i:03d}.request.json").write_text(request)
            run = subprocess.run(args, input=request, capture_output=True, text=True, env=env)
            self.assertNotEqual(run.returncode, 0)
            self.assertIn("100-call budget", run.stderr)
            self.assertEqual(len(list(ledger.glob("*.response.jsonl"))), 1)


if __name__ == "__main__":
    unittest.main()

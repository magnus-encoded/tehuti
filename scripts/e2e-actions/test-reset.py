#!/usr/bin/env python3
"""Exercise step isolation against a private headless compositor."""
import runpy
import os
import tempfile
import unittest

from types import SimpleNamespace

runner = SimpleNamespace(**runpy.run_path(os.path.join(os.path.dirname(__file__), "run")))


class StepIsolation(unittest.TestCase):
    def test_reset_dismisses_surfaces_and_restores_app_level(self):
        run = runner.vt("launch", "--terminal").stdout.strip().splitlines()[-1]
        try:
            for commands, pointer, value in [
                ([("say", "keyboard")], "/overlays/keyboard", "true"),
                ([("say", "open library")], "/launcher/rows/0/name", '"Library"'),
                ([("press", "guide")], "/level", '"Columns"'),
                ([("hold", "guide"), ("clock", "advance", "1000"), ("release", "guide")], "/overlays/menu", "true"),
            ]:
                for command in commands:
                    runner.vt("drive", run, *command)
                runner.vt("drive", run, "wait-for", pointer, value)
                runner.reset(run)
                current = runner.scene(run)
                self.assertEqual(current["level"], "App")
                self.assertIsNone(current["launcher"])
                self.assertFalse(any(current["overlays"].values()))
        finally:
            runner.vt("cleanup", run)

    def test_keyboard_and_launcher_pass_in_both_orders(self):
        steps = [
            'say: keyboard\nexpect: pointer /overlays/keyboard true\n',
            'say: open library\nexpect: pointer /launcher/rows/0/name "Library"\n',
        ]
        for ordered in (steps, list(reversed(steps))):
            with tempfile.NamedTemporaryFile(mode="w", suffix=".steps") as feature:
                feature.write("launch: --terminal\n" + "\n".join(ordered))
                feature.flush()
                _, _, _, results = runner.run_file(feature.name, None)
                self.assertEqual(len(results), 2)
                self.assertTrue(all(not failures for _, failures, _ in results), results)


if __name__ == "__main__":
    unittest.main()

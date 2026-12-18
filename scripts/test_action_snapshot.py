import importlib.util
import json
import subprocess
import tempfile
import unittest
from pathlib import Path

TOOL = Path(__file__).parent / 'catalogue-gold/action_snapshot.py'


class ActionSnapshotTests(unittest.TestCase):
    def run_diff(self, before, after):
        with tempfile.TemporaryDirectory() as directory:
            paths = [Path(directory) / name for name in ('before.json', 'after.json')]
            for path, actions in zip(paths, (before, after)):
                path.write_text(json.dumps(actions))
            return subprocess.run(['python3', str(TOOL), 'diff', *map(str, paths)], capture_output=True, text=True)

    def test_snapshot_diff_reports_added_lost_and_renamed(self):
        fixtures = TOOL.parent / 'snapshots'
        result = self.run_diff(json.loads((fixtures / 'before.json').read_text()), json.loads((fixtures / 'after.json').read_text()))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, (fixtures / 'diff.json').read_text())

    def test_identical_snapshots_ignore_input_order(self):
        actions = json.loads((TOOL.parent / 'snapshots/before.json').read_text())
        result = self.run_diff(actions, actions[::-1])
        self.assertEqual(json.loads(result.stdout), {'added': [], 'lost': [], 'renamed': []})

    def test_ambiguous_moves_remain_added_and_lost(self):
        old = {'app': 'editor', 'menu_path': ['File'], 'label': 'Open', 'destructive': False}
        new = [dict(old, menu_path=[path]) for path in ('Tools', 'Edit')]
        result = self.run_diff([old], new)
        self.assertEqual(json.loads(result.stdout), {'added': new[::-1], 'lost': [old], 'renamed': []})

    def test_rejects_malformed_and_duplicate_actions(self):
        valid = {'app': 'editor', 'menu_path': [], 'label': 'Open', 'destructive': False}
        for actions in ([{}], [dict(valid, destructive='false')], [dict(valid, menu_path='File')], [valid, valid]):
            with self.subTest(actions=actions):
                self.assertNotEqual(self.run_diff(actions, []).returncode, 0)

    def test_shortcut_uses_only_explicit_accelerator_field(self):
        spec = importlib.util.spec_from_file_location('action_snapshot', TOOL)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        for binding, expected in (
            ('Alt+D', ''), ('Alt+F', ''), ('Ctrl+Q', ''),
            ('Alt+D;;', ''), ('Alt+F;Alt+F:Q;Ctrl+Q', 'Ctrl+Q'),
            (';;Ctrl+Shift+F', 'Ctrl+Shift+F'), (';;', ''), ('', ''),
            (None, ''), ('Alt+D;', ''), ('Alt+D;;;Ctrl+Q', ''),
        ):
            with self.subTest(binding=binding):
                self.assertEqual(module.accelerator(binding), expected)

    def test_destructive_labels_match_whole_words(self):
        spec = importlib.util.spec_from_file_location('action_snapshot', TOOL)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        for label in ('Delete File', 'Remove...', 'QUIT', 'Discard Changes', 'Move to Trash', 'Erase', 'Exit'):
            self.assertTrue(module.destructive(label), label)
        for label in ('Undelete', 'Open', 'Removeable'):
            self.assertFalse(module.destructive(label), label)


if __name__ == '__main__':
    unittest.main()

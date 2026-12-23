import subprocess
import tempfile
import unittest
from pathlib import Path


CHECK = Path(__file__).resolve().with_name('check-adr-numbers')


class AdrNumbersTest(unittest.TestCase):
    def check_paths(self, paths):
        with tempfile.TemporaryDirectory() as directory:
            for name in paths:
                path = Path(directory) / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
            return subprocess.run([str(CHECK), directory], capture_output=True, text=True)

    def test_unique_numbers_pass(self):
        result = self.check_paths([
            'docs/adr/0001-first.md',
            'crates/a/docs/adr/0002-second.md',
            'crates/b/docs/adr/0003-third.md',
            'docs/adr/README.md',
        ])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_duplicates_name_both_files(self):
        pairs = [
            ('docs/adr/0007-first.md', 'docs/adr/0007-second.md'),
            ('docs/adr/0007-first.md', 'crates/a/docs/adr/0007-second.md'),
            ('crates/a/docs/adr/0007-first.md', 'crates/b/docs/adr/0007-second.md'),
        ]
        for pair in pairs:
            with self.subTest(pair=pair):
                result = self.check_paths(pair)
                self.assertEqual(result.returncode, 1)
                for name in pair:
                    self.assertIn(name, result.stderr)


if __name__ == '__main__':
    unittest.main()

"""A change cannot remove or thin an existing test in silence."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent / "check-kept-tests"
RUST = """mod tests {
    @[test]
    fn opens() {
        assert_eq!(1, 1);
        assert!(true, "still open");
    }

    @[test]
    fn closes() {
        assert!(true);
    }
}
""".replace("@", "#")
PYTHON = """class Speech(TestCase):
    def test_hears(self):
        self.assertTrue(1)
        self.assertEqual(1, 1)
"""


class KeptTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.git("init", "-q")
        self.base = self.commit({"a.rs": RUST, "test_speech.py": PYTHON})

    def git(self, *command):
        identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"]
        return subprocess.run(["git", *identity, *command], cwd=self.root, env=self.clean(), check=True,
                              capture_output=True, text=True).stdout.strip()

    def clean(self):
        return {name: value for name, value in os.environ.items() if not name.startswith(("GIT_", "GITHUB_"))}

    def commit(self, files, message="change"):
        for name, text in files.items():
            (self.root / name).write_text(text, encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-q", "--allow-empty", "-m", message)
        return self.git("rev-parse", "HEAD")

    def check_change(self, files, message="change"):
        self.commit(files, message)
        done = subprocess.run([str(SCRIPT), self.base], cwd=self.root, env=self.clean(), capture_output=True, text=True)
        self.assertEqual(done.stderr, "")
        return done.returncode, done.stdout

    def test_a_removed_test_fails_without_a_reason(self):
        code, said = self.check_change({"a.rs": RUST.replace("fn closes", "fn shuts")})
        self.assertEqual(code, 1)
        self.assertIn("closes: removed. Reason: MISSING", said)
        self.assertNotIn("opens", said)

    def test_a_test_with_fewer_assertions_fails_without_a_reason(self):
        for path, text, finding in [
            ("a.rs", RUST.replace("        assert_eq!(1, 1);\n", ""), "opens: 2 assertions before, 1 now"),
            ("a.rs", RUST.replace("    #[test]\n    fn opens", "    #[test]\n    #[ignore]\n    fn opens"), "opens: ignored"),
            ("test_speech.py", PYTHON.replace("        self.assertTrue(1)\n", ""), "test_hears: 2 assertions before, 1 now"),
            ("test_speech.py", PYTHON.replace("    def", "    @skip('slow')\n    def"), "test_hears: ignored"),
        ]:
            with self.subTest(finding):
                code, said = self.check_change({"a.rs": RUST, "test_speech.py": PYTHON, path: text})
                self.assertEqual(code, 1)
                self.assertIn(finding, said)

    def test_neighbours_and_namesakes_do_not_hide_a_test(self):
        trait = "trait Door {\n    fn knock();\n    fn ring(\n        times: u8,\n    );\n}\n"
        short = RUST.replace("fn closes() {\n        assert!(true);\n    }", "fn closes() { assert!(true); }\n\n    fn after() {\n    }")
        helper = RUST.replace("fn opens() {", "fn opens() {\n        fn door() { }")
        cases = [
            (trait + RUST, trait + RUST.replace('        assert!(true, "still open");\n', ""), "opens: 2 assertions before, 1 now"),
            (short, short.replace("fn closes() { assert!(true); }", "fn closes() {}"), "closes: 1 assertions before, 0 now"),
            (helper, helper.replace("        assert_eq!(1, 1);\n", ""), "opens: 2 assertions before, 1 now"),
            (RUST, RUST.replace("fn closes", "#[cfg_attr(slow, ignore)]\n    fn closes"), "closes: ignored"),
        ]
        for before, after, finding in cases:
            with self.subTest(finding):
                self.base = self.commit({"a.rs": before})
                code, said = self.check_change({"a.rs": after})
                self.assertEqual(code, 1)
                self.assertIn(finding, said)
        self.base = self.commit({"a.rs": RUST, "b.rs": RUST})
        thin = RUST.replace("        assert_eq!(1, 1);\n", "")
        code, said = self.check_change({"a.rs": thin, "b.rs": RUST.replace("assert_eq!(1, 1);", "assert_eq!(1, 1); assert!(true);")})
        self.assertEqual(code, 1)
        self.assertIn("opens: 2 and 2 assertions before, 3 and 1 now", said)

    def test_a_reason_covers_only_the_test_it_names(self):
        shorter = {"a.rs": "mod tests {\n}\n"}
        code, said = self.check_change(shorter, "Drop it\n\nChanged-test: closes: windows close by themselves now")
        self.assertEqual(code, 1)
        self.assertIn("closes: removed. Reason: windows close by themselves now", said)
        self.assertIn("opens: removed. Reason: MISSING", said)
        code, said = self.check_change(shorter, "More\n\nChanged-test: opens:   ")
        self.assertEqual(code, 1)
        self.assertIn("opens: removed. Reason: MISSING", said)
        code, said = self.check_change(shorter, "More\n\nChanged-test: opens: nothing opens here")
        self.assertEqual(code, 0)

    def test_a_moved_test_is_still_there(self):
        self.git("rm", "-q", "a.rs")
        code, said = self.check_change({"b.rs": RUST})
        self.assertEqual(code, 0)
        self.assertIn("every existing test is kept", said)

    def test_an_edited_test_is_listed_and_passes(self):
        code, said = self.check_change({"a.rs": RUST.replace("assert_eq!(1, 1)", "assert_eq!(2, 2)")})
        self.assertEqual(code, 0)
        self.assertIn("opens: edited, with no fewer assertions", said)


if __name__ == "__main__":
    unittest.main()

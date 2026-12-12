"""End-to-end tests for scripts/comment-lint."""

from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().with_name("comment-lint")


def git(repo: Path, *args: str) -> str:
    res = subprocess.run(
        ["git", "-C", str(repo), *args],
        capture_output=True,
        text=True,
        check=True,
    )
    return res.stdout


def init_repo(root: Path, files: dict[str, str]) -> Path:
    git(root, "init", "-b", "main", "-q")
    git(root, "config", "user.email", "test@example.com")
    git(root, "config", "user.name", "Test")
    for rel, content in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
    git(root, "add", ".")
    git(root, "commit", "-q", "-m", "initial")
    git(root, "checkout", "-q", "-b", "feature")
    return root


def run_lint(repo: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(SCRIPT), str(repo)],
        capture_output=True,
        text=True,
        check=False,
    )


class CommentLintTests(unittest.TestCase):
    def test_old_comments_never_fail(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(
                Path(tmp),
                {
                    "src/lib.rs": "// Old comment.\npub fn a() -> u32 {\n    1\n}\n",
                },
            )
            (repo / "src/lib.rs").write_text(
                "// Old comment.\npub fn a() -> u32 {\n    2\n}\n",
                encoding="utf-8",
            )
            res = run_lint(repo)
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)

    def test_moved_line_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(
                Path(tmp),
                {
                    "src/a.rs": "// Existing comment.\npub fn a() {}\n",
                    "src/b.rs": "pub fn b() {}\n",
                },
            )
            (repo / "src/a.rs").write_text("pub fn a() {}\n", encoding="utf-8")
            (repo / "src/b.rs").write_text(
                "    // Existing comment.\npub fn b() {}\n", encoding="utf-8"
            )
            res = run_lint(repo)
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)

    def test_added_plain_comments_fail_with_file_and_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(
                Path(tmp),
                {
                    "src/lib.rs": "pub fn a() {}\n",
                    "scripts/run": "#!/usr/bin/env bash\nset -euo pipefail\n",
                },
            )
            (repo / "src/lib.rs").write_text(
                "//! Module doc.\n/// Restates a.\n// Inline note.\npub fn a() {}\n",
                encoding="utf-8",
            )
            (repo / "scripts/run").write_text(
                "#!/usr/bin/env bash\n# Restates set.\nset -euo pipefail\n",
                encoding="utf-8",
            )
            res = run_lint(repo)
            self.assertEqual(res.returncode, 1)
            lines = res.stdout.splitlines()
            self.assertEqual(len(lines), 4, res.stdout)
            self.assertTrue(lines[0].startswith("scripts/run:2:"))
            self.assertTrue(lines[1].startswith("src/lib.rs:1:"))
            self.assertTrue(lines[2].startswith("src/lib.rs:2:"))
            self.assertTrue(lines[3].startswith("src/lib.rs:3:"))

    def test_shebang_in_new_script_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(Path(tmp), {"README.md": "hi\n"})
            script = repo / "scripts/tool"
            script.parent.mkdir(parents=True, exist_ok=True)
            script.write_text("#!/usr/bin/env bash\necho ok\n", encoding="utf-8")
            git(repo, "add", "scripts/tool")
            res = run_lint(repo)
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)

    def test_safety_url_docs_and_adr_links_pass(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(Path(tmp), {"src/lib.rs": "pub fn a() {}\n"})
            (repo / "src/lib.rs").write_text(
                "// See https://example.com/spec for the wire order.\n"
                "// Constraint recorded in docs/adr/0001-correctness-first.md.\n"
                "// Required by ADR 0009.\n"
                "pub fn a() {\n"
                "    // SAFETY: pointer is aligned and live for this call.\n"
                "    // Verified by the caller above.\n"
                "}\n",
                encoding="utf-8",
            )
            res = run_lint(repo)
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)

    def test_errors_and_panics_doc_sections_pass(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(Path(tmp), {"src/lib.rs": "pub fn open() {}\n"})
            (repo / "src/lib.rs").write_text(
                "/// # Errors\n"
                "///\n"
                "/// Returns an error if the socket cannot be bound.\n"
                "///\n"
                "/// # Panics\n"
                "///\n"
                "/// Panics if the index exceeds the buffer length.\n"
                "pub fn open() {}\n",
                encoding="utf-8",
            )
            res = run_lint(repo)
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)

    def test_doc_before_errors_section_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(Path(tmp), {"src/lib.rs": "pub fn open() {}\n"})
            (repo / "src/lib.rs").write_text(
                "/// Opens the socket.\n"
                "/// # Errors\n"
                "/// Returns an error if busy.\n"
                "pub fn open() {}\n",
                encoding="utf-8",
            )
            res = run_lint(repo)
            self.assertEqual(res.returncode, 1)
            lines = res.stdout.splitlines()
            self.assertEqual(len(lines), 1, res.stdout)
            self.assertTrue(lines[0].startswith("src/lib.rs:1:"))

    def test_doc_on_test_fn_fails_even_with_url_or_panics(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(Path(tmp), {"src/lib.rs": ""})
            (repo / "src/lib.rs").write_text(
                "/// See https://example.com\n"
                "#[test]\n"
                "fn checks_url() {}\n"
                "\n"
                "#[test]\n"
                "/// # Panics\n"
                "fn checks_after_attr() {}\n",
                encoding="utf-8",
            )
            res = run_lint(repo)
            self.assertEqual(res.returncode, 1)
            lines = res.stdout.splitlines()
            self.assertEqual(len(lines), 2, res.stdout)
            self.assertIn("src/lib.rs:1:", lines[0])
            self.assertIn("#[test]", lines[0])
            self.assertIn("src/lib.rs:6:", lines[1])
            self.assertIn("#[test]", lines[1])

    def test_doc_on_fn_inside_cfg_test_module_fails_always(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(Path(tmp), {"src/lib.rs": ""})
            (repo / "src/lib.rs").write_text(
                "#[cfg(test)]\n"
                "mod tests {\n"
                "    /// See https://example.com\n"
                "    fn helper() {}\n"
                "}\n",
                encoding="utf-8",
            )
            res = run_lint(repo)
            self.assertEqual(res.returncode, 1)
            lines = res.stdout.splitlines()
            self.assertEqual(len(lines), 1, res.stdout)
            self.assertIn("src/lib.rs:3:", lines[0])
            self.assertIn("#[cfg(test)]", lines[0])

    def test_doc_on_fn_in_tests_dir_fails_always(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = init_repo(Path(tmp), {"tests/integration.rs": ""})
            (repo / "tests/integration.rs").write_text(
                "/// See docs/agents/comments.md\n"
                "fn setup() {}\n",
                encoding="utf-8",
            )
            res = run_lint(repo)
            self.assertEqual(res.returncode, 1)
            lines = res.stdout.splitlines()
            self.assertEqual(len(lines), 1, res.stdout)
            self.assertIn("tests/integration.rs:1:", lines[0])
            self.assertIn("tests/", lines[0])


if __name__ == "__main__":
    unittest.main()

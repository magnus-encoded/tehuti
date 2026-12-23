import os
import pathlib
import subprocess
import tempfile
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]


class Promotion(unittest.TestCase):
    def test_missing_smoke_asset_prevents_promotion(self):
        with tempfile.TemporaryDirectory() as directory:
            fake = pathlib.Path(directory) / 'gh'
            fake.write_text('#!/bin/sh\ncase "$*" in\n*--json*) echo start-screen.png;;\n*) exit 99;;\nesac\n')
            fake.chmod(0o755)
            result = subprocess.run(
                ['bash', str(ROOT / 'scripts/promote-release'), 'v1.0.0'],
                env={**os.environ, 'PATH': directory + ':' + os.environ['PATH']},
                capture_output=True, text=True,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('bar.png', result.stderr)

    def test_complete_smoke_assets_allow_promotion(self):
        with tempfile.TemporaryDirectory() as directory:
            fake = pathlib.Path(directory) / 'gh'
            log = pathlib.Path(directory) / 'edit'
            fake.write_text(f'''#!/bin/sh
case "$*" in
*--json*) printf '%s\\n' start-screen.png bar.png launcher.png settings.png keyboard.png;;
*) printf '%s' "$*" > '{log}';;
esac
''')
            fake.chmod(0o755)
            subprocess.run(['bash', str(ROOT / 'scripts/promote-release'), 'v1.0.0'],
                           env={**os.environ, 'PATH': directory + ':' + os.environ['PATH']}, check=True)
            self.assertEqual(log.read_text(), 'release edit v1.0.0 --prerelease=false --latest')


class ReleaseArchive(unittest.TestCase):
    WORKFLOW = ROOT / '.github/workflows/release.yml'

    def archive_check(self):
        lines = [line.strip() for line in self.WORKFLOW.read_text().splitlines()
                 if line.strip().startswith('tar -tzf "$archive"')]
        self.assertEqual(len(lines), 1, lines)
        return lines[0]

    def run_check(self, members):
        with tempfile.TemporaryDirectory() as directory:
            package = pathlib.Path(directory) / 'package'
            package.mkdir()
            for name in members:
                (package / name).write_text('x')
            archive = pathlib.Path(directory) / 'tehuti-0.0.0-x86_64-linux.tar.gz'
            subprocess.run(['tar', '-czf', str(archive), '-C', str(package), '.'], check=True)
            return subprocess.run(['bash', '--noprofile', '--norc', '-e', '-o', 'pipefail', '-c', self.archive_check()],
                                  env={**os.environ, 'archive': str(archive)}, capture_output=True).returncode

    def test_release_workflow_packages_tehuti_update_for_both_arches(self):
        workflow = self.WORKFLOW.read_text()
        self.assertIn('arch: [x86_64, i686]', workflow)
        self.assertIn('install -m 755 scripts/tehuti-update package/tehuti-update', workflow)

    def test_archive_check_passes_with_the_updater_among_many_files(self):
        self.assertEqual(self.run_check(['tehuti-update', *(f'file-{n}' for n in range(5000))]), 0)

    def test_archive_check_fails_without_the_updater(self):
        self.assertNotEqual(self.run_check(['tehuti']), 0)

    def test_workflow_steps_never_pipe_into_quiet_grep(self):
        for workflow in sorted((ROOT / '.github/workflows').glob('*.yml')):
            for number, line in enumerate(workflow.read_text().splitlines(), 1):
                with self.subTest(file=workflow.name, line=number):
                    self.assertNotRegex(line, r'\|\s*grep\s+-[A-Za-z]*q',
                                        'pipefail turns the SIGPIPE from an early grep -q exit into a failure')

"""Pixel tolerance must not conceal small displaced details."""
from pathlib import Path
import argparse
import runpy
import tempfile
import unittest

from PIL import Image

COMPARE = runpy.run_path(str(Path(__file__).with_name("visual-tests")))["compare"]


class PixelComparison(unittest.TestCase):
    def test_three_channel_levels_are_allowed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            Image.new("RGB", (8, 8), (20, 30, 40)).save(root / "golden.png")
            Image.new("RGB", (8, 8), (23, 27, 40)).save(root / "actual.png")
            self.assertTrue(COMPARE(root / "actual.png", root / "golden.png", root / "diff.png"))

    def test_different_dimensions_fail_even_when_pixels_are_black(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            Image.new("RGB", (8, 8)).save(root / "golden.png")
            Image.new("RGB", (9, 8)).save(root / "actual.png")
            self.assertFalse(COMPARE(root / "actual.png", root / "golden.png", root / "diff.png"))
            self.assertTrue((root / "diff.png").exists())

    def test_one_changed_pixel_fails_and_writes_diff(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            image = Image.new("RGB", (8, 8), (20, 30, 40))
            image.save(root / "golden.png")
            image.putpixel((3, 4), (24, 30, 40))
            image.save(root / "actual.png")
            self.assertFalse(COMPARE(root / "actual.png", root / "golden.png", root / "diff.png"))
            with Image.open(root / "diff.png") as diff:
                self.assertEqual(diff.getpixel((3, 4)), (32, 0, 0))


class LauncherLayout(unittest.TestCase):
    def setUp(self):
        self.check = runpy.run_path(str(Path(__file__).with_name("visual-tests")))["launcher_layout"]
        self.scene = {"launcher": {"layout": {
            "glyphs": [{"ink": [9, 9, 19, 19], "circle": [0, 0, 28, 28]}],
            "rows": [{"y": 150, "height": 72}, {"y": 222, "height": 72}],
            "panel": {"y": 36, "height": 1000}, "rows_bottom": 294,
        }}}

    def test_natural_rows_centred_ink_and_empty_space_below_pass(self):
        self.check(self.scene)

    def test_displaced_ink_fails(self):
        self.scene["launcher"]["layout"]["glyphs"][0]["ink"] = [12, 9, 22, 19]
        with self.assertRaisesRegex(AssertionError, "off centre"):
            self.check(self.scene)

    def test_stretched_rows_fail(self):
        self.scene["launcher"]["layout"]["rows"] = [{"y": 150, "height": 400}]
        with self.assertRaisesRegex(AssertionError, "natural height"):
            self.check(self.scene)


class TextFaults(unittest.TestCase):
    def setUp(self):
        self.check = runpy.run_path(str(Path(__file__).with_name("visual-tests")))["text_faults"]

    def test_a_captured_screen_with_a_text_fault_fails(self):
        scene = {"text_faults": [{"surface": "notice", "text": "Åpnet", "fault": "missing"}]}
        found = self.check("notice", scene)
        self.assertEqual(len(found), 1)
        self.assertIn("notice", found[0])
        self.assertIn("Åpnet", found[0])
        self.assertIn("missing", found[0])

    def test_a_screen_without_faults_passes(self):
        self.assertEqual(self.check("bar", {"text_faults": []}), [])


class FaultToRedJob(unittest.TestCase):
    def setUp(self):
        namespace = runpy.run_path(str(Path(__file__).with_name("visual-tests")))
        self.capture, self.finish = namespace["capture_scene"], namespace["finish"]

    def captured(self, directory, scene):
        output = Path(directory)

        def drive(command, *rest):
            if command == "shot":
                Path(rest[0]).write_bytes(b"picture")
                return {}
            return scene

        faults, failures = [], []
        self.capture(drive, argparse.Namespace(update=False), output, failures, faults, "notice-hard", lambda _: True)
        return failures, faults

    def test_a_scene_with_a_fault_ends_in_a_failing_exit(self):
        fault = {"surface": "notice", "text": "Åpnet", "fault": "missing"}
        with tempfile.TemporaryDirectory() as directory:
            failures, faults = self.captured(directory, {"text_faults": [fault]})
        self.assertEqual(len(faults), 1)
        with self.assertRaises(SystemExit) as raised:
            self.finish(failures, faults)
        self.assertIn("Åpnet", str(raised.exception))

    def test_a_scene_without_faults_ends_cleanly(self):
        with tempfile.TemporaryDirectory() as directory:
            failures, faults = self.captured(directory, {"text_faults": []})
        self.finish(failures, faults)

    def test_a_picture_difference_alone_still_fails(self):
        with self.assertRaises(SystemExit):
            self.finish(["menu"], [])

import builtins
import contextlib
import ctypes
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import unittest
from unittest.mock import Mock, patch

import speech
import tinyasr


class TinyAsrTests(unittest.TestCase):
    def setUp(self):
        self.stack = contextlib.ExitStack()
        self.addCleanup(self.stack.close)
        self.root = Path(self.stack.enter_context(tempfile.TemporaryDirectory()))
        self.cache = self.root / "tehuti" / "tinyasr"
        self.log = self.root / "log"
        self.stack.enter_context(patch.dict(os.environ, XDG_CACHE_HOME=str(self.root),
                                            XDG_CONFIG_HOME=str(self.root), TEHUTI_LOG_FILE=str(self.log),
                                            TEHUTI_SPEECH_DEVICE="cpu", TEHUTI_SPEECH_ENGINE="tinyasr"))
        self.api = Mock()
        self.api.tinyasr_version.return_value = 10
        self.api.tinyasr_load_file.side_effect = self.load
        self.api.tinyasr_file_new.return_value = 3
        self.api.tinyasr_file_next.side_effect = [b'[{"text":"hello"}]', None]
        self.cdll = self.stack.enter_context(patch("ctypes.CDLL", return_value=self.api))
        self.stack.enter_context(patch("platform.machine", return_value="x86_64"))
        self.archives = {name: gzip.compress(name.encode()) for name in tinyasr.DIGESTS}
        self.stack.enter_context(patch.dict(tinyasr.DIGESTS, {
            name: hashlib.sha256(data).hexdigest() for name, data in self.archives.items()
        }))
        self.fetch = self.stack.enter_context(patch("urllib.request.urlopen", side_effect=self.download))
        self.nordic = threading.Event()

    def download(self, url, timeout):
        self.assertIn(tinyasr.REVISION, url)
        self.assertGreater(timeout, 0)
        return io.BytesIO(self.archives[Path(url).name])

    def load(self, model, vad, *_args):
        self.assertEqual(Path(os.fsdecode(vad)).read_bytes(), b"silero_vad.onnx.gz")
        data = Path(os.fsdecode(model)).read_bytes()
        if data == b"en-es-it-pt.tzf.gz":
            return 1
        self.assertEqual(data, b"nl-sv-no-da-is-af.tzf.gz")
        self.nordic.set()
        return 2

    def decoder(self):
        choice = speech.select_engine()
        self.assertIsInstance(choice.model, tinyasr.Model)
        return speech.Speech(choice.model, recorder=None, remotes=dict)

    def test_tinyasr_choice_never_loads_whisper(self):
        imports = []
        original = builtins.__import__

        def track(name, *args, **options):
            imports.append(name)
            return original(name, *args, **options)

        output = io.StringIO()
        stream = Mock()

        def end(_limit):
            self.assertTrue(self.nordic.wait(5))
            return ""

        stream.readline.side_effect = end
        with patch("builtins.__import__", track), contextlib.redirect_stdout(output), \
                patch("device.reexec_with_cuda_libraries"), patch("speech.select_recorder"):
            speech.main(stream)
        self.assertEqual(json.loads(output.getvalue()),
                         {"ready": True, "device": "cpu", "compute_type": "tinyasr_int4"})
        self.assertEqual(self.api.tinyasr_load_file.call_count, 2)
        self.assertNotIn("faster_whisper", imports)
        self.assertNotIn("ctranslate2", imports)

    def test_tinyasr_receives_vocabulary_and_prompt(self):
        decoder = self.decoder()
        decoder.set_vocabulary(["orchid", "daisy"])
        self.assertEqual(decoder.transcribe_audio(b"\x00\x40" * 200, "flowers"), "hello")
        self.api.tinyasr_file_set_context.assert_called_once_with(
            3, b"orchid, daisy", b"flowers", None, 0)
        self.api.tinyasr_file_free.assert_called_once_with(3)

    def test_empty_clip_is_retried_once_with_silence(self):
        decoder = self.decoder()
        clips = []

        def receive(_file, address, length):
            clips.append(list((ctypes.c_float * length).from_address(address)))

        self.api.tinyasr_file_push.side_effect = receive
        self.api.tinyasr_file_next.side_effect = [None, None]
        self.assertEqual(decoder.transcribe_audio(b"\x00\x40" * 48000), "")
        silence = [0.0] * 6400
        self.assertEqual(clips, [[0.5] * 48000, silence + [0.5] * 48000 + silence])
        self.assertEqual(self.api.tinyasr_file_free.call_count, 2)

    def check_fallback(self, reason):
        output = io.StringIO()
        whisper = Mock()
        libraries = {"faster_whisper": whisper, "ctranslate2": Mock(), "numpy": Mock()}
        whisper.WhisperModel.return_value.transcribe.return_value = ([], None)
        with patch.dict(sys.modules, libraries), contextlib.redirect_stdout(output):
            choice = speech.select_engine()
        self.assertIs(choice.model, whisper.WhisperModel.return_value)
        whisper.WhisperModel.assert_called_once()
        self.assertIn(reason, self.log.read_text())
        self.assertEqual(json.loads(output.getvalue()), {"warning": "engine unavailable"})
        self.api.tinyasr_load_file.assert_not_called()

    def test_bad_model_download_is_not_loaded(self):
        self.archives["en-es-it-pt.tzf.gz"] = gzip.compress(b"corrupt")
        self.check_fallback("SHA-256")
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_missing_library_falls_back_to_whisper(self):
        self.cdll.side_effect = OSError("libtinyasr.so missing")
        self.check_fallback("libtinyasr.so missing")
        self.fetch.assert_not_called()

    def test_unsupported_language_fails_and_logs_its_code(self):
        decoder = self.decoder()
        with self.assertRaisesRegex(ValueError, "fr"):
            decoder.transcribe_audio(b"\x00\x40" * 200, language="fr")
        self.assertIn("language fr", self.log.read_text())
        self.api.tinyasr_file_new.assert_not_called()

    def test_norwegian_uses_the_background_model(self):
        decoder = self.decoder()
        decoder.model.preload(self.fail)
        self.assertTrue(self.nordic.wait(5))
        self.assertEqual(decoder.transcribe_audio(b"\x00\x40" * 200, language="no"), "hello")
        self.assertEqual(self.api.tinyasr_file_new.call_args.args[:2], (2, b"no"))

    def test_a_damaged_cached_model_is_never_loaded(self):
        self.cache.mkdir(parents=True)
        (self.cache / "en-es-it-pt.tzf.gz").write_bytes(b"partial")
        self.check_fallback("SHA-256")
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_unsupported_cpu_falls_back_before_download(self):
        with patch("platform.machine", return_value="i686"):
            self.check_fallback("x86_64")
        self.fetch.assert_not_called()

    def test_background_download_failure_reports_the_running_whisper_device(self):
        self.archives["nl-sv-no-da-is-af.tzf.gz"] = b"partial"
        ready = threading.Event()
        output = io.StringIO()
        whisper = Mock()
        whisper.WhisperModel.return_value.transcribe.return_value = ([], None)
        libraries = {"faster_whisper": whisper, "ctranslate2": Mock(), "numpy": Mock()}
        stream = Mock()

        def end(_limit):
            self.assertTrue(ready.wait(5))
            return ""

        def respond(message):
            print(json.dumps(message), file=output)
            if message.get("compute_type") == "whisper_int8":
                ready.set()

        stream.readline.side_effect = end
        with patch.dict(sys.modules, libraries), patch("speech.reply", respond), \
                patch("device.reexec_with_cuda_libraries"), patch("speech.select_recorder"):
            speech.main(stream)
        self.assertEqual([json.loads(line) for line in output.getvalue().splitlines()], [
            {"ready": True, "device": "cpu", "compute_type": "tinyasr_int4"},
            {"warning": "engine unavailable"},
            {"ready": True, "device": "cpu", "compute_type": "whisper_int8", "cpu_forced": True},
        ])
        self.assertFalse((self.cache / "nl-sv-no-da-is-af.tzf.gz").exists())
        self.api.tinyasr_load_file.assert_called_once()

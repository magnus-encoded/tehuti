import builtins
import contextlib
import ctypes
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import queue
import sys
import tempfile
import threading
import unittest
from unittest.mock import ANY, Mock, patch

import remote_test_server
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
        self.nordic = queue.Queue()

    def download(self, url, timeout):
        self.assertIn(tinyasr.REVISION, url)
        self.assertGreater(timeout, 0)
        if Path(url).name == "nl-sv-no-da-is-af.tzf.gz":
            self.nordic.put(threading.current_thread())
        return io.BytesIO(self.archives[Path(url).name])

    def finish_nordic(self):
        worker = self.nordic.get(timeout=5)
        worker.join(timeout=5)
        self.assertFalse(worker.is_alive())

    def load(self, model, vad, *_args):
        self.assertEqual(Path(os.fsdecode(vad)).read_bytes(), b"silero_vad.onnx.gz")
        data = Path(os.fsdecode(model)).read_bytes()
        if data == b"en-es-it-pt.tzf.gz":
            return 1
        self.assertEqual(data, b"nl-sv-no-da-is-af.tzf.gz")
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
            self.finish_nordic()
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

    def test_tinyasr_cleans_vocabulary_without_a_token_limit(self):
        decoder = self.decoder()
        names = [f"flower {number}" for number in range(204)]
        decoder.set_vocabulary(["  white\t orchid ", "", "   ", "White Orchid", *names])
        self.assertEqual(decoder.transcribe_audio(b"\x00\x40" * 200), "hello")
        self.api.tinyasr_file_set_context.assert_called_once_with(
            3, ", ".join(["white orchid", *names]).encode(), b"", None, 0)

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
        decoder.model.preload()
        self.finish_nordic()
        self.assertEqual(decoder.transcribe_audio(b"\x00\x40" * 200, language="no"), "hello")
        self.assertEqual(self.api.tinyasr_file_new.call_args.args[:2], (2, b"no"))

    def test_contract_remote_server_can_decode_a_norwegian_preview_when_ready(self):
        path = str(self.root / "speech.sock")
        with remote_test_server.RemoteServer(path, language="no") as server:
            worker = threading.Thread(target=server.handle_request, daemon=True)
            worker.start()
            text = speech.remote_transcribe(path, b"\x00\x40" * 200, "hint", final=False)
            worker.join(timeout=2)
        self.assertEqual(text, "hello")
        self.assertEqual(self.api.tinyasr_file_new.call_args.args[:2], (2, b"no"))
        self.api.tinyasr_file_set_context.assert_called_once_with(3, b"", b"hint", None, 0)

    def test_a_damaged_cached_model_is_never_loaded(self):
        self.cache.mkdir(parents=True)
        (self.cache / "en-es-it-pt.tzf.gz").write_bytes(b"partial")
        self.check_fallback("SHA-256")
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_unsupported_cpu_falls_back_before_download(self):
        with patch("platform.machine", return_value="i686"):
            self.check_fallback("x86_64")
        self.fetch.assert_not_called()

    def test_failed_second_model_keeps_english_on_tinyasr(self):
        retry_started = threading.Event()
        release = threading.Event()
        replies = queue.Queue()
        archive = "nl-sv-no-da-is-af.tzf.gz"
        attempts = []

        def fetch(url, timeout):
            response = self.download(url, timeout)
            if Path(url).name == archive:
                attempts.append(url)
                if len(attempts) == 1:
                    return io.BytesIO(b"partial")
                retry_started.set()
                if not release.wait(10):
                    raise TimeoutError("retry was never released")
            return response

        def commands():
            self.finish_nordic()
            self.assertFalse((self.cache / archive).exists())
            self.assertIn("SHA-256", self.log.read_text())
            self.assertEqual(replies.get(timeout=5),
                             {"ready": True, "device": "cpu", "compute_type": "tinyasr_int4"})
            for session, language in enumerate(("en", "no", "sv"), start=1):
                yield json.dumps({"start": session, "language": language}) + "\n"
                yield json.dumps({"stop": session, "transcribe": True}) + "\n"
                result = replies.get(timeout=5)
                if language == "en":
                    self.assertEqual(result, {"session": 1, "text": "hello", "run": {
                        "engine": "tinyasr", "location": "local", "compute": "int4",
                        "decode_ms": ANY, "fallback": False,
                    }})
                    self.api.tinyasr_file_new.assert_called_once()
                    self.assertEqual(self.api.tinyasr_file_new.call_args.args[:2], (1, b"en"))
                    self.assertEqual(len(attempts), 1)
                else:
                    self.assertIn(f"for {language}", result["error"])
                    self.assertIn(f"for {language}", self.log.read_text())
                    self.assertTrue(retry_started.wait(5))
            release.set()
            self.finish_nordic()
            yield ""

        stream = Mock()
        stream.readline.side_effect = commands()
        self.fetch.side_effect = fetch
        captures = [Mock(stdout=io.BytesIO(b"\x00\x40" * 200), stderr=io.BytesIO()) for _ in range(3)]
        with patch.dict(os.environ, TEHUTI_SPEECH_SOURCE="test"), patch("speech.reply", replies.put), \
                patch("speech.remote_sockets", dict), patch.dict(sys.modules, faster_whisper=None), \
                patch("device.reexec_with_cuda_libraries"), patch("speech.select_recorder"), \
                patch("subprocess.Popen", side_effect=captures), contextlib.redirect_stderr(io.StringIO()):
            try:
                speech.main(stream)
            finally:
                release.set()
        self.assertEqual(len(attempts), 2)
        self.assertTrue(replies.empty())
        self.assertEqual(self.api.tinyasr_load_file.call_count, 2)

    def test_slow_english_download_falls_back_to_whisper(self):
        clock = Mock(return_value=0)

        class Trickle(io.BytesIO):
            def read(self, size):
                clock.return_value += 23
                return super().read(1)

        self.fetch.side_effect = lambda url, timeout: Trickle(self.archives[Path(url).name])
        with patch("time.monotonic", clock):
            self.check_fallback("90 seconds")
        self.assertEqual(list(self.cache.iterdir()), [])
        self.assertEqual(self.fetch.call_count, 1)

    def test_blocked_read_cannot_keep_the_partial_download(self):
        release = threading.Event()
        readers = queue.Queue()

        class Blocked(io.BytesIO):
            def read(self, size):
                readers.put(threading.current_thread())
                release.wait(5)
                return super().read(size)

        self.fetch.side_effect = lambda url, timeout: Blocked(self.archives[Path(url).name])
        with patch.object(tinyasr, "STARTUP_DOWNLOAD_SECONDS", 0.5):
            try:
                self.check_fallback("0.5 seconds")
                self.assertEqual(list(self.cache.iterdir()), [])
            finally:
                release.set()
                readers.get(timeout=5).join(timeout=5)
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_voice_detector_shares_the_english_download_deadline(self):
        clock = Mock(return_value=0)

        def fetch(url, timeout):
            clock.return_value += 46
            return self.download(url, timeout)

        self.fetch.side_effect = fetch
        with patch("time.monotonic", clock):
            self.check_fallback("90 seconds")
        self.assertEqual(list(self.cache.iterdir()), [self.cache / "en-es-it-pt.tzf.gz"])

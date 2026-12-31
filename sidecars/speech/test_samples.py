import array
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import wave

import remote_test_server
import speech


SAMPLES = Path(__file__).with_name("samples")


class SampleTests(unittest.TestCase):
    def test_samples_match_their_list(self):
        manifest = json.loads((SAMPLES / "samples.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["version"], 1)
        entries = manifest["samples"]
        self.assertTrue(entries)
        self.assertEqual(len(entries), len({entry["name"] for entry in entries}))
        self.assertCountEqual((entry["file"] for entry in entries),
                              (path.name for path in SAMPLES.glob("*.wav")))
        for entry in entries:
            with self.subTest(name=entry["name"]):
                self.assertTrue(entry["source"].strip())
                self.assertIn(entry["language"], ("en", "no"))
                with wave.open(str(SAMPLES / entry["file"])) as clip:
                    self.assertEqual(clip.getframerate(), 16000)
                    self.assertEqual(clip.getnchannels(), 1)
                    self.assertEqual(clip.getsampwidth(), 2)
                    self.assertGreater(clip.getnframes(), 0)
                    self.assertEqual(len(clip.readframes(clip.getnframes())), clip.getnframes() * 2)
                expected = entry["expect"]
                if not entry["text"]:
                    self.assertEqual(expected, {"kind": "nothing"})
                elif "-word-" in entry["name"] or "-sentence-" in entry["name"]:
                    self.assertEqual(expected, {"kind": "text", "max_word_errors": 0.35})
                else:
                    self.assertEqual(expected, {"kind": "runs", "phrase": entry["text"]})


class Commands:
    def __init__(self, commands):
        self.commands = iter(commands)

    def readline(self, limit):
        command = next(self.commands, None)
        return json.dumps(command) + "\n" if command else ""


class ContractModel:
    def __init__(self, text):
        self.text = text
        self.audio = []
        self.options = []
        self.elapsed = 0.0

    def transcribe(self, path, **options):
        with wave.open(path) as clip:
            self.audio.append(clip.readframes(clip.getnframes()))
        self.options.append(options)
        self.elapsed += 0.24
        return [SimpleNamespace(text=self.text, no_speech_prob=0, avg_logprob=0)], None


class SpeechContractTests(unittest.TestCase):
    def setUp(self):
        self.directory = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.dict(os.environ, {
            "XDG_CONFIG_HOME": str(self.directory),
            "TEHUTI_LOG_FILE": str(self.directory / "speech.log"),
            "TEHUTI_SPEECH_TAIL_MS": "default=0",
            "TEHUTI_SPEECH_RUN_DETAILS": "1",
        }))
        self.local = ContractModel("local words")
        self.remote = ContractModel("remote words")

    def server(self, mode, language="en", delay=0.4):
        path = self.directory / f"{mode}.sock"
        decoder = speech.Speech(self.remote, recorder=None, remotes=dict)
        server = self.enterContext(remote_test_server.RemoteServer(
            path, mode=mode, decoder=decoder, language=language, delay=delay))
        if mode != "refuse":
            thread = threading.Thread(target=server.serve_forever, args=(0.01,), daemon=True)
            thread.start()
            self.addCleanup(thread.join, 2)
            self.addCleanup(server.shutdown)
        return str(path)

    def exchange(self, client, commands):
        with contextlib.redirect_stdout(io.StringIO()) as output:
            speech.run(Commands(commands), client)
        ready, *messages = map(json.loads, output.getvalue().splitlines())
        self.assertEqual(ready, {"ready": True})
        return messages

    def take(self, client, session=1, **options):
        yield {"start": session, **options}
        deadline = time.monotonic() + 3
        while client.capture.poll() is None:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.005)
        yield {"stop": session, "transcribe": True}
        self.assertTrue(client.releasing.completed.wait(3))

    def test_sample_take_opens_no_microphone(self):
        def microphones():
            self.fail("sample enumerated microphones")

        for name, gain, recorder in (("en-word-yes-0", 1, None), ("room-07", 32, speech.PW_RECORD)):
            client = speech.Speech(self.local, sources=microphones, recorder=recorder)
            with self.subTest(name=name), patch("subprocess.Popen", wraps=subprocess.Popen) as launched:
                messages = self.exchange(client, self.take(client, sample=name))
                launched.assert_called_once()
                program, player, path = launched.call_args.args[0]
                self.assertEqual(program, sys.executable)
                self.assertEqual(Path(player).name, "play.py")
                self.assertEqual(Path(path), SAMPLES / f"{name}.wav")
                with wave.open(str(path)) as clip:
                    original = array.array("h", clip.readframes(clip.getnframes()))
                expected = array.array("h", (sample * gain for sample in original))
                self.assertEqual(messages[-1]["text"], "local words")
                self.assertEqual(self.local.audio[-1], expected.tobytes())

    def test_sample_plays_at_normal_speed(self):
        client = speech.Speech(self.local, recorder=None)
        elapsed = []

        def commands():
            started = time.monotonic()
            yield {"start": 2, "sample": "en-word-no-0"}
            while '"interim"' not in sys.stdout.getvalue():
                self.assertLess(time.monotonic() - started, 3)
                time.sleep(0.005)
            elapsed.append(time.monotonic() - started)
            yield {"stop": 2, "transcribe": True}
            self.assertTrue(client.releasing.completed.wait(3))

        preview, final = self.exchange(client, commands())
        self.assertGreaterEqual(elapsed[0], 0.95)
        self.assertLess(elapsed[0], 1.6)
        self.assertEqual(preview, {"session": 2, "interim": "local words"})
        self.assertEqual(final["text"], "local words")
        self.assertEqual([options["beam_size"] for options in self.local.options], [1, 5])

    def test_unknown_sample_is_refused(self):
        client = speech.Speech(self.local, recorder=speech.PW_RECORD)
        names = ("../samples/en-play", "/en-play", "en-play.wav", "missing", "", None, [])
        commands = ({"start": session, "sample": name} for session, name in enumerate(names))
        with patch("builtins.open") as opened, patch("io.open") as paths, \
                patch("subprocess.Popen") as launched:
            replies = self.exchange(client, commands)
        self.assertEqual(replies, [{"session": session, "error": "unknown sample"}
                                   for session in range(len(names))])
        opened.assert_not_called()
        paths.assert_not_called()
        launched.assert_not_called()

    def client(self, routes, compute_type="whisper_int8"):
        recorder = speech.Recorder("printf", lambda source: ["printf", "audio!"])
        return speech.Speech(self.local, sources=lambda: [None], recorder=recorder,
                             remotes=lambda: routes, compute_type=compute_type,
                             clock=lambda: self.local.elapsed + self.remote.elapsed)

    def test_reply_keeps_two_fields_until_run_details_are_asked_for(self):
        with patch.dict(os.environ):
            del os.environ["TEHUTI_SPEECH_RUN_DETAILS"]
            client = self.client({})
            reply, = self.exchange(client, self.take(client))
        self.assertEqual(reply, {"session": 1, "text": "local words"})

    def test_reply_names_engine_location_and_time(self):
        remote = self.server("real", language="no")
        for compute_type, routes, engine, location, compute in (
            ("whisper_int8_float16", {}, "whisper", "local", "int8_float16"),
            ("tinyasr_int4", {}, "tinyasr", "local", "int4"),
            ("whisper_int8", {"no": remote}, "remote", "remote", "unknown"),
        ):
            with self.subTest(engine=engine):
                client = self.client(routes, compute_type)
                reply, = self.exchange(client, self.take(client, language="no", prompt="hint"))
                self.assertEqual(reply, {"session": 1, "text": f"{location} words", "run": {
                    "engine": engine, "location": location, "compute": compute,
                    "decode_ms": 240, "fallback": False,
                }})
        self.assertEqual(self.remote.options[0]["initial_prompt"], "hint")
        self.assertEqual(self.remote.options[0]["language"], "no")

    def assert_fallback(self, reply):
        self.assertEqual(reply, {"session": 1, "text": "local words", "run": {
            "engine": "whisper", "location": "local", "compute": "int8",
            "decode_ms": 240, "fallback": True,
        }})

    def test_contract_remote_failure_reports_the_fallback(self):
        for mode in ("refuse", "busy", "cut-short", "oversized"):
            with self.subTest(mode=mode):
                client = self.client({"en": self.server(mode)})
                reply, = self.exchange(client, self.take(client))
                self.assert_fallback(reply)

    def test_remote_failures_explain_the_local_fallback(self):
        with patch.dict(os.environ, TEHUTI_PROGRAM_NOTICES="1"), \
                patch.object(speech, "REMOTE_FINAL_SECONDS", 0.15):
            for path, reason in [
                (str(self.directory / "missing.sock"), "not found"),
                (self.server("busy"), "failed: busy"),
                (self.server("cut-short"), "unreadable reply"),
                (self.server("late"), "timed out"),
            ]:
                with self.subTest(reason=reason):
                    client = self.client({"en": path})
                    warning, reply = self.exchange(client, self.take(client))
                    self.assertEqual(warning["warning"], "program failed")
                    self.assertIn("remote recogniser", warning["reason"])
                    self.assertIn(reason, warning["reason"])
                    self.assert_fallback(reply)

    def test_an_unreachable_remote_is_reported_once_until_it_answers(self):
        path = str(self.directory / "real.sock")
        client = self.client({"en": path})

        def warnings():
            return [message for message in self.exchange(client, self.take(client)) if "warning" in message]

        with patch.dict(os.environ, TEHUTI_PROGRAM_NOTICES="1"):
            self.assertEqual(len(warnings()), 1)
            self.assertEqual(warnings(), [])
            self.assertEqual(self.server("real"), path)
            self.assertEqual(warnings(), [])
            client.remotes = lambda: {"en": str(self.directory / "real.sock")}
            os.unlink(path)
            self.assertEqual(len(warnings()), 1)

    def test_contract_late_remote_reply_is_not_used(self):
        client = self.client({"en": self.server("late"), "no": self.server("real", "no")})

        def commands():
            yield from self.take(client)
            yield from self.take(client, session=2, language="no")
            time.sleep(0.5)

        with patch.object(speech, "REMOTE_FINAL_SECONDS", 0.15):
            first, second = self.exchange(client, commands())
        self.assertIn("remote transcription deadline", (self.directory / "speech.log").read_text())
        self.assert_fallback(first)
        self.assertEqual(second, {"session": 2, "text": "remote words", "run": {
            "engine": "remote", "location": "remote", "compute": "unknown",
            "decode_ms": 240, "fallback": False,
        }})
        self.assertEqual(len(self.local.audio), 1)

import array
import contextlib
import importlib.util
import io
import json
import os
import socket
import sys
from pathlib import Path
import tempfile
import time
import threading
import types
import unittest
from unittest.mock import patch
import wave

spec = importlib.util.spec_from_file_location("speech", Path(__file__).with_name("speech.py"))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class RecordingModel:
    def __init__(self):
        self.calls = []

    def transcribe(self, path, **options):
        self.calls.append(options)
        return iter([types.SimpleNamespace(text="hi", no_speech_prob=0, avg_logprob=0)]), None


class SpeechTests(unittest.TestCase):
    def test_an_interim_decodes_in_one_pass_without_temperature_fallback(self):
        model = RecordingModel()
        speech = module.Speech(model, remotes=dict)
        speech.transcribe_take(module.Take(1, "", "en"), b"\x00\x10" * 100, final=False)
        self.assertEqual(model.calls[0]["temperature"], 0)
        self.assertIs(model.calls[0]["condition_on_previous_text"], False)
        speech.transcribe_take(module.Take(1, "", "en"), b"\x00\x10" * 100, final=True)
        self.assertNotIn("temperature", model.calls[1])

    def test_slow_gpu_falls_back_and_reuses_cpu_without_late_results(self):
        release = threading.Event()
        finished = threading.Event()

        class SlowGPU:
            def transcribe(self, path, **options):
                def segments():
                    release.wait(5)
                    finished.set()
                    yield types.SimpleNamespace(text="late gpu", no_speech_prob=0, avg_logprob=0)
                return segments(), None

        class CPU(RecordingModel):
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    self_test.assertEqual(clip.readframes(clip.getnframes()), b"\x00\x40" * 32000)
                return super().transcribe(path, **options)

        self_test = self
        cpu = CPU()
        loads = []

        def load_cpu():
            loads.append(True)
            return cpu

        speech = module.Speech(SlowGPU(), remotes=dict, cpu_factory=load_cpu,
                               gpu_deadline=0.03)
        speech.hotwords = "vocabulary"
        try:
            for session in (1, 2):
                take, _ = self.final_take(speech, session=session)
                take.prompt, take.language = "context", "no"
                began = time.monotonic()
                replies, log = self.run_stop(speech, session=session)
                self.assertEqual(replies, [{"session": session, "text": "hi"}])
                self.assertIn("decode path cpu", log)
                self.assertLess(time.monotonic() - began, 1)
                self.assertEqual(take.decode_path, "cpu")
            self.assertEqual(loads, [True])
            self.assertEqual([c["hotwords"] for c in cpu.calls], ["vocabulary", "vocabulary"])
            self.assertEqual([c["language"] for c in cpu.calls], ["no", "no"])
            self.assertEqual([c["initial_prompt"] for c in cpu.calls], ["context", "context"])
        finally:
            release.set()
            self.assertTrue(finished.wait(1))
        self.assertEqual(take.decode_path, "cpu")

    def test_fast_gpu_does_not_load_cpu(self):
        def load_cpu():
            self.fail("fast GPU must not load CPU")

        speech = module.Speech(RecordingModel(), remotes=dict, cpu_factory=load_cpu)
        take = module.Take(1)
        self.assertEqual(speech.transcribe_take(take, b"\x00\x10" * 100, final=True), "hi")
        self.assertEqual(take.decode_path, "cuda")

    def test_gpu_can_win_after_cpu_has_started(self):
        cpu_started = threading.Event()
        release_cpu = threading.Event()
        cpu_finished = threading.Event()

        class GPU(RecordingModel):
            def transcribe(self, path, **options):
                self_test.assertTrue(cpu_started.wait(1))
                return super().transcribe(path, **options)

        class CPU(RecordingModel):
            def transcribe(self, path, **options):
                cpu_started.set()
                release_cpu.wait(2)
                cpu_finished.set()
                return super().transcribe(path, **options)

        self_test = self
        speech = module.Speech(GPU(), remotes=dict, cpu_factory=CPU, gpu_deadline=0.03)
        take, _ = self.final_take(speech)
        try:
            replies, log = self.run_stop(speech)
            self.assertEqual(replies, [{"session": 4, "text": "hi"}])
            self.assertIn("decode path cuda", log)
        finally:
            release_cpu.set()
            self.assertTrue(cpu_finished.wait(1))
        self.assertEqual(take.decode_path, "cuda")

    def test_warming_runs_the_decodes_a_take_uses_before_ready(self):
        model = RecordingModel()
        module.Speech(model, remotes=dict).warm()
        self.assertTrue(any(c["vad_filter"] for c in model.calls))
        for beam in (1, 5):
            self.assertTrue(any(c["beam_size"] == beam and c["language"] == "en"
                                and c.get("no_speech_threshold") is None
                                and not c["vad_filter"] for c in model.calls), beam)

    def test_a_failing_warm_up_does_not_stop_startup(self):
        class Broken:
            def transcribe(self, *args, **kwargs):
                raise RuntimeError("no kernel for this device")
        with contextlib.redirect_stderr(io.StringIO()):
            module.Speech(Broken(), remotes=dict).warm()

    def test_a_pinned_verb_redecodes_the_same_audio_in_its_locale(self):
        class Model:
            def __init__(self):
                self.calls = []

            def transcribe(self, path, **options):
                with wave.open(path) as recording:
                    audio = recording.readframes(recording.getnframes())
                self.calls.append((audio, options))
                text = "Invoce, snakk med say" if options["language"] == "no" else "Invoke, chat with say"
                return iter([types.SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)]), None

        model = Model()
        speech = module.Speech(model, remotes=dict)
        take = module.Take(1, "", "no")
        take.verbs = [{"word": "invoke", "locale": "en", "hints": ["chat", "channel"]}]
        audio = b"\x00\x40" * 100
        self.assertEqual(speech.transcribe_take(take, audio, final=True), "invoke chat with say")
        self.assertEqual([call[0] for call in model.calls], [audio, audio])
        self.assertEqual([call[1]["language"] for call in model.calls], ["no", "en"])
        self.assertIn("chat", model.calls[1][1]["initial_prompt"])
        self.assertIn("channel", model.calls[1][1]["hotwords"])

    def test_sound_matching_obeys_first_word_priority_and_word_boundaries(self):
        verbs = ["ada", {"word": "invoke", "locale": "en"}, {"word": "literal", "locale": "en"}]
        self.assertEqual(module.match_verb("Invoce, usage report", verbs), (verbs[1], "usage report"))
        self.assertEqual(module.match_verb("Literel says hi", verbs), (verbs[2], "says hi"))
        for text in ("invoke", "invoke   ", "please invoke chat", "Invoked functions return",
                     "Literally nothing changed", "Adam was here"):
            self.assertIsNone(module.match_verb(text, verbs), text)
        self.assertEqual(module.match_verb("Ada hello", ["ada", {"word": "ada", "locale": "en"}]),
                         ("ada", "hello"))

    def test_only_a_matching_pinned_final_gets_one_extra_decode(self):
        class Model:
            def __init__(self, texts):
                self.texts = iter(texts)
                self.languages = []

            def transcribe(self, path, **options):
                self.languages.append(options["language"])
                text = next(self.texts)
                return iter([types.SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)]), None

        pinned = {"word": "invoke", "locale": "en", "hints": ["chat"]}
        cases = [
            (["Invoce snakk", "Something else"], [pinned], True, "Invoce snakk", ["no", "en"]),
            (["Invoce snakk", ""], [pinned], True, "Invoce snakk", ["no", "en"]),
            (["Invoce snakk"], ["invoke"], True, "Invoce snakk", ["no"]),
            (["please invoke chat"], [pinned], True, "please invoke chat", ["no"]),
            (["Invoce snakk"], [pinned], False, "Invoce snakk", ["no"]),
            (["Invoce snakk"], ["invoke", pinned], True, "Invoce snakk", ["no"]),
        ]
        for texts, verbs, final, expected, languages in cases:
            with self.subTest(texts=texts, verbs=verbs, final=final):
                model = Model(texts)
                speech = module.Speech(model, remotes=dict)
                take = module.Take(1, "", "no", verbs=verbs)
                self.assertEqual(speech.transcribe_take(take, b"\x00\x10" * 100, final=final), expected)
                self.assertEqual(model.languages, languages)

    def test_pinned_decode_is_logged_on_the_session_line(self):
        class Model:
            def transcribe(self, path, **options):
                text = "Orion snakk" if options["language"] == "no" else "Orion chat"
                return iter([types.SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)]), None

        speech = module.Speech(Model(), remotes=dict)
        take, _ = self.final_take(speech)
        take.language = "no"
        take.verbs = [{"word": "orion", "locale": "en", "hints": ["chat"]}]
        replies, log = self.run_stop(speech)
        self.assertEqual(replies, [{"session": 4, "text": "orion chat"}])
        self.assertRegex(log, r"session 4: language no, backend local, .*verb locale en, "
                              r"verb backend local, stop to reply")

    def test_a_remote_pinned_final_uses_local_model_and_logs_both_backends(self):
        class Model:
            def __init__(self):
                self.languages = []

            def transcribe(self, path, **options):
                self.languages.append(options["language"])
                segment = types.SimpleNamespace(text="Orion chat", no_speech_prob=0, avg_logprob=0)
                return iter([segment]), None

        model = Model()
        speech = module.Speech(model, remotes=dict)
        take, _ = self.final_take(speech)
        take.language = "no"
        take.verbs = [{"word": "orion", "locale": "en"}]
        with tempfile.TemporaryDirectory() as directory:
            take.remote = self.serve(directory, b'{"text":"Orion snakk"}\n')
            replies, log = self.run_stop(speech)
        self.assertEqual(replies, [{"session": 4, "text": "orion chat"}])
        self.assertEqual(model.languages, ["en"])
        self.assertIn("backend remote", log)
        self.assertIn("verb locale en, verb backend local", log)

    def test_sound_matching_threshold_accents_and_registration_order(self):
        self.assertEqual(module.match_verb("Líterel payload", ["literal"]), ("literal", "payload"))
        self.assertIsNone(module.match_verb("Litterxx payload", ["literal"]))
        self.assertEqual(module.match_verb("abcdefghijklmnopqxyz payload",
                                          ["abcdefghijklmnopqrst"]),
                         ("abcdefghijklmnopqrst", "payload"))
        self.assertIsNone(module.match_verb("abcdefghijklmnopwxyz payload",
                                            ["abcdefghijklmnopqrst"]))
        self.assertEqual(module.match_verb("Invoce payload", ["invoke", "invoce"]),
                         ("invoke", "payload"))

    def test_start_snapshots_validated_verb_definitions(self):
        class Capture:
            def __init__(self):
                self.verbs = None

            def start(self, session, prompt, language, verbs=()):
                self.verbs = verbs

            def close(self):
                pass

        verbs = ["ada", {"word": "invoke", "locale": "en", "hints": ["chat"]}]
        capture = Capture()
        with contextlib.redirect_stdout(io.StringIO()):
            module.run(io.StringIO(json.dumps({"start": 1, "language": "no", "verbs": verbs}) + "\n"), capture)
        self.assertEqual(capture.verbs, verbs)
        for invalid in ([{"word": "invoke", "locale": "xx"}],
                        [{"word": "invoke", "locale": "en-US"}],
                        [{"word": "invoke", "locale": "en", "hints": ["x"] * 17}],
                        [7], [{"word": "two words", "locale": "en"}]):
            with self.assertRaises(ValueError), contextlib.redirect_stdout(io.StringIO()):
                module.run(io.StringIO(json.dumps({"start": 2, "verbs": invalid}) + "\n"), capture)

    def test_start_prompt_is_optional_and_bounded(self):
        class Capture:
            def __init__(self):
                self.calls = []

            def start(self, session, prompt="", language="en"):
                self.calls.append((session, prompt))

            def close(self):
                pass

        capture = Capture()
        commands = [{"start": 1}, {"start": 2, "prompt": "Tehuti " * 101}]
        with contextlib.redirect_stdout(io.StringIO()):
            module.run(io.StringIO("".join(json.dumps(c) + "\n" for c in commands)), capture)
        self.assertEqual(capture.calls, [(1, ""), (2, " ".join(["Tehuti"] * 100))])

    def second_attempt(self, heard):
        calls = []

        class Model:
            def transcribe(self, path, **options):
                calls.append(options)
                text = "" if options["vad_filter"] else heard
                return iter([types.SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)]), None

        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
            text = module.Speech(Model()).transcribe_audio(
                b"\x00\x10" * 24000, "chat with yell", hotwords="Tehuti")
        return text, calls

    def test_second_attempt_gets_no_hints(self):
        _, (first, second) = self.second_attempt("")
        self.assertEqual((first["initial_prompt"], first["hotwords"]), ("chat with yell", "Tehuti"))
        self.assertFalse({"initial_prompt", "hotwords"} & set(second))

    def test_quiet_command_on_the_second_attempt_is_kept(self):
        text, calls = self.second_attempt("chat with yell")
        self.assertEqual(text, "chat with yell")
        self.assertEqual(len(calls), 2)

    def test_start_language_is_passed_validated_and_defaults_to_english(self):
        class Capture:
            def __init__(self):
                self.calls = []

            def start(self, session, prompt="", language="en"):
                self.calls.append((session, language))

            def close(self):
                pass

        capture = Capture()
        commands = [{"start": 1}, {"start": 2, "language": "no"},
                    {"start": 3, "prompt": "x", "language": "no"}]
        with contextlib.redirect_stdout(io.StringIO()):
            module.run(io.StringIO("".join(json.dumps(c) + "\n" for c in commands)), capture)
        self.assertEqual(capture.calls, [(1, "en"), (2, "no"), (3, "no")])
        for bad in ({"start": 4, "language": "NO"}, {"start": 4, "language": 7},
                    {"start": 4, "language": "../x"}):
            with self.assertRaises(ValueError), contextlib.redirect_stdout(io.StringIO()):
                module.run(io.StringIO(json.dumps(bad) + "\n"), capture)

    def test_the_session_language_reaches_the_model_for_interims_and_the_final(self):
        class Model:
            def __init__(self):
                self.languages = []

            def transcribe(self, path, **options):
                self.languages.append(options["language"])
                return iter([]), None

        model = Model()
        speech = module.Speech(model, remotes=dict)
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
            speech.transcribe_audio(b"\x00\x10" * 24000, language="no", retry=False, beam_size=1)
            speech.transcribe_audio(b"\x00\x10" * 24000, language="no", retry=False)
            speech.transcribe_audio(b"\x00\x10" * 24000, retry=False)
        self.assertEqual(model.languages, ["no", "no", "en"])

    def serve(self, directory, reply, count=1, received=None, trickle=False):
        path = os.path.join(directory, "remote.sock")
        listener = socket.socket(socket.AF_UNIX)
        listener.bind(path)
        listener.listen(4)
        self.addCleanup(listener.close)

        def one():
            connection, _ = listener.accept()
            with connection:
                data = bytearray()
                while True:
                    chunk = connection.recv(65536)
                    if not chunk:
                        break
                    data.extend(chunk)
                if received is not None:
                    received.append(bytes(data))
                if trickle:
                    try:
                        for _ in range(100):
                            connection.sendall(b" ")
                            time.sleep(0.05)
                    except OSError:
                        pass
                    return
                connection.sendall(reply)

        def run_all():
            for _ in range(count):
                one()

        threading.Thread(target=run_all, daemon=True).start()
        return path

    def take(self, speech, language="no"):
        return module.Take(1, "chat", language, speech.remotes().get(language))

    def test_a_remote_language_goes_to_the_socket_and_leaves_the_model_idle(self):
        received = []

        class Model:
            def transcribe(self, *args, **options):
                raise AssertionError("the local model must stay idle")

        with tempfile.TemporaryDirectory() as directory:
            path = self.serve(directory, b'{"text": "hei"}\n', 2, received)
            speech = module.Speech(Model(), remotes=lambda: {"no": path})
            audio = b"\x00\x10" * 100
            take = self.take(speech)
            self.assertEqual(speech.transcribe_take(take, audio, final=True), "hei")
            self.assertEqual(speech.transcribe_take(take, audio, final=False), "hei")
        self.assertEqual(received, [b"Gchat\0" + audio, b"Jchat\0" + audio])

    def test_a_trickling_server_hits_the_total_deadline(self):
        with tempfile.TemporaryDirectory() as directory:
            path = self.serve(directory, b"", 1, trickle=True)
            with patch.object(module, "REMOTE_INTERIM_SECONDS", 0.5):
                started = time.monotonic()
                with self.assertRaises(TimeoutError):
                    module.remote_transcribe(path, b"\x00\x10" * 10, "", final=False)
                self.assertLess(time.monotonic() - started, 3)

    def test_a_dead_socket_falls_back_to_the_local_final_with_the_takes_language(self):
        class Model:
            def __init__(self):
                self.languages = []

            def transcribe(self, path, **options):
                self.languages.append(options["language"])
                return iter([]), None

        model = Model()
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
            speech = module.Speech(model, remotes=lambda: {"no": directory + "/dead.sock"})
            take = self.take(speech)
            self.assertEqual(speech.transcribe_take(take, b"\x00\x10" * 24000, final=True), "")
            self.assertTrue(model.languages and set(model.languages) == {"no"})
            seen = len(model.languages)
            self.assertEqual(speech.transcribe_take(take, b"\x00\x10" * 24000, final=False), "")
            self.assertEqual(len(model.languages), seen, "an interim does not fall back")

    def test_a_busy_reply_falls_back_for_the_final(self):
        class Model:
            calls = 0

            def transcribe(self, path, **options):
                Model.calls += 1
                return iter([]), None

        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
            path = self.serve(directory, b'{"busy": true}\n')
            speech = module.Speech(Model(), remotes=lambda: {"no": path})
            speech.transcribe_take(self.take(speech), b"\x00\x10" * 24000, final=True)
        self.assertGreaterEqual(Model.calls, 1)

    def test_an_oversized_reply_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            path = self.serve(directory, b" " * (module.MAX_REMOTE_REPLY + 5000))
            with self.assertRaises(ValueError):
                module.remote_transcribe(path, b"\x00\x10" * 10, "", final=True)

    def test_local_location_skips_the_remote_route(self):
        received = []

        class Model:
            def __init__(self):
                self.languages = []

            def transcribe(self, path, **options):
                self.languages.append(options["language"])
                return iter([]), None

        model = Model()
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"XDG_CONFIG_HOME": directory, "TEHUTI_LOG_FILE": directory + "/log"}):
            path = self.serve(directory, b'{"text": "hei"}\n', 3, received)
            settings = os.path.join(directory, "tehuti")
            os.mkdir(settings)
            with open(os.path.join(settings, "speech.toml"), "w") as saved:
                saved.write(f'[remote]\nno = "{path}"\n')
            speech = module.Speech(model, sources=lambda: [])
            for location, heard in ((None, "hei"), ("local\n", ""), ("remote\n", "hei"), ("elsewhere\n", "hei")):
                if location:
                    with open(os.path.join(settings, "speech-location"), "w") as saved:
                        saved.write(location)
                speech.capture = None
                speech.start(1, "", "no")
                with self.subTest(location=location):
                    self.assertEqual(
                        speech.transcribe_take(speech.capture, b"\x00\x10" * 24000, final=True), heard)
        self.assertEqual(len(received), 3, "the local choice opens no socket")
        self.assertEqual(set(model.languages), {"no"})

    def test_speech_toml_maps_languages_to_absolute_sockets_and_skips_bad_entries(self):
        with tempfile.TemporaryDirectory() as directory:
            os.mkdir(os.path.join(directory, "tehuti"))
            with open(os.path.join(directory, "tehuti", "speech.toml"), "w") as saved:
                saved.write('[remote]\nno = "$XDG_RUNTIME_DIR/t.sock"\nbad = 3\nNo = "/a"\n'
                            'rel = "relative.sock"\nunset = "$NOPE_UNSET/x.sock"\n')
            with patch.dict(os.environ, {"XDG_CONFIG_HOME": directory, "XDG_RUNTIME_DIR": "/run/x",
                                         "TEHUTI_LOG_FILE": directory + "/log"}):
                self.assertEqual(module.remote_sockets(), {"no": "/run/x/t.sock"})
            with patch.dict(os.environ, {"XDG_CONFIG_HOME": directory + "/none"}):
                self.assertEqual(module.remote_sockets(), {})

    def test_ready_reply_names_the_chosen_device_and_compute_type(self):
        class Speech:
            def close(self):
                pass

        with contextlib.redirect_stdout(io.StringIO()) as output:
            module.run(io.StringIO(""), Speech(), ("cuda", "int8"))
        self.assertEqual(json.loads(output.getvalue()),
                         {"ready": True, "device": "cuda", "compute_type": "int8"})

    def test_transport_logs_unknown_messages_and_continues_capture(self):
        class Speech:
            def __init__(self):
                self.sessions = []
                self.closed = False

            def start(self, session, prompt="", language="en"):
                self.sessions.append((session, None))

            def stop(self, session, transcribe):
                self.sessions[-1] = (session, transcribe)

            def close(self):
                self.closed = True

        speech = Speech()
        commands = ('{"future_command":true}\n{"start":7}\n'
                    '{"another_command":{"option":1}}\n'
                    '{"stop":7,"transcribe":true}\n')
        with tempfile.TemporaryDirectory() as directory:
            log_path = Path(directory) / "speech.log"
            with patch.dict(os.environ, {"TEHUTI_LOG_FILE": str(log_path)}), \
                    contextlib.redirect_stdout(io.StringIO()) as output:
                module.run(io.StringIO(commands), speech)
            self.assertEqual(log_path.read_text().splitlines(), [
                "INFO speech: unknown speech command ignored",
                "INFO speech: unknown speech command ignored",
            ])
        self.assertEqual(speech.sessions, [(7, True)])
        self.assertTrue(speech.closed)
        self.assertEqual(json.loads(output.getvalue()), {"ready": True})

    def test_vocabulary_primes_both_vad_attempts_with_a_short_hotword_list(self):
        class Model:
            hf_tokenizer = types.SimpleNamespace(encode=lambda text, **_: types.SimpleNamespace(ids=list(text.encode("utf-8"))))

            def __init__(self):
                self.calls = []

            def transcribe(self, path, **options):
                self.calls.append(options)
                return iter([]), None

        model = Model()
        speech = module.Speech(model)
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
            speech.set_vocabulary(["type", "Orchid", "Orchid", "Open browser", "invoke", "x" * 500, "y" * 48, "Atlas"])
            speech.transcribe_audio(b"\x00\x10" * 160)
            for options in model.calls:
                self.assertEqual(options["hotwords"], "Orchid, Open browser, Atlas")
                self.assertNotIn("initial_prompt", options)
            model.calls.clear()
            speech.set_vocabulary([])
            speech.transcribe_audio(b"\x00\x10" * 160)
            self.assertNotIn("hotwords", model.calls[0])

    def test_bare_type_hotword_does_not_replace_open_app(self):
        class Model(RecordingModel):
            hf_tokenizer = types.SimpleNamespace(encode=lambda text, **_: types.SimpleNamespace(ids=list(text.encode())))

            def transcribe(self, path, **options):
                self.calls.append(options)
                words = options.get("hotwords", "").casefold().split(", ")
                heard = "Type Orchid." if "type" in words else "Open Orchid."
                return iter([types.SimpleNamespace(text=heard, no_speech_prob=0, avg_logprob=0)]), None

        model = Model()
        speech = module.Speech(model)
        speech.set_vocabulary(["type", "Orchid", "Open Orchid", "TYPE", "invoke"])
        self.assertEqual(speech.transcribe_audio(b"\x00\x10" * 160), "Open Orchid.")
        self.assertEqual(model.calls[0]["hotwords"], "Orchid, Open Orchid")

    def test_transport_refreshes_vocabulary_and_rejects_invalid_words(self):
        class Speech:
            def __init__(self):
                self.words = None

            def set_vocabulary(self, words):
                self.words = words

            def close(self):
                pass

        speech = Speech()
        with contextlib.redirect_stdout(io.StringIO()):
            module.run(io.StringIO('{"vocabulary":["Orchid"]}\n{"vocabulary":[]}\n'), speech)
            self.assertEqual(speech.words, [])
            for value in [None, "word", [1], ["bad\0word"]]:
                with self.subTest(value=value), self.assertRaises(ValueError):
                    module.run(io.StringIO(json.dumps({"vocabulary": value}) + "\n"), speech)

    def test_tail_map_validates_entries_and_warns_with_fallback(self):
        for invalid in ["-1", "1.5", "nan", "inf", "60001", "9" * 5000, ""]:
            with self.subTest(invalid=invalid), contextlib.redirect_stderr(io.StringIO()) as warning:
                self.assertEqual(module.speech_tails("remote=" + invalid + ",default=75"),
                                 {"default": 75})
                self.assertIn("WARNING", warning.getvalue())
        with contextlib.redirect_stderr(io.StringIO()) as warning:
            self.assertEqual(module.speech_tails("broken,default=-1,=12"), {"default": 150})
            self.assertEqual(warning.getvalue().count("WARNING"), 3)
        self.assertEqual(module.speech_tails("remote=1200,default=150,instant=0"),
                         {"remote": 1200, "default": 150, "instant": 0})
        self.assertEqual(module.speech_tails(None), {"default": 150})

    def test_sources_stop_at_their_own_tails_and_late_remote_audio_can_win(self):
        self.run_tail_capture("finish")

    def test_press_during_source_tail_discards_old_capture(self):
        self.run_tail_capture("restart")

    def test_cancellation_during_source_tail_discards_capture(self):
        self.run_tail_capture("cancel")

    def run_tail_capture(self, action):
        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    self.samples = clip.readframes(clip.getnframes())
                return iter([types.SimpleNamespace(text="late words", no_speech_prob=0,
                                                   avg_logprob=0)]), None

        with tempfile.TemporaryDirectory() as directory:
            recorder = Path(directory) / "pw-record"
            recorder.write_text("""#!/usr/bin/env python3
import sys,time,signal,pathlib
if '--help' in sys.argv:
 print('  --raw  Record raw audio')
 sys.exit(0)
signal.signal(signal.SIGINT,lambda *_:sys.exit(0))
source=sys.argv[2]
pathlib.Path(source+'.ready').touch()
if source == 'broken': sys.exit(1)
sys.stdout.buffer.write(b'\\x00\\x01'*10)
sys.stdout.buffer.flush()
while not pathlib.Path('released').exists(): time.sleep(0.005)
time.sleep(0.7)
sys.stdout.buffer.write(b'\\x00\\x40'*10)
sys.stdout.buffer.flush()
time.sleep(60)
""")
            recorder.chmod(0o700)
            model = Model()
            output = io.StringIO()
            with patch.dict(os.environ, {"PATH": directory + os.pathsep + os.environ["PATH"],
                                        "TEHUTI_SPEECH_TAIL_MS": "remote=1200,broken=60000,default=150",
                                        "TEHUTI_LOG_FILE": directory + "/log"}), \
                    contextlib.chdir(directory), contextlib.redirect_stdout(output):
                speech = module.Speech(model, sources=lambda: ["local", "remote", "broken"])
                try:
                    speech.start(42)
                    take = speech.capture
                    deadline = time.monotonic() + 3
                    while not all(Path(name + ".ready").exists() for name in ["local", "remote", "broken"]):
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.005)
                    speech.stop(42, True)
                    Path("released").touch()
                    time.sleep(0.4)
                    self.assertIsNotNone(take.recordings[0].process.poll())
                    self.assertIsNone(take.recordings[1].process.poll())
                    self.assertEqual(output.getvalue(), "")
                    if action != "finish":
                        if action == "restart":
                            speech.start(43)
                        else:
                            speech.stop(42, False)
                        self.assertIsNotNone(take.recordings[1].process.poll())
                        self.assertEqual(output.getvalue(), "")
                        if action == "restart":
                            self.assertIsNone(speech.capture.poll())
                    else:
                        time.sleep(0.5)
                        self.assertIsNone(take.recordings[1].process.poll())
                        while not output.getvalue() and time.monotonic() < deadline:
                            time.sleep(0.01)
                        self.assertEqual(json.loads(output.getvalue()),
                                         {"session": 42, "text": "late words"})
                        self.assertEqual(model.samples, b"\x00\x01" * 10 + b"\x00\x40" * 10)
                finally:
                    speech.close()

    def test_empty_interim_never_retries_even_with_long_loud_audio(self):
        class Model:
            def __init__(self):
                self.calls = []

            def transcribe(self, path, **options):
                self.calls.append(options)
                text = "" if options["vad_filter"] else "unwanted retry"
                return iter([types.SimpleNamespace(
                    text=text, no_speech_prob=0, avg_logprob=0,
                )]), None

        model = Model()
        speech = module.Speech(model)
        take = module.Take(7)
        speech.capture = take
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            speech.interim(7, b"\x00\x10" * 32000, take)
            self.assertTrue(speech.interims.acquire(timeout=3))
            speech.interims.release()
        self.assertEqual(output.getvalue(), "")
        self.assertEqual(len(model.calls), 1)

    def test_quiet_or_short_final_clip_skips_retry(self):
        class Model:
            def __init__(self):
                self.calls = []

            def transcribe(self, path, **options):
                self.calls.append(options)
                return iter([]), None

        for sample, frames in [(b"\x00\x01", 24000),
                               (b"\x00\xff", 24000),
                               (b"\x00\x10", 23999)]:
            with self.subTest(sample=sample, frames=frames), \
                    tempfile.TemporaryDirectory() as directory, patch.dict(
                        os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
                model = Model()
                self.assertEqual(module.Speech(model).transcribe_audio(sample * frames), "")
                self.assertEqual(len(model.calls), 1)

    def test_empty_vad_transcript_retries_once_without_vad(self):
        for retry_text in ["confirm", ""]:
            with self.subTest(retry_text=retry_text), tempfile.TemporaryDirectory() as directory:
                class Model:
                    def __init__(self):
                        self.calls = []

                    def transcribe(self, path, **options):
                        self.calls.append(options)
                        text = "" if len(self.calls) == 1 else retry_text
                        return iter([types.SimpleNamespace(
                            text=text, no_speech_prob=0, avg_logprob=0,
                        )]), None

                model = Model()
                log_path = Path(directory) / "speech.log"
                with patch.dict(os.environ, {"TEHUTI_LOG_FILE": str(log_path)}):
                    with contextlib.redirect_stderr(io.StringIO()):
                        text = module.Speech(model).transcribe_audio(b"\x00\x10" * 24000)
                self.assertEqual(text, retry_text)
                self.assertEqual(model.calls, [
                    {"beam_size": 5, "language": "en", "vad_filter": True,
                     "vad_parameters": {"threshold": 0.3, "min_speech_duration_ms": 80,
                                        "speech_pad_ms": 300}},
                    {"beam_size": 5, "language": "en", "vad_filter": False,
                     "temperature": 0, "condition_on_previous_text": False},
                ])
                self.assertEqual(log_path.read_text().splitlines(), [
                    "INFO speech: VAD returned empty text for clip (48000 bytes)",
                    "INFO speech: retrying clip without VAD",
                ])

    def test_nonempty_vad_transcript_does_not_retry(self):
        class Model:
            def __init__(self):
                self.calls = []

            def transcribe(self, path, **options):
                self.calls.append(options)
                return iter([types.SimpleNamespace(
                    text="confirm", no_speech_prob=0, avg_logprob=0,
                )]), None

        model = Model()
        with tempfile.TemporaryDirectory() as directory:
            log_path = Path(directory) / "speech.log"
            with patch.dict(os.environ, {"TEHUTI_LOG_FILE": str(log_path)}):
                self.assertEqual(module.Speech(model).transcribe_audio(b"\x00\x10" * 16000),
                                 "confirm")
            self.assertFalse(log_path.exists())
        self.assertEqual(len(model.calls), 1)
        self.assertTrue(model.calls[0]["vad_filter"])

    def test_recording_finishes_on_release_and_transcribes_complete_audio(self):
        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    self.format = (clip.getframerate(), clip.getnchannels(), clip.getsampwidth())
                    self.samples = clip.readframes(clip.getnframes())
                self.options = options
                return iter([types.SimpleNamespace(text=" confirm ", no_speech_prob=0.0, avg_logprob=0.0)]), None

        with tempfile.TemporaryDirectory() as directory:
            recorder = Path(directory) / "pw-record"
            recorder.write_text("#!/usr/bin/env python3\nimport sys,time,signal\nif '--help' in sys.argv: print('--raw'); sys.exit(0)\nsignal.signal(signal.SIGINT,lambda *_:sys.exit(0))\nsys.stdout.buffer.write(b'\\x00\\x40'*320)\nsys.stdout.buffer.flush()\ntime.sleep(60)\n")
            recorder.chmod(0o700)
            previous_path = os.environ["PATH"]
            os.environ["PATH"] = directory + os.pathsep + previous_path
            model = Model()
            speech = module.Speech(model, sources=lambda: [None])
            output = io.StringIO()
            try:
                with contextlib.redirect_stdout(output):
                    speech.start(7)
                    time.sleep(0.1)
                    self.assertIsNone(speech.capture.poll(), "capture remains running while held")
                    speech.stop(7, True)
                    deadline = time.monotonic() + 3
                    while not output.getvalue() and time.monotonic() < deadline:
                        time.sleep(0.01)
                self.assertEqual(json.loads(output.getvalue()), {"session": 7, "text": "confirm"})
                self.assertEqual(model.format, (16000, 1, 2))
                self.assertEqual(model.samples, b"\x00\x40" * 320)
                self.assertEqual(model.options, {
                    "beam_size": 5, "language": "en", "vad_filter": True,
                    "vad_parameters": {"threshold": 0.3, "min_speech_duration_ms": 80,
                                       "speech_pad_ms": 300},
                })
            finally:
                speech.close()
                os.environ["PATH"] = previous_path

    def test_live_preview_emits_text_while_record_is_held(self):
        class Model:
            def transcribe(self, path, **options):
                return iter([types.SimpleNamespace(text="Live Words", no_speech_prob=0, avg_logprob=0)]), None

        with tempfile.TemporaryDirectory() as directory:
            recorder = Path(directory) / "pw-record"
            recorder.write_text("#!/usr/bin/env python3\nimport sys,time,signal\nif '--help' in sys.argv: print('--raw'); sys.exit(0)\nsignal.signal(signal.SIGINT,lambda *_:sys.exit(0))\nsys.stdout.buffer.write(b'\\x00\\x10'*16000)\nsys.stdout.buffer.flush()\ntime.sleep(60)\n")
            recorder.chmod(0o700)
            previous_path = os.environ["PATH"]
            os.environ["PATH"] = directory + os.pathsep + previous_path
            speech = module.Speech(Model(), sources=lambda: [None])
            output = io.StringIO()
            try:
                with contextlib.redirect_stdout(output):
                    speech.start(9)
                    deadline = time.monotonic() + 3
                    while not output.getvalue() and time.monotonic() < deadline:
                        time.sleep(0.01)
                    self.assertEqual(json.loads(output.getvalue()), {"session": 9, "interim": "Live Words"})
                    self.assertIsNone(speech.capture.poll(), "preview leaves capture running")
                    speech.stop(9, True)
                    while len(output.getvalue().splitlines()) < 2 and time.monotonic() < deadline:
                        time.sleep(0.01)
                self.assertEqual(json.loads(output.getvalue().splitlines()[-1]), {"session": 9, "text": "Live Words"})
            finally:
                speech.close()
                os.environ["PATH"] = previous_path

    def test_cancelled_inflight_preview_is_dropped_and_preview_work_is_bounded(self):
        started, finish = threading.Event(), threading.Event()

        class Model:
            def transcribe(self, path, **options):
                started.set()
                finish.wait(3)
                return iter([types.SimpleNamespace(text="old", no_speech_prob=0, avg_logprob=0)]), None

        speech = module.Speech(Model(), sources=lambda: [None])
        capture = module.Take(0, "Tehuti")
        speech.capture = capture
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            speech.interim(0, b"\x00\x10" * 16000, capture)
            self.assertTrue(started.wait(3))
            self.assertFalse(speech.interims.acquire(blocking=False), "at most one preview transcribes")
            speech.capture = None
            finish.set()
            self.assertTrue(speech.interims.acquire(timeout=3), "preview releases its budget")
            speech.interims.release()
        self.assertEqual(output.getvalue(), "", "cancelled capture cannot publish a preview")

    def test_final_is_not_queued_behind_a_running_interim(self):
        interim_started = threading.Event()
        segment = types.SimpleNamespace(text="w", no_speech_prob=0, avg_logprob=0)

        class Model:
            def transcribe(self, path, **options):
                if options.get("vad_filter") and not interim_started.is_set():
                    interim_started.set()

                    def slow():
                        for _ in range(100):
                            time.sleep(0.05)
                            yield segment
                    return slow(), None
                return iter([segment]), None

        class Process:
            stdout = io.BytesIO()

            def poll(self):
                return 0

            def wait(self, timeout=None):
                return 0

        speech = module.Speech(Model(), sources=lambda: [None])
        take = module.Take(4)
        recording = module.Recording("default", Process())
        recording.extend(b"\x00\x10" * 32000)
        recording.reader = threading.Thread(target=lambda: None)
        recording.reader.start()
        take.recordings.append(recording)
        speech.capture, speech.session = take, 4
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            speech.interim(4, bytes(recording.audio), take)
            self.assertTrue(interim_started.wait(3))
            began = time.monotonic()
            speech.stop(4, True)
            speech.releasing.worker.join(3)
            while not output.getvalue() and time.monotonic() - began < 3:
                time.sleep(0.01)
            elapsed = time.monotonic() - began
        self.assertLess(elapsed, 2.0, "interim would hold the model for 5 s")
        self.assertEqual([json.loads(l) for l in output.getvalue().splitlines()],
                         [{"session": 4, "text": "w"}])

    def final_take(self, speech, session=4, reader_alive=False, audio=b"\x00\x40" * 32000):
        class Process:
            stdout = io.BytesIO()

            def poll(self):
                return 0

            def wait(self, timeout=None):
                return 0

        take = module.Take(session)
        recording = module.Recording("default", Process())
        recording.extend(audio)
        gate = threading.Event()
        recording.reader = threading.Thread(target=lambda: gate.wait(10), daemon=True)
        recording.reader.start()
        if not reader_alive:
            gate.set()
            recording.reader.join()
        take.recordings.append(recording)
        speech.capture, speech.session = take, session
        return take, gate

    def run_stop(self, speech, session=4):
        output = io.StringIO()
        with contextlib.redirect_stdout(output), tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
            speech.stop(session, True)
            speech.releasing.worker.join(1)
            self.assertTrue(speech.releasing.completed.wait(5), "session log completed")
            log = Path(directory, "log").read_text() if Path(directory, "log").exists() else ""
        return [json.loads(l) for l in output.getvalue().splitlines()], log

    def test_final_behind_slow_blocking_interim_replies_within_one_transcription(self):
        started = threading.Event()
        segment = types.SimpleNamespace(text="w", no_speech_prob=0, avg_logprob=0)

        class Model:
            def transcribe(self, path, **options):
                if options.get("beam_size") == 1 and not started.is_set():
                    started.set()
                    time.sleep(0.5)
                return iter([segment]), None

        speech = module.Speech(Model(), sources=lambda: [None])
        take, _ = self.final_take(speech)
        with contextlib.redirect_stdout(io.StringIO()):
            speech.interim(4, bytes(take.recordings[0].audio), take)
        self.assertTrue(started.wait(3))
        began = time.monotonic()
        replies, log = self.run_stop(speech)
        self.assertEqual(replies, [{"session": 4, "text": "w"}], "discarded interim publishes nothing")
        self.assertLess(time.monotonic() - began, 1.5)
        self.assertIn("stop to reply", log)

    class OneWorkerModel:
        """Like CTranslate2 with one worker: calls run one at a time, in arrival order."""
        def __init__(self, interim_seconds=0.0):
            self.worker = threading.Lock()
            self.interim_seconds = interim_seconds
            self.started = threading.Event()
            self.calls = []

        def transcribe(self, path, **options):
            with self.worker:
                with wave.open(path) as clip:
                    seconds = clip.getnframes() / 16000
                self.calls.append((options.get("beam_size"), seconds))
                if options.get("beam_size") == 1:
                    self.started.set()
                    time.sleep(self.interim_seconds)
                segment = types.SimpleNamespace(text="w", no_speech_prob=0, avg_logprob=0)
                return iter([segment]), None

    def test_a_final_arriving_mid_interim_waits_for_that_one_decode_only(self):
        model = self.OneWorkerModel(interim_seconds=0.6)
        speech = module.Speech(model, sources=lambda: [None])
        take, _ = self.final_take(speech)
        with contextlib.redirect_stdout(io.StringIO()):
            speech.interim(4, bytes(take.recordings[0].audio), take)
        self.assertTrue(model.started.wait(3))
        began = time.monotonic()
        replies, log = self.run_stop(speech)
        self.assertEqual(replies, [{"session": 4, "text": "w"}])
        self.assertGreater(time.monotonic() - began, 0.3, "the final queued behind the decode")
        self.assertLess(time.monotonic() - began, 1.5)
        self.assertRegex(log, r"session 4: language en, backend local, audio 2\.0s, "
                              r"queue wait 0\.\d\ds, decode 0\.\d\ds, retry no, "
                              r"stop to reply \d+\.\d\ds")

    def test_no_interim_starts_while_a_final_is_pending(self):
        model = self.OneWorkerModel()
        speech = module.Speech(model, sources=lambda: [None])
        take, _ = self.final_take(speech)
        with speech.schedule:
            speech.finals_pending = 1
        with contextlib.redirect_stdout(io.StringIO()):
            speech.interim(4, bytes(take.recordings[0].audio), take)
            self.assertTrue(speech.interims.acquire(timeout=3))
            speech.interims.release()
        self.assertEqual(model.calls, [])

    def test_an_interim_decodes_only_the_last_five_seconds(self):
        model = self.OneWorkerModel()
        speech = module.Speech(model, sources=lambda: [None])
        take = module.Take(4)
        speech.capture = take
        with contextlib.redirect_stdout(io.StringIO()) as output:
            speech.interim(4, b"\x00\x10" * 16000 * 12, take)
            self.assertTrue(speech.interims.acquire(timeout=3))
            speech.interims.release()
        self.assertEqual(model.calls, [(1, 5.0)])
        self.assertEqual(json.loads(output.getvalue()), {"session": 4, "interim": "w"})

    def test_silent_and_busy_sessions_log_no_backend(self):
        for error in ("silent", "busy"):
            with self.subTest(error=error):
                ticks = iter((42.0, 42.0, 43.25))
                speech = module.Speech(types.SimpleNamespace(), sources=lambda: [None],
                                       clock=lambda: next(ticks))
                take, _ = self.final_take(speech)
                if error == "silent":
                    take.recordings[0].peak = 0
                else:
                    for _ in range(module.MAX_PENDING_FINALS):
                        self.assertTrue(speech.transcriptions.acquire(blocking=False))
                replies, log = self.run_stop(speech)
                self.assertEqual(replies, [{"session": 4, "error": error}])
                self.assertIn("no decode", log)
                self.assertNotIn("backend", log)
                self.assertIn("stop to reply 1.25s", log)

    def test_a_remote_interim_leaves_the_local_final_unqueued(self):
        speech = module.Speech(self.OneWorkerModel(), remotes=dict)
        with tempfile.TemporaryDirectory() as directory:
            path = self.serve(directory, b"", 1, trickle=True)
            speech.remotes = lambda: {"no": path}
            take = self.take(speech)
            result = []
            worker = threading.Thread(target=lambda: result.append(
                speech.transcribe_take(take, b"\x00\x10" * 100, final=False)), daemon=True)
            worker.start()
            time.sleep(0.2)
            self.assertFalse(speech.decoding, "a remote interim never holds the model")
            local = self.take(speech, "en")
            local.remote = None
            began = time.monotonic()
            self.assertEqual(speech.transcribe_take(local, b"\x00\x10" * 100, final=True), "w")
            self.assertLess(time.monotonic() - began, 0.5)
            take.interim_abort.set()
            worker.join(timeout=3)
            self.assertEqual(result, [""])

    def test_stops_behind_a_slow_final_queue_and_each_gets_its_own_reply(self):
        release = threading.Event()
        started = threading.Event()
        segment = types.SimpleNamespace(text="w", no_speech_prob=0, avg_logprob=0)
        calls = []

        class Model:
            def transcribe(self, path, **options):
                calls.append(path)
                if len(calls) == 1:
                    started.set()
                    release.wait(10)
                return iter([segment]), None

        speech = module.Speech(Model(), sources=lambda: [None])
        output = io.StringIO()
        try:
            with contextlib.redirect_stdout(output), \
                    tempfile.TemporaryDirectory() as directory, \
                    patch.dict(os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
                for session in (1, 2, 3):
                    self.final_take(speech, session)
                    speech.stop(session, True)
                    speech.releasing.worker.join(1)
                    if session == 1:
                        self.assertTrue(started.wait(3))
                release.set()
                deadline = time.monotonic() + 5
                while len(output.getvalue().splitlines()) < 3 and time.monotonic() < deadline:
                    time.sleep(0.01)
            replies = sorted(json.loads(l)["session"] for l in output.getvalue().splitlines()
                             if '"text": "w"' in l)
            self.assertEqual(replies, [1, 2, 3], "no stop fails fast with busy")
        finally:
            release.set()

    def test_busy_transcriptions_reply_with_an_error(self):
        speech = module.Speech(types.SimpleNamespace(), sources=lambda: [None])
        self.final_take(speech)
        for _ in range(module.MAX_PENDING_FINALS):
            self.assertTrue(speech.transcriptions.acquire(blocking=False))
        replies, _ = self.run_stop(speech)
        self.assertEqual(replies, [{"session": 4, "error": "busy"}])

    def test_hallucinated_whole_transcripts_are_empty(self):
        for text in [
            ' "THANK YOU VERY MUCH FOR WATCHING AND BYE BYE!" ',
            "thanks so much for listening", "Thank you, bye-bye.", "goodbye bye", "you",
            "please subscribe to the channel", "like and subscribe!",
            "subscribe now", "see you next time", "see you in the next video",
            "subtitles by someone", "amara captions", "transcription by someone",
            "the end",
        ]:
            with self.subTest(text=text):
                segment = types.SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)
                self.assertEqual(module.transcript([segment]), "")

    def test_real_sentences_preserve_the_original_text(self):
        for text in ["Thank you for fixing the build.", "Say goodbye to the legacy module.",
                     "Can you please subscribe to this event?", "Put this at the end."]:
            with self.subTest(text=text):
                segment = types.SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)
                self.assertEqual(module.transcript([segment]), text)

    def test_repetition_loop_of_primed_verbs_is_dropped_and_logged(self):
        loop = "build. " + "Invoke. " * 70
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
            segment = types.SimpleNamespace(text=loop, no_speech_prob=0, avg_logprob=0)
            self.assertEqual(module.transcript([segment]), "")
            self.assertIn("repetition-loop", Path(directory, "log").read_text())

    def test_phrase_and_punctuation_variant_loops_are_dropped_and_logged(self):
        for text in ["go down " * 12, "open the file " * 8, "Invoke; invoke\u2026 INVOKE, " * 8]:
            with self.subTest(text=text), tempfile.TemporaryDirectory() as directory, patch.dict(
                    os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
                segment = types.SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)
                self.assertEqual(module.transcript([segment]), "")
                self.assertIn("repetition-loop", Path(directory, "log").read_text())

    def test_repeat_boundary_seven_passes_and_eight_drops(self):
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
            for count, expected in [(7, "down " * 7), (8, "")]:
                segment = types.SimpleNamespace(text="down " * count, no_speech_prob=0, avg_logprob=0)
                self.assertEqual(module.transcript([segment]), expected.strip())

    def test_deliberate_repeats_and_diluted_repeats_go_through(self):
        for text in ["down down down", "down down down down",
                     "scroll down down down down then open the file and save it now"]:
            with self.subTest(text=text):
                segment = types.SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)
                self.assertEqual(module.transcript([segment]), text)

    def test_segments_need_both_silence_indicators_to_be_dropped(self):
        segments = [
            types.SimpleNamespace(text="discard", no_speech_prob=0.61, avg_logprob=-1.01),
            types.SimpleNamespace(text="keep probability boundary", no_speech_prob=0.6, avg_logprob=-2),
            types.SimpleNamespace(text="keep logprob boundary", no_speech_prob=0.9, avg_logprob=-1.0),
        ]
        self.assertEqual(module.transcript(iter(segments)),
                         "keep probability boundary keep logprob boundary")
        self.assertEqual(module.transcript(segments[:1]), "")

    def test_peak_reads_signed_samples(self):
        self.assertEqual(module.peak(b""), 0)
        self.assertEqual(module.peak(b"\x01\x00\xff\xff"), 1)
        self.assertEqual(module.peak(b"\x00\x80"), 32768)

    def test_silent_or_empty_capture_replies_silent_without_transcribing(self):
        class Model:
            def transcribe(self, path, **options):
                raise AssertionError("silent audio must not be transcribed")

        for samples in ["b''", "b'\\x01\\x00'*320"]:
            with self.subTest(samples=samples), tempfile.TemporaryDirectory() as directory:
                recorder = Path(directory) / "pw-record"
                recorder.write_text("#!/usr/bin/env python3\nimport sys,time,signal\nif '--help' in sys.argv: print('--raw'); sys.exit(0)\nsignal.signal(signal.SIGINT,lambda *_:sys.exit(0))\nsys.stdout.buffer.write(" + samples + ")\nsys.stdout.buffer.flush()\ntime.sleep(60)\n")
                recorder.chmod(0o700)
                previous_path = os.environ["PATH"]
                os.environ["PATH"] = directory + os.pathsep + previous_path
                speech = module.Speech(Model(), sources=lambda: [None])
                output = io.StringIO()
                try:
                    with contextlib.redirect_stdout(output):
                        speech.start(3)
                        time.sleep(0.1)
                        speech.stop(3, True)
                        deadline = time.monotonic() + 3
                        while not output.getvalue() and time.monotonic() < deadline:
                            time.sleep(0.01)
                    self.assertEqual(json.loads(output.getvalue()), {"session": 3, "error": "silent"})
                finally:
                    speech.close()
                    os.environ["PATH"] = previous_path

    def recording(self, source, *chunks):
        recording = module.Recording(source, None)
        for chunk in chunks:
            recording.extend(chunk)
        return recording

    def test_loudest_source_wins_over_a_live_but_silent_default(self):
        dead = self.recording("quiet", b"\x01\x00" * 800)
        jack = self.recording("front", b"\x00\x00" * 400 + b"\x00\x20" + b"\x00\x00" * 400)
        self.assertIs(module.choose([dead, jack]), jack)
        self.assertEqual((dead.peak, jack.peak), (1, 0x2000))

    def test_ties_keep_the_first_listed_source(self):
        first, second = self.recording("a", b"\x00\x01"), self.recording("b", b"\x00\x01")
        self.assertIs(module.choose([first, second]), first)

    def test_peak_survives_samples_split_across_chunks(self):
        self.assertEqual(self.recording("a", b"\x00", b"\x40", b"\x00\x00").peak, 0x4000)

    def test_source_listing_keeps_capture_devices_and_drops_monitors(self):
        def node(name, media_class="Audio/Source", **properties):
            return {"type": "PipeWire:Interface:Node",
                    "info": {"props": {"node.name": name, "media.class": media_class,
                                       **properties}}}
        listing = [
            node("output.monitor"), node("microphone-a"),
            node("renamed", **{"device.class": "monitor"}),
            node("output", "Audio/Sink"), node("microphone-b"),
            node("microphone-a"), {"type": "PipeWire:Interface:Device"},
        ]
        self.assertEqual(module.capture_sources(listing), ["microphone-a", "microphone-b"])

    def test_pinned_source_overrides_discovery(self):
        previous = os.environ.get("TEHUTI_SPEECH_SOURCE")
        os.environ["TEHUTI_SPEECH_SOURCE"] = "front"
        try:
            self.assertEqual(module.list_sources(), ["front"])
        finally:
            if previous is None:
                del os.environ["TEHUTI_SPEECH_SOURCE"]
            else:
                os.environ["TEHUTI_SPEECH_SOURCE"] = previous

    def test_settings_choice_narrows_discovery_unless_its_source_is_gone(self):
        listing = json.dumps([{"type": "PipeWire:Interface:Node",
                               "info": {"props": {"node.name": name,
                                                  "media.class": "Audio/Source"}}}
                              for name in ["front", "headset"]]).encode()
        dump = types.SimpleNamespace(stdout=listing)
        cases = [(None, ["front", "headset"]), ("all", ["front", "headset"]),
                 ("auto", [None]), ("headset", ["headset"]), ("unplugged", ["front", "headset"])]
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_CONFIG_HOME": directory}), \
                patch.object(module.subprocess, "run", return_value=dump):
            os.environ.pop("TEHUTI_SPEECH_SOURCE", None)
            (Path(directory) / "tehuti").mkdir()
            for choice, expected in cases:
                with self.subTest(choice=choice):
                    path = Path(directory) / "tehuti" / "speech-source"
                    if choice is None:
                        path.unlink(missing_ok=True)
                    else:
                        path.write_text(choice + "\n")
                    self.assertEqual(module.list_sources(), expected)

    def test_turned_off_microphones_are_never_listed_even_under_all(self):
        listing = json.dumps([{"type": "PipeWire:Interface:Node",
                               "info": {"props": {"node.name": name, "media.class": "Audio/Source"}}}
                              for name in ["front", "headset"]]).encode()
        dump = types.SimpleNamespace(stdout=listing)
        cases = [("all", ["front"]), ("front", ["front"]), ("headset", ["front"]),
                 ("all", []), ("all", ["front", "headset"])]
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_CONFIG_HOME": directory}), \
                patch.object(module.subprocess, "run", return_value=dump):
            os.environ.pop("TEHUTI_SPEECH_SOURCE", None)
            (Path(directory) / "tehuti").mkdir()
            for choice, off in cases:
                with self.subTest(choice=choice, off=off):
                    (Path(directory) / "tehuti" / "speech-source").write_text(choice + "\n")
                    (Path(directory) / "tehuti" / "microphones-disabled.json").write_text(json.dumps(off))
                    expected = [name for name in ["front", "headset"] if name not in off]
                    self.assertEqual(module.list_sources(), expected)

    def test_auto_honours_the_off_list_and_the_fallback_does_too(self):
        def dump(default):
            nodes = [{"type": "PipeWire:Interface:Node",
                      "info": {"props": {"node.name": name, "media.class": "Audio/Source"}}}
                     for name in ["front", "headset"]]
            meta = {"type": "PipeWire:Interface:Metadata",
                    "metadata": [{"key": "default.audio.source", "value": {"name": default}}]}
            return types.SimpleNamespace(stdout=json.dumps(nodes + [meta]).encode())
        cases = [("auto", [], "front", [None]), ("auto", ["headset"], "front", [None]),
                 ("auto", ["front"], "front", []), ("all", ["front", "headset"], "front", [])]
        for choice, off, default, expected in cases:
            with self.subTest(choice=choice, off=off), tempfile.TemporaryDirectory() as directory, \
                    patch.dict(os.environ, {"XDG_CONFIG_HOME": directory}), \
                    patch.object(module.subprocess, "run", return_value=dump(default)):
                os.environ.pop("TEHUTI_SPEECH_SOURCE", None)
                (Path(directory) / "tehuti").mkdir()
                (Path(directory) / "tehuti" / "speech-source").write_text(choice + "\n")
                (Path(directory) / "tehuti" / "microphones-disabled.json").write_text(json.dumps(off))
                self.assertEqual(module.list_sources(), expected)
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_CONFIG_HOME": directory}), \
                patch.object(module.subprocess, "run", side_effect=OSError("no pw-dump")):
            os.environ.pop("TEHUTI_SPEECH_SOURCE", None)
            (Path(directory) / "tehuti").mkdir()
            self.assertEqual(module.list_sources(), [None])
            (Path(directory) / "tehuti" / "microphones-disabled.json").write_text(json.dumps(["front"]))
            self.assertEqual(module.list_sources(), [])

    def test_a_missing_saved_source_is_reported_and_falls_back(self):
        listing = json.dumps([{"type": "PipeWire:Interface:Node",
                               "info": {"props": {"node.name": "front", "media.class": "Audio/Source"}}}]).encode()
        dump = types.SimpleNamespace(stdout=listing)
        for choice, missing in [("unplugged", ["unplugged"]), ("front", []), ("all", []), ("auto", []), (None, [])]:
            with self.subTest(choice=choice), tempfile.TemporaryDirectory() as directory, \
                    patch.dict(os.environ, {"XDG_CONFIG_HOME": directory}), \
                    patch.object(module.subprocess, "run", return_value=dump):
                os.environ.pop("TEHUTI_SPEECH_SOURCE", None)
                (Path(directory) / "tehuti").mkdir()
                if choice is not None:
                    (Path(directory) / "tehuti" / "speech-source").write_text(choice + "\n")
                seen = []
                self.assertEqual(module.list_sources(seen.append), ["front"] if choice != "auto" else [None])
                self.assertEqual(seen, missing)

    def test_speech_warns_in_log_and_to_the_compositor_when_the_saved_source_is_missing(self):
        speech = module.Speech(object())
        output = io.StringIO()
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}), contextlib.redirect_stdout(output):
            speech.warn_missing_source("unplugged")
            speech.warn_missing_source("unplugged")
            logged = Path(directory, "log").read_text()
        self.assertEqual(json.loads(output.getvalue()), {"warning": "source missing"})
        self.assertIn("WARN speech: saved source unplugged is missing", logged)
        self.assertEqual(logged.count("WARN"), 1)

    def test_all_sources_record_at_once_and_failed_sources_are_skipped(self):
        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    self.samples = clip.readframes(clip.getnframes())
                self.calls = getattr(self, "calls", []) + [(self.samples, options["vad_filter"])]
                text = "hi"
                return iter([types.SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)]), None

        with tempfile.TemporaryDirectory() as directory:
            recorder = Path(directory) / "pw-record"
            recorder.write_text("#!/usr/bin/env python3\nimport sys,time,signal\nif '--help' in sys.argv: print('--raw'); sys.exit(0)\nsignal.signal(signal.SIGINT,lambda *_:sys.exit(0))\ntarget=sys.argv[2]\nif target=='broken': sys.exit(1)\nsys.stdout.buffer.write((b'\\x00\\x40' if target=='front' else b'\\x01\\x00')*320)\nsys.stdout.buffer.flush()\ntime.sleep(60)\n")
            recorder.chmod(0o700)
            previous_path = os.environ["PATH"]
            os.environ["PATH"] = directory + os.pathsep + previous_path
            model = Model()
            speech = module.Speech(model, sources=lambda: ["quiet", "broken", "front"])
            output, log = io.StringIO(), io.StringIO()
            log_path = Path(directory) / "speech.log"
            try:
                with patch.dict(os.environ, {"TEHUTI_LOG_FILE": str(log_path)}), contextlib.redirect_stdout(output), contextlib.redirect_stderr(log):
                    speech.start(5)
                    time.sleep(0.2)
                    speech.stop(5, True)
                    deadline = time.monotonic() + 3
                    while not output.getvalue() and time.monotonic() < deadline:
                        time.sleep(0.01)
                self.assertEqual(json.loads(output.getvalue()), {"session": 5, "text": "hi"})
                self.assertEqual(model.samples, b"\x00\x40" * 320)
                self.assertEqual(model.calls, [(b"\x00\x40" * 320, True)])
                self.assertEqual(log_path.read_text().splitlines()[0],
                                 "INFO speech: session 5: source front, 640 bytes, peak 16384")
                self.assertNotIn("front", log.getvalue())
                self.assertNotIn("quiet", log.getvalue())
            finally:
                speech.close()
                os.environ["PATH"] = previous_path

    def test_private_source_log_never_falls_back_to_stderr(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.dict(os.environ, {"TEHUTI_LOG_FILE": directory}):
                stderr = io.StringIO()
                with contextlib.redirect_stderr(stderr):
                    module.log("source microphone-a", private=True)
                self.assertNotIn("microphone-a", stderr.getvalue())

    def test_invalid_command_cancels_capture_on_transport_exit(self):
        class Capture:
            def __init__(self):
                self.closed = False
            def close(self):
                self.closed = True
        capture = Capture()
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaises(ValueError):
                module.run(io.StringIO('{"stop":0,"transcribe":true,"unexpected":1}\n'), capture)
        self.assertTrue(capture.closed)

    def pcm(self, samples):
        return array.array("h", samples).tobytes()

    def test_quiet_clip_reaches_the_decoder_at_the_target_peak(self):
        received = []

        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    received.append(clip.readframes(clip.getnframes()))
                return iter([types.SimpleNamespace(text="hi", no_speech_prob=0, avg_logprob=0)]), None

        speech = module.Speech(Model(), remotes=dict)
        raw = self.pcm([0, 350, -700, 700, -175] * 640)
        self.final_take(speech, audio=raw)
        replies, log = self.run_stop(speech)
        self.assertEqual(replies, [{"session": 4, "text": "hi"}])
        self.assertEqual(len(received), 1)
        self.assertLessEqual(abs(module.peak(received[0]) - module.TARGET_PEAK), 1)
        self.assertIn("peak 700", log)

        take = module.Take(5)
        speech.capture = take
        with contextlib.redirect_stdout(io.StringIO()) as output:
            speech.interim(5, raw, take)
            self.assertTrue(speech.interims.acquire(timeout=3))
            speech.interims.release()
        self.assertEqual(json.loads(output.getvalue()), {"session": 5, "interim": "hi"})
        self.assertEqual(len(received), 2)
        self.assertLessEqual(abs(module.peak(received[1]) - module.TARGET_PEAK), 1)

    def test_loud_clip_reaches_the_decoder_unchanged(self):
        received = []

        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    received.append(clip.readframes(clip.getnframes()))
                return iter([types.SimpleNamespace(text="hi", no_speech_prob=0, avg_logprob=0)]), None

        speech = module.Speech(Model(), remotes=dict)
        clips = [
            self.pcm([0, module.TARGET_PEAK, -module.TARGET_PEAK // 2, 1234] * 100),
            self.pcm([0, 30000, -32768, 5000] * 100),
        ]
        for session, raw in enumerate(clips, start=10):
            with self.subTest(raw_peak=module.peak(raw)):
                self.final_take(speech, session=session, audio=raw)
                replies, _ = self.run_stop(speech, session=session)
                self.assertEqual(replies, [{"session": session, "text": "hi"}])
                self.assertEqual(received[-1], raw)

    def test_silence_check_reads_the_raw_peak(self):
        received = []

        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    received.append(clip.readframes(clip.getnframes()))
                return iter([types.SimpleNamespace(text="hi", no_speech_prob=0, avg_logprob=0)]), None

        speech = module.Speech(Model(), remotes=dict)
        raw = self.pcm([module.SILENCE_PEAK, -module.SILENCE_PEAK] * 320)
        self.final_take(speech, audio=raw)
        replies, log = self.run_stop(speech)
        self.assertEqual(replies, [{"session": 4, "error": "silent"}])
        self.assertEqual(received, [])
        self.assertIn(f"peak {module.SILENCE_PEAK}", log)

        take = module.Take(5)
        speech.capture = take
        with contextlib.redirect_stdout(io.StringIO()) as output:
            speech.interim(5, raw, take)
            self.assertTrue(speech.interims.acquire(timeout=3))
            speech.interims.release()
        self.assertEqual(output.getvalue(), "")
        self.assertEqual(received, [])

    def test_gain_is_capped_for_near_silent_clips(self):
        received = []

        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    received.append(clip.readframes(clip.getnframes()))
                return iter([types.SimpleNamespace(text="hi", no_speech_prob=0, avg_logprob=0)]), None

        speech = module.Speech(Model(), remotes=dict)
        raw_level = module.SILENCE_PEAK + 1
        raw_samples = [0, raw_level, -raw_level, raw_level // 2] * 320
        raw = self.pcm(raw_samples)
        self.final_take(speech, audio=raw)
        replies, _ = self.run_stop(speech)
        self.assertEqual(replies, [{"session": 4, "text": "hi"}])
        self.assertEqual(len(received), 1)
        scaled_peak = module.peak(received[0])
        self.assertEqual(scaled_peak, raw_level * module.MAX_GAIN)
        self.assertLess(scaled_peak, module.TARGET_PEAK)
        scaled_samples = array.array("h")
        scaled_samples.frombytes(received[0])
        for original, scaled in zip(raw_samples, scaled_samples, strict=True):
            self.assertEqual(scaled, original * module.MAX_GAIN)

        with patch.object(module, "TARGET_PEAK", 32768), patch.object(module, "MAX_GAIN", 100):
            self.final_take(speech, session=5, audio=self.pcm([700, -700] * 100))
            replies, _ = self.run_stop(speech, session=5)
        self.assertEqual(replies, [{"session": 5, "text": "hi"}])
        clamped = array.array("h")
        clamped.frombytes(received[-1])
        self.assertEqual(max(clamped), 32767)
        self.assertEqual(min(clamped), -32768)

    def test_retry_without_vad_judges_the_raw_peak(self):
        calls = []

        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    calls.append((clip.readframes(clip.getnframes()), options))
                return iter([]), None

        speech = module.Speech(Model(), remotes=dict)
        quiet_raw = self.pcm([module.SILENCE_PEAK * 4, -(module.SILENCE_PEAK * 4)] * 12000)
        self.final_take(speech, session=4, audio=quiet_raw)
        replies, log = self.run_stop(speech, session=4)
        self.assertEqual(replies, [{"session": 4, "text": ""}])
        self.assertEqual(len(calls), 1)
        self.assertTrue(calls[0][1]["vad_filter"])
        self.assertGreater(module.peak(calls[0][0]), module.SILENCE_PEAK * 4)
        self.assertIn("retry no", log)

        calls.clear()
        above_threshold = self.pcm([module.SILENCE_PEAK * 4 + 1, -(module.SILENCE_PEAK * 4 + 1)] * 12000)
        self.final_take(speech, session=5, audio=above_threshold)
        replies, log = self.run_stop(speech, session=5)
        self.assertEqual(replies, [{"session": 5, "text": ""}])
        self.assertEqual(len(calls), 2)
        self.assertTrue(calls[0][1]["vad_filter"])
        self.assertFalse(calls[1][1]["vad_filter"])
        self.assertEqual(calls[0][0], calls[1][0])
        self.assertIn("retry yes", log)

    def test_remote_speech_keeps_quiet_audio_raw_and_local_fallback_scales_it(self):
        remote_received = []
        local_received = []

        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    local_received.append(clip.readframes(clip.getnframes()))
                return iter([types.SimpleNamespace(text="fallback", no_speech_prob=0, avg_logprob=0)]), None

        raw = self.pcm([0, 700, -700, 350] * 100)
        with tempfile.TemporaryDirectory() as directory, patch.dict(
                os.environ, {"TEHUTI_LOG_FILE": directory + "/log"}):
            path = self.serve(directory, b'{"text": "hei"}\n', 2, remote_received)
            speech = module.Speech(Model(), remotes=lambda: {"no": path})
            take = self.take(speech, "no")
            self.assertEqual(speech.transcribe_take(take, raw, final=True), "hei")
            self.assertEqual(speech.transcribe_take(take, raw, final=False), "hei")
            self.assertEqual(remote_received, [b"Gchat\0" + raw, b"Jchat\0" + raw])
            self.assertEqual(local_received, [])

            dead_take = module.Take(2, "chat", "no", directory + "/dead.sock")
            self.assertEqual(speech.transcribe_take(dead_take, raw, final=True), "fallback")
            self.assertEqual(len(local_received), 1)
            self.assertLessEqual(abs(module.peak(local_received[0]) - module.TARGET_PEAK), 1)

    def test_silent_interim_window_reaches_the_decoder_unchanged(self):
        received = []

        class Model:
            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    received.append(clip.readframes(clip.getnframes()))
                return iter([]), None

        speech = module.Speech(Model(), remotes=dict)
        speech_part = self.pcm([5000, -5000]) * (module.INTERIM_WINDOW_BYTES // 4)
        for level in (40, module.SILENCE_PEAK):
            with self.subTest(level=level):
                received.clear()
                quiet_window = self.pcm([level, -level]) * (module.INTERIM_WINDOW_BYTES // 4)
                take = module.Take(6)
                speech.capture = take
                with contextlib.redirect_stdout(io.StringIO()):
                    speech.interim(6, speech_part + quiet_window, take)
                    self.assertTrue(speech.interims.acquire(timeout=3))
                    speech.interims.release()
                self.assertTrue(received == [quiet_window], "the silent window was changed")

    def start_sidecar_loop(self, speech):
        class CaptureStdout:
            def __init__(self):
                self.lock = threading.Condition()
                self.buffer = ""
                self.lines = []

            def write(self, data):
                with self.lock:
                    self.buffer += data
                    while "\n" in self.buffer:
                        line, self.buffer = self.buffer.split("\n", 1)
                        self.lines.append(line)
                    self.lock.notify_all()
                return len(data)

            def flush(self):
                pass

            def wait_count(self, count, timeout=5):
                deadline = time.monotonic() + timeout
                with self.lock:
                    while len(self.lines) < count:
                        left = deadline - time.monotonic()
                        if left <= 0:
                            break
                        self.lock.wait(left)
                    return [json.loads(line) for line in self.lines]

        r_fd, w_fd = os.pipe()
        reader = os.fdopen(r_fd, "r", encoding="utf-8")
        writer = os.fdopen(w_fd, "w", encoding="utf-8")
        captured = CaptureStdout()

        def loop():
            with reader, contextlib.redirect_stdout(captured):
                module.run(reader, speech)

        thread = threading.Thread(target=loop, daemon=True)
        thread.start()
        return writer, captured, thread

    def pid_alive(self, pid):
        try:
            stat = Path(f"/proc/{pid}/stat").read_text()
        except OSError:
            return False
        _, _, tail = stat.rpartition(")")
        return not tail.lstrip().startswith("Z")

    def test_recorder_choice(self):
        class Model:
            def __init__(self):
                self.clips = []

            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    self.clips.append(clip.readframes(clip.getnframes()))
                return iter([types.SimpleNamespace(text="heard", no_speech_prob=0, avg_logprob=0)]), None

        expected_audio = b"\x00\x20" * 160 + b"\x00\x40" * 160
        for pw_has_raw in (False, True):
            with self.subTest(pw_has_raw=pw_has_raw), tempfile.TemporaryDirectory() as directory:
                pw_calls = Path(directory) / "pw_calls.jsonl"
                parec_calls = Path(directory) / "parec_calls.jsonl"
                started = Path(directory) / "started"
                log_path = Path(directory) / "speech.log"

                pw_help = "Usage: pw-record [OPTIONS]\n  --raw  Record raw audio\n" if pw_has_raw else "Usage: pw-record [OPTIONS]\n  --format  Sample format\n"
                pw_record = Path(directory) / "pw-record"
                pw_record.write_text(
                    "#!/usr/bin/env python3\n"
                    "import json, pathlib, signal, sys, time\n"
                    f"with open({str(pw_calls)!r}, 'a', encoding='utf-8') as out:\n"
                    " out.write(json.dumps(sys.argv[1:]) + '\\n')\n"
                    "if '--help' in sys.argv:\n"
                    f" sys.stdout.write({pw_help!r})\n"
                    " sys.exit(0)\n"
                    "def done(*_):\n"
                    " sys.stdout.buffer.write(b'\\x00\\x40' * 160)\n"
                    " sys.stdout.buffer.flush()\n"
                    " sys.exit(0)\n"
                    "signal.signal(signal.SIGINT, done)\n"
                    "sys.stdout.buffer.write(b'\\x00\\x20' * 160)\n"
                    "sys.stdout.buffer.flush()\n"
                    f"with open({str(started)!r}, 'a', encoding='utf-8') as out: out.write('1\\n')\n"
                    "time.sleep(60)\n"
                )
                pw_record.chmod(0o700)

                parec = Path(directory) / "parec"
                parec.write_text(
                    "#!/usr/bin/env python3\n"
                    "import json, pathlib, signal, sys, time\n"
                    f"with open({str(parec_calls)!r}, 'a', encoding='utf-8') as out:\n"
                    " out.write(json.dumps(sys.argv[1:]) + '\\n')\n"
                    "def done(*_):\n"
                    " sys.stdout.buffer.write(b'\\x00\\x40' * 160)\n"
                    " sys.stdout.buffer.flush()\n"
                    " sys.exit(0)\n"
                    "signal.signal(signal.SIGINT, done)\n"
                    "sys.stdout.buffer.write(b'\\x00\\x20' * 160)\n"
                    "sys.stdout.buffer.flush()\n"
                    f"with open({str(started)!r}, 'a', encoding='utf-8') as out: out.write('1\\n')\n"
                    "time.sleep(60)\n"
                )
                parec.chmod(0o700)

                source_sequence = iter([[None], ["usb-mic"]])
                model = Model()
                with patch.dict(os.environ, {
                    "PATH": directory + os.pathsep + os.environ["PATH"],
                    "TEHUTI_LOG_FILE": str(log_path),
                    "TEHUTI_SPEECH_TAIL_MS": "default=20",
                }):
                    speech = module.Speech(model, sources=lambda: next(source_sequence), remotes=dict)
                    writer, captured, thread = self.start_sidecar_loop(speech)
                    try:
                        replies = captured.wait_count(1)
                        self.assertEqual(replies, [{"ready": True}])
                        for idx, session in enumerate((1, 2), start=1):
                            writer.write(json.dumps({"start": session}) + "\n")
                            writer.flush()
                            deadline = time.monotonic() + 3
                            while (not started.exists() or len(started.read_text().splitlines()) < idx):
                                self.assertLess(time.monotonic(), deadline)
                                time.sleep(0.005)
                            writer.write(json.dumps({"stop": session, "transcribe": True}) + "\n")
                            writer.flush()
                            replies = captured.wait_count(1 + idx)
                            self.assertEqual(replies[-1], {"session": session, "text": "heard"})
                    finally:
                        writer.close()
                        thread.join(timeout=5)
                        self.assertFalse(thread.is_alive())

                self.assertEqual(model.clips, [expected_audio, expected_audio])
                pw_invocations = [json.loads(line) for line in pw_calls.read_text().splitlines()]
                parec_invocations = (
                    [json.loads(line) for line in parec_calls.read_text().splitlines()]
                    if parec_calls.exists() else []
                )
                self.assertEqual(pw_invocations[0], ["--help"])
                self.assertEqual(
                    sum(1 for args in pw_invocations if args == ["--help"]), 1,
                    "pw-record --help runs once at startup",
                )
                log_text = log_path.read_text()
                if pw_has_raw:
                    self.assertEqual(parec_invocations, [])
                    self.assertEqual(pw_invocations[1], [
                        "--raw", "--format", "s16", "--rate", "16000", "--channels", "1", "-",
                    ])
                    self.assertEqual(pw_invocations[2], [
                        "--target", "usb-mic", "--raw", "--format", "s16", "--rate", "16000",
                        "--channels", "1", "-",
                    ])
                    self.assertIn("pw-record", log_text)
                else:
                    self.assertEqual(len(pw_invocations), 1)
                    self.assertEqual(len(parec_invocations), 2)
                    for args, expected_device in zip(parec_invocations, [None, "usb-mic"], strict=True):
                        for required in ("--raw", "--format=s16le", "--rate=16000", "--channels=1"):
                            self.assertIn(required, args)
                        latency_args = [arg for arg in args if arg.startswith("--latency-msec=")]
                        self.assertEqual(len(latency_args), 1)
                        latency = int(latency_args[0].split("=", 1)[1])
                        self.assertGreater(latency, 0)
                        self.assertLessEqual(latency, 100)
                        device_args = [arg for arg in args if arg.startswith("--device")]
                        if expected_device is None:
                            self.assertEqual(device_args, [])
                        else:
                            self.assertIn(f"--device={expected_device}", args)
                    self.assertIn("parec", log_text)

        for case, help_body, with_parec, expected_log, expected_program in (
            (
                "probe timeout without parec keeps pw-record",
                "import time\ntime.sleep(5)\n",
                False,
                "timed out",
                "pw-record",
            ),
            (
                "probe non-zero exit without parec keeps pw-record",
                "sys.stderr.write('help unavailable\\n')\nsys.exit(1)\n",
                False,
                "help unavailable",
                "pw-record",
            ),
            (
                "probe non-zero exit with parec uses parec",
                "sys.stderr.write('help unavailable\\n')\nsys.exit(1)\n",
                True,
                "help unavailable",
                "parec",
            ),
        ):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as directory:
                pw_calls = Path(directory) / "pw_calls.jsonl"
                parec_calls = Path(directory) / "parec_calls.jsonl"
                started = Path(directory) / "started"
                log_path = Path(directory) / "speech.log"

                pw_record = Path(directory) / "pw-record"
                pw_record.write_text(
                    f"#!{sys.executable}\n"
                    "import json, signal, sys, time\n"
                    f"with open({str(pw_calls)!r}, 'a', encoding='utf-8') as out:\n"
                    " out.write(json.dumps(sys.argv[1:]) + '\\n')\n"
                    "if '--help' in sys.argv:\n"
                    + "".join(f" {line}\n" for line in help_body.splitlines())
                    + "def done(*_):\n"
                    " sys.stdout.buffer.write(b'\\x00\\x40' * 160)\n"
                    " sys.stdout.buffer.flush()\n"
                    " sys.exit(0)\n"
                    "signal.signal(signal.SIGINT, done)\n"
                    "sys.stdout.buffer.write(b'\\x00\\x20' * 160)\n"
                    "sys.stdout.buffer.flush()\n"
                    f"with open({str(started)!r}, 'a', encoding='utf-8') as out: out.write('1\\n')\n"
                    "time.sleep(60)\n"
                )
                pw_record.chmod(0o700)

                if with_parec:
                    parec = Path(directory) / "parec"
                    parec.write_text(
                        f"#!{sys.executable}\n"
                        "import json, signal, sys, time\n"
                        f"with open({str(parec_calls)!r}, 'a', encoding='utf-8') as out:\n"
                        " out.write(json.dumps(sys.argv[1:]) + '\\n')\n"
                        "def done(*_):\n"
                        " sys.stdout.buffer.write(b'\\x00\\x40' * 160)\n"
                        " sys.stdout.buffer.flush()\n"
                        " sys.exit(0)\n"
                        "signal.signal(signal.SIGINT, done)\n"
                        "sys.stdout.buffer.write(b'\\x00\\x20' * 160)\n"
                        "sys.stdout.buffer.flush()\n"
                        f"with open({str(started)!r}, 'a', encoding='utf-8') as out: out.write('1\\n')\n"
                        "time.sleep(60)\n"
                    )
                    parec.chmod(0o700)

                model = Model()
                probe_timeout = 0.15 if expected_log == "timed out" else 5
                with patch.object(module, "RECORDER_PROBE_TIMEOUT_SECONDS", probe_timeout), \
                        patch.dict(os.environ, {
                            "PATH": directory,
                            "TEHUTI_LOG_FILE": str(log_path),
                            "TEHUTI_SPEECH_TAIL_MS": "default=20",
                        }):
                    speech = module.Speech(model, sources=lambda: [None], remotes=dict)
                    writer, captured, thread = self.start_sidecar_loop(speech)
                    try:
                        self.assertEqual(captured.wait_count(1), [{"ready": True}])
                        writer.write('{"start": 1}\n')
                        writer.flush()
                        deadline = time.monotonic() + 3
                        while not started.exists():
                            self.assertLess(time.monotonic(), deadline)
                            time.sleep(0.005)
                        writer.write('{"stop": 1, "transcribe": true}\n')
                        writer.flush()
                        replies = captured.wait_count(2)
                        self.assertEqual(replies[-1], {"session": 1, "text": "heard"})
                    finally:
                        writer.close()
                        thread.join(timeout=5)
                        self.assertFalse(thread.is_alive())

                self.assertEqual(model.clips, [expected_audio])
                log_text = log_path.read_text()
                self.assertIn(expected_log, log_text)
                self.assertIn(f"recorder: {expected_program}", log_text)
                if expected_program == "parec":
                    self.assertTrue(parec_calls.exists())
                else:
                    self.assertFalse(parec_calls.exists())

    def test_recorder_and_listing_failures_name_their_reason(self):
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, {
                "PATH": directory, "TEHUTI_PROGRAM_NOTICES": "1",
                "TEHUTI_LOG_FILE": directory + "/log", "TEHUTI_SPEECH_TAIL_MS": "default=0"}):
            def install(name, body):
                path = Path(directory, name)
                path.write_text("#!/bin/sh\n" + body + "\n")
                path.chmod(0o700)

            def record():
                with contextlib.closing(module.Speech(RecordingModel(), sources=lambda: [None],
                                                      remotes=dict, recorder=module.PW_RECORD)) as client:
                    client.start(1)
                    if client.capture.recordings:
                        client.capture.recordings[0].process.wait(timeout=3)
                    client.stop(1, True)
                    self.assertTrue(client.releasing.completed.wait(3))

            for body, reason in [(None, "not found"),
                                 ("echo rejected >&2; echo second >&2; exit 7", "failed (exit 7): rejected"),
                                 ("printf x", "unreadable reply")]:
                for name in ("pw-record", "pw-dump"):
                    if body:
                        install(name, body)
                    with self.subTest(program=name, reason=reason), \
                            contextlib.redirect_stdout(io.StringIO()) as output:
                        if name == "pw-record":
                            record()
                        else:
                            self.assertIsNone(module.source_listing())
                        messages = [json.loads(line) for line in output.getvalue().splitlines()]
                        self.assertEqual(messages[0]["warning"], "program failed")
                        self.assertIn(reason, messages[0]["reason"])
                        self.assertIn(name, messages[0]["reason"])
                        self.assertNotIn("second", messages[0]["reason"])
                        if name == "pw-record":
                            self.assertEqual(messages[-1], {"session": 1, "error": "recorder failed"})
            install("pw-dump", "exec /bin/sleep 30")
            with contextlib.redirect_stdout(io.StringIO()) as output:
                self.assertIsNone(module.source_listing())
                self.assertEqual(json.loads(output.getvalue())["reason"], "pw-dump timed out")
            install("pw-dump", "echo '[]'")
            self.assertEqual(module.source_listing(), ([], None))

    def test_unresponsive_recorder_reports_a_timeout(self):
        with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, {
                "PATH": directory, "TEHUTI_PROGRAM_NOTICES": "1",
                "TEHUTI_LOG_FILE": directory + "/log", "TEHUTI_SPEECH_TAIL_MS": "default=0"}):
            script = Path(directory, "pw-record")
            script.write_text("#!/bin/sh\ntrap '' INT\nprintf '\\000\\000'\nexec /bin/sleep 30\n")
            script.chmod(0o700)
            with contextlib.closing(module.Speech(RecordingModel(), sources=lambda: [None],
                                                  remotes=dict, recorder=module.PW_RECORD)) as client, \
                    contextlib.redirect_stdout(io.StringIO()) as output:
                client.start(1)
                deadline = time.monotonic() + 3
                while not client.capture.recordings[0].audio:
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(0.005)
                client.stop(1, True)
                self.assertTrue(client.releasing.completed.wait(6))
                warning, result = map(json.loads, output.getvalue().splitlines())
                self.assertEqual(warning["reason"], "pw-record timed out")
                self.assertEqual(result["error"], "recorder failed")

    def test_words_captured_before_a_recorder_failed_are_still_transcribed(self):
        loud = "head -c 32001 /dev/zero | tr '\\0' '\\100'"
        for name, ending, reason in [
            ("lost device", "echo unplugged >&2; exit 1", "pw-record failed (exit 1): unplugged"),
            ("slow to stop", "exec sleep 30", "pw-record timed out"),
        ]:
            with self.subTest(name), tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, {
                    "PATH": directory + os.pathsep + os.environ["PATH"], "TEHUTI_PROGRAM_NOTICES": "1",
                    "TEHUTI_LOG_FILE": directory + "/log", "TEHUTI_SPEECH_TAIL_MS": "default=0"}):
                script = Path(directory, "pw-record")
                script.write_text(f"#!/bin/sh\ntrap '' INT\n{loud}\n{ending}\n")
                script.chmod(0o700)
                with contextlib.closing(module.Speech(RecordingModel(), sources=lambda: [None],
                                                      remotes=dict, recorder=module.PW_RECORD)) as client, \
                        contextlib.redirect_stdout(io.StringIO()) as output:
                    client.start(1)
                    recording = client.capture.recordings[0]
                    deadline = time.monotonic() + 3
                    while len(recording.audio) < 32001:
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.005)
                    if name == "lost device":
                        recording.process.wait(timeout=3)
                    client.stop(1, True)
                    self.assertTrue(client.releasing.completed.wait(6))
                    messages = [json.loads(line) for line in output.getvalue().splitlines()]
                    self.assertEqual([m["reason"] for m in messages if "warning" in m], [reason])
                    self.assertIn("text", messages[-1])
                    self.assertNotIn("error", messages[-1])

    def test_recorder_failure(self):
        class Model:
            def __init__(self):
                self.clips = []

            def transcribe(self, path, **options):
                with wave.open(path) as clip:
                    self.clips.append(clip.readframes(clip.getnframes()))
                return iter([types.SimpleNamespace(text="ok", no_speech_prob=0, avg_logprob=0)]), None

        with self.subTest(case="failing recorder logs program, exit code and capped first error line"), \
                tempfile.TemporaryDirectory() as directory:
            log_path = Path(directory) / "speech.log"
            exited = Path(directory) / "exited"
            long_error = "fatal: " + "E" * 260
            pw_record = Path(directory) / "pw-record"
            pw_record.write_text(
                "#!/usr/bin/env python3\n"
                "import pathlib, sys\n"
                "if '--help' in sys.argv: print('--raw'); sys.exit(0)\n"
                f"sys.stderr.write({long_error!r} + '\\n')\n"
                "sys.stderr.write('second diagnostic line\\n')\n"
                f"pathlib.Path({str(exited)!r}).touch()\n"
                "sys.exit(2)\n"
            )
            pw_record.chmod(0o700)
            with patch.dict(os.environ, {
                "PATH": directory + os.pathsep + os.environ["PATH"],
                "TEHUTI_LOG_FILE": str(log_path),
                "TEHUTI_SPEECH_TAIL_MS": "default=20",
            }):
                speech = module.Speech(Model(), sources=lambda: [None], remotes=dict)
                writer, captured, thread = self.start_sidecar_loop(speech)
                try:
                    self.assertEqual(captured.wait_count(1), [{"ready": True}])
                    writer.write('{"start": 1}\n')
                    writer.flush()
                    deadline = time.monotonic() + 3
                    while not exited.exists():
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.005)
                    writer.write('{"stop": 1, "transcribe": true}\n')
                    writer.flush()
                    replies = captured.wait_count(2)
                    self.assertEqual(replies[-1], {"session": 1, "error": "recorder failed"})
                finally:
                    writer.close()
                    thread.join(timeout=5)
            log_text = log_path.read_text()
            self.assertIn("pw-record", log_text)
            self.assertIn("exit 2", log_text)
            self.assertIn(long_error[:200], log_text)
            self.assertNotIn(long_error[:201], log_text)
            self.assertNotIn("second diagnostic line", log_text)

        with self.subTest(case="neither recorder installed replies recorder failed"), \
                tempfile.TemporaryDirectory() as directory:
            log_path = Path(directory) / "speech.log"
            with patch.dict(os.environ, {
                "PATH": directory,
                "TEHUTI_LOG_FILE": str(log_path),
                "TEHUTI_SPEECH_TAIL_MS": "default=20",
            }):
                speech = module.Speech(Model(), sources=lambda: [None], remotes=dict)
                writer, captured, thread = self.start_sidecar_loop(speech)
                try:
                    self.assertEqual(captured.wait_count(1), [{"ready": True}])
                    writer.write('{"start": 1}\n{"stop": 1, "transcribe": true}\n')
                    writer.flush()
                    replies = captured.wait_count(2)
                    self.assertEqual(replies[-1], {"session": 1, "error": "recorder failed"})
                finally:
                    writer.close()
                    thread.join(timeout=5)
            self.assertIn("neither pw-record nor parec is installed", log_path.read_text())

        for samples, sigint_exit in (
            ("b''", 0),
            ("b''", 1),
            ("b'\\x00\\x00' * 320", 0),
            ("b'\\x00\\x00' * 320", 1),
        ):
            with self.subTest(
                case="running recorder with zero samples",
                samples=samples,
                sigint_exit=sigint_exit,
            ), tempfile.TemporaryDirectory() as directory:
                log_path = Path(directory) / "speech.log"
                started = Path(directory) / "started"
                pw_record = Path(directory) / "pw-record"
                pw_record.write_text(
                    "#!/usr/bin/env python3\n"
                    "import pathlib, signal, sys, time\n"
                    "if '--help' in sys.argv: print('--raw'); sys.exit(0)\n"
                    f"signal.signal(signal.SIGINT, lambda *_: sys.exit({sigint_exit}))\n"
                    f"sys.stdout.buffer.write({samples})\n"
                    "sys.stdout.buffer.flush()\n"
                    f"pathlib.Path({str(started)!r}).touch()\n"
                    "time.sleep(60)\n"
                )
                pw_record.chmod(0o700)
                with patch.dict(os.environ, {
                    "PATH": directory + os.pathsep + os.environ["PATH"],
                    "TEHUTI_LOG_FILE": str(log_path),
                    "TEHUTI_SPEECH_TAIL_MS": "default=20",
                }):
                    speech = module.Speech(Model(), sources=lambda: [None], remotes=dict)
                    writer, captured, thread = self.start_sidecar_loop(speech)
                    try:
                        self.assertEqual(captured.wait_count(1), [{"ready": True}])
                        writer.write('{"start": 2}\n')
                        writer.flush()
                        deadline = time.monotonic() + 3
                        while not started.exists():
                            self.assertLess(time.monotonic(), deadline)
                            time.sleep(0.005)
                        writer.write('{"stop": 2, "transcribe": true}\n')
                        writer.flush()
                        replies = captured.wait_count(2)
                        self.assertEqual(replies[-1], {"session": 2, "error": "silent"})
                    finally:
                        writer.close()
                        thread.join(timeout=5)
                self.assertNotIn("recorder pw-record failed", log_path.read_text())

        with self.subTest(case="failed source beside working source is skipped"), \
                tempfile.TemporaryDirectory() as directory:
            log_path = Path(directory) / "speech.log"
            started = Path(directory) / "started"
            pw_record = Path(directory) / "pw-record"
            pw_record.write_text(
                "#!/usr/bin/env python3\n"
                "import pathlib, signal, sys, time\n"
                "if '--help' in sys.argv: print('--raw'); sys.exit(0)\n"
                "signal.signal(signal.SIGINT, lambda *_: sys.exit(0))\n"
                "target = sys.argv[2]\n"
                "if target == 'broken':\n"
                " sys.stderr.write('broken mic cannot open\\n')\n"
                " sys.exit(3)\n"
                "sys.stdout.buffer.write(b'\\x00\\x40' * 320)\n"
                "sys.stdout.buffer.flush()\n"
                f"pathlib.Path({str(started)!r}).touch()\n"
                "time.sleep(60)\n"
            )
            pw_record.chmod(0o700)
            model = Model()
            with patch.dict(os.environ, {
                "PATH": directory + os.pathsep + os.environ["PATH"],
                "TEHUTI_LOG_FILE": str(log_path),
                "TEHUTI_SPEECH_TAIL_MS": "default=20",
            }):
                speech = module.Speech(model, sources=lambda: ["broken", "working"], remotes=dict)
                writer, captured, thread = self.start_sidecar_loop(speech)
                try:
                    self.assertEqual(captured.wait_count(1), [{"ready": True}])
                    writer.write('{"start": 3}\n')
                    writer.flush()
                    deadline = time.monotonic() + 3
                    while not started.exists():
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.005)
                    writer.write('{"stop": 3, "transcribe": true}\n')
                    writer.flush()
                    replies = captured.wait_count(2)
                    self.assertEqual(replies[-1], {"session": 3, "text": "ok"})
                finally:
                    writer.close()
                    thread.join(timeout=5)
            self.assertEqual(model.clips, [b"\x00\x40" * 320])
            log_text = log_path.read_text()
            self.assertIn("broken mic cannot open", log_text)
            self.assertIn("exit 3", log_text)

        with self.subTest(case="cancelled take logs failed recorder"), \
                tempfile.TemporaryDirectory() as directory:
            log_path = Path(directory) / "speech.log"
            pid_file = Path(directory) / "pid"
            pw_record = Path(directory) / "pw-record"
            pw_record.write_text(
                "#!/usr/bin/env python3\n"
                "import os, pathlib, sys\n"
                "if '--help' in sys.argv: print('--raw'); sys.exit(0)\n"
                f"pathlib.Path({str(pid_file)!r}).write_text(str(os.getpid()))\n"
                "sys.stderr.write('boom\\n')\n"
                "sys.exit(2)\n"
            )
            pw_record.chmod(0o700)
            with patch.dict(os.environ, {
                "PATH": directory + os.pathsep + os.environ["PATH"],
                "TEHUTI_LOG_FILE": str(log_path),
                "TEHUTI_SPEECH_TAIL_MS": "default=20",
            }):
                speech = module.Speech(Model(), sources=lambda: [None], remotes=dict)
                writer, captured, thread = self.start_sidecar_loop(speech)
                try:
                    self.assertEqual(captured.wait_count(1), [{"ready": True}])
                    writer.write('{"start": 4}\n')
                    writer.flush()
                    deadline = time.monotonic() + 3
                    while not pid_file.exists() or not pid_file.read_text().strip():
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.005)
                    pid = int(pid_file.read_text().strip())
                    while self.pid_alive(pid):
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.005)
                    writer.write('{"stop": 4, "transcribe": false}\n')
                    writer.flush()
                finally:
                    writer.close()
                    thread.join(timeout=5)
                self.assertEqual(captured.wait_count(1, timeout=0), [{"ready": True}])
            log_text = log_path.read_text()
            self.assertIn("pw-record", log_text)
            self.assertIn("exit 2", log_text)
            self.assertIn("boom", log_text)

        with self.subTest(case="busy take logs failed source beside working source"), \
                tempfile.TemporaryDirectory() as directory:
            log_path = Path(directory) / "speech.log"
            started = Path(directory) / "started"
            pw_record = Path(directory) / "pw-record"
            pw_record.write_text(
                "#!/usr/bin/env python3\n"
                "import pathlib, signal, sys, time\n"
                "if '--help' in sys.argv: print('--raw'); sys.exit(0)\n"
                "signal.signal(signal.SIGINT, lambda *_: sys.exit(0))\n"
                "target = sys.argv[2]\n"
                "if target == 'broken':\n"
                " sys.stderr.write('broken busy mic\\n')\n"
                " sys.exit(4)\n"
                "sys.stdout.buffer.write(b'\\x00\\x40' * 320)\n"
                "sys.stdout.buffer.flush()\n"
                f"pathlib.Path({str(started)!r}).touch()\n"
                "time.sleep(60)\n"
            )
            pw_record.chmod(0o700)
            with patch.dict(os.environ, {
                "PATH": directory + os.pathsep + os.environ["PATH"],
                "TEHUTI_LOG_FILE": str(log_path),
                "TEHUTI_SPEECH_TAIL_MS": "default=20",
            }):
                speech = module.Speech(Model(), sources=lambda: ["broken", "working"], remotes=dict)
                for _ in range(module.MAX_PENDING_FINALS):
                    self.assertTrue(speech.transcriptions.acquire(blocking=False))
                writer, captured, thread = self.start_sidecar_loop(speech)
                try:
                    self.assertEqual(captured.wait_count(1), [{"ready": True}])
                    writer.write('{"start": 5}\n')
                    writer.flush()
                    deadline = time.monotonic() + 3
                    while not started.exists():
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.005)
                    writer.write('{"stop": 5, "transcribe": true}\n')
                    writer.flush()
                    replies = captured.wait_count(2)
                    self.assertEqual(replies[-1], {"session": 5, "error": "busy"})
                finally:
                    writer.close()
                    thread.join(timeout=5)
            log_text = log_path.read_text()
            self.assertIn("broken busy mic", log_text)
            self.assertIn("exit 4", log_text)

    def test_recorder_privacy(self):
        for name, pw_has_raw in (("pw-record", True), ("parec", False)):
            with self.subTest(recorder=name), tempfile.TemporaryDirectory() as directory:
                pids_file = Path(directory) / "pids"
                help_seen = Path(directory) / "help.seen"
                log_path = Path(directory) / "speech.log"

                pw_help = "--raw\n" if pw_has_raw else "--format\n"
                pw_record = Path(directory) / "pw-record"
                pw_record.write_text(
                    "#!/usr/bin/env python3\n"
                    "import os, pathlib, signal, sys, time\n"
                    "if '--help' in sys.argv:\n"
                    f" pathlib.Path({str(help_seen)!r}).touch()\n"
                    f" sys.stdout.write({pw_help!r})\n"
                    " sys.exit(0)\n"
                    "signal.signal(signal.SIGINT, lambda *_: sys.exit(0))\n"
                    f"with open({str(pids_file)!r}, 'a', encoding='utf-8') as out:\n"
                    " out.write(f'{os.getpid()}\\n')\n"
                    "sys.stdout.buffer.write(b'\\x00\\x40' * 320)\n"
                    "sys.stdout.buffer.flush()\n"
                    "time.sleep(60)\n"
                )
                pw_record.chmod(0o700)

                parec = Path(directory) / "parec"
                parec.write_text(
                    "#!/usr/bin/env python3\n"
                    "import os, signal, sys, time\n"
                    "signal.signal(signal.SIGINT, lambda *_: sys.exit(0))\n"
                    f"with open({str(pids_file)!r}, 'a', encoding='utf-8') as out:\n"
                    " out.write(f'{os.getpid()}\\n')\n"
                    "sys.stdout.buffer.write(b'\\x00\\x40' * 320)\n"
                    "sys.stdout.buffer.flush()\n"
                    "time.sleep(60)\n"
                )
                parec.chmod(0o700)

                with patch.dict(os.environ, {
                    "PATH": directory + os.pathsep + os.environ["PATH"],
                    "TEHUTI_LOG_FILE": str(log_path),
                    "TEHUTI_SPEECH_TAIL_MS": "default=20",
                }):
                    speech = module.Speech(RecordingModel(), sources=lambda: [None], remotes=dict)
                    writer, captured, thread = self.start_sidecar_loop(speech)
                    try:
                        self.assertEqual(captured.wait_count(1), [{"ready": True}])
                        self.assertTrue(help_seen.exists())
                        time.sleep(0.2)
                        self.assertFalse(pids_file.exists(), "no recording process before start")

                        writer.write('{"start": 1}\n')
                        writer.flush()
                        deadline = time.monotonic() + 3
                        while not pids_file.exists() or len(pids_file.read_text().splitlines()) < 1:
                            self.assertLess(time.monotonic(), deadline)
                            time.sleep(0.005)
                        first_pid = int(pids_file.read_text().splitlines()[0])
                        self.assertTrue(self.pid_alive(first_pid))

                        writer.write('{"stop": 1, "transcribe": true}\n')
                        writer.flush()
                        replies = captured.wait_count(2)
                        self.assertEqual(replies[-1], {"session": 1, "text": "hi"})
                        self.assertFalse(self.pid_alive(first_pid), "no recorder left after release")

                        writer.write('{"start": 2}\n')
                        writer.flush()
                        deadline = time.monotonic() + 3
                        while len(pids_file.read_text().splitlines()) < 2:
                            self.assertLess(time.monotonic(), deadline)
                            time.sleep(0.005)
                        second_pid = int(pids_file.read_text().splitlines()[1])
                        self.assertTrue(self.pid_alive(second_pid))

                        writer.write('{"stop": 2, "transcribe": false}\n')
                        writer.flush()
                        deadline = time.monotonic() + 3
                        while self.pid_alive(second_pid) and time.monotonic() < deadline:
                            time.sleep(0.005)
                        self.assertFalse(self.pid_alive(second_pid), "no recorder left after cancel")
                    finally:
                        writer.close()
                        thread.join(timeout=5)
                        self.assertFalse(thread.is_alive())
                    self.assertEqual(len(captured.wait_count(2, timeout=0)), 2)


if __name__ == "__main__":
    unittest.main()

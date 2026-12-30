import contextlib
import io
import json
import os
from pathlib import Path
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import ANY, patch
import wave

import speech


VOICE = b"\x00\x40" * 320


class Devices:
    def __init__(self):
        self.names = []
        self.audio = b""
        self.targets = []
        self.clips = []
        self.listings = 0
        self.opened = threading.Event()

    def dump(self, command, **options):
        assert command == ["pw-dump"]
        self.listings += 1
        if self.names is None:
            raise OSError("listing failed")
        nodes = [{"type": "PipeWire:Interface:Node",
                  "info": {"props": {"node.name": name, "media.class": "Audio/Source"}}}
                 for name in self.names]
        if self.names:
            nodes.append({"type": "PipeWire:Interface:Metadata",
                          "metadata": [{"key": "default.audio.source", "value": self.names[0]}]})
        return SimpleNamespace(stdout=json.dumps(nodes).encode())

    def record(self, command, **options):
        assert command[0] == "pw-record"
        self.targets.append(command[2] if command[1] == "--target" else None)
        self.opened.set()
        return SimpleNamespace(stdout=io.BytesIO(self.audio), stderr=io.BytesIO(),
                               poll=lambda: None, send_signal=lambda sig: None,
                               wait=lambda timeout: 0)

    def transcribe(self, path, **options):
        with wave.open(path) as clip:
            self.clips.append(clip.readframes(clip.getnframes()))
        return iter([SimpleNamespace(text="heard", no_speech_prob=0, avg_logprob=0)]), None


@contextlib.contextmanager
def sidecar(choice, disabled=()):
    devices = Devices()
    with tempfile.TemporaryDirectory() as directory, patch.dict(os.environ, {
        "XDG_CONFIG_HOME": directory, "TEHUTI_SPEECH_SOURCE": "",
        "TEHUTI_SPEECH_TAIL_MS": "default=0", "TEHUTI_LOG_FILE": directory + "/log",
    }), patch("subprocess.run", devices.dump), patch("subprocess.Popen", devices.record):
        settings = Path(directory, "tehuti")
        settings.mkdir()
        (settings / "speech-source").write_text(choice)
        (settings / "microphones-disabled.json").write_text(json.dumps(disabled))
        client = speech.Speech(devices, remotes=dict, recorder=speech.PW_RECORD)
        assert not devices.targets
        with contextlib.closing(client):
            yield client, devices


def release(client, session=1):
    output = io.StringIO()
    with contextlib.redirect_stdout(output):
        client.stop(session, True)
        assert client.releasing.completed.wait(3), "no reply after release"
    return json.loads(output.getvalue())


def test_no_microphone_reply():
    for choice in ("all", "auto", "front"):
        for names, off in [([], []), (["output.monitor"], []), (["front", "rear"], ["front", "rear"])]:
            with sidecar(choice, off) as (client, devices):
                devices.names = names
                client.start(1)
                if choice == "auto" and not off:
                    assert devices.listings == 0
                    assert devices.targets == [None]
                assert release(client) == {"session": 1, "error": "no microphone"}, (choice, names)
                assert devices.listings == 1
                if choice != "auto" or off:
                    assert not devices.targets
                assert not devices.clips


def test_silent_microphone_is_not_missing():
    for choice in ("all", "auto"):
        for audio in (bytes(640), b""):
            with sidecar(choice) as (client, devices):
                devices.names = ["front"]
                devices.audio = audio
                client.start(1)
                assert release(client) == {"session": 1, "error": "silent"}
                assert devices.listings == (0 if choice == "auto" and audio else 1)
                assert not devices.clips


def test_failed_listing_records_the_default_source():
    with sidecar("all") as (client, devices):
        devices.names = None
        devices.audio = VOICE
        client.start(1)
        assert release(client) == {"session": 1, "text": "heard", "run": ANY}
        assert devices.listings == 1
        assert devices.targets == [None]
        assert devices.clips == [VOICE]


def test_microphone_connected_later_is_recorded():
    with sidecar("all") as (client, devices):
        client.start(1)
        assert release(client) == {"session": 1, "error": "no microphone"}
        devices.names = ["front"]
        devices.audio = VOICE
        client.start(2)
        assert release(client, 2) == {"session": 2, "text": "heard", "run": ANY}
        assert devices.targets == ["front"]
        assert devices.clips == [VOICE]


def test_auto_checks_the_default_before_recording_when_a_source_is_off():
    with sidecar("auto", ["rear"]) as (client, devices):
        devices.names = ["front", "rear"]
        devices.audio = VOICE
        client.start(1)
        assert devices.opened.wait(3)
        assert release(client) == {"session": 1, "text": "heard", "run": ANY}
        assert devices.targets == [None]
        assert devices.listings == 1


def test_auto_released_during_the_default_check_never_opens_the_microphone():
    with sidecar("auto", ["rear"]) as (client, devices):
        devices.names = ["front"]
        released = threading.Event()

        def slow_listing(*args, **kwargs):
            assert released.wait(3), "press blocked on the listing"
            return devices.dump(*args, **kwargs)

        with patch("subprocess.run", slow_listing), contextlib.redirect_stdout(io.StringIO()) as output:
            client.start(1)
            client.stop(1, True)
            released.set()
            assert client.releasing.completed.wait(3)
        assert not devices.targets
        assert json.loads(output.getvalue()) == {"session": 1, "error": "silent"}


def load_tests(loader, tests, pattern):
    for test in (test_no_microphone_reply, test_silent_microphone_is_not_missing,
                 test_failed_listing_records_the_default_source, test_microphone_connected_later_is_recorded,
                 test_auto_checks_the_default_before_recording_when_a_source_is_off,
                 test_auto_released_during_the_default_check_never_opens_the_microphone):
        tests.addTest(unittest.FunctionTestCase(test))
    return tests

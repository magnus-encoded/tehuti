#!/usr/bin/env python3
"""Capture on core commands; return transcription without delivering input."""
from difflib import SequenceMatcher
from pathlib import Path
import array
import copy
import queue
import json
import os
import re
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import wave
import unicodedata

if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import device
import tinyasr

DEFAULT_LANGUAGE = "en"
MAX_HOTWORD_TOKENS = 64
MAX_LINE = 65536
MAX_AUDIO_SECONDS = 60
INTERIM_BYTES = 16000 * 2
SILENCE_PEAK = 64
TARGET_PEAK = 16384
MAX_GAIN = 32
GPU_DEADLINE_SECONDS = 3
MAX_PENDING_FINALS = 4
INTERIM_WINDOW_BYTES = 16000 * 2 * 5
DEFAULT_SPEECH_TAIL_MS = 150
MAX_SPEECH_TAIL_MS = MAX_AUDIO_SECONDS * 1000
PAREC_LATENCY_MSEC = 50
RECORDER_PROBE_TIMEOUT_SECONDS = 10
MAX_RECORDER_ERROR_CHARS = 200
_UNSET = object()


VERB_LOCALES = set(Path(__file__).with_name("verb-locales.txt").read_text().split())
MIN_VERB_SOUND_SIMILARITY = 0.85


def match_verb(text, verbs):
    """Match the first word; equal scores keep registration order."""
    def sound(word):
        word = unicodedata.normalize("NFD", word.casefold())
        return "".join(c for c in word if c.isalnum()).translate(
            str.maketrans({"c": "k", "q": "k", "æ": "e", "ø": "o"}))

    parts = text.lstrip().split(maxsplit=1)
    if len(parts) != 2 or not (remainder := parts[1].lstrip(" \t\r\n,.:;!?")):
        return None
    heard = sound(parts[0])
    best, score = None, MIN_VERB_SOUND_SIMILARITY
    for verb in verbs:
        word = sound(verb if isinstance(verb, str) else verb["word"])
        if not word or (heard != word and
                        (heard.startswith(word) or min(len(heard), len(word)) < 5)):
            continue
        similarity = SequenceMatcher(None, heard, word, autojunk=False).ratio()
        if similarity >= MIN_VERB_SOUND_SIMILARITY and (best is None or similarity > score):
            best, score = (verb, remainder), similarity
    return best


def valid_verbs(verbs):
    if not isinstance(verbs, list):
        return False
    for verb in verbs:
        word = verb if isinstance(verb, str) else verb.get("word") if isinstance(verb, dict) else None
        if not isinstance(word, str) or not word.isalpha() or len(word) > 32:
            return False
        if isinstance(verb, dict):
            if (set(verb) - {"word", "locale", "hints"} or verb.get("locale") not in VERB_LOCALES
                    or not isinstance(verb.get("hints", []), list) or len(verb.get("hints", [])) > 16
                    or any(not isinstance(hint, str) or "\0" in hint for hint in verb.get("hints", []))):
                return False
    return True


HALLUCINATION = re.compile(
    r"(thank you|thanks)( so much| very much)?( for watching| for listening)?"
    r"( and)?( (bye|goodbye|bye bye|see you))*|(bye|goodbye|bye bye)( bye)*"
    r"|you|please subscribe.*|(like and )?subscribe.*"
    r"|see you (next time|in the next video)|subtitles by .*"
    r"|(amara|transcription by) .*|the end"
)


LOOP_MIN_REPEATS = 8
LOOP_MAX_PHRASE = 3
LOOP_MIN_SHARE = 0.6


def repetition_loop(words):
    """True when one word or short phrase repeats LOOP_MIN_REPEATS+ times in a row
    and those repeats make up most of the words."""
    words = [word for word in (re.sub(r"\W", "", w.lower()) for w in words) if word]
    for size in range(1, LOOP_MAX_PHRASE + 1):
        start = 0
        while start + size * LOOP_MIN_REPEATS <= len(words):
            unit = words[start:start + size]
            end = start + size
            while words[end:end + size] == unit:
                end += size
            repeats = (end - start) // size
            if repeats >= LOOP_MIN_REPEATS and (end - start) / len(words) >= LOOP_MIN_SHARE:
                return True
            start += 1
    return False


def transcript(segments):
    text = " ".join(
        segment.text.strip() for segment in segments
        if not (segment.no_speech_prob > 0.6 and segment.avg_logprob < -1.0)
    ).strip()
    normalized = " ".join(re.sub(r"[.!?,'\"]", "", text.lower()).replace("-", " ").split())
    if HALLUCINATION.fullmatch(normalized):
        return ""
    if repetition_loop(normalized.split()):
        log(f"dropped repetition-loop transcript ({len(normalized.split())} words): {text[:60]!r}")
        return ""
    return text


def until(segments, abort):
    """Segments, ending early once abort is set (the decode is lazy)."""
    for segment in segments:
        if abort is not None and abort.is_set():
            return
        yield segment


def peak(audio):
    samples = memoryview(audio[:len(audio) - len(audio) % 2]).cast("h")
    return max((abs(sample) for sample in samples), default=0)


def normalise(audio, raw_peak):
    if raw_peak <= SILENCE_PEAK or raw_peak >= TARGET_PEAK:
        return audio
    gain = min(TARGET_PEAK / raw_peak, MAX_GAIN)
    samples = memoryview(audio[:len(audio) - len(audio) % 2]).cast("h")
    return array.array(
        "h", (max(-32768, min(32767, round(sample * gain))) for sample in samples),
    ).tobytes()


def reply(value):
    print(json.dumps(value), flush=True)


def log(message, private=False, level="INFO"):
    line = f"{level} speech: {message}\n"
    try:
        with open(os.environ.get("TEHUTI_LOG_FILE", "/tmp/tehuti.log"), "a") as output:
            output.write(line)
    except OSError as error:
        if not private:
            sys.stderr.write(line)
        print(f"speech log failed: {error}", file=sys.stderr, flush=True)


def capture_sources(listing):
    names = []
    for node in listing:
        if node.get("type") != "PipeWire:Interface:Node":
            continue
        properties = node.get("info", {}).get("props", {})
        name = properties.get("node.name")
        if (properties.get("media.class") == "Audio/Source"
                and properties.get("device.class") != "monitor"
                and isinstance(name, str) and name and not name.endswith(".monitor")):
            if name not in names:
                names.append(name)
    return names


def default_source(listing):
    """The node name PipeWire's metadata names as the default capture source, if it says."""
    for node in listing:
        if node.get("type") != "PipeWire:Interface:Metadata":
            continue
        for entry in node.get("metadata", []):
            if entry.get("key") == "default.audio.source":
                value = entry.get("value")
                name = value.get("name") if isinstance(value, dict) else value
                if isinstance(name, str) and name:
                    return name
    return None


def chosen_source():
    """The microphone picked in Tehuti's settings: "all", "auto", a node name, or None."""
    root = os.environ.get("XDG_CONFIG_HOME") or os.path.join(os.path.expanduser("~"), ".config")
    try:
        with open(os.path.join(root, "tehuti", "speech-source"), encoding="utf-8") as choice:
            return choice.readline().strip() or None
    except OSError:
        return None


def disabled_sources():
    """Microphone node names turned off in Tehuti's settings; never recorded, also under "all"."""
    root = os.environ.get("XDG_CONFIG_HOME") or os.path.join(os.path.expanduser("~"), ".config")
    try:
        with open(os.path.join(root, "tehuti", "microphones-disabled.json"), encoding="utf-8") as saved:
            names = json.load(saved)
    except (OSError, ValueError):
        return set()
    return {name for name in names if isinstance(name, str)} if isinstance(names, list) else set()


def program_failure(program, error):
    if isinstance(error, FileNotFoundError):
        return f"{program} not found"
    if isinstance(error, (TimeoutError, subprocess.TimeoutExpired)):
        detail = f" ({first_line(str(error))})" if isinstance(error, TimeoutError) and str(error) else ""
        return f"{program} timed out{detail}"
    if isinstance(error, (ValueError, KeyError, TypeError, AttributeError)):
        return f"{program}: unreadable reply"
    if isinstance(error, subprocess.CalledProcessError):
        line = first_line(error.stderr)
        return f"{program} failed (exit {error.returncode})" + (f": {line}" if line else "")
    return f"{program} failed: {first_line(str(error))}"


def first_line(text):
    if isinstance(text, (bytes, bytearray)):
        text = text.decode("utf-8", errors="replace")
    return next((line.strip()[:MAX_RECORDER_ERROR_CHARS] for line in (text or "").splitlines()
                 if line.strip()), "")


def report_failure(reason):
    log(reason, level="WARN")
    if os.environ.get("TEHUTI_PROGRAM_NOTICES") == "1":
        reply({"warning": "program failed", "reason": reason})


def source_listing():
    try:
        listing = subprocess.run(
            ["pw-dump"],
            capture_output=True, check=True, timeout=2,
        ).stdout
        dump = json.loads(listing)
        if not isinstance(dump, list):
            raise ValueError("expected a PipeWire node list")
        return capture_sources(dump), default_source(dump)
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, AttributeError) as error:
        report_failure(program_failure("pw-dump", error))
        return None


def source_settings():
    pinned = os.environ.get("TEHUTI_SPEECH_SOURCE")
    if pinned:
        return pinned, None, set()
    return None, chosen_source(), disabled_sources()


def list_sources(missing=None, settings=None, take=None):
    pinned, choice, off = settings or source_settings()
    if pinned:
        return [pinned]
    if choice == "auto" and not off:
        return [None]
    listing = source_listing()
    if listing is None:
        if off and take is not None:
            take.listing_failed = True
        return [] if off else [None]
    names, default = listing
    enabled = [name for name in names if name not in off]
    if choice == "auto":
        return [None] if default in enabled else []
    if choice in enabled:
        return [choice]
    if enabled and missing is not None and choice not in (None, "all") and choice not in off:
        missing(choice)
    return enabled


REMOTE_FINAL_SECONDS = 30
REMOTE_INTERIM_SECONDS = 3
MAX_REMOTE_REPLY = 65536


def remote_sockets():
    """Language to absolute remote socket path, from `[remote]` in speech.toml.

    Entries with a bad language code or a path that is not absolute after expansion are
    skipped with a warning."""
    root = os.environ.get("XDG_CONFIG_HOME") or os.path.join(os.path.expanduser("~"), ".config")
    try:
        import tomllib
        with open(os.path.join(root, "tehuti", "speech.toml"), "rb") as saved:
            table = tomllib.load(saved).get("remote", {})
    except (OSError, ValueError):
        return {}
    if not isinstance(table, dict):
        return {}
    sockets = {}
    for language, path in table.items():
        expanded = os.path.expandvars(path) if isinstance(path, str) else ""
        if not re.fullmatch(r"[a-z]{2,8}", language):
            log(f"speech.toml: remote language {language!r} skipped", level="WARN")
        elif not os.path.isabs(expanded) or "$" in expanded:
            log(f"speech.toml: remote path for {language} is not absolute; skipped", level="WARN")
        else:
            sockets[language] = expanded
    return sockets


def remote_routes():
    return {} if saved_location() == "local" else remote_sockets()


def saved_location():
    root = os.environ.get("XDG_CONFIG_HOME") or os.path.join(os.path.expanduser("~"), ".config")
    try:
        with open(os.path.join(root, "tehuti", "speech-location"), encoding="utf-8") as saved:
            return saved.read().strip()
    except (OSError, ValueError):
        return ""


def remote_transcribe(path, audio, prompt, final, abort=None):
    """Text from a remote transcription socket within one total deadline.

    Raises on error, busy, a bad or oversized reply, or the deadline."""
    deadline = time.monotonic() + (REMOTE_FINAL_SECONDS if final else REMOTE_INTERIM_SECONDS)

    def remaining():
        left = deadline - time.monotonic()
        if left <= 0 or (abort is not None and abort.is_set()):
            raise TimeoutError("remote transcription deadline")
        return left

    request = (b"G" if final else b"J") + prompt.encode("utf-8") + b"\0" + audio
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(remaining())
        connection.connect(path)
        connection.setblocking(False)
        sent = 0
        while sent < len(request):
            _, writable, _ = select.select([], [connection], [], min(remaining(), 0.25))
            if writable:
                try:
                    sent += connection.send(request[sent:sent + 65536])
                except BlockingIOError:
                    pass
        connection.shutdown(socket.SHUT_WR)
        data = bytearray()
        while True:
            readable, _, _ = select.select([connection], [], [], min(remaining(), 0.25))
            if not readable:
                continue
            chunk = connection.recv(4096)
            if not chunk:
                break
            data.extend(chunk)
            if len(data) > MAX_REMOTE_REPLY:
                raise ValueError("remote reply too large")
    remaining()
    answer = json.loads(bytes(data))
    if not isinstance(answer, dict):
        raise ValueError("remote reply is not an object")
    if answer.get("busy"):
        raise RuntimeError("busy")
    if isinstance(answer.get("text"), str):
        return answer["text"]
    if isinstance(answer.get("error"), str):
        raise RuntimeError(answer["error"])
    raise ValueError("bad remote reply")


def speech_tails(value):
    tails = {"default": DEFAULT_SPEECH_TAIL_MS}
    if not value:
        return tails
    for entry in value.split(","):
        name, separator, milliseconds = entry.strip().partition("=")
        name, milliseconds = name.strip(), milliseconds.strip()
        if (not separator or not name or not milliseconds.isascii()
                or not milliseconds.isdecimal() or len(milliseconds) > 5
                or int(milliseconds) > MAX_SPEECH_TAIL_MS):
            print("WARNING speech: invalid TEHUTI_SPEECH_TAIL_MS entry; using fallback",
                  file=sys.stderr, flush=True)
            tails.pop(name, None)
            continue
        tails[name] = int(milliseconds)
    tails.setdefault("default", DEFAULT_SPEECH_TAIL_MS)
    return tails


class Recorder:
    def __init__(self, program, command_builder):
        self.program = program
        self._command_builder = command_builder

    def command(self, source):
        return self._command_builder(source)


def pw_record_command(source):
    target = [] if source is None else ["--target", source]
    return ["pw-record", *target, "--raw", "--format", "s16", "--rate", "16000", "--channels", "1", "-"]


def parec_command(source):
    device = [] if source is None else [f"--device={source}"]
    return [
        "parec", *device, "--raw", "--format=s16le", "--rate=16000", "--channels=1",
        f"--latency-msec={PAREC_LATENCY_MSEC}",
    ]


PW_RECORD = Recorder("pw-record", pw_record_command)
PAREC = Recorder("parec", parec_command)
SAMPLE_DIR = Path(__file__).resolve().with_name("samples")


def sample_files():
    try:
        manifest = json.loads((SAMPLE_DIR / "samples.json").read_text(encoding="utf-8"))
        return {entry["name"]: entry["file"] for entry in manifest["samples"]
                if re.fullmatch(r"[a-z0-9-]+", entry["name"])
                and re.fullmatch(r"[a-z0-9-]+\.wav", entry["file"])}
    except (OSError, ValueError, KeyError, TypeError):
        return {}


SAMPLE_FILES = sample_files()


def sample_command(name):
    return [sys.executable, SAMPLE_DIR / "play.py", SAMPLE_DIR / SAMPLE_FILES[name]]


SAMPLE_RECORDER = Recorder("play.py", sample_command)


def last_error_line(text, limit=MAX_RECORDER_ERROR_CHARS):
    if isinstance(text, (bytes, bytearray)):
        text = text.decode("utf-8", errors="replace")
    lines = [line.strip() for line in str(text).splitlines() if line.strip()]
    return lines[-1][:limit] if lines else ""


def probe_pw_record():
    try:
        result = subprocess.run(
            ["pw-record", "--help"],
            capture_output=True, text=True, errors="replace",
            timeout=RECORDER_PROBE_TIMEOUT_SECONDS,
        )
    except FileNotFoundError:
        return "missing", None
    except subprocess.TimeoutExpired:
        return "failed", f"pw-record --help timed out after {RECORDER_PROBE_TIMEOUT_SECONDS}s"
    except (OSError, subprocess.SubprocessError) as error:
        detail = last_error_line(error)
        message = f"pw-record --help failed: {detail}" if detail else "pw-record --help failed"
        return "failed", message
    if result.returncode != 0:
        detail = last_error_line(result.stderr or "") or last_error_line(result.stdout or "")
        message = f"pw-record --help failed (exit {result.returncode})"
        if detail:
            message += f": {detail}"
        return "failed", message
    help_text = (result.stdout or "") + "\n" + (result.stderr or "")
    if re.search(r"(?:^|[\s,])--raw(?=$|[\s,=])", help_text) is not None:
        return "supported", None
    return "unsupported", None


def _choose_recorder():
    status, probe_error = probe_pw_record()
    if status == "supported":
        return PW_RECORD, (("INFO", "recorder: pw-record"),)
    notes = [("WARN", probe_error)] if probe_error else []
    if shutil.which("parec") is not None:
        notes.append(("INFO", "recorder: parec"))
        return PAREC, tuple(notes)
    if status == "failed":
        notes.append(("WARN", "recorder: pw-record (probe failed and parec is not installed)"))
        return PW_RECORD, tuple(notes)
    if status == "missing":
        notes.append(("WARN", "recorder: none (neither pw-record nor parec is installed)"))
    else:
        notes.append(("WARN", "recorder: none (pw-record lacks --raw and parec is not installed)"))
    return None, tuple(notes)


def _log_recorder_notes(notes, log_fn=log):
    for level, message in notes:
        if level == "INFO":
            log_fn(message)
        else:
            log_fn(message, level=level)


def select_recorder(log_fn=None):
    recorder, notes = _choose_recorder()
    if log_fn is not None:
        _log_recorder_notes(notes, log_fn)
    return recorder


def log_recorder_failure(recording):
    if recording.timed_out:
        reason = program_failure(recording.program, TimeoutError())
    elif recording.returncode:
        reason = program_failure(recording.program, subprocess.CalledProcessError(
            recording.returncode, recording.program, stderr=recording.stderr_first))
    else:
        reason = program_failure(recording.program, ValueError())
    report_failure(reason)


class Recording:
    def __init__(self, source, process, program="pw-record"):
        self.source = source
        self.process = process
        self.program = program
        self.audio = bytearray()
        self.peak = 0
        self.scanned = 0
        self.reader = None
        self.stderr_reader = None
        self.stderr_first = b""
        self.timed_out = False
        self.stopped_by_sidecar = False
        self.returncode = None

    def extend(self, chunk):
        self.audio.extend(chunk)
        whole = len(self.audio) - len(self.audio) % 2
        self.peak = max(self.peak, peak(self.audio[self.scanned:whole]))
        self.scanned = whole

    def failed(self):
        if self.timed_out or len(self.audio) % 2:
            return True
        if self.stopped_by_sidecar and self.returncode in (0, 1, -signal.SIGINT, 130):
            return False
        return not self.audio or bool(self.returncode)

    def heard(self):
        return self.peak > SILENCE_PEAK


class Take:
    """One push-to-talk, recorded from every source at once."""
    def __init__(self, session, prompt="", language=DEFAULT_LANGUAGE, remote=None, verbs=()):
        self.verbs = list(verbs)
        self.verb_locale = None
        self.remote = remote  # the backend, resolved once: a socket path, else the local model
        self.session = session
        self.prompt = prompt
        self.language = language
        self.recordings = []
        self.check_empty_default = False
        self.default_check = None
        self.start_lock = threading.Lock()
        self.released_before_capture = False
        self.recorder_failed = False
        self.listing_failed = False
        self.start_failures = []
        self.completed = threading.Event()
        self.cancelled = threading.Event()
        self.interim_abort = threading.Event()
        self.worker = None
        self.stopped = time.monotonic()
        self.decode_path = None
        self.backend = None  # set only by a session that reached a decoder
        self.queued = 0.0
        self.decoded = 0.0
        self.audio_seconds = 0.0
        self.retried = False

    def poll(self):
        if any(r.process.poll() is None for r in self.recordings):
            return None
        return 0


def choose(recordings):
    """The recording with the strongest signal; ties keep listing order."""
    return max(recordings, key=lambda r: r.peak)


class Speech:
    def __init__(self, model, sources=None, remotes=None, clock=time.monotonic,
                 cpu_factory=None, gpu_deadline=GPU_DEADLINE_SECONDS, recorder=_UNSET,
                 compute_type=None):
        self.cpu_factory = cpu_factory
        self.cpu = None
        self.cpu_lock = threading.Lock()
        self.gpu_deadline = gpu_deadline
        self.clock = clock
        self.model = model
        self.compute_type = compute_type or (
            "tinyasr_int4" if isinstance(model, tinyasr.Model) else "whisper_int8")
        self.remotes = remote_routes if remotes is None else remotes
        self.hotwords = ""
        self.warned_missing = False
        self.sources = sources
        self.tails = speech_tails(os.environ.get("TEHUTI_SPEECH_TAIL_MS"))
        if recorder is _UNSET:
            self.recorder, self._recorder_notes = _choose_recorder()
        else:
            self.recorder = recorder
            self._recorder_notes = ()
        self.releasing = None
        self.capture = None
        self.session = None
        self.transcriptions = threading.BoundedSemaphore(MAX_PENDING_FINALS)
        # One scheduler owns the model, which runs one decode at a time. No interim starts
        # while a final is pending, so a final waits for at most one windowed interim decode.
        self.schedule = threading.Condition()
        self.decoding = False
        self.finals_pending = 0
        self.remote_failures = {}
        self.interims = threading.BoundedSemaphore(1)

    def warm(self):
        """Run every decode the first take uses, so its kernels load before "ready".

        Silence never reaches the decoder, so the pass forces one past the no-speech
        gates, at the beam widths of finals (5) and interims (1), plus the VAD path.
        A failed warm-up is logged and startup carries on: the first take is then
        slow, never lost."""
        try:
            self._warm()
        except Exception as error:
            log(f"speech warm-up failed, first take will be slow: {error!r}", level="WARNING")

    def _warm(self):
        tone = b"".join(int(8000 * ((i % 40) / 20 - 1)).to_bytes(2, "little", signed=True)
                        for i in range(16000))
        self.transcribe_audio(tone, retry=False)
        for beam_size in (5, 1):
            with tempfile.NamedTemporaryFile(suffix=".wav") as recording:
                with wave.open(recording.name, "wb") as output:
                    output.setnchannels(1)
                    output.setsampwidth(2)
                    output.setframerate(16000)
                    output.writeframes(tone)
                segments, _ = self.model.transcribe(
                    recording.name, beam_size=beam_size, language=DEFAULT_LANGUAGE,
                    vad_filter=False, temperature=0, no_speech_threshold=None,
                    log_prob_threshold=None, condition_on_previous_text=False)
                list(segments)

    def set_vocabulary(self, vocabulary):
        tiny = isinstance(self.model, tinyasr.Model)
        words, seen = [], set()
        for word in vocabulary:
            word = " ".join(word.split())
            folded = word.casefold()
            if not word or folded in seen:
                continue
            seen.add(folded)
            if tiny:
                words.append(word)
                continue
            if folded in {"type", "invoke", "open", "launch", "new", "switch", "close", "focus"}:
                continue
            candidate = ", ".join([*words, word])
            if len(self.model.hf_tokenizer.encode(" " + candidate, add_special_tokens=False).ids) <= MAX_HOTWORD_TOKENS:
                words.append(word)
        self.hotwords = ", ".join(words)

    def warn_missing_source(self, name):
        if self.warned_missing:
            return
        self.warned_missing = True
        log(f"saved source {name} is missing; capturing from the other sources", level="WARN")
        reply({"warning": "source missing"})

    def cancel_tail(self):
        if self.releasing is not None:
            self.releasing.cancelled.set()
            if self.releasing.recordings:
                self.releasing.worker.join()
            self.releasing = None

    def start(self, session, prompt="", language=DEFAULT_LANGUAGE, verbs=(), sample=_UNSET):
        if sample is not _UNSET and (not isinstance(sample, str) or sample not in SAMPLE_FILES):
            reply({"session": session, "error": "unknown sample"})
            return
        self.cancel_tail()
        if self.capture is not None:
            return
        take = Take(session, prompt, language, self.remotes().get(language), verbs)
        self.capture = take
        self.session = session
        if sample is not _UNSET:
            self.record(take, [sample], SAMPLE_RECORDER)
            return
        if self.recorder is None:
            take.recorder_failed = True
            return
        if self.sources is not None:
            self.record(take, self.sources(), self.recorder)
            return
        settings = source_settings()
        _, choice, off = settings
        if choice == "auto" and off:
            take.default_check = threading.Thread(
                target=self.check_default, args=(take, settings), daemon=True,
            )
            take.default_check.start()
            return
        take.check_empty_default = choice == "auto"
        self.record(take, list_sources(self.warn_missing_source, settings, take), self.recorder)

    def check_default(self, take, settings):
        sources = list_sources(settings=settings, take=take)
        with take.start_lock:
            if take.interim_abort.is_set():
                take.released_before_capture = bool(sources)
            else:
                self.record(take, sources, self.recorder)

    def record(self, take, sources, recorder):
        for source in sources:
            try:
                process = subprocess.Popen(
                    recorder.command(source),
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                )
            except OSError as error:
                take.start_failures.append((recorder.program, error))
                continue
            take.recordings.append(Recording(source or "default", process, recorder.program))
        for recording in take.recordings:
            recording.reader = threading.Thread(
                target=self.drain, args=(take.session, take, recording), daemon=True,
            )
            recording.stderr_reader = threading.Thread(
                target=self.drain_stderr, args=(recording,), daemon=True,
            )
            recording.reader.start()
            recording.stderr_reader.start()

    def drain(self, session, take, recording):
        capture = recording.process
        remaining = MAX_AUDIO_SECONDS * 16000 * 2
        next_interim = INTERIM_BYTES
        while remaining:
            chunk = capture.stdout.read1(min(4096, remaining))
            if not chunk:
                break
            remaining -= len(chunk)
            recording.extend(chunk)
            if len(recording.audio) >= next_interim:
                if choose(take.recordings) is recording:
                    self.interim(session, bytes(recording.audio), take)
                next_interim = len(recording.audio) + INTERIM_BYTES
        if remaining == 0 and capture.poll() is None:
            try:
                capture.send_signal(signal.SIGINT)
                recording.stopped_by_sidecar = True
            except OSError:
                pass

    def drain_stderr(self, recording):
        stderr = getattr(recording.process, "stderr", None)
        if stderr is None:
            return
        prefix = bytearray()
        try:
            while True:
                chunk = stderr.read1(4096)
                if not chunk:
                    break
                if len(prefix) < 4096:
                    prefix.extend(chunk[:4096 - len(prefix)])
        except OSError:
            pass
        recording.stderr_first = first_line(prefix)

    def transcribe_audio(self, audio, prompt="", *, retry=True, abort=None, beam_size=5,
                         language=DEFAULT_LANGUAGE, stats=None, hotwords=None,
                         single_pass=False):
        words = self.hotwords if hotwords is None else hotwords
        priming = {"hotwords": words} if words else {}
        if prompt:
            priming["initial_prompt"] = prompt
        raw_peak = peak(audio)
        with tempfile.NamedTemporaryFile(suffix=".wav") as recording:
            with wave.open(recording.name, "wb") as output:
                output.setnchannels(1)
                output.setsampwidth(2)
                output.setframerate(16000)
                output.writeframes(normalise(audio, raw_peak))
            model = self.model
            segments, info = model.transcribe(
                recording.name, beam_size=beam_size, language=language, vad_filter=True,
                # One decoder pass: the default fallback re-samples up to six times.
                **({"temperature": 0, "condition_on_previous_text": False} if single_pass else {}),
                **priming,
                vad_parameters={"threshold": 0.3, "min_speech_duration_ms": 80,
                                "speech_pad_ms": 300},
            )
            text = transcript(until(segments, abort))
            if isinstance(model, tinyasr.Model):
                if info and stats is not None:
                    stats["retried"] = True
                return text
            if text or (abort is not None and abort.is_set()):
                return text
            log(f"VAD returned empty text for clip ({len(audio)} bytes)")
            if not retry or len(audio) < 16000 * 2 * 1.5 or raw_peak <= SILENCE_PEAK * 4:
                return ""
            log("retrying clip without VAD")
            if stats is not None:
                stats["retried"] = True
            segments, _ = self.model.transcribe(
                recording.name, beam_size=5, language=language, vad_filter=False,
                temperature=0, condition_on_previous_text=False,
            )
            return transcript(segments)

    def transcribe_take(self, take, audio, *, final):
        """Transcribe with the backend the take resolved at its start.

        A remote failure falls back to the local model for a final; an interim then yields
        nothing. Local decodes go through the scheduler: finals first, one decode at a time."""
        if take.remote:
            try:
                began = self.clock()
                text = remote_transcribe(take.remote, audio, take.prompt, final,
                                         None if final else take.interim_abort)
                if final:
                    self.remote_failures.pop(take.remote, None)
                    take.backend, take.decoded = "remote", self.clock() - began
                    take.audio_seconds = len(audio) / 32000
                    matched = match_verb(text, take.verbs)
                    if matched and isinstance(matched[0], dict):
                        return self.final_decode(take, audio, first=text)
                return text
            except (OSError, ValueError, RuntimeError, TimeoutError) as error:
                if not final:
                    log(program_failure("remote recogniser", error), level="WARN")
                    return ""
                reason = f"{program_failure('remote recogniser', error)}, using the local model"
                if self.remote_failures.get(take.remote) == reason:
                    log(reason, level="WARN")
                else:
                    self.remote_failures[take.remote] = reason
                    report_failure(reason)
        if final:
            return self.final_decode(take, audio)
        with self.schedule:
            if self.finals_pending or self.decoding:
                return ""
            self.decoding = True
        try:
            return self.transcribe_audio(audio[-INTERIM_WINDOW_BYTES:], take.prompt, retry=False,
                                         abort=take.interim_abort, beam_size=1, single_pass=True,
                                         language=take.language)
        finally:
            with self.schedule:
                self.decoding = False
                self.schedule.notify_all()

    def final_decode(self, take, audio, first=None):
        if self.cpu_factory is None:
            return self.scheduled_final_decode(take, audio, first)
        results = queue.Queue()
        abandoned = threading.Event()
        hotwords = self.hotwords

        def decode(path):
            attempt = copy.copy(take)
            try:
                decoder = self
                if path == "cpu":
                    with self.cpu_lock:
                        if self.cpu is None:
                            self.cpu = Speech(self.cpu_factory(), remotes=dict, clock=self.clock,
                                              recorder=self.recorder)
                        decoder = self.cpu
                text = decoder.scheduled_final_decode(attempt, audio, first, abandoned, hotwords)
                results.put((attempt, text, None, path))
            except Exception as error:
                results.put((attempt, None, error, path))

        threading.Thread(target=decode, args=("cuda",), daemon=True).start()
        remaining = max(0, take.stopped + self.gpu_deadline - self.clock())
        try:
            result = results.get(timeout=remaining)
        except queue.Empty:
            result = None
        if result is None or result[2] is not None:
            threading.Thread(target=decode, args=("cpu",), daemon=True).start()
            errors = 1 if result is not None else 0
            while True:
                result = results.get()
                if result[2] is None:
                    break
                errors += 1
                if errors == 2:
                    abandoned.set()
                    raise result[2]
        abandoned.set()
        attempt, text, _, path = result
        for field in ("backend", "queued", "decoded", "audio_seconds", "retried", "verb_locale"):
            setattr(take, field, getattr(attempt, field))
        take.decode_path = path
        return text

    def scheduled_final_decode(self, take, audio, first=None, abandoned=None, hotwords=None):
        asked = self.clock()
        with self.schedule:
            self.finals_pending += 1
            while self.decoding:
                if abandoned is not None and abandoned.is_set():
                    self.finals_pending -= 1
                    return ""
                self.schedule.wait(timeout=0.05)
            if abandoned is not None and abandoned.is_set():
                self.finals_pending -= 1
                return ""
            self.decoding = True
        began = self.clock()
        stats = {}
        take.backend = take.backend or "local"
        take.queued = began - asked
        take.audio_seconds = len(audio) / 32000
        try:
            text = first if first is not None else self.transcribe_audio(
                audio, take.prompt, language=take.language, stats=stats, hotwords=hotwords)
            matched = match_verb(text, take.verbs)
            if not matched or isinstance(matched[0], str) or take.cancelled.is_set():
                return text
            verb = matched[0]
            take.verb_locale = verb["locale"]
            hints = ", ".join([verb["word"], *verb.get("hints", [])])
            try:
                decoded = self.transcribe_audio(audio, hints, language=verb["locale"],
                                                retry=False, hotwords=hints)
                second = match_verb(decoded, [verb])
                return verb["word"] + " " + second[1] if second else text
            except Exception as error:
                log(f"verb locale decode failed ({error}); using session transcript", level="WARN")
                return text
        finally:
            take.decoded += self.clock() - began
            take.retried = bool(stats)
            with self.schedule:
                self.decoding = False
                self.finals_pending -= 1
                self.schedule.notify_all()

    def interim(self, session, audio, capture):
        if not self.interims.acquire(blocking=False):
            return

        def finish():
            try:
                if self.capture is not capture or peak(audio) <= SILENCE_PEAK:
                    return
                text = self.transcribe_take(capture, audio, final=False)
                if self.capture is capture and not capture.interim_abort.is_set() and text:
                    reply({"session": session, "interim": text})
            except Exception as error:
                print(f"interim transcription failed: {error}", file=sys.stderr)
            finally:
                self.interims.release()

        threading.Thread(target=finish, daemon=True).start()

    def stop(self, session, transcribe):
        if (not transcribe and self.releasing is not None
                and session == self.releasing.session):
            self.cancel_tail()
        if self.capture is None or session != self.session:
            return
        take = self.capture
        with take.start_lock:
            take.interim_abort.set()
            self.capture = self.session = None
        take.stopped = self.clock()
        if transcribe:
            self.cancel_tail()
            self.releasing = take
            take.worker = threading.Thread(
                target=self.finish_take, args=(take, True), daemon=True,
            )
            take.worker.start()
        else:
            self.finish_take(take, False)

    def finish_recordings(self, take, transcribe):
        released = self.clock()
        if transcribe and take.default_check is not None:
            take.default_check.join()
        recordings = sorted(take.recordings,
                            key=lambda r: self.tails.get(r.source, self.tails["default"]))
        for recording in recordings:
            if recording.process.poll() is not None:
                continue
            tail = self.tails.get(recording.source, self.tails["default"]) / 1000
            if transcribe:
                take.cancelled.wait(max(0, released + tail - self.clock()))
            if recording.process.poll() is None:
                try:
                    recording.process.send_signal(signal.SIGINT)
                    recording.stopped_by_sidecar = True
                except OSError:
                    pass
        for recording in take.recordings:
            try:
                recording.returncode = recording.process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                recording.timed_out = True
                recording.process.kill()
                recording.returncode = recording.process.wait()
        finished = []
        for recording in take.recordings:
            recording.reader.join(timeout=3)
            if recording.stderr_reader is not None:
                recording.stderr_reader.join(timeout=3)
            recording.process.stdout.close()
            stderr = getattr(recording.process, "stderr", None)
            if stderr is not None:
                stderr.close()
            if not recording.reader.is_alive():
                finished.append(recording)
        return finished

    def transcript_message(self, take, text):
        if take.backend == "remote":
            engine, compute = "remote", "unknown"
        else:
            engine, compute = self.compute_type.split("_", 1)
            if take.decode_path == "cpu":
                compute = device.CPU_TYPE
        if os.environ.get("TEHUTI_SPEECH_RUN_DETAILS") != "1":
            return {"text": text}
        return {"text": text, "run": {
            "engine": engine,
            "location": take.backend,
            "compute": compute,
            "decode_ms": round(take.decoded * 1000),
            "fallback": bool(take.remote) and take.backend == "local",
        }}

    def answer(self, take, value):
        session = take.session
        reply({"session": session, **value})
        if take.backend is None:
            detail = "no decode"
        else:
            detail = (f"backend {take.backend}, audio {take.audio_seconds:.1f}s, "
                      f"queue wait {take.queued:.2f}s, decode {take.decoded:.2f}s, "
                      f"retry {'yes' if take.retried else 'no'}")
            if take.decode_path:
                detail += f", decode path {take.decode_path}"
            if take.verb_locale:
                detail += f", verb locale {take.verb_locale}, verb backend local"
        log(f"session {session}: language {take.language}, {detail}, "
            f"stop to reply {self.clock() - take.stopped:.2f}s")
        take.completed.set()

    def finish_take(self, take, transcribe):
        finished = self.finish_recordings(take, transcribe)
        failed = [recording for recording in finished if recording.failed()]
        working = [recording for recording in finished if recording.heard() or not recording.failed()]

        def log_failures():
            if take.recorder_failed:
                report_failure("No supported recorder. Install pw-record with --raw or parec.")
            for recording in failed:
                log_recorder_failure(recording)
            for program, error in take.start_failures:
                report_failure(program_failure(program, error))

        if not transcribe or take.cancelled.is_set():
            log_failures()
            return

        if not take.recordings:
            log_failures()
            if take.recorder_failed or take.start_failures or take.listing_failed:
                self.answer(take, {"error": "recorder failed"})
            elif take.released_before_capture:
                self.answer(take, {"error": "silent"})
            else:
                self.answer(take, {"error": "no microphone"})
            return
        if not finished:
            log_failures()
            self.answer(take, {"error": "capture did not finish"})
            return
        check_default = take.check_empty_default and not failed and not any(r.audio for r in finished)
        if not working and not check_default:
            log_failures()
            self.answer(take, {"error": "recorder failed"})
            return
        if not self.transcriptions.acquire(blocking=False):
            log_failures()
            self.answer(take, {"error": "busy"})
            return

        threading.Thread(target=self.transcribe_recordings,
                         args=(take, working, check_default, log_failures), daemon=True).start()

    def transcribe_recordings(self, take, working, check_default, log_failures):
        try:
            if check_default:
                listing = source_listing()
                log_failures()
                if take.cancelled.is_set():
                    return
                if listing is None:
                    self.answer(take, {"error": "recorder failed"})
                elif not listing[0]:
                    self.answer(take, {"error": "no microphone"})
                else:
                    self.answer(take, {"error": "silent" if working else "recorder failed"})
                return
            winner = choose(working)
            log(f"session {take.session}: source {winner.source}, "
                f"{len(winner.audio)} bytes, peak {winner.peak}", private=True)
            log_failures()
            if winner.peak <= SILENCE_PEAK:
                self.answer(take, {"error": "silent"})
                return
            text = self.transcribe_take(take, bytes(winner.audio[:winner.scanned]), final=True)
            self.answer(take, self.transcript_message(take, text))
        except Exception as error:
            print(f"speech transcription failed: {error}", file=sys.stderr)
            self.answer(take, {"error": str(error)})
        finally:
            self.transcriptions.release()

    def close(self):
        self.cancel_tail()
        if self.capture is not None:
            self.stop(self.session, False)


def ready_reply(device):
    ready = {"ready": True}
    if device is not None:
        ready["device"], ready["compute_type"] = device
        if (ready["compute_type"].startswith("whisper_") and ready["device"] == "cpu"
                and os.environ.get("TEHUTI_SPEECH_DEVICE") == "cpu"):
            ready["cpu_forced"] = True
    reply(ready)


def run(stream, speech, device=None, on_ready=None):
    if isinstance(speech, Speech) and speech._recorder_notes:
        _log_recorder_notes(speech._recorder_notes)
        speech._recorder_notes = ()
    ready_reply(device)
    if on_ready:
        on_ready()
    try:
        while True:
            line = stream.readline(MAX_LINE + 1)
            if not line:
                break
            if len(line) > MAX_LINE or not line.endswith("\n"):
                raise ValueError("speech command exceeds line limit")
            command = json.loads(line)
            if (isinstance(command, dict) and command
                    and not {"start", "stop", "transcribe", "vocabulary"}.intersection(command)):
                log("unknown speech command ignored")
                continue
            if (isinstance(command, dict) and "start" in command
                    and set(command) <= {"start", "prompt", "language", "verbs", "sample"}
                    and type(command["start"]) is int and command["start"] >= 0
                    and isinstance(command.get("prompt", ""), str) and "\0" not in command.get("prompt", "")
                    and isinstance(command.get("language", DEFAULT_LANGUAGE), str)
                    and re.fullmatch(r"[a-z]{2,8}", command.get("language", DEFAULT_LANGUAGE))
                    and valid_verbs(command.get("verbs", []))):
                speech.start(command["start"], " ".join(command.get("prompt", "").split()[:100]),
                             command.get("language", DEFAULT_LANGUAGE),
                             **{key: command[key] for key in ("verbs", "sample") if key in command})
            elif (set(command) == {"stop", "transcribe"}
                  and type(command["stop"]) is int and command["stop"] >= 0
                  and type(command["transcribe"]) is bool):
                speech.stop(command["stop"], command["transcribe"])
            elif (set(command) == {"vocabulary"} and isinstance(command["vocabulary"], list)
                  and all(isinstance(word, str) and "\0" not in word
                          for word in command["vocabulary"])):
                speech.set_vocabulary(command["vocabulary"])
            else:
                raise ValueError("invalid speech command")
    finally:
        speech.close()


def whisper():
    choice = device.select(os.environ.get("TEHUTI_SPEECH_MODEL", "small"), log)
    choice.compute_type = "whisper_" + choice.compute_type
    return choice


def cpu_model():
    from faster_whisper import WhisperModel
    return WhisperModel(os.environ.get("TEHUTI_SPEECH_MODEL", "small"),
                        device="cpu", compute_type="int8")


def fallback(error):
    log(f"tinyasr unavailable ({error}), using Whisper", level="WARN")
    reply({"warning": "engine unavailable"})
    return whisper()


def select_engine():
    if os.environ.get("TEHUTI_SPEECH_ENGINE", "whisper") == "tinyasr":
        try:
            model = tinyasr.Model(log)
        except Exception as error:
            return fallback(error)
        log("speech runs on CPU with tinyasr int4")
        return device.Choice("cpu", "tinyasr_int4", model)
    return whisper()


def main(stream):
    device.reexec_with_cuda_libraries()
    choice = select_engine()
    speech = Speech(choice.model, cpu_factory=cpu_model if choice.device == "cuda" else None,
                    recorder=select_recorder(log), compute_type=choice.compute_type)

    preload = choice.model.preload if isinstance(choice.model, tinyasr.Model) else None
    if preload is None:
        speech.warm()
    selected = choice.device, choice.compute_type
    del choice
    run(stream, speech, selected, on_ready=preload)


if __name__ == "__main__":
    def terminate(_signal, _frame):
        raise SystemExit(0)
    signal.signal(signal.SIGTERM, terminate)
    main(sys.stdin)

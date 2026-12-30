import array
import ctypes
import gzip
import hashlib
import json
import os
from pathlib import Path
import platform
import queue
import shutil
import tempfile
import threading
import time
from types import SimpleNamespace
import urllib.request
import wave
import weakref

REVISION = "c2e03f26442ab2e4b9e14c3919a85eede2f86d84"
MODEL_URL = f"https://raw.githubusercontent.com/dkaraush/tinyasr/{REVISION}/models"
ENGLISH = "en-es-it-pt"
NORDIC = "nl-sv-no-da-is-af"
VAD = "silero_vad.onnx"
STARTUP_DOWNLOAD_SECONDS = 90
CHUNK_SIZE = 256 * 1024
DIGESTS = {
    f"{ENGLISH}.tzf.gz": "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20",
    f"{NORDIC}.tzf.gz": "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234",
    f"{VAD}.gz": "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
}
LIBRARY = Path(__file__).resolve().with_name("tinyasr") / "libtinyasr.so"
SILENCE = array.array("f", [0.0]) * 6400


def library():
    if platform.machine() != "x86_64" or ctypes.sizeof(ctypes.c_void_p) != 8:
        raise OSError("tinyasr requires an x86_64 CPU and a 64-bit interpreter")
    api = ctypes.CDLL(str(LIBRARY))

    def bind(name, result, *arguments):
        function = getattr(api, "tinyasr_" + name)
        function.argtypes = arguments
        function.restype = result

    pointer, string, size = ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t
    bind("version", ctypes.c_uint32)
    if api.tinyasr_version() != 10:
        raise OSError("incompatible tinyasr C API")
    bind("load_file", pointer, string, string, string, size)
    bind("free", None, pointer)
    bind("file_new", pointer, pointer, string, ctypes.c_uint32, string, size)
    bind("file_set_context", None, pointer, string, string, string, ctypes.c_float)
    bind("file_push", None, pointer, pointer, size)
    bind("file_finish", None, pointer)
    bind("file_next", string, pointer)
    bind("file_free", None, pointer)
    return api


def verify(source, name):
    digest = hashlib.sha256()
    while chunk := source.read(CHUNK_SIZE):
        digest.update(chunk)
    if digest.hexdigest() != DIGESTS[name]:
        raise ValueError(f"SHA-256 mismatch for {name}")
    source.seek(0)


def remaining(deadline):
    if deadline is None:
        return 30
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise TimeoutError(f"tinyasr download exceeded {STARTUP_DOWNLOAD_SECONDS} seconds")
    return seconds


def fetch(name, partial, deadline):
    with urllib.request.urlopen(f"{MODEL_URL}/{name}", timeout=remaining(deadline)) as response:
        while chunk := response.read(CHUNK_SIZE):
            remaining(deadline)
            if partial.tell() + len(chunk) > 64 * 1024 * 1024:
                raise ValueError(f"oversized model {name}")
            partial.write(chunk)


def fetch_before_deadline(name, partial, deadline):
    result = queue.Queue()

    def worker():
        try:
            fetch(name, partial, deadline)
        except Exception as error:
            result.put(error)
        else:
            result.put(None)

    threading.Thread(target=worker, daemon=True).start()
    try:
        error = result.get(timeout=remaining(deadline))
    except queue.Empty:
        raise TimeoutError(f"tinyasr download exceeded {STARTUP_DOWNLOAD_SECONDS} seconds") from None
    if error:
        raise error


def download(archive, deadline):
    with tempfile.NamedTemporaryFile(dir=archive.parent, delete=False) as partial:
        temporary = Path(partial.name)
        try:
            if deadline is None:
                fetch(archive.name, partial, deadline)
            else:
                fetch_before_deadline(archive.name, partial, deadline)
            partial.seek(0)
            verify(partial, archive.name)
            remaining(deadline)
            temporary.replace(archive)
        finally:
            temporary.unlink(missing_ok=True)


def unpack(cache, directory, name, deadline):
    archive = cache / f"{name}.gz"
    if not archive.exists():
        download(archive, deadline)
    path = directory / name
    with archive.open("rb") as source:
        try:
            verify(source, archive.name)
        except ValueError:
            archive.unlink(missing_ok=True)
            raise
        with gzip.GzipFile(fileobj=source) as compressed, path.open("wb") as output:
            shutil.copyfileobj(compressed, output)
    return os.fsencode(path)


class Model:
    def __init__(self, log):
        self.api = library()
        self.log = log
        self.cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "tehuti" / "tinyasr"
        self.cache.mkdir(parents=True, exist_ok=True)
        self.english = self.load(ENGLISH, time.monotonic() + STARTUP_DOWNLOAD_SECONDS)
        self.nordic = None
        self.loading = threading.Lock()

    def load(self, group, deadline=None):
        error = ctypes.create_string_buffer(512)
        with tempfile.TemporaryDirectory(dir=self.cache) as work:
            model = unpack(self.cache, Path(work), f"{group}.tzf", deadline)
            vad = unpack(self.cache, Path(work), VAD, deadline)
            handle = self.api.tinyasr_load_file(model, vad, error, len(error))
        if not handle:
            raise RuntimeError(f"{group}: {error.value.decode(errors='replace')}")
        weakref.finalize(self, self.api.tinyasr_free, handle).atexit = False
        return handle

    def preload(self, *, background=True):
        if not self.loading.acquire(blocking=False):
            return
        if self.nordic:
            self.loading.release()
            return
        if not background:
            self.load_nordic()
            return
        try:
            threading.Thread(target=self.load_nordic, daemon=True).start()
        except RuntimeError as error:
            self.loading.release()
            self.log(f"tinyasr could not start loading {NORDIC}: {error}", level="WARN")

    def load_nordic(self):
        try:
            self.nordic = self.load(NORDIC)
        except Exception as error:
            self.log(f"tinyasr could not load {NORDIC}: {error}", level="WARN")
        finally:
            self.loading.release()

    def for_language(self, language):
        if language in ENGLISH.split("-"):
            return self.english
        if language in NORDIC.split("-"):
            if self.nordic:
                return self.nordic
            self.preload()
            message = f"tinyasr model {NORDIC} not yet loaded for {language}"
            self.log(message, level="WARN")
            raise RuntimeError(message)
        message = f"tinyasr does not support language {language}"
        self.log(message, level="WARN")
        raise ValueError(message)

    def decode(self, model, language, samples, vocabulary, prompt):
        error = ctypes.create_string_buffer(512)
        clip = self.api.tinyasr_file_new(model, language.encode(), 0, error, len(error))
        if not clip:
            raise RuntimeError(error.value.decode(errors="replace"))
        try:
            self.api.tinyasr_file_set_context(clip, vocabulary.encode(), prompt.encode(), None, 0)
            self.api.tinyasr_file_push(clip, samples.buffer_info()[0], len(samples))
            self.api.tinyasr_file_finish(clip)
            words = []
            while (piece := self.api.tinyasr_file_next(clip)) is not None:
                words.extend(word["text"].strip() for word in json.loads(piece))
            return " ".join(words).strip()
        finally:
            self.api.tinyasr_file_free(clip)

    def transcribe(self, path, *, language, hotwords="", initial_prompt="", **_options):
        model = self.for_language(language)
        with wave.open(path, "rb") as recording:
            audio = recording.readframes(recording.getnframes())
        samples = array.array("f", (sample / 32768 for sample in memoryview(audio).cast("h")))
        text = self.decode(model, language, samples, hotwords, initial_prompt)
        retried = not text
        if retried:
            text = self.decode(model, language, SILENCE + samples + SILENCE, hotwords, initial_prompt)
        segment = SimpleNamespace(text=text, no_speech_prob=0, avg_logprob=0)
        return [segment], retried

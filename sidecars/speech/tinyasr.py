import array
import ctypes
import gzip
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import tempfile
import threading
from types import SimpleNamespace
import urllib.request
import wave
import weakref

REVISION = "c2e03f26442ab2e4b9e14c3919a85eede2f86d84"
MODEL_URL = f"https://raw.githubusercontent.com/dkaraush/tinyasr/{REVISION}/models"
ENGLISH = "en-es-it-pt"
NORDIC = "nl-sv-no-da-is-af"
VAD = "silero_vad.onnx"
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
    if hashlib.file_digest(source, "sha256").hexdigest() != DIGESTS[name]:
        raise ValueError(f"SHA-256 mismatch for {name}")
    source.seek(0)


def download(archive):
    with tempfile.NamedTemporaryFile(dir=archive.parent, delete=False) as partial:
        temporary = Path(partial.name)
        try:
            with urllib.request.urlopen(f"{MODEL_URL}/{archive.name}", timeout=30) as response:
                while chunk := response.read(256 * 1024):
                    if partial.tell() + len(chunk) > 64 * 1024 * 1024:
                        raise ValueError(f"oversized model {archive.name}")
                    partial.write(chunk)
            partial.seek(0)
            verify(partial, archive.name)
            temporary.replace(archive)
        finally:
            temporary.unlink(missing_ok=True)


def unpack(cache, directory, name):
    archive = cache / f"{name}.gz"
    if not archive.exists():
        download(archive)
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
        self.english = self.load(ENGLISH)
        self.nordic = None
        self.background = None

    def load(self, group):
        error = ctypes.create_string_buffer(512)
        with tempfile.TemporaryDirectory(dir=self.cache) as work:
            model = unpack(self.cache, Path(work), f"{group}.tzf")
            vad = unpack(self.cache, Path(work), VAD)
            handle = self.api.tinyasr_load_file(model, vad, error, len(error))
        if not handle:
            raise RuntimeError(f"{group}: {error.value.decode(errors='replace')}")
        weakref.finalize(self, self.api.tinyasr_free, handle).atexit = False
        return handle

    def preload(self, fallback):
        def fetch():
            try:
                self.nordic = self.load(NORDIC)
            except Exception as error:
                fallback(error)

        self.background = threading.Thread(target=fetch, daemon=True)
        self.background.start()

    def for_language(self, language):
        if language in ENGLISH.split("-"):
            return self.english
        if language in NORDIC.split("-"):
            if self.background is not None:
                self.background.join()
            elif not self.nordic:
                self.nordic = self.load(NORDIC)
            if self.nordic:
                return self.nordic
            raise RuntimeError(f"tinyasr model unavailable for {language}")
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

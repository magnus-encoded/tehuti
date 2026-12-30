# Speech sidecar

The core owns push-to-talk. Hold the controller's Share (KEY_RECORD) button to
record; release it to transcribe. Focus changes, controller disconnects, Quit
and sidecar failure cancel the session. A restarted sidecar waits for a new
press after release. Guide held for three seconds still quits Tehuti.

The sidecar captures 16 kHz mono signed 16-bit raw PCM audio with `pw-record`
(when `pw-record --help` lists `--raw`) or `parec` (otherwise, using
`--raw --format=s16le --rate=16000 --channels=1` with a short `--latency-msec`
and `--device` for a chosen source). The recorder choice happens once at
startup without opening any microphone and is written to the log.
It does not read the controller or send input to applications. No service is
stopped automatically. The host voice-cmd handoff is an owner-controlled step:
keep a working recovery path before giving Tehuti controller ownership.

## Speech engine

Settings → Input saves `whisper` or `tinyasr` in
`$XDG_CONFIG_HOME/tehuti/speech-engine` (under `~/.config` by default).
A missing file selects Whisper. Tehuti logs any other value and uses Whisper.
Confirming a different tile cancels the take and replaces the sidecar.
The compositor passes the choice in `TEHUTI_SPEECH_ENGINE`. The marked tile
keeps that choice even if the running engine falls back to Whisper.

The x86_64 release ships the Apache-2.0 tinyasr library and its license in
`sidecars/speech/tinyasr/`. In a source checkout, run `scripts/build-tinyasr`
from the repository root. The script fetches the [pinned source](https://github.com/dkaraush/tinyasr/tree/c2e03f26442ab2e4b9e14c3919a85eede2f86d84)
and builds the C API. The i686 release uses Whisper.

Choosing tinyasr downloads compressed files from the same revision to
`$XDG_CACHE_HOME/tehuti/tinyasr/` (under `~/.cache` by default). The sidecar
checks each SHA-256 before unpacking. The downloads for `en-es-it-pt` and
the Silero voice activity detector share a 90-second limit. The sidecar
loads both before announcing readiness. If the downloads time out, the CPU
is unsupported or the sidecar cannot load the library or either file, it
logs the reason, sends `{"warning":"engine unavailable"}` and starts Whisper.
Tehuti shows “tinyasr unavailable, using Whisper”.

After announcing readiness, tinyasr loads `nl-sv-no-da-is-af` in the
background. Until it loads, a take in one of those languages fails immediately
and the log names the language and missing model. After a failure, the next
such take starts one background retry. The first group stays on tinyasr
throughout. The sidecar sends no warning or second ready reply.

The codes in each filename are the supported languages. Other local takes
fail and the log names the language. The decoder receives the vocabulary and
prompt as context. It retries empty results once with 400 ms of silence on
each end.

## Run

Install `pw-dump` and either a `pw-record` that supports `--raw` or `parec`
through your OS packages (Tehuti installs nothing). Create an isolated Python
venv outside voice-cmd's environment:

```sh
python3 -m venv /tmp/tehuti-speech-venv
/tmp/tehuti-speech-venv/bin/pip install -r sidecars/speech/requirements.txt
```

Create an executable wrapper whose paths point to this checkout and venv:

```sh
#!/bin/sh
exec /tmp/tehuti-speech-venv/bin/python /absolute/path/sidecars/speech/speech.py
```

Set `TEHUTI_SPEECH_SIDECAR` to the wrapper's absolute path when launching
Tehuti. Without it speech is disabled. For Whisper, `TEHUTI_SPEECH_MODEL` selects the model (default `small`).
`TEHUTI_SPEECH_DEVICE=cpu` selects CPU inference. Otherwise, on an NVIDIA GPU,
the sidecar adds any `site-packages/nvidia/{cublas,cudnn,cuda_nvrtc}/lib` in the venv
to the library path, loads the model with the best compute type the card supports,
and falls back to CPU `int8`. Tehuti installs nothing: a missing `libcublas.so.12`,
`libcudnn.so.9` or `libnvrtc.so.12` is logged as a warning with its pip package
(`nvidia-cublas-cu12`, `nvidia-cudnn-cu12`, `nvidia-cuda-nvrtc-cu12`). The ready
reply names the device and compute type. An explicit CPU choice for Whisper adds
`"cpu_forced":true`. The Input page shows a CPU or Whisper fallback in amber. Model initialization
may download model weights. The sidecar emits readiness after initialization.

Each press records from every PipeWire capture source at once (monitors are
excluded). On release the sidecar transcribes the source with the highest
peak and logs the winner once per released capture session to the Tehuti log. A source that fails
to start is skipped. The local model reads a copy of a quiet clip with its volume raised;
the source choice, the silence check, the log and remote speech servers use the audio as recorded. The Input page of Tehuti's settings writes
`$XDG_CONFIG_HOME/tehuti/speech-source`: `all` (or no file) keeps this,
`auto` records the default source, and a PipeWire node name records that
source while it is listed. Sources listed in `tehuti/microphones-disabled.json` (a JSON array of node names) are
never recorded, also under `all`. `TEHUTI_SPEECH_SOURCE` pins one source by its
PipeWire name and overrides both.

## Transport and limits

Speech clients must ignore message types they do not recognize and should log
that they ignored them. Unknown messages must not interrupt capture or prevent
processing later commands. The bundled sidecar logs ignored messages without
their contents. Malformed known commands still fail validation.

Commands and replies are one JSON object per line, capped at 64 KiB:

```json
{"start":0}
{"stop":0,"transcribe":true}
{"ready":true}
{"session":0,"text":"confirm","run":{"engine":"whisper","location":"local","compute":"int8","decode_ms":240,"fallback":false}}
{"session":1,"error":"model failed"}
{"session":2,"error":"silent"}
{"session":3,"error":"recorder failed"}
{"session":4,"error":"no microphone"}
{"warning":"source missing"}
```

To play a [listed sample](samples/README.md), send
`{"start":5,"sample":"en-pop-the-hood","language":"en"}`. The player streams
the file at normal speed without opening a microphone. Send the usual stop
after playback to transcribe the whole clip. An earlier stop uses the usual
recording tail. An unlisted name returns `{"session":5,"error":"unknown sample"}`.

Set `TEHUTI_SPEECH_RUN_DETAILS=1` to add `run` to every final text reply.
Without it a reply has only `session` and `text`, so a Tehuti that started
before an update still reads it. `run` reports the primary engine and location.
`decode_ms` measures the successful decode, including any extra verb pass.
For a remote result it includes the socket round trip. The remote protocol
does not report a model or compute type, so `engine` is `remote` and
`compute` is `unknown`. If the remote request fails, the reply names the
local engine, reports its decode time and sets `fallback` to `true`.

For a private test socket, run the following from the repository root.

```sh
directory=$(mktemp -d)
python3 sidecars/speech/remote_test_server.py --socket "$directory/speech.sock" --language en
```

The server selects the local engine with the same environment variables as
the sidecar. It prints `{"ready":true}` when ready. Use one socket per language
because requests carry only a final (`G`) or preview (`J`) marker, the UTF-8
prompt, a zero byte and raw PCM. For contract tests, pass `--mode refuse`,
`busy`, `late`, `cut-short` or `oversized`. These modes skip model loading.
`--delay` sets the late reply delay in seconds and defaults to 31.

The `source missing` warning is sent at most once per sidecar run, when the
saved microphone is missing and another source is available. The sidecar
uses the other sources and the compositor shows "Saved mic missing, using
another".

The `no microphone` error shows "No microphone" (notice NO MICROPHONE).
The sidecar sends it when PipeWire lists no capture sources or all are off.
A failed listing falls back to the default source unless a microphone is off.
Each press checks the choice again. With `auto`, the sidecar records the
default immediately and checks the listing only if it receives no bytes.
If any microphones are off, it checks that the default is enabled in the
background before opening it.

Other errors show "Speech failed" (notice SPEECH FAILED) with two exceptions.
The `recorder failed` error shows "Recorder failed" (notice RECORDER FAILED):
the sidecar sends it when neither supported recorder is installed or every
recording source exits without delivering audio, and logs the failed recorder's
program, exit code and last line of error text (at most 200 characters, never audio).
The `silent` error shows "Mic silent" (notice MIC SILENT): the sidecar sends it
without transcribing when a running recorder delivers empty audio or a peak
sample amplitude of at most 64, such as the digital silence of a headset
disconnected from its base. Each finished
capture logs its source, byte size and peak only to the Tehuti log at INFO. The compositor logs at
INFO each mapped key or text it delivers, naming the focused window's app id
and title.

`transcribe:false` discards audio. Session ids are nonnegative integers.
The core accepts one transcript for the current released session; stale,
malformed, NUL-containing and unknown-field replies are discarded. Pipe work
is bounded and nonblocking. Sidecar exit restarts after one second;
initialization has a 120-second deadline. Each sidecar owns a separate process
group; teardown kills the group so a crashed sidecar leaves no recorder running. Each recording keeps at most sixty
seconds of audio. One transcription runs at a time, with at most one waiting transcription. EOF cancels capture.

Synthetic tests need no microphone or model. Real audio quality and CUDA setup
must be checked with the intended microphone before the host handoff.

`TEHUTI_SPEECH_TAIL_MS` sets capture time after release per source, in whole
milliseconds: `remote-mic=1200,default=150`. Source names match PipeWire node
names. Unlisted sources use `default`, whose built-in value is 150 ms. Each
source stops at its own deadline; transcription waits for the longest active
tail and chooses the strongest recording, including audio received during the
tail. A new press or cancellation discards the pending tail. Values must be
between 0 and 60000 ms. Invalid entries warn and use the default; an invalid
`default` uses the built-in value.

## Vocabulary and prefix commands

The compositor sends `{"vocabulary":["Orchid","Open browser"]}` before capture,
on successful context reload, and after a sidecar restart. Candidates include all
loaded speech phrases, immediate folders in `~/Projects`, skill folders in
`~/.agents/skills` and `~/.claude/skills`, and the base `Name` and `GenericName`
from installed `.desktop` files in the XDG data directories. Add personal names,
one per line, to `$XDG_CONFIG_HOME/tehuti/vocabulary.txt` (default
`~/.config/tehuti/vocabulary.txt`); blank lines and lines starting with `#` are
ignored. Editing this file triggers the context reload watcher. Folder and
application changes are picked up on the next successful reload.

For both engines, the sidecar collapses whitespace and drops empty entries
and duplicates, ignoring case. Whisper admits whole entries while they fit
within 64 Whisper tokens, in order: personal names, Tehuti, context labels, projects, skills, phrases,
applications. The candidate message is capped at 30 KiB. Every application is a
candidate, including applications without a context. Oversized entries are
skipped. Transcription and live preview use the same hotwords.
Capture starts optionally include `prompt`: the first alphabetic phrase for each
distinct action in the focused context, followed by global actions, capped at
100 words. With no focused context, only global actions contribute. The sidecar
snapshots this prompt per capture and passes it as `initial_prompt` for live
preview and final transcription. Starts without a prompt remain valid. The
Whisper retry without VAD gets no prompt and no hotwords, because Whisper
repeats them when a take holds only noise. tinyasr receives the cleaned list and the prompt as separate context
fields. It puts no token limit on the list.

Contexts can map a prefix followed by a free tail:

```toml
[speech]
"Invoke <name>" = { text = "/{name} " }
"Work on <project>" = { text = "cd -- {project}" }
```

`Invoke review-code.` types `/review-code `. Fixed mappings take precedence.
`Work on blue bird.` resolves the unique closest folder in `~/Projects`, at
similarity 0.8 or better with a lead of at least 0.05, and substitutes its
absolute path as a quoted shell argument. Missing or ambiguous projects do not
match. These templates apply only where configured; the terminal example maps
`Work on <project>`. Neither template submits the resulting text automatically.

`Type slash a one Enter Backspace.` emits `/`, A, 1, Enter and Backspace in
order. Symbol names include brackets, braces, parentheses, quotes and shell
punctuation; letters, digits and key names are accepted. An unknown token rejects
the whole sequence with `UNKNOWN SPOKEN KEY`. Exact context mappings and plugin
routing take precedence. The on-screen keyboard keeps its existing dictation
routing.

# Tehuti

<img src="assets/tehuti.png" alt="Tehuti icon: an ibis head with a moon disc" width="160">

A desktop environment you drive with a game controller and your voice.

[![Watch a one-minute video tour of tehuti](https://gitdiagram.com/video-badge.svg)](https://gitdiagram.com/magnus-encoded/tehuti/video)


Tehuti is a Wayland compositor and shell. Windows sit in a scrolling row of
columns. A controller moves between them, opens apps and types on an on-screen
keyboard. Hold a button and speak to launch an app, run a command or dictate
text. Speech is transcribed on your machine.

![The Tehuti start screen on the release wallpaper](https://github.com/magnus-encoded/tehuti/releases/latest/download/start-screen.png)

## Status

Tehuti is v0 ("Apteribis"), published as GitHub pre-releases. The author uses it
as a daily desktop, but it is early. Expect rough edges, changing settings and
breaking changes to contexts and plugins. Bug reports are welcome as
[issues](https://github.com/magnus-encoded/tehuti/issues).

## Testing and reporting back

Tehuti is for people who want to use a Linux PC without a keyboard and mouse:
because typing hurts, because of a motor disability, or because the PC sits by
the TV with a controller in your hand. It needs a game controller and, for
speech, a microphone. It has no screen reader support yet.

You can test it without leaving your desktop: `scripts/try` (or
`tehuti examples foot` with a release install) opens Tehuti in a window. Hold
Guide and Start for three seconds to get your controller back.

After a few sessions, file a
[tester report](https://github.com/magnus-encoded/tehuti/issues/new?template=tester-report.yml).
It asks for `tehuti --version`, the moment you reached for a keyboard or gave
up, and, if you agree, the output of `tehuti --keyboard-report`. That report
lists app ids, key kinds and counts per session hour, never what you typed or
said, so reports from different testers compare directly. Read it before you
paste it.

## What it does

- **Scrolling columns.** Windows open as columns that scroll sideways. Shoulder
  buttons and the d-pad move focus; the right stick scrolls the focused window.
- **Voice bar.** A bar along the bottom edge shows the focused app, live
  dictation and command results. [Choose the readings in the right corner](docs/contexts.md#voice-bar)
  or leave it empty.
- **Launcher.** Say or type what to open. Results are ranked from your desktop
  entries and your own names for them.
- **On-screen keyboard.** Opens from a text field or by voice, edits with the
  pad, and dictates into its draft.
- **System menu and settings.** Guide opens the menu. Settings cover controller,
  microphone, bar font, corner readings and wallpapers, all reachable from the pad.
- **Sound.** Say "mute", "unmute", "microphone mute", "microphone on" or
  "speaker <name>". Guide+West toggles speaker mute, Guide+North toggles microphone
  mute and Guide+East selects the next speaker. Bumpers stay free for layout
  chords; stick clicks have no sound chord.
- **Capture.** Say "screenshot", "screenshot window", "start recording" or
  "stop recording" to run the system menu's capture commands; no context can map
  these phrases. During keyboard dictation, the screenshot phrases type text.
  Guide+South opens a choice of screen, window or recording: the right stick
  or d-pad steps, A confirms and B cancels. The recording entry says
  "Start recording" when idle and "Stop recording" while recording. The bar
  shows RECORDING while a recording runs.
- **Contexts.** A `context.toml` per application maps buttons and spoken
  phrases to keys, text and commands. Contexts reload when you save them.
- **Plugins.** Programs in any language speak JSON-RPC over stdio. See
  [the protocol](docs/protocol/README.md).
- **X11 apps** run through `xwayland-satellite` when it is installed. Tehuti sets
  `_JAVA_AWT_WM_NONREPARENTING=1` for them, so that Java windows fill their column.
  Install `xkbcomp` to keep their keyboard layout in sync with Tehuti.
- **Rendering.** GPU (GLES) on the login session, with an automatic CPU
  fallback, or nested in a window on your current desktop.

## Install

Tehuti runs on Linux. There is no distribution package yet. You get it from a
release build or from source; both start with a clone:

```sh
git clone https://github.com/magnus-encoded/tehuti
cd tehuti
```

**From a release build (no Rust needed).** The releases are pre-releases, and
the installer's default "latest" skips pre-releases, so name a tag from the
[releases page](https://github.com/magnus-encoded/tehuti/releases):

```sh
scripts/install-release v0.123.0
```

It checks SHA256SUMS, puts the binary under `~/.local/lib/tehuti`, adds
`tehuti` and `tehuti-speech` to `~/.local/bin` and sets up the speech venv.
It needs `gh` or `curl`, Python 3 with venv support, `tar` and `sha256sum`, and
the runtime libraries listed in [dist/README.md](dist/README.md). Builds exist
for x86_64 and i686 Linux and need glibc 2.35 or newer.

**From source.** You need a Rust toolchain, Python 3 with venv and pip, `foot`,
and the development libraries for xkbcommon, Wayland, EGL, udev, libseat,
libinput, GBM, DRM and Pixman. `scripts/try` builds Tehuti, sets up the speech
venv on first run and opens a window with a foot terminal inside.

## Try it

Run `tehuti --check-setup` to check the pad, microphone, speech program,
display and X11 applications without starting a Tehuti session. Speak while
it runs. The check samples the microphone briefly and discards the audio.
Each line says `ok` or suggests a fix. The command exits with an error if
any check fails. It changes no settings and installs nothing.

From a clone, `scripts/try` runs Tehuti nested in a window on your current
desktop, with the contexts in `examples/`. Tehuti takes the controller
exclusively while it runs; hold Guide and Start together for three seconds to quit. The nested
window needs read access to `/dev/input`, usually through the `input` group.

With a release install, run `tehuti examples foot` from the clone instead.
The command is `tehuti <context-directory> <app> [arguments...]`; it starts
`<app>` as the first window.

Check your own contexts without starting anything:

```sh
tehuti --check-config ~/.config/tehuti
```

It prints `N files checked, E errors, W warnings` and each problem. Only errors
fail the check (exit 1); warnings are advice, and a config with many speech
phrases can print a lot of them. Give the
subcommand with the dashes: `tehuti check-config` is read as a context
directory.

## Run as a session

To pick Tehuti at your login screen, run `sudo scripts/install-session` from the
clone. It copies two files, refuses to overwrite and prints the paths to remove.
Then choose "Tehuti" among the Wayland sessions. The session starts with no
application; open apps from the launcher. Contexts and plugins are read from
`~/.config/tehuti`. The launcher writes `~/.local/state/tehuti/session.log`.

## Controller

Tehuti reads pads that Linux exposes as a gamepad in `/dev/input` (wired or
Bluetooth). It watches the directory, so a pad plugged in later is picked up.
Your user needs read access to the device. Settings let you choose the
controller from the pad.

## Speech

Hold Share to record and release to transcribe. In **Settings → Input → Speech
engine**, choose Whisper (the default) or tinyasr for all local speech. Changing
engines cancels the current take and restarts the speech sidecar. The marked
tile shows your choice and **Speech runs on** shows what actually runs.

Say **test speech** or choose **Test Speech** at the end of the Speech engine
row. Press A to play the selected sample, or hold the talk button to try the
phrase yourself. **Free talk** accepts any nonempty transcript. The target
shows the expected phrase, the microphone shows what Tehuti heard and the
arrow shows what the focused application would do. A green check means a
match. A red cross means a miss. The bottom row shows the engine, location
and decoding time. An amber return arrow marks a fallback.

Test takes never run commands, type, call plugins or enter the speech log.
B leaves the page and discards any pending take. On a new installation the
guide opens once when speech is ready. Play the sample, say the same phrase
and press A to finish. B skips any step. Choose **Guide** to repeat it.

Whisper downloads the `small` model on first use. Set `TEHUTI_SPEECH_MODEL` to
choose another model or `TEHUTI_SPEECH_DEVICE=cpu` to skip CUDA. The x86_64
release includes [tinyasr](https://github.com/dkaraush/tinyasr), which runs on
the CPU. On first use, tinyasr has 90 seconds to download the English language
group and the voice activity detector together. If tinyasr cannot start,
Tehuti tells you and uses Whisper.

The second language group downloads in the background. English keeps working
on tinyasr. Until the second model loads, takes in its languages fail immediately.
If the download fails, the next such take starts another attempt.

`scripts/try` and `scripts/install-release` create the Python environment.
For a source checkout, run `scripts/build-tinyasr` to add the library. See the
[speech sidecar guide](sidecars/speech/README.md) for languages and cache
locations. Set `TEHUTI_NO_SPEECH=1` to skip speech and its dependencies.

The voice bar along the bottom shows what was heard and what Tehuti did with
it. Matching a phrase is exact after normalising (case, punctuation, number words and
plain plurals fold together), so list each likely mishearing as its own phrase,
or turn on `[speech_matching] fuzzy`. A context can also show its buttons and phrases
as a scrolling hint line on the bar; see
[docs/contexts.md](docs/contexts.md#mapping-ticker).

**Emergency escape:** hold Guide (the home button) and Start together for three seconds.
Start alone follows the app mapping. The hold counts only while both buttons
are down. The emergency escape releases the controller. In the Tehuti login
session, it starts Plasma in the same login. Logging out of Plasma starts Tehuti again. Bind
`dist/tehuti-switch` to a KDE shortcut or controller button to do this. It uses
`qdbus org.kde.Shutdown /Shutdown logout`; if qdbus is missing, bind Plasma's
built-in Log Out action instead.

Ctrl+Alt+Backspace in Tehuti ends the login session. Start failures and crashes
open Plasma too, as does phone SSH `pkill -TERM tehuti`. Three Tehuti failures
within 60 seconds keep the session in Plasma until a successful Plasma logout
clears the failure count and retries Tehuti.
If `startplasma-wayland` is missing from PATH, the launcher logs the problem
and retries Tehuti with a delay.

More on the login session is in [dist/README.md](dist/README.md).

## Scale

`TEHUTI_SCALE` sets the integer output scale, for example `TEHUTI_SCALE=2`.
Without it, modes wider than 2560 pixels use 2 and others use 1. Invalid values
(0, negative or not a whole number) log a warning and use that default. The
nested window honours it too.

## Run without a display

`TEHUTI_OUTPUT=headless` starts a full session on an output that a GPU draws
without a monitor, for streaming from a machine with no screen attached. It needs
a render node under `/dev/dri` and never opens a display device.

- `TEHUTI_RENDER_NODE=/dev/dri/renderD128` picks the GPU. Leave it out when the
  machine has one render node; with several, Tehuti lists them and stops.
- `TEHUTI_MODE=1920x1080@60` sets the size and refresh rate, and is the default.

A missing GPU or a software renderer stops Tehuti with an error that names the
node. The log and `tehuti ctl status` show which GPU draws. Without a login seat
the session still runs, with controllers and virtual input but no hardware
keyboard or mouse, and `hardware_input` is `false` in the status.

## Contexts

A context is one `context.toml` per application. Tehuti reads contexts from the
directory you pass on the command line, and the session reads
`~/.config/tehuti`. Each application gets a folder with its own `context.toml`;
saving a file reloads it. The full format is in [docs/contexts.md](docs/contexts.md).

`examples/foot/context.toml` maps a foot terminal:

- South: Enter. East: Backspace. North: Space. Select: Escape.
- West: deletes the last dictated phrase. D-pad: arrow keys. Start: shows a notice.
- Say "Hello" to type `echo hello from Tehuti`, "Enter" for Enter, "Clear" to type `clear`.
  Matching ignores case and punctuation (Unicode included), folds typographic apostrophes
  to `'` and compares NFC-normalized text, so "Hello." and "hello" are the same phrase.

`examples/plugins/east-to-tab` remaps East to Tab, only for apps with app id `test`.
Plugins are found in `<context-directory>/plugins/`, so copy it there to try it.
Run `tehuti examples foot -- bash --norc --noprofile` to see the foot context.

### Your first context: mpv

1. Make a folder and copy the example:
   `mkdir -p ~/.config/tehuti/mpv && cp examples/mpv/context.toml ~/.config/tehuti/mpv/`
2. Check it: `tehuti --check-config ~/.config/tehuti`.
3. Start Tehuti with that directory and mpv, for example
   `tehuti ~/.config/tehuti mpv some-video.mkv`.
4. West pauses, the D-pad seeks and changes the volume, North toggles
   fullscreen. Say "pause", "play" or "resume".
5. Edit the file and save. The change applies without a restart. If Tehuti
   shows a notice naming the file, the file has an error; the log has the rest.

A button is a name such as `west`, `dpad_left`, `left_bumper` or
`right_trigger`; the full list and the keys you can send are in
[docs/contexts.md](docs/contexts.md). To send a letter or digit that is not
one of those keys, use `text = "f"`. If the app has an id other than the one
you wrote, the context does not apply; the voice bar's left chip shows the
focused app id.

## Contributing and licence

To share a context, see [CONTRIBUTING.md](CONTRIBUTING.md).

Run `scripts/check` before every commit; CI runs the same gate. Review rules are
in [CODING_STANDARDS.md](CODING_STANDARDS.md), and each crate has a
`GLOSSARY.md` listed in [GLOSSARY-MAP.md](GLOSSARY-MAP.md). Design decisions are
recorded in [docs/adr](docs/adr). See [CONTRIBUTING.md](CONTRIBUTING.md) for
how contributions are handled.

### Licence

Licensing is decided in [ADR 0004](docs/adr/0004-licensing.md); the texts are in
[LICENSES](LICENSES) and the file map is in [LICENSE](LICENSE).

- The core and compositor are under MPL-2.0: changes to Tehuti's files must be shared.
- The protocol, its schemas and the examples are under Apache-2.0, so vendors may copy them into closed plugins.
- Docs take the licence of the part they describe.
- Plugins are separate programs and may use any licence.
- The bundled Liberation fonts keep their own licence, in `crates/compositor/assets/Liberation-LICENSE`.

### Running-session control

`tehuti ctl --help` lists session inspection and control commands. Run ctl as the
session user with its `XDG_RUNTIME_DIR`, or select an isolated session with
`--socket PATH`. The socket is `$XDG_RUNTIME_DIR/tehuti-control/ctl`; the server
also checks Linux peer credentials. Live control never injects pad, keyboard, pointer, or speech input (use `tehuti-drive` for nested/headless testing), never exposes secret values, and cannot answer pad confirmation or per-application grant prompts.

Examples: `tehuti ctl windows --json`, `tehuti ctl focus 0`,
`tehuti ctl layout focus-column-right`, `tehuti ctl launch "Example Editor"`,
`tehuti ctl shot output /path/to/shot.png`. Desktop ids and discovered desktop
names are accepted by launch; raw programs require `launch --command PROGRAM
[ARGS...]`, without an implicit shell. `shot window [PATH]` captures the visible
part of the focused window; the default destination is `./tehuti-shot.png`.

Requests and responses are newline-delimited JSON. Each request has `v: 1` and
`command: {name: "status"}` (or another typed command). Replies have `v: 1` and
exactly one of `ok` or `error`. JSON output uses this envelope, including without
`--json`. Unknown versions, fields and commands are rejected. Idle clients and
slow readers have bounded buffers and deadlines.

`events` streams NDJSON state records with `v`, `event`, `sequence`, and `data`.
It starts with a snapshot and emits changed snapshots while connected, using
one sequence counter per subscription. `data` contains a typed list of focus,
context, workspace, open window, output mode and notice records. A closed window
is absent from the next snapshot. Window and workspace records use `id` and
`focused`, as does `status`. The latest 256 pad input and keyboard summary records
are retained in each snapshot, with record sequence numbers for deduplication.
Outside the on-screen keyboard, button names, button states and stick coordinates
enter the stream. While it is open, inputs only increment counts. Closing it adds
one `keyboard_summary`: input counts for `letters`, `capitals` and `symbols`, plus
`character_edits` and `word_edits` (edits of a picked word). The close button's
release stays suppressed. Key presses, typed text, speech, window titles, secret
values, configuration contents and approval answers are omitted.

`display mode WIDTHxHEIGHT[@HZ]` chooses supported dimensions first, then
refresh rate. Repeated requests retain the first restore point;
`display mode --restore` restores it and clears it, and succeeds if none exists.
Changes last for the session and do not write display settings. `display scale N`
accepts integers from 1 to 8. A seat modeset refuses an active settings preview.
`context reload` retains the last good version of broken files and reports a
failure. `session restart` requests the existing supervisor restart exit status.

| Command | Fields in `ok` | Behaviour |
| --- | --- | --- |
| `volume [PCT\|mute\|unmute]` | `volume`, `muted` | Read or set the default output. Muting preserves its level. |
| `volume toggle` | `volume`, `muted` | Mute or restore the default output and report its resulting level and mute state. |
| `audio inputs` | `inputs` | Each microphone has a `name`, a `description` and two Settings flags, `disabled` and `chosen`. All and Auto leave every `chosen` flag false. Speaker monitors are omitted. |
| `audio outputs` | `outputs` | Each output has an `id`, a `name` and a `current` flag. |
| `audio set-output ID` | `id`, `changed` | Select a listed output by its numeric id. |
| `audio next-output` | `id`, `changed` | Cycle in list order. With one output, `changed` is false. |
| `wallpaper list` | `wallpapers` | Available entries have a `name` and a `current` flag. Locked entries show only `locked: true`. |
| `wallpaper set NAME` | `name` | Show and save a wallpaper by its exact listed name. |
| `wallpaper next` | `name` | Show and save the next unlocked wallpaper, wrapping to the first. |
| `brightness [PCT]` | `brightness` | Read or set the output backlight. A request for 0 sets the minimum of 1%. |
| `record start\|stop\|status` | `recording` | A second start fails and leaves the recording running. Stopping while idle succeeds. |
| `record toggle` | `recording` | Start recording if idle or stop the current recording. The reply gives the new state. |
| `settings open\|close` | `open` | Show or hide Settings. Repeating either action leaves it as it is. |
| `plugin restart ID` | `id` | Stop a plugin and start it again by its `plugin list` id. The reply does not wait for the new process. |
| `update status` | `installed`, `previous`, `available`, `channel`, `running` | Read the releases without checking for updates. Unknown versions are `null`. The `running` flag covers installation and rollback. |
| `update check` | Same as `update status` | Wait for a release check. A failed check exits nonzero and keeps the last known releases. |
| `update apply\|rollback` | `open` | Open the confirmation for the available or previous release. Only the controller can confirm. A missing target returns an error. |

Use a whole number from 0 to 100 for `PCT`. Omit it to read the current
percentage. Unavailable devices return an error with the reason and a nonzero
exit status. While a menu or an approval prompt is open, these commands still
report values but refuse changes.

### Local activity log

Tehuti records input modality locally by default in flat JSONL at
`$XDG_STATE_HOME/tehuti/modality.jsonl` (otherwise
`$HOME/.local/state/tehuti/modality.jsonl`). The Local activity log tile in
Input settings stops or resumes recording immediately and saves the choice.
Writing `off` to `$XDG_CONFIG_HOME/tehuti/modality-log` (otherwise
`$HOME/.config/tehuti/modality-log`) also disables logging at startup.
Records contain input kind, key class and app id, never typed text or transcripts.
`tehuti --keyboard-report [log-file]` ranks situations that needed the keyboard,
with the dates and session hours the log covers and each situation's rate per hour.
Nothing leaves the machine by default.

To send new activity records to an OpenTelemetry collector, put the collector's
base URL (for example `http://localhost:4318`) on the first line of
`$XDG_CONFIG_HOME/tehuti/otlp-endpoint` (otherwise
`$HOME/.config/tehuti/otlp-endpoint`). Tehuti reads that file at startup,
ignores `OTEL_*` environment variables, and posts OTLP JSON log records to
`<base URL>/v1/logs` through `curl`. Each record carries its name and time and,
where it has them, the input kind, key class, outcome, view, app id and the
milliseconds between an unmatched transcript and the key press after it. Session
starts and ends are sent too, and each request names Tehuti's version. Typed
text, transcripts, the speech take log and older lines from `modality.jsonl` are
never sent. A collector on this machine is always reached directly; for any
other address `curl` follows the proxy variables of the session. Leaving the
file absent or its first line empty, or turning the local activity log off,
sends nothing.

Writing `on` to the `modality-log` switch file, or turning the tile on, also records
each speech take in `speech.jsonl` beside the modality log: the focused app
and context, the pad state, what the take did (including the matched phrase
for a verb), its transcript and the
corrections that followed it within ten seconds. Only you can read the file. A take said while a password field has focus keeps a
skip reason instead of its transcript. Takes are kept for 7 days, checked at startup and hourly while takes are logged; write
another whole number of days to `~/.config/tehuti/modality-log-retention-days`
to change that. `tehuti --speech-report [log-file]` ranks the most corrected
takes within each context.

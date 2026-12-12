---
name: verify-tehuti
description: Drive a private headless Tehuti compositor with pad buttons and speech transcripts, and capture screenshot and scene evidence. Use to prove a compositor change works the way a user meets it (launcher, system menu, settings, on-screen keyboard, column focus, bar, notices), or to reproduce a behaviour report.
---

# Verify Tehuti

Tehuti is a Wayland compositor a user drives with a game controller and their voice. Verification means starting a **private** instance with `tehuti --test-driver` (headless, its own runtime, config, data, state and HOME directories) and driving it through `tehuti-drive`: pad buttons, sticks, final speech transcripts, keys, text, a manual clock, `scene --json` inspection and whole-output PNGs. Everything here goes through `scripts/verify-tehuti` (paths below are relative to this skill's folder); run it from inside any Tehuti checkout or worktree.

The owner runs Tehuti as their live desktop on this machine. Your instance is the one whose PID `launch` recorded, and only that one. Live-session tools stay untouched: `.tools/run-tehuti.py` (its restart kills every process named `tehuti`), `tehuti-say`, `.tools/shot.py path` (captures the live desktop) and any socket under the live `$XDG_RUNTIME_DIR` root. Start instances headless; `tehuti-drive start` without `--headless` opens a window on the owner's desktop, so use it only when a person asks to watch.

Other surfaces, outside this harness: `tehuti --check-config DIR` and `tehuti config share` are plain CLIs (run them with exit code and output as proof); plugins speak JSON-RPC over stdio (`docs/protocol/`); `tehuti ctl` (unmerged branch `feat/ctl-928`) inspects and controls a running session over a control socket and never injects input, so pad and speech proof always comes from `tehuti-drive`. The speech sidecar (microphone, Whisper) is outside this harness: `say` delivers a final transcript, so a speech-recognition claim needs its own proof.

## 1. Build

`tehuti-drive` starts the `tehuti` binary that sits beside it, so both come from one build.

- **Pushed ref, fast:** `scripts/verify-tehuti build --remote HOST REF` builds release binaries on the build host in its own checkout (`~/build/tehuti-verify`, serialised by a lock) and copies `tehuti`, `tehuti-drive`, `pack-wallpapers` and `wallpapers.pak` to `<main checkout>/.worktrees/verify-tehuti-bin/<sha>/`. HOST is the ssh alias `.tools/remote-build.sh` uses; read it there and keep it out of committed text. REF is a branch name as pushed, a `pr/<n>`, or a sha. A cold checkout takes several minutes; later builds are incremental.
- **Unpushed work:** `scripts/verify-tehuti build` compiles the current checkout with one job, niced, into `<main checkout>/.worktrees/.target-verify-tehuti` (override with `CARGO_TARGET_DIR`, never under `/tmp`). Expect a cold debug build to take a long time on one core; push and use `--remote` when you can.

Done when the command prints a directory holding `tehuti` and `tehuti-drive`. Pass it as `--bin` or export `VERIFY_TEHUTI_BIN`.

## 2. Launch

```sh
RUN=$(scripts/verify-tehuti launch --bin "$BIN" --terminal)
```

- `--terminal` starts a `foot` window as the first client (empty foot config, title `Verify terminal`) and waits until `/windows/0/mapped` is `true`. Without it the desktop starts empty and launch waits for `/windows` to equal `[]`.
- `--contexts DIR` replaces the seeded context directory. The seed is a global context (`app_id = "*"`, no buttons) and two launcher destinations, `Library` and `Library notes`, whose routes only raise a notice. Point `--contexts` at a copy, never at `~/.config/tehuti`.
- `--wallpaper` copies `wallpapers.pak` in so captures show the release wallpaper instead of black.
- `--size WxH` sets the output (default `1280x720`).

Launch prints the run id and is ready when it returns: the driver answered a scene and the wait succeeded. On failure it copies `session.log` into the evidence directory and exits non-zero; read the log, then run cleanup. Each run has its own D-Bus session bus; `run.env` records it as `BUS`. A client you start yourself needs `DBUS_SESSION_BUS_ADDRESS=$BUS` along with the run's `WAYLAND_DISPLAY` and `XDG_RUNTIME_DIR`, or a GTK app can hand its start-up to the owner's running copy. Several runs can live side by side; each has its own runtime directory and socket.

## 3. Doctor

```sh
scripts/verify-tehuti doctor "$RUN"
```

Read-only. Each line is `ok` or `FAIL`: the recorded PID is alive, its `/proc` exe is this run's `tehuti` with `--test-driver` and this run's `XDG_RUNTIME_DIR`, the driver socket exists and is yours, the binary still prints the version recorded at launch, and `scene --json` answers (a summary of windows, overlays and bar follows). Run it first and whenever a drive command errors or a scene looks wrong; drive only a run whose doctor is all `ok`. `scripts/verify-tehuti list` shows every run and whether its compositor is alive.

## 4. Drive

```sh
scripts/verify-tehuti drive "$RUN" <tehuti-drive command...>
```

Each call is appended to `transcript.log` with its JSON reply and exit status. Commands (`tehuti-drive --help` is the source of truth):

| Command | User action it stands for |
| --- | --- |
| `press A` / `hold guide` / `release guide` | Pad button tap, press, release. Names: `A B X Y`, `guide start select record`, `left_bumper right_bumper left_trigger right_trigger`, `dpad_up dpad_down dpad_left dpad_right`, `left_stick right_stick` |
| `stick LX LY RX RY` | Stick positions in thousandths, `-1000..1000` |
| `say 'open library'` | A final speech transcript, as if push-to-talk finished |
| `key enter` / `text 'abc'` | A context key or text action into the focused client |
| `clock advance 500` | Advance the manual clock; time stands still between commands |
| `menu-select SETTINGS` | Move the system menu highlight to a label with d-pad presses |
| `wait-for /overlays/menu true [MS]` | Poll the scene until a JSON pointer equals a JSON value (default 5000 ms) |
| `scene --json` | Windows, focus, level, launcher rows, overlays, bar segments, notice, menu text, recording |
| `fixture display` / `fixture input` | Fill the Display or Input settings page with invented hardware |

Assert with `wait-for` on a scene pointer, never a fixed sleep. Stable pointers: `/windows/N/{title,app_id,mapped,focused}`, `/focus`, `/level` (`"App"` or `"Columns"`), `/launcher/rows/N/name`, `/launcher/selection`, `/overlays/{menu,settings,keyboard}`, `/notice`, `/bar`, `/menu_text`, `/recording`. The driver refuses synthetic input while an approval prompt is up; that refusal is the product working.

Recipes per feature live in [`features/README.md`](features/README.md). Pick the feature file for the behaviour you are proving and drive every entry point it lists.

## 5. Evidence

```sh
scripts/verify-tehuti capture "$RUN" 01-launcher-open
```

`capture` writes `NAME.png` (the whole output) and `NAME.scene.json` into the run's evidence directory, `<main checkout>/.scratch/verify-tehuti/$RUN/` (override the root with `VERIFY_TEHUTI_HOME`). The same directory holds `run.env` (binary, version, PID, socket), `transcript.log`, the seeded `contexts/`, `pictures/` (where the compositor's own screenshots land) and, after cleanup, `session.log`.

Proof standards:

- Drive the user path: buttons and transcripts a user would produce. `text` and `key` stand for context or plugin actions, so they prove delivery to a client, not a pad or voice journey.
- Capture before and after: one capture at the starting state, one after each action that changes what the user sees. Number the names so they sort in journey order.
- Pair every screenshot with its scene JSON, and state in your report which pointer proved the claim.
- Check side effects where the feature has them: a client that received typed text shows it in the next capture; a screenshot command writes into `pictures/`; a recording writes under `home/Videos/Recordings/`.
- A green `wait-for` plus a matching capture is the proof. A reply of `{}` only means the driver accepted the input.

## 6. Cleanup

```sh
scripts/verify-tehuti cleanup "$RUN"
```

Sends `stop` through the driver, waits up to five seconds, then signals the recorded PID only while `/proc` still shows it is this run's compositor, and terminates its client processes only while their environment carries this run's runtime directory. It copies `session.log` into the evidence directory, removes the runtime directory and the wallpaper seed, and lists what it kept. Run it after every run, including failed attempts. Done when it prints `stopped` and the evidence listing, and `list` shows the run as `stopped`.

## Feature map

[`features/README.md`](features/README.md) is the maintained index of user-facing features and how to prove each. When a change adds or moves a user path, update the matching feature file in the same piece of work.

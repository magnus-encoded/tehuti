# Installed applications

Verify a context or window behaviour against an application already installed on the host by launching that application inside a private headless run with synthetic files and a clean environment.

## Sub-features

- `installed-app-launch` starts a host-installed Wayland client inside the private run with `env -i` and private XDG directories, and proves it maps with the expected `app_id`.
- `installed-app-context` loads a context directory with `--contexts` and proves a mapped pad button or spoken phrase drives the focused application.
- `installed-app-cleanup` stops the run and confirms no process carrying the run's `XDG_RUNTIME_DIR` survives.

## How to get to it (user POV)

- Open an installed application in Tehuti while its `context.toml` is loaded, then drive it with pad buttons or speech phrases.

## Driving it with verify-tehuti

Preconditions:

- A private copy of the test context directory (`CTX_DIR`) containing a global `context.toml` (`app_id = "*"`) and the application's `<app>/context.toml` (never point `--contexts` at `~/.config/tehuti`).
- `RUN` from `scripts/verify-tehuti launch --bin "$BIN" --contexts "$CTX_DIR"` (no `--terminal` when the installed application should occupy `/windows/0`); `scripts/verify-tehuti doctor "$RUN"` is all `ok`.
- Source `$RUN_DIR/run.env` (`RUN_DIR` is the `evidence` path `doctor` prints) to get `RUNTIME`, and read the run's Wayland socket name from `$RUNTIME`:

```sh
. "$RUN_DIR/run.env"
WAYLAND_SOCK=$(basename "$(find "$RUNTIME" -maxdepth 1 -type s -name 'wayland-*' | head -n 1)")
```

- **Prepare private data and launch the app.** Create private `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` under `$RUN_DIR/app-home` with synthetic files (for example `mkdir -p "$RUN_DIR/app-home/drafts"` and `printf 'sample\n' > "$RUN_DIR/app-home/drafts/note.txt"`). Start the host application with `env -i`, passing only `PATH`, the run's `XDG_RUNTIME_DIR` and `WAYLAND_DISPLAY`, and the private directories, and record its PID:

```sh
APP_HOME="$RUN_DIR/app-home"
mkdir -p "$APP_HOME/config" "$APP_HOME/data" "$APP_HOME/cache" "$APP_HOME/drafts"
printf 'sample\n' > "$APP_HOME/drafts/note.txt"
env -i \
  PATH="$PATH" \
  XDG_RUNTIME_DIR="$RUNTIME" \
  WAYLAND_DISPLAY="$WAYLAND_SOCK" \
  HOME="$APP_HOME" \
  XDG_CONFIG_HOME="$APP_HOME/config" \
  XDG_DATA_HOME="$APP_HOME/data" \
  XDG_CACHE_HOME="$APP_HOME/cache" \
  example-app "$APP_HOME/drafts" >"$RUN_DIR/app.log" 2>&1 &
APP_PID=$!
```

- **Wait for the window and capture baseline.** Run `drive "$RUN" wait-for /windows/0/app_id '"org.example.Files"' 15000`, `drive "$RUN" wait-for /windows/0/mapped true`, then `capture "$RUN" 01-app-open`. `/windows/0/app_id` equals `"org.example.Files"`, `/windows/0/focused` is `true`, and the capture shows only the synthetic files.
- **Prove the loaded context.** Drive a pad button (`drive "$RUN" press <button>`) or phrase (`drive "$RUN" say 'Go to drafts'`) mapped in `$CTX_DIR/<app>/context.toml`. Advance the manual clock between a key action and the next action (`drive "$RUN" clock advance 500`) so key releases and client focus changes settle before the following step. Capture after each visible change (`capture "$RUN" 02-after-action`) and check the expected scene pointer (`/bar`, `/windows/0/title`, `/notice`) and the rendered window state in the PNG.
- **Clean up and confirm no process survives.** Run `scripts/verify-tehuti cleanup "$RUN"`, then confirm `$APP_PID` and every process whose environment carries `XDG_RUNTIME_DIR=$RUNTIME` has exited:

```sh
scripts/verify-tehuti cleanup "$RUN"
kill -0 "$APP_PID" 2>/dev/null && kill -TERM "$APP_PID" || true
for envfile in /proc/[0-9]*/environ; do
  if tr '\0' '\n' <"$envfile" 2>/dev/null | grep -qx "XDG_RUNTIME_DIR=$RUNTIME"; then
    pid=${envfile#/proc/}; pid=${pid%/environ}
    kill -TERM "$pid" 2>/dev/null || true
  fi
done
```

  Done when `scripts/verify-tehuti list` shows `$RUN` as `stopped` and the `/proc` check finds no matching PID.
- **Proof.** Numbered captures (PNG plus `.scene.json`), `transcript.log`, `app.log`, `session.log`, the `/windows/0/app_id` and post-action pointers, and zero surviving processes for `$RUNTIME`.

## Gotchas

- `env -i` drops host session variables (`DBUS_SESSION_BUS_ADDRESS`, `DISPLAY`, `XDG_SESSION_ID`), which keeps the app from talking to the owner's live desktop or activating a single-instance window on the host. Some toolkits still need `LANG=C.UTF-8` or `XDG_CURRENT_DESKTOP=tehuti`; add only the variable the app logs as missing.
- The driver clock is manual. Always run `drive "$RUN" clock advance 500` between a key action and the next action; without it, key-tap release timers never fire and text sent right after a focus-changing key can be lost (issue #1035).
- `scripts/verify-tehuti cleanup` stops the compositor and signals its descendants, so an app started from your shell is not a child of the compositor PID. Most Wayland clients exit when the socket closes, while helper daemons can linger; always run the `/proc/*/environ` check and kill survivors by exact PID only.
- Never point the app or `--contexts` at the owner's real `$HOME` or `~/.config/tehuti`; synthetic files under `$RUN_DIR` keep captures neutral and leave personal files untouched.

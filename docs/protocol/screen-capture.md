# Screen capture

Read this before you change whole-output capture. Every client connected to
the user's Wayland socket may capture into shm buffers through either protocol.

- `ext-output-image-capture-source-v1` provides the output source for
  `ext-image-copy-capture-v1`. Cursor sessions return stopped capture sessions.
- `wlr-screencopy-unstable-v1` offers one ARGB8888 buffer layout per
  `capture_output` frame. `copy_with_damage` copies the whole output and reports
  full damage. A `capture_output_region` frame receives `failed`.

Each client may hold four capture sessions and sixteen sources across all
manager bindings. Cursor sessions, stopped sessions and screencopy frames share
the four-session limit. Destroying an object releases its capacity. Exceeding
either limit disconnects that client.

When an output disappears or changes size, its sessions stop and pending
screencopy frames fail. Both protocols fail without writing pixels while a
secret confirmation is on screen. Client windows containing delivered secrets
are outside this guard.

The owner accepted the single unsafe shm access in principle and records its ADR.

## Check a nested capture with grim

On a running desktop, put the build of `tehuti` under test on `PATH`. From the
repository root, launch grim as Tehuti's client so it connects to the nested
Wayland socket. Close the nested window after grim finishes. Check that the
file is a nonempty PNG, then open it and check that the text is upright and
the powerline is at the bottom.

```sh
shot=$(mktemp -d)/output.png
tehuti examples grim -o tehuti "$shot"
test -s "$shot" && file "$shot"
```

To trace the capture, prefix the `tehuti` command with `WAYLAND_DEBUG=client`.
Grim 1.4.1 binds version 1 of `zwlr_screencopy_manager_v1`. On the nested
output, look for `capture_output`, then `flags(1)` and `ready` on the frame.
The `y_invert` flag accounts for the vertical flip in the nested output's
`wl_output` transform.

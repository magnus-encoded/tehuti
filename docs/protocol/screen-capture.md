# Screen capture

Read this before you change whole-output capture. Every client connected to
the user's Wayland socket may capture into shm buffers through either protocol.

- `ext-output-image-capture-source-v1` provides the output source for
  `ext-image-copy-capture-v1`. Cursor sessions return stopped capture sessions.
- `wlr-screencopy-unstable-v1` offers ARGB8888 shm for `capture_output`.
  Version 3 on a GLES output with a GPU capture source also offers a
  `linux_dmabuf` before `buffer_done`. Tehuti prefers XRGB8888, then ARGB8888,
  among formats the renderer can draw into and `zwp_linux_dmabuf_v1` advertises.
  Pixman, nested outputs, versions 1 and 2, and `ext-image-copy-capture-v1`
  offer shm only. A `capture_output_region` frame receives `failed`.

`copy` needs no change to the output. For a DMA-BUF, GLES blits the last
completed output buffer straight into the client buffer on the GPU. Tehuti
waits for the GPU write to finish before sending `ready`. It watches an
exported fence in the event loop when the driver provides one. A write that
takes longer than a second, a missing completed buffer, an import failure or a size or format mismatch yields
`failed` for that frame. The client can request another frame.

For both buffer kinds, `copy_with_damage` waits for the next completed frame
with a change to the output. Repairing an older back buffer alone does not
count. Tehuti copies the whole output and reports full damage. The test session
of `--test-driver` draws no frames, so there it is answered at once. Both kinds
use `y_invert` for the vertically flipped output transform.

Each client may hold four capture sessions and sixteen sources across all
manager bindings. Cursor sessions, stopped sessions and screencopy frames share
the four-session limit. Destroying an object releases its capacity. Exceeding
either limit disconnects that client.

When an output disappears or changes mode, its sessions stop and pending
screencopy frames fail, including frames waiting for damage. Both protocols
refuse to copy if a secret confirmation is open or the last completed frame
shows one. Closing the confirmation leaves the guard in place until a clean
frame completes. The client sees an ordinary failure. Client windows containing
delivered secrets are outside this guard.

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

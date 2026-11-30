# Screen capture

Tehuti offers whole-output `ext-output-image-capture-source-v1` and
`ext-image-copy-capture-v1` capture into shm buffers. Every client connected to
the user's Wayland socket may capture. Each client may hold four capture sessions
and sixteen sources across all manager bindings. Exceeding either limit disconnects
that client. Destroying an object releases its capacity. Cursor sessions share the
session limit and return stopped capture sessions.

Sessions stop when their output disappears or changes mode. Capture fails without
writing pixels while a secret confirmation is on screen. Client windows containing
delivered secrets are outside this guard.

The owner accepted the single unsafe shm access in principle and records its ADR.
Support for `wlr-screencopy-unstable-v1` and a grim capture check belong to the
follow-up [#957](https://github.com/magnus-encoded/tehuti/issues/957).

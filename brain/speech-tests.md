# Speech tests

Live dispatch emits `TranscriptReceived` even for a stale transcript. A test
reply must stop before that effect, including after the page closes. The
session number distinguishes test replies without keeping an old page alive.

The speech process offers two polling methods. `poll_replies` preserves
engine, location, timing and fallback details. `poll` returns only the input.

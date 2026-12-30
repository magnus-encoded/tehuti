# Checking the speech engines

The [pinned C API](https://github.com/dkaraush/tinyasr/blob/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/include/tinyasr.h)
reports version 10. It takes one language code per file and 16 kHz mono
floating-point samples. For a recorded clip, use the sidecar’s
`Speech.transcribe_take` with the original signed 16-bit PCM frames so the
check covers gain adjustment, context and the silence retry.

The Input page screenshot test writes `input-page.png` and
`input-tinyasr.png` under `SHOT_DIR`. The cyan square marks the saved engine.
The outline follows focus independently.

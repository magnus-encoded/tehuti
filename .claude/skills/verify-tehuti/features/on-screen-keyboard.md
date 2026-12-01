# On-screen keyboard

The on-screen keyboard types into the focused client with the pad, or with dictation into its draft. It docks along the bottom; the focused window shrinks to sit above it.

## Sub-features

- `osk-voice-open` opens it from the spoken tool word `keyboard`, in any context.
- `osk-pad-open` opens it with Y when the focused client is a text field or terminal.
- `osk-type` moves the key highlight with the d-pad or sticks and types the highlighted key with A; a Y tap types a space.
- `osk-dictate` holds Y for 300 ms to dictate into the draft.
- `osk-send` sends the draft with Menu (start): types it, presses Enter, keeps the keyboard open.
- `osk-close` closes it with B.

## How to get to it (user POV)

- Say `keyboard`, or press Y while a terminal or text field has focus.

## Driving it with verify-tehuti

Preconditions:

- `RUN` from `scripts/verify-tehuti launch --bin "$BIN" --terminal`; doctor all `ok`; the terminal is focused (`/windows/0/focused` is `true`).

- **Open by voice.** Run `drive "$RUN" say keyboard`, `drive "$RUN" wait-for /overlays/keyboard true`, then `capture "$RUN" 01-keyboard`. `/keyboard` is `true`, the bar gains a `Keyboard` segment, the keyboard is docked at the bottom and the terminal's geometry shrinks above it.
- **Open by pad.** From closed, `drive "$RUN" press Y`, then the same wait and capture.
- **Type and send.** Move the highlight with `press dpad_right` / `press dpad_down`, type with `press A`, then `press start`; capture after each. The draft line under the keys and the terminal's next capture show the text; the terminal shows the line after send.
- **Close.** `drive "$RUN" press B`, `drive "$RUN" wait-for /overlays/keyboard false`.
- **Proof.** Captures before and after each key, and the terminal's own output in the capture after send.

## Gotchas

- The scene exposes only open or closed; the draft and the highlighted key exist only in the PNG. Prove typing by reading the captures.
- `text` and `key` bypass the keyboard and write straight to the client; they prove nothing about the keyboard.
- Dictation needs speech; `say` while the keyboard is open goes through the driver's final-transcript path, not the microphone.
- The draft line notes `draft · not synced`; that is the draft's own state, not an error.

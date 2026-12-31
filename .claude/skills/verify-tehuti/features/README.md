# Feature map

One file per user-facing feature area. Each says what the user does, how to drive the same path with `scripts/verify-tehuti`, and what goes wrong.

CI runs [scripts/journeys](../../../../scripts/journeys) against the built program using [tests/journeys](../../../../tests/journeys).

## Baseline

Every recipe starts from a run that `launch` returned and `doctor` passed:

```sh
RUN=$(scripts/verify-tehuti launch --bin "$BIN" --terminal)
scripts/verify-tehuti doctor "$RUN"
```

That gives a 1280x720 headless output, one focused `foot` window titled `Verify terminal`, the seeded contexts (launcher destinations `Library` and `Library notes`, routes that raise a notice), level `App` and clock `0`. In the recipes, `drive` and `capture` are short for `scripts/verify-tehuti drive` and `scripts/verify-tehuti capture`.

## Driving conventions

- Every action is a pad button or a final transcript (`say`). `text` and `key` stand for context actions, not user journeys.
- Every assertion is a `wait-for` on a scene pointer. Time moves only with `clock advance`; any hold or timeout in a feature needs one.
- Capture at the start and after each visible change, numbered in journey order.
- Finish with `scripts/verify-tehuti cleanup "$RUN"`, including after a failure.

## Reporting

For each sub-feature you claim, give the capture names and the pointer that proved it. For each one you skipped, give the reason (needs two windows, needs a microphone, ends the session). A recipe marked unproven below is a starting point; correct the file when the product disagrees.

## Feature file contract

Each file has exactly these sections: `Sub-features` (named ids, one line each), `How to get to it (user POV)`, `Driving it with verify-tehuti` (preconditions, then one bullet per step: the action, the commands, the expected pointers and capture), and `Gotchas`. Add a file when a new user path appears; edit the matching file when a change moves one.

## Features

| File | Area | Proven with the skill |
| --- | --- | --- |
| [launcher.md](launcher.md) | Voice launcher, d-pad selection, Confirm, Back | open, move, choose, cancel |
| [system-menu-and-settings.md](system-menu-and-settings.md) | Guide-hold system menu, settings pages | open menu, open settings, display fixture, close; screenshot entry unproven |
| [on-screen-keyboard.md](on-screen-keyboard.md) | Docked keyboard, typing, send | open by voice, close; Y open, typing and send unproven |
| [columns-focus.md](columns-focus.md) | App and Columns levels, column focus | level toggle; bumper focus unproven (needs two windows) |
| [bar-and-notices.md](bar-and-notices.md) | Bar segments, notices | segments, `Keyboard` segment, route notice |
| [installed-apps.md](installed-apps.md) | Host-installed app in a private run, `--contexts`, cleanup | unproven |

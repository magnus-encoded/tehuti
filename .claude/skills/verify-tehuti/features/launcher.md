# Launcher

The launcher lets a user say what to open and pick it from a ranked list with the pad. Rows come from desktop entries and from the user's own destinations; choosing a row runs its route (start an app, or an action such as a notice).

## Sub-features

- `launcher-speech` opens the list from a spoken `open <words>` (also `åpne <words>`) over any window.
- `launcher-new` opens the creation list from `new` or `new <words>`.
- `launcher-project` opens the project list from `work on <words>` or `work <words>`.
- `launcher-select` moves the highlight with the d-pad and runs the highlighted row with Confirm (A).
- `launcher-cancel` closes the list with Back (B) and leaves focus where it was.
- `launcher-reask` replaces the list when the user speaks again while it is open.
- `launcher-auto` runs the highlighted row on its own after a delay, unless the user moved the highlight.

## How to get to it (user POV)

- Hold the push-to-talk button and say `open library` (any `open <words>`), with or without a focused window.
- Say `new` or `new <words>` for creation destinations.
- Say `work on <project>` for project destinations.

## Driving it with verify-tehuti

Preconditions:

- `RUN` from `scripts/verify-tehuti launch --bin "$BIN" --terminal` with the seeded contexts (destinations `Library` and `Library notes`, each raising a notice).
- `scripts/verify-tehuti doctor "$RUN"` is all `ok`; `/windows/0/mapped` is `true`.

- **Baseline.** Capture the terminal before speaking. Run `scripts/verify-tehuti capture "$RUN" 01-before`. `/launcher` is `null` and `/windows/0/focused` is `true`.
- **Open by voice.** Say `open library`. Run `scripts/verify-tehuti drive "$RUN" say 'open library'` then `scripts/verify-tehuti drive "$RUN" wait-for /launcher/rows/0/name '"Library"'`, then `capture "$RUN" 02-launcher`. `/launcher/rows/0/name` is `Library` and `Library notes` is among the rows, `/launcher/selection` is `0`, `/focus` is unchanged and the terminal stays visible behind the panel.
- **Move the highlight.** Press down. Run `drive "$RUN" press dpad_down`, `drive "$RUN" wait-for /launcher/selection 1`, then `capture "$RUN" 03-highlight-second`. Capture shows the second row highlighted (on a desktop machine it may be a system app, which is why the next step moves back before choosing).
- **Choose.** Press up and Confirm. Run `drive "$RUN" press dpad_up`, `drive "$RUN" press A`, then `drive "$RUN" wait-for /notice '"Library"'` and `capture "$RUN" 04-chosen`. `/launcher` is `null` and the notice reads `Library` (the route's side effect).
- **Cancel.** Say `open library` again, then press B. Run `drive "$RUN" say 'open library'`, `drive "$RUN" wait-for /launcher/rows/0/name '"Library"'`, `drive "$RUN" press B`, `drive "$RUN" wait-for /launcher null`. `/focus` is unchanged and `/notice` still holds the earlier value.
- **Proof.** The numbered captures (PNG plus `.scene.json`) and `transcript.log` in the run's evidence directory.

## Gotchas

- The clock is manual. `clock advance` while the list is open can run the highlighted row through the auto-open timer; any d-pad move stops that timer. Advance the clock only after choosing or cancelling.
- Seeded rows sit among the system's desktop entries (`/usr/share/applications` stays visible). Choosing an app row starts that real program inside the test session; it gets the run's private HOME, but it is still a real process. Prove routes with notice destinations, or with `foot`.
- `open` alone is not a launcher request; the verb needs at least one query word.
- A context phrase that matches exactly beats the reserved verbs only for `new <words>`; `open <words>` always reaches the launcher.

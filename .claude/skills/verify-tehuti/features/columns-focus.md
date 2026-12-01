# Levels and column focus

Windows sit in columns. A Guide tap switches between App level (pad input goes to the focused app) and Columns level (the pad moves between windows).

## Sub-features

- `level-toggle` switches `/level` between `App` and `Columns` with a Guide tap shorter than 500 ms.
- `column-focus` moves focus to the previous or next column with LB / RB at Columns level.

## How to get to it (user POV)

- Tap Guide, move with the bumpers, tap Guide again to hand the pad back to the app.

## Driving it with verify-tehuti

Preconditions:

- `RUN` from `scripts/verify-tehuti launch --bin "$BIN" --terminal`; doctor all `ok`.
- For column focus, a second window: open one through a route that starts `foot`, or launch with a context whose destination starts `foot`.

- **Toggle level.** Run `drive "$RUN" press guide`, `drive "$RUN" wait-for /level '"Columns"'`, capture; then `press guide` and `wait-for /level '"App"'`.
- **Move focus.** At Columns, `drive "$RUN" press right_bumper`, `drive "$RUN" wait-for /focus 1`, capture; `press left_bumper`, `wait-for /focus 0`.
- **Proof.** `/level` and `/focus` in the scene files, plus the focus border in the captures.

## Gotchas

- `press guide` is a tap with no clock advance, so it is always under the 500 ms menu threshold. A `hold guide` followed by `clock advance 500` opens the system menu instead.
- With one window, LB and RB have nowhere to go; a column-focus claim needs two windows.

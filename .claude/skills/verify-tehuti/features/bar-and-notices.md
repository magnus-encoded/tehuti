# Bar and notices

The bar along the bottom shows segments for the focused app and title, open tools (such as `Keyboard`) and a time readout on the right. Notices are short messages raised by routes and the system.

## Sub-features

- `bar-segments` lists app, title and tool segments for the current state.
- `adjuster-ticker` shows the open adjuster’s controls and restores context entries on Back.
- `bar-time` shows the time readout on the right.
- `notice` shows the newest message; `notices` keeps the recent ones.

## How to get to it (user POV)

- Always visible; a notice follows a route that raises one (a seeded launcher destination) or a system action.

## Driving it with verify-tehuti

Preconditions:

- `RUN` from `scripts/verify-tehuti launch --bin "$BIN" --terminal`; doctor all `ok`.

- **Segments.** `drive "$RUN" wait-for /bar '["Foot","Verify terminal"]'`, then open the keyboard (`say keyboard`) and check the bar gains `Keyboard`.
- **Notice.** Run the launcher's choose step (`launcher.md`); `wait-for /notice '"Library"'` and capture.
- **Adjuster ticker.** Seed a focused context with `[ticker] enabled = true` and a button mapping. Capture `01-before-stack`, say `stack`, wait for `/ticker/0` to equal `"Left -> Merge or expel left"`, and capture `02-stack`. Press B, wait for `/ticker` to equal the first scene’s entries, and capture `03-after-back`. Compare `/ticker` and all three PNGs.
- **Proof.** `/bar`, `/notice` and `/notices` in the scene files, and the captures.

## Gotchas

- `/notice` also carries the system menu text while the menu is open.
- The time readout showed `00:00` in every driver capture so far; it is not in the scene, so judge it only from the PNG.

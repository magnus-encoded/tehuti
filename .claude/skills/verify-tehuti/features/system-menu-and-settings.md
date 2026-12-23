# System menu and settings

The system menu is the pad's way out of any app: session commands, the task monitor, settings, a screenshot and screen recording. Settings is a full-screen overlay with Display, Input, Wallpaper and Updates pages.

## Sub-features

- `menu-open` opens the menu when Guide is held for half a second; a shorter tap changes level instead (see `columns-focus.md`).
- `menu-close` closes it with B or Guide.
- `menu-confirm` asks a second Confirm before a session or power command (log out, restart Tehuti, switch to Plasma, and reboot or shut down when configured).
- `menu-screenshot` and `menu-recording` write a PNG or a recording.
- `settings-pages` opens Display, Input, Wallpaper and Updates from the settings list; B steps back and closes.
- `update-markers` shows an amber dot on the bar clock, the menu's `SETTINGS` row and the `UPDATES` row while a newer release is available.

## How to get to it (user POV)

- Hold Guide until the menu shows, move with the d-pad, press A on an entry.
- Settings is the `SETTINGS` entry; inside, d-pad moves, A opens a page, B goes back.

## Driving it with verify-tehuti

Preconditions:

- `RUN` from `scripts/verify-tehuti launch --bin "$BIN" --terminal`; doctor all `ok`.

- **Open the menu.** Hold Guide past the threshold. Run `drive "$RUN" hold guide`, `drive "$RUN" clock advance 500`, `drive "$RUN" release guide`, `drive "$RUN" wait-for /overlays/menu true`, then `capture "$RUN" 01-system-menu`. `/menu_text` lists the entries with `>` on the highlighted one and ends `B OR GUIDE CLOSE`.
- **Open settings.** Run `drive "$RUN" menu-select SETTINGS` (it prints the scene with `> SETTINGS`), `drive "$RUN" press A`, `drive "$RUN" wait-for /overlays/settings true`, then `capture "$RUN" 02-settings`. Capture shows the `SETTINGS` list with the build's version and hash.
- **Fill a page.** `drive "$RUN" fixture display` or `fixture input` fills that page with invented hardware so it renders the same on every machine; navigate with `press dpad_down` / `press A` and capture each page.
- **Fake an update.** `drive "$RUN" fixture update 9.9.9` makes the session treat 9.9.9 as the newest release; it runs no update script. `wait-for /update/available '"9.9.9"'`, then capture the bar (amber dot by the clock), the menu (dot beside `SETTINGS`) and settings (dot on `UPDATES`); the Updates page shows an enabled Install row. Scene pointers: `/update/bar_marker`, `/update/menu_settings_marker` (only while the menu is open), `/update/updates_tab_marker`, `/update/install_enabled`.
- **Close.** `drive "$RUN" press B` until `wait-for /overlays/settings false`; for the menu, `press B` and `wait-for /overlays/menu false`.
- **Screenshot entry.** `menu-select SCREENSHOT`, `press A`; a PNG appears in the run's `pictures/`.
- **Proof.** The captures, `/overlays/*` and `/menu_text` pointers in their scene files, and for screenshots the PNG in `pictures/`. Under `--test-driver`, recording uses a fake runtime: no ffmpeg runs and only `timeline.jsonl` appears, with no video in `home/Videos/Recordings/`; use `cargo test -p tehuti --lib recording` for real encoder proof.

## Gotchas

- Never Confirm `LOG OUT`, `RESTART TEHUTI` or `SWITCH TO PLASMA` twice: the test session exits with a status and the run ends. Prove the first Confirm (the menu asks again) and back out with B.
- While the menu is open `/notice` carries the menu text too; assert menu state on `/overlays/menu` and `/menu_text`, not `/notice`.
- The entries come from the run's own config directory, so `REBOOT` and `SHUT DOWN` only appear when a test config adds them.
- Settings changes write into the run's private config and state, never the owner's.
- A Guide press shorter than 500 ms of driver clock is a level tap, not a menu hold; always advance the clock between `hold` and `release`.

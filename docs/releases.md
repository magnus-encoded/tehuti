# Release channel

Tags publish GitHub pre-releases. A candidate becomes the latest release only
after a person reviews its smoke screenshots and promotes it.
Installers using `releases/latest`, including `scripts/install-release` without
a tag, receive promoted builds. An explicit tag installs that candidate.

The release workflow builds both architectures and runs a headless nested
session against the packaged x86_64 binary using the matching `tehuti-drive`.
It captures `start-screen.png`, `bar.png`, `launcher.png`, `settings.png` and
`keyboard.png`. The launcher appears over a terminal window. The driver waits
for each scene before capturing it. Successful captures become release assets;
failed runs retain workflow artifacts and a session log. This smoke check uses
isolated runtime and configuration directories and stops its test sessions.

To publish an existing tag, run the release workflow with action `publish`
and that tag. Publishing requires both architecture builds and the smoke job
to pass. Publishing again resets the release to pre-release status.

Review all five PNG assets on the candidate release. Check that the start screen,
bar text, launcher rows, settings controls and keyboard are visible and legible.
Then run the release workflow from main with action `promote` and the candidate
tag, such as `v1.2.0`. Promotion requires all five assets, clears pre-release
status and explicitly marks the release latest. The dispatch records who chose
to promote it. Asset presence checks support the human review; they do not judge
visual quality.

Screenshots render on the wallpaper of the tag's major version (v0 is
`apteribis`, v1 `bostrychia`, in codename order), taken from the packed
`wallpapers.pak` in the release archive. The README hero links
`releases/latest/download/start-screen.png`, which follows each promotion.

For a local smoke run, build both binaries with `cargo build --locked -p tehuti
--bins`, install `foot` and Python Pillow, then copy a `wallpapers.pak` (see docs/wallpapers.md) into that directory and run `TAG=v0.1.0 scripts/release-smoke target/debug smoke`.
For a custom Cargo target directory, pass its binary directory instead.
Promotion can also run as `scripts/promote-release v1.2.0` with an authenticated
GitHub CLI and the release repository selected.

Pixel comparisons and deliberate golden updates are documented in [Visual regression tests](visual-tests.md).

## Session updates

The session checks for updates every six hours. Settings has an Updates page
with four rows:

- Channel: left and right on the D-pad choose `latest` or `prerelease`. The
  choice is saved with the input choices in `~/.config/tehuti/update-channel`,
  overrides `TEHUTI_CHANNEL`, and starts a check on the new channel at once.
  The page drops the old channel's newer release until that check answers.
- Install: A opens confirmation, and a fresh A press runs `tehuti-update` on the
  chosen channel. B cancels.
- Restart: active only when the installed binary's version differs from the
  running one and no update or rollback is running. A asks for confirmation. A
  second A saves the open windows to `restart-session.json` in the state
  directory, then exits with status 75, which `dist/tehuti-session` treats as
  "start again". The next start restores those windows, whether or not Session
  Restore is on.
- Previous version: A asks for confirmation; a second A rolls back.

While a newer release waits, a dot marks the start of the bar's status segment
beside the clock, the system menu's SETTINGS row and the Updates tab. The bar
dot cannot be focused. All three clear once that version is installed or
skipped.

Say “update” to open the Updates page with Install focused, unless a focused or
global context maps that phrase. “previous version” is reserved and opens the
Updates page with Previous version focused.

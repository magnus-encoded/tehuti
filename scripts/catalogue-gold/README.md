# Catalogue gold set and scorer

Measures any ranker that picks an app action from a spoken command (#963).

Case file: `gold/<app>.cases.jsonl`, one JSON object per line:
`{"app", "transcript", "expected_action", "difficulty", "kept_ok": [optional]}`.
Actions are menu paths such as `File > New > Folder`. `gold/<app>.catalogue.txt`
lists the candidate actions for that app. `kept_ok` lists other actions that are
also acceptable in the kept set.

Ranker: a command run once per case. It reads `{"app", "transcript", "actions"}`
as JSON on stdin and prints `{"ranked": [...]}`, best first.

    python3 scripts/catalogue-gold/score.py --ranker "python3 baseline.py" --out result.json

Prints top-1 (expected action first), kept-set accuracy (first is the expected
action or in `kept_ok`), and p50/p95 latency per call, plus the JSON result.
The seed set has 50 cases each for the file manager (Dolphin) and the text
editor (Kate). `baseline.py` ranks by word overlap.

Difficulty is `easy` (direct wording), `paraphrase` (indirect wording or goals),
`ambiguous` (multiple plausible actions, with alternatives in `kept_ok`), or
`none` (the requested action is absent from the catalogue). For `none`,
`expected_action` is JSON `null`; a ranker abstains by returning
`{"ranked": []}`. The scorer reports accuracy per app and per difficulty in
both text and JSON (`per_app` and `per_difficulty`).

The catalogues contain leaf menu paths from fresh `LC_ALL=C` AT-SPI snapshots,
committed beside the cases as `gold/<app>.snapshot.json`. Menu containers are
excluded. Cases use those exact paths, including ellipses. `none` means no match
in that snapshot; unopened dynamic menus and non-menu controls can expose more.
The research note records the remapping and coverage limits.

## Model rankers and retained options

`jev.py` uses the installed `typesafe-sdk` and `TYPESAFE_API_KEY`. Set
`TYPESAFE_MODEL` to select a model; the default is `jev-1.14.0`. It asks a Choice
over menus (including no match) and conditional Choices within each menu in one
request. An action's probability is its menu probability multiplied by its
conditional probability. This keeps each Choice within the API's option limit.

    TYPESAFE_API_KEY=... python3 score.py --ranker "python3 jev.py" --out jev.json --trace jev.jsonl

`frontier.py` uses an installed, authenticated Codex CLI with model
`gpt-6.1-sol` and structured output. Set `FRONTIER_RUN_DIR` to a fresh directory:
exclusive request files enforce a maximum of 100 CLI invocations across concurrent
callers. Responses are saved before parsing. Failed requests consume budget.
Run a smoke call and the batch in the same directory so both consume the same
budget. A successful smoke on a gold case can count toward the measurement. Run
sequentially (the default) to stop on the first failure. Keep the directory when
resuming a run. Structured output uses an options list with path and probability
fields; the adapter converts it to the scorer's probabilities map.

    FRONTIER_RUN_DIR=/path/to/run python3 score.py --ranker "python3 frontier.py" --out frontier.json --trace frontier.jsonl

Rankers may also return `probabilities`, keyed by exact menu paths plus
`__none__`. The scorer validates their range and total mass. `--trace` records
per-case responses, latency and retained options; `--jobs` controls concurrent
calls (default one). Latency includes process and client startup.

`kept_set` preserves the original metric: the first answer is the expected
answer or an acceptable alternative. `retained_recall` measures whether the
expected answer survives probability trimming. `retained_acceptable` also accepts
any `kept_ok` alternative. The trimming mirrors `choice::confidence_decision`:
a winner at probability 0.80 with margin 0.50 keeps only itself; otherwise keep
descending options until mass 0.95 or the next option is below 0.05. If none
survives, retain the whole list. No-match is a candidate representing abstention.
Rankers without probabilities get a singleton retained set and no run candidate.
This is an offline policy measurement; destructive actions still need confirmation.

Saved measurements live in `results/<date>/`. Replay their metrics without
network calls:

    python3 scripts/catalogue-gold/report.py scripts/catalogue-gold/results/2026-12-17

## AT-SPI snapshots

`/usr/bin/python3 action_snapshot.py harvest APP > snapshot.json` reads one
registered application's menu actions. It needs PyGObject and the Atspi 2.0
typelib. `python3 action_snapshot.py diff before.json after.json` reports
`added`, `lost` and `renamed` actions. Diff needs only the Python standard library.

A snapshot is a sorted JSON list of
`{app, menu_path, label, shortcut?, destructive, role?, parent_role?, has_submenu?}`.
The harvester records AT-SPI roles and whether an entry owns a menu or popup menu.
Qt exposes containers as menu items too. The catalogue builder excludes parent
paths, entries owning submenus, and empty-path menus or items directly under
menu bars or popup menus. Build each catalogue with
`python3 build_catalogue.py gold/APP.snapshot.json > gold/APP.catalogue.txt`.
`menu_path` contains the ancestor menu labels; `label` names the action itself.
The optional shortcut uses only the third field of an AT-SPI Action key
binding (`mnemonic;full key path;accelerator`). Empty accelerators and bindings
without exactly three fields omit the shortcut, since they cannot distinguish
a mnemonic from an accelerator. The destructive
word table lives in `action_snapshot.py`; it is an English label heuristic.
Harvesting neither opens menus nor invokes actions, so the snapshot contains
only actions the application exposes in its current accessibility tree.

Renames pair unmatched actions in the same app, first by identical parent path,
then by identical label. Each match must be unique in both directions;
ambiguous matches remain added and lost. Shortcut or destructive changes remain
added and lost. JSON uses two-space indentation and a final newline.
`walk_tree(root)` yields each accessible and its ancestors, retaining accessible
objects for callers that need to resolve a menu path.

For a private `verify-tehuti` run, source its `run.env` and export
`DBUS_SESSION_BUS_ADDRESS=$BUS`, `XDG_RUNTIME_DIR=$RUNTIME`, and the run's
`WAYLAND_DISPLAY`. Use the run's private HOME for every app. Start
`/usr/lib/at-spi2-registryd` on that bus if registry activation fails. Set
`LC_ALL=C` before launching both the apps and the harvester, so menu labels use
the same locale across restarts. Launch Qt
apps with `QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 QT_ACCESSIBILITY=1`; launch GTK
apps with `GTK_A11Y=always` and without `NO_AT_BRIDGE=1`. Keep the registry and
clients alive while harvesting, then stop their recorded PIDs and clean up the
verify run. No system package installation is part of the tool.

Run the CLI regression checks with
`python3 -m unittest discover -s scripts -p 'test_action_snapshot.py'`.
AC2 also runs as the Rust integration test
`snapshot_diff_reports_added_lost_and_renamed`, which drives the same CLI.

For an isolated Xvfb session with fresh app homes and no live desktop access:

    bash scripts/catalogue-gold/harvest-headless.sh .scratch/issue-963-harvest

The script starts the installed file manager and editor, retries the fixed
harvester until each app registers, and stops its recorded process IDs. It needs
Xvfb, D-Bus, the apps and the AT-SPI dependencies already installed.

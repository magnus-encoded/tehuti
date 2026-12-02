# End-to-end action runner

Part 4 of #964. Drives a private headless Tehuti with typed transcripts and checks each command's side effect, so the action catalogue (#963) can prove actions really run. Typed transcripts only: speech errors never mix in.

## Run

```sh
scripts/e2e-actions/run [--bin DIR] STEPS_FILE...
```

`DIR` holds `tehuti` and `tehuti-drive` (see the verify-tehuti skill, `build --remote`). The runner starts one session per file through `.claude/skills/verify-tehuti/scripts/verify-tehuti`, always cleans up, and exits 0 only when every step passes. Per step it saves `NN-name.png` and `NN-name.scene.json` in the run's evidence directory (`.scratch/verify-tehuti/RUN/`).

## Steps file

One file per app. `key: value` lines; `#` starts a comment.

| Line | Meaning |
| --- | --- |
| `app: NAME` | Label in the summary |
| `launch: ARGS` | Extra `verify-tehuti launch` arguments (`--terminal`, `--contexts DIR`) |
| `say: TEXT` | Starts a step: deliver TEXT as a final transcript |
| `expect: pointer /json/pointer JSON` | Scene value equals JSON within 2 s (`wait-for`) |
| `expect: windows-added N` | At least N more windows than before the step |
| `expect: file GLOB` | A file matching GLOB (relative to the run's evidence directory, e.g. `pictures/*.png`) appears |

A step passes when all its expectations hold; a failing one prints what it wanted and what the scene held. Before each step, the runner dismisses overlays and the launcher with Back and returns to the App level with Guide. It checks that baseline before delivering the transcript; windows and files persist.

Example for #963: `say: open files` then `expect: windows-added 1`. Files here: `terminal.steps` (keyboard and launcher in one session), `fail-demo.steps` (a made-up command that must fail).

Run the headless isolation regression checks with `VERIFY_TEHUTI_BIN=DIR python3 scripts/e2e-actions/test-reset.py`. They exercise both command orders and reset from open shell surfaces and the Columns level.

# Focused app menu intent accuracy, 2026-12-17

The spike has fresh catalogues and baseline and Jev measurements. The frontier
measurement is missing: its initial adapter failed to parse the CLI response,
and the submitted batch consumed the call budget. This does not meet the spike's
full Done when in #963. Keep the PR draft and leave the issue open.

## Inputs and coverage

The file manager and editor both expose menus through AT-SPI. These are installed
26.12.0 releases, launched in fresh private homes on an isolated Xvfb display and
D-Bus session, with `LC_ALL=C` and Qt accessibility enabled. The recipe invokes
the fixed `action_snapshot.py`; it neither opens menus nor invokes actions.
A second fresh run matched both committed snapshots byte for byte.

| App | Harvested entries including containers | Leaf paths in catalogue | Entries exposing shortcuts |
|---|---:|---:|---:|
| File manager (`dolphin`) | 276 | 245 | 0 |
| Editor (`kate`) | 393 | 348 | 0 |

The catalogues and full snapshots are in
[`scripts/catalogue-gold/gold/`](../../scripts/catalogue-gold/gold/).
Catalogue paths retain exact labels and exclude every path that prefixes another
path. Both apps expose nested menus, including editor scripts and language tools.
An accessible menu container is insufficient evidence that its dynamic children
are present: the file manager exposes Create New without Folder or Text File.
There is no independent inventory of all app actions, so these counts do not
measure a percentage of complete app coverage. Sidebars, shortcuts, context menus,
lazy children and state-dependent actions remain outside this measurement.
No shortcut can be recovered from the AT-SPI accelerator field in these snapshots.
The destructive boolean is an English label heuristic, not app-provided safety data.

Seven cases move to `none`: four file manager commands (new folder, downloads,
trash location, and a fresh document), and three editor commands (indent, unindent,
and next bookmark). Three old `none` cases gain real menu matches: compare files,
compile and run C++, and text to speech. The generic compile command is mapped to
the exposed C++ command; no compilation is executed. This is an intent label,
not evidence that a compiler is configured. All other expected and acceptable
paths are remapped, including moved menus and ellipses. Unavailable alternatives
are removed; comment and uncomment share Toggle Comment. The bookmark case has
no Next Bookmark action in this document state and remains `none` even though
Toggle Bookmark exists.

There are still fifty commands per app. The file manager has four easy,
twenty-four paraphrase, nine ambiguous and thirteen none cases. The editor has
five easy, twenty-five paraphrase, nine ambiguous and eleven none cases.
These are the existing authored transcript cases, not recordings or a sampled
user study. No speech recognition, live focus detection, invocation or phrase
learning is measured. Exact and learned phrase layers have no results here.

## Method

The overlap baseline always ranks an action and cannot abstain. Jev uses the
installed TypeSafe SDK and the pinned returned model `jev-1.14.0`. One request
contains a menu Choice with a no-match option, plus a conditional Choice per
menu. Each conditional question explicitly assumes that menu contains the intended
action. Multiplying menu and conditional probabilities yields the action ranking.
This decomposition accommodates the editor catalogue beyond a single Choice's
option limit. Questions receive the transcript, focused app name and catalogue,
without gold labels. The prompt is fixed across all cases; there is no tuning on
observed results. Model distributions and end-to-end subprocess timings are saved
in compressed per-case traces beside aggregate JSON under
[`results/2026-12-17/`](../../scripts/catalogue-gold/results/2026-12-17/).

Top-1 requires the exact expected answer. The scorer's existing `kept_set` metric
actually means an acceptable *first* answer: expected or in `kept_ok`. It is
reported as Acceptable first below. Retained recall is the separate operational
metric: the expected answer survives the current core trimming policy. The policy
keeps only a run-gate winner; otherwise it accumulates descending probability to
0.95, stopping before any option below 0.05. If no option survives, it keeps the
whole list. No-match is represented as an abstention candidate, including when
mixed with actions in an uncertain kept set. This would require an explicit
cancel/no-match entry in a future choice UI. Baseline retention uses only its
first answer because word overlap supplies no probabilities.

Latency includes process startup, SDK initialization and network time, measured
with `perf_counter` around the ranker subprocess. Baseline ran sequentially;
Jev ran with four concurrent case processes. Quantiles use the scorer's nearest
rounded index. These are single runs with different load and concurrency, not
controlled service-only latency comparisons or confidence intervals.

## Results

| Layer | App | Difficulty | N | Top-1 % | Acceptable first % | Retained recall % | p50 ms | p95 ms |
|---|---|---|---:|---:|---:|---:|---:|---:|
| baseline | all | all | 100 | 12.0 | 12.0 | 12.0 | 22.4 | 23.3 |
| baseline | all | easy | 9 | 88.9 | 88.9 | 88.9 | 22.5 | 22.8 |
| baseline | all | paraphrase | 49 | 4.1 | 4.1 | 4.1 | 22.4 | 23.3 |
| baseline | all | ambiguous | 18 | 11.1 | 11.1 | 11.1 | 22.4 | 22.9 |
| baseline | all | none | 24 | 0.0 | 0.0 | 0.0 | 22.5 | 23.5 |
| baseline | dolphin | all | 50 | 12.0 | 12.0 | 12.0 | 22.2 | 23.1 |
| baseline | dolphin | easy | 4 | 100.0 | 100.0 | 100.0 | 22.4 | 22.6 |
| baseline | dolphin | paraphrase | 24 | 4.2 | 4.2 | 4.2 | 22.2 | 22.6 |
| baseline | dolphin | ambiguous | 9 | 11.1 | 11.1 | 11.1 | 22.2 | 23.2 |
| baseline | dolphin | none | 13 | 0.0 | 0.0 | 0.0 | 22.2 | 23.1 |
| baseline | kate | all | 50 | 12.0 | 12.0 | 12.0 | 22.6 | 23.4 |
| baseline | kate | easy | 5 | 80.0 | 80.0 | 80.0 | 22.5 | 22.8 |
| baseline | kate | paraphrase | 25 | 4.0 | 4.0 | 4.0 | 22.6 | 23.4 |
| baseline | kate | ambiguous | 9 | 11.1 | 11.1 | 11.1 | 22.8 | 22.9 |
| baseline | kate | none | 11 | 0.0 | 0.0 | 0.0 | 22.6 | 25.0 |
| jev | all | all | 100 | 74.0 | 79.0 | 99.0 | 721.7 | 1278.9 |
| jev | all | easy | 9 | 100.0 | 100.0 | 100.0 | 800.6 | 1263.6 |
| jev | all | paraphrase | 49 | 73.5 | 73.5 | 100.0 | 748.1 | 1359.3 |
| jev | all | ambiguous | 18 | 33.3 | 61.1 | 94.4 | 683.1 | 736.1 |
| jev | all | none | 24 | 95.8 | 95.8 | 100.0 | 721.7 | 850.4 |
| jev | dolphin | all | 50 | 68.0 | 74.0 | 100.0 | 686.9 | 831.6 |
| jev | dolphin | easy | 4 | 100.0 | 100.0 | 100.0 | 732.1 | 800.6 |
| jev | dolphin | paraphrase | 24 | 62.5 | 62.5 | 100.0 | 685.4 | 749.8 |
| jev | dolphin | ambiguous | 9 | 33.3 | 66.7 | 100.0 | 683.3 | 736.1 |
| jev | dolphin | none | 13 | 92.3 | 92.3 | 100.0 | 718.1 | 850.4 |
| jev | kate | all | 50 | 80.0 | 84.0 | 98.0 | 804.4 | 1359.3 |
| jev | kate | easy | 5 | 100.0 | 100.0 | 100.0 | 806.2 | 1263.6 |
| jev | kate | paraphrase | 25 | 84.0 | 84.0 | 100.0 | 1003.3 | 1386.8 |
| jev | kate | ambiguous | 9 | 33.3 | 55.6 | 88.9 | 683.1 | 812.5 |
| jev | kate | none | 11 | 100.0 | 100.0 | 100.0 | 760.3 | 813.7 |

The frontier layer is **not measured on either app at any difficulty**. The
installed authenticated Claude CLI was available (version 2.1.348, model alias
`opus`). The initial adapter asked for JSON in free text and expected a
`probabilities` field; the first collected result lacked it and raised
`KeyError: probabilities`. All one hundred case invocations had been submitted
to the executor, which waited for the batch on failure. Their outputs were not
saved, so neither usable accuracy nor latency can be recovered. No live retry was
made. The final adapter uses the CLI's structured-output envelope and reserves
exclusive request files before invocation, enforcing the cap across concurrent
processes and retaining raw responses. Its contract tests pass; it has no live
result. `frontier.json` records this failure rather than inventing measurements.

## Implications for choice thresholds

`crates/core/src/choice/mod.rs` currently sets `KEPT_PROBABILITY_TARGET = 0.95`,
`RUN_PROBABILITY = 0.80`, `RUN_MARGIN = 0.50`, and
`MIN_OPTION_PROBABILITY = 0.05`. The offline policy includes no-match when computing
the margin. It measures candidates for run or confirmation; destructive or unknown
safety status still requires confirmation.

Jev retains the expected answer on 99 of 100 cases, versus 74 correct first
answers. Mean retained size is 2.06: 2.22 for the file manager and 1.90 for the
editor. The largest set has six options. Thus these distributions support a
small choice UI on this seed set. The cumulative target is a useful starting
point, not a measured guarantee of calibration or universal recall.

The single miss is “tidy these rows.” The expected Sort Selected Text
Alphabetically has probability 0.0231, below the option floor. Clean Indentation,
no-match, and Remove Trailing and Leading Spaces survive instead. Raising only
`KEPT_PROBABILITY_TARGET` cannot recover an option excluded by the floor. Review
that floor jointly with ambiguity labels on a held-out set before choosing new
values; this command also admits plausible interpretations absent from `kept_ok`.

Fifty-one cases meet both run thresholds, all with correct first answers:
twenty-four file manager and twenty-seven editor cases. Fifteen are confident
abstentions; thirty-six are action candidates (fifteen file manager, twenty-one
editor). This small seed gives no evidence to lower `RUN_PROBABILITY` or
`RUN_MARGIN`. It does not establish an acceptable error rate for automatic
execution, particularly with heuristic destructive metadata. Leave the constants
unchanged and measure independent, state-varied cases before enabling execution.
The editor's p95 also exceeds the issue's sub-second aspiration; keeping a client
alive may help startup overhead, but that optimization is not measured here.

## Commands and verification

From this worktree, the following commands produced or replay every number above.
The SDK interpreter came from the main checkout's existing tools virtualenv.
The measurement launcher loaded the existing TypeSafe credential into
`TYPESAFE_API_KEY`; neither the key nor credential files are recorded in results.
The model calls send only the generic menu catalogue and authored command to the
requested services. The repository is public.

```sh
bash scripts/catalogue-gold/harvest-headless.sh .scratch/issue-963-final
# Each prints its harvested count. These compare the second fresh run to the inputs.
cmp .scratch/issue-963-final/dolphin.snapshot.json scripts/catalogue-gold/gold/dolphin.snapshot.json
cmp .scratch/issue-963-final/kate.snapshot.json scripts/catalogue-gold/gold/kate.snapshot.json
env LC_ALL=C QT_QPA_PLATFORM=offscreen HOME="$PWD/.scratch/issue-963/home" dolphin --version
env LC_ALL=C QT_QPA_PLATFORM=offscreen HOME="$PWD/.scratch/issue-963/home" kate --version

MAIN=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
SDK_PYTHON="$MAIN/.tools/.venv/bin/python"
python3 scripts/catalogue-gold/score.py --ranker 'python3 baseline.py' \
  --out .scratch/issue-963/baseline.json --trace .scratch/issue-963/baseline.jsonl
"$SDK_PYTHON" scripts/catalogue-gold/score.py --ranker "$SDK_PYTHON jev.py" \
  --jobs 4 --out .scratch/issue-963/jev.json --trace .scratch/issue-963/jev.jsonl

claude --version
# Historical failed batch with the initial free-text adapter; do not repeat within this budget.
python3 scripts/catalogue-gold/score.py --ranker 'python3 frontier.py' --jobs 4 \
  --out .scratch/issue-963/frontier.json --trace .scratch/issue-963/frontier.jsonl

python3 scripts/catalogue-gold/report.py scripts/catalogue-gold/results/2026-12-17
rg 'pub const (KEPT_PROBABILITY_TARGET|MIN_OPTION_PROBABILITY|RUN_PROBABILITY|RUN_MARGIN)' crates/core/src/choice/mod.rs
python3 -m unittest discover -s scripts -p 'test_catalogue_gold.py'
python3 -m unittest discover -s scripts -p 'test_action_snapshot.py'
```

The scorer suite passes five tests; the snapshot suite passes six. The scorer
CLI tests cover abstention, acceptable alternatives, difficulty grouping, retained
recall and the run gate. Ranker CLI tests cover composing Jev probabilities and
frontier structured output and budget exhaustion without network access.
Self-review checked every case path against the harvested leaves, regenerated the
saved metrics from traces, and compared the second fresh harvest to the committed
snapshots. The missing frontier measurement is the remaining spike requirement.

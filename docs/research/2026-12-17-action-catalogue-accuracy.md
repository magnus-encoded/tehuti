# Focused app menu intent accuracy, 2026-12-17

The two catalogues have baseline, Jev and frontier measurements on 50 commands
per app. Frontier reaches 91% top-1 and 96% acceptable-first accuracy, versus
79% and 83% for Jev. Frontier retains the expected answer on 96% of cases,
versus 98% for Jev, and takes 5.33 seconds at p50. The spike's coverage and
three-layer measurements satisfy #963's Done-when criteria.

## Inputs and coverage

The file manager and editor both expose menus through AT-SPI. These are installed
26.12.0 releases, launched in fresh private homes on an isolated Xvfb display and
D-Bus session, with `LC_ALL=C` and Qt accessibility enabled. The recipe invokes
the fixed `action_snapshot.py`; it neither opens menus nor invokes actions.
The role-bearing harvest matches the previous app, path, label, shortcut and
destructive fields; roles and submenu flags provide container evidence.

| App | Harvested entries including containers | Leaf paths in catalogue | Entries exposing shortcuts |
|---|---:|---:|---:|
| File manager (`dolphin`) | 276 | 241 | 0 |
| Editor (`kate`) | 393 | 337 | 0 |

The catalogues and full snapshots are in
[`scripts/catalogue-gold/gold/`](../../scripts/catalogue-gold/gold/).
Catalogue paths retain exact labels and exclude every path that parents another
path, every entry owning a menu or popup submenu, and empty-path menus or items
directly under a menu bar or popup menu. Qt reports every harvested entry as
`menu item`, including containers. The raw role, parent role and submenu flag
are recorded, rather than inferring a leaf from the absence of harvested children.
There are 241 file-manager entries and 337 editor entries after filtering.
Four file-manager containers and eleven editor containers are excluded beyond the
path-parent filter, including Zoom and Create New. No case expected or acceptable
answer referenced these fifteen entries, so no further case remapping is needed. Both apps expose nested menus, including editor scripts and language tools.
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
| baseline | all | all | 100 | 12.0 | 12.0 | 12.0 | 22.4 | 24.7 |
| baseline | all | easy | 9 | 88.9 | 88.9 | 88.9 | 22.4 | 22.8 |
| baseline | all | paraphrase | 49 | 4.1 | 4.1 | 4.1 | 22.5 | 24.9 |
| baseline | all | ambiguous | 18 | 11.1 | 11.1 | 11.1 | 22.2 | 22.8 |
| baseline | all | none | 24 | 0.0 | 0.0 | 0.0 | 22.4 | 23.6 |
| baseline | dolphin | all | 50 | 12.0 | 12.0 | 12.0 | 22.1 | 24.9 |
| baseline | dolphin | easy | 4 | 100.0 | 100.0 | 100.0 | 22.7 | 22.8 |
| baseline | dolphin | paraphrase | 24 | 4.2 | 4.2 | 4.2 | 22.1 | 24.9 |
| baseline | dolphin | ambiguous | 9 | 11.1 | 11.1 | 11.1 | 22.1 | 23.4 |
| baseline | dolphin | none | 13 | 0.0 | 0.0 | 0.0 | 22.1 | 22.5 |
| baseline | kate | all | 50 | 12.0 | 12.0 | 12.0 | 22.5 | 23.1 |
| baseline | kate | easy | 5 | 80.0 | 80.0 | 80.0 | 22.4 | 22.6 |
| baseline | kate | paraphrase | 25 | 4.0 | 4.0 | 4.0 | 22.6 | 23.1 |
| baseline | kate | ambiguous | 9 | 11.1 | 11.1 | 11.1 | 22.2 | 22.8 |
| baseline | kate | none | 11 | 0.0 | 0.0 | 0.0 | 22.5 | 23.6 |
| jev | all | all | 100 | 79.0 | 83.0 | 98.0 | 716.6 | 1002.1 |
| jev | all | easy | 9 | 100.0 | 100.0 | 100.0 | 678.2 | 813.6 |
| jev | all | paraphrase | 49 | 77.6 | 77.6 | 98.0 | 755.8 | 992.0 |
| jev | all | ambiguous | 18 | 44.4 | 66.7 | 94.4 | 677.0 | 882.4 |
| jev | all | none | 24 | 100.0 | 100.0 | 100.0 | 706.9 | 1015.7 |
| jev | dolphin | all | 50 | 74.0 | 78.0 | 98.0 | 676.9 | 911.0 |
| jev | dolphin | easy | 4 | 100.0 | 100.0 | 100.0 | 664.7 | 676.9 |
| jev | dolphin | paraphrase | 24 | 66.7 | 66.7 | 95.8 | 806.2 | 911.0 |
| jev | dolphin | ambiguous | 9 | 44.4 | 66.7 | 100.0 | 626.1 | 677.0 |
| jev | dolphin | none | 13 | 100.0 | 100.0 | 100.0 | 654.4 | 837.7 |
| jev | kate | all | 50 | 84.0 | 88.0 | 98.0 | 755.8 | 1026.3 |
| jev | kate | easy | 5 | 100.0 | 100.0 | 100.0 | 709.0 | 813.6 |
| jev | kate | paraphrase | 25 | 88.0 | 88.0 | 100.0 | 750.2 | 1026.3 |
| jev | kate | ambiguous | 9 | 44.4 | 66.7 | 88.9 | 756.4 | 904.3 |
| jev | kate | none | 11 | 100.0 | 100.0 | 100.0 | 967.9 | 1070.8 |

| Layer | App | Difficulty | N | Top-1 % | Acceptable first % | Retained recall % | p50 ms | p95 ms |
|---|---|---|---:|---:|---:|---:|---:|---:|
| frontier | all | all | 100 | 91.0 | 96.0 | 96.0 | 5331.8 | 6994.2 |
| frontier | all | easy | 9 | 100.0 | 100.0 | 100.0 | 5008.9 | 7293.6 |
| frontier | all | paraphrase | 49 | 98.0 | 98.0 | 98.0 | 5210.7 | 6521.4 |
| frontier | all | ambiguous | 18 | 66.7 | 94.4 | 88.9 | 5723.3 | 7139.8 |
| frontier | all | none | 24 | 91.7 | 91.7 | 95.8 | 5338.7 | 6976.7 |
| frontier | dolphin | all | 50 | 92.0 | 98.0 | 94.0 | 5237.9 | 6521.4 |
| frontier | dolphin | easy | 4 | 100.0 | 100.0 | 100.0 | 5353.5 | 5592.4 |
| frontier | dolphin | paraphrase | 24 | 100.0 | 100.0 | 100.0 | 5331.8 | 6521.4 |
| frontier | dolphin | ambiguous | 9 | 66.7 | 100.0 | 77.8 | 5343.2 | 7601.3 |
| frontier | dolphin | none | 13 | 92.3 | 92.3 | 92.3 | 5010.7 | 5744.9 |
| frontier | kate | all | 50 | 90.0 | 94.0 | 98.0 | 5338.7 | 7293.6 |
| frontier | kate | easy | 5 | 100.0 | 100.0 | 100.0 | 4780.6 | 7293.6 |
| frontier | kate | paraphrase | 25 | 96.0 | 96.0 | 96.0 | 5210.7 | 6262.7 |
| frontier | kate | ambiguous | 9 | 66.7 | 88.9 | 100.0 | 6034.3 | 7139.8 |
| frontier | kate | none | 11 | 90.9 | 90.9 | 100.0 | 6054.9 | 7319.5 |

The frontier uses `gpt-6.1-sol` through `codex exec`, with the prompt as an
argument and stdin from `/dev/null`. Structured output is an `options` array
of `{path, probability}` objects. Both object schemas list properties, required
fields and `additionalProperties: false`. The adapter converts the list to the
scorer's probability map and rejects duplicate paths.

One smoke call succeeded on the editor's gold “save” case in 5050.5 ms. That
case and the remaining 99 sequential calls share one 100-call ledger; all
completed. `frontier.jsonl.gz` preserves per-case responses, token usage and
latency. `frontier.calls.jsonl.gz` preserves all requests, CLI events and stderr.
`frontier.json` contains aggregate, app, difficulty and per-call measurements.
The earlier rejected smoke remains in `frontier.smoke-failed.jsonl.gz` and
contributes to none of these metrics. CLI token usage contains no billed cost
or model price, so dollar cost is unavailable for every frontier call.

All cases are validated before launching any ranker. Catalogue files must match
the current role-bearing snapshot builder, and every expected and acceptable
case path must belong to that catalogue. A CLI regression supplies a valid first
case (`File > Save`, present in the editor catalogue) and an invalid second
case and verifies that no ranker launches.
The thirteen round-2 calls remain only in `frontier.invalid-inputs.jsonl.gz`,
excluded from every metric.

| Layer | Cost per call (USD) | Basis |
|---|---:|---|
| baseline | 0 service cost | Local word overlap; compute cost unmeasured |
| Jev | unavailable | Saved responses contain no billed cost |
| frontier (`gpt-6.1-sol`) | unavailable | Token usage saved per call; CLI returns no billed cost or price |

## Implications for choice thresholds

`crates/core/src/choice/mod.rs` currently sets `KEPT_PROBABILITY_TARGET = 0.95`,
`RUN_PROBABILITY = 0.80`, `RUN_MARGIN = 0.50`, and
`MIN_OPTION_PROBABILITY = 0.05`. The offline policy includes no-match when computing
the margin. It measures candidates for run or confirmation; destructive or unknown
safety status still requires confirmation.

Jev retains the expected answer on 98 of 100 cases, versus 79 correct first
answers. Mean retained size is 1.90: 1.94 for the file manager and 1.86 for the
editor. The largest set has six options. These distributions support a small
choice UI on this seed set. The cumulative target is a starting point, not a
measured guarantee of calibration or universal recall.

Two expected answers fall below the option floor. For “where did I come from,”
Go > Back has probability 0.0295; no-match and Help > About Dolphin survive.
For “tidy these rows,” Sort Selected Text Alphabetically has probability 0.0300;
Clean Indentation, no-match, and Remove Trailing and Leading Spaces survive.
Raising only `KEPT_PROBABILITY_TARGET` cannot recover an option excluded by the
floor. Review that floor jointly with ambiguity labels on a held-out set before
choosing new values; both commands admit interpretations absent from `kept_ok`.

Fifty-seven cases meet both run thresholds, all with correct first answers:
twenty-eight file-manager and twenty-nine editor cases. Eighteen are confident
abstentions; thirty-nine are action candidates (seventeen file manager,
twenty-two editor). This seed gives no evidence to lower `RUN_PROBABILITY` or
`RUN_MARGIN`. It does not establish an acceptable error rate for automatic
execution, particularly with heuristic destructive metadata. Leave the constants
unchanged and measure independent, state-varied cases before enabling execution.
The editor's p95 exceeds the issue's sub-second aspiration; keeping a client
alive may help startup overhead, but that optimization is not measured here.

The baseline has no probability scores and retains only 12% of expected
answers. Frontier improves top-1 from Jev's 79% to 91% and acceptable-first
from 83% to 96%, but retained recall falls from 98% to 96%. Mean retained size
is 1.34 for frontier, versus Jev's 1.90. Its sharper self-reported probabilities
do not establish better calibration: 83 cases meet the run gate, and four have
the wrong expected first answer. Two are acceptable alternatives, while the
checksum request selects Properties instead of abstaining and the filename
request selects Rename instead of Save As. Keep the run constants unchanged;
frontier confidence alone does not justify automatic execution.

On the 43 cases where Jev does not meet the run gate, frontier gets 35 expected
first answers versus Jev's 22, and retains 40 expected answers. Using Jev for
its 57 confident cases and frontier for the other 43 would yield 92% top-1
and 97% retained recall on this same seed set. This supports testing frontier
as an opt-in fallback for uncertain Jev results, with confirmation rather than
automatic execution. It does not establish a new numerical fallback threshold.
Frontier's p50/p95 of 5331.8/6994.2 ms misses the sub-second aspiration, and
unknown dollar cost prevents an economic threshold comparison. Measure held-out,
state-varied cases and actual billing before selecting a fallback policy or
changing the cumulative target, option floor, run probability or margin.

## Commands and verification

From this worktree, the following commands produced or replay every number above.
The SDK interpreter came from the main checkout's existing tools virtualenv.
The measurement launcher loaded the existing TypeSafe credential into
`TYPESAFE_API_KEY`; neither the key nor credential files are recorded in results.
The model calls send only the generic menu catalogue and authored command to the
requested services. The repository is public.

```sh
bash scripts/catalogue-gold/harvest-headless.sh .scratch/963h2
for app in dolphin kate; do
  cp ".scratch/963h2/$app.snapshot.json" "scripts/catalogue-gold/gold/$app.snapshot.json"
  python3 scripts/catalogue-gold/build_catalogue.py "scripts/catalogue-gold/gold/$app.snapshot.json" > "scripts/catalogue-gold/gold/$app.catalogue.txt"
done
MAIN=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
SDK_PYTHON="$MAIN/.tools/.venv/bin/python"
python3 scripts/catalogue-gold/score.py --ranker 'python3 baseline.py' \
  --out .scratch/issue-963-fix/baseline.json --trace .scratch/issue-963-fix/baseline.jsonl
"$SDK_PYTHON" scripts/catalogue-gold/score.py --ranker "$SDK_PYTHON jev.py" \
  --jobs 4 --out .scratch/issue-963-fix/jev.json --trace .scratch/issue-963-fix/jev.jsonl

python3 scripts/catalogue-gold/report.py scripts/catalogue-gold/results/2026-12-17
rg 'pub const (KEPT_PROBABILITY_TARGET|MIN_OPTION_PROBABILITY|RUN_PROBABILITY|RUN_MARGIN)' crates/core/src/choice/mod.rs
python3 -m unittest discover -s scripts -p 'test_catalogue_gold.py'
python3 -m unittest discover -s scripts -p 'test_action_snapshot.py'
```

The scorer suite passes eight tests; the snapshot suite passes six. The scorer
CLI tests cover abstention, acceptable alternatives, difficulty grouping, retained
recall and the run gate. Ranker CLI tests cover composing Jev probabilities and
frontier structured output and budget exhaustion without network access.
Self-review checked every case path against the rebuilt catalogue and regenerated
the saved metrics from traces. Builder CLI fixtures cover empty top-level menus,
Qt menu items under menu bars and popup menus, submenu owners and parent paths,
while retaining real leaves. The frontier measurement covers all 100 gold cases; dollar cost remains unavailable from the CLI.

The frontier trace replays through `report.py` alongside baseline and Jev.
The frontier CLI regression supplies a schema-checking fake Codex executable,
returns the options list through the real adapter entry point, and verifies
budget exhaustion before another invocation. The eight scorer and six snapshot
checks pass without network calls.

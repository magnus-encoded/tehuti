# Catalogue gold set and scorer

Run the word-overlap baseline:

    python3 scripts/catalogue-gold/score.py --ranker "python3 baseline.py" --out result.json

The existing standalone evaluation tools live here; they need only Python's
standard library. The Rust crates implement the protocol, core and compositor.

Each JSONL line is a case with `app`, `transcript`, `expected_action` and
`kept_ok` (a list of acceptable alternative actions). Optional `difficulty`
groups results. `expected_action: null` means abstention and requires an empty
`kept_ok`. Blank lines, missing fields, unknown fields, invalid values and
actions absent from the catalogue fail with the file and line number before
any ranker runs. Cases are parsed once into immutable typed values.

`gold/<app>.catalogue.txt` contains the candidate action names. A ranker command
reads one JSON request on stdin: `{"app": "kate", "transcript": "save",
"catalogue": ["File > Save"]}`. It returns `{"ranked": [{"action": "File > Save",
"score": 1.0}]}` in descending score order. Scores must be finite, actions
unique catalogue members. An empty ranking abstains. The baseline uses word
overlap divided by the square root of the action's word count, with alphabetical
ties. The app argument lets replacement rankers choose app-specific behaviour.

Top-1 counts an exact expected first action. Kept-set accuracy counts a first
action equal to the expected action or any `kept_ok` alternative. Empty rankings
match only abstention cases. Latency includes command startup and response
validation, with a 30-second timeout per invocation. p50/p95 use nearest-rank
percentiles. Text metrics precede one JSON result line; `--out` writes that same
result as formatted JSON. Results include overall, per-app and per-difficulty
accuracy. `--cases <file> ...` selects other case files.

The seed has 50 varied spoken commands each for Dolphin and Kate, including
acceptable alternatives and abstentions. These existing provisional menu paths
are unverified by AT-SPI. Scores measure agreement with the fixtures. There is
no file-manager context in the shipped defaults; the editor example is Neovim.

Run the tests:

    python3 -m unittest discover -s scripts -p test_catalogue_gold.py

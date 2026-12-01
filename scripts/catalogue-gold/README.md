# Catalogue gold set and scorer

Measures any ranker that picks an app action from a spoken command (#963).

Case file: `gold/<app>.cases.jsonl`, one JSON object per line:
`{"app", "transcript", "expected_action", "kept_ok": [optional]}`.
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

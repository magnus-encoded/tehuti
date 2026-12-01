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

Each app has 5 easy, 25 paraphrase, 10 ambiguous and 10 none cases. The fixed
word-overlap baseline cannot abstain. Run the regression checks with:

    python3 -m unittest discover -s scripts -p 'test_catalogue_gold.py'

Both `gold/dolphin.catalogue.txt` and `gold/kate.catalogue.txt` are
**unverified**: their menu paths were written from memory. They remain
unverified until a real AT-SPI harvest checks the paths. Scores measure
agreement with these provisional catalogues, not verified app behaviour.

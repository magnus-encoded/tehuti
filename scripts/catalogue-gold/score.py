#!/usr/bin/env python3
"""Score a ranker over gold cases. Stdlib only.

  score.py --ranker "python3 baseline.py" [--cases gold/*.cases.jsonl] [--out result.json]

The ranker is a command run once per case. It reads one JSON request on stdin,
{"app", "transcript", "actions": [menu paths]}, and prints {"ranked": [...]},
best first. Latency is the wall time of that call.
"""
import argparse
import glob
import math
from concurrent.futures import ThreadPoolExecutor
import json
import shlex
import subprocess
import sys
import time
from pathlib import Path

from build_catalogue import leaf_paths
from action_snapshot import read_snapshot

HERE = Path(__file__).resolve().parent


def pct(xs, p):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, round(p / 100 * (len(xs) - 1)))] if xs else 0.0


def load(paths):
    cases = []
    for p in paths:
        for line in Path(p).read_text().splitlines():
            if line.strip():
                cases.append(json.loads(line))
    return cases


def retained(probabilities):
    ordered = sorted(probabilities, key=lambda path: -probabilities[path])
    values = [probabilities[path] for path in ordered]
    if values[0] >= 0.80 and values[0] - (values[1] if len(values) > 1 else 0) >= 0.50:
        return ordered[:1], True
    kept = []
    mass = 0.0
    for path in ordered:
        if mass >= 0.95 or probabilities[path] < 0.05:
            break
        kept.append(path)
        mass += probabilities[path]
    return kept or ordered, False


def evaluate(case, actions, ranker):
    request = {"app": case["app"], "transcript": case["transcript"], "actions": actions}
    start = time.perf_counter()
    run = subprocess.run(shlex.split(ranker), input=json.dumps(request), capture_output=True,
                         text=True, cwd=HERE, timeout=200)
    ms = (time.perf_counter() - start) * 1000
    if run.returncode:
        raise ValueError(f"ranker failed: {run.stderr.strip()}")
    response = json.loads(run.stdout)
    ranked = response["ranked"]
    if not isinstance(ranked, list) or len(set(ranked)) != len(ranked) or not set(ranked) <= set(actions):
        raise ValueError("ranker returned invalid actions")
    top = ranked[0] if ranked else None
    probabilities = response.get("probabilities")
    if probabilities is not None:
        if (not probabilities or not set(probabilities) <= {*actions, "__none__"}
                or any(not isinstance(p, (float, int)) or not math.isfinite(p) or not 0 <= p <= 1
                       for p in probabilities.values())
                or not math.isclose(sum(probabilities.values()), 1, abs_tol=0.01)):
            raise ValueError("ranker returned invalid probabilities")
        ordered = sorted(probabilities, key=lambda path: -probabilities[path])
        if top != (None if ordered[0] == "__none__" else ordered[0]):
            raise ValueError("ranking disagrees with probabilities")
        paths, run_candidate = retained(probabilities)
        kept = [None if path == "__none__" else path for path in paths]
    else:
        kept, run_candidate = [top], False
    return {**case, "response": response, "top": top, "kept": kept,
            "run_candidate": run_candidate, "latency_ms": ms}


def summarize(rows):
    n = len(rows)
    return {"cases": n,
            "top1": sum(r["top"] == r["expected_action"] for r in rows) / n,
            "kept_set": sum(r["top"] in {r["expected_action"], *r.get("kept_ok", [])} for r in rows) / n,
            "retained_recall": sum(r["expected_action"] in r["kept"] for r in rows) / n,
            "retained_acceptable": sum(bool(set(r["kept"]) & {r["expected_action"], *r.get("kept_ok", [])}) for r in rows) / n,
            "latency_ms_p50": pct([r["latency_ms"] for r in rows], 50),
            "latency_ms_p95": pct([r["latency_ms"] for r in rows], 95)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ranker", required=True)
    ap.add_argument("--cases", nargs="*", default=sorted(glob.glob(str(HERE / "gold/*.cases.jsonl"))))
    ap.add_argument("--out")
    ap.add_argument("--trace")
    ap.add_argument("--jobs", type=int, default=1)
    args = ap.parse_args()
    cases = load(args.cases)
    if not cases or args.jobs < 1:
        ap.error("need cases and positive jobs")
    cats = {c["app"]: (HERE / f"gold/{c['app']}.catalogue.txt").read_text().splitlines() for c in cases}
    for app, catalogue in cats.items():
        if catalogue != leaf_paths(read_snapshot(HERE / f"gold/{app}.snapshot.json")):
            ap.error(f"invalid catalogue for {app}: differs from current snapshot leaves")
    for case in cases:
        paths = {case["expected_action"], *case.get("kept_ok", [])} - {None}
        if not paths <= set(cats[case["app"]]):
            ap.error(f"invalid catalogue input: {case['transcript']}")
    rows = []
    trace = open(args.trace, "w") if args.trace else None
    try:
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            mapper = map if args.jobs == 1 else pool.map
            for row in mapper(lambda c: evaluate(c, cats[c["app"]], args.ranker), cases):
                rows.append(row)
                if trace:
                    trace.write(json.dumps(row, ensure_ascii=False) + "\n")
                    trace.flush()
    finally:
        if trace:
            trace.close()
    result = summarize(rows)
    for field in ("app", "difficulty"):
        result["per_" + field] = {key: summarize([r for r in rows if r[field] == key])
                                 for key in sorted({r[field] for r in rows})}
    result["per_app_difficulty"] = {
        app: {difficulty: summarize([r for r in rows if r["app"] == app and r["difficulty"] == difficulty])
              for difficulty in sorted({r["difficulty"] for r in rows if r["app"] == app})}
        for app in sorted(cats)}
    print(f"cases {len(rows)}  top-1 {result['top1']:.3f}  kept-set {result['kept_set']:.3f}  "
          f"retained {result['retained_recall']:.3f}  p50 {result['latency_ms_p50']:.1f} ms  "
          f"p95 {result['latency_ms_p95']:.1f} ms")
    for key, scores in result["per_difficulty"].items():
        print(f"  {key}: top-1 {scores['top1']:.3f}  kept-set {scores['kept_set']:.3f}")
    models = sorted({r["response"]["model"] for r in rows if isinstance(r["response"].get("model"), str)})
    if models:
        result["models"] = models
    if args.out:
        Path(args.out).write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()

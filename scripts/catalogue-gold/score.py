#!/usr/bin/env python3
"""Score a ranker over gold cases. Stdlib only.

  score.py --ranker "python3 baseline.py" [--cases gold/*.cases.jsonl] [--out result.json]

The ranker is a command run once per case. It reads one JSON request on stdin,
{"app", "transcript", "actions": [menu paths]}, and prints {"ranked": [...]},
best first. Latency is the wall time of that call.
"""
import argparse
import glob
import json
import shlex
import subprocess
import sys
import time
from pathlib import Path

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


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ranker", required=True)
    ap.add_argument("--cases", nargs="*", default=sorted(glob.glob(str(HERE / "gold/*.cases.jsonl"))))
    ap.add_argument("--out")
    a = ap.parse_args()
    cats = {}
    cases = load(a.cases)
    per = {}
    difficulty = {}
    lat = []
    for c in cases:
        app = c["app"]
        if app not in cats:
            cats[app] = (HERE / f"gold/{app}.catalogue.txt").read_text().splitlines()
        req = json.dumps({"app": app, "transcript": c["transcript"], "actions": cats[app]})
        t0 = time.perf_counter()
        r = subprocess.run(shlex.split(a.ranker), input=req, capture_output=True, text=True, cwd=HERE)
        ms = (time.perf_counter() - t0) * 1000
        if r.returncode != 0:
            sys.exit(f"ranker failed: {r.stderr.strip()}")
        ranked = json.loads(r.stdout)["ranked"]
        top = ranked[0] if ranked else None
        ok = {c["expected_action"], *c.get("kept_ok", [])}
        for groups, key in ((per, app), (difficulty, c["difficulty"])):
            s = groups.setdefault(key, {"n": 0, "top1": 0, "kept": 0})
            s["n"] += 1
            s["top1"] += top == c["expected_action"]
            s["kept"] += top in ok
        lat.append(ms)
    n = len(cases)
    t1 = sum(s["top1"] for s in per.values())
    kp = sum(s["kept"] for s in per.values())
    res = {"cases": n, "top1": t1 / n, "kept_set": kp / n,
           "latency_ms_p50": pct(lat, 50), "latency_ms_p95": pct(lat, 95),
           "per_app": {k: {"cases": s["n"], "top1": s["top1"] / s["n"], "kept_set": s["kept"] / s["n"]}
                       for k, s in per.items()},
           "per_difficulty": {k: {"cases": s["n"], "top1": s["top1"] / s["n"], "kept_set": s["kept"] / s["n"]}
                              for k, s in difficulty.items()}}
    print(f"cases {n}  top-1 {res['top1']:.3f}  kept-set {res['kept_set']:.3f}  "
          f"p50 {res['latency_ms_p50']:.1f} ms  p95 {res['latency_ms_p95']:.1f} ms")
    for k, s in res["per_app"].items():
        print(f"  {k}: top-1 {s['top1']:.3f}  kept-set {s['kept_set']:.3f}  ({s['cases']} cases)")
    for k, s in res["per_difficulty"].items():
        print(f"  {k}: top-1 {s['top1']:.3f}  kept-set {s['kept_set']:.3f}  ({s['cases']} cases)")
    if a.out:
        Path(a.out).write_text(json.dumps(res, indent=2) + "\n")


if __name__ == "__main__":
    main()

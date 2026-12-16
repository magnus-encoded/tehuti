#!/usr/bin/env python3
"""Score ranked actions against typed JSONL gold cases."""
import argparse
from dataclasses import dataclass
import glob
import json
import math
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent


@dataclass(frozen=True)
class Case:
    app: str
    transcript: str
    expected_action: str | None
    kept_ok: tuple[str, ...]
    difficulty: str = "unspecified"


def nonempty(value):
    return isinstance(value, str) and bool(value.strip())


def parse_case(value):
    if not isinstance(value, dict):
        raise ValueError("case must be an object")
    required = {"app", "transcript", "expected_action", "kept_ok"}
    if not required <= value.keys() or value.keys() - required - {"difficulty"}:
        raise ValueError("expected app, transcript, expected_action, kept_ok and optional difficulty")
    if not nonempty(value["app"]) or not re.fullmatch(r"[a-z0-9_-]+", value["app"]):
        raise ValueError("app must be a safe catalogue identifier")
    if not nonempty(value["transcript"]):
        raise ValueError("transcript must be a nonempty string")
    expected = value["expected_action"]
    if expected is not None and not nonempty(expected):
        raise ValueError("expected_action must be a nonempty string or null")
    kept = value["kept_ok"]
    if not isinstance(kept, list) or not all(nonempty(action) for action in kept):
        raise ValueError("kept_ok must be a list of nonempty actions")
    if len(set(kept)) != len(kept) or (expected is None and kept):
        raise ValueError("kept_ok must contain unique actions and be empty for abstention")
    difficulty = value.get("difficulty", "unspecified")
    if not nonempty(difficulty):
        raise ValueError("difficulty must be a nonempty string")
    return Case(value["app"], value["transcript"], expected, tuple(kept), difficulty)


def load(paths):
    cases = []
    catalogues = {}
    for path in paths:
        for number, line in enumerate(Path(path).read_text().splitlines(), 1):
            try:
                case = parse_case(json.loads(line))
                if case.app not in catalogues:
                    catalogues[case.app] = (HERE / "gold" / f"{case.app}.catalogue.txt").read_text().splitlines()
                catalogue = catalogues[case.app]
                if any(action not in catalogue for action in (case.expected_action, *case.kept_ok)
                       if action is not None):
                    raise ValueError("gold action is absent from catalogue")
                cases.append(case)
            except (ValueError, OSError) as error:
                raise ValueError(f"{path}:{number}: {error}") from error
    if not cases:
        raise ValueError("gold set must contain at least one case")
    return cases, catalogues


def pct(values, percent):
    ordered = sorted(values)
    return ordered[max(0, math.ceil(percent / 100 * len(ordered)) - 1)]


def ranking(value, catalogue):
    if not isinstance(value, dict) or set(value) != {"ranked"} or not isinstance(value["ranked"], list):
        raise ValueError("ranker must return {ranked: [{action, score}]}")
    seen = set()
    previous = math.inf
    for entry in value["ranked"]:
        if not isinstance(entry, dict) or set(entry) != {"action", "score"}:
            raise ValueError("ranked entry must have action and score")
        action, score = entry["action"], entry["score"]
        if not isinstance(action, str) or action not in catalogue or action in seen:
            raise ValueError("ranked actions must be unique catalogue members")
        if type(score) not in (int, float) or not math.isfinite(score) or score > previous:
            raise ValueError("scores must be finite numbers in descending order")
        seen.add(action)
        previous = score
    return value["ranked"][0]["action"] if value["ranked"] else None


def summarize(samples):
    count = len(samples)
    return {"cases": count, "top1": sum(s[0] for s in samples) / count,
            "kept_set": sum(s[1] for s in samples) / count}


def evaluate(cases, catalogues, ranker, clock=time.perf_counter):
    samples = []
    per_app = {}
    per_difficulty = {}
    latencies = []
    for case in cases:
        start = clock()
        top = ranking(ranker(case.app, case.transcript, catalogues[case.app]), catalogues[case.app])
        latencies.append((clock() - start) * 1000)
        sample = (top == case.expected_action, top in (case.expected_action, *case.kept_ok))
        samples.append(sample)
        per_app.setdefault(case.app, []).append(sample)
        per_difficulty.setdefault(case.difficulty, []).append(sample)
    return {**summarize(samples), "latency_ms_p50": pct(latencies, 50),
            "latency_ms_p95": pct(latencies, 95),
            "per_app": {key: summarize(group) for key, group in per_app.items()},
            "per_difficulty": {key: summarize(group) for key, group in per_difficulty.items()}}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ranker", required=True)
    parser.add_argument("--cases", nargs="+", default=sorted(glob.glob(str(HERE / "gold/*.cases.jsonl"))))
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()

    def ranker(app, transcript, catalogue):
        response = subprocess.run(shlex.split(args.ranker),
                                  input=json.dumps({"app": app, "transcript": transcript, "catalogue": catalogue}),
                                  capture_output=True, text=True, cwd=HERE, timeout=30, check=True)
        return json.loads(response.stdout)

    try:
        cases, catalogues = load(args.cases)
        result = evaluate(cases, catalogues, ranker)
        print(f"cases {result['cases']}  top-1 {result['top1']:.3f}  kept-set {result['kept_set']:.3f}  "
              f"p50 {result['latency_ms_p50']:.1f} ms  p95 {result['latency_ms_p95']:.1f} ms")
        for group in ("per_app", "per_difficulty"):
            for key, scores in result[group].items():
                print(f"  {key}: top-1 {scores['top1']:.3f}  kept-set {scores['kept_set']:.3f}  ({scores['cases']} cases)")
        print(json.dumps(result, allow_nan=False))
        if args.out:
            args.out.write_text(json.dumps(result, indent=2, allow_nan=False) + "\n")
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        parser.exit(1, f"score: {error}\n")


if __name__ == "__main__":
    main()

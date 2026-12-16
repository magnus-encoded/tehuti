#!/usr/bin/env python3
"""Word-overlap baseline ranker. Reads a request on stdin, prints a ranking."""
import json
import re
import sys


def words(s):
    return set(re.findall(r"[a-z]+", s.lower()))


def rank(app, transcript, catalogue):
    t = words(transcript)

    def score(a):
        w = words(a)
        return len(t & w) / (len(w) ** 0.5 or 1)

    return [{"action": action, "score": score(action)}
            for action in sorted(catalogue, key=lambda a: (-score(a), a))]


if __name__ == "__main__":
    req = json.load(sys.stdin)
    json.dump({"ranked": rank(req["app"], req["transcript"], req["catalogue"])}, sys.stdout)

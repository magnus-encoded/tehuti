#!/usr/bin/env python3
import json
import sys

SAID = {"en-screenshot": "screenshot"}

print('{"ready":true,"device":"cpu","compute_type":"int8"}', flush=True)
sample = None
for line in sys.stdin:
    request = json.loads(line)
    if "start" in request:
        sample = request.get("sample")
    elif request.get("transcribe"):
        print(json.dumps({"session": request["stop"], "text": SAID.get(sample, "")}), flush=True)

#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys

version = "original"
log = Path(__file__).with_suffix(".log")


def send(**message):
    print(json.dumps(dict(jsonrpc="2.0", **message)), flush=True)


for line in sys.stdin:
    message = json.loads(line)
    with log.open("a") as stream:
        print(json.dumps(dict(pid=os.getpid(), version=version, **message)), file=stream)
    method = message.get("method")
    if method == "initialize":
        send(id=message["id"], result=dict(
            protocol_version=0, encoding="json", events=["button", "focus"]))
    elif method == "button":
        send(id=message["id"], result=[])
        send(method="pad_overrides", params=dict(overrides=[dict(button="south")]))
        send(method="status", params=dict(text=version))

#!/usr/bin/env python3
# Collect a week of work (Claude sessions, git, Orca) for the work-overview dashboard
#
# A Kiwi script action (`script.work-collect` in on_start). It runs with the
# user's permissions, not sandboxed, so the run itself never reads
# ~/.claude/projects or the Orca logs: it only gets this aggregate.
#
# args: since/until (YYYY-MM-DD) for a given range; default the previous
# Monday–Sunday. Prints {since, until, week, data} where data is
# collect.py's JSON.

import datetime
import json
import os
import subprocess
import sys
import tempfile

inp = json.load(sys.stdin)
args = inp.get("args") or {}
if not isinstance(args, dict):
    args = {}
# A rerun of a dashboard action may carry the range in its item.
item = inp.get("item") or {}

since = args.get("since") or item.get("since")
until = args.get("until") or item.get("until")
if not since:
    today = datetime.date.today()
    monday = today - datetime.timedelta(days=today.weekday() + 7)
    since = monday.isoformat()
    until = (monday + datetime.timedelta(days=6)).isoformat()
until = until or datetime.date.today().isoformat()

# The Kiwi copy of the skill: <config>/skills/work-overview/scripts/collect.py
config_dir = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
collect = os.path.join(config_dir, "skills", "work-overview", "scripts", "collect.py")
if not os.path.exists(collect):
    sys.exit(f"collect.py not found at {collect}: install the work-overview skill in Kiwi")

with tempfile.TemporaryDirectory() as tmp:
    out = os.path.join(tmp, "work.json")
    p = subprocess.run(
        [sys.executable, collect, "--since", since, "--until", until, "--max-prompts", "4", "--json", out],
        capture_output=True,
        text=True,
        timeout=110,
    )
    if p.returncode != 0:
        sys.exit(f"collect.py failed: {p.stderr.strip()[-2000:]}")
    with open(out) as f:
        data = json.load(f)

week = datetime.date.fromisoformat(since).isocalendar()[1]
print(json.dumps({"since": since, "until": until, "week": week, "data": data}))

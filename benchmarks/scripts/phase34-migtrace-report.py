#!/usr/bin/env python3
"""Phase 34 report: migrations of S6 interactive threads by LLC crossing and kernel path.

    benchmarks/scripts/phase34-migtrace-report.py benchmarks/results/<UTC>-phase34-migtrace
"""
import json
import re
import sys
from collections import Counter
from pathlib import Path

d = Path(sys.argv[1])
llc = {int(a): int(b) for a, b in (l.split() for l in (d / "llc.txt").read_text().splitlines())}
core_of = {}
for c in llc:
    try:
        sib = Path(f"/sys/devices/system/cpu/cpu{c}/topology/core_id").read_text().strip()
        core_of[c] = (llc[c], int(sib))
    except OSError:
        core_of[c] = (llc[c], c)


def frames(stack):
    """Innermost frames, without offsets, skipping the tracepoint plumbing."""
    out = [re.sub(r"\+\d+$", "", f.strip()) for f in stack.strip().splitlines() if f.strip()]
    return [f for f in out if not f.startswith(("__traceiter", "__probestub", "trace_"))]


def path_of(fr):
    keys = ("select_task_rq", "try_to_wake_up", "move_remote_task", "consume_remote", "dispatch_to_local",
            "move_queued_task", "sched_balance", "load_balance", "active_load_balance", "push_", "pull_",
            "migrate_task", "sched_exec", "do_set_cpus_allowed", "scx_")
    picked = [f for f in fr if any(k in f for k in keys)]
    return " < ".join(picked[:3]) if picked else " < ".join(fr[:3])


print(f"# Phase 34 — migrations of S6 interactive threads (`{d.name}`)\n")
print("| scheduler | CPU entries | migrations | /1000 entries | same core (SMT) | same LLC | other LLC |")
print("|---|---|---|---|---|---|---|")
paths = {}
for bt in sorted((d / "raw").glob("*.bt.txt")):
    s = bt.name.split(".")[0]
    txt = bt.read_text()
    m_in = re.search(r"^@in: (\d+)", txt, re.M)
    n_in = int(m_in.group(1)) if m_in else 0
    tot = smt = same = cross = 0
    pc = Counter()
    for m in re.finditer(r"@mig\[(\d+), (\d+), \n(.*?)\]: (\d+)", txt, re.S):
        o, de, st, n = int(m.group(1)), int(m.group(2)), m.group(3), int(m.group(4))
        tot += n
        if core_of.get(o) == core_of.get(de):
            smt += n
        elif llc.get(o) == llc.get(de):
            same += n
        else:
            cross += n
        pc[(path_of(frames(st)), "other LLC" if llc.get(o) != llc.get(de) else "same LLC")] += n
    paths[s] = pc
    rate = 1000 * tot / n_in if n_in else 0
    pct = lambda x: f"{x} ({100 * x / tot:.0f} %)" if tot else "0"
    print(f"| {s} | {n_in} | {tot} | {rate:.1f} | {pct(smt)} | {pct(same)} | {pct(cross)} |")
    syn = d / "raw" / f"{s}.synth.json"
    if syn.exists():
        try:
            j = json.loads(syn.read_text())
            paths[s + "#synth"] = j
        except json.JSONDecodeError:
            pass
for s, pc in paths.items():
    if s.endswith("#synth"):
        continue
    print(f"\n## {s}: main paths\n")
    print("| path (inner frames) | type | migrations |")
    print("|---|---|---|")
    for (p, kind), n in pc.most_common(8):
        print(f"| `{p}` | {kind} | {n} |")
print("\n## Interactive load (synth-load)\n")
for s, j in paths.items():
    if s.endswith("#synth"):
        lat = {k: v for k, v in j.items() if isinstance(v, (int, float))}
        print(f"- {s[:-6]}: " + ", ".join(f"{k}={v}" for k, v in list(lat.items())[:10]))

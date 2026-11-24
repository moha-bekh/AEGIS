#!/usr/bin/env python3
"""Report for benchmarks/scripts/deck-game-threads.sh: per game thread (grouped by name), per variant,
the median over rounds of CPU time, run-queue wait, wait per timeslice, voluntary and involuntary
context switches per second, and the class Aegis gave it (from --export-classes).

usage: deck-game-threads-report.py RESULTS_DIR [TOP]   (writes RESULTS_DIR/report.md, prints it)
"""
import json, statistics as st, sys
from collections import defaultdict, Counter
from pathlib import Path

d = Path(sys.argv[1]); top = int(sys.argv[2]) if len(sys.argv) > 2 else 16
camp = json.load(open(d / "campaign.json")); step = camp["step_s"]
steps = [json.loads(l) for l in open(d / "steps.jsonl")]
order = [l.split()[0] for l in open(d / "variants.txt") if l.strip() and not l.startswith("#")]


def snap(p):
    m = {}
    for l in open(p):
        t = l.split()
        if len(t) < 8:
            continue
        m[(t[0], t[1])] = (t[7], *map(int, t[2:7]))
    return m


def classes(tag):
    p = d / "raw" / f"{tag}.classes.json"
    if not p.exists():
        return {}
    j = json.load(open(p)); out = {}
    tasks = j.get("tasks") if isinstance(j, dict) else j
    if isinstance(tasks, dict):
        tasks = [dict(v, tid=k) for k, v in tasks.items()]
    for t in tasks or []:
        tid = str(t.get("tid") or t.get("pid") or "")
        c = t.get("class") or t.get("class_name") or t.get("cls")
        if tid and c is not None:
            out[tid] = str(c)
    return out


# per variant -> per thread name -> metric -> list over rounds
agg = defaultdict(lambda: defaultdict(lambda: defaultdict(list)))
cls = defaultdict(lambda: defaultdict(Counter))
for s in steps:
    tag = f"r{s['rep']}-{s['variant']}"
    a, b = snap(d / "raw" / f"{tag}.threads0"), snap(d / "raw" / f"{tag}.threads1")
    dt = s["t1"] - s["t0"]; cm = classes(tag)
    per = defaultdict(lambda: [0, 0, 0, 0, 0])
    for k, (name, cpu, wait, sl, vol, inv) in b.items():
        if k not in a:
            continue
        _, cpu0, wait0, sl0, vol0, inv0 = a[k]
        x = per[name]
        x[0] += cpu - cpu0; x[1] += wait - wait0; x[2] += sl - sl0; x[3] += vol - vol0; x[4] += inv - inv0
        if k[1] in cm:
            cls[s["variant"]][name][cm[k[1]]] += 1
    tot = [sum(v[i] for v in per.values()) for i in range(5)]
    per["(all game threads)"] = tot
    for name, (cpu, wait, sl, vol, inv) in per.items():
        g = agg[s["variant"]][name]
        g["cpu ms/s"].append(cpu / 1e6 / dt); g["wait ms/s"].append(wait / 1e6 / dt)
        g["wait/slice us"].append(wait / 1e3 / sl if sl else 0.0)
        g["vol/s"].append(vol / dt); g["invol/s"].append(inv / dt)

base = "eevdf" if "eevdf" in agg else order[0]
names = sorted(agg[base], key=lambda n: -st.median(agg[base][n]["cpu ms/s"]))[:top + 1]
cols = ["cpu ms/s", "wait ms/s", "wait/slice us", "vol/s", "invol/s"]
out = [f"# Steam Deck in-game per-thread diagnosis: `{d.name}`", "",
       f"{camp['reps']} rounds x {step} s per variant, player standing still; median over rounds. Threads grouped by name",
       "(several threads may share one). cpu / wait = CPU time and run-queue wait per second of wall time (schedstat);",
       "wait/slice = mean wait per timeslice; vol / invol = voluntary / involuntary context switches per second.", ""]
for n in names:
    out += [f"## {n}", "", "| variant | " + " | ".join(cols) + " | Aegis class |", "|---|" + "---|" * (len(cols) + 1)]
    for v in order:
        g = agg[v].get(n)
        if not g:
            continue
        c = ", ".join(f"{k} {x}" for k, x in cls[v][n].most_common(3)) if cls[v].get(n) else "–"
        out.append(f"| {v} | " + " | ".join(f"{st.median(g[c2]):.1f}" for c2 in cols) + f" | {c} |")
    out.append("")
txt = "\n".join(out)
(d / "report.md").write_text(txt)
print(txt)

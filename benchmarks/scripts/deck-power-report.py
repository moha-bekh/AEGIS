#!/usr/bin/env python3
"""Report for benchmarks/scripts/deck-power.sh: per scenario and variant, the median over rounds
of APU socket power, mean CPU frequency, CPU busy share, deep idle (C2+C3) share of idle time,
idle entries/s, LOC timer IRQ/s and context switches/s; plus synth-load work done and energy per work.

usage: deck-power-report.py RESULTS_DIR   (writes RESULTS_DIR/report.md, prints it)
"""
import json, statistics as st, sys
from collections import defaultdict
from pathlib import Path

d = Path(sys.argv[1])
runs = [json.loads(l) for l in open(d / "runs.jsonl")]
order = [l.split()[0] for l in open(d / "variants.txt") if l.strip() and not l.startswith("#")]


def snap(p):
    return {k: float(v) for k, v in (l.split() for l in open(p))}


def metrics(r):
    b = d / "raw" / Path(r["base"]).name
    s0, s1 = snap(f"{b}.snap0"), snap(f"{b}.snap1")
    dt = r["wall_s"]
    dl = {k: s1[k] - s0[k] for k in s0}
    pw = [l.split() for l in open(f"{b}.power.txt") if len(l.split()) == 3]
    m = {"W": st.mean(int(x[1]) for x in pw) / 1e6, "MHz": st.mean(int(x[2]) for x in pw) / 1e3}
    m["busy%"] = 100 * dl["busy_jiffies"] / dl["total_jiffies"]
    idle_us = sum(v for k, v in dl.items() if k.endswith("_time"))
    deep = sum(v for k, v in dl.items() if k.endswith("_time") and k.split("_")[0] in ("state2", "state3"))
    m["deep%"] = 100 * deep / idle_us if idle_us else 0.0
    m["idle/s"] = sum(v for k, v in dl.items() if k.endswith("_usage")) / dt
    m["LOC/s"] = dl["loc_irq"] / dt
    m["ctx/s"] = dl["ctxt"] / dt
    sj = Path(f"{b}.synth.json")
    if sj.exists() and sj.stat().st_size:
        t = json.load(open(sj))["totals"]
        m["work/s"] = t["work_units_per_s"]
        m["J/Mwork"] = m["W"] / t["work_units_per_s"] * 1e6 if t["work_units_per_s"] else float("nan")
    return m


agg = defaultdict(lambda: defaultdict(list))
for r in runs:
    if r["rc"] != 0:
        continue
    for k, v in metrics(r).items():
        agg[(r["scenario"], r["variant"])][k].append(v)

cols = ["W", "MHz", "busy%", "deep%", "idle/s", "LOC/s", "ctx/s", "work/s", "J/Mwork"]
out = [f"# Steam Deck power reproducer: `{d.name}`", "",
       "Median over rounds. W = APU socket power (amdgpu power1_input, GPU idle); MHz = mean scaling_cur_freq;",
       "deep% = C2+C3 share of idle time; idle/s = idle entries/s over all CPUs; ΔW vs EEVDF in brackets.", ""]
for sc in dict.fromkeys(r["scenario"] for r in runs):
    out += [f"## {sc}", "", "| variant | n | " + " | ".join(cols) + " |", "|---|---|" + "---|" * len(cols)]
    base = st.median(agg[(sc, "eevdf")]["W"]) if agg[(sc, "eevdf")]["W"] else None
    for v in order:
        a = agg.get((sc, v))
        if not a:
            continue
        cells = []
        for c in cols:
            xs = [x for x in a.get(c, []) if x == x]
            if not xs:
                cells.append("–"); continue
            x = st.median(xs)
            cell = f"{x:.2f}" if c == "W" else (f"{x:.1f}" if c in ("busy%", "deep%", "J/Mwork") else f"{x:.0f}")
            if c == "W" and base is not None and v != "eevdf":
                cell += f" ({x - base:+.2f})"
            cells.append(cell)
        out.append(f"| {v} | {len(a['W'])} | " + " | ".join(cells) + " |")
    out.append("")
txt = "\n".join(out)
(d / "report.md").write_text(txt)
print(txt)

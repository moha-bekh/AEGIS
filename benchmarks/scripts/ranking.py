#!/usr/bin/env python3
"""Ranking score of a switch-all campaign pair (the site's heatmap score, paper Figure 3).

    benchmarks/scripts/ranking.py PHASE06_DIR PHASE09_DIR [--ref eevdf] [--json]

The 12 measures of the site's `M` array (6 latency, 6 throughput), median over rounds per
scheduler; each ratio to the reference is oriented so that > 1 is better, capped to [1/10, 10];
score = geometric mean of the 12, plus the latency (first 6) and throughput (last 6) means.
Prints a markdown table sorted by score and the median values in site `M` order.
"""
import argparse
import importlib.util
import json
import math
import statistics
from pathlib import Path

HERE = Path(__file__).resolve().parent
CAP = 10.0


def mod(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), HERE / f"{name}.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


P6, P9 = mod("phase06-report"), mod("phase09-report")

# (label, source, scenario, load "N"/"2N"/None, metric, lower is better), site M order
MEASURES = [
    ("Probe p50, N hogs", "p06", "S1", "N", "probe_p50_us", True),
    ("Probe p99.9, 2N hogs", "p06", "S1", "2N", "probe_p999_us", True),
    ("Interactive p99 + N hogs", "p06", "S2", "N", "lat_p99_us", True),
    ("Busy desktop: interactive p99", "p09", "R7", None, "inter_p99", True),
    ("hackbench: probe p99.9", "p09", "R5", None, "probe_p999", True),
    ("Client/server R8: p99.9", "p09", "R8", None, "rpc_p999", True),
    ("Disk reads + N hogs", "p06", "S5", "N", "reads_per_s", False),
    ("Kernel compile", "p09", "R1", None, "kbuild_s", True),
    ("hackbench: duration", "p09", "R5", None, "messaging_s", True),
    ("SQLite + N hogs", "p09", "R6", None, "tx_per_s", False),
    ("Client/server R8: throughput", "p09", "R8", None, "rpc_rps", False),
    ("R9 rpc chain: throughput", "p09", "R9", None, "rpc_rps", False),
]


def values(d6, d9):
    out = {}  # (label) -> sched -> [values]
    camp, rows = P6.collect(str(d6))
    n = camp.get("nproc") or camp.get("n") or 24
    for label, src, sc, load, metric, _ in MEASURES:
        if src != "p06":
            continue
        lv = {"N": n, "2N": 2 * n}[load]
        for r in rows:
            if r["scenario"] == sc and r["load"] == lv and r["m"].get(metric) is not None:
                out.setdefault(label, {}).setdefault(r["sched"], []).append(r["m"][metric])
    for line in (Path(d9) / "runs.jsonl").read_text().splitlines():
        r = json.loads(line)
        m = dict(r.get("apps") or {})
        for f in (P9.probe, P9.synth, P9.sqlite, P9.rpc):
            m.update(f(r["base"]))
        for label, src, sc, load, metric, _ in MEASURES:
            if src == "p09" and r["scenario"] == sc and m.get(metric) is not None:
                out.setdefault(label, {}).setdefault(r["sched"], []).append(m[metric])
    return out


def gm(xs):
    xs = [min(max(x, 1 / CAP), CAP) for x in xs]
    return math.exp(sum(math.log(x) for x in xs) / len(xs))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("p06")
    ap.add_argument("p09")
    ap.add_argument("--ref", default="eevdf")
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    v = values(a.p06, a.p09)
    med = {lab: {s: statistics.median(x) for s, x in d.items()} for lab, d in v.items()}
    scheds = sorted({s for d in med.values() for s in d})
    res = []
    for s in scheds:
        r = []
        for lab, *_, lower in MEASURES:
            ref, val = med.get(lab, {}).get(a.ref), med.get(lab, {}).get(s)
            if ref is None or val is None or val == 0:
                break
            r.append(ref / val if lower else val / ref)
        if len(r) == len(MEASURES):
            res.append({"sched": s, "score": gm(r), "lat": gm(r[:6]), "thr": gm(r[6:]), "ratios": r,
                        "n": min(len(v[lab][s]) for lab, *_ in MEASURES)})
    res.sort(key=lambda x: -x["score"])
    if a.json:
        print(json.dumps({"medians": med, "ranking": res}, indent=1))
        return
    print(f"Sources: `{Path(a.p06).name}`, `{Path(a.p09).name}`; ratio to {a.ref}, capped at ×{CAP:g}.\n")
    print("| scheduler | score | latency (6) | throughput (6) | rounds |\n|---|---:|---:|---:|---:|")
    for x in res:
        print(f"| {x['sched']} | {x['score']:.2f} | {x['lat']:.2f} | {x['thr']:.2f} | {x['n']} |")
    print("\nMedians (site M order):\n")
    print("| measure | " + " | ".join(x["sched"] for x in res) + " |\n|---|" + "---:|" * len(res))
    for lab, *_ in MEASURES:
        print(f"| {lab} | " + " | ".join(f"{med[lab][x['sched']]:.4g}" for x in res) + " |")


if __name__ == "__main__":
    main()

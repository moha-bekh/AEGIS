#!/usr/bin/env python3
"""Phase 35 summary: classic policies vs native fair class vs Aegis (vm/tb-run.sh results).

    python3 vm/tb-summary.py vm/results/<UTC>-tb-<tag> [--json out.json]
"""
import json
import sys
from collections import defaultdict
from pathlib import Path
from statistics import median

ORDER = ["native", "aegis", "tb-fifo", "tb-rr", "tb-mlfq", "tb-lottery", "tb-stride", "tb-cfs",
         "tb-o1", "tb-bfs", "tb-sjf"]
COLS = [("S1_p50", "S1 probe p50 µs"), ("S1_p99", "S1 probe p99 µs"), ("S1_p999", "S1 probe p99.9 µs"),
        ("S1_rate", "S1 hog throughput M/s"), ("S2_p99", "S2 interactive p99 µs"), ("S2_rate", "S2 hog throughput M/s"),
        ("H_p99", "H probe p99 µs"), ("H_rt", "H round trips k/s")]


def load(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def summarize(target_dir):
    out = target_dir / "out"
    facts = dict(l.split("=", 1) for l in (out / "facts.env").read_text().split() if "=" in l)
    m = defaultdict(lambda: defaultdict(list))
    status = defaultdict(list)
    for line in (out / "status.tsv").read_text().splitlines() if (out / "status.tsv").exists() else []:
        tag, alive, st = line.split("\t")
        status[tag.rsplit("-r", 1)[0] if "-r" in tag else tag].append(alive)
    for f in sorted((out / "raw").glob("*.hog.json")):
        tag = f.name[: -len(".hog.json")]
        cfg, rest = tag.rsplit("-r", 1)
        rep, scen = rest.split("-", 1)
        base = out / "raw" / tag
        hog = load(f)
        if scen == "H":
            if hog and hog.get("totals", {}).get("roundtrips") is not None:
                dur = (hog["end_ns"] - hog["start_ns"]) / 1e9
                m[cfg]["H_rt"].append(hog["totals"]["roundtrips"] / dur / 1000)
            pr = load(f"{base}.probe.json")
            if pr:
                m[cfg]["H_p99"].append(pr["latency"]["p99_ns"] / 1000)
        else:
            if hog:
                m[cfg][f"{scen}_rate"].append(hog["totals"]["work_units_per_s"] / 1e6)
            if scen == "S1":
                pr = load(f"{base}.probe.json")
                if pr:
                    for q in ("p50", "p99", "p999"):
                        m[cfg][f"S1_{q}"].append(pr["latency"][f"{q}_ns"] / 1000)
            else:
                syn = load(f"{base}.synth.json")
                if syn:
                    w = [t for t in syn["threads"] if t["role"] == "worker"]
                    if w:
                        m[cfg]["S2_p99"].append(median(t["wake_latency"]["p99_ns"] for t in w) / 1000)
    return facts, m, status


def fmt(v):
    if v is None:
        return "–"
    return f"{v:,.0f}".replace(",", " ") if v >= 100 else f"{v:.3g}"


def main():
    d = Path(sys.argv[1])
    res = {}
    for t in sorted((d / "collect").glob("*")):
        if not (t / "out" / "facts.env").exists():
            continue
        facts, m, status = summarize(t)
        res[t.name] = {"facts": facts, "metrics": {c: {k: median(v) for k, v in mm.items() if v} for c, mm in m.items()},
                       "ejected": {c: sum(a == "no" for a in v) for c, v in status.items()}}
        print(f"## {t.name} — kernel {facts.get('kernel')}, {facts.get('nproc')} vCPU, sched_ext {facts.get('sched_ext')}\n")
        print("| config | " + " | ".join(h for _, h in COLS) + " | ejections |")
        print("|---|" + "---:|" * (len(COLS) + 1))
        for c in sorted(m, key=lambda c: ORDER.index(c) if c in ORDER else 99):
            row = [fmt(median(m[c][k])) if m[c][k] else "–" for k, _ in COLS]
            print(f"| {c} | " + " | ".join(row) + f" | {res[t.name]['ejected'].get(c, 0)} |")
        print()
    if "--json" in sys.argv:
        Path(sys.argv[sys.argv.index("--json") + 1]).write_text(json.dumps(res, indent=1))


if __name__ == "__main__":
    main()

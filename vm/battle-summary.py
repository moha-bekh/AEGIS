#!/usr/bin/env python3
"""Battle-test summary: python3 vm/battle-summary.py <dir with out/>... (one table per run)."""
import glob, json, re, statistics, sys

CFG = ["eevdf", "aegis-partial", "aegis-switchall", "p04-partial", "p04-switchall"]


def probe(p):
    try:
        l = json.load(open(p))["latency"]
        return "%.0f / %.0f" % (l["p99_ns"] / 1e3, l["p999_ns"] / 1e3)
    except Exception:
        return "-"


def s2(p):
    try:
        s = json.load(open(p))
        w = [t for t in s["threads"] if t.get("role") == "worker" and t.get("wake_latency")]
        return "%.0f" % (statistics.median(t["wake_latency"]["p99_ns"] for t in w) / 1e3)
    except Exception:
        return "-"


def bogo(p):
    try:
        m = re.search(r"bogo-ops-per-second-real-time:\s*([\d.]+)", open(p).read())
        return "%.0f" % float(m.group(1))
    except Exception:
        return "-"


for d in sys.argv[1:]:
    o = glob.glob(d + "/**/out", recursive=True)[0] if not d.endswith("out") else d
    facts = dict(l.strip().split("=", 1) for l in open(o + "/facts.env") if "=" in l)
    n = facts.get("nproc", "?"); r = o + "/raw"
    print(f"## {d}\n{facts.get('cpu_model')} | {facts.get('os')} {facts.get('kernel')} | nproc {n} | {facts.get('duration_s')} s\n")
    print("| config | probe p99 / p99.9 (µs) idle | N hogs | 2N hogs | S2 interactive p99 (µs) | hogs bogo/s at 2N |")
    print("|---|---|---|---|---|---|")
    try:
        N = int(n)
    except ValueError:
        N = 0
    for c in CFG:
        if not glob.glob(f"{r}/{c}-*"):
            continue
        cells = [probe(f"{r}/{c}-S1-load{l}.probe.json") for l in (0, N, 2 * N)]
        print(f"| {c} | " + " | ".join(cells) + f" | {s2(f'{r}/{c}-S2.synth.json')} | {bogo(f'{r}/{c}-S1-load{2*N}.stress.yaml')} |")
    print()

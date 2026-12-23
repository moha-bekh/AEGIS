#!/usr/bin/env python3
"""Report of benchmarks/scripts/insn-cost.sh: instructions per BPF callback, per scheduler.

    benchmarks/scripts/insn-cost-report.py <results dir>  [> report.md]

Per configuration and scenario (medians over rounds when there are several): for each BPF program,
runs, instructions per run, cycles per run, IPC; then the scheduler's total BPF instructions per
context switch and per wakeup of the machine in the same window. scx_nullsel bounds the
measurement's own cost (perf's counter reads around a trivial body).
"""
import json
import re
import statistics
import sys
from collections import defaultdict
from pathlib import Path

D = Path(sys.argv[1])
R = D / "raw"
camp = json.loads((D / "campaign.json").read_text())


def perf_csv(p):
    v = {}
    if not p.exists():
        return v
    for line in p.read_text().splitlines():
        f = line.split(",")
        if len(f) >= 3 and f[0].replace(".", "").isdigit():
            v[f[2]] = float(f[0])
    return v


def runs(p):
    v = {}
    for m in re.finditer(r"@runs\[fentry:bpf:\d+:([^\]]+)\]: (\d+)", p.read_text() if p.exists() else ""):
        v[m.group(1)] = int(m.group(2))
    return v


def mach(tag):
    m = perf_csv(R / f"{tag}.machine.csv")
    return m.get("context-switches", 0.0), m.get("sched:sched_wakeup", 0.0)


rows = defaultdict(list)  # (cfg, sc) -> list of per-round dicts
for pr in sorted(R.glob("*.ids.txt")):
    tag = pr.name[: -len(".ids.txt")]
    rep, cfg, sc = re.match(r"r(\d+)-(.+)-([A-Z0-9]+)$", tag).groups()
    ids = dict(l.split() for l in pr.read_text().splitlines() if l.strip())
    rn = {}
    for m in re.finditer(r"@runs\[fentry:bpf:(\d+):([^\]]+)\]: (\d+)", (R / f"{tag}.runs.txt").read_text()):
        if m.group(1) in ids and ids[m.group(1)] == m.group(2):
            rn[m.group(2)] = int(m.group(3))
    csA, wkA = mach(f"{tag}.A")
    b = perf_csv(R / f"{tag}.B.total.csv"); csB, wkB = mach(f"{tag}.B")
    det = {}
    for nm in ids.values():
        c = perf_csv(R / f"{tag}.C.{nm}.csv")
        if c:
            csC, _ = mach(f"{tag}.C.{nm}")
            det[nm] = {"insn": c.get("instructions", 0.0), "cyc": c.get("cycles", 0.0), "cs": csC}
    rows[(cfg, sc)].append({"runs": rn, "csA": csA, "B": b, "csB": csB, "wkB": wkB, "det": det})

med = lambda xs: statistics.median(xs) if xs else 0
print("# Instructions per scheduling callback\n")
print(f"{camp['cpu']}, kernel {camp['kernel']}, {camp['nproc']} CPUs, governor {camp['governor']}, "
      f"{camp['mode']}, {camp['reps']} round(s) × {camp['duration_s']} s per pass, commit {camp['commit'][:8]}. "
      "Pass A: runs (bpftrace). Pass B: instructions and cycles inside all the scheduler's BPF programs "
      "(`perf stat -b`, helpers and kfuncs included). Pass C: the same per program; instructions per run = "
      "C's count / A's runs, both scaled by their window's context switches (same workload, separate passes).\n")
summary = []
for (cfg, sc), lst in sorted(rows.items(), key=lambda kv: (kv[0][1], kv[0][0])):
    print(f"## {cfg} — {sc}\n")
    names = sorted({n for r in lst for n in r["det"]}, key=lambda n: -med([r["runs"].get(n, 0) for r in lst]))
    if names:
        print("| program | runs (pass A) | instructions/run | cycles/run | IPC |\n|---|---|---|---|---|")
        for n in names:
            ipr, cpr, ipc, ru = [], [], [], []
            for r in lst:
                d = r["det"].get(n); k = r["runs"].get(n, 0)
                if not d or not k or not r["csA"] or not d["cs"]:
                    continue
                runs_c = k * d["cs"] / r["csA"]  # runs expected in pass C's window
                ipr.append(d["insn"] / runs_c); cpr.append(d["cyc"] / runs_c)
                ipc.append(d["insn"] / d["cyc"] if d["cyc"] else 0); ru.append(k)
            if ipr:
                print(f"| {n} | {med(ru):,.0f} | {med(ipr):,.0f} | {med(cpr):,.0f} | {med(ipc):.2f} |")
        print()
    ti = med([r["B"].get("instructions", 0) for r in lst]); tc = med([r["B"].get("cycles", 0) for r in lst])
    cs = med([r["csB"] for r in lst]); wk = med([r["wkB"] for r in lst])
    print(f"Pass B total: {ti:,.0f} instructions, {tc:,.0f} cycles in the scheduler's BPF code; "
          f"machine: {cs:,.0f} context switches, {wk:,.0f} wakeups.\n")
    summary.append((sc, cfg, ti / cs if cs else 0, ti / wk if wk else 0, tc / cs if cs else 0, ti / tc if tc else 0))
print("## Summary: scheduler BPF code per scheduling event (pass B)\n")
print("| scenario | scheduler | instructions / context switch | instructions / wakeup | cycles / context switch | IPC |\n|---|---|---|---|---|---|")
for sc, cfg, a, b, c, d in summary:
    note = " (decides in user space; BPF side only)" if cfg == "rustland" else (" (floor: select_cpu only)" if cfg == "nullsel" else "")
    print(f"| {sc} | {cfg}{note} | {a:,.0f} | {b:,.0f} | {c:,.0f} | {d:.2f} |")

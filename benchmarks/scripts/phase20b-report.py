#!/usr/bin/env python3
"""Phase 20b conformance report (benchmarks/scripts/phase20b.sh) -> report.md.

Usage: phase20b-report.py RESULTS_DIR
Shares are computed from the CPU time (utime+stime) each hog received over a fixed window.
Median over rounds; "deviation" = measured share - expected share (percentage points).
"""
import json
import statistics
import sys
from pathlib import Path

EXPECT = {  # test -> (label, function(values) -> measured %, expected %)
    "C1": ("nice 0 vs nice 5: share of nice 0", lambda v: 100 * v[0] / (v[0] + v[1]), 100 * 1024 / (1024 + 335)),
    "C1b": ("nice 0 vs nice 19: share of nice 0", lambda v: 100 * v[0] / (v[0] + v[1]), 100 * 1024 / (1024 + 15)),
    "C1c": ("nice 0 / 0 / 10: share of nice 10", lambda v: 100 * v[2] / sum(v), 100 * 110 / (2 * 1024 + 110)),
    "C1d": ("24 nice 0 vs 24 nice 19, unpinned: share of nice 0", lambda v: 100 * v[0] / (v[0] + v[1]), 100 * 1024 / (1024 + 15)),
    "C2": ("normal vs SCHED_IDLE: share of normal", lambda v: 100 * v[0] / (v[0] + v[1]), None),
    "C3": ("cgroup cpu.weight 100 vs 1000: share of 100", lambda v: 100 * v[0] / (v[0] + v[1]), 100 * 100 / 1100),
    "C4": ("cgroup cpu.max 20 %: CPU obtained", lambda v: 100 * v[0] / v[1], 20.0),
}


def main():
    out = Path(sys.argv[1])
    camp = json.loads((out / "campaign.json").read_text())
    scheds = camp["schedulers"]
    data = {}
    for line in (out / "runs.jsonl").read_text().splitlines():
        r = json.loads(line)
        data.setdefault((r["sched"], r["test"]), []).append(r["values"])
    L = [f"# Phase 20b — conformance: `{out.name}`", "",
         f"Commit `{camp['commit'][:7]}`, {camp['reps']} rounds, {camp['duration_s']} s per test, CPU {camp['cpu']}, "
         f"kernel {camp['kernel']}, Aegis options `{camp.get('aegis_args') or '(default)'}`. Median of rounds [min..max].", ""]
    ej = out / "ejections.txt"
    L += [f"**Ejections**: {ej.read_text().strip() if ej.exists() else 'none'}", ""]
    L += ["| test | expected (EEVDF theory) | " + " | ".join(scheds) + " |", "|---|---|" + "---|" * len(scheds)]
    for t, (lab, f, exp) in EXPECT.items():
        cells = []
        for s in scheds:
            vs = [f(v) for v in data.get((s, t), []) if sum(v[:2]) > 0]
            cells.append("–" if not vs else f"{statistics.median(vs):.1f} % [{min(vs):.1f}..{max(vs):.1f}]")
        L.append(f"| {lab} | {'–' if exp is None else f'{exp:.1f} %'} | " + " | ".join(cells) + " |")
    cells = []
    for s in scheds:
        vs = data.get((s, "C5"), [])
        cells.append("–" if not vs else f"{statistics.median(v[0] for v in vs) / camp['duration_s']:,.0f} bogo/s, {statistics.median(v[1] for v in vs):.0f} switches".replace(",", " "))
    L.append("| C5 affinity changed every 20 ms (8 hogs): throughput | – | " + " | ".join(cells) + " |")
    (out / "report.md").write_text("\n".join(L) + "\n")
    print("\n".join(L))


if __name__ == "__main__":
    main()

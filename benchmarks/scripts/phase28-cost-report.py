#!/usr/bin/env python3
"""Phase 28 step 0 report (benchmarks/scripts/phase28-cost.sh) -> report.md + summary.json.

Usage: phase28-cost-report.py RESULTS_DIR
Per scenario and configuration: the workload metric (median over rounds [min..max]) and the BPF
cost: total BPF time of the scheduler's programs, per wakeup (ops.runnable count, i.e. every task
that becomes runnable) and per second of the scenario, plus the share of the machine it uses.
"""
import json
import statistics
import sys
from pathlib import Path


def load(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def metrics(sc, base, apps):
    m = {k: v for k, v in apps.items() if isinstance(v, (int, float))}
    pr = load(f"{base}.probe.json")
    if pr and "latency" in pr:
        L = pr["latency"]
        m.update(probe_p50=L["p50_ns"] / 1e3, probe_p99=L["p99_ns"] / 1e3, probe_p999=L["p999_ns"] / 1e3)
    rp = load(f"{base}.rpc.json")
    if rp and "latency" in rp:
        m.update(rpc_rps=rp["totals"]["requests_per_s"], rpc_p99=rp["latency"]["p99_ns"] / 1e3,
                 rpc_p999=rp["latency"]["p999_ns"] / 1e3)
    ps, st = load(f"{base}.prog_stats.json"), load(f"{base}.aegis-stats.json")
    if ps and st:
        tot = sum(v["run_time_ns"] for v in ps.values())
        T = st.get("totals", {})
        wak = T.get("runnable", 0)
        el = st.get("elapsed_s") or 0
        m["bpf_ns_per_wake"] = tot / wak if wak else None
        m["wakes_per_s"] = wak / el if el else None
        m["bpf_cpu_pct"] = 100 * tot / 1e9 / el if el else None
        m["_progs"] = {k: v["run_time_ns"] / wak for k, v in ps.items() if wak and v["run_time_ns"]}
    return m


ROWS = [
    ("Q0", "probe_p50", "Q0 N/2 hogs: probe p50 (µs)"), ("Q0", "probe_p99", "Q0 N/2 hogs: probe p99 (µs)"),
    ("Q1", "probe_p50", "Q1 2N hogs: probe p50 (µs)"), ("Q1", "probe_p999", "Q1 2N hogs: probe p99.9 (µs)"),
    ("Q4", "messaging_s", "Q4 hackbench (s)"), ("Q4", "probe_p99", "Q4 hackbench: probe p99 (µs)"),
    ("Q5", "rpc_rps", "Q5 rpc 24/4 (req/s)"), ("Q5", "rpc_p99", "Q5 rpc p99 (µs)"),
    ("Q6", "rpc_rps", "Q6 rpc chain (req/s)"), ("Q6", "rpc_p99", "Q6 rpc chain p99 (µs)"),
]
COST = [("bpf_ns_per_wake", "BPF ns per wakeup"), ("wakes_per_s", "wakeups/s"), ("bpf_cpu_pct", "BPF as % of one CPU")]


def fmt(v):
    if v is None:
        return "–"
    if abs(v) >= 1000:
        return f"{v:,.0f}".replace(",", " ")
    return f"{v:.1f}" if abs(v) >= 10 else f"{v:.2f}"


def cell(vs):
    vs = [v for v in vs if v is not None]
    if not vs:
        return "–", None
    md = statistics.median(vs)
    return (f"{fmt(md)} [{fmt(min(vs))}..{fmt(max(vs))}]" if len(vs) > 1 else fmt(md)), md


def main():
    out = Path(sys.argv[1])
    camp = json.loads((out / "campaign.json").read_text())
    cfgs = camp["cfgs"]
    data = {}
    for line in (out / "runs.jsonl").read_text().splitlines():
        r = json.loads(line)
        data.setdefault((r["cfg"], r["scenario"]), []).append(metrics(r["scenario"], r["base"], r["apps"]))
    L = [f"# Phase 28 step 0 — BPF cost and gaps: `{out.name}`", "",
         f"Commit `{camp['commit'][:7]}`, {camp['reps']} rounds, kernel {camp['kernel']}, governor {camp['governor']}, "
         f"`bpf_stats` {'enabled' if camp.get('bpf_stats', True) else 'disabled'}. aegis-x = `{camp.get('x_flags') or '–'}`. Median [min..max].", ""]
    ej = out / "ejections.txt"
    L += [f"**Ejections**: {ej.read_text().strip() if ej.exists() else 'none'}", ""]
    L += ["| metric | " + " | ".join(cfgs) + " |", "|---|" + "---|" * len(cfgs)]
    summary = {}
    for sc, key, lab in ROWS:
        cells = []
        for c in cfgs:
            s, md = cell([m.get(key) for m in data.get((c, sc), [])])
            cells.append(s); summary[f"{sc}.{key}.{c}"] = md
        L.append(f"| {lab} | " + " | ".join(cells) + " |")
    L += ["", "## BPF cost per scenario", "", "| scenario | measure | " + " | ".join(c for c in cfgs if c != "eevdf") + " |",
          "|---|---|" + "---|" * len([c for c in cfgs if c != "eevdf"])]
    for sc in camp["scenarios"]:
        for key, lab in COST:
            cells = []
            for c in cfgs:
                if c == "eevdf":
                    continue
                s, md = cell([m.get(key) for m in data.get((c, sc), [])])
                cells.append(s); summary[f"{sc}.{key}.{c}"] = md
            L.append(f"| {sc} | {lab} | " + " | ".join(cells) + " |")
    L += ["", "## Per-program detail (ns per wakeup, median)", ""]
    for c in cfgs:
        if c == "eevdf":
            continue
        for sc in camp["scenarios"]:
            progs = {}
            for m in data.get((c, sc), []):
                for k, v in (m.get("_progs") or {}).items():
                    progs.setdefault(k, []).append(v)
            top = sorted(((statistics.median(v), k) for k, v in progs.items()), reverse=True)[:8]
            if top:
                L.append(f"- {c} {sc}: " + ", ".join(f"`{k.removeprefix('aegis_')}` {v:.0f}" for v, k in top))
    (out / "report.md").write_text("\n".join(L) + "\n")
    (out / "summary.json").write_text(json.dumps(summary, indent=1))
    print("\n".join(L))


if __name__ == "__main__":
    main()

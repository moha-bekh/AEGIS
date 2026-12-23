#!/usr/bin/env python3
"""Phase 14 report: online self-tuning on changing workloads (phase14.sh) -> report.md.

Usage: phase14-report.py RESULTS_DIR
Values: median [min..max] over rounds. For each metric of each phase, the "best fixed" Aegis
configuration (p10 and its fixed alternatives p10*) is chosen offline by median, and each
autotune scheduler (p14hill/p14bandit/p14ctx) is compared with it and with P10 using the Phase 06
noise rule: band = max(10 %, spread(ref), spread(candidate)), spread = (max - min) / median.
Autotune section: changes per phase and configuration at the end of each phase (autotune.jsonl).
"""
import json
import re
import statistics
import sys
from collections import defaultdict
from pathlib import Path

FIXED_PREFIX = "p10"
TUNED = ["p14hill", "p14bandit", "p14ctx"]


def load(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def probe(base):
    js = load(f"{base}.probe.json")
    if not js or "latency" not in js:
        return {}
    lat = js["latency"]
    return {"probe_p50": lat["p50_ns"] / 1e3, "probe_p99": lat["p99_ns"] / 1e3,
            "probe_p999": lat["p999_ns"] / 1e3}


def synth(base):
    js = load(f"{base}.synth.json")
    if not js:
        return {}
    w = [t for t in js.get("threads", []) if t.get("role") == "worker" and t.get("wake_latency")]
    if not w:
        return {}
    return {"inter_p50": statistics.median(t["wake_latency"]["p50_ns"] / 1e3 for t in w),
            "inter_p99": statistics.median(t["wake_latency"]["p99_ns"] / 1e3 for t in w)}


def rpc(base):
    js = load(f"{base}.rpc.json")
    if not js or "latency" not in js:
        return {}
    L = js["latency"]
    return {"rpc_rps": js["totals"]["requests_per_s"], "rpc_p99": L["p99_ns"] / 1e3,
            "rpc_p999": L["p999_ns"] / 1e3}


def stress(base):
    try:
        text = Path(f"{base}.stress.yaml").read_text()
    except OSError:
        return {}
    m = re.search(r"bogo-ops-per-second-real-time:\s*([\d.]+)", text)
    return {"hog_bogo_per_s": float(m.group(1))} if m else {}


ROWS = [  # (phase, key, label, lower_is_better)
    ("S2", "inter_p50", "S2 interactive p50 (µs)", True),
    ("S2", "inter_p99", "S2 interactive p99 (µs)", True),
    ("S2", "probe_p99", "S2 probe p99 (µs)", True),
    ("S2", "probe_p999", "S2 probe p99.9 (µs)", True),
    ("S2", "hog_bogo_per_s", "S2 hog throughput (bogo/s)", False),
    ("HB", "messaging_s", "HB hackbench, median per run (s)", True),
    ("HB", "probe_p99", "HB probe p99 (µs)", True),
    ("HB", "probe_p999", "HB probe p99.9 (µs)", True),
    ("RPC", "rpc_rps", "RPC requests/s", False),
    ("RPC", "rpc_p99", "RPC latency p99 (µs)", True),
    ("RPC", "rpc_p999", "RPC latency p99.9 (µs)", True),
    ("RPC", "probe_p99", "RPC probe p99 (µs)", True),
    ("KB", "kbuild_objects", "KB objects built during the phase", False),
    ("KB", "inter_p99", "KB interactive p99 (µs)", True),
    ("KB", "probe_p99", "KB probe p99 (µs)", True),
    ("KB", "probe_p999", "KB probe p99.9 (µs)", True),
]


def fmt(v):
    if v is None:
        return "–"
    if abs(v) >= 1000:
        return f"{v:,.0f}".replace(",", " ")
    if abs(v) >= 100:
        return f"{v:.0f}"
    return f"{v:.3g}"


def cell(vals):
    if not vals:
        return "–"
    return f"{fmt(statistics.median(vals))} [{fmt(min(vals))}..{fmt(max(vals))}]"


def spread(v):
    m = statistics.median(v)
    return (max(v) - min(v)) / m if m else 0


def verdict(ref, cand, lower):
    if not ref or not cand:
        return "n/a"
    mr, mc = statistics.median(ref), statistics.median(cand)
    if mr == 0:
        return "n/a"
    band = max(0.10, spread(ref), spread(cand))
    d = (mc - mr) / mr
    tag = "≈" if abs(d) <= band else ("**better**" if (d < 0) == lower else "worse")
    return f"{d:+.0%} {tag} (±{band:.0%})"


def tun_str(t):
    return f"lt{t['lat_timer_ns'] // 1000}/ch{t['clamp_head_pm']}/lb{t['lat_burst']}"


def main(d):
    d = Path(d)
    camp = load(d / "campaign.json") or {}
    runs = [json.loads(l) for l in (d / "runs.jsonl").read_text().splitlines() if l.strip()]
    data = defaultdict(lambda: defaultdict(list))  # (phase, key) -> sched -> values
    windows = defaultdict(list)  # sched -> runs
    for r in runs:
        b, s, ph = r["base"], r["sched"], r["phase"]
        m = {}
        m.update(probe(b))
        m.update(synth(b))
        m.update(rpc(b))
        m.update(stress(b))
        a = r.get("apps", {})
        if a.get("messaging_runs_s"):
            m["messaging_s"] = statistics.median(a["messaging_runs_s"])
        if "kbuild_objects" in a:
            m["kbuild_objects"] = a["kbuild_objects"]
        for k, v in m.items():
            data[(ph, k)][s].append(v)
        windows[s].append(r)
    scheds = camp.get("schedulers") or sorted({r["sched"] for r in runs})
    fixed = [s for s in scheds if s.startswith(FIXED_PREFIX)]
    tuned = [s for s in scheds if s in TUNED]
    out = [f"# Phase 14 — report `{d.name}`", "",
           f"commit {camp.get('commit', '?')[:12]}, {camp.get('reps', '?')} rounds, phases of "
           f"{camp.get('phase_s', '?')} s (S2 → HB → RPC → KB under a single instance), nproc "
           f"{camp.get('nproc', '?')}.", ""]
    ej = d / "ejections.txt"
    out += [f"**Abnormal exits / ejections: {ej.read_text().split() if ej.exists() else 'none'}**", ""]
    out += ["## Values (median [min..max])", "", "| metric | " + " | ".join(scheds) + " |",
            "|---" * (len(scheds) + 1) + "|"]
    for ph, k, label, _ in ROWS:
        out.append(f"| {label} | " + " | ".join(cell(data[(ph, k)].get(s, [])) for s in scheds) + " |")
    if fixed and tuned:
        out += ["", "## Autotuning vs the best fixed configuration (chosen after the fact)", "",
                "| metric | best fixed | " + " | ".join(f"{t} vs best" for t in tuned)
                + " | " + " | ".join(f"{t} vs p10" for t in tuned) + " |",
                "|---" * (2 + 2 * len(tuned)) + "|"]
        for ph, k, label, lower in ROWS:
            cand = {s: data[(ph, k)].get(s, []) for s in fixed if data[(ph, k)].get(s)}
            if not cand:
                continue
            pick = (min if lower else max)(cand, key=lambda s: statistics.median(cand[s]))
            row = [label, f"{pick} {fmt(statistics.median(cand[pick]))}"]
            row += [verdict(cand[pick], data[(ph, k)].get(t, []), lower) for t in tuned]
            row += [verdict(data[(ph, k)].get("p10", []), data[(ph, k)].get(t, []), lower) for t in tuned]
            out.append("| " + " | ".join(row) + " |")
    # controller behaviour per phase
    out += ["", "## Controller behaviour", "",
            "| run | phase | changes | reverts | config at end of phase | mean objective (windows) |",
            "|---|---|---|---|---|---|"]
    for s in scheds:
        if not s.startswith("p14"):
            continue
        for r in windows[s]:
            tag = Path(r["base"]).name.rsplit("-", 1)[0]
            log = d / "raw" / f"{tag}.autotune.jsonl"
            if not log.exists():
                continue
            lines = [json.loads(l) for l in log.read_text().splitlines() if l.strip()]
            start = next((x["start"] for x in lines if x.get("type") == "header"), None)
            evs = [x for x in lines if x.get("type") == "event"]
            inph = [e for e in evs if r["t_start"] <= e["unix"] <= r["t_end"]]
            chg = sum(1 for e in inph if e["event"]["old"] != e["event"]["new"])
            rev = sum(1 for e in inph if e["event"]["kind"] in ("revert", "freeze"))
            last = [e for e in evs if e["unix"] <= r["t_end"]]
            cfg = last[-1]["event"]["new"] if last else start
            objs = [e["event"]["objective"] for e in inph if e["event"]["kind"] in ("window", "accept", "revert", "pull")]
            out.append(f"| {tag} | {r['phase']} | {chg} | {rev} | {tun_str(cfg) if cfg else '–'} | "
                       f"{fmt(statistics.mean(objs)) if objs else '–'} |")
    # hot-path cost (bpf_stats), when enabled
    costs = []
    for s in scheds:
        for p in sorted((d / "raw").glob(f"r*-{s}.prog_stats.json")):
            ps = load(p) or {}
            for name in ("aegis_running", "aegis_stopping", "aegis_dispatch"):
                it = ps.get(name) or {}
                if it.get("run_cnt"):
                    costs.append((s, name, it["run_time_ns"] / it["run_cnt"]))
    if costs:
        out += ["", "## BPF cost per call (bpf_stats, ns)", "", "| sched | program | median |", "|---|---|---|"]
        agg = defaultdict(list)
        for s, n, c in costs:
            agg[(s, n)].append(c)
        for (s, n), v in sorted(agg.items()):
            out.append(f"| {s} | {n} | {cell(v)} |")
    (d / "report.md").write_text("\n".join(out) + "\n")
    print(d / "report.md")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])

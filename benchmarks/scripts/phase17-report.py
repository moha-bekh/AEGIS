#!/usr/bin/env python3
"""Phase 17 energy report (benchmarks/scripts/phase17.sh) -> report.md.

Usage: phase17-report.py RESULTS_DIR
Power = package energy / wall time (whole package). "Above idle" subtracts the median E0 power
of the same scheduler. Verdicts use the Phase 06 noise rule (band = max(10 %, spreads)); power
differences are also given with a 3 % floor since RAPL is precise but the machine is not quiet.
"""
import json
import statistics
import sys
from pathlib import Path

NAMES = {"eevdf": "EEVDF", "p10": "P10", "p17p6": "P10 + pack 6 (1 CCX)", "p17p12": "P10 + pack 12 (2 CCX)"}


def load(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def extra(base, sc):
    out = {}
    if sc == "E1":
        js = load(f"{base}.synth.json")
        w = [t for t in (js or {}).get("threads", []) if t.get("wake_latency")]
        if w:
            out["inter_p50"] = statistics.median(t["wake_latency"]["p50_ns"] / 1e3 for t in w)
            out["inter_p99"] = statistics.median(t["wake_latency"]["p99_ns"] / 1e3 for t in w)
    if sc == "E2":
        js = load(f"{base}.rpc.json")
        if js and "latency" in js:
            out["rpc_rps"] = js["totals"]["requests_per_s"]
            out["rpc_requests"] = js["totals"]["requests"]
            out["rpc_p50"] = js["latency"]["p50_ns"] / 1e3
            out["rpc_p99"] = js["latency"]["p99_ns"] / 1e3
    if sc == "E3":
        js = load(f"{base}.media.json")
        if js:
            a, r = js["roles"].get("audio") or {}, js["roles"].get("render") or {}
            out["audio_miss"] = a.get("misses", 0)
            out["frame_p99"] = ((r.get("frame_interval") or {}).get("p99_ns", 0)) / 1e3
    return out


ROWS = [
    ("E0", "watts", "E0 idle: power", "W", True),
    ("E1", "watts", "E1 interactive 8 threads: power", "W", True),
    ("E1", "watts_above", "E1: power above idle", "W", True),
    ("E1", "inter_p50", "E1: wakeup p50", "µs", True),
    ("E1", "inter_p99", "E1: wakeup p99", "µs", True),
    ("E2", "watts", "E2 rpc 4/1: power", "W", True),
    ("E2", "uj_per_req", "E2: energy per request", "µJ", True),
    ("E2", "rpc_rps", "E2: requests/s", "/s", False),
    ("E2", "rpc_p50", "E2: latency p50", "µs", True),
    ("E2", "rpc_p99", "E2: latency p99", "µs", True),
    ("E3", "watts", "E3 media: power", "W", True),
    ("E3", "watts_above", "E3: power above idle", "W", True),
    ("E3", "audio_miss", "E3: audio xruns", "", True),
    ("E3", "frame_p99", "E3: frame interval p99", "µs", True),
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
    return "–" if not vals else f"{fmt(statistics.median(vals))} [{fmt(min(vals))}..{fmt(max(vals))}]"


def verdict(ref, cand, lower):
    if not ref or not cand:
        return "n/a"
    mr, mc = statistics.median(ref), statistics.median(cand)
    if mr == 0:
        return "≈" if mc == 0 else ("worse" if lower else "better")

    def spread(v):
        m = statistics.median(v)
        return (max(v) - min(v)) / m if m else 0

    band = max(0.10, spread(ref), spread(cand))
    d = (mc - mr) / mr
    tag = "≈" if abs(d) <= band else ("**better**" if (d < 0) == lower else "worse")
    return f"{d:+.0%} {tag} (±{band:.0%})"


def main():
    out = Path(sys.argv[1])
    camp = load(out / "campaign.json") or {}
    scheds = camp.get("schedulers", [])
    data, runs = {}, []
    for line in (out / "runs.jsonl").read_text().splitlines():
        r = json.loads(line)
        m = dict(r["apps"])
        m["watts"] = m["energy_j"] / m["wall_s"] if m.get("wall_s") else 0
        m.update(extra(r["base"], r["scenario"]))
        if r["scenario"] == "E2" and m.get("rpc_requests"):
            m["uj_per_req"] = 1e6 * m["energy_j"] / m["rpc_requests"]
        runs.append((r, m))
    idle = {}
    for r, m in runs:
        if r["scenario"] == "E0":
            idle.setdefault(r["sched"], []).append(m["watts"])
    for r, m in runs:
        if r["sched"] in idle and r["scenario"] != "E0":
            m["watts_above"] = m["watts"] - statistics.median(idle[r["sched"]])
        for k, v in m.items():
            if isinstance(v, (int, float)) and k not in ("rc",):
                data.setdefault((r["sched"], r["scenario"], k), []).append(float(v))
    L = [f"# Phase 17 — energy at light load: `{out.name}`", "",
         f"Commit `{camp.get('commit', '?')[:7]}`, {camp.get('reps')} rounds, {camp.get('duration_s')} s per scenario, "
         f"governor `{camp.get('governor')}` / EPP `{camp.get('epp')}`. RAPL energy of the whole package "
         "(every process on the machine).", ""]
    ej = out / "ejections.txt"
    L += [f"**Ejections**: {ej.read_text().strip() if ej.exists() else 'none'}", ""]
    L += ["| metric | " + " | ".join(NAMES.get(s, s) for s in scheds) + " |", "|---|" + "---|" * len(scheds)]
    for sc, k, lab, unit, _ in ROWS:
        L.append(f"| {lab}{' (' + unit + ')' if unit else ''} | " +
                 " | ".join(cell(data.get((s, sc, k))) for s in scheds) + " |")
    for ref in ("eevdf", "p10"):
        if ref not in scheds:
            continue
        others = [s for s in scheds if s != ref]
        L += ["", f"## Verdicts against {NAMES[ref]}", "",
              "| metric | " + " | ".join(NAMES.get(s, s) for s in others) + " |", "|---|" + "---|" * len(others)]
        for sc, k, lab, _, lower in ROWS:
            L.append(f"| {lab} | " + " | ".join(
                verdict(data.get((ref, sc, k)), data.get((s, sc, k)), lower) for s in others) + " |")
    (out / "report.md").write_text("\n".join(L) + "\n")
    print("\n".join(L))


if __name__ == "__main__":
    main()

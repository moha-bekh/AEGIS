#!/usr/bin/env python3
"""Phase 09 report: real applications (benchmarks/scripts/phase09.sh) -> report.md.

Usage: phase09-report.py RESULTS_DIR
Values: median [min..max] over rounds. Verdicts vs EEVDF and P04 with the Phase 06 noise rule:
band = max(10 %, spread(ref), spread(candidate)), spread = (max - min) / median.
"""
import json
import statistics
import sys
from pathlib import Path

NAMES = {"eevdf": "EEVDF", "p04": "P04", "p08": "P08", "p08v": "P08v", "p10": "P10", "p10m": "P10 + dispatch local", "p10vl": "P10 + local victim", "p13a": "P10 + wake groups", "p13t": "P10 + tick local", "p13l": "P10 + local timer", "p13s": "P10 + sync guard", "p13p": "P10 + sync guard + prev idle", "p18d": "P10 + victim-drain", "p18dp": "P10 + victim-drain + prev-idle", "p13sl": "P10 + sync guard + local timer", "lavd": "scx_lavd"}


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
            "probe_p999": lat["p999_ns"] / 1e3, "probe_missed": js.get("missed_periods", 0)}


def synth(base):
    js = load(f"{base}.synth.json")
    if not js:
        return {}
    w = [t for t in js.get("threads", []) if t.get("role") == "worker" and t.get("wake_latency")]
    if not w:
        return {}
    return {"inter_p50": statistics.median(t["wake_latency"]["p50_ns"] / 1e3 for t in w),
            "inter_p99": statistics.median(t["wake_latency"]["p99_ns"] / 1e3 for t in w)}


def sqlite(base):
    js = load(f"{base}.sqlite.json")
    if not js:
        return {}
    return {"tx_per_s": js["tx_per_s"], "tx_p50": js["lat_us"]["p50"], "tx_p99": js["lat_us"]["p99"],
            "tx_p999": js["lat_us"]["p999"]}


def rpc(base):
    js = load(f"{base}.rpc.json")
    if not js or "latency" not in js:
        return {}
    L = js["latency"]
    return {"rpc_rps": js["totals"]["requests_per_s"], "rpc_p50": L["p50_ns"] / 1e3,
            "rpc_p99": L["p99_ns"] / 1e3, "rpc_p999": L["p999_ns"] / 1e3}


# (scenario, metric key, label, unit, lower_is_better)
ROWS = [
    ("R1", "kbuild_s", "R1 kernel/mm/fs build (-j48)", "s", True),
    ("R1", "probe_p50", "R1 probe p50", "µs", True),
    ("R1", "probe_p99", "R1 probe p99", "µs", True),
    ("R1", "probe_p999", "R1 probe p99.9", "µs", True),
    ("R1", "probe_missed", "R1 missed periods (of ~15 000)", "", True),
    ("R1", "inter_p50", "R1 interactive p50", "µs", True),
    ("R1", "inter_p99", "R1 interactive p99", "µs", True),
    ("R2", "encode_s", "R2 x264 encode (3000 frames)", "s", True),
    ("R2", "probe_p50", "R2 probe p50", "µs", True),
    ("R2", "probe_p99", "R2 probe p99", "µs", True),
    ("R2", "probe_p999", "R2 probe p99.9", "µs", True),
    ("R3", "xz_s", "R3 xz -T24 compression", "s", True),
    ("R3", "probe_p50", "R3 probe p50", "µs", True),
    ("R3", "probe_p99", "R3 probe p99", "µs", True),
    ("R3", "probe_p999", "R3 probe p99.9", "µs", True),
    ("R4", "render_s", "R4 Blender Cycles render", "s", True),
    ("R4", "probe_p50", "R4 probe p50", "µs", True),
    ("R4", "probe_p99", "R4 probe p99", "µs", True),
    ("R4", "probe_p999", "R4 probe p99.9", "µs", True),
    ("R5", "messaging_s", "R5 hackbench (perf messaging)", "s", True),
    ("R5", "probe_p50", "R5 probe p50", "µs", True),
    ("R5", "probe_p99", "R5 probe p99", "µs", True),
    ("R5", "probe_p999", "R5 probe p99.9", "µs", True),
    ("R6", "tx_per_s", "R6 SQLite transactions/s (+24 hogs)", "/s", False),
    ("R6", "tx_p50", "R6 SQLite latency p50", "µs", True),
    ("R6", "tx_p99", "R6 SQLite latency p99", "µs", True),
    ("R6", "tx_p999", "R6 SQLite latency p99.9", "µs", True),
    ("R8", "rpc_rps", "R8 client/server: requests/s", "/s", False),
    ("R8", "rpc_p99", "R8 client/server: latency p99", "µs", True),
    ("R8", "rpc_p999", "R8 client/server: latency p99.9", "µs", True),
    ("R9", "rpc_rps", "R9 rpc chain: requests/s", "/s", False),
    ("R9", "rpc_p99", "R9 rpc chain: latency p99", "µs", True),
    ("R9", "rpc_p999", "R9 rpc chain: latency p99.9", "µs", True),
    ("R7", "kbuild_s", "R7 desktop: build (-j24)", "s", True),
    ("R7", "encode_s", "R7 desktop: encode (4 threads)", "s", True),
    ("R7", "probe_p50", "R7 desktop: probe p50", "µs", True),
    ("R7", "probe_p99", "R7 desktop: probe p99", "µs", True),
    ("R7", "probe_p999", "R7 desktop: probe p99.9", "µs", True),
    ("R7", "inter_p50", "R7 desktop: interactive p50", "µs", True),
    ("R7", "inter_p99", "R7 desktop: interactive p99", "µs", True),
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


def verdict(ref, cand, lower):
    if not ref or not cand:
        return "n/a"
    mr, mc = statistics.median(ref), statistics.median(cand)
    if mr == 0:
        return "n/a" if mc == 0 else "worse" if lower else "better"

    def spread(v):
        m = statistics.median(v)
        return (max(v) - min(v)) / m if m else 0

    band = max(0.10, spread(ref), spread(cand))
    d = (mc - mr) / mr
    if abs(d) <= band:
        tag = "≈"
    else:
        tag = "**better**" if (d < 0) == lower else "worse"
    return f"{d:+.0%} {tag} (±{band:.0%})"


def main():
    out = Path(sys.argv[1])
    camp = load(out / "campaign.json") or {}
    scheds = camp.get("schedulers", [])
    data = {}  # (sched, scenario, key) -> [values]
    failures = []
    for line in (out / "runs.jsonl").read_text().splitlines():
        r = json.loads(line)
        m = dict(r.get("apps", {}))
        if m.get("rc", 0):
            failures.append(f"{r['sched']} r{r['rep']} {r['scenario']} rc={m['rc']}")
        m.update(probe(r["base"]))
        m.update(synth(r["base"]))
        m.update(sqlite(r["base"]))
        m.update(rpc(r["base"]))
        for k, v in m.items():
            if isinstance(v, (int, float)) and k not in ("rc",):
                data.setdefault((r["sched"], r["scenario"], k), []).append(float(v))
    L = [f"# Phase 09 — real applications: `{out.name}`", "",
         f"Commit `{camp.get('commit', '?')[:7]}`, {camp.get('reps')} rounds, scheduler order rotated; "
         "median [min..max] over rounds. Partial mode: the application and its children are `SCHED_EXT`.", ""]
    if failures:
        L += ["**Failed runs**: " + ", ".join(failures), ""]
    L += ["| metric | " + " | ".join(NAMES.get(s, s) for s in scheds) + " |",
          "|---|" + "---|" * len(scheds)]
    for sc, k, lab, unit, _ in ROWS:
        L.append(f"| {lab}{' (' + unit + ')' if unit else ''} | " +
                 " | ".join(cell(data.get((s, sc, k))) for s in scheds) + " |")
    for ref in ("eevdf", "p04"):
        if ref not in scheds:
            continue
        others = [s for s in scheds if s != ref]
        L += ["", f"## Verdicts against {NAMES[ref]}", "",
              "| metric | " + " | ".join(NAMES.get(s, s) for s in others) + " |",
              "|---|" + "---|" * len(others)]
        for sc, k, lab, _, lower in ROWS:
            L.append(f"| {lab} | " + " | ".join(
                verdict(data.get((ref, sc, k)), data.get((s, sc, k)), lower) for s in others) + " |")
    (out / "report.md").write_text("\n".join(L) + "\n")
    print("\n".join(L))


if __name__ == "__main__":
    main()

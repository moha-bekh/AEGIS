#!/usr/bin/env python3
"""Phase 32 energy attribution report (benchmarks/scripts/phase32-energy.sh) -> report.md.

Usage: phase32-energy-report.py RESULTS_DIR
Cells: median of rounds [min..max]. Power = RAPL package energy / wall time (whole package).
turbostat: Busy%, Bzy_MHz, C2% (deepest state on this host), IRQ/s. perf: wakeups, idle entries
and hrtimer expiries per second, system-wide. "Delta vs p10" is the median difference: a
mechanism's share of the p10 overhead is (p10 - variant) / (p10 - eevdf) when both are outside
the noise band (max(3 %, spreads)).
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


def turbostat(base):
    try:
        lines = [l.split() for l in Path(f"{base}.turbostat.txt").read_text().splitlines() if l.strip()]
    except OSError:
        return {}
    hdr = next((l for l in lines if "Busy%" in l), None)
    if not hdr:
        return {}
    row = lines[lines.index(hdr) + 1] if lines.index(hdr) + 1 < len(lines) else None
    if not row:
        return {}
    out = {}
    for k, v in zip(hdr, row):
        try:
            out[k] = float(v)
        except ValueError:
            pass
    return out


def perf(base, dur):
    out = {}
    try:
        for l in Path(f"{base}.perf.csv").read_text().splitlines():
            f = l.split(",")
            if len(f) >= 3 and f[0].strip().isdigit():
                out[f[2]] = int(f[0]) / dur
    except OSError:
        pass
    return out


def extra(base, sc):
    out = {}
    if sc == "E1":
        js = load(f"{base}.synth.json")
        w = [t for t in (js or {}).get("threads", []) if t.get("wake_latency")]
        if w:
            out["inter_p99"] = statistics.median(t["wake_latency"]["p99_ns"] / 1e3 for t in w)
    if sc == "E2":
        js = load(f"{base}.rpc.json")
        if js and "latency" in js:
            out["rpc_rps"] = js["totals"]["requests_per_s"]
            out["rpc_requests"] = js["totals"]["requests"]
            out["rpc_p99"] = js["latency"]["p99_ns"] / 1e3
    return out


METRICS = [
    ("watts", "W", "power"),
    ("uj_per_req", "µJ", "energy/request"),
    ("Busy%", "%", "Busy%"),
    ("Bzy_MHz", "MHz", "busy freq."),
    ("C2%", "%", "C2 residency"),
    ("irq_s", "/s", "IRQ"),
    ("sched:sched_wakeup", "/s", "wakeups"),
    ("power:cpu_idle", "/s", "idle entries/exits"),
    ("timer:hrtimer_expire_entry", "/s", "hrtimers"),
    ("inter_p99", "µs", "wakeup p99"),
    ("rpc_rps", "/s", "requests/s"),
    ("rpc_p99", "µs", "rpc latency p99"),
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


def main():
    d = Path(sys.argv[1])
    camp = load(d / "campaign.json") or {}
    dur = camp.get("duration_s", 20)
    data = {}  # (variant, scenario) -> metric -> [values]
    order = []
    for l in (d / "runs.jsonl").read_text().splitlines():
        r = json.loads(l)
        v, sc, base = r["variant"], r["scenario"], r["base"]
        if v not in order:
            order.append(v)
        m = data.setdefault((v, sc), {})
        add = lambda k, x: m.setdefault(k, []).append(x)
        add("watts", r["energy_j"] / r["wall_s"])
        t = turbostat(base)
        for k in ("Busy%", "Bzy_MHz", "C2%"):
            if k in t:
                add(k, t[k])
        if "IRQ" in t:
            add("irq_s", t["IRQ"] / dur)
        for k, x in perf(base, dur).items():
            add(k, x)
        for k, x in extra(base, sc).items():
            add(k, x)
        if sc == "E2" and extra(base, sc).get("rpc_requests"):
            add("uj_per_req", r["energy_j"] * 1e6 / extra(base, sc)["rpc_requests"])
    out = [f"# Phase 32 E1 — energy attribution ({d.name})", "",
           f"Commit `{camp.get('commit', '?')}`, {camp.get('reps')} rounds of {dur} s, driver "
           f"`{camp.get('driver')}`, governor `{camp.get('governor')}`, EPP `{camp.get('epp')}`. "
           "Median [min..max] of rounds. Whole-package power (RAPL).", ""]
    for sc in ("E0", "E1", "E2"):
        vs = [v for v in order if (v, sc) in data]
        if not vs:
            continue
        out += [f"## {sc}", "", "| measure | " + " | ".join(vs) + " |", "|---" * (len(vs) + 1) + "|"]
        for k, unit, label in METRICS:
            if not any(k in data[(v, sc)] for v in vs):
                continue
            out.append(f"| {label} ({unit}) | " + " | ".join(cell(data[(v, sc)].get(k, [])) for v in vs) + " |")
        out.append("")
        if "eevdf" in vs and "p10" in vs:
            key = "uj_per_req" if sc == "E2" else "watts"
            e = statistics.median(data[("eevdf", sc)][key]); p = statistics.median(data[("p10", sc)][key])
            gap = p - e
            out += [f"p10 − EEVDF overhead on {key}: {fmt(gap)} ({100 * gap / e:+.1f} %).", ""]
            if abs(gap) > 1e-9:
                out += ["| variant | value | share of overhead removed |", "|---|---|---|"]
                for v in vs:
                    if v in ("eevdf", "p10"):
                        continue
                    x = statistics.median(data[(v, sc)][key])
                    out.append(f"| {v} | {fmt(x)} | {100 * (p - x) / gap:+.0f} % |")
                out.append("")
    ej = d / "ejections.txt"
    out.append(f"Abnormal exits: {ej.read_text().count(chr(10)) if ej.exists() else 0}.")
    (d / "report.md").write_text("\n".join(out) + "\n")
    print("\n".join(out))


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Phase 06 report: aggregate a phase06.sh campaign into tables (Markdown) and SVG charts.

    python3 -I benchmarks/scripts/phase06-report.py benchmarks/results/<UTC>-phase06

Per (scheduler, scenario, metric): median over rounds, [min..max]. Verdict against a reference
(EEVDF and Phase 01): `lower`/`higher` only if the change exceeds the noise band
max(10 %, relative spread of the reference rounds, relative spread of the candidate rounds),
otherwise `within-noise`. Fairness at 2N: Jain index over per-hog CPU work (stress-ng instances).
"""
import json
import math
import os
import re
import statistics
import sys

SCHED_NAMES = {"eevdf": "EEVDF", "p01": "Aegis P01 (simple)", "p04": "Aegis P04 (adaptive)",
               "p05": "Aegis P05 (adaptive+predict)", "lavd": "scx_lavd",
               "p04-noA": "P04 without A (preemption)", "p04-noB": "P04 without B (LAT/BATCH)",
               "p04-noC": "P04 without C (slices)", "p04-noD": "P04 without D (SMT/kicks)",
               "p04-noE": "P04 without E (tick bound)",
               "p07-here": "P07 victim = waker CPU", "p07-loc": "P07 local victim (CCX)",
               "p08": "P08 (P04 − C + fast-select)", "p08v": "P08 + local victim (DSQ)", "p10": "P10 (P08v + timer + bounded head)", "p10m": "P10 + dispatch local", "p10vl": "P10 + local victim", "p13a": "P10 + wake groups", "p13t": "P10 + tick local", "p13l": "P10 + local timer"}
COLORS = {"eevdf": "#4e79a7", "p01": "#9c9c9c", "p04": "#e15759", "p05": "#f28e2b", "lavd": "#59a14f",
          "p07-here": "#17becf", "p07-loc": "#bcbd22", "p08": "#8c564b", "p08v": "#d62728", "p10": "#2ca02c", "p10m": "#9467bd", "p10vl": "#ff7f0e", "p13a": "#17becf", "p13t": "#e377c2", "p04-noA": "#76b7b2", "p04-noB": "#edc948", "p04-noC": "#b07aa1", "p04-noD": "#ff9da7", "p04-noE": "#9c755f"}


def load_json(path):
    try:
        with open(path) as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def stress(path):
    """(aggregate bogo-ops/s real time, [per-instance bogo-ops]) from a stress-ng YAML."""
    try:
        text = open(path).read()
    except OSError:
        return None, []
    agg = None
    m = re.search(r"bogo-ops-per-second-real-time:\s*([\d.]+)", text)
    if m:
        agg = float(m.group(1))
    inst = []
    if "instances:" in text:
        tail = text.split("instances:", 1)[1]
        inst = [float(x) for x in re.findall(r"^\s+bogo-ops:\s*([\d.]+)", tail, re.M)]
    return agg, inst


def jain(xs):
    xs = [x for x in xs if x > 0]
    if not xs:
        return None
    return sum(xs) ** 2 / (len(xs) * sum(x * x for x in xs))


def synth_metrics(js, dur):
    if not js:
        return {}
    workers = [t for t in js.get("threads", []) if t.get("role") == "worker"]
    p50 = [t["wake_latency"]["p50_ns"] / 1e3 for t in workers if t.get("wake_latency")]
    p99 = [t["wake_latency"]["p99_ns"] / 1e3 for t in workers if t.get("wake_latency")]
    out = {}
    if p50:
        out["lat_p50_us"] = statistics.median(p50)
        out["lat_p99_us"] = statistics.median(p99)
        out["lat_p99_worst_us"] = max(p99)
    tot = js.get("totals", {})
    out["work_units_per_s"] = tot.get("work_units_per_s")
    touch = [t["touch_ns"] / t["touches"] / 1e3 for t in workers if t.get("touches")]
    if touch:
        out["touch_us"] = statistics.median(touch)
    if js.get("kind") == "io-disk":
        out["reads_per_s"] = tot.get("messages", 0) / dur
    return out


def collect(d):
    camp = load_json(os.path.join(d, "campaign.json")) or {}
    dur = camp.get("duration_s", 10)
    rows = []
    with open(os.path.join(d, "runs.jsonl")) as f:
        for line in f:
            r = json.loads(line)
            base = r["base"]
            m = {}
            if r["scenario"] == "S1":
                p = load_json(base + ".probe.json")
                if p:
                    lat = p["latency"]
                    m.update(probe_p50_us=lat["p50_ns"] / 1e3, probe_p99_us=lat["p99_ns"] / 1e3,
                             probe_p999_us=lat["p999_ns"] / 1e3, probe_missed=p["missed_periods"])
            else:
                m.update(synth_metrics(load_json(base + ".synth.json"), dur))
            agg, inst = stress(base + ".stress.yaml")
            if agg is not None:
                m["hog_bogo_per_s"] = agg
                if inst:
                    m["hog_jain"] = jain(inst)
            rows.append({**r, "m": m})
    return camp, rows


def band_verdict(ref, cand):
    if not ref or not cand:
        return None, None, "n/a"
    mr, mc = statistics.median(ref), statistics.median(cand)
    if mr == 0:
        return mr, mc, "n/a"

    def spread(v):
        m = statistics.median(v)
        return (max(v) - min(v)) / m if m else 0

    band = max(0.10, spread(ref), spread(cand))
    delta = (mc - mr) / mr
    verdict = "within-noise" if abs(delta) <= band else ("higher" if delta > 0 else "lower")
    return delta, band, verdict


METRICS = [
    ("S1", 0, "probe_p50_us", "probe p50 (µs), idle"),
    ("S1", "H", "probe_p50_us", "probe p50 (µs), N/2"),
    ("S1", "N", "probe_p50_us", "probe p50 (µs), N"),
    ("S1", "2N", "probe_p50_us", "probe p50 (µs), 2N"),
    ("S1", "2N", "probe_p99_us", "probe p99 (µs), 2N"),
    ("S1", "2N", "probe_p999_us", "probe p99.9 (µs), 2N"),
    ("S1", "2N", "probe_missed", "missed probe periods, 2N (of ~6 660)"),
    ("S1", "H", "hog_bogo_per_s", "hog throughput N/2 (bogo/s)"),
    ("S1", "N", "hog_bogo_per_s", "hog throughput N (bogo/s)"),
    ("S1", "2N", "hog_bogo_per_s", "hog throughput 2N (bogo/s)"),
    ("S1", "2N", "hog_jain", "hog Jain fairness 2N"),
    ("S2", "N", "lat_p50_us", "interactive p50 (µs) + N hogs"),
    ("S2", "N", "lat_p99_us", "interactive p99 (µs) + N hogs"),
    ("S2", "N", "hog_bogo_per_s", "hog throughput, S2"),
    ("S3", "N", "lat_p50_us", "bursts p50 (µs) + N hogs"),
    ("S3", "N", "lat_p99_us", "bursts p99 (µs) + N hogs"),
    ("S3", "N", "work_units_per_s", "burst work (units/s)"),
    ("S3", "N", "hog_bogo_per_s", "hog throughput, S3"),
    ("S5", "N", "reads_per_s", "disk reads/s + N hogs"),
    ("S5", "N", "lat_p99_us", "I/O latency p99 (µs)"),
    ("S5", "N", "hog_bogo_per_s", "hog throughput, S5"),
    ("S6", "N", "lat_p50_us", "warm cache p50 (µs) + N hogs"),
    ("S6", "N", "lat_p99_us", "warm cache p99 (µs) + N hogs"),
    ("S6", "N", "touch_us", "2 MiB walk (µs, lower = warmer cache)"),
    ("S6", "N", "hog_bogo_per_s", "hog throughput, S6"),
]


def values(rows, sched, sc, load, metric, n):
    lv = {"H": n // 2, "N": n, "2N": 2 * n}.get(load, load)
    return [r["m"][metric] for r in rows if r["sched"] == sched and r["scenario"] == sc
            and r["load"] == lv and r["m"].get(metric) is not None]


def fmt(x):
    if x is None:
        return "—"
    if abs(x) >= 1000:
        return f"{x:,.0f}".replace(",", " ")
    if abs(x) >= 10:
        return f"{x:.1f}"
    return f"{x:.3g}"


def svg_bars(title, groups, scheds, path, log=False):
    """groups: [(label, {sched: (median, lo, hi)})]."""
    w, h, left, top, bottom = 760, 300, 60, 30, 70
    gw = (w - left - 20) / max(1, len(groups))
    bw = gw * 0.8 / max(1, len(scheds))
    vals = [v[0] for _, g in groups for v in g.values() if v and v[0] is not None]
    if not vals:
        return
    vmax = max(v[2] for _, g in groups for v in g.values() if v)
    vmin = min([v for v in vals if v > 0] or [1])

    def y(v):
        if log:
            lo, hi = math.log10(max(vmin / 2, 1e-3)), math.log10(vmax * 1.2)
            return top + (h - top - bottom) * (1 - (math.log10(max(v, 1e-3)) - lo) / (hi - lo))
        return top + (h - top - bottom) * (1 - v / (vmax * 1.1))

    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="sans-serif" font-size="11">',
           f'<rect width="{w}" height="{h}" fill="white"/>',
           f'<text x="{w/2}" y="18" text-anchor="middle" font-size="13">{title}{" (log scale)" if log else ""}</text>',
           f'<line x1="{left}" y1="{h-bottom}" x2="{w-20}" y2="{h-bottom}" stroke="#333"/>']
    for gi, (label, g) in enumerate(groups):
        x0 = left + gi * gw + gw * 0.1
        for si, s in enumerate(scheds):
            v = g.get(s)
            if not v or v[0] is None:
                continue
            x = x0 + si * bw
            out.append(f'<rect x="{x:.1f}" y="{y(v[0]):.1f}" width="{bw*0.9:.1f}" height="{h-bottom-y(v[0]):.1f}" fill="{COLORS.get(s,"#777")}"/>')
            out.append(f'<line x1="{x+bw*0.45:.1f}" y1="{y(v[1]):.1f}" x2="{x+bw*0.45:.1f}" y2="{y(v[2]):.1f}" stroke="black"/>')
        out.append(f'<text x="{x0+gw*0.4:.1f}" y="{h-bottom+15}" text-anchor="middle">{label}</text>')
    for si, s in enumerate(scheds):
        out.append(f'<rect x="{left+si*170}" y="{h-30}" width="10" height="10" fill="{COLORS.get(s,"#777")}"/>'
                   f'<text x="{left+si*170+14}" y="{h-21}">{SCHED_NAMES.get(s,s)}</text>')
    out.append("</svg>")
    with open(path, "w") as f:
        f.write("\n".join(out))


def main():
    d = sys.argv[1]
    camp, rows = collect(d)
    n = camp.get("nproc", 24)
    scheds = [s for s in camp.get("schedulers", []) if any(r["sched"] == s for r in rows)]
    lines = [f"# Phase 06 — results of `{os.path.basename(d)}`", "",
             f"Commit `{camp.get('commit','?')[:7]}`, {camp.get('reps')} rounds, {camp.get('duration_s')} s per measurement, "
             f"{n} CPUs; scheduler order rotated every round. Values: median [min..max] over rounds.",
             "Caution: when the probe misses many periods (\"missed probe periods\" row), its percentiles",
             "rest on fewer samples and the worst wakeups are missing: latency is then **underestimated**.",
             "At idle (load 0), the probe mostly measures C-state exit, not the scheduler.", ""]
    hdr = "| metric | " + " | ".join(SCHED_NAMES.get(s, s) for s in scheds) + " |"
    lines += [hdr, "|" + "---|" * (len(scheds) + 1)]
    summary = {}
    for sc, load, metric, label in METRICS:
        cells = []
        for s in scheds:
            v = values(rows, s, sc, load, metric, n)
            summary[(s, sc, str(load), metric)] = v
            cells.append(f"{fmt(statistics.median(v))} [{fmt(min(v))}..{fmt(max(v))}]" if v else "—")
        lines.append(f"| {label} | " + " | ".join(cells) + " |")
    for ref in ("eevdf", "p01", "p04"):
        if ref == "p04" and not any(x.startswith(("p04-no", "p07")) for x in scheds):
            continue
        if ref not in scheds:
            continue
        lines += ["", f"## Verdicts against {SCHED_NAMES[ref]} (median Δ, noise band)", "",
                  "| metric | " + " | ".join(SCHED_NAMES.get(s, s) for s in scheds if s != ref) + " |",
                  "|" + "---|" * len(scheds)]
        for sc, load, metric, label in METRICS:
            cells = []
            for s in scheds:
                if s == ref:
                    continue
                dlt, band, ver = band_verdict(summary[(ref, sc, str(load), metric)], summary[(s, sc, str(load), metric)])
                cells.append("n/a" if dlt is None else f"{dlt*100:+.0f} % ({ver}, ±{band*100:.0f} %)")
            lines.append(f"| {label} | " + " | ".join(cells) + " |")
    # charts
    def grp(metric, sc, loads):
        out = []
        for ld in loads:
            g = {}
            for s in scheds:
                v = summary.get((s, sc, str(ld), metric)) or values(rows, s, sc, ld, metric, n)
                if v:
                    g[s] = (statistics.median(v), min(v), max(v))
            out.append(({0: "0", "H": "N/2", "N": "N", "2N": "2N"}.get(ld, str(ld)) if sc == "S1" else sc, g))
        return out
    svg_bars("Probe wakeup latency, p50 (µs)", grp("probe_p50_us", "S1", [0, "H", "N", "2N"]), scheds, os.path.join(d, "fig-s1-p50.svg"), log=True)
    svg_bars("Probe wakeup latency, p99 (µs)", grp("probe_p99_us", "S1", [0, "H", "N", "2N"]), scheds, os.path.join(d, "fig-s1-p99.svg"), log=True)
    svg_bars("Hog throughput (bogo-ops/s)", grp("hog_bogo_per_s", "S1", ["H", "N", "2N"]), scheds, os.path.join(d, "fig-s1-throughput.svg"))
    g2 = [(lbl, gg) for sc in ("S2", "S3") for (lbl, gg) in grp("lat_p99_us", sc, ["N"])]
    svg_bars("p99 latency of interactive tasks under N hogs (µs)", g2, scheds, os.path.join(d, "fig-s2s3-p99.svg"), log=True)
    lines += ["", "Figures: `fig-s1-p50.svg`, `fig-s1-p99.svg`, `fig-s1-throughput.svg`, `fig-s2s3-p99.svg`."]
    with open(os.path.join(d, "report.md"), "w") as f:
        f.write("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    main()

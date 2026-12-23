#!/usr/bin/env python3
"""GAMING-03 report: 0 A.D. replay turn times and rendered frame times per scenario and config.

    benchmarks/scripts/gaming03-report.py RESULTS_DIR [> report.md]

Median [min..max] over rounds; differences of medians against EEVDF.
replay: total time of the 6000 turns, per-turn time percentiles, turns over 50 ms (hitches).
visual: frames after the warm-up; average FPS, 1%-low FPS (mean of the slowest 1% of frames,
as synth-load game), stutters (frames longer than 1.5 periods of the 144 FPS cap), percentiles.
"""
import json
import re
import statistics
import sys
from collections import defaultdict
from pathlib import Path

CAP_NS = 1e9 / 144


def stamps(p):
    try:
        return [int(x) for x in Path(p).read_text().split()]
    except (OSError, ValueError):
        return []


def pct(d, q):
    return d[min(len(d) - 1, int(len(d) * q))]


def replay_metrics(base):
    v = stamps(base + ".turns")
    if len(v) < 100:
        return {}
    d = sorted((b - a) / 1e6 for a, b in zip(v, v[1:]))
    return {"total_s": (v[-1] - v[0]) / 1e9, "t_p50": pct(d, .5), "t_p99": pct(d, .99),
            "t_p999": pct(d, .999), "t_max": d[-1], "t_hitch": sum(1 for x in d if x > 50)}


def visual_metrics(base, warm_s):
    v = stamps(base + ".frames")
    v = [x for x in v if v and x - v[0] > warm_s * 1e9]
    if len(v) < 100:
        return {}
    ns = [b - a for a, b in zip(v, v[1:])]
    d = sorted(ns)
    slow = sorted(ns, reverse=True)[:max(1, len(ns) // 100)]
    return {"fps_avg": len(ns) / ((v[-1] - v[0]) / 1e9), "fps_low1": 1e9 / statistics.mean(slow),
            "stutter_pct": 100.0 * sum(1 for x in ns if x > 1.5 * CAP_NS) / len(ns),
            "f_p50": pct(d, .5) / 1e6, "f_p99": pct(d, .99) / 1e6, "f_p999": pct(d, .999) / 1e6}


def bg_metrics(base):
    m = {}
    try:
        x = re.search(r"bogo-ops-per-second-real-time:\s*([\d.]+)", Path(base + ".stress.yaml").read_text())
        if x:
            m["hog_bogo"] = float(x.group(1))
    except OSError:
        pass
    return m


ROWS = {
    "replay": [("total_s", "replay, total (s)", -1), ("t_p50", "turn p50 (ms)", -1),
               ("t_p99", "turn p99 (ms)", -1), ("t_p999", "turn p99.9 (ms)", -1),
               ("t_max", "turn max (ms)", -1), ("t_hitch", "turns > 50 ms", -1),
               ("hog_bogo", "background hogs (bogo/s)", 1)],
    "visual": [("fps_avg", "average FPS", 1), ("fps_low1", "1% low FPS", 1),
               ("stutter_pct", "stutters (% of frames > 1.5 periods)", -1), ("f_p50", "frame time p50 (ms)", -1),
               ("f_p99", "frame time p99 (ms)", -1), ("f_p999", "frame time p99.9 (ms)", -1)],
}


def fmt(v):
    a = abs(v)
    if a >= 1000:
        return f"{v:,.0f}".replace(",", " ")
    if a >= 100:
        return f"{v:.0f}"
    if a >= 10:
        return f"{v:.1f}"
    return f"{v:.2f}"


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    d = Path(sys.argv[1])
    camp = json.loads((d / "campaign.json").read_text())
    runs = [json.loads(x) for x in (d / "runs.jsonl").read_text().splitlines() if x.strip()]
    scheds, warm = camp["schedulers"], camp.get("visual_warmup_s", 15)
    data = defaultdict(list)
    for r in runs:
        m = replay_metrics(r["base"]) if r["test"] == "replay" else visual_metrics(r["base"], warm)
        if r["test"] == "replay":
            m.update(bg_metrics(r["base"]))
        data[(r["scenario"], r["test"], r["sched"])].append(m)
    print(f"# GAMING-03 — 0 A.D. ({d.name})\n")
    print(f"Commit `{camp['commit'][:8]}`, {camp['game']}, {camp['reps']} rounds, replay {camp['replay']}, "
          f"visual {camp['visual_s']} s ({warm} s warm-up), aegis-x = `{camp.get('aegis_x', '')}`, "
          f"switch-all={camp['switch_all']}. Median [min..max].\n")
    for sc in camp["scenarios"]:
        for t in camp["tests"]:
            print(f"## {sc} — {t}\n")
            print("| measure | " + " | ".join(scheds) + " |")
            print("|---" * (len(scheds) + 1) + "|")
            meds = {}
            for key, label, _ in ROWS[t]:
                cells, any_v = [], False
                for s in scheds:
                    vals = [m[key] for m in data.get((sc, t, s), []) if key in m]
                    if not vals:
                        cells.append("–")
                        continue
                    any_v = True
                    med = statistics.median(vals)
                    meds[(key, s)] = med
                    cells.append(fmt(med) if len(vals) == 1 else f"{fmt(med)} [{fmt(min(vals))}..{fmt(max(vals))}]")
                if any_v:
                    print(f"| {label} | " + " | ".join(cells) + " |")
            others = [s for s in scheds if s != "eevdf"]
            if "eevdf" in scheds and others:
                print("\n| Δ vs EEVDF | " + " | ".join(others) + " |")
                print("|---" * (len(others) + 1) + "|")
                for key, label, better in ROWS[t]:
                    b = meds.get((key, "eevdf"))
                    if not b:
                        continue
                    out = []
                    for o in others:
                        a = meds.get((key, o))
                        if a is None:
                            out.append("–")
                            continue
                        p = 100.0 * (a - b) / b
                        out.append(f"{p:+.1f}%" + (" ✓" if p * better > 0 and abs(p) >= 5 else ""))
                    print(f"| {label} | " + " | ".join(out) + " |")
            print()
    bad = sum(1 for r in runs if r["rc"] != 0)
    empty = sum(1 for v in data.values() for m in v if not m)
    print(f"Runs with a non-zero exit: {bad}; runs without usable timestamps: {empty}.")


if __name__ == "__main__":
    main()

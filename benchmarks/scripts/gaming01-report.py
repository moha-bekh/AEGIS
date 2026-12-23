#!/usr/bin/env python3
"""GAMING-01 report: frame pacing per scenario and configuration.

    benchmarks/scripts/gaming01-report.py RESULTS_DIR [> report.md]

Median [min..max] over rounds. Differences of medians against EEVDF.
"""
import json
import re
import statistics
import sys
from collections import defaultdict
from pathlib import Path


def load(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def metrics(base):
    m = {}
    j = load(base + ".game.json")
    if j:
        m["fps_avg"] = j["fps_avg"]
        m["fps_low1"] = j["fps_low1"]
        m["stutter_pct"] = 100.0 * j["stutters"] / max(j["frames"], 1)
        ft = j.get("frame_time") or {}
        for k in ("p50", "p99", "p999"):
            if ft.get(k + "_ns") is not None:
                m["ft_" + k] = ft[k + "_ns"] / 1e6
        ip = j.get("input_to_present") or {}
        for k in ("p50", "p99"):
            if ip.get(k + "_ns") is not None:
                m["in_" + k] = ip[k + "_ns"] / 1e6
        fj = j.get("forkjoin") or {}
        if fj.get("p99_ns") is not None:
            m["fj_p99"] = fj["p99_ns"] / 1e3
        a = j.get("audio") or {}
        if a.get("periods"):
            m["audio_miss"] = a["misses"]
    try:
        t = Path(base + ".stress.yaml").read_text()
        x = re.search(r"bogo-ops-per-second-real-time:\s*([\d.]+)", t)
        if x:
            m["hog_bogo"] = float(x.group(1))
    except OSError:
        pass
    try:
        t = Path(base + ".ffmpeg.log").read_text()
        sp = re.findall(r"speed=\s*([\d.]+)x", t)
        if sp:
            m["enc_speed"] = float(sp[-1])
    except OSError:
        pass
    return m


ROWS = [
    ("fps_avg", "average FPS", 1),
    ("fps_low1", "1% low FPS", 1),
    ("stutter_pct", "stutters (% of frames > 1.5 periods)", -1),
    ("ft_p50", "frame time p50 (ms)", -1),
    ("ft_p99", "frame time p99 (ms)", -1),
    ("ft_p999", "frame time p99.9 (ms)", -1),
    ("in_p50", "input to present p50 (ms)", -1),
    ("in_p99", "input to present p99 (ms)", -1),
    ("fj_p99", "job fork-join p99 (µs)", -1),
    ("audio_miss", "audio misses", -1),
    ("hog_bogo", "background hogs (bogo/s)", 1),
    ("enc_speed", "background encode speed (x real time)", 1),
]


def fmt(v):
    if v is None:
        return "–"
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
    camp = load(d / "campaign.json") or {}
    runs = [json.loads(l) for l in (d / "runs.jsonl").read_text().splitlines() if l.strip()]
    scheds = camp.get("schedulers") or sorted({r["sched"] for r in runs})
    scen = camp.get("scenarios") or sorted({r["scenario"] for r in runs})
    data = defaultdict(list)
    bad = 0
    for r in runs:
        if r["rc"] != 0:
            bad += 1
        data[(r["scenario"], r["sched"])].append(metrics(r["base"]))
    print(f"# GAMING-01 — frame pacing ({d.name})\n")
    print(f"Commit `{camp.get('commit', '?')[:8]}`, {camp.get('reps', '?')} rounds of {camp.get('duration_s', '?')} s, "
          f"{camp.get('fps', '?')} FPS cap, switch-all={camp.get('switch_all', False)}. Median [min..max].\n")
    for sc in scen:
        print(f"## {sc}\n")
        print("| measure | " + " | ".join(scheds) + " |")
        print("|---" * (len(scheds) + 1) + "|")
        meds = {}
        for key, label, _ in ROWS:
            cells, any_v = [], False
            for s in scheds:
                vals = [m[key] for m in data.get((sc, s), []) if m.get(key) is not None]
                if vals:
                    any_v = True
                    med = statistics.median(vals)
                    meds[(key, s)] = med
                    cells.append(fmt(med) if len(vals) == 1 else f"{fmt(med)} [{fmt(min(vals))}..{fmt(max(vals))}]")
                else:
                    cells.append("–")
            if any_v:
                print(f"| {label} | " + " | ".join(cells) + " |")
        if "eevdf" in scheds and len(scheds) > 1:
            others = [s for s in scheds if s != "eevdf"]
            print("\n| Δ vs EEVDF | " + " | ".join(others) + " |")
            print("|---" * (len(others) + 1) + "|")
            for key, label, better in ROWS:
                b = meds.get((key, "eevdf"))
                if not b:
                    continue
                out = []
                for o in others:
                    a = meds.get((key, o))
                    if a is None:
                        out.append("–")
                        continue
                    pct = 100.0 * (a - b) / b
                    out.append(f"{pct:+.1f}%" + (" ✓" if pct * better > 0 and abs(pct) >= 5 else ""))
                print(f"| {label} | " + " | ".join(out) + " |")
        print()
    print(f"Runs with a non-zero exit: {bad}.")


if __name__ == "__main__":
    main()

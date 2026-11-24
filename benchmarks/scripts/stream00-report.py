#!/usr/bin/env python3
"""STREAM-00 report: game frame times and live-encoder lag per scenario and configuration.

    benchmarks/scripts/stream00-report.py RESULTS_DIR [> report.md]

Median [min..max] over rounds; change of the median against EEVDF.
Game (after the warm-up): average FPS, 1%-low FPS, stutters (frames > 1.5 periods of the 144 cap),
frame time p99 (same definitions as GAMING-03).
Encoder (ffmpeg -progress every 0.5 s of wall time): lag = wall time since the first block minus
the output time encoded, so a keeping-up encoder stays flat; "lag growth" is the lag at the end
minus the lag after the warm-up (s), "late frames" that growth in frames at 60 fps as a share of
the frames due (what OBS reports as skipped for encoding lag), "lag max" the worst lag growth
over the run, and "speed" ffmpeg's own final speed (needs >= 1.00x).
"""
import importlib.util
import json
import statistics
import sys
from collections import defaultdict
from pathlib import Path

_spec = importlib.util.spec_from_file_location("g03", Path(__file__).with_name("gaming03-report.py"))
g03 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(g03)
PERIOD = 0.5
FPS = 60


def enc_metrics(base, warm_s):
    try:
        txt = Path(base + ".enc.progress").read_text()
    except OSError:
        return {}
    blocks, cur = [], {}
    for line in txt.splitlines():
        k, _, v = line.partition("=")
        cur[k.strip()] = v.strip()
        if k == "progress":
            blocks.append(cur)
            cur = {}
    pts = []
    for i, b in enumerate(blocks):
        try:
            pts.append((i * PERIOD, int(b.get("out_time_us", "0")) / 1e6, int(b.get("frame", "0")), b.get("speed", "")))
        except ValueError:
            continue
    w = int(warm_s / PERIOD)
    if len(pts) <= w + 4:
        return {}
    lag = [wall - out for wall, out, _, _ in pts]
    base_lag = lag[w]
    growth = [x - base_lag for x in lag[w:]]
    due = (pts[-1][0] - pts[w][0]) * FPS
    late = max(0.0, growth[-1]) * FPS
    sp = pts[-1][3].rstrip("x")
    m = {"lag_growth_s": growth[-1], "lag_max_s": max(growth), "late_pct": 100.0 * late / due if due else 0.0}
    try:
        m["speed"] = float(sp)
    except ValueError:
        pass
    return m


ROWS = [("fps_avg", "game: average FPS", 1), ("fps_low1", "game: 1%-low FPS", 1),
        ("stutter_pct", "game: stutters (% of frames)", -1), ("f_p99", "game: frame time p99 (ms)", -1),
        ("late_pct", "encoder: late frames (% of due)", -1), ("lag_growth_s", "encoder: lag growth at end (s)", -1),
        ("lag_max_s", "encoder: worst lag growth (s)", -1), ("speed", "encoder: speed (x)", 1),
        ("hog_bogo", "hogs: bogo ops/s", 1)]


def fmt(v):
    if v is None:
        return "–"
    a = abs(v)
    return f"{v:,.0f}" if a >= 1000 else f"{v:.1f}" if a >= 10 else f"{v:.2f}" if a >= 0.1 else f"{v:.3f}"


def main():
    out = Path(sys.argv[1])
    camp = json.loads((out / "campaign.json").read_text())
    warm = camp.get("visual_warmup_s", 15)
    data = defaultdict(lambda: defaultdict(list))   # (scenario, metric) -> sched -> values
    for line in (out / "runs.jsonl").read_text().splitlines():
        r = json.loads(line)
        m = {}
        m.update(g03.visual_metrics(r["base"], warm))
        m.update(enc_metrics(r["base"], warm))
        m.update(g03.bg_metrics(r["base"]))
        for k, v in m.items():
            data[(r["scenario"], k)][r["sched"]].append(v)
    scheds = camp["schedulers"]
    print(f"# STREAM-00 — {out.name}\n")
    print(f"Commit `{camp['commit'][:10]}`, {camp['reps']} rounds, game {camp['visual_s']} s "
          f"(warm-up {warm} s), encoder {camp['encoder']}, switch-all {camp['switch_all']}. "
          "Median [min..max]; Δ = change of the median against eevdf.\n")
    for sc in camp["scenarios"]:
        print(f"\n## {sc}\n\n| metric | " + " | ".join(scheds) + " |\n|---|" + "---|" * len(scheds))
        for key, label, _ in ROWS:
            row = data.get((sc, key))
            if not row:
                continue
            ref = statistics.median(row["eevdf"]) if row.get("eevdf") else None
            cells = []
            for s in scheds:
                v = row.get(s)
                if not v:
                    cells.append("–")
                    continue
                med = statistics.median(v)
                c = f"{fmt(med)} [{fmt(min(v))}..{fmt(max(v))}]"
                if ref and s != "eevdf" and abs(ref) > 1e-9:
                    c += f" ({100 * (med - ref) / abs(ref):+.0f} %)"
                cells.append(c)
            print(f"| {label} | " + " | ".join(cells) + " |")
    ej = out / "ejections.txt"
    if ej.exists() and ej.read_text().strip():
        print("\n## sched_ext exits\n\n```\n" + ej.read_text() + "```")


if __name__ == "__main__":
    main()

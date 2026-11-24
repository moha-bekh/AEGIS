#!/usr/bin/env python3
"""MANUAL-01 report: per scenario and configuration (blind labels revealed), median over
repetitions of the probe latency, the game's frame times (MangoHud logs sliced by step time),
the background work and the operator's ratings."""
import csv
import datetime as dt
import json
import pathlib
import re
import statistics as st
import sys

d = pathlib.Path(sys.argv[1])
camp = json.loads((d / "campaign.json").read_text())
steps = [json.loads(l) for l in (d / "steps.jsonl").read_text().splitlines() if l.strip()]
cfg = dict(l.split() for l in (d / "sealed-mapping.txt").read_text().splitlines() if l.strip())


def mangohud_frames():
    """(absolute time s, frame time ms) for every frame in the MangoHud logs of the campaign."""
    out = []
    folder = pathlib.Path(camp.get("mangohud_folder", ""))
    if not folder.is_dir():
        return out
    t_lo = min(s["t0"] for s in steps) - 3600
    for f in folder.glob("*.csv"):
        m = re.search(r"(\d{4}-\d{2}-\d{2})_(\d{2}-\d{2}-\d{2})", f.name)
        if not m or f.name.endswith("_summary.csv"):
            continue
        start = dt.datetime.strptime(m.group(1) + " " + m.group(2), "%Y-%m-%d %H-%M-%S").timestamp()
        if start < t_lo:
            continue
        rows = f.read_text(errors="replace").splitlines()
        try:
            h = next(i for i, l in enumerate(rows) if l.startswith("fps,frametime"))
        except StopIteration:
            continue
        for r in csv.DictReader(rows[h:]):
            try:
                out.append((start + float(r["elapsed"]) / 1e9, float(r["frametime"])))
            except (KeyError, ValueError):
                pass
    return out


FR = mangohud_frames()


def frame_stats(t0, t1):
    ft = sorted(x for t, x in FR if t0 <= t <= t1 and x > 0)
    if len(ft) < 100:
        return None
    n = len(ft)
    low = ft[int(n * 0.99):]  # slowest 1% of frames
    per = st.median(ft)
    return {"fps": 1000 * n / sum(ft), "low1": 1000 / st.mean(low), "p99": ft[int(n * 0.99) - 1],
            "stutter": 100 * sum(1 for x in ft if x > 1.5 * per) / n}


rows = {}
for s in steps:
    key = (s["scenario"], s["label"])
    r = rows.setdefault(key, {"p99": [], "p999": [], "fps": [], "low1": [], "fp99": [], "stut": [], "rate": [],
                              "work": [], "hogs": [], "ttft": [], "tpot": [], "notes": []})
    tag = f"{s['scenario']}-r{s['rep']}-{s['label']}"
    p = d / "raw" / f"{tag}.probe.json"
    if p.exists():
        lat = json.loads(p.read_text())["latency"]
        r["p99"].append(lat["p99_ns"] / 1000)
        r["p999"].append(lat["p999_ns"] / 1000)
    fs = frame_stats(s["t0"], s["t1"])
    if fs:
        r["fps"].append(fs["fps"]); r["low1"].append(fs["low1"]); r["fp99"].append(fs["p99"]); r["stut"].append(fs["stutter"])
    if s.get("rating") is not None:
        r["rate"].append(s["rating"])
    if s.get("kbuild_objects") is not None:
        r["work"].append(s["kbuild_objects"] / (s["t1"] - s["t0"]))
    h = d / "raw" / f"{tag}.hogs.log"
    m = h.exists() and re.search(r"metrc:.*\] cpu\s+\d+\s+[\d.]+\s+[\d.]+\s+[\d.]+\s+([\d.]+)", h.read_text())
    if m:
        r["hogs"].append(float(m.group(1)))
    v = d / "raw" / f"{tag}.vllm.json"
    if v.exists():
        vj = json.loads(v.read_text())
        r["ttft"].append(vj.get("median_ttft_ms")); r["tpot"].append(vj.get("median_tpot_ms"))
    if s.get("comment"):
        r["notes"].append(f"r{s['rep']}: {s['comment']}")


def med(v, f="{:.3g}"):
    v = [x for x in v if x is not None]
    return f.format(st.median(v)) if v else "—"


print(f"# MANUAL-01 — `{d.name}`\n")
print(f"Commit `{camp['commit'][:8]}`, kernel {camp['kernel']}, {camp['gpu']}, mode "
      f"{'switch-all' if camp['switch_all'] else 'partial'}, {camp['reps']} repetitions of {camp['step_s']} s, "
      f"blind labels revealed: " + ", ".join(f"{k} = {v}" for k, v in sorted(cfg.items())) + ".\n")
print("Median over repetitions. Probe: wakeup latency of a 1 ms periodic thread (µs). Frames: MangoHud "
      "log of the game sliced by step time (— = no log). Rating: operator, 1–5.\n")
for scen in camp["scenarios"]:
    labels = sorted(l for (s, l) in rows if s == scen)
    if not labels:
        continue
    print(f"## {scen}\n")
    print("| measure | " + " | ".join(f"{l} ({cfg.get(l, '?')})" for l in labels) + " |")
    print("|---|" + "---|" * len(labels))
    for name, k, f in [("rating (1–5)", "rate", "{:.1f}"), ("probe p99 (µs)", "p99", "{:.3g}"),
                       ("probe p99.9 (µs)", "p999", "{:.3g}"), ("game average FPS", "fps", "{:.3g}"),
                       ("game 1% low FPS", "low1", "{:.3g}"), ("frame time p99 (ms)", "fp99", "{:.3g}"),
                       ("stutters (% > 1.5× median)", "stut", "{:.2g}"), ("kernel build objects/s", "work", "{:.3g}"),
                       ("hogs bogo ops/s", "hogs", "{:.3g}"), ("AI TTFT p50 (ms)", "ttft", "{:.3g}"),
                       ("AI TPOT p50 (ms)", "tpot", "{:.3g}")]:
        cells = [med(rows[(scen, l)][k], f) for l in labels]
        if any(c != "—" for c in cells):
            print(f"| {name} | " + " | ".join(cells) + " |")
    notes = [(l, n) for l in labels for n in rows[(scen, l)]["notes"]]
    if notes:
        print("\nComments: " + "; ".join(f"{l} ({cfg.get(l, '?')}) {n}" for l, n in notes))
    print()
off = [s for s in steps if cfg.get(s["label"], "eevdf") != "eevdf" and s["sched_ext"] != "enabled"]
print(f"Steps whose scheduler was no longer enabled at the end: {len(off)}.")

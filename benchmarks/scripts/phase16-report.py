#!/usr/bin/env python3
"""Phase 16 report (benchmarks/scripts/phase16.sh) -> report.md.

Usage: phase16-report.py RESULTS_DIR
Values: median [min..max] over rounds. Verdicts vs EEVDF and vs P10 with the Phase 06 noise rule:
band = max(10 %, spread(ref), spread(candidate)), spread = (max - min) / median. Miss counts use an
absolute floor of 5 misses (a 1 -> 3 change is noise).
"""
import json
import statistics
import sys
from pathlib import Path

NAMES = {"eevdf": "EEVDF", "p10": "P10", "p16m": "P10 + media roles", "p16": "P10 + media roles + background"}


def load(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def media(base):
    js = load(f"{base}.media.json")
    if not js:
        return {}
    out = {}
    a, r = js["roles"].get("audio"), js["roles"].get("render")
    if a:
        out.update(audio_miss=a["misses"], audio_miss_pm=1000 * a["miss_rate"],
                   audio_wake_p99=(a["wake_latency"] or {}).get("p99_ns", 0) / 1e3,
                   audio_wake_max=(a["wake_latency"] or {}).get("max_ns", 0) / 1e3)
    if r:
        fi = r["frame_interval"] or {}
        out.update(render_miss=r["misses"], render_drop=r["dropped"],
                   frame_p50=fi.get("p50_ns", 0) / 1e3, frame_p99=fi.get("p99_ns", 0) / 1e3,
                   frame_max=fi.get("max_ns", 0) / 1e3,
                   render_wake_p99=(r["wake_latency"] or {}).get("p99_ns", 0) / 1e3)
    return out


# (scenario, key, label, unit, lower_is_better)
ROWS = []
for sc, what in (("M0", "alone"), ("M1", "+ build -j48"), ("M2", "+ 48 hogs")):
    ROWS += [
        (sc, "audio_miss", f"{sc} audio {what}: xruns (of ~7 500)", "", True),
        (sc, "audio_wake_p99", f"{sc} audio: wakeup p99", "µs", True),
        (sc, "audio_wake_max", f"{sc} audio: wakeup max", "µs", True),
        (sc, "render_miss", f"{sc} render: late frames (of ~1 200)", "", True),
        (sc, "frame_p99", f"{sc} render: frame interval p99", "µs", True),
        (sc, "frame_max", f"{sc} render: frame interval max", "µs", True),
    ]
    if sc == "M1":
        ROWS.append((sc, "kbuild_s", "M1 build: duration", "s", True))
    if sc == "M2":
        ROWS.append((sc, "hogs_bogo_s", "M2 hog throughput", "bogo/s", False))
    ROWS.append((sc, "energy_j", f"{sc} package energy", "J", True))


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


def verdict(ref, cand, lower, key):
    if not ref or not cand:
        return "n/a"
    mr, mc = statistics.median(ref), statistics.median(cand)
    if key.endswith("_miss"):
        if abs(mc - mr) <= max(5, 0.1 * max(mr, mc)):
            return f"{mr:.0f} → {mc:.0f} ≈"
        return f"{mr:.0f} → {mc:.0f} " + ("**better**" if (mc < mr) == lower else "worse")
    if mr == 0:
        return "n/a" if mc == 0 else ("worse" if lower else "better")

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
    data, failures = {}, []
    for line in (out / "runs.jsonl").read_text().splitlines():
        r = json.loads(line)
        m = dict(r.get("apps", {}))
        if m.get("rc", 0):
            failures.append(f"{r['sched']} r{r['rep']} {r['scenario']} rc={m['rc']}")
        m.update(media(r["base"]))
        for k, v in m.items():
            if isinstance(v, (int, float)) and k != "rc":
                data.setdefault((r["sched"], r["scenario"], k), []).append(float(v))
    L = [f"# Phase 16 — application roles: `{out.name}`", "",
         f"Commit `{camp.get('commit', '?')[:7]}`, {camp.get('reps')} rounds, order rotated; median [min..max]. "
         "Audio: 2 threads, period 5.333 ms, 1 ms of work, deadline = 1 period. Render: 60 Hz, 6 ms "
         "of work on average. Energy: package RAPL counter (whole machine).", ""]
    ej = out / "ejections.txt"
    L += [f"**Ejections**: {ej.read_text().strip() if ej.exists() else 'none'}", ""]
    if failures:
        L += ["**Failed runs**: " + ", ".join(failures), ""]
    L += ["| metric | " + " | ".join(NAMES.get(s, s) for s in scheds) + " |",
          "|---|" + "---|" * len(scheds)]
    for sc, k, lab, unit, _ in ROWS:
        L.append(f"| {lab}{' (' + unit + ')' if unit else ''} | " +
                 " | ".join(cell(data.get((s, sc, k))) for s in scheds) + " |")
    for ref in ("eevdf", "p10"):
        if ref not in scheds:
            continue
        others = [s for s in scheds if s != ref]
        L += ["", f"## Verdicts against {NAMES[ref]}", "",
              "| metric | " + " | ".join(NAMES.get(s, s) for s in others) + " |",
              "|---|" + "---|" * len(others)]
        for sc, k, lab, _, lower in ROWS:
            L.append(f"| {lab} | " + " | ".join(
                verdict(data.get((ref, sc, k)), data.get((s, sc, k)), lower, k) for s in others) + " |")
    (out / "report.md").write_text("\n".join(L) + "\n")
    print("\n".join(L))


if __name__ == "__main__":
    main()

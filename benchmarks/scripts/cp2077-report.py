#!/usr/bin/env python3
"""Report of a cp2077-bench.sh campaign (Cyberpunk 2077 built-in benchmark, one run per scheduler).

Per load and scheduler, median over rounds with [min..max]: average FPS (the game's summary.json),
1% low FPS (1000 / p99 frame time from frames.csv), frame time p99, wakeup probe p99 (median of
the 20 s probe windows of the step), background hog throughput (stress-ng bogo ops/s, real time),
and for Aegis the number of threads given the fg role (roles.json). Delta vs EEVDF of the same load.

    python3 benchmarks/scripts/cp2077-report.py benchmarks/results/<UTC>-cp2077
"""
import json
import pathlib
import statistics as st
import sys


def pct(v, q):
    v = sorted(v)
    return v[min(len(v) - 1, max(0, round(q / 100 * (len(v) - 1))))] if v else None


def frames(p):
    out = []
    for line in p.read_text().splitlines()[1:]:
        try:
            out.append(float(line.split(",")[1]))
        except (IndexError, ValueError):
            pass
    return out


def run_metrics(raw, tag, sched):
    m = {}
    b = raw / f"{tag}.bench"
    if (b / "summary.json").exists():
        d = json.loads((b / "summary.json").read_text())["Data"]
        m["avg FPS"] = d["averageFps"]
        ft = frames(b / "frames.csv")
        if ft:
            p99 = pct(ft, 99)
            m["1% low FPS"] = 1000 / p99
            m["frame p99 ms"] = p99
        m["_preset"] = d.get("presetName")
    pj = raw / f"{tag}.probe.jsonl"
    if pj.exists():
        w = [json.loads(x)["probe"]["latency"] for x in pj.read_text().splitlines() if x.strip()]
        if w:
            m["probe p99 µs"] = st.median(x["p99_ns"] for x in w) / 1e3
            m["probe p99.9 µs"] = st.median(x["p999_ns"] for x in w) / 1e3
    hl = raw / f"{tag}.hogs.log"
    if hl.exists():
        for line in hl.read_text().splitlines():
            t = line.split()
            if len(t) >= 9 and t[3] == "cpu" and t[4].isdigit():
                m["hogs ops/s"] = float(t[8])
    rj = raw / f"{tag}.roles.json"
    # role configurations only: before a0e5a020+1 the script also copied a stale file for the others
    if rj.exists() and sched in ("aegis-gfx", "aegis-gpu"):
        try:
            r = json.loads(rj.read_text())
            fg = r.get("fg") if isinstance(r, dict) else None
            if isinstance(fg, list):
                m["fg threads"] = len(fg)
        except json.JSONDecodeError:
            pass
    return m


def main():
    d = pathlib.Path(sys.argv[1])
    camp = json.loads((d / "campaign.json").read_text())
    runs = [json.loads(x) for x in (d / "runs.jsonl").read_text().splitlines() if x.strip()]
    agg = {}
    presets = set()
    for r in runs:
        m = run_metrics(d / "raw", r["tag"], r["sched"])
        if m.get("_preset"):
            presets.add(m.pop("_preset"))
        for k, v in m.items():
            agg.setdefault((r["load"], r["sched"]), {}).setdefault(k, []).append(v)
    cols = ["avg FPS", "1% low FPS", "frame p99 ms", "probe p99 µs", "probe p99.9 µs", "hogs ops/s", "fg threads"]
    higher = {"avg FPS", "1% low FPS", "hogs ops/s"}
    print(f"# Cyberpunk 2077 built-in benchmark — {d.name}\n")
    print(f"- commit {camp['commit'][:8]}, kernel {camp['kernel']}, GPU {camp['gpu']}, "
          f"{'switch-all' if camp['switch_all'] else 'partial'} mode, {camp['rounds']} rounds, "
          f"preset {', '.join(sorted(presets)) or '?'}")
    print("- median over rounds [min..max]; delta vs EEVDF of the same load, on the median\n")
    for load in camp["loads"]:
        rows = [s for s in camp["scheds"] if (load, s) in agg]
        if not rows:
            continue
        used = [c for c in cols if any(c in agg[(load, s)] for s in rows)]
        print(f"## Load: {load}\n")
        print("| config | n | " + " | ".join(used) + " |")
        print("|---|---|" + "---|" * len(used))
        ref = agg.get((load, "eevdf"), {})
        for s in rows:
            a = agg[(load, s)]
            n = len(a.get("avg FPS", []))
            cells = []
            for c in used:
                v = a.get(c)
                if not v:
                    cells.append("–")
                    continue
                med = st.median(v)
                txt = f"{med:,.1f}" if med < 10000 else f"{med:,.0f}"
                if len(v) > 1:
                    txt += f" [{min(v):,.1f}..{max(v):,.1f}]" if med < 10000 else f" [{min(v):,.0f}..{max(v):,.0f}]"
                if s != "eevdf" and ref.get(c) and c != "fg threads":
                    r0 = st.median(ref[c])
                    if r0:
                        txt += f" ({(med / r0 - 1) * 100:+.0f}%)"
                cells.append(txt)
            print(f"| {s} | {n} | " + " | ".join(cells) + " |")
        print()
    print("Higher is better for " + ", ".join(sorted(higher)) + "; lower for frame time and probe latency.")


if __name__ == "__main__":
    main()

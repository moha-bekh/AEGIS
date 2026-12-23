#!/usr/bin/env python3
"""Summarize a vm/run-lat-timer.sh run (vm/results/<UTC>-lat-timer-*/) as Markdown.

For each target and configuration, every metric is reported as median [min..max] over the
repetitions (files raw/<config>-r<k>-*). Also prints the lat-timer counters and the invariant
verdicts from the loader's final stats.json.
"""
import glob
import json
import os
import re
import statistics
import sys


def jload(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def probe_p(path, q):
    p = jload(path)
    return p["latency"][q] / 1e3 if p and "latency" in p else None


def synth_p(path, q):
    s = jload(path)
    if not s:
        return None
    w = [t["wake_latency"][q] for t in s.get("threads", [])
         if t.get("role") == "worker" and t.get("wake_latency")]
    return statistics.median(w) / 1e3 if w else None


def hog_rate(base):
    y = base + ".stress.yaml"
    if os.path.exists(y):
        m = re.findall(r"bogo-ops-per-second-real-time:\s*([\d.]+)", open(y).read())
        return sum(map(float, m)) if m else None
    s = jload(base + ".hog.json")
    return s["totals"]["work_units_per_s"] if s else None


def agg(vals):
    v = [x for x in vals if x is not None]
    if not v:
        return "-"
    f = (lambda x: f"{x:.0f}") if max(v) >= 10 else (lambda x: f"{x:.1f}")
    return f"{f(statistics.median(v))} [{f(min(v))}..{f(max(v))}] (n={len(v)})"


def main(d):
    out = []
    P = out.append
    camp = open(os.path.join(d, "campaign.env")).read().strip()
    P(f"# lat-timer VM A/B — {os.path.basename(d)}\n\n```\n{camp}\n```\n")
    for tdir in sorted(glob.glob(os.path.join(d, "collect", "*", "out"))):
        t = os.path.basename(os.path.dirname(tdir))
        facts = open(os.path.join(tdir, "facts.env")).read()
        hz = re.search(r"hz_tick=(\S+)", facts)
        nproc = re.search(r"nproc=(\S+)", facts)
        P(f"\n## {t} (HZ={hz.group(1) if hz else '?'}, {nproc.group(1) if nproc else '?'} vCPU)\n")
        raw = os.path.join(tdir, "raw")
        cfgs = []
        for f in sorted(glob.glob(os.path.join(raw, "*-r*-S2.synth.json"))):
            c = re.sub(r"-r\d+-S2\.synth\.json$", "", os.path.basename(f))
            if c not in cfgs:
                cfgs.append(c)
        order = {"eevdf": 0, "p08v": 1}
        cfgs.sort(key=lambda c: (order.get(c, 2), c))
        reps = lambda c, suf: sorted(glob.glob(os.path.join(raw, f"{c}-r*-{suf}")))
        N = int(nproc.group(1)) if nproc else 0
        P("| config | S2 p99 µs | S2 p50 µs | S2 hogs rate | S1 p99 µs 0 hog | S1 p99 µs N | S1 p99 µs 2N |")
        P("|---|---|---|---|---|---|---|")
        for c in cfgs:
            s2 = reps(c, "S2.synth.json")
            row = [c, agg(synth_p(f, "p99_ns") for f in s2), agg(synth_p(f, "p50_ns") for f in s2),
                   agg(hog_rate(f[:-len(".synth.json")]) for f in s2)]
            for load in (0, N, 2 * N):
                row.append(agg(probe_p(f, "p99_ns") for f in reps(c, f"S1-load{load}.probe.json")))
            P("| " + " | ".join(row) + " |")
        P("\nCounters (median over repetitions) and invariants:\n")
        P("| config | lat_timer_arm | fire | kick | err | tick_bound | preempt_wake | enq_lat | invariants failed |")
        P("|---|---|---|---|---|---|---|---|---|")
        for c in cfgs:
            if c == "eevdf":
                continue
            st = [jload(f) for f in sorted(glob.glob(os.path.join(raw, f"{c}-r*.aegis-stats.json")))]
            st = [s for s in st if s]
            g = lambda k: agg((s.get("totals") or {}).get(k) for s in st)
            bad = sorted({i["name"] for s in st for i in (s.get("invariants") or []) if not i.get("holds")})
            P(f"| {c} | {g('lat_timer_arm')} | {g('lat_timer_fire')} | {g('lat_timer_kick')} | "
              f"{g('lat_timer_err')} | {g('tick_bound')} | {g('preempt_wake')} | {g('enq_lat')} | "
              f"{', '.join(bad) or 'none'} |")
        status = os.path.join(tdir, "status.tsv")
        if os.path.exists(status):
            fails = [l for l in open(status) if "fail" in l or "alive=no" in l]
            if fails:
                P("\nFailures: " + "; ".join(l.strip() for l in fails))
    print("\n".join(out))


if __name__ == "__main__":
    main(sys.argv[1])

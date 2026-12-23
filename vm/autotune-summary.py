#!/usr/bin/env python3
"""Summarize a vm/run-autotune.sh run (vm/results/<UTC>-autotune-*/) as Markdown.

For each target, configuration and phase (S2, PP, RPC, OV), every metric is median [min..max]
over the repetitions (files raw/<config>-r<k>-<phase>.*). Then the controller behaviour
(changes / reverts per run, configuration at the end of each phase) from raw/*.autotune.jsonl
and the phase boundaries in out/phases.tsv, and the invariants / exit of each loader.
"""
import glob
import json
import os
import re
import statistics
import sys
from collections import defaultdict

PHASES = ["S2", "PP", "RPC", "OV"]


def jload(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def metrics(base, ph):
    m = {}
    p = jload(base + ".probe.json")
    if p and "latency" in p:
        m["probe p50 µs"] = p["latency"]["p50_ns"] / 1e3
        m["probe p99 µs"] = p["latency"]["p99_ns"] / 1e3
        m["probe p99.9 µs"] = p["latency"]["p999_ns"] / 1e3
    s = jload(base + ".synth.json")
    if s and ph == "S2":
        w = [t["wake_latency"] for t in s.get("threads", []) if t.get("role") == "worker" and t.get("wake_latency")]
        if w:
            m["inter p50 µs"] = statistics.median(x["p50_ns"] for x in w) / 1e3
            m["inter p99 µs"] = statistics.median(x["p99_ns"] for x in w) / 1e3
    if s and ph == "PP":
        m["pingpong round trips/s"] = s["totals"]["roundtrips"] / max(1e-9, (s["end_ns"] - s["start_ns"]) / 1e9)
    r = jload(base + ".rpc.json")
    if r and "latency" in r:
        m["rpc req/s"] = r["totals"]["requests_per_s"]
        m["rpc p99 µs"] = r["latency"]["p99_ns"] / 1e3
        m["rpc p99.9 µs"] = r["latency"]["p999_ns"] / 1e3
    y = base + ".stress.yaml"
    if os.path.exists(y):
        v = re.findall(r"bogo-ops-per-second-real-time:\s*([\d.]+)", open(y).read())
        if v:
            m["hogs bogo/s"] = sum(map(float, v))
    h = jload(base + ".hog.json")
    if h:
        m["hogs work/s"] = h["totals"]["work_units_per_s"]
    return m


def agg(vals):
    v = [x for x in vals if x is not None]
    if not v:
        return "-"
    f = (lambda x: f"{x:.0f}") if max(v) >= 10 else (lambda x: f"{x:.2f}")
    return f"{f(statistics.median(v))} [{f(min(v))}..{f(max(v))}]"


def tun(t):
    return f"lt{t['lat_timer_ns'] // 1000}/ch{t['clamp_head_pm']}/lb{t['lat_burst']}" if t else "-"


def main(d):
    out = []
    P = out.append
    camp = open(os.path.join(d, "campaign.env")).read().strip()
    P(f"# Phase 14 autotune VM — {os.path.basename(d)}\n\n```\n{camp}\n```\n")
    for tdir in sorted(glob.glob(os.path.join(d, "collect", "*", "out"))):
        target = os.path.basename(os.path.dirname(tdir))
        facts = open(os.path.join(tdir, "facts.env")).read().strip() if os.path.exists(os.path.join(tdir, "facts.env")) else ""
        P(f"## {target}\n\n```\n{facts}\n```\n")
        st = os.path.join(tdir, "status.tsv")
        if os.path.exists(st):
            P("status: " + "; ".join(l.replace("\t", " ") for l in open(st).read().splitlines()) + "\n")
        raw = os.path.join(tdir, "raw")
        confs = []
        for f in sorted(glob.glob(os.path.join(raw, "*-r*-S2.probe.json"))):
            c = re.sub(r"-r\d+-S2\.probe\.json$", "", os.path.basename(f))
            if c not in confs:
                confs.append(c)
        order = ["eevdf", "p10", "p10t1000", "p10c0", "p14obs", "p14hill", "p14bandit", "p14ctx"]
        confs.sort(key=lambda c: order.index(c) if c in order else 99)
        for ph in PHASES:
            vals = defaultdict(lambda: defaultdict(list))
            for c in confs:
                for base in sorted(glob.glob(os.path.join(raw, f"{c}-r*-{ph}.probe.json"))):
                    for k, v in metrics(base[: -len(".probe.json")], ph).items():
                        vals[k][c].append(v)
            if not vals:
                continue
            P(f"### {target} — {ph}\n")
            P("| metric | " + " | ".join(confs) + " |")
            P("|---" * (len(confs) + 1) + "|")
            for k in vals:
                P(f"| {k} | " + " | ".join(agg(vals[k].get(c, [])) for c in confs) + " |")
            P("")
        # controller behaviour
        phases = defaultdict(dict)
        pt = os.path.join(tdir, "phases.tsv")
        if os.path.exists(pt):
            for l in open(pt).read().splitlines():
                tag, ph, t0, t1 = l.split("\t")
                phases[tag][ph] = (float(t0), float(t1))
        logs = sorted(glob.glob(os.path.join(raw, "*.autotune.jsonl")))
        if logs:
            P(f"### {target} — controller\n")
            P("| run | phase | changes | reverts | config at end of phase | mean window objective |")
            P("|---|---|---|---|---|---|")
            for lg in logs:
                tag = os.path.basename(lg)[: -len(".autotune.jsonl")]
                lines = [json.loads(x) for x in open(lg).read().splitlines() if x.strip()]
                start = next((x["start"] for x in lines if x.get("type") == "header"), None)
                evs = [x for x in lines if x.get("type") == "event"]
                for ph in PHASES:
                    if ph not in phases.get(tag, {}):
                        continue
                    t0, t1 = phases[tag][ph]
                    inph = [e for e in evs if t0 <= e["unix"] <= t1]
                    chg = sum(1 for e in inph if e["event"]["old"] != e["event"]["new"])
                    rev = sum(1 for e in inph if e["event"]["kind"] in ("revert", "freeze"))
                    last = [e for e in evs if e["unix"] <= t1]
                    cfg = last[-1]["event"]["new"] if last else start
                    objs = [e["event"]["objective"] for e in inph if e["event"]["kind"] in ("window", "accept", "revert", "pull")]
                    P(f"| {tag} | {ph} | {chg} | {rev} | {tun(cfg)} | {statistics.mean(objs):.4f} |" if objs
                      else f"| {tag} | {ph} | {chg} | {rev} | {tun(cfg)} | - |")
            P("")
        # BPF cost per call (only with --bpf-stats)
        cost = defaultdict(list)
        for ps in sorted(glob.glob(os.path.join(raw, "*.prog_stats.json"))):
            c = re.sub(r"-r\d+\.prog_stats\.json$", "", os.path.basename(ps))
            for name, it in (jload(ps) or {}).items():
                if it.get("run_cnt", 0) > 1000:
                    cost[(name, c)].append(it["run_time_ns"] / it["run_cnt"])
        if cost:
            cs = sorted({c for _, c in cost})
            P(f"### {target} — BPF ns per call (bpf_stats)\n")
            P("| program | " + " | ".join(cs) + " |")
            P("|---" * (len(cs) + 1) + "|")
            for name in sorted({n for n, _ in cost}):
                P(f"| {name} | " + " | ".join(agg(cost.get((name, c), [])) for c in cs) + " |")
            P("")
        # loader exits and invariants
        bad = []
        for sj in sorted(glob.glob(os.path.join(raw, "*.aegis-stats.json"))):
            s = jload(sj) or {}
            ex = (s.get("exit") or {}).get("kind_name")
            inv = [i["name"] for i in s.get("invariants") or [] if not i["holds"] and i["exact"]]
            if not (ex or "").startswith("SCX_EXIT_UNREG") or inv:
                bad.append(f"{os.path.basename(sj)}: exit={ex} failed_exact={inv}")
        P("loader exits / exact invariants: " + ("all clean (SCX_EXIT_UNREG*, no exact invariant failed)" if not bad else "; ".join(bad)) + "\n")
    print("\n".join(out))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])

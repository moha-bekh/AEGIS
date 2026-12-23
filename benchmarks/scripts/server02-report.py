#!/usr/bin/env python3
"""SERVER-02 report: service metrics per scenario and configuration, and the H-B0 run-queue test.

    benchmarks/scripts/server02-report.py RESULTS_DIR [> report.md]

Median [min..max] over the measured rounds (the rq-wait round, if any, is reported apart).
Differences are against EEVDF, EEVDF + cgroups (eevdf-cg) and EEVDF + cgroups + SCHED_IDLE batch
(eevdf-idle), whichever were run.
H-B0 (docs/server-00.md §6): chain stages wait in a run queue; refuted for a scenario when the
run-queue wait per request is below 5% of the mean service latency (arrival at the first stage to
reply, without the client-side queue, which reaches the timeout when the service is overloaded)
for every scheduler.
"""
import json
import re
import statistics
import sys
from collections import defaultdict
from pathlib import Path


def load_json(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def stress_bogo(p):
    try:
        m = re.search(r"bogo-ops-per-second-real-time:\s*([\d.]+)", Path(p).read_text())
    except OSError:
        return None
    return float(m.group(1)) if m else None


def cg_usage(p):
    out = {}
    try:
        for line in Path(p).read_text().splitlines():
            d = json.loads(line)
            if d.get("usage_usec") is not None:
                out[d["tenant"]] = d["usage_usec"] / 1e6 / d["window_s"]  # CPUs used
    except (OSError, ValueError):
        pass
    return out


def us(ns):
    return None if ns is None else ns / 1000.0


def metrics(base, nproc):
    m = {}
    j = load_json(base + ".svc.json")
    if j:
        t, lat = j["totals"], j.get("latency") or {}
        m["rps"] = t["requests_per_s"]
        m["err_pct"] = 100.0 * t["error_rate"]
        if t.get("slo_ok") is not None:
            m["slo_pct"] = 100.0 * t["slo_ok"]
        for k in ("p50", "p95", "p99", "p999"):
            if lat.get(k + "_ns") is not None:
                m["e2e_" + k] = us(lat[k + "_ns"])
        m["e2e_mean"] = us(lat.get("mean_ns"))
        sl = j.get("service_latency") or {}
        m["svc_mean"] = us(sl.get("mean_ns"))
        q = j.get("client_queue") or {}
        if q.get("p99_ns") is not None:
            m["queue_p99"] = us(q["p99_ns"])
        for st in j.get("stages", []):
            n = st["name"]
            if st.get("hop_in"):
                m[f"hop_{n}_p99"] = us(st["hop_in"]["p99_ns"])
            lw = st.get("lock_wait")
            if lw and lw.get("p99_ns"):
                m[f"lock_{n}_p99"] = us(lw["p99_ns"])
                if j.get("bg"):  # lock-holder scenarios: the inversion is in the tail
                    m[f"lock_{n}_p999"] = us(lw.get("p999_ns"))
                    m[f"lock_{n}_max"] = us(lw.get("max_ns"))
        bg = j.get("bg")
        if bg and bg.get("hold_wall"):
            dur = (j.get("params") or {}).get("duration_ns") or 1
            m["bg_holds_s"] = bg["holds"] / (dur / 1e9)
            m["bg_hold_p99"] = us(bg["hold_wall"].get("p99_ns"))
            m["bg_hold_max"] = us(bg["hold_wall"].get("max_ns"))
        m["mismatches"] = t["mismatches"]
        m["_requests"] = t["requests"]
    b = stress_bogo(base + ".stress.yaml")
    if b is not None:
        m["hog_bogo"] = b
    cg = cg_usage(base + ".cg.jsonl")
    if "api" in cg:
        m["api_cpu_pct"] = 100.0 * cg["api"] / nproc
    if "batch" in cg:
        m["batch_cpu_pct"] = 100.0 * cg["batch"] / nproc
    return m


def rqwait(base):
    """{stage or 'cli': (sum_ns, count)} from the bpftrace output."""
    out = defaultdict(lambda: [0, 0])
    try:
        text = Path(base + ".rq.txt").read_text()
    except OSError:
        return {}
    for kind, comm, val in re.findall(r"^@rq_(sum|n)\[(svc-[^\]]+)\]:\s*(\d+)", text, re.M):
        parts = comm.split("-")
        stage = parts[1] if len(parts) >= 3 else comm
        out[stage][0 if kind == "sum" else 1] += int(val)
    return dict(out)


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


def cell(vals):
    vals = [v for v in vals if v is not None]
    if not vals:
        return "–", None
    med = statistics.median(vals)
    if len(vals) == 1:
        return fmt(med), med
    return f"{fmt(med)} [{fmt(min(vals))}..{fmt(max(vals))}]", med


ROWS = [
    ("rps", "requests/s", 1),
    ("e2e_p50", "end-to-end p50 (µs)", -1),
    ("e2e_p95", "end-to-end p95 (µs)", -1),
    ("e2e_p99", "end-to-end p99 (µs)", -1),
    ("e2e_p999", "end-to-end p99.9 (µs)", -1),
    ("slo_pct", "within 1 ms SLO (%)", 1),
    ("err_pct", "dropped (%)", -1),
    ("queue_p99", "client queue p99 (µs)", -1),
    ("api_cpu_pct", "API tenant CPU (% of machine)", 0),
    ("batch_cpu_pct", "batch tenant CPU (% of machine)", 0),
    ("hog_bogo", "batch throughput (bogo/s)", 1),
    ("bg_holds_s", "bg lock holds/s (L*)", 1),
    ("bg_hold_p99", "bg hold wall p99 (µs, L*)", -1),
    ("bg_hold_max", "bg hold wall max (µs, L*)", -1),
]


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    d = Path(sys.argv[1])
    camp = load_json(d / "campaign.json") or {}
    nproc = camp.get("nproc", 24)
    runs = [json.loads(l) for l in (d / "runs.jsonl").read_text().splitlines() if l.strip()]
    scheds = camp.get("schedulers") or sorted({r["sched"] for r in runs})
    scen = camp.get("scenarios") or sorted({r["scenario"] for r in runs})
    data = defaultdict(list)  # (scenario, sched) -> [metrics]
    rq = {}
    bad = 0
    for r in runs:
        m = metrics(r["base"], nproc)
        if r["rc"] != 0 or m.get("mismatches", 0):
            bad += 1
        if Path(r["base"]).name.startswith("rq-"):
            rq[(r["scenario"], r["sched"])] = (rqwait(r["base"]), m)
        else:
            data[(r["scenario"], r["sched"])].append(m)

    print(f"# SERVER-02 — service benchmarks ({d.name})\n")
    print(
        f"Commit `{camp.get('commit', '?')}`, {camp.get('reps', '?')} rounds of "
        f"{camp.get('duration_s', '?')} s, capacity {camp.get('capacity_rps', '?')} req/s "
        f"(V3 chain `{camp.get('chain3', '?')}`, closed loop, EEVDF). Median [min..max].\n"
    )
    for sc in scen:
        keys = set()
        for s in scheds:
            for m in data.get((sc, s), []):
                keys |= set(m)
        rows = [r for r in ROWS if r[0] in keys]
        extra = sorted(k for k in keys if k.startswith(("hop_", "lock_")))
        qn = {"p99": "p99", "p999": "p99.9", "max": "max"}
        rows += [(k, ("hop into " if k.startswith("hop_") else "lock wait ") + k.split("_")[1] + f" {qn[k.split('_')[2]]} (µs)", -1)
                 for k in extra]
        if not rows:
            continue
        print(f"## {sc}\n")
        print("| measure | " + " | ".join(scheds) + " |")
        print("|---" * (len(scheds) + 1) + "|")
        meds = {}
        for key, label, _ in rows:
            cells = []
            for s in scheds:
                c, med = cell([m.get(key) for m in data.get((sc, s), [])])
                cells.append(c)
                meds[(key, s)] = med
            print(f"| {label} | " + " | ".join(cells) + " |")
        refs = [r for r in ("eevdf", "eevdf-cg", "eevdf-idle", "eevdf-cgidle") if r in scheds]
        others = [s for s in scheds if s not in refs]
        if refs and others:
            print()
            print("| Δ of medians | " + " | ".join(f"{o} vs {r}" for o in others for r in refs) + " |")
            print("|---" * (len(others) * len(refs) + 1) + "|")
            for key, label, better in rows:
                if better == 0:
                    continue
                out = []
                for o in others:
                    for r in refs:
                        a, b = meds.get((key, o)), meds.get((key, r))
                        if a is None or not b:
                            out.append("–")
                            continue
                        pct = 100.0 * (a - b) / b
                        good = pct * better > 0
                        out.append(f"{pct:+.1f}%" + (" ✓" if good and abs(pct) >= 5 else ""))
                print(f"| {label} | " + " | ".join(out) + " |")
        print()

    if rq:
        print("## H-B0 — run-queue wait of the chain (separate bpftrace round)\n")
        print("| scenario | scheduler | wait per request by stage (µs) | total (µs) | share of service mean |")
        print("|---|---|---|---|---|")
        verdict = defaultdict(list)
        for (sc, s), (w, m) in sorted(rq.items()):
            reqs = m.get("_requests") or 0
            if not reqs or not w:
                print(f"| {sc} | {s} | – | – | – |")
                continue
            per = {st: v[0] / reqs / 1000.0 for st, v in w.items()}
            tot = sum(per.values())
            base = m.get("svc_mean") or m.get("e2e_mean")
            share = 100.0 * tot / base if base else None
            verdict[sc].append(share or 0)
            parts = ", ".join(f"{st} {fmt(v)}" for st, v in sorted(per.items()))
            print(f"| {sc} | {s} | {parts} | {fmt(tot)} | {fmt(share)}% |")
        print()
        for sc, shares in verdict.items():
            ok = max(shares) >= 5.0
            print(f"- {sc}: H-B0 {'holds' if ok else 'refuted'} (max share {max(shares):.1f}%)")
        print()
    print(f"Runs with a non-zero exit or mismatches: {bad}.")


if __name__ == "__main__":
    main()

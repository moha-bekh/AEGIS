#!/usr/bin/env python3
"""Phase 10 (omn) report: independent latency / cache measurements from omniscient.

    benchmarks/scripts/phase10-omn-report.py <results-dir> [--out report.md]

Reads runs.jsonl and, per run, raw/<tag>-<scenario>.omn.d/results.json[.gz] (omn), .probe.json,
.synth.json, .app.json and the Aegis stats (watchdog exit). Every value: median [min..max] over rounds.
"""
import gzip
import json
import math
import os
import statistics
import sys
from collections import defaultdict

PROBE = "probe"   # comm == wakeup-probe
INTER = "inter"   # comm =~ synth-int (synth-load interactive workers)
FOCUS = {"S0": [PROBE], "S1": [PROBE], "S2": [INTER], "S6": [INTER], "R1": [PROBE, INTER], "R7": [PROBE, INTER], "R5": [PROBE]}
SC_ORDER = ["S0", "S1", "S2", "S6", "R1", "R7", "R5"]
SCHED_ORDER = ["eevdf", "aegis", "p04", "p08v", "p10", "p10m", "p10vl", "p13a", "p13t"]


def load_json(p):
    try:
        if os.path.exists(p + ".gz"):
            with gzip.open(p + ".gz", "rt") as f:
                return json.load(f)
        with open(p) as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def group_of(comm):
    if comm == "wakeup-probe":
        return PROBE
    if comm.startswith("synth-int"):
        return INTER
    return "app"


def pct(vals, q):
    """Nearest-rank percentile of a sorted list."""
    if not vals:
        return None
    k = max(0, min(len(vals) - 1, math.ceil(q * len(vals)) - 1))
    return vals[k]


def hist_pct(buckets, q):
    """Upper bound (ns) of the log2 bucket holding quantile q; None if empty."""
    tot = sum(b["count"] for b in buckets)
    if tot == 0:
        return None
    need = q * tot
    acc = 0
    for b in sorted(buckets, key=lambda b: b["low"]):
        acc += b["count"]
        if acc >= need:
            return b["high"]
    return buckets[-1]["high"]


def attrs(ev):
    return {a["name"]: a["value"] for a in ev.get("attrs", [])}


def omn_session(base, tree):
    """Metrics of one omn session: tree A (application) or B (probe / interactive)."""
    d = load_json(f"{base}.omn{tree}.d/results.json")
    if not d:
        return None
    m = {"cost": {}, "loss": {}, "late": {}}
    res = {r.get("label"): r for r in d.get("results", [])}
    obs_s = None
    coll = obs_cpu = None
    for label, r in res.items():
        ov = r.get("overhead") or {}
        if ov.get("observed_cpu_ns"):
            obs_cpu = ov["observed_cpu_ns"]
            coll = ov.get("collector_cpu_ns")          # whole session, repeated on every request
            m["cost"][f"{tree}.{label}"] = 100.0 * (ov.get("attributed_cpu_ns") or 0) / obs_cpu
        lo = r.get("losses") or {}
        m["loss"][f"{tree}.{label}"] = sum(lo.get(k, 0) or 0 for k in ("dropped", "failed_reads", "undecoded", "throttled"))
        m["late"][f"{tree}.{label}"] = lo.get("late_ticks", 0) or 0
        if r.get("observed_ns"):
            obs_s = r["observed_ns"] / 1e9
    m[f"{tree}_observed_s"] = obs_s
    m[f"{tree}_omn_cpu_ms"] = coll / 1e6 if coll is not None else None
    m[f"{tree}_omn_cpu_pct"] = 100.0 * coll / obs_cpu if coll is not None and obs_cpu else None
    m[f"{tree}_before_window_ms"] = max(((r.get("overhead") or {}).get("before_window_cpu_ns", 0) or 0
                                         for r in res.values()), default=0) / 1e6

    # runqlat: kernel log2 histograms per comm -> per group (A: everything = "app"; B: probe / inter)
    r = res.get("runqlat")
    if r:
        f = r.get("fields") or {}
        m[f"{tree}_rq_mean_us"] = f.get("wait_mean_ns", 0) / 1e3 if f.get("waits") else None
        m[f"{tree}_w2r_mean_us"] = f.get("wake_to_run_mean_ns", 0) / 1e3 if f.get("waits") else None
        groups = defaultdict(list)
        for o in r.get("outputs", []):
            if o.get("emit") != "hist":
                continue
            for s in o.get("series", []):
                comm = s["key"].split("=", 1)[1] if s["key"].startswith("comm=") else s["key"]
                g = "app" if tree == "A" else group_of(comm)
                if g == "app" and tree == "B":
                    continue        # the wrapper shell and its sleep
                groups[g].extend(s.get("buckets", []))
        for g, b in groups.items():
            merged = defaultdict(int)
            for x in b:
                merged[(x["low"], x["high"])] += x["count"]
            mb = [{"low": k[0], "high": k[1], "count": v} for k, v in merged.items()]
            for q, n in ((0.5, "p50"), (0.99, "p99"), (0.999, "p999")):
                v = hist_pct(mb, q)
                m[f"rq_{g}_{n}_us"] = v / 1e3 if v is not None else None

    # slices (B): exact per-slice wake_ns / queue_ns for probe and interactive threads
    r = res.get("lat")
    if r:
        vals = defaultdict(lambda: {"wake": [], "queue": []})
        for o in r.get("outputs", []):
            for ev in o.get("events", []) or []:
                a = attrs(ev)
                g = group_of(str(a.get("comm", "")))
                if g == "app":
                    continue
                if a.get("wake_ns") is not None:
                    vals[g]["wake"].append(a["wake_ns"])
                if a.get("queue_ns") is not None:
                    vals[g]["queue"].append(a["queue_ns"])
        for g, dd in vals.items():
            for kind, v in dd.items():
                v.sort()
                m[f"sl_{g}_{kind}_n"] = len(v)
                for q, n in ((0.5, "p50"), (0.99, "p99"), (0.999, "p999")):
                    x = pct(v, q)
                    m[f"sl_{g}_{kind}_{n}_us"] = x / 1e3 if x is not None else None

    # migrations
    r = res.get("migrations")
    if r and obs_s:
        per = defaultdict(float)
        for o in r.get("outputs", []):
            for s in o.get("series", []):
                comm = s["key"].split("=", 1)[1] if s["key"].startswith("comm=") else s["key"]
                g = "app" if tree == "A" else group_of(comm)
                per[g] += s.get("total", 0)
        for g, v in per.items():
            if tree == "B" and g == "app":
                continue
            m[f"mig_{g}_per_s"] = v / obs_s

    def total(label):
        r = res.get(label)
        if not r:
            return None
        t = 0.0
        for o in r.get("outputs", []):
            for s in o.get("series", []):
                t += s.get("total", s.get("mean", 0)) or 0
        return t

    def ratio(label):
        r = res.get(label)
        for o in (r or {}).get("outputs", []):
            for s in o.get("series", []):
                return s.get("mean")
        return None

    insn, llc, cs = total("insn"), total("llc"), total("ctxsw")
    m[f"{tree}_ipc"] = ratio("ipc")
    m[f"{tree}_llc_mpki"] = 1000.0 * llc / insn if insn and llc is not None else None
    m[f"{tree}_llc_per_s"] = llc / obs_s if llc is not None and obs_s else None
    m[f"{tree}_ctxsw_per_s"] = cs / obs_s if cs is not None and obs_s else None

    # --wide (OMN-02): more PMU counts per tree, and the whole machine over A's window
    tlb, l1, br, cyc = total("tlb"), total("l1"), total("brmiss"), total("cycles")
    if insn:
        for k, v in (("tlb_mpki", tlb), ("l1_mpki", l1), ("br_mpki", br)):
            m[f"{tree}_{k}"] = 1000.0 * v / insn if v is not None else None
    if cyc is not None and obs_s:
        m[f"{tree}_ghz_busy"] = None  # cycles / on-cpu time needs cpu_ns: below
        cpu_ns = max(((r.get("lifetime") or {}).get("cpu_ns") or 0 for r in res.values()), default=0)
        if cpu_ns:
            m[f"{tree}_ghz_busy"] = cyc / cpu_ns
    if tree == "A" and obs_s:
        ncpu = os.cpu_count() or 1
        e = total("energy")
        m["sys_pkg_w"] = e / obs_s if e is not None else None
        cst = total("cstate")
        m["sys_idle_pct"] = 100.0 * cst / 1e9 / (ncpu * obs_s) if cst is not None else None
        irq = total("irq")
        m["sys_irq_pct"] = 100.0 * irq / 1e9 / (ncpu * obs_s) if irq is not None else None
        it = total("intr")
        m["sys_intr_k_per_s"] = it / obs_s / 1e3 if it is not None else None
        ps = ratio("psi")
        m["sys_psi_pct"] = 100.0 * ps if ps is not None else None
        fr = res.get("freq")
        if fr:
            means = [s.get("mean") for o in fr.get("outputs", []) for s in o.get("series", []) if s.get("mean")]
            m["sys_freq_ghz"] = statistics.mean(means) / 1e9 if means else None
    return m


def omn_run(base):
    m = {"cost": {}, "loss": {}, "late": {}}
    missing = []
    for tree in ("A", "B"):
        x = omn_session(base, tree)
        if x is None:
            missing.append(tree)
            continue
        for k in ("cost", "loss", "late"):
            m[k].update(x.pop(k))
        m.update(x)
    return m, missing


def probe_json(base):
    js = load_json(f"{base}.probe.json")
    if not js or "latency" not in js:
        return {}
    L = js["latency"]
    return {"pr_p50_us": L["p50_ns"] / 1e3, "pr_p99_us": L["p99_ns"] / 1e3, "pr_p999_us": L["p999_ns"] / 1e3,
            "pr_missed": js.get("missed_periods")}


def synth_json(base):
    js = load_json(f"{base}.synth.json")
    if not js:
        return {}
    w = [t for t in js.get("threads", []) if t.get("role") == "worker" and t.get("wake_latency")]
    if not w:
        return {}
    out = {"sy_p50_us": statistics.median(t["wake_latency"]["p50_ns"] / 1e3 for t in w),
           "sy_p99_us": statistics.median(t["wake_latency"]["p99_ns"] / 1e3 for t in w)}
    touches = sum(t.get("touches", 0) for t in w)
    if touches:
        out["sy_touch_us"] = sum(t.get("touch_ns", 0) for t in w) / touches / 1e3
    return out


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
        return "–"
    if len(vals) == 1:
        return fmt(vals[0])
    return f"{fmt(statistics.median(vals))} [{fmt(min(vals))}..{fmt(max(vals))}]"


def main():
    if len(sys.argv) < 2:
        print(__doc__); sys.exit(2)
    d = sys.argv[1]
    out = os.path.join(d, "report.md")
    if "--out" in sys.argv:
        out = sys.argv[sys.argv.index("--out") + 1]
    camp = load_json(os.path.join(d, "campaign.json")) or {}
    runs = [json.loads(l) for l in open(os.path.join(d, "runs.jsonl")) if l.strip()]
    data = defaultdict(list)   # (sched, scenario) -> [metrics]
    issues = []
    for r in runs:
        base = r["base"]
        if not os.path.isabs(base) or not os.path.exists(os.path.dirname(base)):
            base = os.path.join(d, "raw", os.path.basename(base))
        m, missing = omn_run(base)
        for t in missing:
            issues.append(f"{os.path.basename(base)}: no omn {t} results.json")
        m.update(probe_json(base)); m.update(synth_json(base))
        app = r.get("apps") or {}
        meas = r.get("measured") or {}
        orc = r.get("omn_rc") or {}
        for k in ("kbuild_s", "encode_s", "messaging_s"):
            if app.get(k) is not None:
                m[k] = app[k]
        bad = {k: v for k, v in (("omn A", orc.get("A")), ("omn B", orc.get("B")),
                                 ("app", app.get("rc")), ("measured", meas.get("rc"))) if v != 0}
        if bad:
            issues.append(f"{os.path.basename(base)}: rc " + ", ".join(f"{k}={v}" for k, v in bad.items()))
        for k, v in m.get("loss", {}).items():
            if v:
                issues.append(f"{os.path.basename(base)}: omn {k} lost {v:.0f} events")
        data[(r["sched"], r["scenario"])].append(m)

    scheds = [s for s in SCHED_ORDER if any(k[0] == s for k in data)] + \
             sorted({k[0] for k in data} - set(SCHED_ORDER))
    scs = [s for s in SC_ORDER if any(k[1] == s for k in data)]

    ej = []
    for f in sorted(os.listdir(os.path.join(d, "raw"))):
        if f.endswith(".aegis-stats.json"):
            js = load_json(os.path.join(d, "raw", f)) or {}
            e = js.get("exit") or {}
            ej.append((f.replace(".aegis-stats.json", ""), e.get("kind_name"), e.get("reason")))

    L = []
    L.append(f"# Phase 10 — independent measurement with omniscient (`omn`)\n")
    L.append(f"Directory: `{os.path.basename(os.path.normpath(d))}`. Commit `{camp.get('commit', '?')[:12]}` "
             f"(modified files: {camp.get('dirty_files', '?')}), {camp.get('nproc', '?')} CPUs, "
             f"{camp.get('reps', '?')} round(s), order rotated. omn: `{(camp.get('versions') or {}).get('omn', '?')}`"
             f"{' — **EEVDF dry run (short durations)**' if camp.get('dry_eevdf') else ''}.\n")
    L.append("Values: median [min..max] over rounds. omn perturbs contended workloads: these "
             "figures describe **latency and cache distributions seen by an independent tool**, "
             "not throughput.\n")
    L.append("- `runqlat`: run-queue wait (kernel `sched_info` accounting), log2 histogram in the kernel; "
             "a percentile is the **upper bound of its bucket** (factor 2), 0–1 ns = wakeup on an idle CPU.")
    L.append("- Two omn sessions per run: **A** = application tree (hogs, make, ffmpeg, hackbench), "
             "**B** = measured tree (probe, interactive synth-load).")
    L.append("- `slices`: one slice per on-CPU stint of the probe / interactive threads; "
             "`wake` = wakeup (or preemption) → on CPU, between tracepoints (like `perf sched timehist`), exact.\n")

    def table(title, cols):
        L.append(f"\n## {title}\n")
        L.append("| scenario | measure | " + " | ".join(scheds) + " |")
        L.append("|---|---|" + "---|" * len(scheds))
        for sc in scs:
            first = True
            for key, name, only in cols:
                if only and sc not in only:
                    continue
                row = [cell([m.get(key) for m in data.get((s, sc), [])]) for s in scheds]
                if all(c == "–" for c in row):
                    continue
                L.append(f"| {sc if first else ''} | {name} | " + " | ".join(row) + " |")
                first = False

    lat_cols = []
    for g, gname, only in ((PROBE, "probe", ["S1", "R1", "R7", "R5"]), (INTER, "interactive", ["S2", "S6", "R1", "R7"])):
        for n in ("p50", "p99", "p999"):
            lat_cols.append((f"sl_{g}_wake_{n}_us", f"{gname} wake {n.replace('p999', 'p99.9')} (µs)", only))
        for n in ("p50", "p99", "p999"):
            lat_cols.append((f"sl_{g}_queue_{n}_us", f"{gname} queue {n.replace('p999', 'p99.9')} (µs)", only))
    table("Wakeup latency of the measured tasks (omn `sched.slices`, exact)", lat_cols)

    rq_cols = []
    for g, gname in ((PROBE, "probe"), (INTER, "interactive"), ("app", "application/hogs (A)")):
        for n in ("p50", "p99", "p999"):
            rq_cols.append((f"rq_{g}_{n}_us", f"{gname} runqlat {n.replace('p999', 'p99.9')} ≤ (µs)", None))
    for t, tn in (("A", "application"), ("B", "measured")):
        rq_cols.append((f"{t}_rq_mean_us", f"{tn}: sched_info mean (µs)", None))
        rq_cols.append((f"{t}_w2r_mean_us", f"{tn}: wake→run mean (µs)", None))
    table("Run queue per task group (omn `sched.runqlat`, log2)", rq_cols)

    table("Migrations, context switches, cache (A = application, B = measured)", [
        ("mig_app_per_s", "A migrations/s", None),
        ("mig_probe_per_s", "B migrations/s probe", ["S1", "R1", "R7", "R5"]),
        ("mig_inter_per_s", "B migrations/s interactive", ["S2", "S6", "R1", "R7"]),
        ("A_ctxsw_per_s", "A context switches/s", None),
        ("B_ctxsw_per_s", "B context switches/s", None),
        ("A_llc_mpki", "A LLC misses / 1000 instr.", None),
        ("B_llc_mpki", "B LLC misses / 1000 instr.", None),
        ("B_llc_per_s", "B LLC misses /s", None),
        ("A_ipc", "A IPC", None),
        ("B_ipc", "B IPC", None),
        ("sy_touch_us", "2 MiB walk time (synth, µs)", ["S6"]),
    ])

    if camp.get("wide"):
        table("More hardware counters (--wide; misses per 1000 instructions)", [
            ("A_tlb_mpki", "A TLB misses / 1000 instr.", None), ("B_tlb_mpki", "B TLB misses / 1000 instr.", None),
            ("A_l1_mpki", "A L1d misses / 1000 instr.", None), ("B_l1_mpki", "B L1d misses / 1000 instr.", None),
            ("A_br_mpki", "A branch misses / 1000 instr.", None), ("B_br_mpki", "B branch misses / 1000 instr.", None),
            ("A_ghz_busy", "A cycles per on-CPU ns (GHz)", None), ("B_ghz_busy", "B cycles per on-CPU ns (GHz)", None),
        ])
        table("Whole machine over the run (--wide; omn power / sched / cpu sources)", [
            ("sys_pkg_w", "package power (W, RAPL)", None),
            ("sys_idle_pct", "idle residency (% of CPU time, C-states)", None),
            ("sys_irq_pct", "hard + soft IRQ time (% of CPU time)", None),
            ("sys_intr_k_per_s", "interrupts (k/s)", None),
            ("sys_psi_pct", "CPU pressure, some (%)", None),
            ("sys_freq_ghz", "effective clock, mean over CPUs (GHz)", None),
        ])
        L.append("\nPMU counts share the hardware (omn scales multiplexed counters, said in `raw/*.err`). "
                 "Package power includes omn's own tracing and the hogs; compare schedulers on the same "
                 "scenario, not with the Phase 32 energy campaign (no tracing there).\n")

    table("Cross-check: scheduler tool vs omn (same runs)", [
        ("pr_p50_us", "probe (wakeup-probe) p50 µs", ["S1", "R1", "R7", "R5"]),
        ("sl_probe_wake_p50_us", "omn wake probe p50 µs", ["S1", "R1", "R7", "R5"]),
        ("pr_p99_us", "probe p99 µs", ["S1", "R1", "R7", "R5"]),
        ("sl_probe_wake_p99_us", "omn wake probe p99 µs", ["S1", "R1", "R7", "R5"]),
        ("pr_p999_us", "probe p99.9 µs", ["S1", "R1", "R7", "R5"]),
        ("sl_probe_wake_p999_us", "omn wake probe p99.9 µs", ["S1", "R1", "R7", "R5"]),
        ("pr_missed", "missed periods (probe)", ["S1", "R1", "R7", "R5"]),
        ("sy_p50_us", "synth interactive p50 µs", ["S2", "S6", "R1", "R7"]),
        ("sl_inter_wake_p50_us", "omn wake interactive p50 µs", ["S2", "S6", "R1", "R7"]),
        ("sy_p99_us", "synth interactive p99 µs", ["S2", "S6", "R1", "R7"]),
        ("sl_inter_wake_p99_us", "omn wake interactive p99 µs", ["S2", "S6", "R1", "R7"]),
    ])
    L.append("\nThe probe measures timer deadline → resume in user space (includes timer expiry "
             "and C-state exit); omn `wake` measures `sched_wakeup` → `sched_switch` "
             "(every wakeup of the thread, timer or not). They must rank the schedulers "
             "in the same order; absolute values differ. synth measures per thread (median of the "
             "p99 of 8 threads), omn pools all slices of the 8 threads.\n")

    table("Application durations (indicative only, perturbed by omn)", [
        ("kbuild_s", "build (s)", ["R1", "R7"]), ("encode_s", "encode (s)", ["R7"]),
        ("messaging_s", "hackbench (s)", ["R5"]),
    ])

    # cost / loss
    L.append("\n## omn cost and losses\n")
    L.append("| scenario | measure | " + " | ".join(scheds) + " |")
    L.append("|---|---|" + "---|" * len(scheds))
    for sc in scs:
        first = True
        rows = [("A_omn_cpu_ms", "A: omn CPU, window (ms)"), ("A_omn_cpu_pct", "A: omn CPU / tree CPU (%)"),
                ("B_omn_cpu_ms", "B: omn CPU, window (ms)"), ("B_omn_cpu_pct", "B: omn CPU / tree CPU (%)"),
                ("A_before_window_ms", "A: CPU before window (ms)")]
        for key, name in rows:
            c = [cell([m.get(key) for m in data.get((s, sc), [])]) for s in scheds]
            L.append(f"| {sc if first else ''} | {name} | " + " | ".join(c) + " |"); first = False
        for lab in ("A.runqlat", "B.runqlat", "B.lat"):
            c = [cell([(m.get("cost") or {}).get(lab) for m in data.get((s, sc), [])]) for s in scheds]
            L.append(f"| | attributed cost {lab} (%) | " + " | ".join(c) + " |")
        for t in ("A", "B"):
            c = [cell([sum(v for k, v in m["loss"].items() if k.startswith(t + "."))
                       for m in data.get((s, sc), []) if m.get("loss")]) for s in scheds]
            L.append(f"| | {t}: lost events | " + " | ".join(c) + " |")
        c = [cell([max([v for v in m["late"].values()] or [0])
                   for m in data.get((s, sc), []) if m.get("late")]) for s in scheds]
        L.append("| | late reads (max per request) | " + " | ".join(c) + " |")
    L.append(f"\nThe \"in-target\" cost (eBPF programs on every context switch) is not included: "
             f"`kernel.bpf_stats_enabled` = {camp.get('bpf_stats_enabled', '?')} (0: not measured; omn says so "
             "in `raw/*.omn?.err`). For B, \"omn CPU / tree CPU\" relates omn's CPU to that of the probe "
             "or the interactive threads, which use very little: read the absolute value (ms). "
             "An `A.runqlat` loss comes from the kernel histogram table being full (too many "
             "task × CPU × bucket pairs, hackbench): those waits are missing from A's histogram.\n")

    L.append("\n## Ejection by the sched_ext watchdog\n")
    if ej:
        for tag, kind, reason in ej:
            flag = "" if kind == "SCX_EXIT_UNREG" else " **← ejection**"
            L.append(f"- `{tag}`: {kind} ({reason}){flag}")
    else:
        L.append("- no `aegis-stats.json` file (no Aegis scheduler in this campaign)")

    L.append("\n## Integrity\n")
    L.append(f"- {len(runs)} runs; " + ("all rc=0 (omn A/B, application, measured tasks), no omn loss" if not issues else "problems:"))
    for i in issues:
        L.append(f"  - {i}")

    with open(out, "w") as f:
        f.write("\n".join(L) + "\n")
    print(f"wrote {out}")


if __name__ == "__main__":
    main()

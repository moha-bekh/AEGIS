#!/usr/bin/env python3
"""Phase 18 summary: one row per (target, case) from vm/results/<UTC>-p18-*/ (docs/phase-18.md).

usage: p18-summary.py RESULTS_DIR [...]   -> markdown on stdout, summary.json in each dir.
Flags every ejection, guard trip, exact invariant failure, stuck workload, dmesg anomaly and
missing stats file: nothing is tolerated silently.
"""
import glob
import json
import os
import re
import sys

DMESG_BAD = re.compile(r"BUG|WARNING|Oops|hung_task|blocked for more than|rcu.*stall|soft lockup|"
                       r"hard LOCKUP|sched_ext|segfault|Out of memory|oom-kill", re.I)


def jload(p):
    try:
        with open(p) as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def probes(base):
    out = []
    for p in sorted(glob.glob(base + ".probe*.json"), key=lambda s: int(re.sub(r"\D", "", s.rsplit("probe", 1)[1]) or 0)):
        d = jload(p)
        if d and d.get("latency"):
            out.append(d["latency"])
    return out


def mem(base):
    rows = []
    try:
        for line in open(base + ".mem.log"):
            f = line.split()
            if len(f) >= 8:
                rows.append([int(x) for x in f[:8]])
    except OSError:
        return None
    if not rows:
        return None
    # t MemAvailable Slab SUnreclaim KernelStack PageTables loaderRSS threads
    return {
        "samples": len(rows),
        "min_mem_available_mb": min(r[1] for r in rows) // 1024,
        "max_slab_mb": max(r[2] for r in rows) // 1024,
        "max_sunreclaim_mb": max(r[3] for r in rows) // 1024,
        "slab_start_mb": rows[0][2] // 1024,
        "max_loader_rss_mb": max(r[6] for r in rows) // 1024,
        "max_threads": max(r[7] for r in rows),
    }


def case_row(raw, status):
    name, alive, state, lrc, stuck, mode, config, secs = (status + ["-"] * 8)[:8]
    b = os.path.join(raw, name)
    st = jload(b + ".stats.json")
    row = {"case": name, "mode": mode, "config": config, "alive_at_end": alive, "state_end": state,
           "loader_rc": lrc, "stuck_workloads": stuck, "wall_s": secs, "findings": []}
    F = row["findings"]
    if alive == "load_failed":
        F.append("LOAD FAILED")
    if config != "eevdf" and alive != "load_failed":
        if st is None:
            F.append("stats.json missing")
        else:
            ex = st.get("exit") or {}
            row["exit"] = ex.get("kind_name")
            row["exit_reason"] = ex.get("reason")
            row["exit_msg"] = ex.get("msg")
            row["stop_reason"] = st.get("stop_reason")
            if ex.get("kind_name") not in ("SCX_EXIT_UNREG", None):
                F.append(f"EXIT {ex.get('kind_name')} code={ex.get('exit_code')} {ex.get('reason')!r} {ex.get('msg')!r}")
            if st.get("stop_reason") not in ("signal", "duration elapsed"):
                F.append(f"stop: {st.get('stop_reason')}")
            for i in st.get("invariants") or []:
                if not i["holds"]:
                    F.append(("INVARIANT FAIL " if i["exact"] else "invariant warn ") + f"{i['name']}: {i['detail']}")
            g = st.get("progress_guard")
            if g:
                row["guard_max_streak"] = g.get("max_streak")
                row["guard_suspicious"] = g.get("suspicious_intervals")
                if g.get("tripped"):
                    F.append("GUARD TRIP: " + g["tripped"]["reason"])
            lt = st.get("loop_timing") or {}
            row["loop_max_ms"] = round(lt.get("max_loop_ms", 0), 1)
            row["census_max_ms"] = round(lt.get("max_census_ms", 0), 1)
            row["late_max_ms"] = round(lt.get("max_late_ms", 0), 1)
            tot = st.get("totals") or {}
            row["init_task"] = tot.get("init_task")
            row["exit_task"] = tot.get("exit_task")
            row["enable"] = tot.get("enable")
            row["disable"] = tot.get("disable")
            row["census_threads"] = (st.get("census") or {}).get("threads")
            row["kernel_events"] = {k: v for k, v in st.get("kernel_events") or [] if v}
            at = st.get("autotune")
            if at:
                row["autotune"] = {k: at.get(k) for k in ("state", "frozen", "changes", "reverts", "windows", "accepted", "last_objective") if k in at}
    if lrc not in ("0", "-") and config != "eevdf":
        F.append(f"loader exit status {lrc}")
    if stuck not in ("0", "-"):
        F.append(f"{stuck} workload(s) stuck past the bound (killed)")
    pr = probes(b)
    if pr:
        row["probe_chunks"] = len(pr)
        row["probe_p50_us"] = round(sorted(p["p50_ns"] for p in pr)[len(pr) // 2] / 1e3, 1)
        row["probe_p99_us_max"] = round(max(p["p99_ns"] for p in pr) / 1e3, 1)
        row["probe_p99_us_series"] = [round(p["p99_ns"] / 1e3) for p in pr]
        row["probe_max_us"] = round(max(p["max_ns"] for p in pr) / 1e3, 1)
    for k in ("sleepers", "storm", "yield", "hogs"):
        d = jload(f"{b}.{k}.json")
        if d:
            row[k] = {x: d.get(x) for x in ("threads_started", "spawn_failures", "wakeups", "lateness_us", "created",
                                             "fork_failures", "bad_exits", "per_s", "max_fork_us", "yields_per_s")
                      if x in d}
            if k == "hogs":
                row[k] = {"work_units": sum(t.get("work_units", 0) for t in d.get("threads", []))}
    if os.path.exists(b + ".make.ms"):
        ms = [int(x) for x in open(b + ".make.ms").read().split()]
        row["make_builds"] = len(ms)
        row["make_ms_median"] = sorted(ms)[len(ms) // 2] if ms else None
    for ext in ("notes", "hotplug"):
        if os.path.exists(f"{b}.{ext}"):
            row[ext] = open(f"{b}.{ext}").read().strip()
    m = mem(b)
    if m:
        row["mem"] = m
    try:
        bad = [line.strip() for line in open(b + ".dmesg", errors="replace") if DMESG_BAD.search(line)]
    except OSError:
        bad = ["dmesg missing"]
    if bad:
        row["dmesg"] = bad[:20]
        benign = re.compile(r'sched_ext: BPF scheduler "aegis" (enabled|disabled \(unregistered from user space\))|'
                            r'does not implement cgroup cpu\.weight')
        if any(not benign.search(x) for x in bad):
            F.append(f"dmesg: {len(bad)} notable line(s)")
    return row


def summarize(d):
    out = {"dir": d, "targets": {}}
    for tdir in sorted(glob.glob(os.path.join(d, "collect", "*"))):
        o = os.path.join(tdir, "out")
        facts = {}
        try:
            for line in open(os.path.join(o, "facts.env")):
                if "=" in line:
                    k, v = line.rstrip("\n").split("=", 1)
                    facts.setdefault(k, v)
        except OSError:
            pass
        rows = []
        try:
            for line in open(os.path.join(o, "status.tsv")):
                rows.append(case_row(os.path.join(o, "raw"), line.rstrip("\n").split("\t")))
        except OSError:
            rows.append({"case": "-", "findings": ["status.tsv missing (guest run failed?)"]})
        out["targets"][os.path.basename(tdir)] = {"facts": facts, "cases": rows}
    with open(os.path.join(d, "summary.json"), "w") as f:
        json.dump(out, f, indent=1)
    return out


def md(s):
    print(f"## {s['dir']}\n")
    for t, v in s["targets"].items():
        fa = v["facts"]
        print(f"### {t} — kernel {fa.get('kernel')}, {fa.get('nproc')} vCPU, LLC {fa.get('llc', '?')}\n")
        print("| case | exit / stop | guard streak | loop max ms (census) | probe p50 / p99max / max µs | workload | mem | findings |")
        print("|---|---|---|---|---|---|---|---|")
        for r in v["cases"]:
            wl = ""
            for k in ("sleepers", "storm", "yield"):
                if k in r:
                    x = r[k]
                    wl = ", ".join(f"{a}={b}" for a, b in x.items() if a not in ("lateness_us",))
                    if "lateness_us" in x:
                        wl += f", late p99≤{x['lateness_us']['p99_le']} max {x['lateness_us']['max']} µs"
            if "make_builds" in r:
                wl += f" make {r['make_builds']}× med {r['make_ms_median']} ms"
            m = r.get("mem") or {}
            mm = f"slab {m.get('slab_start_mb')}→{m.get('max_slab_mb')} MB, RSS {m.get('max_loader_rss_mb')} MB, thr {m.get('max_threads')}" if m else ""
            ex = f"{r.get('exit', '-')} / {r.get('stop_reason', '-')}"
            print(f"| {r['case']} | {ex} | {r.get('guard_max_streak', '-')} | {r.get('loop_max_ms', '-')} ({r.get('census_max_ms', '-')}) | "
                  f"{r.get('probe_p50_us', '-')} / {r.get('probe_p99_us_max', '-')} / {r.get('probe_max_us', '-')} | {wl} | {mm} | "
                  f"{'; '.join(r['findings']) or 'ok'} |")
        print()


if __name__ == "__main__":
    for d in sys.argv[1:]:
        md(summarize(d))

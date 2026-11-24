#!/usr/bin/env python3
"""Phase 20b VM summary (docs/phase-20b-vm.md): one row per (target, case).

usage: p20b-summary.py RESULTS_DIR [...]   -> markdown on stdout, summary.json in each dir.
Flags every non-restart exit, exact invariant failure, stuck workload and dmesg anomaly.
"""
import glob
import json
import os
import re
import sys

# case-sensitive on purpose: "BUG" must not match "PM: suspend debug: ..."
DMESG_BAD = re.compile(r"\bBUG\b|\bWARNING\b|Oops|hung_task|blocked for more than|rcu.*stall|soft lockup|"
                       r"hard LOCKUP|segfault|Out of memory|oom-kill|failed to run for")
DMESG_SCX = re.compile(r"sched_ext", re.I)


def jload(p):
    try:
        with open(p) as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def gaps(base):
    """Intervals (ms) with sched_ext not enabled, between the first enable and the last one."""
    rows = []
    try:
        for line in open(base + ".state.log"):
            f = line.split()
            if len(f) == 2:
                rows.append((float(f[0]), f[1]))
    except OSError:
        return None
    out, left = [], None
    seen = False
    for t, s in rows:
        if s == "enabled":
            if left is not None:
                out.append(round((t - left) * 1e3))
            left, seen = None, True
        elif seen and left is None:
            left = t
    return {"gaps_ms": out, "unfinished_gap": left is not None, "transitions": len(rows)}


def lat(p):
    d = jload(p)
    if not d:
        return None
    if "latency" in d:
        L = d["latency"]
        return {"p99_us": round(L["p99_ns"] / 1e3), "max_us": round(L["max_ns"] / 1e3)}
    if "lateness_us" in d:
        return {"max_us": d["lateness_us"]["max"], "p99_le_us": d["lateness_us"]["p99_le"]}
    return None


def synth_cpu(p):
    d = jload(p)
    if not d:
        return None
    return round(d["totals"]["cpu_ns"] / 1e9, 2)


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
            row["exit_msg"] = ex.get("msg")
            row["stop_reason"] = st.get("stop_reason")
            rs = st.get("restarts") or {}
            row["restarts"] = rs.get("count")
            row["restarts_refused"] = rs.get("refused")
            row["loader_downtime_ms"] = [e.get("downtime_ms") and round(e["downtime_ms"]) for e in rs.get("events", [])]
            row["attempts"] = [e.get("attempts") for e in rs.get("events", [])]
            for e in rs.get("events", []):
                for f in e.get("invariant_failures") or []:
                    F.append(f"restart {e['n']}: invariant {f}")
            if ex.get("kind_name") not in ("SCX_EXIT_UNREG", None) and st.get("stop_reason") != "signal":
                F.append(f"EXIT {ex.get('kind_name')} code={ex.get('exit_code')} {ex.get('msg')!r}")
            for i in st.get("invariants") or []:
                if not i["holds"] and i["exact"]:
                    F.append(f"invariant {i['name']}: {i['detail']}")
            live = jload(b + ".stats-live.json") or {}
            row["on_ext_before_stop"] = (live.get("census") or {}).get("on_ext") if live.get("running") else None
    g = gaps(b)
    if g:
        row["state_gaps_ms"] = g["gaps_ms"]
        if g["unfinished_gap"] and config != "eevdf" and alive == "no":
            F.append("state gap not closed")
    for k, suf in (("probe", ".probe0.json"), ("sleepers", ".sleepers.json")):
        v = lat(b + suf)
        if v:
            row[k] = v
    if os.path.exists(b + ".victim.json"):
        row["victim_cpu_s"] = synth_cpu(b + ".victim.json")
    rts = sorted(glob.glob(b + ".rt[0-9]*.json"))
    if rts:
        row["rt_cpu_s"] = [synth_cpu(p) for p in rts]
    h = synth_cpu(b + ".hogs.json") if os.path.exists(b + ".hogs.json") else None
    if h is not None:
        row["hogs_cpu_s"] = h
    for ext in (".hotplug", ".pm", ".rt"):
        try:
            row[ext[1:] + "_log"] = open(b + ext).read().strip().splitlines()
        except OSError:
            pass
    try:
        dm = open(b + ".dmesg", errors="replace").read().splitlines()
        bad = [l for l in dm if DMESG_BAD.search(l)]
        row["dmesg_scx"] = [l for l in dm if DMESG_SCX.search(l)][:40]
        if bad:
            row["dmesg_bad"] = bad[:20]
            F.append(f"dmesg: {len(bad)} notable line(s)")
    except OSError:
        pass
    if stuck not in ("0", "-"):
        F.append(f"{stuck} stuck workload(s)")
    return row


def conform(out):
    rows = []
    try:
        for line in open(os.path.join(out, "conform.jsonl")):
            rows.append(json.loads(line))
    except OSError:
        return []
    res = []
    for r in rows:
        v = r["values"]
        if not isinstance(v, list) or not v:
            res.append({**r, "share": None})
            continue
        t = r["test"]
        if t == "C4":
            sh = round(100 * v[0] / v[1], 1) if v[1] else None
        elif t == "C5":
            sh = v[0]
        else:
            s = sum(v)
            sh = [round(100 * x / s, 1) for x in v] if s else None
        res.append({**r, "share": sh})
    return res


def target_dirs(d):
    """(target, out dir) pairs: d/collect/<t>/out (one VM) and d/cases/<case>/collect/<t>/out."""
    res = []
    for pat in ("collect/*", "cases/*/collect/*"):
        for tdir in sorted(glob.glob(os.path.join(d, pat))):
            res.append((os.path.basename(tdir), os.path.join(tdir, "out")))
    return res


def hosts(d):
    """Per-VM host view (vm/p20b-run.sh hosts.tsv): case, rc, wall s, result, last guest step."""
    rows = {}
    try:
        for line in open(os.path.join(d, "hosts.tsv")):
            f = (line.rstrip("\n").split("\t") + [""] * 5)[:5]
            rows[f[0]] = {"rc": f[1], "wall_s": f[2], "result": f[3], "last_step": f[4]}
    except OSError:
        pass
    return rows


def main():
    md = []
    for d in sys.argv[1:]:
        summ = {"dir": d, "targets": {}, "vms": hosts(d)}
        per_t = {}
        for tgt, out in target_dirs(d):
            T = per_t.setdefault(tgt, {"facts": {}, "cases": [], "conform": []})
            try:
                for line in open(os.path.join(out, "facts.env")):
                    if "=" in line:
                        k, v = line.rstrip("\n").split("=", 1)
                        T["facts"].setdefault(k, v)
            except OSError:
                pass
            try:
                for line in open(os.path.join(out, "status.tsv")):
                    T["cases"].append(case_row(os.path.join(out, "raw"), line.rstrip("\n").split("\t")))
            except OSError:
                pass
            T["conform"] += conform(out)
        summ["targets"] = per_t
        done = {r["case"] for T in per_t.values() for r in T["cases"]}
        lost = {k: v for k, v in summ["vms"].items() if k not in done and k != "all"}
        for tgt, T in per_t.items():
            facts = T["facts"]
            rows = T["cases"]
            md.append(f"## {d} / {tgt} (kernel {facts.get('kernel')})\n")
            md.append("| case | alive | restarts | loader downtime ms | state gaps ms | exit / stop | probe max µs | sleepers max µs | findings |")
            md.append("|---|---|---:|---|---|---|---:|---:|---|")
            for r in rows:
                md.append("| {} | {} | {} | {} | {} | {} / {} | {} | {} | {} |".format(
                    r["case"], r["alive_at_end"], r.get("restarts", "-"),
                    r.get("loader_downtime_ms", "-"), r.get("state_gaps_ms", "-"),
                    r.get("exit", "-"), r.get("stop_reason", "-"),
                    (r.get("probe") or {}).get("max_us", "-"), (r.get("sleepers") or {}).get("max_us", "-"),
                    "; ".join(r["findings"]) or "ok"))
            c = T["conform"]
            if c:
                md.append("\n| case | test | values (ticks) | share % |\n|---|---|---|---|")
                for r in c:
                    md.append(f"| {r['case']} | {r['test']} | {r['values']} | {r['share']} |")
            md.append("")
        if lost:
            md.append(f"## {d}: VMs without a result (hung or failed guest)\n")
            md.append("| case | distroproof rc | result | wall s | last step announced by the guest |\n|---|---|---|---:|---|")
            for k, v in lost.items():
                md.append(f"| {k} | {v['rc']} | {v['result']} | {v['wall_s']} | {v['last_step']} |")
            md.append("")
        summ["lost"] = lost
        with open(os.path.join(d, "summary.json"), "w") as f:
            json.dump(summ, f, indent=1)
    print("\n".join(md))


if __name__ == "__main__":
    main()

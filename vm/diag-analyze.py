#!/usr/bin/env python3
"""Analyze an ftrace capture of S2 (vm/diag-nixos.sh, docs/nixos-6.12.md).

Usage: diag-analyze.py <diag-out dir> <tag> [--show N]

Reads diag-out/trace-<tag>.txt and <tag>.synth.json / <tag>.hog.json (tids). For each wakeup of
an interactive thread (sched_waking -> first sched_switch to it) it measures the scheduling
delay and, for delays > 1 ms, describes what the CPUs did in between: did the target CPU switch
at all, which task ran there, did the woken thread migrate.
"""
import json
import re
import sys
from collections import Counter, defaultdict

LINE = re.compile(r"^\s*(?P<comm>.+?)-(?P<pid>\d+)\s+\[(?P<cpu>\d+)\]\s+\S+\s+(?P<ts>[\d.]+):\s+(?P<ev>\w+):\s+(?P<rest>.*)$")
KV = re.compile(r"(\w+)=(\S+)")


def kv(rest):
    return dict(KV.findall(rest))


def load_tids(d, tag):
    s = json.load(open(f"{d}/{tag}.synth.json"))
    inter = {t["tid"] for t in s["threads"]}
    hogs = set()
    try:
        h = json.load(open(f"{d}/{tag}.hog.json"))
        hogs = {t["tid"] for t in h.get("threads", []) if "tid" in t}
    except Exception:
        pass
    return inter, hogs


def main():
    d, tag = sys.argv[1], sys.argv[2]
    show = int(sys.argv[sys.argv.index("--show") + 1]) if "--show" in sys.argv else 5
    inter, hogs = load_tids(d, tag)
    events = []
    for ln in open(f"{d}/trace-{tag}.txt", errors="replace"):
        m = LINE.match(ln)
        if not m:
            continue
        events.append((float(m["ts"]), int(m["cpu"]), m["ev"], kv(m["rest"]), int(m["pid"])))
    events.sort(key=lambda e: e[0])

    def who(pid):
        if pid in inter:
            return "I"
        if pid in hogs:
            return "H"
        return "o" if pid else "idle"

    pending = {}      # tid -> dict(t0, waker_cpu, target)
    switches = defaultdict(list)   # cpu -> [(ts, prev, next, prev_state)]
    lat = []
    slow = []
    curr = {}
    migr = defaultdict(list)
    for ts, cpu, ev, f, pid in events:
        if ev == "sched_waking":
            tid = int(f["pid"])
            if tid in inter and tid not in pending:
                pending[tid] = {"t0": ts, "wcpu": cpu, "target": int(f["target_cpu"]),
                                "curr_target": None}
        elif ev == "sched_wakeup":
            tid = int(f["pid"])
            if tid in pending:
                pending[tid]["target2"] = int(f["target_cpu"])
                pending[tid]["t_wakeup"] = ts
        elif ev == "sched_migrate_task":
            tid = int(f["pid"])
            if tid in pending:
                migr[tid].append((ts, int(f["orig_cpu"]), int(f["dest_cpu"])))
        elif ev == "sched_switch":
            prev, nxt = int(f["prev_pid"]), int(f["next_pid"])
            switches[cpu].append((ts, prev, nxt, f.get("prev_state", "?")))
            curr[cpu] = nxt
            if nxt in pending:
                p = pending.pop(nxt)
                dt = ts - p["t0"]
                lat.append(dt)
                if dt > 1e-3:
                    p.update(tid=nxt, t1=ts, run_cpu=cpu, dt=dt, migr=migr.pop(nxt, []))
                    slow.append(p)
                else:
                    migr.pop(nxt, None)

    def pct(v, q):
        v = sorted(v)
        return v[min(len(v) - 1, int(q * len(v)))] if v else float("nan")

    print(f"[{tag}] interactive wakeups traced: {len(lat)}; p50 {pct(lat, .5)*1e6:.0f} us, "
          f"p90 {pct(lat, .9)*1e6:.0f} us, p99 {pct(lat, .99)*1e6:.0f} us, max {max(lat)*1e6:.0f} us; "
          f">1 ms: {len(slow)} ({100*len(slow)/max(1,len(lat)):.1f}%)")

    # Remote preemptive inserts: the woken thread migrates (sched_migrate_task) within 100 us of
    # its sched_waking to a CPU that runs a hog. With SCX_ENQ_PREEMPT honoured, that CPU switches
    # within microseconds; when the flag is lost it keeps the hog until its slice ends.
    remote = []
    cur_at = {}
    pend = {}
    for ts, cpu, ev, f, pid in events:
        if ev == "sched_switch":
            cur_at[cpu] = int(f["next_pid"])
            for tid, r in list(pend.items()):
                if r["dest"] == cpu:
                    r["dest_switch"] = ts - r["t_mig"]
                    remote.append(r)
                    del pend[tid]
        elif ev == "sched_waking" and int(f["pid"]) in inter:
            pend.pop(int(f["pid"]), None)
            pend[int(f["pid"])] = {"t0": ts, "dest": None}
        elif ev == "sched_migrate_task":
            tid = int(f["pid"])
            r = pend.get(tid)
            if r and r["dest"] is None and ts - r["t0"] < 1e-4 and \
                    who(cur_at.get(int(f["dest_cpu"]))) == "H":
                r.update(dest=int(f["dest_cpu"]), t_mig=ts)
            elif r and r["dest"] is None:
                pend.pop(tid)
    for tid in [t for t, r in pend.items() if r["dest"] is None]:
        pend.pop(tid)
    if remote:
        ds = [r["dest_switch"] for r in remote]
        print(f"  remote inserts onto a hog CPU: {len(remote)}; dest CPU switches after: "
              f"p50 {pct(ds, .5)*1e6:.0f} us, p90 {pct(ds, .9)*1e6:.0f} us, max {max(ds)*1e6:.0f} us; "
              f"> 100 us: {sum(d > 1e-4 for d in ds)}, > 1 ms: {sum(d > 1e-3 for d in ds)}")
    cat = Counter()
    for p in slow:
        tgt = p.get("target2", p["target"])
        sw = [s for s in switches[tgt] if p["t0"] <= s[0] <= p["t1"]]
        # what ran on the target CPU at t0
        before = [s for s in switches[tgt] if s[0] <= p["t0"]]
        running = before[-1][2] if before else None
        p["tgt"] = tgt
        p["tgt_running"] = who(running) if running is not None else "?"
        p["tgt_switches"] = len(sw)
        p["sw"] = sw
        key = (f"ran_on={'target' if p['run_cpu'] == tgt else 'other'}",
               f"target_running_at_wake={p['tgt_running']}",
               f"target_switches={'0' if not sw else ('1' if len(sw) == 1 else '2+')}",
               f"migrated={'yes' if p['migr'] else 'no'}")
        cat[key] += 1
    for k, n in cat.most_common():
        print(f"  {n:5d}  {' '.join(k)}")
    slow.sort(key=lambda p: -p["dt"])
    for p in slow[:show]:
        print(f"  slow: tid {p['tid']} waking@{p['t0']:.6f} on cpu{p['wcpu']} target cpu{p['tgt']} "
              f"(running {p['tgt_running']}) ran@{p['t1']:.6f} on cpu{p['run_cpu']} "
              f"delay {p['dt']*1e3:.2f} ms migr={p['migr']}")
        for s in p["sw"][:12]:
            print(f"      cpu{p['tgt']} {s[0]:.6f} {who(s[1])}{s[1]}({s[3]}) -> {who(s[2])}{s[2]}")


if __name__ == "__main__":
    main()

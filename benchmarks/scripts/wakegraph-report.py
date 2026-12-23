#!/usr/bin/env python3
"""Aegis Phase 13: wake-graph reduction and analysis (omn sched.wakeup + sched.slices).

  wakegraph-report.py reduce <run.omn.d> --topology <topology.txt>
      results.ndjson -> wake.csv.gz, slices.csv.gz, meta.json, analysis.json (same directory)
  wakegraph-report.py report <campaign dir>
      markdown report (stdout) + summary.json over every raw/*.omn.d/analysis.json

Definitions (all on the launched tree, as omn followed it):
  task wakeup      waker_context == task and waker tid != 0 (interrupt / idle wakeups apart)
  internal         waker and wakee both belong to the tree (tid seen in its slices)
  coverage@k       share of a wakee's internal wakeups issued by its k most frequent wakers,
                   in-sample (whole run) and out-of-sample (top-k learned on the first half,
                   scored on the second half), weighted by wakeups
  table@K          online simulation of a bounded per-wakee partner table: K slots, +1 per
                   wakeup, scores halved every 100 ms, the lowest slot replaced on a miss;
                   hit = waker already in the table when it wakes; top1 = waker is the
                   highest-scored slot (what a policy keyed on "my partner" would see)
  jaccard          per wakee, Jaccard of its waker sets in consecutive 100 ms windows (both
                   windows with >= 5 wakeups), weighted by wakeups
  groups           connected components of the undirected graph of internal edges carrying
                   >= 1 % of the wakee's wakeups and >= 3 wakeups
  sync-like        the waker leaves the CPU sleeping within 50 us after the wakeup (its slice
                   around the wakeup ends in state sleeping/uninterruptible); WF_SYNC itself is
                   not visible from sched_waking
  placement        waker cpu (where the wakeup was issued) vs the cpu of the wakee's first
                   slice that starts after the wakeup: same cpu / SMT sibling / same LLC / other
"""
import argparse
import bisect
import csv
import gzip
import json
import os
import statistics
import sys
from collections import Counter, defaultdict

WIN_NS = 100_000_000
SYNC_NS = 50_000


# ---------------------------------------------------------------------------- reduce
def attrs_of(ev):
    return {a["name"]: a["value"] for a in ev.get("attrs", [])}


def reduce_run(d, topo_path):
    src = os.path.join(d, "results.ndjson")
    runs = []
    nw = ns = 0
    with open(src) as f, gzip.open(os.path.join(d, "wake.csv.gz"), "wt", newline="") as fw, \
            gzip.open(os.path.join(d, "slices.csv.gz"), "wt", newline="") as fs:
        ww, sw = csv.writer(fw), csv.writer(fs)
        ww.writerow(["ts", "waker", "wakee", "cpu", "ctx", "waker_pid", "wakee_pid", "waker_comm", "wakee_comm"])
        sw.writerow(["ts", "tid", "pid", "cpu", "run_ns", "state", "wake_ns", "comm"])
        for line in f:
            ev = json.loads(line)
            if ev.get("record") == "run":
                runs.append(ev)
                continue
            k = ev.get("kind")
            if k == "sched.wakeup":
                a = attrs_of(ev)
                ww.writerow([ev["ts_ns"], a.get("waker_tid", 0), a.get("wakee_tid"), a.get("cpu"),
                             a.get("waker_context", "?"), a.get("waker_pid", 0), a.get("wakee_pid"),
                             a.get("waker_comm", ""), a.get("wakee_comm", "")])
                nw += 1
            elif k == "sched.slices":
                a = attrs_of(ev)
                sw.writerow([ev["ts_ns"], a.get("tid"), a.get("pid"), a.get("cpu"), a.get("run_ns", 0),
                             a.get("state", ""), a.get("wake_ns", ""), a.get("comm", "")])
                ns += 1
    meta = {"wakeups": nw, "slices": ns, "runs": runs}
    with open(os.path.join(d, "meta.json"), "w") as f:
        json.dump(meta, f, indent=1)
    an = analyze(d, load_topology(topo_path), meta)
    with open(os.path.join(d, "analysis.json"), "w") as f:
        json.dump(an, f, indent=1)
    print(json.dumps({k: an[k] for k in ("wakeups", "task_internal", "loss") if k in an}))


def load_topology(path):
    """cpu -> (llc, core, frozenset(siblings))"""
    t = {}
    with open(path) as f:
        for line in f:
            c, llc, core, sib = line.split()
            sibs = set()
            for part in sib.split(","):
                if "-" in part:
                    a, b = part.split("-")
                    sibs.update(range(int(a), int(b) + 1))
                else:
                    sibs.add(int(part))
            t[int(c)] = (int(llc), int(core), frozenset(sibs))
    return t


def place(topo, a, b):
    if a == b:
        return "same_cpu"
    ta, tb = topo.get(a), topo.get(b)
    if ta is None or tb is None:
        return "unknown"
    if b in ta[2]:
        return "smt"
    if ta[0] == tb[0]:
        return "same_llc"
    return "other_llc"


# ---------------------------------------------------------------------------- analyze
def pct(v, q):
    if not v:
        return None
    v = sorted(v)
    return v[min(len(v) - 1, max(0, int(round(q / 100 * len(v) + 0.5)) - 1))]


def table_sim(seq, k, key_is_wakee=True):
    """seq: (ts, waker, wakee) sorted by ts. Returns (hit rate, top1 rate)."""
    tables = {}
    hits = top1 = n = 0
    for ts, wr, we in seq:
        owner, other = (we, wr) if key_is_wakee else (wr, we)
        ep = ts // WIN_NS
        t = tables.get(owner)
        if t is None:
            t = tables[owner] = [ep, {}]
        if t[0] != ep:  # lazy decay: halve once per elapsed window (bounded)
            sh = min(ep - t[0], 16)
            t[1] = {x: s >> sh for x, s in t[1].items() if s >> sh}
            t[0] = ep
        slots = t[1]
        n += 1
        if other in slots:
            hits += 1
            if slots[other] == max(slots.values()):
                top1 += 1
            slots[other] += 256
        else:
            if len(slots) >= k:
                victim = min(slots, key=slots.get)
                del slots[victim]
            slots[other] = 256
    return (hits / n if n else None, top1 / n if n else None)


class UF:
    def __init__(self):
        self.p = {}

    def find(self, x):
        p = self.p
        p.setdefault(x, x)
        while p[x] != x:
            p[x] = p[p[x]]
            x = p[x]
        return x

    def union(self, a, b):
        ra, rb = self.find(a), self.find(b)
        if ra != rb:
            self.p[ra] = rb


def analyze(d, topo, meta):
    wakes = []
    with gzip.open(os.path.join(d, "wake.csv.gz"), "rt") as f:
        r = csv.reader(f)
        next(r)
        for ts, wr, we, cpu, ctx, wpid, epid, wcomm, ecomm in r:
            wakes.append((int(ts), int(wr), int(we), int(cpu) if cpu else -1, ctx, wcomm, ecomm))
    wakes.sort()
    sl = defaultdict(list)  # tid -> [(start, end, cpu, state, wake_ns)]
    comm_of = {}
    with gzip.open(os.path.join(d, "slices.csv.gz"), "rt") as f:
        r = csv.reader(f)
        next(r)
        for ts, tid, pid, cpu, run_ns, state, wake_ns, comm in r:
            ts, tid, run_ns = int(ts), int(tid), int(run_ns or 0)
            sl[tid].append((ts - run_ns, ts, int(cpu), state, int(wake_ns) if wake_ns else None))
            comm_of[tid] = comm
    starts = {}
    for tid, v in sl.items():
        v.sort()
        starts[tid] = [x[0] for x in v]
    tree = set(sl)

    loss = {}
    for rr in meta.get("runs", []):
        lab = rr.get("label") or rr.get("source")
        loss[lab] = {"seen": rr.get("events_seen"), "dropped": (rr.get("losses") or {}).get("dropped")}

    out = {"wakeups": len(wakes), "slices": sum(len(v) for v in sl.values()), "tree_tids": len(tree), "loss": loss}
    if not wakes:
        return out
    t0, t1 = wakes[0][0], wakes[-1][0]
    dur = max(1, t1 - t0) / 1e9
    out["duration_s"] = dur
    ctx = Counter()
    for w in wakes:
        if w[4] == "task":
            ctx["task" if w[1] != 0 else "idle_task0"] += 1
        else:
            ctx[w[4]] += 1
    out["ctx"] = dict(ctx)
    out["wakeups_per_s"] = len(wakes) / dur

    task = [w for w in wakes if w[4] == "task" and w[1] != 0]
    internal = [w for w in task if w[1] in tree and w[2] in tree and w[1] != w[2]]
    out["task_internal"] = len(internal)
    out["task_internal_share"] = len(internal) / len(wakes)
    if not internal:
        return out
    seq = [(w[0], w[1], w[2]) for w in internal]

    # edges
    edges = Counter((wr, we) for _, wr, we in seq)
    out["edges_distinct"] = len(edges)
    out["wakers"] = len({e[0] for e in edges})
    out["wakees"] = len({e[1] for e in edges})
    per_win = defaultdict(set)
    first_seen = {}
    for ts, wr, we in seq:
        per_win[ts // WIN_NS].add((wr, we))
        first_seen.setdefault((wr, we), ts)
    out["edges_active_per_100ms_mean"] = statistics.mean(len(s) for s in per_win.values())
    warm = t0 + (t1 - t0) // 10
    late_new = sum(1 for e, ts in first_seen.items() if ts > warm)
    out["new_edges_per_s_after_warmup"] = late_new / max(1e-9, (t1 - warm) / 1e9)
    out["internal_wakeups_per_s"] = len(seq) / dur

    # coverage in sample
    by_wakee = defaultdict(Counter)
    for _, wr, we in seq:
        by_wakee[we][wr] += 1
    tot = len(seq)
    cov = {}
    for k in (1, 2, 4):
        cov[f"top{k}"] = sum(sum(c for _, c in cnt.most_common(k)) for cnt in by_wakee.values()) / tot
    out["coverage_in_sample"] = cov
    wakers_per_wakee = [len(c) for c in by_wakee.values()]
    out["distinct_wakers_per_wakee"] = {"median": statistics.median(wakers_per_wakee), "max": max(wakers_per_wakee)}
    # out of sample
    mid = t0 + (t1 - t0) // 2
    first = defaultdict(Counter)
    for ts, wr, we in seq:
        if ts < mid:
            first[we][wr] += 1
    second = [(ts, wr, we) for ts, wr, we in seq if ts >= mid]
    oos = {}
    for k in (1, 2, 4):
        top = {we: {x for x, _ in c.most_common(k)} for we, c in first.items()}
        oos[f"top{k}"] = (sum(1 for _, wr, we in second if wr in top.get(we, ())) / len(second)) if second else None
    oos["wakee_unseen_in_first_half"] = (sum(1 for _, _, we in second if we not in first) / len(second)) if second else None
    out["coverage_out_of_sample"] = oos

    # online bounded table
    out["table"] = {}
    for k in (1, 2, 4, 8):
        h, t = table_sim(seq, k)
        out["table"][f"K{k}"] = {"hit": h, "top1": t}
    h, t = table_sim(seq, 4, key_is_wakee=False)
    out["table"]["K4_waker_keyed"] = {"hit": h, "top1": t}

    # persistence
    wins = defaultdict(lambda: defaultdict(Counter))  # wakee -> win -> Counter(waker)
    for ts, wr, we in seq:
        wins[we][ts // WIN_NS][wr] += 1
    jw = jn = 0.0
    same_top = cnt_top = 0
    for we, ws in wins.items():
        keys = sorted(ws)
        for a, b in zip(keys, keys[1:]):
            if b != a + 1:
                continue
            ca, cb = ws[a], ws[b]
            na, nb = sum(ca.values()), sum(cb.values())
            if na < 5 or nb < 5:
                continue
            sa, sb = set(ca), set(cb)
            j = len(sa & sb) / len(sa | sb)
            jw += j * (na + nb)
            jn += na + nb
            cnt_top += 1
            same_top += ca.most_common(1)[0][0] == cb.most_common(1)[0][0]
    out["jaccard_100ms"] = jw / jn if jn else None
    out["top1_stable_100ms"] = same_top / cnt_top if cnt_top else None
    out["persistence_pairs"] = cnt_top

    # groups
    uf = UF()
    nodes = set()
    for (wr, we), c in edges.items():
        if c >= 3 and c >= 0.01 * sum(by_wakee[we].values()):
            uf.union(wr, we)
            nodes.update((wr, we))
    comps = Counter(uf.find(x) for x in nodes)
    sizes = sorted(comps.values(), reverse=True)
    out["groups"] = {"count": len(sizes), "sizes_top": sizes[:8], "largest": sizes[0] if sizes else 0,
                     "median": statistics.median(sizes) if sizes else 0, "nodes": len(nodes)}
    inside = sum(c for (wr, we), c in edges.items() if wr in nodes and we in nodes and uf.find(wr) == uf.find(we))
    out["groups"]["wakeups_inside_share"] = inside / tot
    # top-1 partner graph only
    uf1 = UF()
    for we, c in by_wakee.items():
        uf1.union(we, c.most_common(1)[0][0])
    s1 = sorted(Counter(uf1.find(x) for x in uf1.p).values(), reverse=True)
    out["groups_top1"] = {"count": len(s1), "sizes_top": s1[:8]}

    # group labels by min-label propagation, written only into the wakee (what BPF could do in
    # ops.runnable): label[wakee] = min(label[wakee], label[waker]); no decay, never splits.
    lab = {}
    same2 = n2 = 0
    for ts, wr, we in seq:
        lw, le = lab.setdefault(wr, wr), lab.setdefault(we, we)
        if ts >= mid:
            n2 += 1
            same2 += lw == le
        if lw < le:
            lab[we] = lw
    final = Counter(lab.values())
    # purity against the strong-edge components: share of labelled nodes whose label's majority
    # component is their own component
    comp_of = {x: uf.find(x) for x in nodes}
    by_label = defaultdict(Counter)
    for t, l in lab.items():
        if t in comp_of:
            by_label[l][comp_of[t]] += 1
    pure = sum(c.most_common(1)[0][1] for c in by_label.values())
    # gated variant: adopt the waker's label only when the waker is the wakee's top-1 slot in a
    # decayed K=4 partner table with score >= 2 wakeups (filters one-off hub wakeups: fork, exit)
    labg = {}
    tables = {}
    same2g = 0
    for ts, wr, we in seq:
        lw, le = labg.setdefault(wr, wr), labg.setdefault(we, we)
        if ts >= mid:
            same2g += lw == le
        ep = ts // WIN_NS
        t = tables.setdefault(we, [ep, {}])
        if t[0] != ep:
            sh = min(ep - t[0], 16)
            t[1] = {x: v >> sh for x, v in t[1].items() if v >> sh}
            t[0] = ep
        sl_ = t[1]
        if wr in sl_:
            sl_[wr] += 256
        else:
            if len(sl_) >= 4:
                del sl_[min(sl_, key=sl_.get)]
            sl_[wr] = 256
        if sl_[wr] >= 512 and sl_[wr] == max(sl_.values()) and lw < le:
            labg[we] = lw
    by_label_g = defaultdict(Counter)
    for t_, l in labg.items():
        if t_ in comp_of:
            by_label_g[l][comp_of[t_]] += 1
    pure_g = sum(c.most_common(1)[0][1] for c in by_label_g.values())
    fg = Counter(labg.values())
    out["label_prop_gated"] = {"labels_final": len(fg), "sizes_top": sorted(fg.values(), reverse=True)[:8],
                               "same_label_share_2nd_half": same2g / n2 if n2 else None,
                               "purity_vs_groups": pure_g / len(comp_of) if comp_of else None}
    out["label_prop"] = {"labels_final": len(final), "sizes_top": sorted(final.values(), reverse=True)[:8],
                         "same_label_share_2nd_half": same2 / n2 if n2 else None,
                         "purity_vs_groups": pure / len(comp_of) if comp_of else None}

    # sync-like and placement
    sync_found = sync_yes = async_long = 0
    plc = Counter()
    plc_top1 = Counter()
    prev_llc_same = prev_n = 0
    wake_by_plc = defaultdict(list)
    top1_of = {we: c.most_common(1)[0][0] for we, c in by_wakee.items()}
    for w in internal:
        ts, wr, we, cpu = w[0], w[1], w[2], w[3]
        s = sl.get(wr)
        if s:
            i = bisect.bisect_right(starts[wr], ts) - 1
            if i >= 0 and s[i][0] <= ts <= s[i][1] + 2000:
                sync_found += 1
                st, en, _, state, _ = s[i]
                if state in ("sleeping", "uninterruptible") and en - ts <= SYNC_NS:
                    sync_yes += 1
                elif en - ts > 1_000_000:
                    async_long += 1
        e = sl.get(we)
        if e and cpu >= 0:
            j = bisect.bisect_left(starts[we], ts)
            if j < len(e) and e[j][0] - ts < 50_000_000:
                p = place(topo, cpu, e[j][2])
                plc[p] += 1
                if top1_of.get(we) == wr:
                    plc_top1[p] += 1
                if e[j][4] is not None:
                    wake_by_plc[p].append(e[j][4])
                if j > 0 and cpu in topo and e[j - 1][2] in topo:
                    prev_n += 1
                    prev_llc_same += topo[cpu][0] == topo[e[j - 1][2]][0]
    out["sync_like"] = {"found": sync_found, "share": sync_yes / sync_found if sync_found else None,
                        "waker_runs_on_1ms_share": async_long / sync_found if sync_found else None}
    n = sum(plc.values())
    out["placement"] = {k: plc[k] / n for k in ("same_cpu", "smt", "same_llc", "other_llc")} if n else {}
    out["placement"]["n"] = n
    n1 = sum(plc_top1.values())
    out["placement_top1_partner"] = {k: plc_top1[k] / n1 for k in ("same_cpu", "smt", "same_llc", "other_llc")} if n1 else {}
    out["waker_llc_eq_wakee_prev_llc"] = prev_llc_same / prev_n if prev_n else None
    out["wake_ns_by_placement"] = {k: {"n": len(v), "p50": pct(v, 50), "p99": pct(v, 99)} for k, v in wake_by_plc.items()}
    # who: top roles (comm) of the heaviest edges
    top_edges = edges.most_common(5)
    out["top_edges"] = [{"waker": comm_of.get(a, "?"), "wakee": comm_of.get(b, "?"), "n": c} for (a, b), c in top_edges]
    return out


# ---------------------------------------------------------------------------- report
def f(x, nd=2, pc=False):
    if x is None:
        return "–"
    if pc:
        return f"{100 * x:.{max(0, nd - 1)}f} %"
    if isinstance(x, float):
        return f"{x:,.{nd}f}".replace(",", " ")
    return f"{x:,}".replace(",", " ")


def report(camp):
    runs = [json.loads(l) for l in open(os.path.join(camp, "runs.jsonl"))]
    rows = defaultdict(list)
    for r in runs:
        a_path = r["base"] + ".omn.d/analysis.json"
        if not os.path.exists(a_path):
            continue
        a = json.load(open(a_path))
        a["_run"] = r
        a["_plain"] = plain_metrics(r)
        a["_omn"] = plain_metrics(r, "omn")
        rows[r["workload"]].append(a)
    summary = {w: v for w, v in rows.items()}
    with open(os.path.join(camp, "summary.json"), "w") as fo:
        json.dump(summary, fo, indent=1, default=str)
    P = print
    P(f"# Phase 13 — wake graph (EEVDF): `{os.path.basename(camp)}`\n")
    P("One row per run (rep). See the header of `wakegraph-report.py` for the definitions.\n")
    P("## Volume, losses, integrity\n")
    P("| workload | rep | duration plain / omn (s) | metric plain / omn | wakeups/s | of which internal task→task | losses wakeup / slices |")
    P("|---|---|---|---|---|---|---|")
    for w, v in rows.items():
        for a in v:
            r = a["_run"]
            lw = a["loss"].get("sched.wakeup", {})
            ls = a["loss"].get("sched.slices", {})
            P(f"| {w} | {r['rep']} | {f(r['wall_s']['plain'],1)} / {f(r['wall_s']['omn'],1)} | {a['_plain']} / {a['_omn']} | "
              f"{f(a.get('wakeups_per_s'),0)} | {f(a.get('task_internal_share'),2,True)} | "
              f"{f(lw.get('dropped'))} / {f(ls.get('dropped'))} (seen {f(lw.get('seen'))} / {f(ls.get('seen'))}) |")
    P("\n## Wakeup context\n")
    P("| workload | rep | task | idle (tid 0) | irq/softirq | distinct edges | active edges /100 ms | new edges/s | distinct wakers per wakee (med / max) |")
    P("|---|---|---|---|---|---|---|---|---|")
    for w, v in rows.items():
        for a in v:
            c = a.get("ctx", {})
            n = max(1, a["wakeups"])
            irq = sum(x for k, x in c.items() if k not in ("task", "idle_task0"))
            dw = a.get("distinct_wakers_per_wakee", {})
            P(f"| {w} | {a['_run']['rep']} | {f(c.get('task',0)/n,2,True)} | {f(c.get('idle_task0',0)/n,2,True)} | {f(irq/n,2,True)} | "
              f"{f(a.get('edges_distinct'))} | {f(a.get('edges_active_per_100ms_mean'),0)} | {f(a.get('new_edges_per_s_after_warmup'),0)} | "
              f"{dw.get('median','–')} / {dw.get('max','–')} |")
    P("\n## Partner predictability\n")
    P("| workload | rep | coverage top1 / top2 / top4 (in-sample) | out-of-sample top1 / top4 | table K=1 / 2 / 4 / 8 (hits) | K=4 top1 | K=4 waker-keyed | Jaccard 100 ms | top1 stable |")
    P("|---|---|---|---|---|---|---|---|---|")
    for w, v in rows.items():
        for a in v:
            ci, co, t = a.get("coverage_in_sample", {}), a.get("coverage_out_of_sample", {}), a.get("table", {})
            P(f"| {w} | {a['_run']['rep']} | {f(ci.get('top1'),2,True)} / {f(ci.get('top2'),2,True)} / {f(ci.get('top4'),2,True)} | "
              f"{f(co.get('top1'),2,True)} / {f(co.get('top4'),2,True)} | "
              + " / ".join(f(t.get(f'K{k}', {}).get('hit'), 2, True) for k in (1, 2, 4, 8))
              + f" | {f(t.get('K4',{}).get('top1'),2,True)} | {f(t.get('K4_waker_keyed',{}).get('hit'),2,True)} | "
              f"{f(a.get('jaccard_100ms'),2)} | {f(a.get('top1_stable_100ms'),2,True)} |")
    P("\n## Groups, synchrony, placement under EEVDF\n")
    P("| workload | rep | groups (count, sizes) | wakeups inside a group | top1 groups | \"sync\" (waker sleeps < 50 µs) | waker keeps running > 1 ms | placement same CPU / SMT / same LLC / other LLC | same, top1 partner | waker LLC = wakee previous LLC |")
    P("|---|---|---|---|---|---|---|---|---|---|")
    for w, v in rows.items():
        for a in v:
            g, s, p, p1 = a.get("groups", {}), a.get("sync_like", {}), a.get("placement", {}), a.get("placement_top1_partner", {})
            pl = lambda d: " / ".join(f(d.get(k), 2, True) for k in ("same_cpu", "smt", "same_llc", "other_llc"))
            P(f"| {w} | {a['_run']['rep']} | {g.get('count','–')} ({','.join(map(str, g.get('sizes_top', [])[:5]))}) | {f(g.get('wakeups_inside_share'),2,True)} | "
              f"{a.get('groups_top1',{}).get('count','–')} | {f(s.get('share'),2,True)} | {f(s.get('waker_runs_on_1ms_share'),2,True)} | {pl(p)} | {pl(p1)} | "
              f"{f(a.get('waker_llc_eq_wakee_prev_llc'),2,True)} |")
    P("\n## Groups by minimum-label propagation (written into the wakee only)\n")
    P("| workload | rep | final labels (sizes) | same-label wakeups (2nd half) | purity vs groups |")
    P("|---|---|---|---|---|")
    for w, v in rows.items():
        for a in v:
            lp = a.get("label_prop", {})
            P(f"| {w} | {a['_run']['rep']} | {lp.get('labels_final','–')} ({','.join(map(str, lp.get('sizes_top', [])[:5]))}) | "
              f"{f(lp.get('same_label_share_2nd_half'),2,True)} | {f(lp.get('purity_vs_groups'),2,True)} |")
    P("\n### Gated variant (stable top1 partner, score >= 2 wakeups, decaying K=4 table)\n")
    P("| workload | rep | final labels (sizes) | same-label wakeups (2nd half) | purity vs groups |")
    P("|---|---|---|---|---|")
    for w, v in rows.items():
        for a in v:
            lp = a.get("label_prop_gated", {})
            P(f"| {w} | {a['_run']['rep']} | {lp.get('labels_final','–')} ({','.join(map(str, lp.get('sizes_top', [])[:5]))}) | "
              f"{f(lp.get('same_label_share_2nd_half'),2,True)} | {f(lp.get('purity_vs_groups'),2,True)} |")
    P("\n## Wakeup wait (omn `wake_ns`) by placement\n")
    P("| workload | rep | same CPU p50/p99 (µs) | SMT | same LLC | other LLC |")
    P("|---|---|---|---|---|---|")
    for w, v in rows.items():
        for a in v:
            wb = a.get("wake_ns_by_placement", {})
            cell = lambda k: (f"{f((wb[k]['p50'] or 0)/1e3,1)} / {f((wb[k]['p99'] or 0)/1e3,1)} (n={wb[k]['n']})" if k in wb and wb[k]['n'] else "–")
            P(f"| {w} | {a['_run']['rep']} | {cell('same_cpu')} | {cell('smt')} | {cell('same_llc')} | {cell('other_llc')} |")
    P("\n## Heaviest edges (rep 1)\n")
    for w, v in rows.items():
        P(f"- **{w}**: " + "; ".join(f"{e['waker']}→{e['wakee']} {e['n']}" for e in v[0].get("top_edges", [])))


def plain_metrics(r, which="plain"):
    """Workload's own metric from its stdout: perf bench total time, synth-load rpc req/s, etc."""
    base = r["base"]
    path = f"{base}.{which}.out"
    try:
        txt = open(path).read()
    except OSError:
        return "–"
    w = r["workload"]
    if w.startswith("hb"):
        for line in txt.splitlines():
            if "Total time:" in line:
                return line.split()[2] + " s"
        return "–"
    if w == "kbuild":
        return f"rc {r['rc'][which]}"
    try:
        d = json.loads(txt)
    except ValueError:
        return "–"
    if d.get("kind") == "rpc":
        lat = d.get("latency") or {}
        return f"{d['totals']['requests_per_s']/1e3:.1f} k req/s p99 {(lat.get('p99_ns') or 0)/1e3:.0f} µs"
    t = d.get("totals", {})
    if d.get("kind") == "pingpong":
        return f"{t.get('roundtrips',0)/ (d['params']['duration_ns']/1e9) /1e3:.1f} k rt/s"
    if d.get("kind") == "io-pipe":
        return f"{t.get('messages',0)} msg"
    return f"{t.get('work_units_per_s',0)/1e3:.0f} k units/s"


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("reduce")
    r.add_argument("dir")
    r.add_argument("--topology", required=True)
    z = sub.add_parser("analyze", help="recompute analysis.json from wake/slices csv.gz")
    z.add_argument("dirs", nargs="+")
    z.add_argument("--topology", required=True)
    p = sub.add_parser("report")
    p.add_argument("dir")
    a = ap.parse_args()
    if a.cmd == "reduce":
        reduce_run(a.dir, a.topology)
    elif a.cmd == "analyze":
        topo = load_topology(a.topology)
        for d in a.dirs:
            meta = json.load(open(os.path.join(d, "meta.json")))
            an = analyze(d, topo, meta)
            with open(os.path.join(d, "analysis.json"), "w") as fo:
                json.dump(an, fo, indent=1)
            print(d, an.get("label_prop"))
    else:
        report(a.dir)


if __name__ == "__main__":
    sys.exit(main())

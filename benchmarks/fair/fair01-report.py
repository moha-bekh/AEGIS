#!/usr/bin/env python3
"""Report of a fair01.py campaign (docs/fair/benchmark-plan.md).

Expected service: generalised processor sharing over the scenario's CPUs (capacity = number of
CPUs in its CPU set), hierarchical weighted water-filling: a task demands at most 1 CPU (a
cpu-load-90 task 0.9), a group at most the sum of its tasks' demands and its cpu.max quota;
weights are the fair-class weights (nice 0 = 1024, 5 = 335, 19 = 15) and cpu.weight. This is the
fairness contract's target (docs/fair/fairness-contract.md), not what sched_ext can represent
(p->scx.weight maps nice 19 to 1/100, i.e. 0.99 % instead of 1.44 % against nice 0).

Per run: share error = max over entity groups of |observed / expected - 1| on the whole window;
normalised Jain index of observed/expected over tasks; window error p99 = 99th percentile over
tasks x windows of |service / expected - 1| (100 ms and 1 s windows); max lag = largest
|cumulative service - expected| of any task (ms of CPU); longest wait = largest increase of a
task's run-queue wait (schedstat run_delay) between two samples (ms). run_delay is updated when the
task gets the CPU, so this is close to the longest single wait, and it can exceed the 100 ms period; work = CPU used / min(capacity, demand). Median
over rounds [min..max].

    python3 benchmarks/fair/fair01-report.py benchmarks/results/<UTC>-fair01
"""
import json
import pathlib
import statistics as st
import sys

W_NICE = {-5: 3121, 0: 1024, 5: 335, 10: 110, 19: 15}


def capacity(cpus, ncpu):
    n = 0
    for part in cpus.split(","):
        a, _, b = part.partition("-")
        n += (int(b) - int(a) + 1) if b else 1
    return min(n, ncpu)


def waterfill(cap, kids):
    """kids: [(weight, demand)] -> allocation list."""
    alloc = [0.0] * len(kids)
    live = [i for i, (w, d) in enumerate(kids) if d > 0 and w > 0]
    while live and cap > 1e-12:
        tw = sum(kids[i][0] for i in live)
        sat = [i for i in live if kids[i][1] - alloc[i] <= cap * kids[i][0] / tw + 1e-12]
        if not sat:
            for i in live:
                alloc[i] += cap * kids[i][0] / tw
            break
        for i in sat:
            cap -= kids[i][1] - alloc[i]
            alloc[i] = kids[i][1]
        live = [i for i in live if i not in sat]
    return alloc


def expected(rec):
    """Expected CPUs per task (list aligned with rec['tasks'])."""
    ents, groups, quota = rec["entities"], rec["groups"], rec["quota"]
    tasks = rec["tasks"]
    cap = capacity(ents[0]["cpus"], rec["ncpu"])
    # tree: node key = tuple path; leaves = task indices
    tree = {}
    for ti, ei in enumerate(tasks):
        path = tuple(ents[ei]["cgroup"])
        for d in range(len(path) + 1):
            tree.setdefault(path[:d], set())
            if d < len(path):
                tree[path[:d]].add(("g", path[:d + 1]))
        tree[path].add(("t", ti))

    def demand(node):
        kind, key = node
        if kind == "t":
            k = ents[tasks[key]]["kind"]
            return int(k[4:]) / 100 if k.startswith("load") else 1.0
        d = sum(demand(c) for c in tree[key])
        q = quota.get("/".join(key))
        return min(d, q) if q else d

    def weight(node):
        kind, key = node
        if kind == "t":
            return W_NICE[ents[tasks[key]]["nice"]]
        return groups.get("/".join(key), 100)

    out = [0.0] * len(tasks)

    def alloc(key, c):
        kids = sorted(tree[key])
        # a group and a task at the same level: tasks weigh by nice, groups by cpu.weight scaled
        # like the kernel (cpu.weight 100 = 1024)
        ws = [weight(k) if k[0] == "t" else weight(k) * 1024 / 100 for k in kids]
        a = waterfill(c, [(w, demand(k)) for w, k in zip(ws, kids)])
        for k, v in zip(kids, a):
            if k[0] == "t":
                out[k[1]] = v
            else:
                alloc(k[1], v)

    alloc((), min(cap, demand(("g", ()))))
    # F6 affinity mix (flat scenarios only): entities confined to fewer CPUs than the machine are
    # capped at their CPU set (max-min fair with nested sets); the rest share what is left.
    sets = {e["cpus"] for e in ents}
    if len(sets) > 1 and not any(e["cgroup"] for e in ents):
        cap = rec["ncpu"]
        conf = [ti for ti, ei in enumerate(tasks) if capacity(ents[ei]["cpus"], rec["ncpu"]) < cap]
        used = 0.0
        for cs in sorted({ents[tasks[ti]]["cpus"] for ti in conf}):
            idx = [ti for ti in conf if ents[tasks[ti]]["cpus"] == cs]
            a = waterfill(capacity(cs, cap), [(weight(("t", ti)), demand(("t", ti))) for ti in idx])
            for ti, v in zip(idx, a):
                out[ti] = v
            used += sum(a)
        rest = [ti for ti in range(len(tasks)) if ti not in conf]
        a = waterfill(cap - used, [(weight(("t", ti)), demand(("t", ti))) for ti in rest])
        for ti, v in zip(rest, a):
            out[ti] = v
        if rest and conf and min(out[ti] for ti in rest) < max(out[ti] for ti in conf):
            # the CPU sets do not bind: one machine-wide water-filling
            a = waterfill(cap, [(weight(("t", ti)), demand(("t", ti))) for ti in range(len(tasks))])
            out = list(a)
    return out, cap


def pct(v, q):
    v = sorted(v)
    return v[min(len(v) - 1, int(q * len(v)))] if v else float("nan")


def metrics(rec):
    exp, cap = expected(rec)
    s = rec["samples"]
    t0, tn = s[0][0], s[-1][0]
    dur = tn - t0
    n = len(rec["tasks"])
    # churn slots are not measured (the pid is the restart loop, see fair01.py)
    ok = [i for i in range(n) if s[0][1][i] and s[-1][1][i]
          and rec["entities"][rec["tasks"][i]]["kind"] != "churn"]
    obs = {i: (s[-1][1][i][0] - s[0][1][i][0]) / 1e9 / dur for i in ok}
    m = {}
    # share error per entity group
    errs = []
    for ei in range(len(rec["entities"])):
        idx = [i for i in ok if rec["tasks"][i] == ei]
        if idx and sum(exp[i] for i in idx) > 0:
            errs.append(abs(sum(obs[i] for i in idx) / sum(exp[i] for i in idx) - 1))
    m["share err %"] = 100 * max(errs) if errs else float("nan")
    x = [obs[i] / exp[i] for i in ok if exp[i] > 0]
    m["Jain (norm.)"] = sum(x) ** 2 / (len(x) * sum(v * v for v in x)) if x else float("nan")
    for w, lab in ((1, "win 100ms err p99 %"), (10, "win 1s err p99 %")):
        e = []
        for a in range(0, len(s) - w, w):
            dt = s[a + w][0] - s[a][0]
            for i in ok:
                if exp[i] > 0 and s[a][1][i] and s[a + w][1][i]:
                    e.append(abs((s[a + w][1][i][0] - s[a][1][i][0]) / 1e9 / (exp[i] * dt) - 1))
        m[lab] = 100 * pct(e, 0.99)
    lag, wmax = 0.0, 0.0
    for i in ok:
        for k in range(1, len(s)):
            if not s[k][1][i]:
                continue
            lag = max(lag, abs((s[k][1][i][0] - s[0][1][i][0]) / 1e9 - exp[i] * (s[k][0] - t0)))
            if s[k - 1][1][i]:
                wmax = max(wmax, (s[k][1][i][1] - s[k - 1][1][i][1]) / 1e9)
    m["max lag ms"] = 1e3 * lag
    m["longest wait ms"] = 1e3 * wmax
    se = sum(exp[i] for i in ok)
    m["work %"] = 100 * sum(obs.values()) / se if se else float("nan")
    if "probe" in rec:
        lat = rec["probe"].get("latency", {})
        if lat:
            m["probe p99 µs"] = lat["p99_ns"] / 1e3
            m["probe p99.9 µs"] = lat["p999_ns"] / 1e3
    return m


def fmt(v):
    if v != v:
        return "–"
    return f"{v:,.0f}" if abs(v) >= 100 else f"{v:.1f}" if abs(v) >= 10 else f"{v:.3f}" if abs(v) < 1 else f"{v:.2f}"


def main():
    d = pathlib.Path(sys.argv[1])
    camp = json.loads((d / "campaign.json").read_text())
    agg = {}
    desc = {}
    for f in sorted((d / "raw").glob("r*-*.json")):
        if f.name.endswith("aegis-stats.json"):
            continue
        rec = json.loads(f.read_text())
        if "samples" not in rec:
            continue
        for k, v in metrics(rec).items():
            agg.setdefault((rec["scenario"], rec["sched"]), {}).setdefault(k, []).append(v)
        desc[rec["scenario"]] = rec
    print(f"# FAIR-01 baseline — {d.name}\n")
    print(f"- commit {camp['commit'][:8]}, kernel {camp['kernel']}, {camp['mode']}, {camp['reps']} rounds of "
          f"{camp['dur_s']} s, sampled every {camp['sample_period_s']} s; median [min..max]")
    if camp.get("aegis_x"):
        print(f"- aegis-x = `{camp['aegis_x']}`")
    print("- expected service: hierarchical weighted water-filling, fair-class weights (see header)\n")
    for sc in camp["scenarios"]:
        rows = [s for s in camp["scheds"] if (sc, s) in agg]
        if not rows:
            continue
        rec = desc[sc]
        exp, cap = expected(rec)
        ent = "; ".join(f"{e['count']}× nice {e['nice']} {e['kind']} cpus {e['cpus']}"
                        + (f" in {'/'.join(e['cgroup'])}" if e["cgroup"] else "") for e in rec["entities"])
        per = {}
        for i, ei in enumerate(rec["tasks"]):
            per.setdefault(ei, exp[i])
        print(f"## {sc}\n\n{ent}. Capacity {cap} CPU; expected per task: "
              + ", ".join(f"{fmt(100 * v)}%" for v in per.values()) + "\n")
        cols = [c for c in agg[(sc, rows[0])]]
        print("| config | " + " | ".join(cols) + " |")
        print("|---|" + "---|" * len(cols))
        for s in rows:
            cells = []
            for c in cols:
                v = agg[(sc, s)].get(c, [])
                if not v:
                    cells.append("–")
                    continue
                cells.append(fmt(st.median(v)) + (f" [{fmt(min(v))}..{fmt(max(v))}]" if len(v) > 1 else ""))
            print(f"| {s} | " + " | ".join(cells) + " |")
        print()


if __name__ == "__main__":
    main()

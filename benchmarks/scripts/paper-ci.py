#!/usr/bin/env python3
"""Paper v1, R2: bootstrap 95% confidence intervals for the headline results.

    benchmarks/scripts/paper-ci.py PHASE06_DIR PHASE09_DIR [--ref eevdf] [--cand aegis,eevdf-tune] [-B 10000]

For each headline measure and each candidate scheduler: the median over rounds with its percentile
bootstrap 95% CI, and the ratio of medians candidate / reference with a paired bootstrap CI
(rounds are resampled as units, since the order is rotated per round and both schedulers ran in the
same round). A ratio whose CI excludes 1 is reported as significant. Seeded, so reruns are
byte-identical. Reads only runs.jsonl and raw/ (same extractors as the report scripts).
"""
import argparse
import importlib.util
import json
import random
import statistics
from pathlib import Path

HERE = Path(__file__).resolve().parent


def mod(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), HERE / f"{name}.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


P6 = mod("phase06-report")
P9 = mod("phase09-report")

# (source, scenario, load or None, metric, label, lower is better)
HEADLINE = [
    ("p06", "S1", "2N", "probe_p999_us", "Probe beside 2N hogs: p99.9 (µs)", True),
    ("p06", "S2", "N", "lat_p99_us", "8 interactive threads + N hogs: p99 (µs)", True),
    ("p06", "S1", "2N", "hog_bogo_per_s", "Hogs' throughput at 2N (bogo/s)", False),
    ("p09", "R1", None, "inter_p99", "Kernel build + interactive: p99 (µs)", True),
    ("p09", "R1", None, "kbuild_s", "Kernel build duration (s)", True),
    ("p09", "R5", None, "messaging_s", "hackbench duration (s)", True),
    ("p09", "R5", None, "probe_p999", "hackbench: probe p99.9 (µs)", True),
    ("p09", "R6", None, "tx_per_s", "SQLite beside 24 hogs (tx/s)", False),
    ("p09", "R7", None, "inter_p99", "Busy desktop: interactive p99 (µs)", True),
    ("p09", "R7", None, "encode_s", "Busy desktop: encode (s)", True),
    ("p09", "R8", None, "rpc_rps", "Client/server R8 (req/s)", False),
    ("p09", "R9", None, "rpc_rps", "RPC chain R9 (req/s)", False),
]


def p06_values(d):
    camp, rows = P6.collect(str(d))
    n = camp.get("nproc") or camp.get("n") or 24
    out = {}
    for src, sc, load, metric, *_ in HEADLINE:
        if src != "p06":
            continue
        lv = {"N": n, "2N": 2 * n}[load]
        for r in rows:
            if r["scenario"] == sc and r["load"] == lv and r["m"].get(metric) is not None:
                out.setdefault((sc, load, metric), {}).setdefault(r["sched"], {})[r["rep"]] = r["m"][metric]
    return out


def p09_values(d):
    out = {}
    for line in (Path(d) / "runs.jsonl").read_text().splitlines():
        r = json.loads(line)
        m = dict(r.get("apps") or {})
        base = r["base"]
        for f in (P9.probe, P9.synth, P9.sqlite, P9.rpc):
            m.update(f(base))
        for src, sc, load, metric, *_ in HEADLINE:
            if src == "p09" and r["scenario"] == sc and m.get(metric) is not None:
                out.setdefault((sc, load, metric), {}).setdefault(r["sched"], {})[r["rep"]] = m[metric]
    return out


def pct(xs, q):
    xs = sorted(xs)
    k = (len(xs) - 1) * q
    lo, hi = int(k), min(int(k) + 1, len(xs) - 1)
    return xs[lo] + (xs[hi] - xs[lo]) * (k - lo)


def boot(ref, cand, B, rng):
    reps = sorted(set(ref) & set(cand))
    med_c, ratio = [], []
    for _ in range(B):
        s = [rng.choice(reps) for _ in reps]
        mc = statistics.median(cand[k] for k in s)
        mr = statistics.median(ref[k] for k in s)
        med_c.append(mc)
        ratio.append(mc / mr if mr else float("nan"))
    return reps, (pct(med_c, 0.025), pct(med_c, 0.975)), (pct(ratio, 0.025), pct(ratio, 0.975))


def fmt(v):
    a = abs(v)
    return f"{v:,.0f}" if a >= 1000 else f"{v:,.1f}" if a >= 10 else f"{v:.2f}"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("p06")
    ap.add_argument("p09")
    ap.add_argument("--ref", default="eevdf")
    ap.add_argument("--cand", default="aegis,eevdf-tune")
    ap.add_argument("-B", type=int, default=10000)
    a = ap.parse_args()
    vals = {**p06_values(a.p06), **p09_values(a.p09)}
    cands = a.cand.split(",")
    print(f"# Paper v1 R2: headline results with bootstrap 95% CIs\n")
    print(f"Sources: `{Path(a.p06).name}`, `{Path(a.p09).name}`. Median over rounds [95% CI]; ratio = "
          f"candidate / {a.ref} (paired bootstrap over rounds, B = {a.B}, seed 1). ✓ = CI excludes 1.\n")
    head = f"| measure | n | {a.ref} | " + " | ".join(f"{c} | {c} / {a.ref}" for c in cands) + " |"
    print(head + "\n|" + "---|" * (3 + 2 * len(cands)))
    for src, sc, load, metric, label, lower in HEADLINE:
        d = vals.get((sc, load, metric), {})
        if a.ref not in d:
            continue
        rng = random.Random(1)
        ref = d[a.ref]
        r_reps, r_ci, _ = boot(ref, ref, a.B, rng)
        cells = [label, str(len(ref)), f"{fmt(statistics.median(ref.values()))} [{fmt(r_ci[0])}..{fmt(r_ci[1])}]"]
        for c in cands:
            if c not in d:
                cells += ["–", "–"]
                continue
            reps, c_ci, q_ci = boot(ref, d[c], a.B, random.Random(1))
            mc = statistics.median(d[c][k] for k in reps)
            mr = statistics.median(ref[k] for k in reps)
            sig = q_ci[1] < 1 or q_ci[0] > 1
            cells += [f"{fmt(mc)} [{fmt(c_ci[0])}..{fmt(c_ci[1])}]",
                      f"×{mc / mr:.3g} [{q_ci[0]:.3g}..{q_ci[1]:.3g}]{' ✓' if sig else ''}"]
        print("| " + " | ".join(cells) + " |")


if __name__ == "__main__":
    main()

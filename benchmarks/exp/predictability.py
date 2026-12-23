#!/usr/bin/env python3
"""EXP-00 offline predictability study on existing taskwin/v2 traces (no new capture).

Usage: predictability.py CAPTURE_DIR [--cond p10] > report.md
Train on round r1, evaluate on round r2 (no trace shared between train and test).

H2 (class transitions): will the task's class change in the next 100 ms window?
  baseline = persistence (never change); model = logistic regression on window features.
H3 (latency onset): will a task with no wakeup in window t wake up in window t+1?
  baseline = base rate; model = logistic regression on the same features.
Metrics: event rate, ROC AUC, precision at 50 % recall, Brier score vs base-rate Brier.
"""
import glob
import json
import os
import sys
from collections import defaultdict

import numpy as np

CLS = ["unknown", "interactive", "sleepy_or_io_like", "mixed", "cpu_bound"]


def load(path):
    tasks = defaultdict(list)
    with open(path) as f:
        for line in f:
            try:
                d = json.loads(line)
            except ValueError:
                continue
            if d.get("type") == "header" or "class" not in d or not d.get("obs_ns"):
                continue
            tasks[d["pid"]].append(d)
    for v in tasks.values():
        v.sort(key=lambda d: d["win_start_ns"])
    return tasks


def feats(d):
    obs = max(d["obs_ns"], 1)
    b = d.get("bursts", {})
    return [
        d["e_cpu"] / 1000, np.log1p(d["e_wake"]), np.log1p(d["e_lburst"]), d["e_blk"] / 1000,
        d["e_dfrac"] / 1000, d["cpu_ns"] / obs, np.log1p(d["wakeups"]),
        np.log1p(b.get("max_ns", 0) / 1000), d["preempt_invol"] / (1 + d["switch_in"]),
        np.log1p(d["migrations"]), d.get("confidence", 0) / 1000,
    ] + [1.0 if d["class"] == c else 0.0 for c in CLS]


def build(paths):
    X2, y2, X3, y3 = [], [], [], []
    for p in paths:
        for seq in load(p).values():
            for a, b in zip(seq, seq[1:]):
                if b["win_start_ns"] - a["win_end_ns"] > 1_000_000:  # not consecutive
                    continue
                f = feats(a)
                if a["class"] != "unknown":  # warm-up exits are trivially predictable
                    X2.append(f); y2.append(int(a["class"] != b["class"]))
                if a["wakeups"] == 0:
                    X3.append(f); y3.append(int(b["wakeups"] > 0))
    return (np.array(X2), np.array(y2)), (np.array(X3), np.array(y3))


def logreg(X, y, it=400, lr=0.5, l2=1e-3):
    mu, sd = X.mean(0), X.std(0) + 1e-9
    Z = np.c_[(X - mu) / sd, np.ones(len(X))]
    w = np.zeros(Z.shape[1])
    pos = max(y.mean(), 1e-6)
    sw = np.where(y == 1, 0.5 / pos, 0.5 / max(1 - pos, 1e-6))  # balanced
    for _ in range(it):
        p = 1 / (1 + np.exp(-Z @ w))
        w -= lr * (Z.T @ ((p - y) * sw) / len(y) + l2 * w)
    return lambda Xt: 1 / (1 + np.exp(-np.c_[(Xt - mu) / sd, np.ones(len(Xt))] @ w))


def auc(s, y):
    o = np.argsort(s); r = np.empty(len(s)); r[o] = np.arange(1, len(s) + 1)
    n1 = y.sum(); n0 = len(y) - n1
    return (r[y == 1].sum() - n1 * (n1 + 1) / 2) / max(n1 * n0, 1)


def prec_at_recall(s, y, rec=0.5):
    o = np.argsort(-s); ys = y[o]; tp = np.cumsum(ys)
    k = np.searchsorted(tp, rec * ys.sum())
    return tp[k] / (k + 1) if k < len(ys) else float("nan")


def calib_prob(s_tr, y_tr, nb=20):
    # Histogram calibration of balanced scores (fit on train only)
    edges = np.unique(np.quantile(s_tr, np.linspace(0, 1, nb + 1)))
    idx = np.clip(np.searchsorted(edges, s_tr, side="right") - 1, 0, len(edges) - 2)
    rate = np.array([y_tr[idx == i].mean() if (idx == i).any() else y_tr.mean() for i in range(len(edges) - 1)])
    return lambda s: rate[np.clip(np.searchsorted(edges, s, side="right") - 1, 0, len(edges) - 2)]


def evaluate(name, tr, te):
    (Xa, ya), (Xb, yb) = tr, te
    if len(ya) < 50 or ya.sum() < 5 or len(yb) < 50 or yb.sum() < 5:
        return f"| {name} | {len(yb)} | {yb.mean()*100 if len(yb) else 0:.2f} % | – | – | – | – |"
    m = logreg(Xa, ya); sa, sb = m(Xa), m(Xb)
    cal = calib_prob(sa, ya); pb = cal(sb)
    base = ya.mean()
    brier = np.mean((pb - yb) ** 2); brier0 = np.mean((base - yb) ** 2)
    return (f"| {name} | {len(yb)} | {yb.mean()*100:.2f} % | {auc(sb, yb):.3f} | "
            f"{prec_at_recall(sb, yb)*100:.1f} % | {brier:.4f} | {brier0:.4f} |")


def main():
    d = sys.argv[1]
    cond = sys.argv[sys.argv.index("--cond") + 1] if "--cond" in sys.argv else "p10"
    loads = sorted({os.path.basename(p).split("-")[1] for p in glob.glob(f"{d}/raw/{cond}-*-r1.taskwin.jsonl")})
    out = [f"# EXP-00 — offline predictability (`{os.path.basename(d)}`, condition `{cond}`)", "",
           "Training on round r1, evaluation on r2. Consecutive 100 ms windows of the same task. H2 excludes windows still `unknown` (end of warm-up, trivial).",
           "Brier: calibrated model score / constant (base rate) score; lower = better.", ""]
    for title, idx in (("H2 — does the class change in the next window?", 0),
                       ("H3 — does a task with no wakeup wake up in the next window?", 1)):
        out += [f"## {title}", "", "| workload | test windows | event rate | AUC | precision at 50% recall | model Brier | constant Brier |",
                "|---|---|---|---|---|---|---|"]
        allA, allB = [], []
        for w in loads:
            A = build(glob.glob(f"{d}/raw/{cond}-{w}-r1.taskwin.jsonl"))[idx]
            B = build(glob.glob(f"{d}/raw/{cond}-{w}-r2.taskwin.jsonl"))[idx]
            allA.append(A); allB.append(B)
            out.append(evaluate(w, A, B))
        cat = lambda L: (np.concatenate([x for x, _ in L if len(x)]), np.concatenate([y for _, y in L if len(y)]))
        out.append(evaluate("**toutes**", cat(allA), cat(allB)))
        out.append("")
    print("\n".join(out))


if __name__ == "__main__":
    main()

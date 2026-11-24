#!/usr/bin/env python3
"""H-B1 (docs/server-00.md §6): can the scheduler infer what a blocked task waits for?

    benchmarks/scripts/serverhb1-report.py RESULTS_DIR [> report.md]

Inputs per capture TAG (serverhb1.sh): TAG.sched.txt (bpftrace: "W ts waker wakee", "B ts tid"
for svc-* threads) and TAG.trace.jsonl (synth-load svc ground truth, every request).

Ground truth: stage s's thread waits for the thread of stage s+1 that served the request, from
its forward (work end) to the reply (fields 2 and 3). The last stage and the clients are not
scored (the clients' tids are not in the trace; the last stage waits only for the lock, whose
holder is not recorded).

Predictors, evaluated at every block of a scored thread inside the traced window:
  mode16    the most frequent waker among the thread's last 16 wakeups
  last      the last waker
  mode16+r  mode16, but only when that waker is not blocked itself at that moment ("B runnable")
A prediction is correct when the thread is inside a wait interval and the predicted thread is
the one it waits for. Precision = correct / predictions made; recall = correct / blocks inside a
wait interval. H-B1 holds for a capture when a predictor reaches 80% precision (ADR 0028);
the verdict is given per capture, since a policy acts only where stages queue (H-B0: under
contention).
"""
import bisect
import json
import sys
from collections import Counter, defaultdict, deque
from pathlib import Path


def load_truth(path):
    """{tid: sorted [(start, end, waits_for_tid)]}, the traced window, the scored tids."""
    iv = defaultdict(list)
    lo, hi = None, None
    for line in Path(path).read_text().splitlines():
        r = json.loads(line)
        st = r["stages"]
        for s in range(len(st) - 1):
            tid, _recv, fwd, back, _lw = st[s]
            nxt = st[s + 1][0]
            if fwd and back and back > fwd:
                iv[tid].append((fwd, back, nxt))
                lo = fwd if lo is None else min(lo, fwd)
                hi = back if hi is None else max(hi, back)
    for v in iv.values():
        v.sort()
    return iv, lo, hi


def waiting_for(iv, tid, t):
    """The tid `tid` waits for at time t, or None."""
    v = iv.get(tid)
    if not v:
        return None
    i = bisect.bisect_right(v, (t, float("inf"), 0)) - 1
    # intervals of one thread do not overlap (one request at a time per thread)
    if i >= 0 and v[i][0] <= t < v[i][1]:
        return v[i][2]
    return None


def evaluate(sched_path, iv, lo, hi):
    hist = defaultdict(lambda: deque(maxlen=16))
    blocked = defaultdict(bool)
    preds = ("mode16", "last", "mode16+r")
    made = Counter()
    correct = Counter()
    blocks_in = 0
    blocks = 0
    with open(sched_path) as f:
        for line in f:
            p = line.split()
            if len(p) < 3 or p[0] not in ("W", "B"):
                continue
            t = int(p[1])
            if p[0] == "W":
                if len(p) < 4:
                    continue
                w, a = int(p[2]), int(p[3])
                blocked[a] = False
                if w and w != a:
                    hist[a].append(w)
                continue
            a = int(p[2])
            blocked[a] = True
            if a not in iv or not (lo <= t <= hi):
                continue
            blocks += 1
            truth = waiting_for(iv, a, t)
            if truth is not None:
                blocks_in += 1
            h = hist[a]
            if not h:
                continue
            m = Counter(h).most_common(1)[0][0]
            guess = {"mode16": m, "last": h[-1], "mode16+r": None if blocked[m] else m}
            for k in preds:
                g = guess[k]
                if g is None:
                    continue
                made[k] += 1
                if truth is not None and g == truth:
                    correct[k] += 1
    rows = []
    for k in preds:
        prec = 100.0 * correct[k] / made[k] if made[k] else 0.0
        rec = 100.0 * correct[k] / blocks_in if blocks_in else 0.0
        rows.append((k, made[k], correct[k], prec, rec))
    return blocks, blocks_in, rows


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    d = Path(sys.argv[1])
    print(f"# H-B1 — waits-for inference against ground truth ({d.name})\n")
    print("| capture | blocks scored | inside a wait | predictor | predictions | correct | precision | recall |")
    print("|---|---:|---:|---|---:|---:|---:|---:|")
    verdicts = []
    for tr in sorted(d.glob("*.trace.jsonl")):
        tag = tr.name[: -len(".trace.jsonl")]
        iv, lo, hi = load_truth(tr)
        if lo is None:
            continue
        blocks, inside, rows = evaluate(d / f"{tag}.sched.txt", iv, lo, hi)
        b = max(rows, key=lambda r: r[3])
        verdicts.append((tag, b[0], b[3], b[4]))
        for k, n, c, prec, rec in rows:
            print(f"| {tag} | {blocks} | {inside} ({100.0 * inside / max(blocks, 1):.0f}%) | {k} | {n} | {c} | {prec:.1f}% | {rec:.1f}% |")
    print()
    for tag, k, prec, rec in verdicts:
        print(f"- {tag}: H-B1 {'holds' if prec >= 80.0 else 'refuted'} (best: {k}, precision {prec:.1f}%, recall {rec:.1f}%)")


if __name__ == "__main__":
    main()

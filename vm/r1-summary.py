#!/usr/bin/env python3
"""Paper v1, R1: summary of one paper-r1.sh archive (vm/bundle/paper-r1.sh).

    vm/r1-summary.py aegis-r1-<host>-<UTC>.tar.gz | DIR  [> summary.md]

Median [min..max] over rounds per configuration and measure; Δ = change of the median against
eevdf; ratio = eevdf / config for latencies (higher = better), config / eevdf for throughputs.
"""
import json
import statistics
import sys
import tarfile
import tempfile
from collections import defaultdict
from pathlib import Path


def jload(p):
    try:
        return json.loads(Path(p).read_text())
    except (OSError, ValueError):
        return None


def probe(p, q):
    d = jload(p)
    return d["latency"][q] / 1e3 if d and "latency" in d else None


def synth_p99(p):
    d = jload(p)
    if not d or not d.get("threads"):
        return None
    v = [t["wake_latency"]["p99_ns"] for t in d["threads"] if t.get("wake_latency")]
    return statistics.median(v) / 1e3 if v else None


def pingpong_rate(p):
    d = jload(p)
    if not d or not d.get("threads"):
        return None
    dur = (d["end_ns"] - d["start_ns"]) / 1e9
    return sum(t["bursts"] for t in d["threads"] if t.get("role") == "ping") / dur


def svc_rate(p):
    d = jload(p)
    return d["totals"]["requests_per_s"] if d and d.get("totals") else None


MEASURES = [  # key, label, file suffix, extractor, lower is better
    ("P2N_p999", "probe + 2N hogs: p99.9 (µs)", "P2N.probe.json", lambda p: probe(p, "p999_ns"), True),
    ("P2N_p99", "probe + 2N hogs: p99 (µs)", "P2N.probe.json", lambda p: probe(p, "p99_ns"), True),
    ("I8N_p99", "8 interactive + N hogs: p99 (µs)", "I8N.synth.json", synth_p99, True),
    ("PP_rate", "ping-pong: round trips/s", "PP.pp.json", pingpong_rate, False),
    ("PP_p999", "ping-pong: probe p99.9 (µs)", "PP.probe.json", lambda p: probe(p, "p999_ns"), True),
    ("SVC_rate", "client/server: requests/s", "SVC.svc.json", svc_rate, False),
    ("CMP_p99", "kernel build + 8 interactive: p99 (µs)", "CMP.synth.json", synth_p99, True),
]


def fmt(v):
    if v is None:
        return "–"
    a = abs(v)
    return f"{v:,.0f}" if a >= 100 else f"{v:.1f}" if a >= 10 else f"{v:.2f}"


def main():
    src = Path(sys.argv[1])
    if src.is_file():
        tmp = tempfile.mkdtemp()
        with tarfile.open(src) as t:
            t.extractall(tmp, filter="data")
        src = Path(tmp) / "out-r1"
    facts = dict(l.split("=", 1) for l in (src / "facts.env").read_text().splitlines() if "=" in l)
    cfgs = facts["configs"].split()
    rounds = int(facts["rounds"])
    data = defaultdict(lambda: defaultdict(list))
    for rep in range(1, rounds + 1):
        for c in cfgs:
            for key, _, suf, fn, _ in MEASURES:
                v = fn(src / "raw" / f"r{rep}-{c}-{suf}")
                if v is not None:
                    data[key][c].append(v)
    print(f"# R1 — {facts.get('host')} ({facts.get('cpu_model') or facts.get('Model_name', '?')})\n")
    print(f"{facts.get('os')}, kernel {facts.get('kernel')}, {facts.get('arch')}, {facts.get('nproc')} CPUs, "
          f"virt {facts.get('virt')}, mode {facts.get('mode')}, {rounds} rounds × {facts.get('duration_s')} s, "
          f"bundle {facts.get('bundle_commit')}, governor {facts.get('governor')}. Median [min..max]; Δ vs eevdf.\n")
    print("| measure | " + " | ".join(cfgs) + " |\n|---|" + "---|" * len(cfgs))
    for key, label, _, _, lower in MEASURES:
        row = data.get(key)
        if not row:
            continue
        ref = statistics.median(row["eevdf"]) if row.get("eevdf") else None
        cells = []
        for c in cfgs:
            v = row.get(c)
            if not v:
                cells.append("–")
                continue
            m = statistics.median(v)
            cell = f"{fmt(m)} [{fmt(min(v))}..{fmt(max(v))}]"
            if ref and c != "eevdf":
                r = ref / m if lower else m / ref
                cell += f" (×{r:.2f})" if lower else f" ({100 * (m - ref) / ref:+.1f} %)"
            cells.append(cell)
        print(f"| {label} | " + " | ".join(cells) + " |")
    st = (src / "status.tsv").read_text().strip()
    print("\n## Status\n\n```\n" + st + "\n" + f"sched_ext_state_end={facts.get('sched_ext_state_end')}\n```")


if __name__ == "__main__":
    main()

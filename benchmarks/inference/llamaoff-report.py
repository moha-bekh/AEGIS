#!/usr/bin/env python3
"""Report of a llamaoff.sh campaign (llama.cpp, partial GPU offload, CPU threads critical).

Per load and configuration, median over rounds [min..max]: decode tokens/s under load (mean of
the llama-bench repetitions that ended while the hogs still ran: the hogs stop at a fixed timeout,
and a repetition that outlives them measures an idle machine), the number of such repetitions,
the slowest repetition's tokens/s, wall time of the bench step, wakeup probe p99 / p99.9 (median of the
20 s windows), background hog bogo ops/s. Delta vs EEVDF of the same load, on the median.

    python3 benchmarks/inference/llamaoff-report.py benchmarks/results/<UTC>-llamaoff
"""
import json
import pathlib
import statistics as st
import sys


def run_metrics(raw, r):
    m, tag = {}, r["tag"]
    b = raw / f"{tag}.bench.jsonl"
    if b.exists():
        recs = [json.loads(x) for x in b.read_text().splitlines() if x.strip().startswith("{")]
        # end of the load: recorded by the script (hogs_t1), else start + 3 s settle + 900 s timeout
        end = r.get("hogs_t1") or (r["t0"] - 3 + 900 if r["load"] != "none" else None)
        ok, n_all, t = [], 0, r["t1"]
        for rec in reversed(recs):  # anchor on the end of the step: sample i ends at t1 - later samples
            for ns, ts in reversed(list(zip(rec["samples_ns"], rec["samples_ts"]))):
                n_all += 1
                if end is None or t <= end:
                    ok.append(ts)
                t -= ns / 1e9
        if ok:
            m["decode tok/s"] = st.mean(ok)
            m["worst rep tok/s"] = min(ok)
        m["reps under load"] = len(ok)
        m["reps total"] = n_all
    m["step s"] = r["t1"] - r["t0"]
    pj = raw / f"{tag}.probe.jsonl"
    if pj.exists():
        w = [json.loads(x)["probe"]["latency"] for x in pj.read_text().splitlines() if x.strip()]
        if w:
            m["probe p99 µs"] = st.median(x["p99_ns"] for x in w) / 1e3
            m["probe p99.9 µs"] = st.median(x["p999_ns"] for x in w) / 1e3
    hl = raw / f"{tag}.hogs.log"
    if hl.exists():
        for line in hl.read_text().splitlines():
            t = line.split()
            if len(t) >= 9 and t[3] == "cpu" and t[4].isdigit():
                m["hogs ops/s"] = float(t[8])
    return m


def fmt(v):
    return f"{v:,.0f}" if abs(v) >= 1000 else f"{v:.1f}" if abs(v) >= 10 else f"{v:.2f}"


def main():
    d = pathlib.Path(sys.argv[1])
    camp = json.loads((d / "campaign.json").read_text())
    runs = [json.loads(x) for x in (d / "runs.jsonl").read_text().splitlines() if x.strip()]
    agg = {}
    for r in runs:
        if r["rc"] != 0:
            continue
        for k, v in run_metrics(d / "raw", r).items():
            agg.setdefault((r["load"], r["sched"]), {}).setdefault(k, []).append(v)
    cols = ["decode tok/s", "worst rep tok/s", "reps under load", "step s", "probe p99 µs", "probe p99.9 µs", "hogs ops/s"]
    print(f"# llama.cpp partial offload — {d.name}\n")
    print(f"- commit {camp['commit'][:8]}, kernel {camp['kernel']}, GPU {camp['gpu']}, {camp['mode']}")
    print(f"- {pathlib.Path(camp['model']).name}, -ngl {camp['ngl']} (of 36 layers), -t {camp['threads']}, "
          f"{camp['bench']}, {camp['rounds']} rounds; median [min..max], delta vs EEVDF\n")
    failed = [r["tag"] for r in runs if r["rc"] != 0]
    if failed:
        print(f"- failed steps (excluded): {', '.join(failed)}\n")
    for load in camp["loads"]:
        rows = [s for s in camp["scheds"] if (load, s) in agg]
        if not rows:
            continue
        used = [c for c in cols if any(c in agg[(load, s)] for s in rows)]
        print(f"## Load: {load}\n")
        print("| config | n | " + " | ".join(used) + " |")
        print("|---|---|" + "---|" * len(used))
        ref = agg.get((load, "eevdf"), {})
        for s in rows:
            a = agg[(load, s)]
            cells = []
            for c in used:
                v = a.get(c)
                if not v:
                    cells.append("–")
                    continue
                med = st.median(v)
                txt = fmt(med) + (f" [{fmt(min(v))}..{fmt(max(v))}]" if len(v) > 1 else "")
                if s != "eevdf" and ref.get(c):
                    r0 = st.median(ref[c])
                    if r0:
                        txt += f" ({(med / r0 - 1) * 100:+.0f}%)"
                cells.append(txt)
            print(f"| {s} | {len(a.get('step s', []))} | " + " | ".join(cells) + " |")
        print()
    print("Higher is better for decode tok/s and hogs ops/s; lower for step time and probe latency.\n"
          "decode tok/s counts only the repetitions that ended while the load ran ('reps under load',\n"
          "out of the step's total); a step with none under load shows –.")


if __name__ == "__main__":
    main()

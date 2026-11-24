#!/usr/bin/env python3
"""INF-03 report: per scenario and configuration, median over rounds, change vs eevdf, and paired
per-round ratios (each round runs every configuration with the same prompts)."""
import json
import pathlib
import re
import statistics
import sys

d = pathlib.Path(sys.argv[1])
camp = json.loads((d / "campaign.json").read_text())
runs = [json.loads(l) for l in (d / "runs.jsonl").read_text().splitlines() if l.strip()]
METRICS = [  # (key in vllm bench serve JSON, label, higher is better)
    ("hog_ops_per_s", "hogs bogo ops/s", True), ("kbuild_obj_per_s", "kernel build objects/s", True),
    ("output_throughput", "output tokens/s", True),
    ("median_ttft_ms", "TTFT p50 (ms)", False), ("p99_ttft_ms", "TTFT p99 (ms)", False),
    ("median_tpot_ms", "TPOT p50 (ms)", False), ("p99_tpot_ms", "TPOT p99 (ms)", False),
    ("median_itl_ms", "ITL p50 (ms)", False), ("p99_itl_ms", "ITL p99 (ms)", False),
    ("median_e2el_ms", "E2E p50 (ms)", False), ("p99_e2el_ms", "E2E p99 (ms)", False),
    # --omn (independent, omniscient): engine-core process and GPU over the bench window
    ("omn_eng_rq_mean_us", "omn: engine run-queue wait, mean (µs)", False),
    ("omn_eng_rq_p99_us", "omn: engine run-queue wait p99 ≤ (µs, log2 bucket)", False),
    ("omn_eng_mig_per_s", "omn: engine migrations/s", False),
    ("omn_gpu_busy_pct", "omn: GPU busy (%)", True), ("omn_gpu_w", "omn: GPU power (W)", False),
    ("omn_gpu_mj_per_tok", "omn: GPU energy per output token (mJ)", False),
    ("omn_gpu_mhz", "omn: GPU clock (MHz)", True), ("omn_gpu_throttle_pct", "omn: GPU clocks held down (%)", False),
    ("omn_gpu_act_s", "omn: GPU serving phase (s)", False),
    ("omn_gpu_act_w", "omn: GPU power, serving phase (W)", False),
    ("omn_gpu_act_mj_per_tok", "omn: GPU energy per output token, serving phase (mJ)", False),
    ("omn_gpu_temp_c", "omn: GPU temperature (°C)", False), ("omn_cpu_pkg_w", "omn: CPU package power (W)", False),
]


def omn_metrics(path, res_json):
    """Metrics from raw/<tag>.omn.d/results.json (inf03.sh --omn)."""
    try:
        d = json.loads(path.read_text())
    except (OSError, ValueError):
        return {}
    R = {r["label"]: r for r in d.get("results", [])}
    out = {}
    obs = next((r.get("observed_ns") for r in R.values() if r.get("observed_ns")), None)
    obs_s = obs / 1e9 if obs else None

    def series(lab):
        return [x for o in R.get(lab, {}).get("outputs", []) if o.get("emit") == "summary" for x in o.get("series", [])]

    def hist(lab):
        return [b for o in R.get(lab, {}).get("outputs", []) if o.get("emit") == "hist" for x in o.get("series", []) for b in x.get("buckets", [])]
    for lab, key in (("eng_rq", "omn_eng_rq_mean_us"), ("srv_rq", "omn_srv_rq_mean_us")):
        f = R.get(lab, {}).get("fields") or {}
        if f.get("waits"):
            out[key] = f.get("wait_mean_ns", 0) / 1e3
    b = sorted(hist("eng_rq"), key=lambda x: x["low"])
    tot = sum(x["count"] for x in b)
    if tot:
        acc = 0
        for x in b:
            acc += x["count"]
            if acc >= 0.99 * tot:
                out["omn_eng_rq_p99_us"] = x["high"] / 1e3
                break
    if obs_s:
        mig = sum(x.get("total", 0) for x in series("eng_mig"))
        out["omn_eng_mig_per_s"] = mig / obs_s
        e = sum(x.get("total", 0) for x in series("energy"))
        if e:
            out["omn_cpu_pkg_w"] = e / obs_s
    m = lambda lab: (series(lab) or [{}])[0].get("mean")
    if m("gpu_engine_busy") is not None:
        out["omn_gpu_busy_pct"] = 100 * m("gpu_engine_busy")
    # gpu.power polls the device's cumulative energy counter (joules since the window opened): the
    # last reading is the window's energy
    gj = (series("gpu_power") or [{}])[0].get("last")
    if gj is not None and obs_s:
        out["omn_gpu_w"] = gj / obs_s
        tok = res_json.get("total_output_tokens")
        if tok:
            out["omn_gpu_mj_per_tok"] = 1000 * gj / tok
    # Serving phase alone (timelines, inf03.sh after 2026-11-21): the window also holds the client's
    # start-up, tens of seconds under CPU hogs with the GPU idle, which dilutes the whole-window
    # figures by a different amount per configuration. Phase = first to last poll that found the
    # GPU busy (>= 2 %), opened by one poll, ignoring the first 2 s (NVML utilization averages the
    # past ~1 s, so the first polls still see the previous bench; the client's start-up is >= 8 s); energy = the cumulative counter interpolated at both ends.
    def tl(lab):
        for o in R.get(lab, {}).get("outputs", []):
            if o.get("emit") == "timeline" and o.get("series"):
                t0 = o.get("first_ts_ns", 0)
                return [((t0 + p["offset_ns"]) / 1e9, p["value"]) for p in o["series"][0].get("points", [])]
        return None
    busy, pw = tl("gpu_engine_busy"), tl("gpu_power")
    if busy and pw and len(pw) > 1:
        act = [t for t, v in busy if v >= 0.02 and t >= busy[0][0] + 2]
        if act:
            a, b = act[0] - 0.5, act[-1]

            def at(t):
                if t <= pw[0][0]:
                    return pw[0][1]
                for (t1, v1), (t2, v2) in zip(pw, pw[1:]):
                    if t1 <= t <= t2:
                        return v1 + (v2 - v1) * (t - t1) / (t2 - t1) if t2 > t1 else v2
                return pw[-1][1]
            ej = at(b) - at(a)
            out["omn_gpu_act_s"] = b - a
            out["omn_gpu_act_w"] = ej / (b - a)
            tok = res_json.get("total_output_tokens")
            if tok:
                out["omn_gpu_act_mj_per_tok"] = 1000 * ej / tok
    if m("gpu_freq") is not None:
        out["omn_gpu_mhz"] = m("gpu_freq") / 1e6
    if m("gpu_throttle") is not None:
        out["omn_gpu_throttle_pct"] = 100 * m("gpu_throttle")
    if m("gpu_temp") is not None:
        out["omn_gpu_temp_c"] = m("gpu_temp")
    return out
val = {}  # (sched, scenario, round) -> result JSON
for r in runs:
    f = d / "raw" / f"r{r['round']}-{r['sched']}-{r['scenario']}.json"
    if r["rc"] == 0 and f.exists():
        val[(r["sched"], r["scenario"], r["round"])] = json.loads(f.read_text())
    h = d / "raw" / f"r{r['round']}-{r['sched']}-{r['scenario']}.hogs.log"
    m = h.exists() and re.search(r"metrc:.*\] cpu\s+\d+\s+[\d.]+\s+[\d.]+\s+[\d.]+\s+([\d.]+)", h.read_text())
    if m and (r["sched"], r["scenario"], r["round"]) in val:
        val[(r["sched"], r["scenario"], r["round"])]["hog_ops_per_s"] = float(m.group(1))
    om = d / "raw" / f"r{r['round']}-{r['sched']}-{r['scenario']}.omn.d" / "results.json"
    if om.exists() and (r["sched"], r["scenario"], r["round"]) in val:
        val[(r["sched"], r["scenario"], r["round"])].update(omn_metrics(om, val[(r["sched"], r["scenario"], r["round"])]))
    kw = d / "raw" / f"r{r['round']}-{r['sched']}-{r['scenario']}.kbuild.work"
    if kw.exists() and (r["sched"], r["scenario"], r["round"]) in val:
        val[(r["sched"], r["scenario"], r["round"])]["kbuild_obj_per_s"] = float(kw.read_text().split()[-1])
scheds, scen = camp["scheds"], camp["scenarios"]
print(f"# INF-03 — `{d.name}`\n")
print(f"Model `{camp['model']}` ({camp['dtype']}, prefix caching off), vLLM {camp['vllm']}, {camp['gpu']}, "
      f"kernel {camp['kernel']}, commit `{camp['commit'][:8]}` (scheduler tree dirty files: "
      f"{camp.get('scheduler_tree_dirty_files', '?')}), Aegis args `{camp['aegis_args'] or 'defaults'}`. Load "
      f"{camp['load']['num_prompts']} requests, {camp['load']['input_len']}/{camp['load']['output_len']} tokens, "
      f"Poisson {camp['load']['request_rate']} req/s; {camp['runs']} rounds; {camp['policy']}.\n")
print("Median over rounds; in brackets the median of the paired per-round ratios vs eevdf "
      "(< 1 is better for latencies, > 1 for throughput).\n")
for s in scen:
    print(f"## {s}\n")
    print("| metric | " + " | ".join(scheds) + " |")
    print("|---|" + "---|" * len(scheds))
    for k, lab, _ in METRICS:
        cells = []
        for c in scheds:
            v = [x[k] for (cc, ss, _), x in val.items() if cc == c and ss == s and k in x]
            if not v:
                cells.append("—")
                continue
            cell = f"{statistics.median(v):.3g}"
            if c != "eevdf":
                rat = [val[(c, s, r)][k] / val[("eevdf", s, r)][k] for (cc, ss, r) in val
                       if cc == c and ss == s and k in val[(c, s, r)] and ("eevdf", s, r) in val and val[("eevdf", s, r)].get(k)]
                if rat:
                    cell += f" [×{statistics.median(rat):.2f}]"
            cells.append(cell)
        print(f"| {lab} | " + " | ".join(cells) + " |")
    print()
fails = [r for r in runs if r["rc"] != 0]
off = [r for r in runs if not r["sched"].startswith("eevdf") and r.get("sched_ext") != "enabled"]
print(f"Runs with a non-zero exit: {len(fails)}; Aegis runs that ended with sched_ext not enabled: {len(off)}.")
ej = d / "ejections.txt"
print(f"Abnormal scheduler stops: {ej.read_text().strip() if ej.exists() else 'none'}.")

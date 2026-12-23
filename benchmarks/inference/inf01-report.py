#!/usr/bin/env python3
"""INF-01 report: per scenario, median and spread of each metric over rounds, plus noise (CV)."""
import json
import pathlib
import statistics
import sys

d = pathlib.Path(sys.argv[1])
camp = json.loads((d / "campaign.json").read_text())
runs = [json.loads(l) for l in (d / "runs.jsonl").read_text().splitlines() if l.strip()]
METRICS = [  # (key in vllm bench serve JSON, label)
    ("request_throughput", "requests/s"), ("output_throughput", "output tokens/s"),
    ("median_ttft_ms", "TTFT p50 (ms)"), ("p99_ttft_ms", "TTFT p99 (ms)"),
    ("median_tpot_ms", "TPOT p50 (ms)"), ("p99_tpot_ms", "TPOT p99 (ms)"),
    ("median_itl_ms", "ITL p50 (ms)"), ("p99_itl_ms", "ITL p99 (ms)"),
    ("median_e2el_ms", "E2E p50 (ms)"), ("p99_e2el_ms", "E2E p99 (ms)"),
]
by = {}
for r in runs:
    if r["rc"] != 0:
        continue
    f = d / "raw" / f"r{r['round']}-{r['scenario']}.json"
    if f.exists():
        by.setdefault(r["scenario"], []).append(json.loads(f.read_text()))
scen = camp["scenarios"]
print(f"# INF-01 — `{d.name}`\n")
print(f"Model `{camp['model']}` ({camp['dtype']}), vLLM {camp['vllm']}, torch {camp['torch']}, {camp['gpu']}, "
      f"kernel {camp['kernel']}, scheduler EEVDF. Load: {camp['load']['num_prompts']} requests, "
      f"input {camp['load']['input_len']} / output {camp['load']['output_len']} tokens, Poisson "
      f"{camp['load']['request_rate']} req/s. Rounds per scenario: "
      + ", ".join(f"{s} {len(by.get(s, []))}" for s in scen) + ".\n")
print("Median [min..max] over rounds; CV = stdev / mean over rounds (the run-to-run noise).\n")
print("| metric | " + " | ".join(scen) + " |")
print("|---|" + "---|" * len(scen))
for k, lab in METRICS:
    cells = []
    for s in scen:
        v = [x[k] for x in by.get(s, []) if k in x]
        if not v:
            cells.append("—")
            continue
        m = statistics.median(v)
        cv = statistics.stdev(v) / statistics.mean(v) * 100 if len(v) > 1 and statistics.mean(v) else 0
        cells.append(f"{m:.3g} [{min(v):.3g}..{max(v):.3g}] CV {cv:.1f}%")
    print(f"| {lab} | " + " | ".join(cells) + " |")
fails = [r for r in runs if r["rc"] != 0]
print(f"\nRuns with a non-zero exit: {len(fails)}.")

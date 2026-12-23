#!/usr/bin/env python3
"""Phase 15 go criterion (docs/phase-15.md §10) on `aegis-analyze learn --json` outputs.

Usage: go-check.py OUT.json [...]
Per held-out workload (LOWO): tree.missed <= rule.missed and tree.harmful <= rule.harmful,
with at least one workload strictly fewer missed; pooled flips (hogs excluded) <= rule * 1.10.
Prints one verdict line per file plus the workloads that fail.
"""
import json
import sys

for path in sys.argv[1:]:
    js = json.load(open(path))
    fails, better = [], 0
    for g, v in sorted(js["lowo_per_group"].items()):
        r, t = v["rule"], v["tree"]
        bad = []
        if t["missed"] > r["missed"]:
            bad.append(f"missed {r['missed']}->{t['missed']}")
        if t["harmful"] > r["harmful"]:
            bad.append(f"harmful {r['harmful']}->{t['harmful']}")
        if bad:
            fails.append(f"{g}: " + ", ".join(bad))
        elif t["missed"] < r["missed"]:
            better += 1
    nh = js["lowo_no_hogs"]
    rf, tf = nh["rule"]["flips"], nh["tree"]["flips"]
    flips_ok = tf <= rf * 1.10
    go = not fails and better > 0 and flips_ok
    print(f"{path}: {'GO' if go else 'NO-GO'}  workloads better={better} failing={len(fails)} "
          f"flips {rf}->{tf} ({'ok' if flips_ok else '> +10%'})")
    for f in fails:
        print("   " + f)

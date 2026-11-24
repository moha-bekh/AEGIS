#!/usr/bin/env bash
# Phase 15: offline variants on a dataset list (unprivileged, analysis only).
#   DEVLOCK_AGENT=x scripts/devlock.sh build -- benchmarks/phase15/run-variants.sh LIST TAG
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"; cd "$ROOT"
L="$1"; T="$2"; O=benchmarks/phase15/out; mkdir -p "$O"; X=target/release/aegis-analyze
run() { local n="$1"; shift; "$X" learn --taskwin-list "$L" --json "$O/$T-$n.json" "$@" >"$O/$T-$n.txt" 2>&1 || echo "rc=$? $n" >>"$O/$T-$n.txt"; }
run all      --depth 4
run burst    --depth 4 --features e_wake,e_lburst,x_wake,x_lburst,long_pm
run arbit    --depth 4 --features rule_lat,rule_cpu,x_cpu,x_wake,x_lburst,x_blk,long_pm
run arbit-mc2 --depth 4 --features rule_lat,rule_cpu,x_cpu,x_wake,x_lburst,x_blk,long_pm --miss-cost 2
run burst-ml --depth 5 --min-leaf 0.002 --features e_wake,e_lburst,x_wake,x_lburst,long_pm
run arbroot   --depth 4 --root rule_lat --features x_cpu,x_wake,x_lburst,x_blk,long_pm
run arbroot-e --depth 4 --root rule_lat --features e_cpu,e_wake,e_lburst,e_blk,e_dfrac,x_cpu,x_wake,x_lburst,x_blk,long_pm
run arbroot-b --depth 4 --root rule_lat --features x_wake,x_lburst,long_pm

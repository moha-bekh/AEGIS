#!/usr/bin/env bash
# Refusal matrix: every dangerous configuration we can exercise WITHOUT privileges must be
# rejected before anything is loaded. Runtime-only refusals (sched_ext already enabled,
# post-attach switch_all != 0, partial-mode violation) are listed in docs/phase-01-audit.md.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT"
A=target/release/aegis-sched
SP="$(mktemp -d)"; trap 'rm -rf "$SP"' EXIT
PASS=0; FAIL=0
refuse() { local why="$1"; shift
  if "$@" >/dev/null 2>&1; then echo "FAIL  accepted: $why"; FAIL=$((FAIL+1))
  else echo "ok    refused:  $why"; PASS=$((PASS+1)); fi; }

[[ -x $A ]] || cargo build --release -q -p aegis-sched
# aegis-sched configuration bounds (validated before any BPF object is even opened)
refuse "slice below 50us"                 $A start --dry-run --slice-us 49
refuse "slice above 100ms"                $A start --dry-run --slice-us 100001
refuse "unbounded lifetime (duration 0)"  $A start --dry-run --duration 0
refuse "lifetime above 3600s"             $A start --dry-run --duration 3601
refuse "watchdog below 2000ms"            $A start --dry-run --watchdog-ms 1999
refuse "watchdog above kernel cap 30s"    $A start --dry-run --watchdog-ms 30001
refuse "stats interval below 100ms"       $A start --dry-run --interval-ms 50
refuse "stats interval above duration"    $A start --dry-run --duration 5 --interval-ms 6000
[[ $EUID -ne 0 ]] && refuse "real start without root"  $A start --duration 1
# Phase 14: online self-tuning options
refuse "autotune unknown policy"          $A start --dry-run --autotune random
refuse "autotune with --policy simple"    $A start --dry-run --autotune hill --policy simple
refuse "autotune with --policy simple (no classifier)" $A start --dry-run --autotune bandit --policy simple --no-classify
refuse "autotune window below 2"          $A start --dry-run --autotune hill --autotune-window 1
refuse "autotune window above 60"         $A start --dry-run --autotune hill --autotune-window 61
refuse "autotune slow threshold below 50us" $A start --dry-run --autotune hill --autotune-slow-us 49
refuse "tune --freeze with no run dir"    $A tune --freeze --run-dir "$SP/none"
refuse "tune --freeze and --unfreeze"     $A tune --freeze --unfreeze --run-dir "$SP"
refuse "stop with no loader"              $A stop --run-dir "$SP"
refuse "run without a command"            $A run
# gate-a.sh
refuse "gate-a duration above 30s"        scripts/gate-a.sh --dry-run --duration 31
refuse "gate-a duration below 5s"         scripts/gate-a.sh --dry-run --duration 4
refuse "gate-a unknown scheduler"         scripts/gate-a.sh --dry-run --scheduler simple
refuse "gate-a more than 96 ext hogs"     scripts/gate-a.sh --dry-run --scheduler aegis --ext-hogs 97
[[ $EUID -ne 0 ]] && refuse "gate-a real run without root" scripts/gate-a.sh
# benchmarks
refuse "benchmark expecting aegis while none runs" benchmarks/scripts/baseline.sh --expect-ops aegis --duration 1 --reps 1 --loads 0
refuse "benchmark invalid CPU list"       benchmarks/scripts/baseline.sh --cpus 999 --duration 1 --reps 1 --loads 0
refuse "benchmark unknown policy"         benchmarks/scripts/baseline.sh --policy rt
refuse "phase01 aegis campaign without running aegis" benchmarks/scripts/phase01.sh aegis
refuse "phase01 unknown scenario"         benchmarks/scripts/phase01.sh eevdf --scenario nope
R=benchmarks/results
refuse "verdict on a non-aegis middle campaign" benchmarks/scripts/phase01.sh verdict \
  $R/20261113T090815Z-phase01-fair-other $R/20261113T091244Z-phase01-fair-ext $R/20261113T090815Z-phase01-fair-other
mkdir -p "$SP/x"; cp $R/20261113T091244Z-phase01-fair-ext/summary.json "$SP/x/"
jq '.expected_scheduler="aegis" | .duration_s=99' $R/20261113T091244Z-phase01-fair-ext/workload.json >"$SP/x/workload.json"
refuse "verdict with different workload parameters" benchmarks/scripts/phase01.sh verdict \
  $R/20261113T090815Z-phase01-fair-other "$SP/x" $R/20261113T090815Z-phase01-fair-other
# recovery script
refuse "recover.sh unknown argument"      scripts/recover.sh --force

echo "refusals: ok=$PASS failed=$FAIL"
[[ $FAIL -eq 0 ]]

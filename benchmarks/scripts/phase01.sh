#!/usr/bin/env bash
# Phase 01 benchmark matrix: EEVDF vs Aegis with identical workloads, affinity and parameters.
# Never loads a scheduler itself.
#
#   phase01.sh plan     [--scenario S]   print the ABA procedure and the time it needs
#   phase01.sh eevdf    [--scenario S]   stock fair (EEVDF): probe+hogs SCHED_OTHER       (unprivileged)
#   phase01.sh fallback [--scenario S]   probe+hogs SCHED_EXT, no BPF scheduler -> fair   (unprivileged)
#   phase01.sh aegis    [--scenario S]   probe+hogs SCHED_EXT under the RUNNING aegis scheduler
#   phase01.sh compare DIR...            side-by-side table of summary.json files
#   phase01.sh verdict EEVDF_A AEGIS EEVDF_B   ABA verdict: delta vs mean(A,B), noise band from |A-B|
#
# Scenarios (benchmarks/configs/phase01.conf): all (no pinning, loads 0/12/24/48), ccx0 (CPUs
# 0-2,12-14, loads 0/3/6/12).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=../configs/phase01.conf
source "$ROOT/benchmarks/configs/phase01.conf"
B="$ROOT/benchmarks/scripts/baseline.sh"
CMD="${1:-}"; shift || true
SCEN=all
if [[ "${1:-}" == --scenario ]]; then SCEN="$2"; shift 2; fi
cpus_var="SCENARIO_${SCEN}_CPUS"; loads_var="SCENARIO_${SCEN}_LOADS"
[[ -v "$loads_var" ]] || { echo "unknown scenario '$SCEN' (see phase01.conf)" >&2; exit 2; }
CPUS="${!cpus_var}"; LOADS="${!loads_var}"
common=(--loads "$LOADS" --duration "$DURATION" --reps "$REPS" --period "$PERIOD" --jitter "${JITTER:-0}")
[[ -n "$CPUS" ]] && common+=(--cpus "$CPUS")
nl=$(wc -w <<<"$LOADS"); total=$((nl * REPS * (DURATION + 4)))

case "$CMD" in
  plan)
    echo "scenario=$SCEN cpus=${CPUS:-all} loads=[$LOADS]; one campaign ~ ${total}s"
    echo "ABA procedure per slice (EEVDF before and after bounds the drift):"
    for s in $SLICES_US; do
      echo "  $0 eevdf --scenario $SCEN"
      echo "  sudo $ROOT/target/release/aegis-sched start --duration $((total + 60)) --slice-us $s &   # then wait for 'enabled'"
      echo "  $0 aegis --scenario $SCEN"
      echo "  $0 eevdf --scenario $SCEN"
      echo "  $0 verdict <eevdf-dir-1> <aegis-dir> <eevdf-dir-2>"
    done ;;
  eevdf)    "$B" "${common[@]}" --policy other --tag "phase01-$SCEN-eevdf" ;;
  fallback) "$B" "${common[@]}" --policy ext --tag "phase01-$SCEN-fallback" ;;
  aegis)
    st="/run/aegis-sched/stats.json"
    [[ -r "$st" ]] || { echo "no $st: is aegis-sched running?" >&2; exit 1; }
    jq -e '.running == true' "$st" >/dev/null || { echo "aegis-sched is not running (stats.json says running=false)" >&2; exit 1; }
    lpid=$(jq -r .pid "$st")
    [[ "$(cat /proc/"$lpid"/comm 2>/dev/null)" == aegis-sched ]] || { echo "stale $st: loader pid $lpid is gone (killed?)" >&2; exit 1; }
    slice_us=$(( $(jq -r .config.slice_ns "$st") / 1000 ))
    remaining=$(jq -r '.config.duration - .elapsed_s | floor' "$st")
    (( remaining > total )) || { echo "aegis stops in ${remaining}s but the campaign needs ~${total}s: restart with --duration $((total + 60))" >&2; exit 1; }
    pol=$(jq -r '.config.policy // "simple"' "$st")
    "$B" "${common[@]}" --policy ext --expect-ops aegis --tag "phase01-$SCEN-aegis-$pol-slice${slice_us}us" ;;
  compare)
    [[ $# -ge 1 ]] || { echo "usage: $0 compare DIR..." >&2; exit 2; }
    printf '%-40s %5s %8s %8s %10s %10s %8s %10s\n' run load p50_us p99_us p99.9_us max_us missed bogo_ops/s
    for d in "$@"; do
      jq -r --arg n "$(basename "$d")" '.levels[] | [$n, .load, (.p50_us.median*10|round/10), (.p99_us.median*10|round/10),
        (.p999_us.median|round), (.max_us.median|round), .missed_periods.median, (.stress_bogo_ops_per_s.median // 0 | round)] | @tsv' "$d/summary.json"
    done | sort -t$'\t' -k2,2n -k1,1 | awk -F'\t' '{printf "%-40s %5s %8s %8s %10s %10s %8s %10s\n",$1,$2,$3,$4,$5,$6,$7,$8}' ;;
  verdict)
    [[ $# -eq 3 ]] || { echo "usage: $0 verdict EEVDF_A AEGIS EEVDF_B" >&2; exit 2; }
    A="$1"; X="$2"; Bd="$3"
    key='{loads:.load.levels, duration_s, repetitions, probe:{period:.probe.period, threads:.probe.threads}, cpu_affinity}'
    for d in "$X" "$Bd"; do
      if ! diff <(jq -S "$key" "$A/workload.json") <(jq -S "$key" "$d/workload.json") >/dev/null; then
        echo "workload parameters differ between $A and $d: refusing to compare" >&2; exit 1; fi
    done
    jq -e '.expected_scheduler == "aegis" and .hogs_policy == "ext"' "$X/workload.json" >/dev/null || { echo "$X is not an aegis campaign" >&2; exit 1; }
    for d in "$A" "$Bd"; do
      jq -e '.expected_scheduler == null and .hogs_policy == "other"' "$d/workload.json" >/dev/null || { echo "$d is not an EEVDF (SCHED_OTHER) campaign" >&2; exit 1; }
    done
    # Noise band = max(|A-B| / mean(A,B), worst (max-min)/median across repetitions of A, B
    # and AEGIS, 10%). A delta inside the band is reported as within-noise.
    jq -n -r --slurpfile a "$A/summary.json" --slurpfile x "$X/summary.json" --slurpfile b "$Bd/summary.json" '
      def lv(s; l): s[0].levels[] | select(.load == l);
      def st(s; l; k): (lv(s; l)[k] // {median: 0, min: 0, max: 0}) | {med: (.median // 0), min: (.min // 0), max: (.max // 0)};
      def spread(v): if v.med > 0 then (v.max - v.min) / v.med else 0 end;
      def m(k; l): st($a; l; k) as $ra | st($b; l; k) as $rb | st($x; l; k) as $rx
        | (($ra.med + $rb.med) / 2) as $ref
        | (if $ref > 0 then ((($ra.med - $rb.med) | fabs) / $ref) else 0 end) as $ab
        | ([$ab, spread($ra), spread($rb), spread($rx), 0.10] | max) as $band
        | (if $ref > 0 then (($rx.med - $ref) / $ref) else 0 end) as $d
        | {ref: $ref, aegis: $rx.med, delta_pct: ($d * 100 | round), band_pct: ($band * 100 | round),
           verdict: (if ($d | fabs) <= $band then "within-noise" elif $d < 0 then "lower" else "higher" end)};
      ["load","metric","eevdf_ref","aegis","delta%","noise_band%","verdict"],
      ($a[0].levels[].load as $l
        | (["p50_us", m("p50_us"; $l)], ["p99_us", m("p99_us"; $l)], ["p99.9_us", m("p999_us"; $l)],
           ["bogo_ops/s", m("stress_bogo_ops_per_s"; $l)])
        | [$l, .[0], (.[1].ref*10|round/10), (.[1].aegis*10|round/10), .[1].delta_pct, .[1].band_pct, .[1].verdict])
      | @tsv' | column -t ;;
  *) sed -n '2,15p' "$0"; exit 2 ;;
esac

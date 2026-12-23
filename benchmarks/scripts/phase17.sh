#!/usr/bin/env bash
# Aegis — Phase 17 (energy branch): package energy per unit of work at low load, --pack.
#
#   benchmarks/scripts/phase17.sh [--reps 3] [--scheds eevdf,p10,p17p6,p17p12] [--only E0,E1,E2,E3]
#
# 20 s per scenario, package energy from RAPL (sudoers 52-aegis-rapl), whole machine:
#   E0 idle (nothing started)                                     -> baseline W
#   E1 synth-load interactive, 8 threads                          -> W, wake latency
#   E2 synth-load rpc 4 clients / 1 server, 20 us per request     -> W, J per request, latency
#   E3 synth-load media (2 audio + 1 render)                      -> W, xruns, frame p99
# Schedulers: eevdf; p10 = binary default; p17p6 / p17p12 = p10 + --pack 6 (1 CCX) / 12 (2 CCX).
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SYN="$ROOT/target/release/synth-load"
RAPL=/sys/class/powercap/intel-rapl:0
REPS=3; SCHEDS="eevdf,p10,p17p6,p17p12"; ONLY="E0,E1,E2,E3"; DUR=20
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
for b in "$A" "$SYN"; do [[ -e "$b" ]] || { echo "missing $b" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
sudo -n /usr/bin/cat "$RAPL/energy_uj" >/dev/null || { echo "RAPL not readable (sudoers 52-aegis-rapl)" >&2; exit 1; }
IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra RL <<<"$ONLY"
for s in "${SL[@]}"; do case "$s" in eevdf|p10|p17p6|p17p12|aegis-x) ;; *) echo "unknown scheduler $s" >&2; exit 2 ;; esac; done
energy() { sudo -n /usr/bin/cat "$RAPL/energy_uj"; }
EMAX=$(cat "$RAPL/max_energy_range_uj")
joules() { local d=$(( $2 - $1 )); (( d < 0 )) && d=$(( d + EMAX )); echo "scale=3; $d / 1000000" | bc; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase17"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg scheds "$SCHEDS" --arg only "$ONLY" --argjson reps "$REPS" --argjson dur "$DUR" \
   --arg gov "$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_governor)" \
   --arg epp "$(cat /sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference 2>/dev/null)" \
   '{schema:"aegis.phase17/v1", commit:$c, dirty_files:($d|tonumber), schedulers:($scheds|split(",")),
     scenarios:($only|split(",")), reps:$reps, duration_s:$dur, governor:$gov, epp:$epp,
     energy:"RAPL package energy_uj (whole package, all processes)",
     order:"scheduler order rotated by one position each round"}' >"$OUT/campaign.json"

SPID=""
start_sched() {
  local extra=()
  case "$1" in eevdf) return 0 ;; p10) ;; p17p6) extra=(--pack 6) ;; p17p12) extra=(--pack 12) ;; aegis-x) read -ra extra <<<"${AEGIS_X:-}" ;; esac
  sudo -n "$A" start "${extra[@]}" --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler $1 did not enable" >&2; return 1
}
stop_sched() {
  [[ "$1" == eevdf ]] || sudo -n "$A" stop >/dev/null 2>&1
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() { [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }; }
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM
now() { date +%s.%N; }
record() { jq -nc --arg sched "$1" --argjson rep "$2" --arg sc "$3" --arg base "$4" --argjson apps "$5" \
    '{sched:$sched, rep:$rep, scenario:$sc, base:$base, apps:$apps}' >>"$OUT/runs.jsonl"; }

for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf ]] && PFX=(chrt -e 0)
    sleep 3
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"; e0=$(energy); t0=$(now)
      case $r in
        E0) sleep "$DUR"; rc=0 ;;
        E1) "${PFX[@]}" "$SYN" interactive --threads 8 --duration "${DUR}s" --seed "$rep" --label "$tag-$r" >"$base.synth.json" 2>/dev/null; rc=$? ;;
        E2) "${PFX[@]}" "$SYN" rpc --clients 4 --servers 1 --req-us 20 --duration "${DUR}s" --seed "$rep" --label "$tag-$r" >"$base.rpc.json" 2>/dev/null; rc=$? ;;
        E3) "${PFX[@]}" "$SYN" media --audio 2 --render 1 --duration "${DUR}s" --seed "$rep" --label "$tag-$r" >"$base.media.json" 2>/dev/null; rc=$? ;;
      esac
      e1=$(energy); w=$(echo "$(now) - $t0" | bc)
      record "$s" "$rep" "$r" "$base" "{\"rc\":$rc,\"wall_s\":$w,\"energy_j\":$(joules "$e0" "$e1")}"
      sleep 3
    done
    [[ "$s" != eevdf ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.before-stop.json" 2>/dev/null
    stop_sched "$s"
    [[ "$s" != eevdf ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled after $s" >&2; exit 1; }
  done
done
bad=0
for f in "$OUT"/raw/*.aegis-stats.json; do
  [[ -e "$f" ]] || continue
  k=$(jq -r '.exit.kind_name // "none"' "$f"); [[ "$k" == SCX_EXIT_UNREG* ]] || { echo "$(basename "$f"): $k" >>"$OUT/ejections.txt"; bad=$((bad+1)); }
done
echo "done: $OUT (abnormal stops: $bad)"

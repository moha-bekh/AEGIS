#!/usr/bin/env bash
# Aegis — Phase 32 (energy E1): attribute the low-load energy overhead to mechanisms.
#
#   benchmarks/scripts/phase32-energy.sh [--reps 3] [--variants FILE] [--only E0,E1,E2] [--dur 20]
#
# Same scenarios as Phase 17 (E0 idle, E1 8 interactive threads, E2 light rpc), plus per scenario:
#   turbostat summary (Busy%, Bzy_MHz, C-state residency, IRQ, PkgWatt) and a perf count of
#   wakeups, idle entries and hrtimer expiries (system-wide), so each variant's energy is tied to
#   its wake/idle behaviour. Variants file: one "name<space>flags..." per line, "eevdf" = fair
#   class, "#" comments. Default variants: benchmarks/scripts/phase32-variants.txt.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SYN="$ROOT/target/release/synth-load"
RAPL=/sys/class/powercap/intel-rapl:0
REPS=3; VARF="$ROOT/benchmarks/scripts/phase32-variants.txt"; ONLY="E0,E1,E2"; DUR=20
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --variants) VARF="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    --dur) DUR="$2"; shift 2 ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
for b in "$A" "$SYN" "$VARF"; do [[ -e "$b" ]] || { echo "missing $b" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
sudo -n /usr/bin/cat "$RAPL/energy_uj" >/dev/null || { echo "RAPL not readable" >&2; exit 1; }
sudo -n /usr/bin/turbostat --version >/dev/null 2>&1 || { echo "turbostat not runnable" >&2; exit 1; }

declare -a VN VF
while read -r name rest; do
  [[ -z "$name" || "$name" == \#* ]] && continue
  VN+=("$name"); VF+=("$rest")
done <"$VARF"
(( ${#VN[@]} > 0 )) || { echo "no variants" >&2; exit 1; }
IFS=, read -ra RL <<<"$ONLY"

energy() { sudo -n /usr/bin/cat "$RAPL/energy_uj"; }
EMAX=$(cat "$RAPL/max_energy_range_uj")
joules() { local d=$(( $2 - $1 )); (( d < 0 )) && d=$(( d + EMAX )); echo "scale=3; $d / 1000000" | bc; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase32-energy"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
cp "$VARF" "$OUT/variants.txt"; cp "$0" "$OUT/script.sh"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg only "$ONLY" --argjson reps "$REPS" --argjson dur "$DUR" \
   --arg drv "$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_driver)" \
   --arg gov "$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_governor)" \
   --arg epp "$(cat /sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference 2>/dev/null)" \
   --arg boost "$(cat /sys/devices/system/cpu/cpufreq/boost 2>/dev/null || echo na)" \
   '{schema:"aegis.phase32-energy/v1", commit:$c, dirty_files:($d|tonumber),
     scenarios:($only|split(",")), reps:$reps, duration_s:$dur, driver:$drv, governor:$gov,
     epp:$epp, boost:$boost, mode:"partial (workloads under chrt -e 0)",
     energy:"RAPL package energy_uj (whole package, all processes)",
     order:"variant order rotated by one position each round"}' >"$OUT/campaign.json"

SPID=""
start_sched() { # $1 index, $2 tag
  [[ "${VN[$1]}" == eevdf ]] && return 0
  local extra=(); read -ra extra <<<"${VF[$1]}"
  sudo -n "$A" start "${extra[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "variant ${VN[$1]} did not enable" >&2; return 1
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

for rep in $(seq 1 "$REPS"); do
  n=${#VN[@]}; k=$(( (rep - 1) % n ))
  for j in $(seq 0 $((n - 1))); do
    i=$(( (k + j) % n )); s="${VN[$i]}"; tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$i" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf ]] && PFX=(chrt -e 0)
    sleep 3
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"
      sudo -n /usr/bin/turbostat --quiet --Summary --interval "$DUR" --num_iterations 1 \
        --show Avg_MHz,Busy%,Bzy_MHz,IRQ,POLL%,C1%,C2%,PkgWatt,CorWatt -o "$base.turbostat.txt" 2>/dev/null & TPID=$!
      sudo -n /usr/bin/perf stat -a -x, -o "$base.perf.csv" \
        -e sched:sched_wakeup,power:cpu_idle,timer:hrtimer_expire_entry,irq_vectors:local_timer_entry \
        -- sleep "$DUR" 2>/dev/null & PPID2=$!
      e0=$(energy); t0=$(now)
      case $r in
        E0) sleep "$DUR"; rc=0 ;;
        E1) "${PFX[@]}" "$SYN" interactive --threads 8 --duration "${DUR}s" --seed "$rep" --label "$tag-$r" >"$base.synth.json" 2>/dev/null; rc=$? ;;
        E2) "${PFX[@]}" "$SYN" rpc --clients 4 --servers 1 --req-us 20 --duration "${DUR}s" --seed "$rep" --label "$tag-$r" >"$base.rpc.json" 2>/dev/null; rc=$? ;;
      esac
      e1=$(energy); w=$(echo "$(now) - $t0" | bc)
      wait "$TPID" "$PPID2" 2>/dev/null
      jq -nc --arg v "$s" --argjson rep "$rep" --arg sc "$r" --arg base "$base" --argjson rc "$rc" \
        --argjson wall "$w" --argjson ej "$(joules "$e0" "$e1")" \
        '{variant:$v, rep:$rep, scenario:$sc, base:$base, rc:$rc, wall_s:$wall, energy_j:$ej}' >>"$OUT/runs.jsonl"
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

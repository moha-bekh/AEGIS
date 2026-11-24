#!/usr/bin/env bash
# Aegis — Steam Deck power reproducer (docs/steam-deck.md, MANUAL-01 follow-up).
#
#   benchmarks/scripts/deck-power.sh [--reps 3] [--variants FILE] [--only E0,E1,F1] [--dur 20]
#
# MANUAL-01 showed Aegis drawing +1.8 W of CPU over EEVDF in a GPU-bound game at LOWER CPU load
# (70 % vs 76 %) and higher clocks, which the shared APU budget takes from the GPU. This script
# reproduces the CPU side without the game, in switch-all (as the game runs), and ties each
# variant's power to its idle/frequency behaviour, with sensors readable without root:
#   - APU socket power: amdgpu hwmon power1_input (slowPPT, CPU + GPU + SoC; GPU idle here), 10 Hz;
#   - per-CPU cpuidle residency and entries per state (POLL/C1/C2/C3);
#   - CPU frequency (scaling_cur_freq, 10 Hz), /proc/stat busy time, LOC timer interrupts.
# Scenarios: E0 idle; E1 8 light interactive threads (Phase 32 E1); F1 game-like frame load
# (8 threads, wake every 4-16 ms, 1-6 ms of work: about 3 of the 8 CPUs busy); F2 heavy frame load
# (sleep 1-4 ms, 3-8 ms of work: about 70 % busy, the CPU load MangoHud showed in Witcher 3).
# Variants file: "name flags..." per line; "eevdf" = fair class, "lavd" = third_party scx_lavd
# (switch-all), anything else = aegis-sched start --switch-all --attended-host FLAGS.
# Needs kernel.sysrq=1 (set by the user for the session) and the zz-aegis sudoers entries.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SYN="$ROOT/target/release/synth-load"
LAVD="$ROOT/third_party/scx/target/release/scx_lavd"
REPS=3; VARF="$ROOT/benchmarks/scripts/deck-power-variants.txt"; ONLY="E0,E1,F1"; DUR=20
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --variants) VARF="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    --dur) DUR="$2"; shift 2 ;;
    -h|--help) sed -n '2,17p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
HW=$(grep -l '^amdgpu$' /sys/class/hwmon/hwmon*/name | head -1); HW=${HW%/name}
for b in "$A" "$SYN" "$LAVD" "$VARF" "$HW/power1_input"; do [[ -e "$b" ]] || { echo "missing $b" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
(( $(cat /proc/sys/kernel/sysrq) == 1 )) || { echo "kernel.sysrq must be 1 for --attended-host" >&2; exit 1; }
[[ "$(cat /sys/class/power_supply/ACAD/online 2>/dev/null)" == 1 || -n "${DECK_POWER_SMOKE:-}" ]] || { echo "not on AC power" >&2; exit 1; }
b0=$(awk '/^cpu /{print $2+$3+$4+$7+$8, $2+$3+$4+$5+$6+$7+$8}' /proc/stat); sleep 2
b1=$(awk '/^cpu /{print $2+$3+$4+$7+$8, $2+$3+$4+$5+$6+$7+$8}' /proc/stat)
busy=$(awk -v a="$b0" -v b="$b1" 'BEGIN{split(a,x," "); split(b,y," "); printf "%d", 100*(y[1]-x[1])/(y[2]-x[2])}')
(( busy < 15 )) || [[ -n "${DECK_POWER_SMOKE:-}" ]] || { echo "machine not idle (${busy}% busy): close games/apps first" >&2; top -b -n1 -o %CPU | sed -n '8,12p' >&2; exit 1; }

declare -a VN VF
while read -r name rest; do
  [[ -z "$name" || "$name" == \#* ]] && continue
  VN+=("$name"); VF+=("$rest")
done <"$VARF"
(( ${#VN[@]} > 0 )) || { echo "no variants" >&2; exit 1; }
IFS=, read -ra RL <<<"$ONLY"

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-deck-power"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
cp "$VARF" "$OUT/variants.txt"; cp "$0" "$OUT/script.sh"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg only "$ONLY" --argjson reps "$REPS" --argjson dur "$DUR" --arg k "$(uname -r)" \
   --arg drv "$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_driver)" \
   --arg gov "$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_governor)" \
   --arg epp "$(cat /sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference 2>/dev/null)" \
   --arg bat "$(cat /sys/class/power_supply/BAT1/capacity 2>/dev/null)" \
   '{schema:"aegis.deck-power/v1", commit:$c, dirty_files:($d|tonumber), kernel:$k,
     scenarios:($only|split(",")), reps:$reps, duration_s:$dur, driver:$drv, governor:$gov, epp:$epp,
     battery_pct_at_start:$bat, mode:"switch-all (aegis --attended-host, lavd default)",
     power:"amdgpu hwmon power1_input (APU socket, slowPPT), 10 Hz mean",
     order:"variant order rotated by one position each round"}' >"$OUT/campaign.json"

SPID=""; CUR=""
start_sched() { # $1 index, $2 tag
  CUR="${VN[$1]}"; [[ "$CUR" == eevdf ]] && return 0
  local extra=(); read -ra extra <<<"${VF[$1]}"
  if [[ "$CUR" == lavd ]]; then sudo -n "$LAVD" "${extra[@]}" >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  else sudo -n "$A" start --switch-all --attended-host "${extra[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!; fi
  for _ in $(seq 150); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "variant $CUR did not enable" >&2; return 1
}
stop_sched() {
  case "$CUR" in eevdf|"") ;; lavd) sudo -n /usr/bin/pkill -INT -x scx_lavd 2>/dev/null ;; *) sudo -n "$A" stop >/dev/null 2>&1 ;; esac
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""; CUR=""
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() { [[ -n "${SMP:-}" ]] && kill "$SMP" 2>/dev/null
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { stop_sched; sleep 1;
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }; }
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM

# One snapshot: cpuidle time/usage per state summed over CPUs, /proc/stat, LOC interrupts.
snap() {
  local s n
  for s in /sys/devices/system/cpu/cpu0/cpuidle/state*; do
    n=$(basename "$s")
    printf '%s_time %s\n' "$n" "$(cat /sys/devices/system/cpu/cpu*/cpuidle/$n/time | awk '{s+=$1} END{printf "%d", s}')"
    printf '%s_usage %s\n' "$n" "$(cat /sys/devices/system/cpu/cpu*/cpuidle/$n/usage | awk '{s+=$1} END{printf "%d", s}')"
  done
  awk '/^cpu /{printf "busy_jiffies %d\ntotal_jiffies %d\n", $2+$3+$4+$7+$8, $2+$3+$4+$5+$6+$7+$8}' /proc/stat
  awk '/^ *LOC:/{s=0; for(i=2;i<=NF;i++) if($i ~ /^[0-9]+$/) s+=$i; print "loc_irq", s}' /proc/interrupts
  awk '{print "ctxt", $2}' < <(grep '^ctxt' /proc/stat)
}
sampler() { # $1 file: "t power_uW mean_freq_kHz" at 10 Hz
  while :; do
    echo "$(date +%s.%N) $(cat "$HW/power1_input") $(cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_cur_freq | awk '{s+=$1} END{printf "%d", s/NR}')"
    sleep 0.1
  done >"$1"
}

for rep in $(seq 1 "$REPS"); do
  n=${#VN[@]}; k=$(( (rep - 1) % n ))
  for j in $(seq 0 $((n - 1))); do
    i=$(( (k + j) % n )); s="${VN[$i]}"; tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$i" "$tag" || { stop_sched; exit 1; }
    sleep 5
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"
      snap >"$base.snap0"; sampler "$base.power.txt" & SMP=$!; t0=$(date +%s.%N)
      case $r in
        E0) sleep "$DUR"; rc=0 ;;
        E1) "$SYN" interactive --threads 8 --duration "${DUR}s" --seed "$rep" --label "$tag-$r" >"$base.synth.json" 2>/dev/null; rc=$? ;;
        F1) "$SYN" interactive --threads 8 --period-min 4ms --period-max 16ms --work-min 1ms --work-max 6ms \
              --duration "${DUR}s" --seed "$rep" --label "$tag-$r" >"$base.synth.json" 2>/dev/null; rc=$? ;;
        F2) "$SYN" interactive --threads 8 --period-min 1ms --period-max 4ms --work-min 3ms --work-max 8ms \
              --duration "${DUR}s" --seed "$rep" --label "$tag-$r" >"$base.synth.json" 2>/dev/null; rc=$? ;;
        *) echo "unknown scenario $r" >&2; rc=2 ;;
      esac
      kill "$SMP" 2>/dev/null; wait "$SMP" 2>/dev/null; SMP=""; snap >"$base.snap1"
      w=$(awk -v a="$(date +%s.%N)" -v b="$t0" 'BEGIN{printf "%.3f", a-b}')
      jq -nc --arg v "$s" --argjson rep "$rep" --arg sc "$r" --arg base "$base" --argjson rc "$rc" \
        --argjson wall "$w" --arg st "$(cat /sys/kernel/sched_ext/state)" \
        '{variant:$v, rep:$rep, scenario:$sc, base:$base, rc:$rc, wall_s:$wall, sched_ext:$st}' >>"$OUT/runs.jsonl"
      sleep 3
    done
    [[ "$s" != eevdf && "$s" != lavd ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.before-stop.json" 2>/dev/null
    stop_sched
    [[ "$s" != eevdf && "$s" != lavd ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled after $s" >&2; exit 1; }
  done
done
bad=0
for f in "$OUT"/raw/*.aegis-stats.json; do
  [[ -e "$f" ]] || continue
  k=$(jq -r '.exit.kind_name // "none"' "$f"); [[ "$k" == SCX_EXIT_UNREG* ]] || { echo "$(basename "$f"): $k" >>"$OUT/ejections.txt"; bad=$((bad+1)); }
done
for f in "$OUT"/raw/*lavd.loader.log; do
  [[ -e "$f" ]] || continue
  grep -qi "unregistered from user space" "$f" || { echo "$(basename "$f"): no clean unregister" >>"$OUT/ejections.txt"; bad=$((bad+1)); }
done
echo "done: $OUT (abnormal stops: $bad)"

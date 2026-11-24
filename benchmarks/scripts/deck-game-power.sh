#!/usr/bin/env bash
# Aegis — Steam Deck in-game power rounds (docs/steam-deck.md, MANUAL-01 follow-up).
#
#   benchmarks/scripts/deck-game-power.sh [--reps 4] [--step 60] [--settle 10] [--scheds eevdf,aegis,lavd]
#                                         [--variants FILE]   ("name flags..." per line, as deck-power.sh;
#                                         eevdf / lavd / anything else = aegis with those flags)
#                                         [--hogs N]   (N stress-ng CPU hogs beside the game in every step,
#                                         as MANUAL-01 G3 with N=16; their bogo ops/s are recorded)
#
# The player starts the game with MangoHud logging (launch option used for MANUAL-01:
#   MANGOHUD_CONFIG=output_folder=~/.cache/aegis/manual/mangohud,autostart_log=1,log_interval=0 mangohud %command%)
# and stands still at a fixed spot. No ratings: the script cycles the schedulers (order rotated
# each round), each for --settle + --step seconds, and records the step windows; the report
# (deck-game-power-report.py) cuts MangoHud's log on those windows. Switch-all (aegis
# --attended-host, third_party scx_lavd 1.1.4), so kernel.sysrq must be 1. AC power required.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; LAVD="$ROOT/third_party/scx/target/release/scx_lavd"
MH="$HOME/.cache/aegis/manual/mangohud"
REPS=4; STEP=60; SETTLE=10; SCHEDS="eevdf,aegis,lavd"; VARF=""; HOGS=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --step) STEP="$2"; shift 2 ;; --settle) SETTLE="$2"; shift 2 ;;
    --scheds) SCHEDS="$2"; shift 2 ;; --variants) VARF="$2"; shift 2 ;; --hogs) HOGS="$2"; shift 2 ;; -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
declare -A VFL
if [[ -n "$VARF" ]]; then
  SL=(); while read -r name rest; do [[ -z "$name" || "$name" == \#* ]] && continue; SL+=("$name"); VFL[$name]="$rest"; done <"$VARF"
else
  IFS=, read -ra SL <<<"$SCHEDS"
  for s in "${SL[@]}"; do [[ "$s" =~ ^(eevdf|aegis|lavd)$ ]] || { echo "unknown scheduler $s" >&2; exit 2; }; VFL[$s]=""; done
fi
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
(( $(cat /proc/sys/kernel/sysrq) == 1 )) || { echo "kernel.sysrq must be 1 for --attended-host" >&2; exit 1; }
[[ "$(cat /sys/class/power_supply/ACAD/online 2>/dev/null)" == 1 ]] || { echo "not on AC power" >&2; exit 1; }
[[ -d "$ROOT/third_party/bin" ]] && PATH="$ROOT/third_party/bin:$PATH"
(( HOGS == 0 )) || command -v stress-ng >/dev/null || { echo "stress-ng missing" >&2; exit 1; }

echo "waiting for the game's MangoHud log in $MH (start the game, then stand still)..."
CSV=""
for _ in $(seq 600); do
  f=$(ls -t "$MH"/*.csv 2>/dev/null | head -1)
  if [[ -n "$f" ]] && (( $(date +%s) - $(stat -c %Y "$f") < 3 )); then CSV="$f"; break; fi
  sleep 1
done
[[ -n "$CSV" ]] || { echo "no MangoHud log being written after 10 min" >&2; exit 1; }
echo "game log: $CSV"

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-deck-game-power"; mkdir -p "$OUT/raw" "$OUT/mangohud"
echo "results -> $OUT"
cp "$0" "$OUT/script.sh"; [[ -n "$VARF" ]] && cp "$VARF" "$OUT/variants.txt"
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg k "$(uname -r)" --arg csv "$(basename "$CSV")" \
   --argjson reps "$REPS" --argjson step "$STEP" --argjson settle "$SETTLE" --arg sc "$(IFS=,; echo "${SL[*]}")" \
   --arg epp "$(cat /sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference 2>/dev/null)" \
   --arg csvstart "$(stat -c %W "$CSV")" --argjson hogs "$HOGS" \
   '{schema:"aegis.deck-game-power/v1", commit:$c, kernel:$k, mangohud_csv:$csv, csv_birth_unix:$csvstart,
     reps:$reps, step_s:$step, hogs:$hogs, settle_s:$settle, scheds:($sc|split(",")), epp:$epp,
     mode:"switch-all (aegis --attended-host, lavd 1.1.4 default)", player:"standing still at a fixed spot",
     order:"scheduler order rotated by one position each round"}' >"$OUT/campaign.json"

SPID=""; CUR=""
start_sched() { # $1 sched $2 tag
  CUR="$1"; [[ "$1" == eevdf ]] && return 0
  [[ "$1" == lavd || "$1" == eevdf ]] || CUR=aegis
  if [[ "$1" == lavd ]]; then sudo -n "$LAVD" >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  else local extra=(); read -ra extra <<<"${VFL[$1]}"
    sudo -n "$A" start --switch-all --attended-host "${extra[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!; fi
  for _ in $(seq 150); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "$1 did not enable" >&2; return 1
}
stop_sched() {
  case "$CUR" in eevdf|"") ;; lavd) sudo -n /usr/bin/pkill -INT -x scx_lavd 2>/dev/null ;; *) sudo -n "$A" stop >/dev/null 2>&1 ;; esac
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""; CUR=""
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
HPID=""
stop_hogs() { [[ -n "$HPID" ]] || return 0; kill -INT "$HPID" 2>/dev/null; wait "$HPID" 2>/dev/null; pkill -x stress-ng 2>/dev/null; HPID=""; }
cleanup() { stop_hogs; [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || stop_sched
  [[ -n "$CSV" && -d "$OUT/mangohud" ]] && cp "$CSV" "$OUT/mangohud/" 2>/dev/null; true; }
trap cleanup EXIT
# Per-CPU snapshot: busy/total jiffies, then per cpuidle state time (us) and entries.
snap() {
  awk '/^cpu[0-9]/{printf "%s busy %d total %d\n", $1, $2+$3+$4+$7+$8, $2+$3+$4+$5+$6+$7+$8}' /proc/stat
  local c s
  for c in /sys/devices/system/cpu/cpu[0-9]*; do
    for s in "$c"/cpuidle/state*; do printf '%s %s_time %s %s_usage %s\n' "$(basename "$c")" "$(basename "$s")" "$(cat "$s/time")" "$(basename "$s")" "$(cat "$s/usage")"; done
  done
}
trap 'echo interrupted; exit 130' INT TERM

n=${#SL[@]}; total=$(( REPS * n )); k=0
for rep in $(seq 1 "$REPS"); do
  for j in $(seq 0 $((n - 1))); do
    s="${SL[$(( (rep - 1 + j) % n ))]}"; tag="r$rep-$s"; k=$((k + 1))
    echo "== step $k/$total: round $rep, $s"
    start_sched "$s" "$tag" || { stop_sched; exit 1; }
    (( HOGS > 0 )) && { stress-ng --cpu "$HOGS" --timeout $(( SETTLE + STEP + 30 ))s --metrics-brief --log-file "$OUT/raw/$tag.hogs.log" >/dev/null 2>&1 & HPID=$!; }
    sleep "$SETTLE"
    snap >"$OUT/raw/$tag.snap0"; t0=$(date +%s.%N); sleep "$STEP"; t1=$(date +%s.%N); snap >"$OUT/raw/$tag.snap1"
    stop_hogs
    alive=1; (( $(date +%s) - $(stat -c %Y "$CSV") < 3 )) || alive=0
    st=$(cat /sys/kernel/sched_ext/state)
    [[ "$s" != eevdf && "$s" != lavd ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    stop_sched
    jq -nc --arg s "$s" --argjson rep "$rep" --argjson t0 "$t0" --argjson t1 "$t1" --arg st "$st" --argjson alive "$alive" \
      '{sched:$s, rep:$rep, t0:$t0, t1:$t1, sched_ext:$st, game_logging:($alive==1)}' >>"$OUT/steps.jsonl"
    (( alive )) || { echo "MangoHud log stopped growing (game closed?): stopping" >&2; exit 1; }
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled after $s" >&2; exit 1; }
  done
done
for f in "$OUT"/raw/*aegis-stats.json; do [[ -e "$f" ]] || continue
  k=$(jq -r '.exit.kind_name // "none"' "$f"); [[ "$k" == SCX_EXIT_UNREG* || "$k" == none ]] || echo "$(basename "$f"): $k" >>"$OUT/ejections.txt"; done
for f in "$OUT"/raw/*lavd.loader.log; do [[ -e "$f" ]] || continue
  grep -qi "unregistered from user space" "$f" || echo "$(basename "$f"): no clean unregister" >>"$OUT/ejections.txt"; done
echo "done: $OUT (you can move again)"

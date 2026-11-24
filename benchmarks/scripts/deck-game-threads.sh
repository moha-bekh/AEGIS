#!/usr/bin/env bash
# Aegis — Steam Deck in-game per-thread diagnosis (docs/steam-deck.md, after deck-game-power.sh).
#
#   benchmarks/scripts/deck-game-threads.sh [--reps 2] [--step 40] [--settle 10] [--variants FILE] [--match REGEX]
#
# The game runs and the player stands still. For each variant (order rotated each round), snapshot
# every thread of the game's processes (/proc/PID/task/TID: schedstat = CPU ns, run-queue wait ns,
# timeslices; status = voluntary / involuntary context switches; comm) before and after the step,
# and, under Aegis (started with --export-classes), copy /run/aegis-sched/classes.json at the end of
# the step: the class Aegis gives each thread. Report: deck-game-threads-report.py.
# Switch-all; needs kernel.sysrq=1 and AC power. Variants as deck-power.sh ("name flags...").
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"
REPS=2; STEP=40; SETTLE=10; VARF="$ROOT/benchmarks/scripts/deck-game-threads-variants.txt"
MATCH='witcher3|wineserver|steam\.exe|winedevice|explorer\.exe|services\.exe|rpcss|plugplay|svchost'
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --step) STEP="$2"; shift 2 ;; --settle) SETTLE="$2"; shift 2 ;;
    --variants) VARF="$2"; shift 2 ;; --match) MATCH="$2"; shift 2 ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
(( $(cat /proc/sys/kernel/sysrq) == 1 )) || { echo "kernel.sysrq must be 1 for --attended-host" >&2; exit 1; }
[[ "$(cat /sys/class/power_supply/ACAD/online 2>/dev/null)" == 1 ]] || { echo "not on AC power" >&2; exit 1; }
GAME=$(pgrep -f -i 'witcher3\.exe' | head -1)
[[ -n "$GAME" ]] || { echo "game not running" >&2; exit 1; }
declare -a VN VF
while read -r name rest; do [[ -z "$name" || "$name" == \#* ]] && continue; VN+=("$name"); VF+=("$rest"); done <"$VARF"

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-deck-game-threads"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
cp "$0" "$OUT/script.sh"; cp "$VARF" "$OUT/variants.txt"
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg k "$(uname -r)" --argjson reps "$REPS" --argjson step "$STEP" \
   --argjson settle "$SETTLE" --arg match "$MATCH" \
   '{schema:"aegis.deck-game-threads/v1", commit:$c, kernel:$k, reps:$reps, step_s:$step, settle_s:$settle,
     process_match:$match, mode:"switch-all", player:"standing still at a fixed spot",
     sources:"/proc/PID/task/TID/{schedstat,status,comm}; aegis --export-classes classes.json"}' >"$OUT/campaign.json"

pids() { pgrep -f -i -- "$MATCH" | while read -r p; do [[ -d /proc/$p/task ]] && echo "$p"; done; }
# One line per thread: pid tid cpu_ns wait_ns slices vol invol comm
snap() {
  local p t cpu wait sl v n
  for p in $(pids); do
    for t in /proc/$p/task/*; do
      read -r cpu wait sl <"$t/schedstat" 2>/dev/null || continue
      v=$(awk '/^voluntary_ctxt_switches/{print $2}' "$t/status" 2>/dev/null)
      n=$(awk '/^nonvoluntary_ctxt_switches/{print $2}' "$t/status" 2>/dev/null)
      printf '%s %s %s %s %s %s %s %s\n' "$p" "${t##*/}" "$cpu" "$wait" "$sl" "${v:-0}" "${n:-0}" "$(tr ' ' '_' <"$t/comm" 2>/dev/null)"
    done
  done
}
SPID=""; CUR=""
start_sched() { CUR="${VN[$1]}"; [[ "$CUR" == eevdf ]] && return 0
  local extra=(); read -ra extra <<<"${VF[$1]}"
  sudo -n "$A" start --switch-all --attended-host --export-classes "${extra[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 150); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "$CUR did not enable" >&2; return 1; }
stop_sched() { [[ "$CUR" == eevdf || -z "$CUR" ]] || sudo -n "$A" stop >/dev/null 2>&1
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""; CUR=""
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }
cleanup() { [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || stop_sched; true; }
trap cleanup EXIT; trap 'echo interrupted; exit 130' INT TERM

n=${#VN[@]}; k=0
for rep in $(seq 1 "$REPS"); do
  for j in $(seq 0 $((n - 1))); do
    i=$(( (rep - 1 + j) % n )); s="${VN[$i]}"; tag="r$rep-$s"; k=$((k + 1))
    echo "== step $k/$(( REPS * n )): round $rep, $s"
    start_sched "$i" "$tag" || { stop_sched; exit 1; }
    sleep "$SETTLE"
    snap >"$OUT/raw/$tag.threads0"; t0=$(date +%s.%N); sleep "$STEP"; t1=$(date +%s.%N); snap >"$OUT/raw/$tag.threads1"
    [[ "$s" != eevdf ]] && cp /run/aegis-sched/classes.json "$OUT/raw/$tag.classes.json" 2>/dev/null
    st=$(cat /sys/kernel/sched_ext/state)
    stop_sched
    jq -nc --arg s "$s" --argjson rep "$rep" --argjson t0 "$t0" --argjson t1 "$t1" --arg st "$st" \
      '{variant:$s, rep:$rep, t0:$t0, t1:$t1, sched_ext:$st}' >>"$OUT/steps.jsonl"
    pgrep -f -i 'witcher3\.exe' >/dev/null || { echo "game closed: stopping" >&2; exit 1; }
  done
done
echo "done: $OUT (you can move again)"

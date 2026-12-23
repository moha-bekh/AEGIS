#!/usr/bin/env bash
# Aegis — Phase 20b: conformance audit (host part, partial mode, unprivileged workloads).
#
#   benchmarks/scripts/phase20b.sh [--scheds eevdf,aegis] [--reps 3] [--dur 10] [--aegis-args "..."]
#
# Every test pins competing CPU hogs (stress-ng, 1 thread each, int64 method) on CPU $CPU and
# measures each hog's share of that CPU from its CPU time over a fixed window (see window()).
#   C1  nice 0 vs nice 5            expected share of the nice-0 hog: 1024/(1024+335) = 75.3 %
#   C1b nice 0 vs nice 19           expected 1024/(1024+15) = 98.6 %
#   C1c three hogs nice 0 / 0 / 10  expected 1024/(2*1024+110) = 47.5 % each for the nice-0 ones
#   C1d N nice-0 hogs vs N nice-19 hogs, not pinned   expected 98.6 % for the nice-0 group
#   C2  normal vs SCHED_IDLE        EEVDF: normal ≈ 99+ %. In partial mode the SCHED_IDLE hog
#                                    stays in the fair class, which runs before sched_ext.
#   C3  cgroup cpu.weight 100 vs 1000 (systemd-run --user scopes)  expected 9.1 % / 90.9 %
#   C4  cgroup cpu.max 20 % (CPUQuota=20%), one hog alone          expected 20 % of the CPU
#   C5  affinity churn: 8 hogs (not pinned), their affinity flipped between two halves of the
#       machine every 20 ms for $DUR s     -> no stall/ejection, throughput vs EEVDF
# Under "aegis" the hogs run as SCHED_EXT (chrt -e 0, nice kept); RT, hotplug and suspend need
# root and run in VMs (docs/phase-20b.md).
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"
SCHEDS="eevdf,aegis"; REPS=3; DUR=10; CPU=5; AARGS=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --scheds) SCHEDS="$2"; shift 2 ;; --reps) REPS="$2"; shift 2 ;; --dur) DUR="$2"; shift 2 ;;
    --aegis-args) AARGS="$2"; shift 2 ;;
    -h|--help) sed -n '2,20p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
command -v stress-ng >/dev/null && command -v systemd-run >/dev/null || { echo "need stress-ng, systemd-run" >&2; exit 1; }
IFS=, read -ra SL <<<"$SCHEDS"; read -ra AA <<<"$AARGS"
OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase20b"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg s "$SCHEDS" --argjson r "$REPS" --argjson d "$DUR" \
   --argjson cpu "$CPU" --arg aa "$AARGS" --arg k "$(uname -r)" \
   '{schema:"aegis.phase20b/v1", commit:$c, schedulers:($s|split(",")), reps:$r, duration_s:$d, cpu:$cpu, aegis_args:$aa, kernel:$k}' >"$OUT/campaign.json"
SPID=""
start_sched() { [[ "$1" == eevdf ]] && return 0
  sudo -n "$A" start "${AA[@]}" --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done; return 1; }
stop_sched() { [[ "$1" == eevdf ]] && return 0
  sudo -n "$A" stop >/dev/null 2>&1; wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }
cleanup() { [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }; }
trap cleanup EXIT; trap 'echo interrupted; exit 130' INT TERM

# CPU time (ticks) of the workers of stress-ng parent $1 (utime+stime, /proc/PID/stat 14-15)
ct() { local t=0 p f; for p in $(pgrep -P "$1"); do f=$(cut -d')' -f2 "/proc/$p/stat" 2>/dev/null) || continue
  set -- $f; t=$((t + ${12} + ${13})); done; echo "$t"; }
# hogs run DUR+6 s; shares are measured over a fixed window while all of them run (start-up and
# tear-down excluded: a nice-19 or SCHED_IDLE hog starts late and would run alone at the end).
LONG=$((DUR + 6))
hog() { # $1.. prefix ; one pinned int64 hog in background, prints its pid
  "$@" "${X[@]}" stress-ng --cpu 1 --cpu-method int64 --taskset "$CPU" --timeout "${LONG}s" -q >/dev/null 2>&1 &
  echo $!; }
window() { # pids... -> JSON array of CPU ticks of each during DUR s, after 2 s of warm-up
  local p a=() b=() i; sleep 2; for p in "$@"; do a+=("$(ct "$p")"); done; sleep "$DUR"
  for p in "$@"; do b+=("$(ct "$p")"); done; local o=""; for i in "${!a[@]}"; do o+="${o:+,}$(( ${b[$i]} - ${a[$i]} ))"; done
  for p in "$@"; do pkill -P "$p" 2>/dev/null; kill "$p" 2>/dev/null; done; for p in "$@"; do wait "$p" 2>/dev/null; done; echo "[$o]"; }
record() { jq -nc --arg s "$1" --argjson r "$2" --arg t "$3" --argjson v "$4" '{sched:$s, rep:$r, test:$t, values:$v}' >>"$OUT/runs.jsonl"; }

for rep in $(seq 1 "$REPS"); do
  for s in "${SL[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$s" "$tag" || { echo "start failed" >&2; stop_sched "$s"; exit 1; }
    X=(); [[ "$s" != eevdf ]] && X=(chrt -e 0)
    b="$OUT/raw/$tag"
    # C1 / C1b / C1c: nice
    for t in "C1:5" "C1b:19"; do n=${t#*:}; c=${t%%:*}
      P1=$(hog); P2=$(hog nice -n "$n"); record "$s" "$rep" "$c" "$(window "$P1" "$P2")"; sleep 1; done
    P1=$(hog); P2=$(hog); P3=$(hog nice -n 10); record "$s" "$rep" C1c "$(window "$P1" "$P2" "$P3")"; sleep 1
    # C1d: 24 nice-0 hogs vs 24 nice-19 hogs, not pinned (whole machine)
    "${X[@]}" stress-ng --cpu "$(nproc)" --cpu-method int64 --timeout "${LONG}s" -q >/dev/null 2>&1 & P1=$!
    nice -n 19 "${X[@]}" stress-ng --cpu "$(nproc)" --cpu-method int64 --timeout "${LONG}s" -q >/dev/null 2>&1 & P2=$!
    record "$s" "$rep" C1d "$(window "$P1" "$P2")"; sleep 1
    # C2: SCHED_IDLE competitor (stays in the fair class: chrt -i replaces the policy)
    P1=$(hog); chrt -i 0 stress-ng --cpu 1 --cpu-method int64 --taskset "$CPU" --timeout "${LONG}s" -q >/dev/null 2>&1 & P2=$!
    record "$s" "$rep" C2 "$(window "$P1" "$P2")"; sleep 1
    # C3: cgroup weights (systemd-run --scope execs the command: $! is stress-ng's parent)
    systemd-run --user --scope -q -p CPUWeight=100 -- "${X[@]}" stress-ng --cpu 1 --cpu-method int64 --taskset "$CPU" --timeout "${LONG}s" -q >/dev/null 2>&1 & P1=$!
    systemd-run --user --scope -q -p CPUWeight=1000 -- "${X[@]}" stress-ng --cpu 1 --cpu-method int64 --taskset "$CPU" --timeout "${LONG}s" -q >/dev/null 2>&1 & P2=$!
    record "$s" "$rep" C3 "$(window "$P1" "$P2")"; sleep 1
    # C4: cpu.max 20 % (alone): ticks over DUR s vs DUR*CLK_TCK
    systemd-run --user --scope -q -p CPUQuota=20% -- "${X[@]}" stress-ng --cpu 1 --cpu-method int64 --taskset "$CPU" --timeout "${LONG}s" -q >/dev/null 2>&1 & P1=$!
    record "$s" "$rep" C4 "$(window "$P1" | sed "s/]/,$((DUR * $(getconf CLK_TCK)))]/")"; sleep 1
    # C5: affinity churn
    "${X[@]}" stress-ng --cpu 8 --cpu-method int64 --timeout "${DUR}s" --metrics --yaml "$b-C5.yaml" -q >/dev/null 2>&1 & P1=$!
    sleep 0.5; flips=0; half=$(( $(nproc) / 2 )); end=$(( $(date +%s) + DUR - 1 ))
    while (( $(date +%s) < end )); do
      m=$([[ $((flips % 2)) == 0 ]] && echo "0-$((half - 1))" || echo "$half-$(( $(nproc) - 1 ))")
      for p in $(pgrep -P $P1 2>/dev/null; pgrep -P "$(pgrep -P $P1 | head -1)" 2>/dev/null); do taskset -pc "$m" "$p" >/dev/null 2>&1; done
      flips=$((flips + 1)); sleep 0.02; done
    wait $P1; tot=$(awk -F: '/bogo-ops:/{gsub(/ /,"",$2); s+=$2} END{print s+0}' "$b-C5.yaml")
    record "$s" "$rep" C5 "[$tot,$flips]"
    [[ "$s" != eevdf ]] && cp /run/aegis-sched/stats.json "$b.aegis-stats.before-stop.json" 2>/dev/null
    stop_sched "$s"
    if [[ "$s" != eevdf ]]; then cp /run/aegis-sched/stats.json "$b.aegis-stats.json" 2>/dev/null
      k=$(jq -r '.exit.kind_name // "none"' "$b.aegis-stats.json" 2>/dev/null); [[ "$k" == SCX_EXIT_UNREG* ]] || echo "$tag: $k" >>"$OUT/ejections.txt"; fi
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "!! not disabled after $s" >&2; exit 1; }
  done
done
python3 "$ROOT/benchmarks/scripts/phase20b-report.py" "$OUT" >/dev/null 2>&1 || echo "report failed" >&2
echo "done: $OUT"

#!/usr/bin/env bash
# Aegis — Phase 14: online self-tuning on a sequence of changing workloads (partial mode).
#
#   benchmarks/scripts/phase14.sh [--reps 3] [--phase-s 60] [--scheds eevdf,p10,...] [--bpf-stats]
#
# One "sequence" = 4 phases run back to back under ONE scheduler instance (the controller must
# adapt online, it is never restarted between phases):
#   S2  stress-ng --cpu N hogs + synth-load interactive 8 threads   -> inter p50/p99, hogs bogo/s
#   HB  perf bench sched messaging -g 24 -l 2000, repeated until the phase ends -> s per run
#   RPC synth-load rpc 24 clients / 4 servers, 20 us per request    -> req/s, rpc p99/p99.9
#   KB  make -j2N kernel/ mm/ fs/ (objects removed before), stopped at the end of the phase
#       + synth-load interactive 8 threads                           -> objects built, inter p99
# Every phase also runs the wakeup probe (1 ms period, 1 ms jitter) for phase-s - 2 seconds.
# Everything runs under the scheduler (chrt -e 0, inherited), like phase09.sh.
# Schedulers (order rotated each round):
#   eevdf                    fair class (neutral baseline)
#   p10                      default P10 (lat_timer 250 us, clamp_head 30 permille)
#   p10c0 p10t500 p10t500c0 p10t1000 p10t1000c0
#                            P10 with each fixed alternative of the bandit arms (lat_timer us / clamp)
#   p14obs                   P10 + --autotune observe (signals + objective, never changes: cost of
#                            the signals and objective per phase for the "best fixed" choice)
#   p14hill p14bandit p14ctx P10 + --autotune hill / bandit / ctx
# Results: runs.jsonl (one line per sched x rep x phase, with phase start/end unix times),
# raw/<tag>.* (loader log, stats.json, autotune.jsonl, prog_stats.json), then
#   benchmarks/scripts/phase14-report.py <results dir>
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; PROBE="$ROOT/target/release/wakeup-probe"; SYN="$ROOT/target/release/synth-load"
APPS="$HOME/.cache/aegis/apps"; KSRC="$APPS/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
REPS=3; PH=60; BPFSTATS=0
SCHEDS="eevdf,p10,p10t1000,p10c0,p14obs,p14hill,p14bandit,p14ctx"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --phase-s) PH="$2"; shift 2 ;;
    --bpf-stats) BPFSTATS=1; shift ;;
    -h|--help) sed -n '2,27p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
[[ "$PH" =~ ^[0-9]+$ ]] && ((PH >= 5 && PH <= 600)) || { echo "--phase-s must be in [5, 600]" >&2; exit 2; }
[[ "$REPS" =~ ^[0-9]+$ ]] && ((REPS >= 1)) || { echo "--reps must be >= 1" >&2; exit 2; }
N=$(nproc)
PD=$((PH - 2)) # probe / interactive duration inside a phase

for b in "$A" "$PROBE" "$SYN" "$KSRC/Makefile"; do [[ -e "$b" ]] || { echo "missing $b (make build / phase09.sh --prepare)" >&2; exit 1; }; done
for t in perf stress-ng jq bc; do command -v "$t" >/dev/null || { echo "missing tool $t" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
IFS=, read -ra SL <<<"$SCHEDS"
NEED_SUDO=0
for s in "${SL[@]}"; do
  case "$s" in
    eevdf) ;;
    p10|p10c0|p10t500|p10t500c0|p10t1000|p10t1000c0|p14obs|p14hill|p14bandit|p14ctx) NEED_SUDO=1 ;;
    *) echo "unknown scheduler $s" >&2; exit 2 ;;
  esac
done
((NEED_SUDO || BPFSTATS)) && { sudo -n "$A" --version >/dev/null || { echo "sudo -n aegis-sched not allowed" >&2; exit 1; }; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase14"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg scheds "$SCHEDS" --argjson reps "$REPS" --argjson n "$N" --argjson ph "$PH" --argjson bs "$BPFSTATS" \
   '{schema:"aegis.phase14/v1", commit:$c, dirty_files:($d|tonumber), schedulers:($scheds|split(",")),
     phases:["S2","HB","RPC","KB"], phase_s:$ph, reps:$reps, nproc:$n, bpf_stats:($bs==1),
     probe:{period:"1ms", jitter:"1ms", duration:"\($ph - 2)s"},
     order:"scheduler order rotated by one position each round; phases always S2,HB,RPC,KB under one scheduler instance"}' >"$OUT/campaign.json"

P10=(--profile p04 --policy adaptive --no-class-slices --fast-select --victim-local)
SPID=""
start_sched() { # $1 sched $2 tag
  local x=()
  case "$1" in
    eevdf) return 0 ;;
    p10) x=(--lat-timer-us 250 --clamp-head-pm 30) ;;
    p10c0) x=(--lat-timer-us 250 --clamp-head-pm 0) ;;
    p10t500) x=(--lat-timer-us 500 --clamp-head-pm 30) ;;
    p10t500c0) x=(--lat-timer-us 500 --clamp-head-pm 0) ;;
    p10t1000) x=(--lat-timer-us 1000 --clamp-head-pm 30) ;;
    p10t1000c0) x=(--lat-timer-us 1000 --clamp-head-pm 0) ;;
    p14obs) x=(--lat-timer-us 250 --clamp-head-pm 30 --autotune observe) ;;
    p14hill) x=(--lat-timer-us 250 --clamp-head-pm 30 --autotune hill) ;;
    p14bandit) x=(--lat-timer-us 250 --clamp-head-pm 30 --autotune bandit --autotune-seed "$rep") ;;
    p14ctx) x=(--lat-timer-us 250 --clamp-head-pm 30 --autotune ctx --autotune-seed "$rep") ;;
  esac
  sudo -n "$A" start "${P10[@]}" "${x[@]}" --duration $((4 * PH + 300)) >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler $1 did not enable" >&2; return 1
}
stop_sched() {
  [[ "$1" == eevdf ]] || sudo -n "$A" stop >/dev/null 2>&1
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() {
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }
  ((BPFSTATS)) && sudo -n /usr/bin/sysctl -q kernel.bpf_stats_enabled=0 >/dev/null 2>&1
}
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM
((BPFSTATS)) && { sudo -n /usr/bin/sysctl -q kernel.bpf_stats_enabled=1 || { echo "cannot enable bpf_stats" >&2; exit 1; }; }

now() { date +%s.%N; }
el() { echo "$(now) - $1" | bc; }
probe() { # $1 base $2 label; background, sets PPID_
  "${PFX[@]}" "$PROBE" --duration "${PD}s" --period 1ms --jitter 1ms --seed "$rep" --label "$2" >"$1.probe.json" 2>/dev/null &
  PPID_=$!
}
inter() { # $1 base $2 label; background, sets IPID
  "${PFX[@]}" "$SYN" interactive --threads 8 --duration "${PD}s" --seed "$rep" --label "$2" >"$1.synth.json" 2>/dev/null &
  IPID=$!
}
kclean() { rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"; sync; }
kobjs() { find "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs" -name '*.o' 2>/dev/null | wc -l; }
record() { # $1 sched $2 rep $3 phase $4 base $5 t_start $6 t_end $7 apps-json
  jq -nc --arg sched "$1" --argjson rep "$2" --arg ph "$3" --arg base "$4" --argjson t0 "$5" --argjson t1 "$6" \
    --argjson apps "$7" '{sched:$sched, rep:$rep, phase:$ph, base:$base, t_start:$t0, t_end:$t1, apps:$apps}' >>"$OUT/runs.jsonl"
}
ejected=0

for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    kclean
    start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf ]] && PFX=(chrt -e 0)
    for ph in S2 HB RPC KB; do
      base="$OUT/raw/$tag-$ph"; t0=$(now)
      case $ph in
        S2) "${PFX[@]}" stress-ng --cpu "$N" --timeout "${PH}s" --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HP=$!
            probe "$base" "$tag-$ph"; inter "$base" "$tag-$ph"
            wait $HP; rc=$?; wait $PPID_ $IPID
            record "$s" "$rep" S2 "$base" "$t0" "$(now)" "{\"rc\":$rc}" ;;
        HB) probe "$base" "$tag-$ph"; n=0; rc=0; : >"$base.perf.txt"
            while (( $(echo "$(el "$t0") < $PH" | bc) )); do
              "${PFX[@]}" perf bench sched messaging -g 24 -l 2000 >>"$base.perf.txt" 2>&1 || rc=$?
              n=$((n + 1))
            done
            wait $PPID_
            runs=$(awk '/Total time:/ {print $3}' "$base.perf.txt" | jq -sc .)
            record "$s" "$rep" HB "$base" "$t0" "$(now)" "{\"messaging_runs_s\":$runs,\"iterations\":$n,\"rc\":$rc}" ;;
        RPC) probe "$base" "$tag-$ph"
            "${PFX[@]}" "$SYN" rpc --clients 24 --servers 4 --req-us 20 --duration "${PH}s" --seed "$rep" --label "$tag-$ph" >"$base.rpc.json" 2>/dev/null; rc=$?
            wait $PPID_
            record "$s" "$rep" RPC "$base" "$t0" "$(now)" "{\"rc\":$rc}" ;;
        KB) probe "$base" "$tag-$ph"; inter "$base" "$tag-$ph"
            timeout -s INT "${PH}s" "${PFX[@]}" make -s -k -C "$KSRC" O="$KOBJ" -j"$((2 * N))" kernel/ mm/ fs/ >"$base.make.log" 2>&1; rc=$?
            wait $PPID_ $IPID; o=$(kobjs)
            record "$s" "$rep" KB "$base" "$t0" "$(now)" "{\"kbuild_objects\":$o,\"rc\":$rc}" ;;
      esac
      echo "   $ph done"
    done
    if [[ "$s" == p1* ]]; then
      cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.before-stop.json" 2>/dev/null
    fi
    stop_sched "$s"
    if [[ "$s" == p1* ]]; then
      cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
      cp /run/aegis-sched/autotune.jsonl "$OUT/raw/$tag.autotune.jsonl" 2>/dev/null
      cp /run/aegis-sched/prog_stats.json "$OUT/raw/$tag.prog_stats.json" 2>/dev/null
      # ejection check (as gate-a.sh): stopped on our signal, exit kind SCX_EXIT_UNREG*
      xk=$(jq -r '.exit.kind_name // "none"' "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null)
      if ! grep -q 'stopped (signal)' "$OUT/raw/$tag.loader.log" || [[ "$xk" != SCX_EXIT_UNREG* ]]; then
        echo "!! $tag: abnormal stop or ejection (see raw/$tag.loader.log)" >&2; ejected=$((ejected + 1))
        echo "$tag" >>"$OUT/ejections.txt"
      fi
    fi
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "!! not disabled after $s" >&2; exit 1; }
  done
done
kclean
echo "done: $OUT (abnormal stops: $ejected)"

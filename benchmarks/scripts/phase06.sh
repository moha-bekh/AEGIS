#!/usr/bin/env bash
# Phase 06 — comparative study (roadmap §3 Phase 06). Runs every scenario under every scheduler,
# REPS rounds, scheduler order rotated each round (drift is spread, not attributed to one
# scheduler). Unprivileged except starting/stopping schedulers through `sudo -n`.
#
#   benchmarks/scripts/phase06.sh [--reps 3] [--scheds eevdf,p04,p10[,lavd]] [--dur 10] [--switch-all]
#   aegis = binary default; scx-NAME = third_party/scx scx_NAME; --switch-all: benchmarks/scripts/lib/scx.sh
#
# Schedulers:
#   eevdf  stock fair class (tasks SCHED_OTHER)
#   p01    aegis-sched --policy simple --no-classify   (Phase 01 policy)
#   p04    aegis-sched --policy adaptive                (Phase 04, ADR 0010)
#   p05    removed in Phase 11 (ADR 0014): use tag p10-default to reproduce
#   lavd   scx_lavd --partial (only if `sudo -n` may run it)
#   p07-here / p07-loc  Phase 07 victim order (ADR 0012): waking CPU first / locality (prev, here,
#          SMT sibling, same LLC, any)
# --gpu-hogs: every hog holds /dev/nvidiactl open (inherited by the stress-ng workers), the worst
#   case of `--gpu-fg` (ADR 0033): CPU-heavy processes that hold a GPU device become latency class.
#   S6 (with --s6): 8 interactive threads walking a private 2 MiB buffer after each burst + N hogs
#          (cache warmth: touch time per walk)
#   p08    Phase 07 recommendation: adaptive --no-class-slices --fast-select
#   p08v   p08 + --victim-local (preempted victim re-queued on its own CPU)
#   p04-noA..noE  Phase 04 with one mechanism disabled (ablation, ADR 0010): A preempt, B dsqs,
#          C class slices, D smt/idle kicks, E tick bound
# Scenarios (hogs = stress-ng --cpu, same policy as the measured tasks):
#   S1 probe + {0, N/2, N, 2N} hogs      wakeup-probe --jitter 1ms   (latency vs load, fairness at 2N)
#   S2 8 interactive threads + N hogs    synth-load interactive       (mixed interactive + CPU)
#   S3 8 bursty threads + N hogs         synth-load interactive --long-pm 50 --long-work 10ms
#   S5 4 io-disk threads + N hogs        synth-load io-disk           (disk-bound + CPU)
# Output: benchmarks/results/<UTC>-phase06/{runs.jsonl,raw/...}; report: phase06-report.py.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; PROBE="$ROOT/target/release/wakeup-probe"; SYN="$ROOT/target/release/synth-load"
LAVD="$ROOT/third_party/scx/target/release/scx_lavd"
TB="$ROOT/target/release/scx-textbook"   # Phase 35: tb-<policy> = scx-textbook --policy <policy>
source "$ROOT/benchmarks/scripts/lib/scx.sh"
REPS=3; SCHEDS="eevdf,p04,p10"; DUR=10; S6=0; GPU_HOGS=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --switch-all) SWITCH_ALL=1; shift ;;
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --dur) DUR="$2"; shift 2 ;;
    --s6) S6=1; shift ;;
    --gpu-hogs) GPU_HOGS=1; shift ;;
    -h|--help) sed -n '2,22p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc); H=$((N / 2))
for b in "$A" "$PROBE" "$SYN"; do [[ -x "$b" ]] || { echo "missing $b: run make build" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
scx_mode_init
IFS=, read -ra SL <<<"$SCHEDS"
for s in "${SL[@]}"; do
  case "$s" in
    eevdf|p01|p04|p04-noA|p04-noB|p04-noC|p04-noD|p04-noE|p07-here|p07-loc|p08|p08v|p10|p10m|p10vl|p13a|p13t|p13l|p13s|p18d|p18dp|p13p|p10a|p10b|p10ab) ;;
    aegis|aegis-ss|aegis-kb|aegis-fk|aegis-x|aegis-y|eevdf-batch|eevdf-nice|eevdf-tune) ;;
    scx-*) scx_check "$s" ;;
    lavd) sudo -n "$LAVD" --version >/dev/null 2>&1 || { echo "lavd: sudo -n not allowed for $LAVD (add it to sudoers)" >&2; exit 1; } ;;
    tb-*) sudo -n "$TB" --policy "${s#tb-}" --dry-run >/dev/null 2>&1 || { echo "$s: sudo -n not allowed for $TB, or unknown policy" >&2; exit 1; } ;;
    *) echo "unknown scheduler $s" >&2; exit 2 ;;
  esac
done
sudo -n "$A" --version >/dev/null || { echo "sudo -n aegis-sched not allowed" >&2; exit 1; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase06"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg scheds "$SCHEDS" --argjson reps "$REPS" --argjson dur "$DUR" --argjson n "$N" \
   --argjson gh "$GPU_HOGS" \
   '{schema:"aegis.phase06/v1", switch_all:($ENV.SWITCH_ALL=="1"), gpu_hogs:($gh==1), aegis_x:($ENV.AEGIS_X // ""), aegis_y:($ENV.AEGIS_Y // ""), commit:$c, dirty_files:($d|tonumber), schedulers:($scheds|split(",")),
     reps:$reps, duration_s:$dur, nproc:$n, probe:{period:"1ms", jitter:"1ms"},
     order:"scheduler order rotated by one position each round"}' >"$OUT/campaign.json"

SPID=""
start_sched() { # $1 sched $2 tag
  case "$1" in
    eevdf) return 0 ;;
    p01) sudo -n "$A" start "${SWA[@]}" --policy simple --no-classify --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p04) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p07-here) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --victim-order here --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p08) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13l) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-timer --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13s) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --sync-guard --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p18d) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --sync-guard --victim-drain --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p18dp) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --sync-guard --victim-drain --prev-idle --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13p) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --sync-guard --prev-idle --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13t) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --tick-local --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13a) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --wake-group --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10m) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-dispatch --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10a) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-dispatch-batch --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10b) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --llc-batch --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10ab) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --llc-batch --local-dispatch-batch --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10vl) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --victim-order locality --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p08v) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p07-loc) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --victim-order locality --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p04-no?) local f; case "$1" in p04-noA) f=--no-preempt ;; p04-noB) f=--no-dsqs ;; p04-noC) f=--no-class-slices ;;
               p04-noD) f=--no-smt ;; p04-noE) f=--no-tick-bound ;; esac
             sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive "$f" --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    eevdf-batch|eevdf-nice) return 0 ;;
    eevdf-tune) rm -f "$OUT/raw/$2.tune.stop"   # TUNE-01: Aegis classifier driving stock EEVDF
      sudo -n "$A" eevdf-tune --all --duration 1800 --stop-file "$OUT/raw/$2.tune.stop" --log "$OUT/raw/$2.tune.jsonl" >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
      sleep 2; kill -0 "$SPID" 2>/dev/null && return 0; echo "tune did not start" >&2; return 1 ;;
    aegis-x) read -ra XA <<<"${AEGIS_X:-}"; sudo -n "$A" start "${SWA[@]}" "${XA[@]}" --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-y) read -ra YA <<<"${AEGIS_Y:-}"; sudo -n "$A" start "${SWA[@]}" "${YA[@]}" --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-fk) sudo -n "$A" start "${SWA[@]}" --fair-keep --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-kb) sudo -n "$A" start "${SWA[@]}" --kthread-boost --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-ss) sudo -n "$A" start "${SWA[@]}" --sync-strip --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis) sudo -n "$A" start "${SWA[@]}" --duration 900 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    scx-*) scx_start "$1" "$OUT/raw/$2.loader.log" 900 ;;
    lavd) ((SWITCH_ALL)) && { echo "use scx-lavd with --switch-all" >&2; return 1; }; timeout -s INT -k 5 900 sudo -n "$LAVD" --partial >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    tb-*) ((SWITCH_ALL)) && { echo "tb-* is partial only" >&2; return 1; }; timeout -s INT -k 5 1800 sudo -n "$TB" --policy "${1#tb-}" --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
  esac
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler $1 did not enable" >&2; return 1
}
stop_sched() { # $1 sched
  case "$1" in
    eevdf) ;;
    eevdf-tune) touch "$OUT/raw/$tag.tune.stop" ;;
    p01|p04|p04-no?|p07-*|p08|p08v|p10|p10m|p10vl|p13a|p13t|p13l|p13s|p18d|p18dp|p13p|p10a|p10b|p10ab) sudo -n "$A" stop >/dev/null 2>&1 ;;
    lavd) sudo -n /usr/bin/pkill -INT -x scx_lavd 2>/dev/null ;;
    tb-*) sudo -n /usr/bin/pkill -INT -x scx-textbook 2>/dev/null ;;
    aegis|aegis-ss|aegis-kb|aegis-fk|aegis-x|aegis-y) sudo -n "$A" stop >/dev/null 2>&1 ;;
    scx-*) scx_stop "$1" ;;
  esac
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() { for t in "$OUT"/raw/*.tune.jsonl; do [[ -e "$t" ]] && touch "${t%.jsonl}.stop"; done; [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; scx_cleanup; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }; }
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM

record() { jq -nc --arg sched "$1" --argjson rep "$2" --arg sc "$3" --argjson load "$4" --arg base "$5" \
  '{sched:$sched, rep:$rep, scenario:$sc, load:$load, base:$base}' >>"$OUT/runs.jsonl"; }
hogs() { # $1 prefix-array-name... runs stress-ng in background, sets HPID
  local n=$1 base=$2; shift 2
  local G=(); ((GPU_HOGS)) && G=(bash -c 'exec 3</dev/nvidiactl; exec "$@"' gpu-hog)
  "$@" "${G[@]}" stress-ng --cpu "$n" --timeout "$((DUR + 3))s" --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 &
  HPID=$!; sleep 1
}

for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf* ]] && ! ((SWITCH_ALL)) && PFX=(chrt -e 0)
    # background work (hogs, kernel build) for the tuned-EEVDF references
    BPFX=("${PFX[@]}"); [[ "$s" == eevdf-batch ]] && BPFX=(chrt -b 0); [[ "$s" == eevdf-nice ]] && BPFX=(nice -n 19)
    for load in 0 "$H" "$N" "$((2 * N))"; do
      base="$OUT/raw/$tag-S1-load$load"; HPID=""
      (( load > 0 )) && hogs "$load" "$base" "${BPFX[@]}"
      "${PFX[@]}" "$PROBE" --duration "${DUR}s" --period 1ms --jitter 1ms --seed "$rep" --label "$tag-S1-$load" >"$base.probe.json" 2>/dev/null
      [[ -n "$HPID" ]] && wait "$HPID"; record "$s" "$rep" S1 "$load" "$base"
    done
    for sc in S2 S3 S5 $( ((S6)) && echo S6 ); do
      base="$OUT/raw/$tag-$sc"; hogs "$N" "$base" "${BPFX[@]}"
      case $sc in
        S2) args=(interactive --threads 8) ;;
        S3) args=(interactive --threads 8 --long-pm 50 --long-work 10ms) ;;
        S5) args=(io-disk --threads 4) ;;
        S6) args=(interactive --threads 8 --touch-kb 2048) ;;
      esac
      "${PFX[@]}" "$SYN" "${args[@]}" --duration "${DUR}s" --seed "$rep" --label "$tag-$sc" >"$base.synth.json" 2>/dev/null
      wait "$HPID"; record "$s" "$rep" "$sc" "$N" "$base"
    done
    [[ "$s" == p0* || "$s" == p1* || "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.before-stop.json" 2>/dev/null
    stop_sched "$s"
    [[ "$s" == p0* || "$s" == p1* || "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    scx_exit_check "$s" "$OUT/raw/$tag.loader.log" "$OUT/ejections.txt"
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "!! not disabled after $s" >&2; exit 1; }
  done
done
echo "done: $OUT"

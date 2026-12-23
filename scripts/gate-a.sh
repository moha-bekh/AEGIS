#!/usr/bin/env bash
# Aegis — Gate A: first controlled sched_ext load (partial mode, <= 30 s).
#
#   scripts/gate-a.sh --dry-run          unprivileged: run every precheck, print the plan, load nothing
#   sudo scripts/gate-a.sh               REAL TEST: loads scx_rustland --partial for at most --duration s
#   sudo scripts/gate-a.sh --scheduler aegis   same test with our Phase 01 scheduler (aegis-sched)
#
# Options: --duration N (5..30, default 30)  --scheduler rustland|aegis (default rustland)
#          --aegis-arg FLAG (repeatable, aegis only): extra policy flag, one of --fast-select, --victim-local,
#          --local-dispatch, --local-dispatch-batch, --llc-batch,
#          --no-class-slices, --no-preempt, --no-dsqs, --no-smt, --no-tick-bound,
#          --victim-order=prev|here|locality, --lat-timer-us=N, --clamp-head-pm=N, --profile=p04|p10, --roles=phase16|phase16-media, --pack=N (whitelist: never anything that widens the switch).
#          --ext-hogs N (0..96, default 0): also run N stress-ng CPU hogs as SCHED_EXT during the
#          probe, to exercise the shared DSQ, preemption and slice expiry (contention test).
#          N > nproc: tasks must queue (enqueue, dispatch hits, slice expiry);
#          N < nproc: tasks often alone on their CPU (dispatch re-grants prev's slice, aegis only).
#          Always (aegis): hogs' CPU time (stress-ng rusage) >= 80% of min(N, nproc) x wall, so a
#          scheduler that strands runnable tasks on idle CPUs fails (bug found 2026-11-13);
#          and Aegis' run_ns must match that rusage within 10% (accounting check).
#
# Timeline of the real test:
#   T0        start `timeout -s INT -k 5 N scx_rustland --partial` (SIGINT at N s, SIGKILL at N+5 s)
#   T0+~1s    state must become "enabled"; switch_all must be 0, else immediate abort
#   then      run wakeup-probe as $SUDO_USER under SCHED_EXT (chrt -e 0); per-thread census mid-run
#   T0+N      timeout sends SIGINT -> loader unregisters -> state must be "disabled" within 5 s
#   always    EXIT trap: if state != disabled, run scripts/recover.sh --apply
# Evidence: benchmarks/results/<UTC>-gate-a/ (result.json + raw logs), owned by $SUDO_USER.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
KIND=rustland
PROBE="$ROOT/target/release/wakeup-probe"
RECOVER="$ROOT/scripts/recover.sh"
BPFTOOL="$ROOT/third_party/linux/tools/sched_ext/build/sbin/bpftool"
# Hosts with a read-only root and a container-built toolchain (Steam Deck, docs/steam-deck.md):
# static host tools (stress-ng) live in third_party/bin, which root's secure_path does not cover.
[[ -d "$ROOT/third_party/bin" ]] && PATH="$ROOT/third_party/bin:$PATH"
DURATION=30; DRY=0; HOGS=0; AEGIS_ARGS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) DRY=1; shift ;;
    --duration) DURATION="$2"; shift 2 ;;
    --ext-hogs) HOGS="$2"; shift 2 ;;
    --aegis-arg)
      case "$2" in
        --fast-select|--victim-local|--local-dispatch|--wake-group|--tick-local|--local-timer|--sync-guard|--prev-idle|--no-prev-idle|--victim-drain|--progress-guard|--no-class-slices|--no-preempt|--no-dsqs|--no-smt|--no-tick-bound|--local-dispatch-batch|--llc-batch|--sync-strip|--kthread-boost|--no-kthread-boost|--fair-keep|--sync-learn|--las|--codel|--qos|--las-head|--llc-lat|--cgroup-weight|--queued-wakeup|--cgroup-max|--groups|--auto-bg|--auto-bg-shadow|--no-auto-bg|--enq-immed|--self-boost|--export-classes|--pack-skip-sync|--sync-affine|--no-sync-affine|--victim-lat-yield|--victim-any|--preempt-unknown|--preempt-mixed|--no-preempt-mixed|--victim-not-waker|--batch-lag-preempt|--no-batch-lag-preempt|--gpu-fg|--no-preempt-unknown|--sync-local|--cache-spread|--cache-spread-threads|--cache-queue|--no-fast-dispatch|--cpuperf=util|--cpuperf=class|--wake-llc|--no-wake-llc|--vclock-queued|--vclock-fresh|--no-vclock-fresh|--cp-shadow|--cp-loan|--futex-boost|--gpu-fg-compute|--lat-cpu-cap=0|--lat-cpu-cap=500|--lat-cpu-cap=800|--no-exact-nice|--cgroup-hier|--cgroup-share|--exact-nice|--server) AEGIS_ARGS+=("$2") ;;
        --victim-order=prev|--victim-order=here|--victim-order=locality) AEGIS_ARGS+=(--victim-order "${2#--victim-order=}") ;;
        --profile=p04|--profile=p10) AEGIS_ARGS+=(--profile "${2#--profile=}") ;;
        --unknown-batch-us=[0-9]*) AEGIS_ARGS+=(--unknown-batch-us "${2#--unknown-batch-us=}") ;;
        --unknown-churn-pm=[0-9]*) AEGIS_ARGS+=(--unknown-churn-pm "${2#--unknown-churn-pm=}") ;;
        --lat-cap-gate-pm=[0-9]*) AEGIS_ARGS+=(--lat-cap-gate-pm "${2#--lat-cap-gate-pm=}") ;;
        --futex-boost-mode=[0-9]|--futex-boost-mode=1[0-5]) AEGIS_ARGS+=(--futex-boost-mode "${2#--futex-boost-mode=}") ;;
        --autotune=off|--autotune=observe|--autotune=hill|--autotune=bandit|--autotune=ctx) AEGIS_ARGS+=(--autotune "${2#--autotune=}") ;;
        --roles=phase16|--roles=phase16-media) AEGIS_ARGS+=(--roles "$ROOT/scheduler/roles/${2#--roles=}.roles") ;;
        --pack=[0-9]*) [[ "${2#*=}" =~ ^[0-9]{1,3}$ ]] || { echo "--aegis-arg: bad value: $2" >&2; exit 2; }
          AEGIS_ARGS+=(--pack "${2#*=}") ;;
        --lat-timer-us=[0-9]*|--clamp-head-pm=[0-9]*|--prefcore=[0-9]*|--steal-cold-us=[0-9]*|--realloc=[0-9]*|--codel-target-us=[0-9]*|--las-pm-ns=[0-9]*|--sync-learn-us=[0-9]*|--sync-affine-busy=[0-9]*|--preempt-mixed-pm=[0-9]*|--batch-lag-us=[0-9]*|--batch-lag-mode=[0-9]*) [[ "${2#*=}" =~ ^[0-9]{1,5}$ ]] || { echo "--aegis-arg: bad value: $2" >&2; exit 2; }
          AEGIS_ARGS+=("${2%%=*}" "${2#*=}") ;;
        *) echo "--aegis-arg: not allowed: $2" >&2; exit 2 ;;
      esac; shift 2 ;;
    --scheduler) KIND="$2"; shift 2 ;;
    -h|--help) sed -n '2,17p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

case "$KIND" in
  rustland) SCHED="$ROOT/third_party/scx/target/release/scx_rustland"; OPS_NAME=rustland
            OUTER_TIMEOUT=$DURATION        # SIGINT at exactly DURATION
            load_cmd() { echo "$SCHED" --partial; } ;;
  aegis)    SCHED="$ROOT/target/release/aegis-sched"; OPS_NAME=aegis
            # aegis-sched has its own bounded --duration; timeout stays as an outer guard
            OUTER_TIMEOUT=$((DURATION + 2)) # aegis stops itself at DURATION; timeout is a backstop
            load_cmd() { echo "$SCHED" start --duration "$DURATION" --run-dir "$1/run" "${AEGIS_ARGS[@]}"; } ;;
  *) echo "--scheduler must be rustland or aegis" >&2; exit 2 ;;
esac

# user-space scheduler loaders (kernel threads such as scx_enable_helper are excluded)
loaders() { ps -e -o pid=,ppid=,comm= | awk '$1 != 2 && $2 != 2 && $3 ~ /^(scx_|aegis-sched)/ {print $1" "$3}'; }

S=/sys/kernel/sched_ext
state() { cat $S/state 2>/dev/null || echo unavailable; }
now_ms() { date +%s%3N; }
FAILS=0; CHECKS=()
check() { # check NAME OK(0/1) DETAIL
  local st=PASS; [[ "$2" -eq 0 ]] || { st=FAIL; FAILS=$((FAILS+1)); }
  printf '%-4s  %-30s %s\n' "$st" "$1" "$3"
  CHECKS+=("$(jq -cn --arg n "$1" --arg s "$st" --arg d "$3" '{check:$n,status:$s,detail:$d}')")
}
wait_state() { # wait_state WANTED TIMEOUT_S
  local deadline=$(( $(now_ms) + $2 * 1000 ))
  while (( $(now_ms) < deadline )); do [[ "$(state)" == "$1" ]] && return 0; sleep 0.05; done
  return 1
}

# ------------------------------------------------------------------ prechecks
echo "== prechecks"
[[ "$DURATION" =~ ^[0-9]+$ ]] && (( DURATION >= 5 && DURATION <= 30 )); check duration.bounded $? "duration=${DURATION}s (allowed 5..30)"
[[ "$HOGS" =~ ^[0-9]+$ ]] && (( HOGS <= 96 )); check hogs.bounded $? "ext-hogs=$HOGS (allowed 0..96)"
(( HOGS == 0 )) || command -v stress-ng >/dev/null; check tool.stress_ng $? "$(command -v stress-ng || echo missing)"
[[ "$(state)" == disabled ]]; check scx.initially_disabled $? "state=$(state)"
[[ -z "$(loaders)" ]]; check scx.no_loader $? "$(loaders | tr '\n' ' ')$( [[ -z "$(loaders)" ]] && echo none)"
[[ -x "$SCHED" ]]; check sched.binary $? "$SCHED"
if [[ "$KIND" == rustland ]]; then
  "$SCHED" --help 2>&1 | grep -q -- '--partial'; check sched.supports_partial $? "--partial listed in --help ($("$SCHED" --version 2>&1 | head -1))"
else
  "$SCHED" check >/dev/null 2>&1; check sched.aegis_check $? "aegis-sched check (strict partial + constants, nothing loaded)"
  "$SCHED" start --dry-run --duration "$DURATION" 2>/dev/null | jq -e '.prepared.ops_flags as $f | .prepared.switch_partial_btf as $p | ($f % ($p*2)) >= $p' >/dev/null
  check sched.aegis_dry_run_partial $? "dry-run: ops.flags contains SWITCH_PARTIAL"
fi
PARTIAL_VAL=$("$BPFTOOL" btf dump file /sys/kernel/btf/vmlinux format c 2>/dev/null | awk '/^enum scx_ops_flags \{/{f=1} f&&/SCX_OPS_SWITCH_PARTIAL =/{gsub(/[^0-9]/,"",$3); print $3; exit}')
# bpftool built in a container may not run on the host (newer libcrypto/libLLVM): fall back to
# aegis-sched's own BTF reader (still independent of the scheduler under test for rustland).
if [[ -z "$PARTIAL_VAL" ]] && ! "$BPFTOOL" version >/dev/null 2>&1; then
  PARTIAL_VAL=$("$ROOT/target/release/aegis-sched" start --dry-run 2>/dev/null | jq -r '.prepared.switch_partial_btf // empty')
fi
[[ "${PARTIAL_VAL:-0}" -ne 0 ]]; check btf.switch_partial_enum $? "enum scx_ops_flags::SCX_OPS_SWITCH_PARTIAL=${PARTIAL_VAL:-missing} (scx_rustland reads it from BTF; 0 would silently mean switch-all)"
[[ -x "$PROBE" ]]; check probe.binary $? "$PROBE"
[[ -x "$RECOVER" ]]; check recover.script $? "$RECOVER"
command -v jq >/dev/null; check tool.jq $? "$(command -v jq)"

if [[ $DRY -eq 1 ]]; then
  echo; echo "== dry-run: nothing loaded. The real test would run (as root):"
  echo "   timeout -s INT -k 5 $OUTER_TIMEOUT $(load_cmd '<results>')"
  echo "   runuser -u \${SUDO_USER} -- chrt -e 0 $PROBE --duration $((DURATION - 10))s --label gate-a-ext"
  (( HOGS > 0 )) && echo "   runuser -u \${SUDO_USER} -- chrt -e 0 stress-ng --cpu $HOGS --timeout $((DURATION - 10))s"
  echo "== prechecks: $FAILS failure(s)"; exit $(( FAILS > 0 ))
fi
(( FAILS == 0 )) || { echo "prechecks failed: refusing to load"; exit 1; }
[[ $EUID -eq 0 ]] || { echo "real test must run as root: sudo $0"; exit 1; }
RUSER="${SUDO_USER:-root}"

TS="$(date -u +%Y%m%dT%H%M%SZ)"; SUFFIX=""; (( HOGS > 0 )) && SUFFIX="-hogs$HOGS"
OUT="$ROOT/benchmarks/results/$TS-gate-a-$KIND$SUFFIX"; mkdir -p "$OUT"
CURSOR="$(journalctl -k -n 0 --show-cursor --no-pager 2>/dev/null | sed -n 's/^-- cursor: //p')"
"$RECOVER" >"$OUT/before.txt" 2>&1
SEQ0=$(cat $S/enable_seq)

LOADER_PID=""
cleanup() {
  if [[ -n "$LOADER_PID" ]] && kill -0 "$LOADER_PID" 2>/dev/null; then kill -INT "$LOADER_PID" 2>/dev/null; wait_state disabled 5; fi
  if [[ "$(state)" != disabled ]]; then echo "!! state=$(state): running recover.sh --apply"; "$RECOVER" --apply | tee "$OUT/recover.txt"; fi
  [[ -n "${RUSER:-}" && -d "${OUT:-}" ]] && chown -R "$RUSER": "$OUT" 2>/dev/null
}
trap cleanup EXIT
trap 'echo "!! interrupted"; exit 130' INT TERM

# ------------------------------------------------------------------ load
echo "== loading $KIND (max ${OUTER_TIMEOUT}s, SIGKILL at $((OUTER_TIMEOUT+5))s)"
T0=$(now_ms)
# shellcheck disable=SC2046
timeout -s INT -k 5 "$OUTER_TIMEOUT" $(load_cmd "$OUT") >"$OUT/loader.log" 2>&1 &
TIMEOUT_PID=$!
wait_state enabled 10; ok=$?; T_EN=$(now_ms)
LOADER_PID=$(pgrep -P "$TIMEOUT_PID" | head -1)
check scx.became_enabled $ok "state=$(state) after $((T_EN - T0)) ms; ops=$(cat $S/root/ops 2>/dev/null)"
OPS_NOW="$(cat $S/root/ops 2>/dev/null)"
# scx_rustland suffixes its version to the ops name (rustland_1.1.4_...): accept NAME or NAME_*
[[ "$OPS_NOW" == "$OPS_NAME" || "$OPS_NOW" == "${OPS_NAME}_"* ]]; check scx.expected_ops $? "ops=$OPS_NOW (expected $OPS_NAME or ${OPS_NAME}_*)"
(( ok == 0 )) || { echo "scheduler did not enable: see $OUT/loader.log"; exit 1; }
SW=$(cat $S/switch_all)
[[ "$SW" == 0 ]]; check scx.partial_mode $? "switch_all=$SW"
if [[ "$SW" != 0 ]]; then echo "!! switch-all detected: aborting now"; exit 1; fi
SEQ1=$(cat $S/enable_seq)
(( SEQ1 == SEQ0 + 1 )); check scx.enable_seq_incremented $? "enable_seq $SEQ0 -> $SEQ1"
cat $S/root/events >"$OUT/events.start.txt" 2>/dev/null

# ------------------------------------------------------------------ probe under SCHED_EXT
PDUR=$((DURATION - 10)); (( PDUR < 3 )) && PDUR=3
runuser -u "$RUSER" -- chrt -e 0 "$PROBE" --duration "${PDUR}s" --warmup 200ms --label gate-a-ext \
  >"$OUT/probe.json" 2>"$OUT/probe.log" &
PROBE_WRAP=$!
HOGS_WRAP=""
if (( HOGS > 0 )); then
  install -o "$RUSER" -m 644 /dev/null "$OUT/stress.yaml"   # $OUT is root-owned until the end
  runuser -u "$RUSER" -- chrt -e 0 stress-ng --cpu "$HOGS" --timeout "${PDUR}s" --metrics --yaml "$OUT/stress.yaml" -q \
    >"$OUT/stress.log" 2>&1 &
  HOGS_WRAP=$!
fi
sleep "$(( PDUR / 2 ))"
PROBE_PID=$(pgrep -n -f 'wakeup-probe .*gate-a-ext')
# The census walks /proc while threads come and go; under load it has (twice in ~50 runs)
# printed nothing, which read as a spurious violation. Retry an empty census, keep each attempt.
for _try in 1 2 3; do
  CENSUS="$("$RECOVER" --census)"; echo "$CENSUS" >>"$OUT/census.during.txt"
  [[ "$CENSUS" == *violations* ]] && break
  sleep 0.2
done
[[ "$KIND" == aegis ]] && "$SCHED" status --json --run-dir "$OUT/run" >"$OUT/status.during.json" 2>&1
PROBE_EXT=$(awk '/^ext\.enabled/{print $NF}' /proc/"$PROBE_PID"/task/*/sched 2>/dev/null | sort -u | tr '\n' ' ')
# list every thread on sched_ext, for the record
for f in /proc/[0-9]*/task/[0-9]*/sched; do
  awk -v f="$f" 'FNR==1{h=$0} /^policy /{p=$NF} /^ext\.enabled/{if($NF==1) print f, p, h}' "$f" 2>/dev/null
done >"$OUT/threads-on-ext.txt"
VIOL=$(sed -n 's/.* \([0-9]*\) violations/\1/p' <<<"$CENSUS")
[[ "$VIOL" == 0 ]]; check ext.only_sched_ext_tasks $? "$CENSUS"
[[ "$PROBE_EXT" == *1* ]]; check probe.on_sched_ext $? "probe threads ext.enabled = ${PROBE_EXT:-?}"
SAMPLE_FAIR=$(awk '/^ext\.enabled/{print $NF}' /proc/1/sched /proc/"$(pgrep -x tailscaled | head -1)"/sched 2>/dev/null | tr '\n' ' ')
[[ "$SAMPLE_FAIR" != *1* ]]; check fair.untouched $? "systemd + tailscaled ext.enabled = $SAMPLE_FAIR"
wait "$PROBE_WRAP"; PRC=$?
[[ -n "$HOGS_WRAP" ]] && wait "$HOGS_WRAP"
jq -e '.policy=="SCHED_EXT" and .latency.count>0' "$OUT/probe.json" >/dev/null 2>&1; check probe.completed $? "rc=$PRC $(cat "$OUT/probe.log")"
cat $S/root/events >"$OUT/events.end.txt" 2>/dev/null

# ------------------------------------------------------------------ shutdown via timeout
echo "== waiting for timeout to stop the loader"
wait "$TIMEOUT_PID"; TRC=$?; T_EXIT=$(now_ms)
wait_state disabled 5; ok=$?; T_DIS=$(now_ms)
check scx.disabled_after_timeout $ok "timeout rc=$TRC (124=stopped by SIGINT, 137=needed SIGKILL); loader ran $(( (T_EXIT - T0) / 1000 ))s; disabled $((T_DIS - T_EXIT)) ms after exit"
if [[ "$KIND" == rustland ]]; then
  [[ $TRC -eq 124 ]]; check loader.graceful_sigint $? "rc=$TRC (expected 124: SIGINT from timeout)"
else
  [[ $TRC -eq 0 ]]; check loader.graceful_own_duration $? "rc=$TRC (expected 0: aegis-sched stopped at its own --duration)"
  ST="$OUT/run/stats.json"
  jq -e '.running == false' "$ST" >/dev/null 2>&1; check aegis.stats_final $? "$ST"
  jq -e '.totals.enable > 0 and .totals.init_task > .totals.enable' "$ST" >/dev/null 2>&1
  check aegis.partial_by_counters $? "init_task=$(jq .totals.init_task "$ST" 2>/dev/null) (all tasks) > enable=$(jq .totals.enable "$ST" 2>/dev/null) (SCHED_EXT tasks only)"
  jq -e '.totals.running > 0 and .totals.run_ns > 0' "$ST" >/dev/null 2>&1
  check aegis.scheduled_something $? "running=$(jq .totals.running "$ST" 2>/dev/null) run_ns=$(jq .totals.run_ns "$ST" 2>/dev/null)"
  BAD_EXACT=$(jq -r '[.invariants[] | select(.exact and (.holds|not)) | .name] | join(",")' "$ST" 2>/dev/null)
  [[ -z "$BAD_EXACT" ]]; check aegis.exact_invariants $? "failed: ${BAD_EXACT:-none} (see stats.json .invariants)"
  WARN_INV=$(jq -r '[.invariants[] | select((.exact|not) and (.holds|not)) | .name] | join(",")' "$ST" 2>/dev/null)
  check aegis.approx_invariants 0 "not holding (informative): ${WARN_INV:-none}"
  EXIT_KIND=$(jq -r ".exit.kind_name // \"none\"" "$ST" 2>/dev/null)
  [[ "$EXIT_KIND" == SCX_EXIT_UNREG* ]]; check aegis.clean_exit $? "exit=$(jq -c '.exit' "$ST" 2>/dev/null)"
  check aegis.kernel_events 0 "$(jq -c '[.kernel_events[] | select(.[1] != 0)]' "$ST" 2>/dev/null)"
  NCPU=$(nproc)
  if (( HOGS > 0 )); then
    jq -e '.totals.enqueue > 0' "$ST" >/dev/null 2>&1; check aegis.contention_enqueue $? "enqueue=$(jq .totals.enqueue "$ST" 2>/dev/null)"
    jq -e '.totals.enable >= 3' "$ST" >/dev/null 2>&1; check aegis.hogs_enrolled $? "enable=$(jq .totals.enable "$ST" 2>/dev/null) (probe 2 threads + hogs)"
    # Throughput: hogs never sleep, so with free CPUs they must actually get them. Measured
    # independently of our BPF accounting: stress-ng's rusage (user+sys) over its wall time.
    # Then cross-check our exact run_ns against it (run_ns also has the probe: a few ms).
    read -r SNG_CPU SNG_WALL < <(awk '/instances:/{exit} /user-time:/{u=$2} /system-time:/{s=$2} /wall-clock-time:/{w=$2} END{print u+s, w}' "$OUT/stress.yaml" 2>/dev/null)
    SHARE=$(awk -v c="${SNG_CPU:-0}" -v w="${SNG_WALL:-0}" -v n=$(( HOGS < NCPU ? HOGS : NCPU )) 'BEGIN{printf "%.3f", (w>0 ? c/(n*w) : 0)}')
    awk -v s="$SHARE" 'BEGIN{exit !(s >= 0.8)}'
    check aegis.hogs_cpu_share $? "stress-ng (user+sys) / (min(hogs,nproc) x wall ${SNG_WALL:-?}s) = $SHARE (expected >= 0.8)"
    RATIO=$(jq -r --arg c "${SNG_CPU:-0}" 'if ($c|tonumber) > 0 then (.totals.run_ns / 1e9 / ($c|tonumber)) else 0 end' "$ST" 2>/dev/null)
    awk -v r="${RATIO:-0}" 'BEGIN{exit !(r >= 0.95 && r <= 1.05)}'
    check aegis.run_ns_matches_rusage $? "run_ns / stress-ng cpu time = $(awk -v r="${RATIO:-0}" 'BEGIN{printf "%.3f", r}') (expected 0.95..1.05)"
  fi
  if (( HOGS > NCPU )); then
    jq -e '.totals.dispatch_hit > 0 and .totals.stop_slice_expired > 0' "$ST" >/dev/null 2>&1
    check aegis.contention_queueing $? "dispatch_hit=$(jq .totals.dispatch_hit "$ST" 2>/dev/null) stop_slice_expired=$(jq .totals.stop_slice_expired "$ST" 2>/dev/null)"
  elif (( HOGS > 0 )); then
    jq -e '.totals.keep_prev > 0' "$ST" >/dev/null 2>&1
    check aegis.keep_prev_regrants $? "keep_prev=$(jq .totals.keep_prev "$ST" 2>/dev/null) (hogs alone on their CPU get our slice back)"
  fi

fi
LOADER_PID=""
CENSUS_AFTER="$("$RECOVER" --census)"; echo "$CENSUS_AFTER" >"$OUT/census.after.txt"
grep -q ' 0 on sched_ext' <<<"$CENSUS_AFTER"; check ext.empty_after $? "$CENSUS_AFTER"

# ------------------------------------------------------------------ kernel logs
if [[ -n "$CURSOR" ]]; then journalctl -k --after-cursor "$CURSOR" --no-pager >"$OUT/kernel.log" 2>&1
else journalctl -k --since "-$((DURATION + 60))s" --no-pager >"$OUT/kernel.log" 2>&1; fi
CRIT=$(grep -iE 'BUG:|Oops|WARNING:|Call Trace|stall|watchdog|panic|scx_bpf_error|runnable task|error' "$OUT/kernel.log" | grep -v 'sched_ext: BPF scheduler .* (enabled|disabled)' || true)
[[ -z "$CRIT" ]]; check logs.no_critical $? "$( [[ -z "$CRIT" ]] && echo "none; sched_ext lines: $(grep -c sched_ext "$OUT/kernel.log")" || echo "$CRIT" | head -3 | tr '\n' '|')"
grep -i 'sched_ext' "$OUT/kernel.log" | sed 's/^/   kernel: /'
"$RECOVER" >"$OUT/after.txt" 2>&1

printf '%s\n' "${CHECKS[@]}" | jq -s --arg ts "$TS" --arg sched "$("$SCHED" --version 2>&1 | head -1)" \
  --arg kernel "$(uname -r)" --argjson dur "$DURATION" --argjson fails "$FAILS" \
  --argjson hogs "$HOGS" \
  '{schema:"aegis.gate-a/v1", timestamp_utc:$ts, kernel:$kernel, scheduler:$sched, mode:"partial", ext_hogs:$hogs,
    duration_s:$dur, failures:$fails, checks:.}' >"$OUT/result.json"
echo; echo "== Gate A: $FAILS failure(s). Evidence: $OUT"
exit $(( FAILS > 0 ))

#!/usr/bin/env bash
# Aegis — Phase 13: offline wake-graph measurement (who wakes whom), EEVDF only.
#
#   benchmarks/scripts/wakegraph.sh [--reps 2] [--only hb24,hb24p,hb4,pp,iopipe,inter,rpc,rpcchain,kbuild]
#
# Never loads a scheduler and never uses sudo: everything runs in the fair class (EEVDF). Meant to
# run under `DEVLOCK_AGENT=<name> scripts/devlock.sh build -- benchmarks/scripts/wakegraph.sh`.
#
# Each workload runs twice per repetition:
#   plain   the workload alone (its own throughput / latency, the reference for the observer effect)
#   omn     the workload launched BY omn, which follows its process tree with two raw traces:
#             sched.wakeup  (raw_tp sched_waking, in the waker's context: waker tid/comm, waker
#                            cpu, interrupt context, wakee tid/comm)
#             sched.slices  (raw_tp sched_switch: one record per slice: cpu, run_ns, state at
#                            switch-out, wake_ns)
#           written as ndjson, then reduced by wakegraph-report.py to compact CSV (gzip) and the
#           ndjson removed (it is ~650 bytes per event).
# Workloads (N = nproc):
#   hb24    perf bench sched messaging -g 24 -l HB_LOOPS        (sockets, Phase 09 R5 shape)
#   hb24p   perf bench sched messaging -p -g 24 -l HB_LOOPS     (pipes)
#   hb4     perf bench sched messaging -g 4 -l 4*HB_LOOPS       (fewer groups, lower rate)
#   pp      synth-load pingpong --threads 8 --work 5..20us      (4 pipe pairs)
#   iopipe  synth-load io-pipe --threads 8 --rate 1000          (1 feeder -> 8 workers)
#   inter   synth-load interactive --threads 8                  (timer wakeups only: control)
#   rpc     synth-load rpc --clients 24 --servers 4 --req-us 20 (many-to-one, back to back)
#   rpcchain synth-load rpc --clients 24 --servers 4 --backends 2 --req-us 10 --backend-us 10
#           --think-us 200                                      (request chain + think time)
#   kbuild  make -jN kernel/ (linux 7.2.11 defconfig, private object dir ~/.cache/aegis/kbuild-p13)
# Output: benchmarks/results/<UTC>-p13-wakegraph/; report: wakegraph-report.py report <dir>.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BIN="${AEGIS_BIN:-$ROOT/target/release}"; SYN="$BIN/synth-load"
OMN="${OMN:-$(command -v omn || echo "$HOME/.local/bin/omn")}"
KSRC="$HOME/.cache/aegis/apps/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild-p13"
REP="$ROOT/benchmarks/scripts/wakegraph-report.py"
REPS=2; ONLY="hb24,hb24p,hb4,pp,iopipe,inter,rpc,rpcchain,kbuild"; HB_LOOPS=1500; DUR=3
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    --hb-loops) HB_LOOPS="$2"; shift 2 ;; --dur) DUR="$2"; shift 2 ;;
    -h|--help) sed -n '2,30p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc)
IFS=, read -ra WL <<<"$ONLY"
for b in "$SYN" "$OMN"; do [[ -x "$b" ]] || { echo "missing $b" >&2; exit 1; }; done
for t in jq perf python3 gzip; do command -v "$t" >/dev/null || { echo "missing tool $t" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled: EEVDF only" >&2; exit 1; }
for src in sched.wakeup sched.slices; do
  "$OMN" list "$src" 2>/dev/null | grep -q 'usable through' || { echo "omn cannot serve $src (getcap $OMN)" >&2; exit 1; }
done
need_k=0; for w in "${WL[@]}"; do [[ "$w" == kbuild ]] && need_k=1; done
if ((need_k)); then
  [[ -e "$KSRC/Makefile" ]] || { echo "missing $KSRC (phase09.sh --prepare)" >&2; exit 1; }
  if [[ ! -e "$KOBJ/include/generated/autoconf.h" ]]; then
    echo "preparing private kernel object dir $KOBJ"
    mkdir -p "$KOBJ" && make -s -C "$KSRC" O="$KOBJ" defconfig && make -s -C "$KSRC" O="$KOBJ" -j"$N" prepare || exit 1
  fi
fi

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-p13-wakegraph"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
for c in /sys/devices/system/cpu/cpu[0-9]*; do
  echo "${c##*cpu} $(cat "$c/cache/index3/id") $(cat "$c/topology/core_id") $(cat "$c/topology/thread_siblings_list")"
done | sort -n >"$OUT/topology.txt"
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg only "$ONLY" --argjson reps "$REPS" --argjson n "$N" --argjson hb "$HB_LOOPS" --argjson dur "$DUR" \
   --arg omn "$("$OMN" --version 2>&1)" --arg omncaps "$(getcap "$OMN" 2>/dev/null)" \
   --arg perf "$(perf --version 2>&1)" --arg kernel "$(uname -r)" \
   --arg gov "$(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor 2>/dev/null)" \
   '{schema:"aegis.p13-wakegraph/v1", commit:$c, dirty_files:($d|tonumber), workloads:($only|split(",")),
     reps:$reps, nproc:$n, hb_loops:$hb, synth_duration_s:$dur, scheduler:"EEVDF (fair class), nothing loaded",
     kernel:$kernel, governor:$gov, versions:{omn:$omn, omn_caps:$omncaps, perf:$perf, linux_src:"7.2.11 defconfig"},
     omn_requests:"sched.wakeup + sched.slices, mode trace, emit raw, target = launched tree",
     order:"per repetition: workloads in the given order, plain run then omn run"}' >"$OUT/campaign.json"

cmd_of() { # $1 workload $2 base -> prints the argv, one word per line
  case "$1" in
    hb24) printf '%s\n' perf bench sched messaging -g 24 -l "$HB_LOOPS" ;;
    hb24p) printf '%s\n' perf bench sched messaging -p -g 24 -l "$HB_LOOPS" ;;
    hb4) printf '%s\n' perf bench sched messaging -g 4 -l "$((4 * HB_LOOPS))" ;;
    pp) printf '%s\n' "$SYN" pingpong --threads 8 --work-min 5us --work-max 20us --duration "${DUR}s" ;;
    iopipe) printf '%s\n' "$SYN" io-pipe --threads 8 --rate 1000 --duration "${DUR}s" ;;
    inter) printf '%s\n' "$SYN" interactive --threads 8 --duration "${DUR}s" ;;
    rpc) printf '%s\n' "$SYN" rpc --clients 24 --servers 4 --req-us 20 --duration "${DUR}s" ;;
    rpcchain) printf '%s\n' "$SYN" rpc --clients 24 --servers 4 --backends 2 --req-us 10 --backend-us 10 --think-us 200 --duration "${DUR}s" ;;
    kbuild) printf '%s\n' make -s -C "$KSRC" O="$KOBJ" -j"$N" kernel/ ;;
    *) echo "unknown workload $1" >&2; return 1 ;;
  esac
}
pre_run() { [[ "$1" == kbuild ]] && { rm -rf "$KOBJ/kernel"; sync; }; return 0; }
now() { date +%s.%N; }

for rep in $(seq 1 "$REPS"); do
  for w in "${WL[@]}"; do
    mapfile -t ARGV < <(cmd_of "$w") || exit 2
    base="$OUT/raw/$w-r$rep"
    # plain
    pre_run "$w"; t0=$(now)
    "${ARGV[@]}" >"$base.plain.out" 2>"$base.plain.err"; rp=$?
    tp=$(echo "$(now) - $t0" | bc)
    # under omn
    pre_run "$w"; t0=$(now)
    "$OMN" trace sched.wakeup,sched.slices -m trace -e raw --format ndjson -o "$base.omn.d" \
      --program-stdout "$base.omn.out" --program-stderr "$base.omn.perr" -- "${ARGV[@]}" \
      >/dev/null 2>"$base.omn.err"; ro=$?
    to=$(echo "$(now) - $t0" | bc)
    python3 -I "$REP" reduce "$base.omn.d" --topology "$OUT/topology.txt" >"$base.reduce.log" 2>&1; rr=$?
    ((rr == 0)) && rm -f "$base.omn.d/results.ndjson"
    jq -nc --arg w "$w" --argjson rep "$rep" --arg base "$base" --argjson rp "$rp" --argjson ro "$ro" \
       --argjson rr "$rr" --argjson tp "$tp" --argjson to "$to" --arg argv "${ARGV[*]}" \
       '{workload:$w, rep:$rep, base:$base, argv:$argv, rc:{plain:$rp, omn:$ro, reduce:$rr}, wall_s:{plain:$tp, omn:$to}}' \
       >>"$OUT/runs.jsonl"
    echo "  r$rep $w: plain rc=$rp ${tp%.*}s, omn rc=$ro ${to%.*}s, reduce rc=$rr"
  done
done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || echo "!! sched_ext enabled by someone else during the run" >&2
# files > 1 MB stay on the machine, not in git
find "$OUT" -type f -size +1M -printf '%P\n' | sort >"$OUT/.gitignore"
python3 -I "$REP" report "$OUT" >"$OUT/report.md" 2>"$OUT/report.err" && echo "report -> $OUT/report.md"

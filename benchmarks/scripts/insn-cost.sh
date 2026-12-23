#!/usr/bin/env bash
# Aegis — instructions per scheduling callback (a hardware-independent cost of the policy code).
#
#   benchmarks/scripts/insn-cost.sh [--cfgs aegis,nullsel,lavd,rusty,rustland] [--only I8N,SVC]
#                                   [--reps 1] [--dur 10] [--detail 8]
#
# For each sched_ext scheduler (partial mode; measured tasks run SCHED_EXT through chrt -e 0):
#   - the scheduler's BPF programs are found as the new fentry:bpf:<id>:<name> targets after start;
#   - `perf stat -a -b <id> -e instructions,cycles` counts, per program, only what runs inside it
#     (its body, its subprograms and the kernel helpers/kfuncs it calls) through perf's own
#     fentry/fexit; a bpf_timer callback runs outside its program and is not counted;
#   - passes on the same workload, each with the machine's context switches and wakeups
#     (`perf stat -a`) in its own window: A = bpftrace counts the runs of every program; B = one
#     perf counter over all the scheduler's programs (the total); C = one perf counter per program
#     for the --detail most frequent ones (instructions per run = C's rate / A's rate).
# Scenarios: I8N 8 interactive threads (synth-load) + N stress-ng hogs; SVC synth-load svc 24
# clients. scx_rustland decides in user space: only its BPF side is counted (marked in the report).
# scx_nullsel (select_cpu only, kernel defaults elsewhere) is the floor: it bounds the measurement's
# own overhead (perf's two counter reads) plus a trivial body.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; SYN="$ROOT/target/release/synth-load"
SCX="$ROOT/third_party/scx/target/release"; NULLSEL="$ROOT/target/scx-ref-build/build/bin/scx_nullsel"
CFGS="aegis,nullsel,lavd,rusty,rustland"; ONLY="I8N,SVC"; REPS=1; DUR=10; DETAIL=8
while [[ $# -gt 0 ]]; do
  case "$1" in
    --cfgs) CFGS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;; --reps) REPS="$2"; shift 2 ;;
    --dur) DUR="$2"; shift 2 ;; --detail) DETAIL="$2"; shift 2 ;; -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc); ST=/sys/kernel/sched_ext/state
[[ "$(cat $ST)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
IFS=, read -ra CL <<<"$CFGS"; IFS=, read -ra SL <<<"$ONLY"
OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-insn-cost"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg cf "$CFGS" --arg only "$ONLY" --argjson reps "$REPS" \
   --argjson dur "$DUR" --argjson detail "$DETAIL" --argjson n "$N" --arg k "$(uname -r)" --arg perf "$(perf version)" \
   --arg bt "$(bpftrace --version)" --arg gov "$(cat /sys/devices/system/cpu/cpufreq/policy0/scaling_governor)" \
   --arg cpu "$(awk -F': ' '/model name/ {print $2; exit}' /proc/cpuinfo)" \
   '{schema:"aegis.insn-cost/v1", commit:$c, cfgs:($cf|split(",")), scenarios:($only|split(",")), reps:$reps,
     duration_s:$dur, detail:$detail, nproc:$n, kernel:$k, perf:$perf, bpftrace:$bt, governor:$gov, cpu:$cpu,
     mode:"partial (chrt -e 0)"}' >"$OUT/campaign.json"

progs() { sudo -n /usr/bin/bpftrace -l 'fentry:bpf:*' 2>/dev/null | sort -u; }
SPID=""
start_cfg() { # $1 cfg $2 tag
  case "$1" in
    aegis) sudo -n "$A" start --duration 600 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    nullsel) sudo -n "$NULLSEL" -p >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    lavd|rusty|rustland) sudo -n "$SCX/scx_$1" --partial >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    *) echo "unknown cfg $1" >&2; return 1 ;;
  esac
  for _ in $(seq 150); do [[ "$(cat $ST)" == enabled ]] && return 0; sleep 0.1; done
  return 1
}
stop_cfg() { # $1 cfg
  case "$1" in
    aegis) sudo -n "$A" stop >/dev/null 2>&1 ;;
    nullsel) sudo -n /usr/bin/pkill -INT -x scx_nullsel ;;
    *) sudo -n /usr/bin/pkill -INT -x "scx_$1" ;;
  esac
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat $ST)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() {
  # perf and bpftrace run as root and stop on their own (sleep DUR / interval exit): wait for them
  wait 2>/dev/null
  pkill -x stress-ng 2>/dev/null; pkill -x synth-load 2>/dev/null
  [[ "$(cat $ST)" == disabled ]] || { stop_cfg aegis; for c in nullsel lavd rusty rustland; do stop_cfg "$c"; done; }
  echo "sched_ext_state_end=$(cat $ST)" >>"$OUT/end.txt"
}
trap cleanup EXIT; trap 'exit 130' INT TERM

PP=()
machine() { # $1 file tag: the machine's scheduling events in the same window
  sudo -n /usr/bin/perf stat -a -x, -e context-switches,sched:sched_wakeup -o "$OUT/raw/$1.machine.csv" -- sleep "$DUR" & PP+=($!)
  sleep 0.5
}
workload() { # $1 scenario $2 file tag
  case "$1" in
    I8N) chrt -e 0 stress-ng --cpu "$N" --timeout "$((DUR - 1))s" -q >/dev/null 2>&1 & local hp=$!
         chrt -e 0 "$SYN" interactive --threads 8 --duration "$((DUR - 2))s" --seed "$rep" >"$OUT/raw/$2.synth.json" 2>"$OUT/raw/$2.err"
         wait "$hp" ;;
    SVC) chrt -e 0 "$SYN" svc --clients 24 --duration "$((DUR - 2))s" --seed "$rep" >"$OUT/raw/$2.svc.json" 2>"$OUT/raw/$2.err" ;;
  esac
}
wait_all() { for p in "${PP[@]}"; do wait "$p"; done; PP=(); }
progs >"$OUT/progs-before.txt"
: >"$OUT/status.tsv"
for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#CL[@]} )); ORDER=("${CL[@]:k}" "${CL[@]:0:k}")
  for c in "${ORDER[@]}"; do
    for sc in "${SL[@]}"; do
      tag="r$rep-$c-$sc"; echo "[insn $(date +%T)] $tag"
      # a stopped scheduler's programs can stay loaded for a few seconds (its loader exits
      # slowly): wait until the list is back to the campaign's start, then snapshot it again
      for _ in $(seq 60); do [[ "$(progs | comm -13 "$OUT/progs-before.txt" - | wc -l)" == 0 ]] && break; sleep 0.5; done
      progs >"$OUT/raw/$tag.progs-before.txt"
      if ! start_cfg "$c" "$tag"; then printf '%s\t%s\t%s\tfail\n' "$rep" "$c" "$sc" >>"$OUT/status.tsv"; stop_cfg "$c"; continue; fi
      sleep 1
      progs | comm -13 "$OUT/raw/$tag.progs-before.txt" - >"$OUT/raw/$tag.progs.txt"
      if [[ ! -s "$OUT/raw/$tag.progs.txt" ]]; then echo "no new BPF programs for $c" >&2; stop_cfg "$c"; continue; fi
      # one counter per program id (bpftrace also lists its subprograms under the same id); the
      # program's name is its callback (prefix aegis_/lavd_/rusty_/rustland_/nullsel_) if any
      awk -F: '{id=$3; nm=$4; if (!(id in m) || nm ~ /^(aegis|lavd|rusty|rustland|nullsel)_/) m[id]=nm}
               END {for (i in m) print i, m[i]}' "$OUT/raw/$tag.progs.txt" | sort -n >"$OUT/raw/$tag.ids.txt"
      # probes on the programs themselves only: with their subprograms in the same bpftrace script,
      # the smoke test lost the runs of most callbacks
      PROBES=$(while read -r id nm; do printf 'fentry:bpf:%s:%s\n' "$id" "$nm"; done <"$OUT/raw/$tag.ids.txt" | paste -sd,)
      # pass A: runs of every program (bpftrace alone: with perf attached to the same programs it
      # lost runs in the smoke test)
      sudo -n /usr/bin/bpftrace -e "$PROBES { @runs[probe] = count(); } interval:s:$DUR { exit(); }" \
        >"$OUT/raw/$tag.runs.txt" 2>"$OUT/raw/$tag.bpftrace.err" & BT=$!
      for _ in $(seq 100); do grep -q Attached "$OUT/raw/$tag.bpftrace.err" 2>/dev/null && break; sleep 0.1; done
      machine "$tag.A"; workload "$sc" "$tag.A"; wait_all; wait "$BT"
      # pass B: all the scheduler's programs in one counter (2 hardware counters, no multiplexing)
      IDS=$(cut -d' ' -f1 "$OUT/raw/$tag.ids.txt" | paste -sd,)
      sudo -n /usr/bin/perf stat -a -x, -e instructions,cycles -b "$IDS" -o "$OUT/raw/$tag.B.total.csv" -- sleep "$DUR" & PP+=($!)
      machine "$tag.B"; workload "$sc" "$tag.B"; wait_all
      # pass C: one pass per program that ran in pass A, the most frequent first, at most $DETAIL
      if [[ "$DETAIL" -gt 0 ]]; then
        python3 - "$OUT/raw/$tag.runs.txt" "$OUT/raw/$tag.ids.txt" "$DETAIL" >"$OUT/raw/$tag.hot.txt" <<'PY'
import re, sys
runs = {}
for m in re.finditer(r"@runs\[fentry:bpf:(\d+):([^\]]+)\]: (\d+)", open(sys.argv[1]).read()):
    runs[m.group(1)] = max(runs.get(m.group(1), 0), int(m.group(3)))
ids = dict(l.split() for l in open(sys.argv[2]) if l.strip())
for i in sorted((i for i in ids if runs.get(i, 0) > 0), key=lambda i: -runs[i])[: int(sys.argv[3])]:
    print(i, ids[i])
PY
        while read -r id nm; do
          sudo -n /usr/bin/perf stat -a -x, -e instructions,cycles -b "$id" -o "$OUT/raw/$tag.C.$nm.csv" -- sleep "$DUR" & PP+=($!)
          machine "$tag.C.$nm"; workload "$sc" "$tag.C.$nm"; wait_all
        done <"$OUT/raw/$tag.hot.txt"
      fi
      alive=yes; [[ "$(cat $ST)" == enabled ]] || alive=no
      stop_cfg "$c"
      printf '%s\t%s\t%s\tok\t%s\n' "$rep" "$c" "$sc" "$alive" >>"$OUT/status.tsv"
      [[ "$(cat $ST)" == disabled ]] || { echo "sched_ext $(cat $ST) after $c" >&2; exit 1; }
    done
  done
done
echo "[insn $(date +%T)] done -> $OUT"

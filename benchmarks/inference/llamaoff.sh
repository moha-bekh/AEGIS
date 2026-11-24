#!/usr/bin/env bash
# Aegis — INF-04: llama.cpp with partial GPU offload, CPU threads on the critical path.
#
#   benchmarks/inference/llamaoff.sh [--scheds eevdf,aegis,aegis-gpu] [--loads none,hogs48]
#                                    [--rounds 3] [--ngl 18] [--threads 12] [--reps 3] [--gen 128]
#                                    [--probe-window 20s] [--hogs-timeout 900] [--poll 50] [--dry-run]
#
# Literature: Sugiura et al., arXiv 2611.01393 (layer-wise CPU-GPU scheduling on memory-limited
# consumer GPUs): when a model exceeds VRAM, part of the layers run on the CPU during decode.
# Here the 3B Q4_K_M model fits, so the offload is forced: --ngl 18 of its 36 layers on the GPU,
# the other 18 on --threads CPU threads (llama.cpp spin barriers). Every decode token then waits
# for the CPU threads: CPU-bound by behaviour, critical for the application, and a GPU device
# holder (the --gpu-fg worst case of ADR 0033 is a CPU-heavy holder).
# Per step: llama-bench tg128 x 3 repetitions (jsonl) under chrt -e 0, beside the load, with
# back-to-back 20 s wakeup-probe windows (desktop-side latency). Partial mode only; configs:
# eevdf (no scheduler), aegis (default), aegis-gpu (--gpu-fg), aegis-x ($AEGIS_X).
# Loads: none; hogsN = stress-ng --cpu N under chrt -e 0 (bogo ops/s = background work), stopped
# after the bench or at --hogs-timeout s; the start/end of the load go into runs.jsonl so the report
# counts only the repetitions that ended under load. --poll is llama.cpp's barrier polling level
# (50 = default spin-then-wait, 0 = threads sleep at barriers).
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; PROBE="$ROOT/target/release/wakeup-probe"
LAB="${AEGIS_INF_LAB:-$HOME/.cache/aegis/inference}"; LB="$LAB/llama-cuda/bin/llama-bench"
MODEL="$(ls "$LAB"/hf/hub/models--Qwen--Qwen2.5-3B-Instruct-GGUF/snapshots/*/qwen2.5-3b-instruct-q4_k_m.gguf 2>/dev/null | head -1)"
SCHEDS="eevdf,aegis,aegis-gpu"; LOADS="none,hogs48"; ROUNDS=3; NGL=18; THR=12; DRY=0
REPS=3; GEN=128; PWIN=20s; HTO=900; POLL=50
while [[ $# -gt 0 ]]; do
  case "$1" in
    --scheds) SCHEDS="$2"; shift 2 ;; --loads) LOADS="$2"; shift 2 ;; --rounds) ROUNDS="$2"; shift 2 ;;
    --ngl) NGL="$2"; shift 2 ;; --threads) THR="$2"; shift 2 ;; --dry-run) DRY=1; shift ;;
    --reps) REPS="$2"; shift 2 ;; --gen) GEN="$2"; shift 2 ;; --probe-window) PWIN="$2"; shift 2 ;;
    --hogs-timeout) HTO="$2"; shift 2 ;; --poll) POLL="$2"; shift 2 ;;
    -h|--help) sed -n '2,25p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra LL <<<"$LOADS"
for s in "${SL[@]}"; do case "$s" in eevdf|aegis|aegis-gpu|aegis-x) ;; *) echo "unknown config $s" >&2; exit 2 ;; esac; done
for l in "${LL[@]}"; do [[ "$l" == none || "$l" =~ ^hogs[0-9]+$ ]] || { echo "unknown load $l" >&2; exit 2; }; done
for b in "$A" "$PROBE" "$LB" "$MODEL"; do [[ -e "$b" ]] || { echo "missing $b" >&2; exit 1; }; done
for t in stress-ng jq nvidia-smi; do command -v "$t" >/dev/null || { echo "missing tool $t" >&2; exit 1; }; done
if ((DRY)); then echo "dry run OK: scheds=${SL[*]} loads=${LL[*]} rounds=$ROUNDS ngl=$NGL threads=$THR reps=$REPS gen=$GEN probe=$PWIN hogs-timeout=$HTO poll=$POLL model=$MODEL"; exit 0; fi
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
sudo -n "$A" --version >/dev/null || { echo "sudo -n aegis-sched not allowed" >&2; exit 1; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-llamaoff"; mkdir -p "$OUT/raw"; echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg k "$(uname -r)" --arg scheds "$SCHEDS" --arg loads "$LOADS" \
  --argjson rounds "$ROUNDS" --argjson ngl "$NGL" --argjson thr "$THR" --arg model "$MODEL" \
  --arg gen "$GEN" --arg reps "$REPS" --arg pwin "$PWIN" --argjson hto "$HTO" --arg poll "$POLL" \
  --arg gpu "$(nvidia-smi --query-gpu=name,driver_version --format=csv,noheader 2>/dev/null)" \
  '{schema:"aegis.llamaoff/v1", commit:$c, kernel:$k, gpu:$gpu, scheds:($scheds|split(",")), loads:($loads|split(",")),
    rounds:$rounds, ngl:$ngl, threads:$thr, model:$model, aegis_x:($ENV.AEGIS_X // ""),
    bench:("llama-bench -p 0 -n \($gen) -r \($reps) -fa on --poll \($poll)"), probe_window:$pwin, hogs_timeout_s:$hto, mode:"partial, everything under chrt -e 0",
    order:"config order rotated by one position each round"}' >"$OUT/campaign.json"

LPID=""; HPID=""; PRB=""; HT0=null; HT1=null
start_sched() { # $1 config $2 tag
  local xa=(); [[ "$1" == aegis-gpu ]] && xa=(--gpu-fg); [[ "$1" == aegis-x ]] && read -ra xa <<<"${AEGIS_X:-}"
  [[ "$1" == eevdf ]] && return 0
  sudo -n "$A" start "${xa[@]}" --duration 3600 >"$OUT/raw/$2.loader.log" 2>&1 & LPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && { sleep 2; return 0; }; sleep 0.1; done
  echo "scheduler did not start ($1)" >&2; return 1
}
stop_sched() {
  [[ -n "$LPID" ]] || return 0
  sudo -n "$A" stop >/dev/null 2>&1; wait "$LPID" 2>/dev/null; LPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
stop_load() { [[ -n "$HPID" ]] || return 0; kill -INT "$HPID" 2>/dev/null; wait "$HPID" 2>/dev/null; HPID=""; }
hogs_end() { # end of the load: the stress-ng exit if it timed out before the bench ended, else now
  local p; p=$(grep -o 'completed in [0-9.]* \(secs\|mins\)' "$1" 2>/dev/null | tail -1)
  [[ "$p" == *mins ]] && { awk -v t0="$HT0" -v m="${p//[^0-9.]/}" 'BEGIN{printf "%.3f", t0 + m * 60}'; return; }
  [[ "$p" == *secs ]] && { awk -v t0="$HT0" -v s="${p//[^0-9.]/}" 'BEGIN{printf "%.3f", t0 + s}'; return; }
  date +%s.%N
}
stop_probe() { [[ -n "$PRB" ]] || return 0; kill "$PRB" 2>/dev/null; pkill -P "$PRB" -x wakeup-probe 2>/dev/null; wait "$PRB" 2>/dev/null; PRB=""; }
cleanup() { stop_probe; stop_load; stop_sched; }
trap cleanup EXIT; trap 'echo interrupted; exit 130' INT TERM

# warm-up (model load into page cache and GPU), discarded
chrt -e 0 "$LB" -m "$MODEL" -ngl "$NGL" -t "$THR" -p 0 -n 32 -r 1 -fa on -o jsonl >"$OUT/raw/warmup.jsonl" 2>/dev/null

for r in $(seq 1 "$ROUNDS"); do
  k=$(( (r - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    start_sched "$s" "r$r-$s" || exit 1
    for l in "${LL[@]}"; do
      tag="r$r-$l-$s"; echo "== $tag"
      if [[ "$l" =~ ^hogs([0-9]+)$ ]]; then
        HT0=$(date +%s.%N)
        chrt -e 0 stress-ng --cpu "${BASH_REMATCH[1]}" --timeout "${HTO}s" --metrics-brief --log-file "$OUT/raw/$tag.hogs.log" >/dev/null 2>&1 & HPID=$!; sleep 3
      fi
      ( while :; do t=$(date +%s.%N); x=$(chrt -e 0 "$PROBE" --period 1ms --duration "$PWIN" --jitter 200us --label "$tag" 2>/dev/null) || break
          printf '{"t0":%s,"t1":%s,"probe":%s}\n' "$t" "$(date +%s.%N)" "$x"; done ) >>"$OUT/raw/$tag.probe.jsonl" & PRB=$!
      t0=$(date +%s.%N)
      chrt -e 0 "$LB" -m "$MODEL" -ngl "$NGL" -t "$THR" -p 0 -n "$GEN" -r "$REPS" -fa on --poll "$POLL" -o jsonl >"$OUT/raw/$tag.bench.jsonl" 2>"$OUT/raw/$tag.bench.err"; rc=$?
      t1=$(date +%s.%N)
      stop_probe; [[ -n "$HPID" ]] && { kill -0 "$HPID" 2>/dev/null && HT1=$(date +%s.%N); stop_load; [[ "$HT1" == null ]] && HT1=$(hogs_end "$OUT/raw/$tag.hogs.log"); }
      jq -nc --arg tag "$tag" --arg s "$s" --arg l "$l" --argjson r "$r" --argjson rc "$rc" --argjson t0 "$t0" --argjson t1 "$t1" \
        --argjson h0 "$HT0" --argjson h1 "$HT1" \
        '{tag:$tag, sched:$s, load:$l, round:$r, rc:$rc, t0:$t0, t1:$t1, hogs_t0:$h0, hogs_t1:$h1}' >>"$OUT/runs.jsonl"
      HT0=null; HT1=null
    done
    [[ "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/r$r-$s.aegis-stats.json" 2>/dev/null
    stop_sched
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "!! not disabled after $s" >&2; exit 1; }
  done
done
python3 "$ROOT/benchmarks/inference/llamaoff-report.py" "$OUT" | tee "$OUT/report.md"
echo "done: $OUT"

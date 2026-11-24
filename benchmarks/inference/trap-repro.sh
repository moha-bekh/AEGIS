#!/usr/bin/env bash
# Aegis — INF-03 compile-trap reproducer (docs/inference/inf-03.md "Diagnosis"). vLLM 0.5B serves
# 10 req/s; for each try the scheduler is (re)loaded, then a `make -jJOBS` kernel build and the
# bench start together, so the engine meets the compiler's start-up burst with requests already
# queued: the condition under which plain Aegis closed the trap at every try. Partial mode.
#
#   benchmarks/inference/trap-repro.sh [--tries 3] [--jobs 48] [--num 200]
#        [--cfg "name=ARGS"]...      (default: --cfg aegis=  ; ARGS are aegis-sched start options,
#                                     the name `eevdf` loads nothing)
# Output: benchmarks/results/<UTC>-trap/{tries.jsonl,raw/}; one line per try: config, TPOT p50,
# TTFT p50, ITL p99, compile objects/s. A try with TPOT p50 > 20 ms is counted as trapped.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LAB="${AEGIS_INF_LAB:-$HOME/.cache/aegis/inference}"
A="$ROOT/target/release/aegis-sched"
MODEL="Qwen/Qwen2.5-0.5B-Instruct"; TRIES=3; JOBS=48; NUM=200; RATE=10; PORT=8011; CFGS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --tries) TRIES="$2"; shift 2 ;; --jobs) JOBS="$2"; shift 2 ;; --num) NUM="$2"; shift 2 ;;
    --cfg) CFGS+=("$2"); shift 2 ;; -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
((${#CFGS[@]})) || CFGS=("aegis=")
export HF_HOME="$LAB/hf" HF_HUB_OFFLINE=1 VLLM_NO_USAGE_STATS=1 DO_NOT_TRACK=1 PATH="$LAB/venv/bin:/opt/cuda/bin:$PATH"
VLLM="$LAB/venv/bin/vllm"; KSRC="$HOME/.cache/aegis/apps/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
[[ -x "$VLLM" && -x "$A" && -e "$KOBJ/.config" ]] || { echo "missing vLLM lab, aegis-sched or kbuild tree" >&2; exit 1; }
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
curl -sf "127.0.0.1:$PORT/health" >/dev/null && { echo "port $PORT busy" >&2; exit 1; }
OUTD="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-trap"; mkdir -p "$OUTD/raw"
printf '%s\n' "${CFGS[@]}" >"$OUTD/configs.txt"; git -C "$ROOT" rev-parse HEAD >"$OUTD/commit.txt"
SPID=""; KPID=""; LPID=""
kb_stop() { [[ -n "$KPID" ]] && { kill "$KPID" 2>/dev/null; wait "$KPID" 2>/dev/null; }; pkill -f "make -s -C $KSRC" 2>/dev/null; KPID=""; sleep 1; }
sc_stop() { [[ -n "$LPID" ]] || return 0; sudo -n "$A" stop >/dev/null 2>&1; wait "$LPID" 2>/dev/null; LPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done; return 1; }
cleanup() { kb_stop; sc_stop; [[ -n "$SPID" ]] && kill -INT "$SPID" 2>/dev/null; wait 2>/dev/null
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; true; }
trap cleanup EXIT; trap 'echo interrupted; exit 130' INT TERM

chrt -e 0 "$VLLM" serve "$MODEL" --dtype half --gpu-memory-utilization 0.80 --max-model-len 4096 \
  --disable-prefix-caching --host 127.0.0.1 --port "$PORT" >"$OUTD/raw/server.log" 2>&1 & SPID=$!
for _ in $(seq 180); do curl -sf "127.0.0.1:$PORT/health" >/dev/null && break; kill -0 "$SPID" 2>/dev/null || { echo "server died" >&2; exit 1; }; sleep 2; done
bench() { # $1 tag $2 seed $3 n
  chrt -e 0 "$VLLM" bench serve --backend vllm --model "$MODEL" --base-url "http://127.0.0.1:$PORT" \
    --dataset-name random --random-input-len 512 --random-output-len 128 --num-prompts "$3" \
    --request-rate "$RATE" --seed "$2" --percentile-metrics ttft,tpot,itl --metric-percentiles 50,99 \
    --save-result --result-dir "$OUTD/raw" --result-filename "$1.json" >"$OUTD/raw/$1.log" 2>&1; }
bench warmup 0 50
for t in $(seq 1 "$TRIES"); do
  k=$(( (t - 1) % ${#CFGS[@]} )); CO=("${CFGS[@]:k}" "${CFGS[@]:0:k}")
  for c in "${CO[@]}"; do
    name=${c%%=*}; read -ra args <<<"${c#*=}"; tag="t$t-$name"
    rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"
    if [[ "$name" != eevdf ]]; then
      sudo -n "$A" start "${args[@]}" --duration 900 >"$OUTD/raw/$tag.loader.log" 2>&1 & LPID=$!
      for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && break; sleep 0.1; done
    fi
    date +%s.%N >"$OUTD/raw/$tag.t0"
    ( while :; do chrt -e 0 make -s -C "$KSRC" O="$KOBJ" -j"$JOBS" kernel/ mm/ fs/ >>"$OUTD/raw/$tag.kbuild.log" 2>&1 || true
        rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"; done ) & KPID=$!
    bench "$tag" "$t" "$NUM"; rc=$?
    objs=$(find "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs" -name '*.o' -newer "$OUTD/raw/$tag.t0" 2>/dev/null | wc -l)
    el=$(awk -v t0="$(cat "$OUTD/raw/$tag.t0")" -v t1="$(date +%s.%N)" 'BEGIN{print t1-t0}')
    kb_stop
    [[ "$name" != eevdf ]] && cp /run/aegis-sched/stats.json "$OUTD/raw/$tag.aegis-stats.json" 2>/dev/null
    sc_stop || { echo "sched_ext not disabled after $tag" >&2; exit 1; }
    jq -c --arg c "$name" --argjson t "$t" --argjson rc "$rc" --argjson objs "$objs" --argjson el "$el" \
      '{try:$t, cfg:$c, rc:$rc, tpot_p50:.median_tpot_ms, ttft_p50:.median_ttft_ms, itl_p99:.p99_itl_ms,
        compile_objs_per_s_lower_bound:($objs/$el), trapped:(.median_tpot_ms > 20)}' "$OUTD/raw/$tag.json" \
      | tee -a "$OUTD/tries.jsonl"
    sleep 3
  done
done
echo "done: $OUTD"

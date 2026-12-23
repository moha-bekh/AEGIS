#!/usr/bin/env bash
# Aegis — INF-01: inference workload laboratory (docs/inference/inf-01.md). EEVDF only: this
# script loads no scheduler and changes no setting; it measures an engine and its noise.
#
#   benchmarks/inference/inf01.sh [--model Qwen/Qwen2.5-0.5B-Instruct] [--runs 5]
#        [--scenarios idle,hogs48] [--rate 10] [--in 512] [--out 128] [--num 200] [--dry-run]
#
# One vLLM server per campaign (fp16, TRITON_ATTN on sm_75), one warm-up run discarded, then
# --runs rounds; each round runs every scenario once, in an order rotated by one per round.
# Scenarios: idle = nothing beside the engine; hogsN = stress-ng --cpu N beside it.
# Load: `vllm bench serve`, random dataset, Poisson arrivals at --rate req/s (open loop), fixed
# seed per round (identical prompts in every scenario of a round, so prefix caching is disabled:
# with it, every scenario but the first of a round hits the cache and TTFT halves). Per-request
# TTFT / TPOT / ITL / E2E are kept (--save-detailed).
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LAB="${AEGIS_INF_LAB:-$HOME/.cache/aegis/inference}"
MODEL="Qwen/Qwen2.5-0.5B-Instruct"; RUNS=5; SCEN="idle,hogs48"; RATE=10; IN=512; OUT=128; NUM=200
PORT=8011; DRY=0; MAXLEN=4096; GPU_UTIL=0.80
while [[ $# -gt 0 ]]; do
  case "$1" in
    --model) MODEL="$2"; shift 2 ;; --runs) RUNS="$2"; shift 2 ;; --scenarios) SCEN="$2"; shift 2 ;;
    --rate) RATE="$2"; shift 2 ;; --in) IN="$2"; shift 2 ;; --out) OUT="$2"; shift 2 ;;
    --num) NUM="$2"; shift 2 ;; --dry-run) DRY=1; shift ;;
    -h|--help) sed -n '2,13p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
export HF_HOME="$LAB/hf" HF_HUB_OFFLINE=1 VLLM_NO_USAGE_STATS=1 DO_NOT_TRACK=1 PATH="$LAB/venv/bin:/opt/cuda/bin:$PATH"
VLLM="$LAB/venv/bin/vllm"
[[ -x "$VLLM" ]] || { echo "missing $VLLM (INF-01 lab not installed)" >&2; exit 1; }
IFS=, read -ra SL <<<"$SCEN"
for s in "${SL[@]}"; do [[ "$s" == idle || "$s" =~ ^hogs[0-9]+$ ]] || { echo "unknown scenario $s" >&2; exit 2; }; done
((DRY)) && { echo "dry run OK: model=$MODEL runs=$RUNS scenarios=${SL[*]} rate=$RATE in=$IN out=$OUT num=$NUM"; exit 0; }
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled (INF-01 is EEVDF only)" >&2; exit 1; }
curl -sf "127.0.0.1:$PORT/health" >/dev/null && { echo "port $PORT busy" >&2; exit 1; }

OUTD="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-inf01"; mkdir -p "$OUTD/raw"
SPID=""; HPID=""
cleanup() { [[ -n "$HPID" ]] && kill -INT "$HPID" 2>/dev/null; [[ -n "$SPID" ]] && kill -INT "$SPID" 2>/dev/null; wait 2>/dev/null; true; }
trap cleanup EXIT; trap 'echo interrupted; exit 130' INT TERM

REV=$(ls "$HF_HOME/hub/models--${MODEL//\//--}/snapshots" 2>/dev/null | head -1)
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg model "$MODEL" --arg rev "$REV" \
   --arg vllm "$("$LAB/venv/bin/python" -c 'import vllm;print(vllm.__version__)' 2>/dev/null)" \
   --arg torch "$("$LAB/venv/bin/python" -c 'import torch;print(torch.__version__)' 2>/dev/null)" \
   --arg drv "$(nvidia-smi --query-gpu=name,driver_version --format=csv,noheader)" --arg kernel "$(uname -r)" \
   --arg scen "$SCEN" --argjson runs "$RUNS" --argjson rate "$RATE" --argjson in "$IN" --argjson out "$OUT" --argjson num "$NUM" \
   '{schema:"aegis.inference/v1", phase:"INF-01", commit:$c, scheduler:"eevdf", model:$model, model_revision:$rev,
     vllm:$vllm, torch:$torch, gpu:$drv, kernel:$kernel, dtype:"half", prefix_caching:false, scenarios:($scen|split(",")), runs:$runs,
     load:{tool:"vllm bench serve", dataset:"random", input_len:$in, output_len:$out, num_prompts:$num,
           request_rate:$rate, arrivals:"poisson"}, order:"scenario order rotated by one per round"}' >"$OUTD/campaign.json"

"$VLLM" serve "$MODEL" --dtype half --gpu-memory-utilization "$GPU_UTIL" --max-model-len "$MAXLEN" --disable-prefix-caching \
  --host 127.0.0.1 --port "$PORT" >"$OUTD/raw/server.log" 2>&1 & SPID=$!
for _ in $(seq 180); do curl -sf "127.0.0.1:$PORT/health" >/dev/null && break; kill -0 "$SPID" 2>/dev/null || { echo "server died" >&2; exit 1; }; sleep 2; done
curl -sf "127.0.0.1:$PORT/health" >/dev/null || { echo "server not ready" >&2; exit 1; }
# Thread map (vLLM threads are unnamed: record TIDs and comms of the server's processes).
for p in $SPID $(pgrep -P "$SPID"); do for t in /proc/$p/task/*; do echo "$p ${t##*/} $(cat $t/comm 2>/dev/null)"; done; done >"$OUTD/raw/threads.txt"

bench() { # $1 tag $2 seed $3 num
  "$VLLM" bench serve --backend vllm --model "$MODEL" --base-url "http://127.0.0.1:$PORT" \
    --dataset-name random --random-input-len "$IN" --random-output-len "$OUT" --num-prompts "$3" \
    --request-rate "$RATE" --seed "$2" --percentile-metrics ttft,tpot,itl,e2el --metric-percentiles 50,90,99 \
    --save-result --save-detailed --result-dir "$OUTD/raw" --result-filename "$1.json" >"$OUTD/raw/$1.log" 2>&1
}
bench warmup 0 50; echo "== warm-up done"
for r in $(seq 1 "$RUNS"); do
  k=$(( (r - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    HPID=""; [[ "$s" =~ ^hogs([0-9]+)$ ]] && { stress-ng --cpu "${BASH_REMATCH[1]}" --timeout 600s >/dev/null 2>&1 & HPID=$!; sleep 2; }
    bench "r$r-$s" "$r" "$NUM"; rc=$?
    [[ -n "$HPID" ]] && { kill -INT "$HPID" 2>/dev/null; wait "$HPID" 2>/dev/null; HPID=""; }
    jq -nc --argjson r "$r" --arg s "$s" --argjson rc "$rc" '{round:$r, scenario:$s, rc:$rc}' >>"$OUTD/runs.jsonl"
    echo "== round $r $s rc=$rc"
  done
done
kill -INT "$SPID" 2>/dev/null; wait "$SPID" 2>/dev/null; SPID=""
python3 "$ROOT/benchmarks/inference/inf01-report.py" "$OUTD" >"$OUTD/report.md" && cat "$OUTD/report.md"
echo "done: $OUTD"

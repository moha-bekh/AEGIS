#!/usr/bin/env bash
# Aegis — INF-03: EEVDF vs Aegis on an inference engine (docs/inference/inf-03.md). Same bench as
# INF-01 (inf01.sh), with schedulers loaded in partial mode between rounds.
#
#   benchmarks/inference/inf03.sh [--scheds eevdf,aegis,aegis-roles,eevdf-nice,scx-lavd] [--runs 3]
#        [--scenarios idle,hogs48,hogs96] [--model M] [--rate 10] [--in 512] [--out 128]
#        [--num 200] [--aegis-args "..."] [--omn] [--switch-all] [--dry-run]
#
# --switch-all: every task of the machine on sched_ext (kernel.sysrq=1; standing authorisation
#   2026-11-17), so scx schedulers without a partial mode (scx-flash, scx-bpfland...) can run;
#   Aegis then runs --switch-all --attended-host.
#
# The vLLM server, the CPU hogs and the load client all run with `chrt -e 0` (SCHED_EXT policy):
# with no BPF scheduler loaded they run in the fair class, so `eevdf` is the same processes under
# EEVDF, paired with the Aegis configurations. Configurations, in an order rotated per round:
#   eevdf        no scheduler loaded
#   aegis        aegis-sched start (defaults) [--aegis-args]
#   aegis-roles  same, plus --roles: the engine-core and API-server processes as `fg` (H1: the
#                engine loop thread is the critical CPU thread; feasibility.md §4)
#   aegis-gpu    same as aegis, plus --gpu-fg (GPU device holders -> fg, no per-run knowledge)
#   eevdf-nice   no scheduler loaded, hogs at nice 19 (what an administrator would do by hand)
#   scx-lavd     scx_lavd --partial (published sched_ext reference)
# The hogs' work is recorded too (stress-ng bogo ops/s, real time): a latency gain bought by
# starving the co-runners is not a gain.
#   kbuildN      kernel build -j N in a loop beside the engine (work: objects/s)
# Each (round, configuration) block loads the scheduler once and runs every scenario. Prefix
# caching is off (identical prompts per round; see inf01.sh).
# --omn: every bench client is launched by omniscient (`omn`), whose window is the bench: the vLLM
#   engine-core process (pid target) gets sched.runqlat (run-queue wait, summary + log2 hist) and
#   sched.migrations (omn observes one workload per run: the engine); the machine power.energy (RAPL), and the
#   GPU gpu.engine_busy, gpu.power, gpu.freq, gpu.throttle, gpu.temp (poll 500 ms; busy and power
#   also as timelines, so the report can keep the GPU energy of the serving phase alone: the window
#   also holds the client's start-up, which lasts tens of seconds under CPU hogs). Output
#   raw/<tag>.omn.d/results.json; an independent view of whether the engine waits for a CPU.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LAB="${AEGIS_INF_LAB:-$HOME/.cache/aegis/inference}"
A="$ROOT/target/release/aegis-sched"
MODEL="Qwen/Qwen2.5-0.5B-Instruct"; RUNS=3; SCEN="idle,hogs48,hogs96"; SCHEDS="eevdf,aegis,aegis-roles"
RATE=10; IN=512; OUT=128; NUM=200; AARGS=""; PORT=8011; DRY=0; MAXLEN=4096; GPU_UTIL=0.80; OMN=0
SWITCH_ALL=0
OMNB="${OMN_BIN:-$(command -v omn || echo "$HOME/.local/bin/omn")}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --model) MODEL="$2"; shift 2 ;; --runs) RUNS="$2"; shift 2 ;; --scenarios) SCEN="$2"; shift 2 ;;
    --scheds) SCHEDS="$2"; shift 2 ;; --rate) RATE="$2"; shift 2 ;; --in) IN="$2"; shift 2 ;;
    --out) OUT="$2"; shift 2 ;; --num) NUM="$2"; shift 2 ;; --aegis-args) AARGS="$2"; shift 2 ;;
    --omn) OMN=1; shift ;; --switch-all) SWITCH_ALL=1; shift ;;
    --dry-run) DRY=1; shift ;; -h|--help) sed -n '2,28p' "$0"; exit 0 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
export HF_HOME="$LAB/hf" HF_HUB_OFFLINE=1 VLLM_NO_USAGE_STATS=1 DO_NOT_TRACK=1 PATH="$LAB/venv/bin:/opt/cuda/bin:$PATH"
VLLM="$LAB/venv/bin/vllm"
[[ -x "$VLLM" ]] || { echo "missing $VLLM (INF-01 lab not installed)" >&2; exit 1; }
IFS=, read -ra SL <<<"$SCEN"; IFS=, read -ra CL <<<"$SCHEDS"; read -ra XA <<<"$AARGS"
for s in "${SL[@]}"; do [[ "$s" == idle || "$s" =~ ^(hogs|kbuild)[0-9]+$ ]] || { echo "unknown scenario $s" >&2; exit 2; }; done
KSRC="$HOME/.cache/aegis/apps/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
for c in "${CL[@]}"; do [[ "$c" =~ ^(eevdf|eevdf-nice|aegis|aegis-roles|aegis-gpu|scx-[a-z0-9]+)$ ]] || { echo "unknown configuration $c" >&2; exit 2; }; done
((DRY)) && { echo "dry run OK: model=$MODEL runs=$RUNS scheds=${CL[*]} scenarios=${SL[*]} aegis-args=${XA[*]:-none}"; exit 0; }
[[ -x "$A" ]] || { echo "missing $A (make build)" >&2; exit 1; }
((OMN)) && { [[ -x "$OMNB" ]] && "$OMNB" list sched.runqlat 2>/dev/null | grep -q 'usable through' || { echo "omn cannot serve sched.runqlat (getcap?)" >&2; exit 1; }; }
[[ "$SCEN" == *kbuild* && ! -e "$KOBJ/.config" ]] && { echo "kbuild needs $KSRC and $KOBJ (phase09.sh --prepare)" >&2; exit 1; }
source "$ROOT/benchmarks/scripts/lib/scx.sh"
scx_mode_init
for c in "${CL[@]}"; do [[ "$c" == scx-* ]] && scx_check "$c"; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
curl -sf "127.0.0.1:$PORT/health" >/dev/null && { echo "port $PORT busy" >&2; exit 1; }

OUTD="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-inf03"; mkdir -p "$OUTD/raw"
SPID=""; HPID=""; LPID=""; CUR=""
stop_sched() { [[ -n "$LPID" ]] || return 0
  if [[ "$CUR" == scx-* ]]; then scx_stop "$CUR"; else sudo -n "$A" stop >/dev/null 2>&1; fi; wait "$LPID" 2>/dev/null; LPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done; return 1; }
cleanup() { [[ -n "$HPID" ]] && kill -INT "$HPID" 2>/dev/null; pkill -f "make -s -C $KSRC" 2>/dev/null; stop_sched; scx_cleanup
  [[ -n "$SPID" ]] && kill -INT "$SPID" 2>/dev/null; wait 2>/dev/null
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; true; }
trap cleanup EXIT; trap 'echo interrupted; exit 130' INT TERM

REV=$(ls "$HF_HOME/hub/models--${MODEL//\//--}/snapshots" 2>/dev/null | head -1)
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg dirty "$(git -C "$ROOT" status --porcelain -- scheduler | wc -l)" \
   --arg model "$MODEL" --arg rev "$REV" \
   --arg vllm "$("$LAB/venv/bin/python" -c 'import vllm;print(vllm.__version__)' 2>/dev/null)" \
   --arg torch "$("$LAB/venv/bin/python" -c 'import torch;print(torch.__version__)' 2>/dev/null)" \
   --arg drv "$(nvidia-smi --query-gpu=name,driver_version --format=csv,noheader)" --arg kernel "$(uname -r)" \
   --arg scen "$SCEN" --arg scheds "$SCHEDS" --arg aargs "$AARGS" --argjson runs "$RUNS" --argjson rate "$RATE" \
   --argjson in "$IN" --argjson out "$OUT" --argjson num "$NUM" --argjson omn "$OMN" --argjson swa "$SWITCH_ALL" --arg omnv "$( ((OMN)) && "$OMNB" --version 2>&1)" \
   '{schema:"aegis.inference/v1", phase:"INF-03", commit:$c, scheduler_tree_dirty_files:($dirty|tonumber),
     scheds:($scheds|split(",")), switch_all:($swa==1), aegis_args:$aargs, model:$model, model_revision:$rev, vllm:$vllm, torch:$torch,
     gpu:$drv, kernel:$kernel, dtype:"half", prefix_caching:false, scenarios:($scen|split(",")), runs:$runs,
     load:{tool:"vllm bench serve", dataset:"random", input_len:$in, output_len:$out, num_prompts:$num,
           request_rate:$rate, arrivals:"poisson"}, policy:"server, hogs and client under chrt -e 0",
     order:"configuration order rotated by one per round; scenario order rotated with it",
     omn:(if $omn==1 then {version:$omnv, engine:"sched.runqlat summary+hist, sched.migrations (pid)",
          system:"power.energy, gpu.engine_busy, gpu.power, gpu.freq, gpu.throttle, gpu.temp (poll 500 ms)"} else null end)}' >"$OUTD/campaign.json"

chrt -e 0 "$VLLM" serve "$MODEL" --dtype half --gpu-memory-utilization "$GPU_UTIL" --max-model-len "$MAXLEN" \
  --disable-prefix-caching --host 127.0.0.1 --port "$PORT" >"$OUTD/raw/server.log" 2>&1 & SPID=$!
for _ in $(seq 180); do curl -sf "127.0.0.1:$PORT/health" >/dev/null && break; kill -0 "$SPID" 2>/dev/null || { echo "server died" >&2; exit 1; }; sleep 2; done
curl -sf "127.0.0.1:$PORT/health" >/dev/null || { echo "server not ready" >&2; exit 1; }
CHILD=$(pgrep -P "$SPID" | tr '\n' ' ')
for p in $SPID $CHILD; do for t in /proc/$p/task/*; do echo "$p ${t##*/} $(cat $t/comm 2>/dev/null)"; done; done >"$OUTD/raw/threads.txt"
# Roles (H1): every thread of the API server and of its children (the engine core) is `fg`.
{ echo "# INF-03 aegis-roles: vLLM API server and engine core"; for p in $SPID $CHILD; do echo "fg pid=$p"; done; } >"$OUTD/roles.txt"
grep -c "^[0-9]* [0-9]* " "$OUTD/raw/threads.txt" >/dev/null || { echo "empty thread map" >&2; exit 1; }

ENG=$(awk '$3 ~ /EngineCor/ {print $1; exit}' "$OUTD/raw/threads.txt")
((OMN)) && [[ -z "$ENG" ]] && { echo "no VLLM::EngineCore process found" >&2; exit 1; }
bench() { # $1 tag $2 seed $3 num
  if ((OMN)) && [[ "$1" != warmup ]]; then
    local argv; argv=$(printf '%s\n' chrt -e 0 "$VLLM" bench serve --backend vllm --model "$MODEL" --base-url "http://127.0.0.1:$PORT" \
      --dataset-name random --random-input-len "$IN" --random-output-len "$OUT" --num-prompts "$3" \
      --request-rate "$RATE" --seed "$2" --percentile-metrics ttft,tpot,itl,e2el --metric-percentiles 50,90,99 \
      --save-result --save-detailed --result-dir "$OUTD/raw" --result-filename "$1.json" | jq -R . | jq -sc .)
    { echo "name: inf03 $1"; echo "launch: $argv"; echo "requests:"
      echo "  - {label: eng_rq, source: sched.runqlat, target: {pid: $ENG}, mode: trace, emit: [summary, hist]}"
      echo "  - {label: eng_mig, source: sched.migrations, target: {pid: $ENG}, mode: trace, emit: [summary]}"
      echo "  - {label: energy, source: power.energy, target: system, mode: count, emit: [summary]}"
      for g in engine_busy power freq throttle temp; do
        em=summary; [[ $g == engine_busy || $g == power ]] && em="summary, timeline"
        echo "  - {label: gpu_$g, source: gpu.$g, target: system, mode: poll@500ms, emit: [$em]}"; done
    } >"$OUTD/raw/$1.omn.yml"
    "$OMNB" trace -f "$OUTD/raw/$1.omn.yml" --format json -o "$OUTD/raw/$1.omn.d" \
      --program-stdout "$OUTD/raw/$1.log" --program-stderr "$OUTD/raw/$1.err" >/dev/null 2>"$OUTD/raw/$1.omn.err"
    return
  fi
  chrt -e 0 "$VLLM" bench serve --backend vllm --model "$MODEL" --base-url "http://127.0.0.1:$PORT" \
    --dataset-name random --random-input-len "$IN" --random-output-len "$OUT" --num-prompts "$3" \
    --request-rate "$RATE" --seed "$2" --percentile-metrics ttft,tpot,itl,e2el --metric-percentiles 50,90,99 \
    --save-result --save-detailed --result-dir "$OUTD/raw" --result-filename "$1.json" >"$OUTD/raw/$1.log" 2>&1
}
start_sched() { # $1 config $2 tag
  local args=("${XA[@]}"); [[ "$1" == aegis-roles ]] && args+=(--roles "$OUTD/roles.txt"); [[ "$1" == aegis-gpu ]] && args+=(--gpu-fg)
  CUR="$1"; [[ "$1" == eevdf* ]] && return 0
  if [[ "$1" == scx-* ]]; then local sp=$SPID; scx_start "$1" "$OUTD/raw/$2.loader.log" 3600; LPID=$SPID; SPID=$sp
  else sudo -n "$A" start "${SWA[@]}" "${args[@]}" --duration 3600 >"$OUTD/raw/$2.loader.log" 2>&1 & LPID=$!; fi
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && { sleep 2; return 0; }; sleep 0.1; done
  echo "scheduler did not start ($1)" >&2; return 1
}
# kbuildN: kernel/ mm/ fs/ of Linux 7.2.11 rebuilt in a loop with make -jN (as GAMING-03 G4).
# Work = objects compiled per second over the run (objects counted before each clean and at stop).
kbuild_start() { # $1 jobs $2 tag
  : >"$OUTD/raw/$2.kbuild.counts"; date +%s.%N >"$OUTD/raw/$2.kbuild.t0"
  ( while :; do find "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs" -name '*.o' -newer "$OUTD/raw/$2.kbuild.t0" 2>/dev/null | wc -l >>"$OUTD/raw/$2.kbuild.counts"
      rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"
      chrt -e 0 "${NI[@]}" make -s -C "$KSRC" O="$KOBJ" -j"$1" kernel/ mm/ fs/ >>"$OUTD/raw/$2.kbuild.log" 2>&1 || true; done ) & HPID=$!
}
kbuild_stop() { # $1 tag
  kill "$HPID" 2>/dev/null; wait "$HPID" 2>/dev/null; pkill -f "make -s -C $KSRC" 2>/dev/null; sleep 1; HPID=""
  local n t0; n=$(find "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs" -name '*.o' -newer "$OUTD/raw/$1.kbuild.t0" 2>/dev/null | wc -l)
  t0=$(cat "$OUTD/raw/$1.kbuild.t0")
  awk -v n="$n" -v t0="$t0" -v t1="$(date +%s.%N)" '{s+=$1} END{printf "objects %d seconds %.2f objects_per_s %.3f\n", s+n, t1-t0, (s+n)/(t1-t0)}' \
    "$OUTD/raw/$1.kbuild.counts" >"$OUTD/raw/$1.kbuild.work"
}
bench warmup 0 50; echo "== warm-up done"
for r in $(seq 1 "$RUNS"); do
  k=$(( (r - 1) % ${#CL[@]} )); CO=("${CL[@]:k}" "${CL[@]:0:k}")
  j=$(( (r - 1) % ${#SL[@]} )); SO=("${SL[@]:j}" "${SL[@]:0:j}")
  for c in "${CO[@]}"; do
    start_sched "$c" "r$r-$c" || exit 1
    for s in "${SO[@]}"; do
      tag="r$r-$c-$s"
      HPID=""; NI=(); [[ "$c" == eevdf-nice ]] && NI=(nice -n 19)
      [[ "$s" =~ ^hogs([0-9]+)$ ]] && { chrt -e 0 "${NI[@]}" stress-ng --cpu "${BASH_REMATCH[1]}" --timeout 600s --metrics-brief --log-file "$OUTD/raw/$tag.hogs.log" >/dev/null 2>&1 & HPID=$!; sleep 2; }
      [[ "$s" =~ ^kbuild([0-9]+)$ ]] && { kbuild_start "${BASH_REMATCH[1]}" "$tag"; sleep 5; }
      bench "$tag" "$r" "$NUM"; rc=$?
      if [[ "$s" == kbuild* ]]; then kbuild_stop "$tag"
      elif [[ -n "$HPID" ]]; then kill -INT "$HPID" 2>/dev/null; wait "$HPID" 2>/dev/null; HPID=""; fi
      st=$(cat /sys/kernel/sched_ext/state)
      jq -nc --argjson r "$r" --arg c "$c" --arg s "$s" --argjson rc "$rc" --arg st "$st" \
        '{round:$r, sched:$c, scenario:$s, rc:$rc, sched_ext:$st}' >>"$OUTD/runs.jsonl"
      echo "== round $r $c $s rc=$rc sched_ext=$st"
      sleep 2
    done
    [[ "$c" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUTD/raw/r$r-$c.aegis-stats.before-stop.json" 2>/dev/null
    stop_sched || { echo "sched_ext not disabled after $c" >&2; exit 1; }
    [[ "$c" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUTD/raw/r$r-$c.aegis-stats.json" 2>/dev/null
    [[ "$c" == scx-* ]] && scx_exit_check "$c" "$OUTD/raw/r$r-$c.loader.log" "$OUTD/ejections.txt"
  done
done
kill -INT "$SPID" 2>/dev/null; wait "$SPID" 2>/dev/null; SPID=""
bad=0
for f in "$OUTD"/raw/*.aegis-stats.json; do
  [[ -e "$f" ]] || continue
  x=$(jq -r '.exit.kind_name // "none"' "$f"); [[ "$x" == SCX_EXIT_UNREG* ]] || { echo "$(basename "$f"): $x" >>"$OUTD/ejections.txt"; bad=$((bad+1)); }
done
python3 "$ROOT/benchmarks/inference/inf03-report.py" "$OUTD" >"$OUTD/report.md" && cat "$OUTD/report.md"
echo "done: $OUTD (abnormal stops: $bad)"

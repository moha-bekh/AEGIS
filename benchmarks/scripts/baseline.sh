#!/usr/bin/env bash
# Aegis — baseline capture harness (unprivileged, read-only w.r.t. system config).
#
# Measures timer-wakeup latency of a periodic "interactive" probe while N
# CPU-bound stress-ng workers compete for the CPUs, on whatever scheduler is
# currently active (Phase 00: stock fair class / EEVDF). Results follow the
# roadmap's evaluation contract in benchmarks/results/<UTC>-<tag>/.
#
# Usage: benchmarks/scripts/baseline.sh [options]
#   --loads "0 12 24 48"  number of CPU hogs per level (default: 0 N/2 N 2N)
#   --duration 20         seconds measured per run (default 20)
#   --reps 3              repetitions per load level (default 3)
#   --probe-threads 1     wakeup-probe threads (default 1)
#   --period 1ms          probe period (default 1ms)
#   --jitter 0            probe: random extra delay in [0, D] per period, avoids tick phase-lock (default 0)
#   --policy other|ext    policy of the probe AND the hogs; 'ext' = SCHED_EXT via `chrt -e 0`
#                         (with no BPF scheduler loaded, SCHED_EXT tasks run in the fair class)
#   --expect-ops NAME     require /sys/kernel/sched_ext/root/ops == NAME (e.g. aegis); the
#                         scheduler must be started separately — this script never loads one
#   --cpus LIST           pin probe AND hogs to these CPUs with taskset (e.g. 0-2,12-14 = one CCX);
#                         default: no pinning. Use the same value for every compared scheduler.
#   --tag NAME            suffix of the result directory (default baseline)
#
# Never uses sudo, never changes governor/sysctls: those are recorded, not set.

set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
N=$(nproc)
LOADS="0 $((N/2)) $N $((2*N))"; DURATION=20; REPS=3; PTHREADS=1; PERIOD=1ms; JITTER=0; POLICY=other; TAG=baseline; EXPECT_OPS=""; CPUS=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --loads) LOADS="$2"; shift 2 ;;
    --duration) DURATION="$2"; shift 2 ;;
    --reps) REPS="$2"; shift 2 ;;
    --probe-threads) PTHREADS="$2"; shift 2 ;;
    --period) PERIOD="$2"; shift 2 ;;
    --jitter) JITTER="$2"; shift 2 ;;
    --policy) POLICY="$2"; shift 2 ;;
    --tag) TAG="$2"; shift 2 ;;
    --expect-ops) EXPECT_OPS="$2"; shift 2 ;;
    --cpus) CPUS="$2"; shift 2 ;;
    -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
[[ "$POLICY" == other || "$POLICY" == ext ]] || { echo "--policy must be other|ext" >&2; exit 2; }
for t in jq stress-ng; do command -v $t >/dev/null || { echo "missing $t" >&2; exit 1; }; done
active_ops() { cat /sys/kernel/sched_ext/root/ops 2>/dev/null || echo none; }
check_ops() {
  [[ -z "$EXPECT_OPS" ]] && return 0
  local st; st=$(cat /sys/kernel/sched_ext/state)
  [[ "$st" == enabled && "$(active_ops)" == "$EXPECT_OPS" ]] || { echo "expected scheduler '$EXPECT_OPS' active, got state=$st ops=$(active_ops)" >&2; return 1; }
  [[ "$(cat /sys/kernel/sched_ext/switch_all)" == 0 ]] || { echo "scheduler is in switch-all mode: refusing" >&2; return 1; }
}
check_ops || exit 1

PROBE="$ROOT/target/release/wakeup-probe"
# Never build here: a campaign must measure prebuilt binaries, not whatever the working tree
# contains at that moment (a concurrent edit broke the 2026-11-13 1 ms ABA). Run `make build` first.
[[ -x "$PROBE" ]] || { echo "missing $PROBE: run 'make build' before the campaign" >&2; exit 1; }
PREFIX=()
if [[ -n "$CPUS" ]]; then
  taskset -c "$CPUS" true 2>/dev/null || { echo "invalid --cpus $CPUS" >&2; exit 2; }
  PREFIX=(taskset -c "$CPUS")
fi
[[ "$POLICY" == ext ]] && PREFIX+=(chrt -e 0)

TS="$(date -u +%Y%m%dT%H%M%SZ)"
OUT="$ROOT/benchmarks/results/$TS-$TAG"; mkdir -p "$OUT/raw"
echo "results -> $OUT"

# ---- machine.json / build.json / workload.json
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >"$OUT/raw/preflight.txt" 2>&1 || true
GOV=$(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor 2>/dev/null || echo "?")
EPP=$(cat /sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference 2>/dev/null || echo "?")
jq --arg gov "$GOV" --arg epp "$EPP" --arg boost "$(cat /sys/devices/system/cpu/cpufreq/boost 2>/dev/null)" \
   --arg scx "$(cat /sys/kernel/sched_ext/state)" --arg ops "$(cat /sys/kernel/sched_ext/root/ops 2>/dev/null || echo none)" \
   '. + {governor:$gov, epp:$epp, boost:$boost, scheduler:(if $scx=="disabled" then "stock-fair (EEVDF)" else "sched_ext:"+$ops end)}' \
   "$OUT/machine.json" >"$OUT/machine.json.tmp" && mv "$OUT/machine.json.tmp" "$OUT/machine.json"

jq -n --arg commit "$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo uncommitted)" \
      --arg dirty "$(git -C "$ROOT" status --porcelain 2>/dev/null | wc -l)" \
      --arg rustc "$(rustc --version)" --arg clang "$(clang --version | head -1)" \
      --arg stressng "$(stress-ng --version | head -1)" \
      --arg scx "$(git -C "$ROOT/third_party/scx" describe --tags --always 2>/dev/null || echo none)" \
      '{schema:"aegis.build/v1", project_commit:$commit, dirty_files:($dirty|tonumber), rustc:$rustc,
        clang:$clang, stress_ng:$stressng, scx:$scx, probe_profile:"release"}' >"$OUT/build.json"

jq -n --arg loads "$LOADS" --argjson dur "$DURATION" --argjson reps "$REPS" --argjson pt "$PTHREADS" \
      --arg period "$PERIOD" --arg jitter "$JITTER" --arg policy "$POLICY" \
      --arg expect "$EXPECT_OPS" --arg cpus "$CPUS" \
      '{schema:"aegis.workload/v1",
        description:"periodic timer-wakeup probe vs N stress-ng --cpu hogs (nice 0, same cgroup)",
        expected_scheduler:(if $expect=="" then null else $expect end), hogs_policy:$policy,
        cpu_affinity:(if $cpus=="" then "all (no pinning)" else $cpus end),
        probe:{bin:"wakeup-probe", threads:$pt, period:$period, jitter:$jitter, seed:"per run: rep number", policy:$policy, timer_slack_ns:1, warmup:"500ms"},
        load:{tool:"stress-ng", stressor:"cpu", method:"default", levels:($loads|split(" ")|map(select(.!="")|tonumber))},
        duration_s:$dur, repetitions:$reps, seeds:"n/a (no randomized input)"}' >"$OUT/workload.json"

# ---- helpers: /proc/stat snapshot -> "busy total ctxt"
snap() { awk '/^cpu /{b=$2+$3+$4+$7+$8+$9; t=b+$5+$6} /^ctxt/{c=$2} END{print b, t, c}' /proc/stat; }

: >"$OUT/metrics.jsonl"
for load in $LOADS; do
  for rep in $(seq 1 "$REPS"); do
    id="load${load}-rep${rep}"
    echo "== $id"
    SNG_PID=""
    if [[ "$load" -gt 0 ]]; then
      check_ops || { echo "scheduler went away: aborting" >&2; exit 1; }
      "${PREFIX[@]}" stress-ng --cpu "$load" --timeout "$((DURATION + 3))s" --metrics --yaml "$OUT/raw/$id.stress.yaml" -q \
        >"$OUT/raw/$id.stress.log" 2>&1 &
      SNG_PID=$!
      sleep 1   # let hogs saturate runqueues before measuring
    fi
    read -r b0 t0 c0 < <(snap)
    "${PREFIX[@]}" "$PROBE" --duration "${DURATION}s" --period "$PERIOD" --jitter "$JITTER" --seed "$rep" --threads "$PTHREADS" --label "$id" \
      >"$OUT/raw/$id.probe.json" 2>"$OUT/raw/$id.probe.log"
    read -r b1 t1 c1 < <(snap)
    [[ -r /run/aegis-sched/stats.json ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$id.aegis-stats.json"
    if [[ -n "$EXPECT_OPS" ]] && ! check_ops; then echo "scheduler stopped during $id: aborting" >&2; exit 1; fi
    BOPS=null
    if [[ -n "$SNG_PID" ]]; then
      wait "$SNG_PID" || true
      BOPS=$(awk '/bogo-ops-per-second-real-time/{print $2; exit}' "$OUT/raw/$id.stress.yaml" 2>/dev/null)
      BOPS=${BOPS:-null}
    fi
    jq -c --arg id "$id" --argjson load "$load" --argjson rep "$rep" \
          --argjson util "$(awk -v b="$((b1-b0))" -v t="$((t1-t0))" 'BEGIN{printf "%.4f", (t>0? b/t : 0)}')" \
          --argjson ctxt "$((c1-c0))" --argjson bops "$BOPS" --arg ts "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
          '{run:$id, ts_utc:$ts, load:$load, rep:$rep, cpu_util:$util, ctx_switches:$ctxt,
            ctx_switches_per_s:($ctxt / (.duration_ns/1e9) | floor),
            stress_bogo_ops_per_s:$bops} + .' "$OUT/raw/$id.probe.json" >>"$OUT/metrics.jsonl"
    cat "$OUT/raw/$id.probe.log"
  done
done

# ---- summary.json: median and min/max across repetitions, per load level
jq -s '
  def median: sort | if length==0 then null elif length%2==1 then .[length/2|floor] else (.[length/2-1]+.[length/2])/2 end;
  def agg(f): [.[] | f | select(. != null)] | {median: median, min: min, max: max};
  {schema:"aegis.summary/v1", unit_latency:"us",
   levels: (group_by(.load) | map({
     load: .[0].load, runs: length,
     p50_us: agg(.latency.p50_ns/1000), p99_us: agg(.latency.p99_ns/1000),
     p999_us: agg(.latency.p999_ns/1000), max_us: agg(.latency.max_ns/1000),
     missed_periods: agg(.missed_periods), cpu_util: agg(.cpu_util),
     ctx_switches_per_s: agg(.ctx_switches_per_s), stress_bogo_ops_per_s: agg(.stress_bogo_ops_per_s)})),
   exclusions: []}' "$OUT/metrics.jsonl" >"$OUT/summary.json"

cat >"$OUT/notes.md" <<EOF
# Notes — $TS-$TAG

- Scheduler: $(jq -r .scheduler "$OUT/machine.json"); governor=$GOV epp=$EPP (recorded, not changed).
- Probe policy: $POLICY. Probe and hogs share the same user session cgroup (autogroup=$(cat /proc/sys/kernel/sched_autogroup_enabled)).
- Observer effect: the probe itself wakes $((1000 / ${PERIOD%ms}))x/s per thread (if period in ms); /proc/stat sampled only twice per run.
- cpu_util and ctx_switches are system-wide (include background activity and the harness).
- Anomalies / interpretation: _to fill by the experimenter_.
EOF

echo; echo "== summary (latency in us; median [min..max] over $REPS reps)"
jq -r '.levels[] | "load=\(.load|tostring|.[0:3])\tp50=\(.p50_us.median|floor) p99=\(.p99_us.median|floor) [\(.p99_us.min|floor)..\(.p99_us.max|floor)] p99.9=\(.p999_us.median|floor) max=\(.max_us.median|floor) util=\(.cpu_util.median) ctxsw/s=\(.ctx_switches_per_s.median) bogo/s=\(.stress_bogo_ops_per_s.median)"' "$OUT/summary.json"

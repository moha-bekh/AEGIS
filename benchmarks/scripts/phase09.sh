#!/usr/bin/env bash
# Aegis — Phase 09: real applications on bare metal (partial mode), each with a wakeup-latency probe.
#
#   benchmarks/scripts/phase09.sh [--reps 3] [--scheds eevdf,p04,p08v,lavd] [--only R1,R5] [--switch-all]
#   aegis = binary default; scx-NAME = third_party/scx scx_NAME; --switch-all: benchmarks/scripts/lib/scx.sh
#
# The measured application and all its children run under the scheduler (chrt -e 0, inherited);
# the probe (1 ms period, 1 ms jitter, 15 s, started 2 s after the app) runs under the same policy.
# Scenarios (assets in ~/.cache/aegis/apps, prepared by --prepare):
#   R1 kernel build: make -j2N kernel/ mm/ fs/ (linux 7.2.11 defconfig, objects removed before)
#      + 8 interactive threads (synth-load) + probe                       -> build s, latencies
#   R2 video encode: ffmpeg libx264 -preset slow, 3000 frames 1080p testsrc2  -> s
#   R3 compression: xz -T N -8 of a 670 MB source tar                       -> s
#   R4 3D render: blender Cycles CPU, default scene, 768 samples            -> s
#   R5 IPC: perf bench sched messaging -g 24 -l 15000 (hackbench)            -> s (perf's own)
#   R6 database: SQLite small transactions (WAL, fsync per commit) 15 s + N stress-ng hogs
#                                                                            -> tx/s, tx latency
#   R8 client/server: synth-load rpc 24 clients / 4 servers, 20 us per request, 15 s -> req/s, latency
#   R9 rpc chain: 24 clients / 4 servers / 2 backends, think 200 us, 15 s           -> req/s, latency
#   R7 desktop mix: make -jN kernel/ mm/ fs/ + ffmpeg (4 threads, 1500 frames medium)
#      + 8 interactive threads + probe                                       -> both s, latencies
# Schedulers: as phase06.sh (eevdf, p04, p08 = P04 -C +fast-select, p08v = p08 + victim-local,
# lavd = scx_lavd --partial). Scheduler order rotated each round.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
A="$ROOT/target/release/aegis-sched"; PROBE="$ROOT/target/release/wakeup-probe"; SYN="$ROOT/target/release/synth-load"
LAVD="$ROOT/third_party/scx/target/release/scx_lavd"
TB="$ROOT/target/release/scx-textbook"   # Phase 35: tb-<policy> = scx-textbook --policy <policy>
source "$ROOT/benchmarks/scripts/lib/scx.sh"
APPS="$HOME/.cache/aegis/apps"; KSRC="$APPS/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
REPS=3; SCHEDS="eevdf,p04,p08v,lavd"; ONLY="R1,R2,R3,R4,R5,R6,R7"; PREP=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --switch-all) SWITCH_ALL=1; shift ;;
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    --prepare) PREP=1; shift ;;
    -h|--help) sed -n '2,24p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc)

if ((PREP)); then # unprivileged: download + verify kernel source, configure, build the corpus
  mkdir -p "$APPS" "$KOBJ" && cd "$APPS" || exit 1
  [[ -d "$KSRC" ]] || { curl -fsSLO https://cdn.kernel.org/pub/linux/kernel/v7.x/linux-7.2.11.tar.xz &&
    curl -fsSL https://cdn.kernel.org/pub/linux/kernel/v7.x/sha256sums.asc | grep ' linux-7.2.11.tar.xz$' >sum.txt &&
    sha256sum -c sum.txt && tar xf linux-7.2.11.tar.xz; } || exit 1
  make -s -C "$KSRC" O="$KOBJ" defconfig && make -s -C "$KSRC" O="$KOBJ" -j"$N" prepare || exit 1
  [[ -f corpus.tar ]] || tar cf corpus.tar -C "$KSRC" drivers/gpu fs
  echo "prepared: $APPS"; exit 0
fi

for b in "$A" "$PROBE" "$SYN" "$KSRC/Makefile" "$APPS/corpus.tar"; do [[ -e "$b" ]] || { echo "missing $b (make build / --prepare)" >&2; exit 1; }; done
for t in ffmpeg xz blender perf python3 stress-ng; do command -v "$t" >/dev/null || { echo "missing tool $t" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
scx_mode_init
IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra RL <<<"$ONLY"
for s in "${SL[@]}"; do
  case "$s" in
    eevdf|p04|p08|p08v|p10|p10m|p10vl|p13a|p13t|p13l|p13s|p18d|p18dp|p13sl|p13p|p10a|p10b|p10ab) ;;
    aegis|aegis-ss|aegis-kb|aegis-fk|aegis-x|aegis-y|eevdf-batch|eevdf-nice|eevdf-tune) ;;
    scx-*) scx_check "$s" ;;
    lavd) sudo -n "$LAVD" --version >/dev/null 2>&1 || { echo "lavd: sudo -n not allowed" >&2; exit 1; } ;;
    tb-*) sudo -n "$TB" --policy "${s#tb-}" --dry-run >/dev/null 2>&1 || { echo "$s: sudo -n not allowed for $TB, or unknown policy" >&2; exit 1; } ;;
    *) echo "unknown scheduler $s" >&2; exit 2 ;;
  esac
done
sudo -n "$A" --version >/dev/null || { echo "sudo -n aegis-sched not allowed" >&2; exit 1; }

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase09"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg scheds "$SCHEDS" --arg only "$ONLY" --argjson reps "$REPS" --argjson n "$N" \
   --arg ff "$(ffmpeg -version | head -1)" --arg bl "$(blender --version 2>/dev/null | head -1)" \
   --arg xz "$(xz --version | head -1)" --arg sq "$(python3 -c 'import sqlite3;print(sqlite3.sqlite_version)')" \
   '{schema:"aegis.phase09/v1", switch_all:($ENV.SWITCH_ALL=="1"), aegis_x:($ENV.AEGIS_X // ""), aegis_y:($ENV.AEGIS_Y // ""), commit:$c, dirty_files:($d|tonumber), schedulers:($scheds|split(",")),
     scenarios:($only|split(",")), reps:$reps, nproc:$n, probe:{period:"1ms", jitter:"1ms", duration:"15s"},
     versions:{ffmpeg:$ff, blender:$bl, xz:$xz, sqlite:$sq, linux_src:"7.2.11 defconfig"},
     order:"scheduler order rotated by one position each round"}' >"$OUT/campaign.json"

SPID=""
start_sched() { # $1 sched $2 tag
  case "$1" in
    eevdf) return 0 ;;
    p04) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p08) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13l) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-timer --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13s) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30  --sync-guard --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p18d) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30  --sync-guard --victim-drain --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p18dp) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30  --sync-guard --victim-drain --prev-idle --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13p) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30  --sync-guard --prev-idle --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13sl) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-timer --sync-guard --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13t) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --tick-local --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13a) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --wake-group --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10m) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-dispatch --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10a) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-dispatch-batch --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10b) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --llc-batch --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10ab) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --llc-batch --local-dispatch-batch --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10vl) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --victim-order locality --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p08v) sudo -n "$A" start "${SWA[@]}" --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    eevdf-batch|eevdf-nice) return 0 ;;
    eevdf-tune) rm -f "$OUT/raw/$2.tune.stop"   # TUNE-01: Aegis classifier driving stock EEVDF
      sudo -n "$A" eevdf-tune --all --duration 1800 --stop-file "$OUT/raw/$2.tune.stop" --log "$OUT/raw/$2.tune.jsonl" >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$!
      sleep 2; kill -0 "$SPID" 2>/dev/null && return 0; echo "tune did not start" >&2; return 1 ;;
    aegis-x) read -ra XA <<<"${AEGIS_X:-}"; sudo -n "$A" start "${SWA[@]}" "${XA[@]}" --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-y) read -ra YA <<<"${AEGIS_Y:-}"; sudo -n "$A" start "${SWA[@]}" "${YA[@]}" --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-fk) sudo -n "$A" start "${SWA[@]}" --fair-keep --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-kb) sudo -n "$A" start "${SWA[@]}" --kthread-boost --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis-ss) sudo -n "$A" start "${SWA[@]}" --sync-strip --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis) sudo -n "$A" start "${SWA[@]}" --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    scx-*) scx_start "$1" "$OUT/raw/$2.loader.log" 1800 ;;
    lavd) ((SWITCH_ALL)) && { echo "use scx-lavd with --switch-all" >&2; return 1; }; timeout -s INT -k 5 1800 sudo -n "$LAVD" --partial >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    tb-*) ((SWITCH_ALL)) && { echo "tb-* is partial only" >&2; return 1; }; timeout -s INT -k 5 1800 sudo -n "$TB" --policy "${1#tb-}" --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
  esac
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler $1 did not enable" >&2; return 1
}
stop_sched() {
  case "$1" in
    eevdf) ;;
    eevdf-tune) touch "$OUT/raw/$tag.tune.stop" ;;
    p0*|p10|p10m|p10vl|p13a|p13t|p13l|p13s|p18d|p18dp|p13sl|p13p|p10a|p10b|p10ab) sudo -n "$A" stop >/dev/null 2>&1 ;;
    lavd) sudo -n /usr/bin/pkill -INT -x scx_lavd 2>/dev/null ;;
    tb-*) sudo -n /usr/bin/pkill -INT -x scx-textbook 2>/dev/null ;;
    aegis|aegis-ss|aegis-kb|aegis-fk|aegis-x|aegis-y) sudo -n "$A" stop >/dev/null 2>&1 ;;
    scx-*) scx_stop "$1" ;;
  esac
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() { for t in "$OUT"/raw/*.tune.jsonl; do [[ -e "$t" ]] && touch "${t%.jsonl}.stop"; done; [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { sudo -n "$A" stop >/dev/null 2>&1; scx_cleanup; sudo -n /usr/bin/pkill -INT -x scx_lavd 2>/dev/null; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1; }; }
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM

now() { date +%s.%N; }
el() { echo "$(now) - $1" | bc; }
probe() { # $1 base $2 label; background, sets PPID_
  ( sleep 2; "${PFX[@]}" "$PROBE" --duration 15s --period 1ms --jitter 1ms --seed "$rep" --label "$2" >"$1.probe.json" 2>/dev/null ) &
  PPID_=$!
}
inter() { # $1 base $2 label; background, sets IPID
  ( sleep 2; "${PFX[@]}" "$SYN" interactive --threads 8 --duration 15s --seed "$rep" --label "$2" >"$1.synth.json" 2>/dev/null ) &
  IPID=$!
}
kclean() { rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"; sync; }
kbuild() { "${BPFX[@]}" make -s -C "$KSRC" O="$KOBJ" -j"$1" kernel/ mm/ fs/ >"$2.make.log" 2>&1; }
record() { # $1 sched $2 rep $3 scenario $4 base $5 apps-json
  jq -nc --arg sched "$1" --argjson rep "$2" --arg sc "$3" --arg base "$4" --argjson apps "$5" \
    '{sched:$sched, rep:$rep, scenario:$sc, base:$base, apps:$apps}' >>"$OUT/runs.jsonl"
}

for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    for r in "${RL[@]}"; do [[ "$r" == R1 || "$r" == R7 ]] && kclean; done
    start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf* ]] && ! ((SWITCH_ALL)) && PFX=(chrt -e 0)
    # background work (hogs, kernel build) for the tuned-EEVDF references
    BPFX=("${PFX[@]}"); [[ "$s" == eevdf-batch ]] && BPFX=(chrt -b 0); [[ "$s" == eevdf-nice ]] && BPFX=(nice -n 19)
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"; [[ "$r" == R7 ]] && kclean
      case $r in
        R1) t0=$(now); kbuild "$((2 * N))" "$base" & AP=$!; probe "$base" "$tag-$r"; inter "$base" "$tag-$r"
            wait $AP; rc=$?; a=$(el "$t0"); wait $PPID_ $IPID
            record "$s" "$rep" R1 "$base" "{\"kbuild_s\":$a,\"rc\":$rc}" ;;
        R2) t0=$(now); "${PFX[@]}" ffmpeg -nostdin -y -f lavfi -i testsrc2=size=1920x1080:rate=30 -frames:v 3000 \
              -c:v libx264 -preset slow -f null - >"$base.ffmpeg.log" 2>&1 & AP=$!; probe "$base" "$tag-$r"
            wait $AP; rc=$?; a=$(el "$t0"); wait $PPID_
            record "$s" "$rep" R2 "$base" "{\"encode_s\":$a,\"rc\":$rc}" ;;
        R3) t0=$(now); "${PFX[@]}" xz -T"$N" -8 -c "$APPS/corpus.tar" >/dev/null 2>"$base.xz.log" & AP=$!; probe "$base" "$tag-$r"
            wait $AP; rc=$?; a=$(el "$t0"); wait $PPID_
            record "$s" "$rep" R3 "$base" "{\"xz_s\":$a,\"rc\":$rc}" ;;
        R4) t0=$(now); "${PFX[@]}" blender -b --factory-startup --python-expr \
              "import bpy;s=bpy.context.scene;s.render.engine='CYCLES';s.cycles.device='CPU';s.cycles.samples=768" \
              -o "$OUT/raw/blender_" -F PNG -f 1 >"$base.blender.log" 2>&1 & AP=$!; probe "$base" "$tag-$r"
            wait $AP; rc=$?; a=$(el "$t0"); wait $PPID_; rm -f "$OUT"/raw/blender_*.png
            record "$s" "$rep" R4 "$base" "{\"render_s\":$a,\"rc\":$rc}" ;;
        R5) t0=$(now); "${PFX[@]}" perf bench sched messaging -g 24 -l 15000 >"$base.perf.txt" 2>&1 & AP=$!; probe "$base" "$tag-$r"
            wait $AP; rc=$?; a=$(el "$t0"); wait $PPID_
            p=$(awk '/Total time:/ {print $3}' "$base.perf.txt"); [[ -n "$p" ]] || p=null
            record "$s" "$rep" R5 "$base" "{\"messaging_s\":$p,\"wall_s\":$a,\"rc\":$rc}" ;;
        R6) "${BPFX[@]}" stress-ng --cpu "$N" --timeout 18s --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HP=$!; sleep 1
            "${PFX[@]}" python3 "$ROOT/benchmarks/apps/sqlite-bench.py" "$APPS/bench.db" 15 "$tag-$r" >"$base.sqlite.json" 2>"$base.sqlite.err"
            rc=$?; wait $HP
            record "$s" "$rep" R6 "$base" "{\"rc\":$rc}" ;;
        R8) "${PFX[@]}" "$SYN" rpc --clients 24 --servers 4 --req-us 20 --duration 15s --seed "$rep" --label "$tag-$r" >"$base.rpc.json" 2>/dev/null; rc=$?
            record "$s" "$rep" R8 "$base" "{\"rc\":$rc}" ;;
        R9) "${PFX[@]}" "$SYN" rpc --clients 24 --servers 4 --backends 2 --req-us 10 --backend-us 10 --think-us 200 --duration 15s --seed "$rep" --label "$tag-$r" >"$base.rpc.json" 2>/dev/null; rc=$?
            record "$s" "$rep" R9 "$base" "{\"rc\":$rc}" ;;
        R7) t0=$(now); kbuild "$N" "$base" & KP=$!
            "${PFX[@]}" ffmpeg -nostdin -y -threads 4 -f lavfi -i testsrc2=size=1920x1080:rate=30 -frames:v 1500 \
              -c:v libx264 -preset medium -f null - >"$base.ffmpeg.log" 2>&1 & FP=$!
            probe "$base" "$tag-$r"; inter "$base" "$tag-$r"
            wait $FP; rf=$?; fa=$(el "$t0"); wait $KP; rk=$?; ka=$(el "$t0"); wait $PPID_ $IPID
            record "$s" "$rep" R7 "$base" "{\"kbuild_s\":$ka,\"encode_s\":$fa,\"rc\":$((rk + rf))}" ;;
      esac
      echo "   $r done"
    done
    [[ "$s" == p0* || "$s" == p1* || "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.before-stop.json" 2>/dev/null
    stop_sched "$s"
    [[ "$s" == p0* || "$s" == p1* || "$s" == aegis* ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    scx_exit_check "$s" "$OUT/raw/$tag.loader.log" "$OUT/ejections.txt"
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "!! not disabled after $s" >&2; exit 1; }
  done
done
echo "done: $OUT"

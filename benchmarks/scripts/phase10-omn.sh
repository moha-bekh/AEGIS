#!/usr/bin/env bash
# Aegis — Phase 10: independent re-measurement with omniscient (`omn`).
#
#   benchmarks/scripts/phase10-omn.sh [--reps 3] [--scheds eevdf,p04,p08v] [--only S1,S2,S6,R1,R7,R5]
#                                     [--dur 10] [--r5-loops 15000] [--dry-eevdf]
#
# Every run is launched BY omn, twice in parallel, so omn follows each process tree from kernel
# tracepoints and PMU counters, independently of the scheduler's own counters:
#   omn A  (<base>.omnA.d)  the application tree: stress-ng hogs, make + compilers, ffmpeg, hackbench
#   omn B  (<base>.omnB.d)  the measured tree: wakeup-probe and/or synth-load interactive
# Two trees, because sched.slices cannot filter in the kernel: with one tree, every switch of a
# kernel build or of hackbench crosses its ring (the EEVDF dry run lost 226 k slices in R5).
# Requests (identical for every scheduler; B has `lat` in addition):
#   runqlat     sched.runqlat trace summary@comm + hist@comm  run-queue wait (kernel sched_info) per task
#               name; kernel-side log2 histogram (percentiles = bucket bounds, mean exact)
#   lat (B)     sched.slices trace raw: one record per slice of the probe / interactive threads, exact
#               queue_ns (sched_info) and wake_ns (sched_wakeup or preemption -> switch in, like
#               `perf sched timehist`)
#   migrations  sched.migrations trace summary@comm
#   ctxsw / llc / ipc / insn  cpu.context_switches, cpu.cache_misses, cpu.ipc, cpu.instructions,
#               count summary (perf counters inherited by every child of the tree)
# omn itself runs in the fair class; only the launched trees are put under SCHED_EXT (`chrt -e 0`,
# inherited) for the Aegis schedulers, exactly like phase06/phase09.
# Scenarios (N = nproc; hogs = stress-ng --cpu, same policy as the measured tasks):
#   S1 wakeup-probe 1 ms + 1 ms jitter, DUR s, + 2N hogs              (phase06 S1 at 2N)
#   S2 synth-load interactive 8 threads, DUR s, + N hogs              (phase06 S2)
#   S6 synth-load interactive 8 threads --touch-kb 2048, DUR s, + N hogs (phase06 S6, cache warmth)
#   R1 make -j2N kernel/ mm/ fs/ + 8 interactive threads + probe (15 s each, start +2 s)   (phase09 R1)
#   R7 make -jN kernel/ mm/ fs/ + ffmpeg x264 4 threads + interactive + probe            (phase09 R7)
#   R5 perf bench sched messaging -g 24 -l R5_LOOPS + probe                             (phase09 R5)
#   S0 (with --wide) machine at rest: probe 1 ms only, DUR s, no load (idle power, IRQs, C-states)
# --wide (OMN-02): more sources from the same runs. Both trees add mem.cache_tlb, mem.cache_l1,
#   cpu.branch_misses, cpu.cycles (counts); session A also reads the whole machine over the same
#   window: power.energy (RAPL package), power.cstate (idle residency per cpu), sched.irq (hard +
#   soft IRQ time), sched.interrupts (counts), cpu.pressure (PSI some, poll 500 ms) and power.freq
#   (effective clock, poll 500 ms). Output directory suffix -phase10-omn-wide.
# omn perturbs contended workloads (its own caveat: ~9 % on a contended lock): these runs are for
# latency / cache DISTRIBUTIONS seen by an independent tool, never for throughput comparisons.
# --dry-eevdf: EEVDF only, no sudo, no scheduler, short durations unless given (smoke test; may run
# under `scripts/devlock.sh build`). Output: benchmarks/results/<UTC>-phase10-omn[-dry]/;
# report: benchmarks/scripts/phase10-omn-report.py <dir>.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BIN="${AEGIS_BIN:-$ROOT/target/release}"
A="$BIN/aegis-sched"; PROBE="$BIN/wakeup-probe"; SYN="$BIN/synth-load"
OMN="${OMN:-$(command -v omn || echo "$HOME/.local/bin/omn")}"
APPS="$HOME/.cache/aegis/apps"; KSRC="$APPS/linux-7.2.11"; KOBJ="$HOME/.cache/aegis/kbuild"
REPS=3; SCHEDS="eevdf,p04,p08v,p10"; ONLY="S1,S2,S6,R1,R7,R5"; DUR=""; R5L=""; DRY=0; WIDE=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reps) REPS="$2"; shift 2 ;; --scheds) SCHEDS="$2"; shift 2 ;; --only) ONLY="$2"; shift 2 ;;
    --dur) DUR="$2"; shift 2 ;; --r5-loops) R5L="$2"; shift 2 ;;
    --dry-eevdf) DRY=1; shift ;; --wide) WIDE=1; shift ;;
    -h|--help) sed -n '2,42p' "$0"; exit 0 ;; *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
N=$(nproc)
if ((DRY)); then
  SCHEDS=eevdf; [[ -n "$DUR" ]] || DUR=3; [[ -n "$R5L" ]] || R5L=2000
  [[ "$REPS" == 3 ]] && REPS=1
  PDUR=3; PDELAY=1                       # probe / interactive window inside R1 R7 R5
else
  [[ -n "$DUR" ]] || DUR=10; [[ -n "$R5L" ]] || R5L=15000
  PDUR=15; PDELAY=2
fi
IFS=, read -ra SL <<<"$SCHEDS"; IFS=, read -ra RL <<<"$ONLY"

need_k=0; for r in "${RL[@]}"; do [[ "$r" == R1 || "$r" == R7 ]] && need_k=1; done
for b in "$PROBE" "$SYN" "$OMN"; do [[ -x "$b" ]] || { echo "missing $b (make build / omn install)" >&2; exit 1; }; done
((need_k)) && { [[ -e "$KSRC/Makefile" ]] || { echo "missing $KSRC (phase09.sh --prepare)" >&2; exit 1; }; }
for t in jq bc gzip stress-ng perf ffmpeg python3; do command -v "$t" >/dev/null || { echo "missing tool $t" >&2; exit 1; }; done
[[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled" >&2; exit 1; }
for r in "${RL[@]}"; do case "$r" in S0|S1|S2|S6|R1|R7|R5) ;; *) echo "unknown scenario $r" >&2; exit 2 ;; esac; done
for s in "${SL[@]}"; do
  case "$s" in eevdf|aegis|p04|p08v|p10|p10m|p10vl|p13a|p13t|p13l|p10a|p10b|p10ab) ;; *) echo "unknown scheduler $s" >&2; exit 2 ;; esac
done
if [[ "$SCHEDS" != eevdf ]]; then
  ((DRY)) && { echo "--dry-eevdf never loads a scheduler" >&2; exit 2; }
  [[ -x "$A" ]] || { echo "missing $A" >&2; exit 1; }
  sudo -n "$A" --version >/dev/null || { echo "sudo -n aegis-sched not allowed" >&2; exit 1; }
fi
# omn must hold its capabilities (a relink drops them) and serve the eBPF sources unprivileged.
for src in sched.runqlat sched.slices sched.migrations; do
  "$OMN" list "$src" 2>/dev/null | grep -q 'usable through' \
    || { echo "omn cannot serve $src here (capabilities? getcap $OMN)" >&2; exit 1; }
done

OUT="$ROOT/benchmarks/results/$(date -u +%Y%m%dT%H%M%SZ)-phase10-omn$( ((WIDE)) && echo -wide)$( ((DRY)) && echo -dry)"; mkdir -p "$OUT/raw"
echo "results -> $OUT"
"$ROOT/scripts/preflight.sh" --quiet --json "$OUT/machine.json" >/dev/null 2>&1 || true
WSRC=""; ((WIDE)) && WSRC="mem.cache_tlb mem.cache_l1 cpu.branch_misses cpu.cycles power.energy power.cstate sched.irq sched.interrupts cpu.pressure power.freq"
for src in sched.runqlat sched.slices sched.migrations cpu.cache_misses cpu.ipc $WSRC; do
  "$OMN" list "$src" >"$OUT/omn-list-$src.txt" 2>&1
done
jq -n --arg c "$(git -C "$ROOT" rev-parse HEAD)" --arg d "$(git -C "$ROOT" status --porcelain | wc -l)" \
   --arg scheds "$SCHEDS" --arg only "$ONLY" --argjson reps "$REPS" --argjson n "$N" --argjson dur "$DUR" \
   --argjson r5l "$R5L" --argjson pdur "$PDUR" --argjson dry "$DRY" --argjson wide "$WIDE" \
   --arg omn "$("$OMN" --version 2>&1)" --arg omnpath "$OMN" --arg omncaps "$(getcap "$OMN" 2>/dev/null)" \
   --arg ff "$(ffmpeg -version | head -1)" --arg perf "$(perf --version 2>&1)" \
   --arg sng "$(stress-ng --version 2>&1 | head -1)" --arg kernel "$(uname -r)" --arg bin "$BIN" \
   --arg bpfstats "$(cat /proc/sys/kernel/bpf_stats_enabled 2>/dev/null)" \
   '{schema:"aegis.phase10-omn/v1", commit:$c, dirty_files:($d|tonumber), schedulers:($scheds|split(",")),
     scenarios:($only|split(",")), reps:$reps, nproc:$n, duration_s:$dur, r5_loops:$r5l,
     probe:{period:"1ms", jitter:"1ms", app_window_s:$pdur}, dry_eevdf:($dry==1), wide:($wide==1),
     binaries:$bin, kernel:$kernel, bpf_stats_enabled:$bpfstats,
     versions:{omn:$omn, omn_path:$omnpath, omn_caps:$omncaps, ffmpeg:$ff, perf:$perf, stress_ng:$sng,
               linux_src:"7.2.11 defconfig"},
     omn_sessions:{A:"application tree: runqlat, migrations, ctxsw, llc, ipc, insn",
                   B:"measured tree (probe, synth-load): lat (sched.slices raw) + the same requests",
                   wide:(if $wide==1 then "both trees: tlb, l1, brmiss, cycles; A also system: energy, cstate, irq, intr, psi, freq" else null end)},
     order:"scheduler order rotated by one position each round",
     caveat:"omn traces perturb contended workloads; latency/cache distributions only, not throughput"}' >"$OUT/campaign.json"

SPID=""
start_sched() { # $1 sched $2 tag
  case "$1" in
    eevdf) return 0 ;;
    p04) sudo -n "$A" start --profile p04 --policy adaptive --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13l) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-timer --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13t) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --tick-local --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p13a) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --wake-group --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10m) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-dispatch --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10a) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --local-dispatch-batch --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10b) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --llc-batch --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10ab) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --llc-batch --local-dispatch-batch --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    p10vl) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --lat-timer-us 250 --clamp-head-pm 30 --victim-order locality --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
    aegis) sudo -n "$A" start --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;  # binary default (current p10 + ADRs)
    p08v) sudo -n "$A" start --profile p04 --policy adaptive --no-class-slices --fast-select --victim-local --duration 1800 >"$OUT/raw/$2.loader.log" 2>&1 & SPID=$! ;;
  esac
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scheduler $1 did not enable" >&2; return 1
}
stop_sched() {
  case "$1" in eevdf) ;; aegis|p0*|p10|p10m|p10vl|p13a|p13t|p13l|p10a|p10b|p10ab) sudo -n "$A" stop >/dev/null 2>&1 ;; esac
  [[ -n "$SPID" ]] && wait "$SPID" 2>/dev/null; SPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
}
cleanup() {
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return
  ((DRY)) && { echo "!! sched_ext enabled by someone else during a dry run; not touching it" >&2; return; }
  sudo -n "$A" stop >/dev/null 2>&1; sleep 1; sudo -n "$ROOT/scripts/recover.sh" --apply >/dev/null 2>&1
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || echo "!! sched_ext still not disabled after cleanup" >&2
}
trap cleanup EXIT
trap 'echo interrupted; exit 130' INT TERM

kclean() { rm -rf "$KOBJ/kernel" "$KOBJ/mm" "$KOBJ/fs"; sync; }

# Common header of a generated run script. $1 base $2 label $3 rep
gen_head() {
  echo '#!/usr/bin/env bash'
  echo "# generated by phase10-omn.sh ($2)"
  echo 'set -u'
  echo 'now() { date +%s.%N; }'
  printf 'PROBE=%q SYN=%q BASE=%q LABEL=%q SEED=%q\n' "$PROBE" "$SYN" "$1" "$2" "$3"
  printf 'DUR=%q PDUR=%q PDELAY=%q N=%q KSRC=%q KOBJ=%q R5L=%q\n' "$DUR" "$PDUR" "$PDELAY" "$N" "$KSRC" "$KOBJ" "$R5L"
  echo 'el() { echo "$(now) - $1" | bc; }'
}

# Application tree (omn A): writes <base>.app.json. $1 scenario $2 base $3 label $4 rep
gen_app() {
  local sc=$1 base=$2
  { gen_head "$base" "$3" "$4"
    case $sc in
      S0) echo 'sleep "$((DUR + 2))"; echo "{\"rc\":0}" >"$BASE.app.json"' ;;
      S1) echo 'stress-ng --cpu $((2 * N)) --timeout "$((DUR + 3))s" --metrics --yaml "$BASE.stress.yaml" -q >/dev/null 2>&1; rc=$?'
          echo 'echo "{\"rc\":$rc}" >"$BASE.app.json"' ;;
      S2|S6) echo 'stress-ng --cpu "$N" --timeout "$((DUR + 3))s" --metrics --yaml "$BASE.stress.yaml" -q >/dev/null 2>&1; rc=$?'
          echo 'echo "{\"rc\":$rc}" >"$BASE.app.json"' ;;
      R1) cat <<'EOF'
t0=$(now); make -s -C "$KSRC" O="$KOBJ" -j$((2 * N)) kernel/ mm/ fs/ >"$BASE.make.log" 2>&1; rc=$?
echo "{\"kbuild_s\":$(el "$t0"),\"rc\":$rc}" >"$BASE.app.json"
EOF
      ;;
      R7) cat <<'EOF'
t0=$(now); make -s -C "$KSRC" O="$KOBJ" -j"$N" kernel/ mm/ fs/ >"$BASE.make.log" 2>&1 & KP=$!
ffmpeg -nostdin -y -threads 4 -f lavfi -i testsrc2=size=1920x1080:rate=30 -frames:v 1500 \
  -c:v libx264 -preset medium -f null - >"$BASE.ffmpeg.log" 2>&1; rf=$?; fa=$(el "$t0")
wait $KP; rk=$?; ka=$(el "$t0")
echo "{\"kbuild_s\":$ka,\"encode_s\":$fa,\"rc\":$((rk + rf))}" >"$BASE.app.json"
EOF
      ;;
      R5) cat <<'EOF'
t0=$(now); perf bench sched messaging -g 24 -l "$R5L" >"$BASE.perf.txt" 2>&1; rc=$?; a=$(el "$t0")
p=$(awk '/Total time:/ {print $3}' "$BASE.perf.txt"); [[ -n "$p" ]] || p=null
echo "{\"messaging_s\":$p,\"wall_s\":$a,\"rc\":$rc}" >"$BASE.app.json"
EOF
      ;;
    esac
  } >"$base.app.sh"; chmod +x "$base.app.sh"
}

# Measured tree (omn B): probe and/or interactive threads; writes <base>.meas.json.
gen_meas() {
  local sc=$1 base=$2
  { gen_head "$base" "$3" "$4"
    case $sc in
      S0|S1) cat <<'EOF'
sleep 1; "$PROBE" --duration "${DUR}s" --period 1ms --jitter 1ms --seed "$SEED" --label "$LABEL" >"$BASE.probe.json" 2>"$BASE.probe.err"; rc=$?
EOF
      ;;
      S2|S6) [[ $sc == S6 ]] && echo 'TOUCH=(--touch-kb 2048)' || echo 'TOUCH=()'
          cat <<'EOF'
sleep 1; "$SYN" interactive --threads 8 "${TOUCH[@]}" --duration "${DUR}s" --seed "$SEED" --label "$LABEL" >"$BASE.synth.json" 2>"$BASE.synth.err"; rc=$?
EOF
      ;;
      R1|R7) cat <<'EOF'
sleep "$PDELAY"
"$PROBE" --duration "${PDUR}s" --period 1ms --jitter 1ms --seed "$SEED" --label "$LABEL" >"$BASE.probe.json" 2>"$BASE.probe.err" & PP=$!
"$SYN" interactive --threads 8 --duration "${PDUR}s" --seed "$SEED" --label "$LABEL" >"$BASE.synth.json" 2>"$BASE.synth.err"; ri=$?
wait $PP; rc=$(( $? + ri ))
EOF
      ;;
      R5) cat <<'EOF'
sleep "$PDELAY"; "$PROBE" --duration "${PDUR}s" --period 1ms --jitter 1ms --seed "$SEED" --label "$LABEL" >"$BASE.probe.json" 2>"$BASE.probe.err"; rc=$?
EOF
      ;;
    esac
    echo 'echo "{\"rc\":$rc}" >"$BASE.meas.json"'
  } >"$base.meas.sh"; chmod +x "$base.meas.sh"
}

# One omn session per tree: every request has the same launch target (one launch, one window).
# $1 session file $2 with-slices(0/1), then the launch argv
gen_session() {
  local f=$1 sl=$2; shift 2
  local argv; argv=$(printf '%s\n' "$@" | jq -R . | jq -sc .)
  {
    echo "name: aegis phase10 $(basename "$f" .yml)"
    echo "requests:"
    echo "  - {label: runqlat, source: sched.runqlat, target: &t {launch: $argv}, mode: trace, emit: [summary@comm, hist@comm]}"
    ((sl)) && echo "  - {label: lat, source: sched.slices, target: *t, mode: trace, emit: [raw]}"
    echo "  - {label: migrations, source: sched.migrations, target: *t, mode: trace, emit: [summary@comm]}"
    echo "  - {label: ctxsw, source: cpu.context_switches, target: *t, mode: count, emit: [summary]}"
    echo "  - {label: llc, source: cpu.cache_misses, target: *t, mode: count, emit: [summary]}"
    echo "  - {label: ipc, source: cpu.ipc, target: *t, mode: count, emit: [summary]}"
    echo "  - {label: insn, source: cpu.instructions, target: *t, mode: count, emit: [summary]}"
    if ((WIDE)); then
      echo "  - {label: tlb, source: mem.cache_tlb, target: *t, mode: count, emit: [summary]}"
      echo "  - {label: l1, source: mem.cache_l1, target: *t, mode: count, emit: [summary]}"
      echo "  - {label: brmiss, source: cpu.branch_misses, target: *t, mode: count, emit: [summary]}"
      echo "  - {label: cycles, source: cpu.cycles, target: *t, mode: count, emit: [summary]}"
      if ((!sl)); then  # session A also reads the whole machine over the same window
        echo "  - {label: energy, source: power.energy, target: system, mode: count, emit: [summary]}"
        echo "  - {label: cstate, source: power.cstate, target: system, mode: count, emit: [summary]}"
        echo "  - {label: irq, source: sched.irq, target: system, mode: count, emit: [summary]}"
        echo "  - {label: intr, source: sched.interrupts, target: system, mode: count, emit: [summary]}"
        echo "  - {label: psi, source: cpu.pressure, target: system, mode: poll@500ms, emit: [summary]}"
        echo "  - {label: freq, source: power.freq, target: system, mode: poll@500ms, emit: [summary]}"
      fi
    fi
  } >"$f"
}

omn_run() { # $1 base $2 A|B ; foreground
  "$OMN" trace -f "$1.omn$2.yml" --format json -o "$1.omn$2.d" \
    --program-stdout "$1.prog$2.out" --program-stderr "$1.prog$2.err" >/dev/null 2>"$1.omn$2.err"
}

record() { # $1 sched $2 rep $3 scenario $4 base $5 rcA $6 rcB $7 wall
  local app='null' meas='null'
  [[ -s "$4.app.json" ]] && app=$(jq -c . "$4.app.json" 2>/dev/null || echo null)
  [[ -s "$4.meas.json" ]] && meas=$(jq -c . "$4.meas.json" 2>/dev/null || echo null)
  jq -nc --arg sched "$1" --argjson rep "$2" --arg sc "$3" --arg base "$4" --argjson ra "$5" --argjson rb "$6" \
     --argjson wall "$7" --argjson app "$app" --argjson meas "$meas" \
    '{sched:$sched, rep:$rep, scenario:$sc, base:$base, omn_rc:{A:$ra, B:$rb}, wall_s:$wall, apps:$app, measured:$meas}' >>"$OUT/runs.jsonl"
}

for rep in $(seq 1 "$REPS"); do
  k=$(( (rep - 1) % ${#SL[@]} )); ORDER=("${SL[@]:k}" "${SL[@]:0:k}")
  for s in "${ORDER[@]}"; do
    tag="r$rep-$s"; echo "== round $rep: $s"
    start_sched "$s" "$tag" || { stop_sched "$s"; exit 1; }
    PFX=(); [[ "$s" != eevdf ]] && PFX=(chrt -e 0)
    for r in "${RL[@]}"; do
      base="$OUT/raw/$tag-$r"; [[ "$r" == R1 || "$r" == R7 ]] && kclean
      gen_app "$r" "$base" "$tag-$r" "$rep"; gen_meas "$r" "$base" "$tag-$r" "$rep"
      gen_session "$base.omnA.yml" 0 "${PFX[@]}" /usr/bin/env bash "$base.app.sh"
      gen_session "$base.omnB.yml" 1 "${PFX[@]}" /usr/bin/env bash "$base.meas.sh"
      t0=$(date +%s.%N)
      omn_run "$base" A & OA=$!
      omn_run "$base" B; rb=$?
      wait $OA; ra=$?
      wall=$(echo "$(date +%s.%N) - $t0" | bc)
      for x in A B; do [[ -f "$base.omn$x.d/results.json" ]] && gzip -1 "$base.omn$x.d/results.json"; done
      record "$s" "$rep" "$r" "$base" "$ra" "$rb" "$wall"
      echo "   $r done (omn rc A=$ra B=$rb, ${wall%.*} s)"
    done
    [[ "$s" == p0* || "$s" == p1* || "$s" == aegis ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.before-stop.json" 2>/dev/null
    stop_sched "$s"
    [[ "$s" == p0* || "$s" == p1* || "$s" == aegis ]] && cp /run/aegis-sched/stats.json "$OUT/raw/$tag.aegis-stats.json" 2>/dev/null
    [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "!! not disabled after $s" >&2; exit 1; }
  done
done
echo "done: $OUT"

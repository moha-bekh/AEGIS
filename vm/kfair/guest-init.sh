#!/bin/bash
# Phase 28: PID 1 of the in-kernel Aegis VM (vm/kfair/run-vm.sh boots it with init=<this file>).
# The host root is mounted read-only over 9p; the results share is mounted at /run/res and holds
# plan.sh (written by the host): RUNS="r1:eevdf r1:kaegis r1:scx ..." and workload parameters.
# Each run: set the sched features, (scx: start aegis-sched), run the workloads, record.
# Configurations:
#   eevdf    all AEGIS_* features off: plain EEVDF
#   kaegis   all AEGIS_* features on (in-kernel Aegis)
#   scx      all AEGIS_* off, Aegis loaded with sched_ext (partial), workloads in SCHED_EXT
#   scxsimple same with aegis-sched --policy simple (Phase 01 policy: mechanism control)
#   scxqw    scx with --queued-wakeup (SCX_OPS_ALLOW_QUEUED_WAKEUP: ttwu wakelist, as fair has)
#   abl-X    all AEGIS_* on except AEGIS_X (ablation)
#   kpick    kaegis + AEGIS_PICK (KERN-02 A3: latency tasks picked FIFO before EEVDF)
#   pabl-X   kpick except AEGIS_X (ablation of the linux-aegis aegis2 set, AEGIS_PICK included);
#            pabl-X+Y: kpick except AEGIS_X and AEGIS_Y
#   kpick-lsN kpick with aegis_lat_slice_ns = N µs (every other run: the kernel default, 100 µs)
#   <cfg>_k  Phase 42: <cfg> with the scx-rpc-cost kernel knob on (/sys/kernel/debug/sched/ext_fast_path
#            = value of KNOB in plan.sh, default 1); <cfg>_k<N>: knob = N (decimal bitmask);
#            every other run writes 0 there if the file exists
# PROF=1 in plan.sh (Phase 42): W4/W5 run twice more, under perf stat -a and under perf record -a -g.
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin HOME=/tmp LANG=C
mount -t proc proc /proc
mount -t sysfs sys /sys
mountpoint -q /dev || mount -t devtmpfs dev /dev
for d in /tmp /run /var; do mount -t tmpfs -o mode=1777 tmpfs "$d"; done
mkdir -p /var/tmp /var/lib /run/res /dev/shm /dev/pts
mount -t tmpfs -o mode=1777 tmpfs /dev/shm
mount -t devpts devpts /dev/pts
mount -t debugfs debugfs /sys/kernel/debug
mount -t tracefs tracefs /sys/kernel/tracing 2>/dev/null
mount -t cgroup2 cgroup2 /sys/fs/cgroup 2>/dev/null
mount -t bpf bpf /sys/fs/bpf 2>/dev/null
mount -t 9p -o trans=virtio,version=9p2000.L,msize=262144 results /run/res || {
  echo "kfair: cannot mount the results share"; echo o >/proc/sysrq-trigger; sleep 60; }
echo kfair-vm >/proc/sys/kernel/hostname
ip link set lo up 2>/dev/null
OUT=/run/res; RAW=$OUT/raw; mkdir -p "$RAW"; cd /tmp
exec >"$OUT/guest.log" 2>&1
set -u
# shellcheck disable=SC1091
source "$OUT/plan.sh"
N=$(nproc)
: "${PROF:=0}" "${KNOB:=1}" "${COST:=0}"
COSTF=/sys/kernel/debug/sched/ext_cost  # COST=1: per-hook cost accounting (bit 31) around W4/W5
FAST=/sys/kernel/debug/sched/ext_fast_path
FEAT=/sys/kernel/debug/sched/features
AEGIS_FEATS="AEGIS_CLASSIFY AEGIS_LAT_SLICE AEGIS_PREEMPT AEGIS_VICTIM AEGIS_TICK AEGIS_LAT_TIMER AEGIS_HEAD AEGIS_SYNC AEGIS_KTHREAD AEGIS_PREEMPT_UNKNOWN AEGIS_PREEMPT_MIXED AEGIS_CHURN AEGIS_LATCAP AEGIS_AUTOBG AEGIS_PICK"
echo "kfair guest: $(uname -r) nproc=$N runs=[$RUNS]"
{ uname -a; cat /proc/cmdline; nproc; lscpu; cat "$FEAT"; ls /sys/kernel/debug/sched/;
  for f in base_slice_ns aegis_lat_slice_ns aegis_lat_timer_ns aegis_head_pm aegis_sync_ns preempt; do
    echo "$f = $(cat /sys/kernel/debug/sched/$f)"; done
  cat /sys/kernel/sched_ext/state; ls -l "$FAST" && cat "$FAST"; cat /sys/devices/system/clocksource/clocksource0/current_clocksource
} >"$OUT/guest-env.txt" 2>&1

set_feats() { # $1: config name
  local f on
  for f in $AEGIS_FEATS; do
    case "$1" in
      kaegis) on=1 ;; kpick|kpick-ls*|a2) on=1 ;; abl-*) [[ "$f" == "AEGIS_${1#abl-}" ]] && on=0 || on=1 ;;
      pabl-*) [[ "+${1#pabl-}+" == *"+${f#AEGIS_}+"* ]] && on=0 || on=1 ;; *) on=0 ;;
    esac
    [[ "$f" == AEGIS_PICK && "$1" != kpick && "$1" != kpick-ls* && "$1" != pabl-* ]] && on=0
    grep -qw "$f\|NO_$f" "$FEAT" 2>/dev/null || continue  # kernel without the Phase 28 port
    if ((on)); then echo "$f" >"$FEAT"; else echo "NO_$f" >"$FEAT"; fi
  done
  # Paper v1 R6: BORE kernel (vm/kfair/build-kernel.sh on a BORE worktree). "bore" = BORE on;
  # every other configuration runs with BORE off, i.e. plain EEVDF on the same kernel
  if [[ -w /proc/sys/kernel/sched_bore ]]; then
    [[ "$1" == bore ]] && echo 1 >/proc/sys/kernel/sched_bore || echo 0 >/proc/sys/kernel/sched_bore
  elif [[ "$1" == bore ]]; then echo "bore requested but the kernel has no sched_bore"; return 1; fi
}
FASTVAL=0
set_fast() { # $1: config name; *_k -> KNOB, else 0
  local v=0
  [[ "$1" == *_k ]] && v=$KNOB
  [[ "$1" =~ _k([0-9]+)$ ]] && v=${BASH_REMATCH[1]}
  FASTVAL=$v
  if [[ -w "$FAST" ]]; then echo "$v" >"$FAST"
  elif [[ "$1" == *_k* ]]; then echo "missing $FAST for $1"; return 1; fi
  return 0
}
cost_on() { ((COST)) && [[ -w "$COSTF" ]] || return 0; echo 0 >"$COSTF"; echo $((FASTVAL | (1 << 31))) >"$FAST"; }
cost_off() { ((COST)) && [[ -w "$COSTF" ]] || return 0; echo "$FASTVAL" >"$FAST"; cat "$COSTF" >"$1.cost.txt"; }
# Phase 42 profiling of one rpc workload: $1 base, $2... the command (already prefixed)
EVENTS="context-switches,cpu-migrations,sched:sched_switch,sched:sched_wakeup,sched:sched_wakeup_new,sched:sched_migrate_task,irq_vectors:reschedule_entry,irq_vectors:call_function_single_entry,irq_vectors:call_function_entry,ipi:ipi_send_cpu,ipi:ipi_send_cpumask,power:cpu_idle,timer:hrtimer_start,irq_vectors:local_timer_entry"
prof_rpc() {
  local b=$1; shift
  perf stat -a -x, -e "$EVENTS" -o "$b.perfstat.csv" -- "$@" >"$b.stat.rpc.json" 2>"$b.stat.rpc.err"
  perf stat -a -x, -e cycles,instructions -o "$b.perfstat-hw.csv" -- sleep 1 >/dev/null 2>&1
  local ev=${PERF_EV:-cycles}; grep -q "<not supported>\|<not counted>" "$b.perfstat-hw.csv" 2>/dev/null && ev=cpu-clock
  "$@" >"$b.rec.rpc.json" 2>"$b.rec.rpc.err" & local wp=$!
  sleep 2
  perf record -a -g -e "$ev" -F 1999 -o /tmp/perf.data -- sleep 6 >"$b.perfrec.log" 2>&1
  wait $wp
  perf report -i /tmp/perf.data --no-children --percentage relative -n --sort sym --stdio -g none --percent-limit 0.2 >"$b.perf.sym.txt" 2>/dev/null
  perf report -i /tmp/perf.data --no-children --percentage relative -n --sort comm,sym --stdio -g none --percent-limit 0.2 >"$b.perf.commsym.txt" 2>/dev/null
  local tids
  tids=$(jq -r '[.threads[]|select(.role=="server")|.tid]|map(tostring)|join(",")' "$b.rec.rpc.json" 2>/dev/null)
  [[ -n "$tids" ]] && perf report -i /tmp/perf.data --tid="$tids" --no-children --percentage relative -n --sort sym --stdio -g none \
      --percent-limit 0.1 >"$b.perf.server.txt" 2>/dev/null
  [[ -n "$tids" ]] && perf report -i /tmp/perf.data --tid="$tids" --no-children --percentage relative -n --sort sym --stdio -g caller,0.5,callee \
      --percent-limit 1 >"$b.perf.server-cg.txt" 2>/dev/null
  tids=$(jq -r '[.threads[]|select(.role=="client")|.tid]|map(tostring)|join(",")' "$b.rec.rpc.json" 2>/dev/null)
  [[ -n "$tids" ]] && perf report -i /tmp/perf.data --tid="$tids" --no-children --percentage relative -n --sort sym --stdio -g none \
      --percent-limit 0.1 >"$b.perf.client.txt" 2>/dev/null
  [[ -n "$tids" ]] && perf report -i /tmp/perf.data --tid="$tids" --no-children --percentage relative -n --sort sym --stdio -g caller,0.5,callee \
      --percent-limit 1 >"$b.perf.client-cg.txt" 2>/dev/null
  rm -f /tmp/perf.data
}

A=$BIN/aegis-sched; PROBE=$BIN/wakeup-probe; SYN=$BIN/synth-load
SPID=""
start_scx() { # $1 tag, $2... extra aegis-sched arguments
  local t=$1; shift
  "$A" start "$@" --duration 1200 >"$RAW/$t.loader.log" 2>&1 & SPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scx did not enable ($t)"; return 1
}
# Phase 42: upstream loaders (tools/sched_ext of the kernel branch, copied into $BIN by run-vm.sh)
#   scxnull   scx_null -p (no scheduling callback at all: kernel defaults, pure mechanism)
#   scxnullqw scx_null -p -q (same + SCX_OPS_ALLOW_QUEUED_WAKEUP)
#   scxup     stock scx_simple (switch-all: it has no partial option)
#   scxsel    scx_nullsel -p -q (scx_null + a select_cpu() calling the built-in default with
#             SCX_WAKE_SYNC stripped: one BPF callback per wakeup); scxselnq: without -q
UPID=""
start_up() { # $1 tag, $2... command
  local t=$1; shift
  "$@" >"$RAW/$t.loader.log" 2>&1 & UPID=$!
  for _ in $(seq 100); do [[ "$(cat /sys/kernel/sched_ext/state)" == enabled ]] && return 0; sleep 0.1; done
  echo "scx did not enable ($t)"; return 1
}
stop_up() { # $1 tag
  [[ -n "$UPID" ]] && kill -INT "$UPID" 2>/dev/null; wait "$UPID" 2>/dev/null; UPID=""
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  echo "scx still $(cat /sys/kernel/sched_ext/state) after stop ($1)"; return 1
}
stop_scx() { # $1 tag
  [[ -n "$UPID" ]] && { stop_up "$1"; return; }
  cp /run/aegis-sched/stats.json "$RAW/$1.aegis-stats.before-stop.json" 2>/dev/null
  "$A" stop >/dev/null 2>&1; wait "$SPID" 2>/dev/null; SPID=""
  cp /run/aegis-sched/stats.json "$RAW/$1.aegis-stats.json" 2>/dev/null
  for _ in $(seq 50); do [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] && return 0; sleep 0.1; done
  echo "scx still $(cat /sys/kernel/sched_ext/state) after stop ($1)"; return 1
}
now() { date +%s.%N; }
probe() { # $1 base $2 label; probe starts 1 s after the load, runs PROBE_S
  ( sleep 1; "${PFX[@]}" "$PROBE" --duration "${PROBE_S}s" --period 1ms --jitter 1ms --seed "$rep" \
      --label "$2" >"$1.probe.json" 2>"$1.probe.err" ) & PPID_=$!
}
# classes of a few tasks seen by the in-kernel classifier (kaegis/abl only; debug aid)
classes() { # $1 out, pids...
  local o=$1 p; shift
  for p in "$@"; do
    for t in /proc/$p/task/*; do
      [[ -r $t/sched ]] || continue
      echo "tid ${t##*/} $(cat $t/comm 2>/dev/null) $(grep -E 'aegis\.' $t/sched | tr -s ' ' | tr '\n' ' ')"
    done
  done >>"$o"
}
record() { echo "{\"cfg\":\"$1\",\"rep\":$2,\"w\":\"$3\",\"base\":\"${4#$OUT/}\",\"extra\":$5}" >>"$OUT/runs.jsonl"; }

run_workloads() { # $1 cfg $2 tag
  local s=$1 tag=$2 w base t0 a rc hp
  for w in ${WORKLOADS//,/ }; do
    base="$RAW/$tag-$w"
    cat /sys/kernel/debug/sched/aegis_stats >"$base.kstats.before.txt" 2>/dev/null
    case $w in
      W1|W2) # probe under 2N (W1) or N/2 (W2) CPU hogs
        local nh=$((2 * N)); [[ $w == W2 ]] && nh=$((N / 2))
        "${PFX[@]}" stress-ng --cpu "$nh" --timeout "$((PROBE_S + 2))s" --metrics --yaml "$base.stress.yaml" -q >"$base.stress.log" 2>&1 & hp=$!
        probe "$base" "$tag-$w"
        sleep 2; classes "$base.classes.txt" $(pgrep -x wakeup-probe) $(pgrep stress-ng | tail -2)
        wait $PPID_; wait $hp; rc=$?
        record "$s" "$rep" "$w" "$base" "{\"hogs\":$nh,\"rc\":$rc}" ;;
      W3) # hackbench + probe
        "${PFX[@]}" perf bench sched messaging -g "$MSG_G" -l "$MSG_L" >"$base.perf.txt" 2>&1 & hp=$!
        probe "$base" "$tag-$w"
        sleep 2; classes "$base.classes.txt" $(pgrep -x wakeup-probe) $(pgrep -f 'sched-messaging' | head -2)
        wait $hp; rc=$?; wait $PPID_
        a=$(awk '/Total time:/{print $3}' "$base.perf.txt")
        record "$s" "$rep" "$w" "$base" "{\"messaging_s\":${a:-null},\"rc\":$rc}" ;;
      W4) local cmd=("${PFX[@]}" "$SYN" rpc --clients "$RPC_C" --servers "$RPC_S" --req-us 20 --duration "${RPC_D}s"
            --seed "$rep" --label "$tag-$w")
          cost_on; "${cmd[@]}" >"$base.rpc.json" 2>"$base.rpc.err"; rc=$?; cost_off "$base"
          record "$s" "$rep" "$w" "$base" "{\"rc\":$rc}"
          ((PROF)) && prof_rpc "$base" "${cmd[@]}" ;;
      W5) local cmd=("${PFX[@]}" "$SYN" rpc --clients "$RPC_C" --servers "$RPC_S" --backends 2 --req-us 10 --backend-us 10
            --think-us 200 --duration "${RPC_D}s" --seed "$rep" --label "$tag-$w")
          cost_on; "${cmd[@]}" >"$base.rpc.json" 2>"$base.rpc.err"; rc=$?; cost_off "$base"
          record "$s" "$rep" "$w" "$base" "{\"rc\":$rc}"
          ((PROF)) && prof_rpc "$base" "${cmd[@]}" ;;
      W6) # CPU throughput, N hogs alone
          "${PFX[@]}" stress-ng --cpu "$N" --timeout 10s --metrics --yaml "$base.stress.yaml" -q >"$base.stress.log" 2>&1; rc=$?
          record "$s" "$rep" "$w" "$base" "{\"rc\":$rc}" ;;
      W8|W9) # TUNE-01 follow-up: 8 interactive threads beside N CPU hogs (W8, phase06 S2) or beside
          # a stream of short-lived CPU tasks (W9: N loops of 60 ms cpu-burn processes, the compile
          # case where tasks end before they are classified)
          local i churn=()
          if [[ $w == W8 ]]; then
            "${PFX[@]}" stress-ng --cpu "$N" --timeout "$((PROBE_S + 2))s" --metrics --yaml "$base.stress.yaml" -q >"$base.stress.log" 2>&1 & churn+=($!)
          else
            for ((i = 0; i < N; i++)); do
              ( end=$((SECONDS + PROBE_S + 2)); c=0
                while ((SECONDS < end)); do "${PFX[@]}" "$SYN" cpu-burn --duration 60ms >/dev/null 2>&1; c=$((c + 1)); done
                echo "$c" >"$base.churn.$i" ) & churn+=($!)
            done
          fi
          sleep 1
          "${PFX[@]}" "$SYN" interactive --threads 8 --duration "${PROBE_S}s" --seed "$rep" --label "$tag-$w" >"$base.synth.json" 2>"$base.synth.err"; rc=$?
          wait "${churn[@]}"
          a=0; for i in "$base".churn.*; do [[ -f $i ]] && a=$((a + $(cat "$i"))); done
          record "$s" "$rep" "$w" "$base" "{\"rc\":$rc,\"churn_tasks\":$a}" ;;
      W10) # bare-metal Q8: 0 A.D. non-visual replay (2000 turns) beside 2N CPU hogs
          "${PFX[@]}" stress-ng --cpu "$((2 * N))" --timeout 300s --metrics --yaml "$base.stress.yaml" -q >"$base.stress.log" 2>&1 & hp=$!
          sleep 1; ( cd "$RAW" && AEGIS_TURNLOG="$base.turns" LD_PRELOAD="$BIN/gameshim.so" timeout 300 "${PFX[@]}" setpriv --reuid=1000 --regid=1000 --clear-groups pyrogenesis -replay="$REPLAY" >"$base.replay.log" 2>&1 ); rc=$?
          kill -INT $hp 2>/dev/null; wait $hp
          record "$s" "$rep" "$w" "$base" "{\"rc\":$rc}" ;;
      W11) # bare-metal Q9: 3-stage service chain, open loop at 80% of the EEVDF capacity, beside N hogs
          "${PFX[@]}" stress-ng --cpu "$N" --timeout "$((RPC_D + 2))s" --metrics --yaml "$base.stress.yaml" -q >"$base.stress.log" 2>&1 & hp=$!
          sleep 1; "${PFX[@]}" "$SYN" svc --duration "${RPC_D}s" --slo-us 1000 --stages "$CHAIN3" --clients 48 --rate $((SVC_CAP * 4 / 5)) \
            --timeout-ms 200 --seed "$rep" --label "$tag-$w" >"$base.svc.json" 2>"$base.svc.err"; rc=$?; wait $hp
          record "$s" "$rep" "$w" "$base" "{\"rc\":$rc}" ;;
      W7) # nice conformance: nice 0 vs nice 19 pinned on one CPU (expected share 1024/1039 = 98.6 %)
          "${PFX[@]}" taskset -c 1 stress-ng --cpu 1 --timeout 10s --metrics --yaml "$base.n0.yaml" -q >"$base.n0.log" 2>&1 & hp=$!
          "${PFX[@]}" taskset -c 1 nice -n 19 stress-ng --cpu 1 --timeout 10s --metrics --yaml "$base.n19.yaml" -q >"$base.n19.log" 2>&1
          wait $hp; rc=$?
          record "$s" "$rep" "$w" "$base" "{\"rc\":$rc}" ;;
    esac
    cat /sys/kernel/debug/sched/aegis_stats >"$base.kstats.after.txt" 2>/dev/null
    sleep 1
  done
}

CHAIN3="api:4:10,work:8:40,db:2:20:lock"; SVC_CAP=0
if [[ ",$WORKLOADS," == *,W11,* ]]; then  # capacity of the chain under plain EEVDF, once per boot
  set_feats eevdf
  "$SYN" svc --duration 8s --stages "$CHAIN3" --clients 48 --label calib >"$RAW/calibration.svc.json" 2>/dev/null
  SVC_CAP=$(jq -r '.totals.requests_per_s|floor' "$RAW/calibration.svc.json" 2>/dev/null)
  [[ "$SVC_CAP" =~ ^[0-9]+$ ]] || SVC_CAP=0; echo "svc capacity: $SVC_CAP req/s"
fi
t_start=$(now)
for item in $RUNS; do
  rep=${item%%:*}; rep=${rep#r}; cfg=${item#*:}; tag="r$rep-$cfg"
  echo "== $(date +%T) run $tag"
  set_feats "$cfg" || continue
  [[ -r /proc/sys/kernel/sched_bore ]] && echo "sched_bore=$(cat /proc/sys/kernel/sched_bore)" >>"$RAW/$tag.bore.txt"
  set_fast "$cfg" || continue
  ls_us=100; [[ "$cfg" =~ ^kpick-ls([0-9]+)$ ]] && ls_us=${BASH_REMATCH[1]}
  echo $((ls_us * 1000)) >/sys/kernel/debug/sched/aegis_lat_slice_ns 2>/dev/null
  cp "$FEAT" "$RAW/$tag.features.txt"
  [[ -r "$FAST" ]] && echo "fast_path=$(cat "$FAST")" >>"$RAW/$tag.features.txt"
  cat /sys/kernel/debug/sched/aegis_stats >"$RAW/$tag.kstats.before.txt" 2>/dev/null
  PFX=()
  if [[ "$cfg" == scx* ]]; then
    case "${cfg%_k*}" in scxsimple) extra=(--policy simple) ;; scxsimpleqw) extra=(--policy simple --queued-wakeup) ;;
      scxqw) extra=(--queued-wakeup) ;;
      scxsimpleall) extra=(--policy simple --switch-all) ;; scxall) extra=(--switch-all) ;; *) extra=() ;; esac
    [[ "$cfg" == *all* ]] && export AEGIS_ALLOW_SWITCH_ALL=vm
    case "${cfg%_k*}" in
      scxnull) start_up "$tag" "$BIN/scx_null" -p || { stop_scx "$tag"; continue; } ;;
      scxnullqw) start_up "$tag" "$BIN/scx_null" -p -q || { stop_scx "$tag"; continue; } ;;
      scxup) start_up "$tag" "$BIN/scx_simple" || { stop_scx "$tag"; continue; } ;;
      scxsel) start_up "$tag" "$BIN/scx_nullsel" -p -q || { stop_scx "$tag"; continue; } ;;
      scxselnq) start_up "$tag" "$BIN/scx_nullsel" -p || { stop_scx "$tag"; continue; } ;;
      *) start_scx "$tag" "${extra[@]}" || { stop_scx "$tag"; continue; } ;;
    esac
    PFX=(chrt -e 0)
  fi
  run_workloads "$cfg" "$tag"
  [[ "$cfg" == scx* ]] && stop_scx "$tag"
  cat /sys/kernel/debug/sched/aegis_stats >"$RAW/$tag.kstats.after.txt" 2>/dev/null
  [[ -w "$FAST" ]] && echo 0 >"$FAST"
  [[ "$(cat /sys/kernel/sched_ext/state)" == disabled ]] || { echo "sched_ext not disabled after $tag: abort"; break; }
done
set_feats eevdf
echo "done in $(echo "$(now) - $t_start" | bc) s"
dmesg >"$OUT/dmesg.txt"
echo ok >"$OUT/guest.done"
sync
echo o >/proc/sysrq-trigger
sleep 30

#!/bin/sh
# Phase 18 (scale and robustness) runs in an isolated distroproof guest. Never run on the host.
# Cases come from .p18-cases (written by vm/p18-run.sh), one per line:
#   NAME MODE CONFIG SCENARIO DURATION_S [TARGET_GLOB]   (case only on matching DP_TARGET)
# MODE: partial | switchall (AEGIS_ALLOW_SWITCH_ALL=vm, guest only)
# CONFIG: eevdf (no BPF scheduler) or '+'-joined tokens: p10 lt wg llc hill ly noguard
#   (fix = scratch build aegis-sched-fix: victim-local only when shared DSQs are empty)
#   (ly = --local-timer --local-yield, only with the scratch build aegis-sched-ly: 13d repro)
# SCENARIO: many1000 many5000 many10000 fork exec threads make yield hotplug mixed live
set -u
W=$(pwd); B=$W/build/bin; A=$B/aegis-sched; S=$B/synth-load; P=$B/wakeup-probe; L=$B/scale-load
O=$W/out; R=$O/raw; RD=/run/aegis-p18; STATE=/sys/kernel/sched_ext/state
mkdir -p "$R" "$RD"
grep -qw hypervisor /proc/cpuinfo && [ "$(id -u)" = 0 ] || exit 3
N=$(nproc); LPID=""; MPID=""; PIDS=""
state() { cat "$STATE" 2>/dev/null || echo absent; }
TRUE=""; for t in /bin/true /usr/bin/true /run/current-system/sw/bin/true; do [ -x "$t" ] && { TRUE=$t; break; }; done
cleanup() {
    for p in $PIDS $MPID; do kill -9 "$p" 2>/dev/null || :; done
    if [ -n "$LPID" ]; then "$A" stop --run-dir "$RD" >/dev/null 2>&1 || kill "$LPID" 2>/dev/null || :; wait "$LPID" 2>/dev/null || :; fi
    for c in /sys/devices/system/cpu/cpu*/online; do [ -w "$c" ] && echo 1 >"$c" 2>/dev/null; done
    echo "sched_ext_state_end=$(state)" >>"$O/facts.env"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
{ echo "kernel=$(uname -r)"; echo "kernel_version=$(uname -v)"; echo "nproc=$N"
  echo "mem_total_kb=$(awk '/^MemTotal/ {print $2}' /proc/meminfo)"
  echo "pid_max=$(cat /proc/sys/kernel/pid_max) threads_max=$(cat /proc/sys/kernel/threads-max)"
  echo "hz=$(getconf CLK_TCK 2>/dev/null)"; echo "true_bin=$TRUE"
  echo "cc=$(command -v cc || command -v gcc || echo none) make=$(command -v make || echo none)"
  cat /sys/devices/system/cpu/cpu*/cache/index3/shared_cpu_list 2>/dev/null | sort -u | sed 's/^/llc=/'
  for c in /sys/devices/system/cpu/cpu*/online; do [ -w "$c" ] && echo "hotplug_ctl=$c"; done | head -3
} >"$O/facts.env"
lscpu >"$O/lscpu.txt" 2>&1 || :
"$A" start --dry-run --llc-batch >"$O/dry-run-llc.json" 2>"$O/dry-run-llc.err" || :
: >"$O/status.tsv"

# memory / loader sampler (2 s): t MemAvailable Slab SUnreclaim KernelStack PageTables kB, loader RSS kB, threads
sampler() {
    while :; do
        rss=0; [ -n "${1:-}" ] && rss=$(awk '/^VmRSS/ {print $2}' "/proc/$1/status" 2>/dev/null)
        th=$(ls -d /proc/[0-9]*/task/[0-9]* 2>/dev/null | wc -l)
        echo "$(date +%s) $(awk '/^(MemAvailable|Slab|SUnreclaim|KernelStack|PageTables):/ {printf "%s ", $2}' /proc/meminfo)${rss:-0} $th"
        sleep 2
    done
}
# wait for a pid at most $2 seconds; returns 124 (and kills it) if it is still alive
wait_bounded() {
    i=0; while kill -0 "$1" 2>/dev/null && [ "$i" -lt "$(($2 * 5))" ]; do sleep .2; i=$((i+1)); done
    if kill -0 "$1" 2>/dev/null; then kill -9 "$1" 2>/dev/null; wait "$1" 2>/dev/null; return 124; fi
    wait "$1"
}
X() { if [ "$MODE" = partial ] && [ -n "$LPID" ]; then "$A" run -- "$@"; else "$@"; fi; }
bgx() { out=$1; shift; X "$@" >"$out" 2>"${out%.json}.err" & PIDS="$PIDS $!"; }
probe_chunks() { # $1 = total seconds, $2 = chunk seconds, $3 = base
    k=0; left=$1
    while [ "$left" -ge 2 ]; do
        c=$2; [ "$c" -gt "$left" ] && c=$left
        X "$P" --duration "${c}s" --period 1ms --jitter 1ms --seed "$k" --label "$3-c$k" >"$3.probe$k.json" 2>"$3.probe$k.err" || echo "probe chunk $k rc=$?" >>"$3.notes"
        left=$((left - c)); k=$((k+1))
    done
}
make_project() { # small C project: 200 translation units, compiled by make -j
    d=/tmp/p18-make; rm -rf "$d"; mkdir -p "$d"
    i=0; objs=""
    while [ "$i" -lt 200 ]; do
        printf 'int f%d(int x){int s=0;for(int i=0;i<x;i++)s+=i*%d^(s>>3);return s;}\n' "$i" "$i" >"$d/f$i.c"
        objs="$objs f$i.o"; i=$((i+1))
    done
    printf 'int main(void){return 0;}\n' >"$d/main.c"
    printf 'all: prog\nprog: main.o%s\n\t$(CC) -o $@ $^\n%%.o: %%.c\n\t$(CC) -O2 -c $< -o $@\nclean:\n\trm -f *.o prog\n' "$objs" >"$d/Makefile"
    echo "$d"
}

run_scenario() { # $1 scenario, $2 duration, $3 base
    sc=$1; D=$2; b=$3
    case "$sc" in
        many*)
            k=${sc#many}
            bgx "$b.sleepers.json" "$L" sleepers --threads "$k" --period-min 50ms --period-max 500ms --work 20us --duration "${D}s" --label "$b"
            bgx "$b.hogs.json" "$S" cpu-burn --threads "$N" --duration "$((D+2))s" --label "$b-hogs"
            sleep 3; probe_chunks "$((D-4))" 60 "$b" ;;
        fork)
            bgx "$b.hogs.json" "$S" cpu-burn --threads "$((N/2 > 0 ? N/2 : 1))" --duration "$((D+2))s" --label "$b-hogs"
            bgx "$b.storm.json" "$L" fork --total 2000000 --concurrency "$((4*N))" --work 20us --duration "${D}s" --label "$b"
            sleep 1; probe_chunks "$((D-2))" 60 "$b" ;;
        exec)
            bgx "$b.storm.json" "$L" fork --exec "$TRUE" --total 2000000 --concurrency "$((2*N))" --duration "${D}s" --label "$b"
            sleep 1; probe_chunks "$((D-2))" 60 "$b" ;;
        threads)
            bgx "$b.storm.json" "$L" threads --total 50000000 --concurrency "$((4*N))" --work 10us --duration "${D}s" --label "$b"
            sleep 1; probe_chunks "$((D-2))" 60 "$b" ;;
        make)
            if [ "$(command -v make)" ] && [ "$(command -v cc || command -v gcc)" ]; then
                d=$(make_project); end=$(( $(date +%s) + D )); n=0
                ( while [ "$(date +%s)" -lt "$end" ]; do
                      t0=$(date +%s%N); X make -s -C "$d" clean >/dev/null 2>&1; X make -s -C "$d" -j "$((2*N))" CC="$(command -v cc || command -v gcc)" >/dev/null 2>"$b.make.err" || echo "make failed" >>"$b.notes"
                      echo "$(( ($(date +%s%N) - t0) / 1000000 ))" >>"$b.make.ms"
                  done ) & PIDS="$PIDS $!"
                sleep 1; probe_chunks "$((D-2))" 60 "$b"
            else echo "make/cc missing: skipped" >>"$b.notes"; sleep 1; fi ;;
        yield)
            bgx "$b.yield.json" "$L" yield --threads "$((2*N))" --duration "${D}s" --label "$b"
            sleep 1; probe_chunks "$((D-2))" 60 "$b" ;;
        hotplug)
            cpu=$((N-1)); ctl=/sys/devices/system/cpu/cpu$cpu/online
            bgx "$b.hogs.json" "$S" cpu-burn --threads "$N" --duration "$((D+2))s" --label "$b-hogs"
            bgx "$b.sleepers.json" "$L" sleepers --threads 200 --period-min 5ms --period-max 50ms --work 50us --duration "${D}s" --label "$b"
            ( sleep 3; X "$P" --duration "$((D-5))s" --period 1ms --jitter 1ms --seed 1 --label "$b" >"$b.probe0.json" 2>"$b.probe0.err" ) & PIDS="$PIDS $!"
            sleep 5
            if [ -w "$ctl" ]; then
                echo "$(date +%s%N) offline cpu$cpu state=$(state)" >>"$b.hotplug"
                echo 0 >"$ctl" 2>>"$b.hotplug"; echo "$(date +%s%N) rc=$? state=$(state)" >>"$b.hotplug"
                sleep 5
                echo "$(date +%s%N) online cpu$cpu state=$(state)" >>"$b.hotplug"
                echo 1 >"$ctl" 2>>"$b.hotplug"; echo "$(date +%s%N) rc=$? state=$(state)" >>"$b.hotplug"
            else echo "no writable $ctl" >>"$b.hotplug"; fi
            sleep "$((D-10 > 1 ? D-10 : 1))" ;;
        mixed)
            # long run: half hogs, 1000 sleepers, pingpong pairs, a fork burst every 30 s, probe chunks of 60 s
            bgx "$b.hogs.json" "$S" cpu-burn --threads "$((N/2 > 0 ? N/2 : 1))" --duration "$((D+2))s" --label "$b-hogs"
            bgx "$b.sleepers.json" "$L" sleepers --threads 1000 --period-min 10ms --period-max 200ms --work 50us --duration "${D}s" --label "$b"
            pp=$((2*N)); [ "$pp" -gt 600 ] && pp=600
            bgx "$b.pp.json" "$S" pingpong --threads "$pp" --work-min 5us --work-max 50us --duration "$((D > 600 ? 600 : D))s" --label "$b-pp"
            ( end=$(( $(date +%s) + D - 5 )); k=0
              while [ "$(date +%s)" -lt "$end" ]; do
                  sleep 30; X "$L" fork --total 5000 --concurrency "$((2*N))" --work 20us --duration 10s --label "$b-f$k" >"$b.fork$k.json" 2>"$b.fork$k.err"; k=$((k+1))
              done ) & PIDS="$PIDS $!"
            # pingpong is capped at 600 s by synth-load: relaunch it for longer runs
            ( t=600; k=1; while [ "$t" -lt "$((D-10))" ]; do sleep 598
                  r=$((D - t)); [ "$r" -gt 600 ] && r=600
                  X "$S" pingpong --threads "$pp" --work-min 5us --work-max 50us --duration "${r}s" --label "$b-pp$k" >"$b.pp$k.json" 2>"$b.pp$k.err"
                  t=$((t + 600)); k=$((k+1)); done ) & PIDS="$PIDS $!"
            sleep 2; probe_chunks "$((D-4))" 60 "$b" ;;
        live)
            # Phase 13d conditions: cpu_bound tasks behind each other in local DSQs (victim-local)
            # with latency wakeups preempting them, plus a make -j when available
            bgx "$b.hogs.json" "$S" cpu-burn --threads "$((2*N))" --duration "$((D+2))s" --label "$b-hogs"
            bgx "$b.int.json" "$S" interactive --threads 8 --duration "${D}s" --label "$b-int"
            if [ "$(command -v make)" ] && [ "$(command -v cc || command -v gcc)" ]; then
                d=$(make_project)
                ( t0=$(date +%s%N); X make -s -C "$d" -j "$((2*N))" CC="$(command -v cc || command -v gcc)" >/dev/null 2>"$b.make.err"; echo "$(( ($(date +%s%N) - t0) / 1000000 ))" >>"$b.make.ms" ) & PIDS="$PIDS $!"
            fi
            sleep 1; probe_chunks "$((D-2))" 30 "$b" ;;
        *) echo "unknown scenario $sc" >&2; exit 2 ;;
    esac
}

while read -r NAME MODE CONFIG SCEN DUR ONLYT <&3; do
    case "$NAME" in ''|'#'*) continue ;; esac
    # shellcheck disable=SC2254
    case "${DP_TARGET:-}" in ${ONLYT:-*}) ;; *) continue ;; esac
    b=$R/$NAME; PIDS=""
    [ "$(state)" = disabled ] || { echo "$NAME: sched_ext not disabled before start" >&2; exit 1; }
    dmesg -c >/dev/null 2>&1 || :
    t_start=$(date +%s)
    AB=$A; flags=""; guard="--progress-guard"
    if [ "$CONFIG" != eevdf ]; then
        for tok in $(echo "$CONFIG" | tr '+' ' '); do
            case "$tok" in
                p10) ;;
                lt) flags="$flags --local-timer" ;;
                wg) flags="$flags --wake-group" ;;
                llc) flags="$flags --llc-batch --local-dispatch-batch" ;;
                hill) flags="$flags --autotune hill" ;;
                ly) flags="$flags --local-timer --local-yield"; AB=$B/aegis-sched-ly ;;
                fix) AB=$B/aegis-sched-fix ;;
                noguard) guard="" ;;
                *) echo "unknown config token $tok" >&2; exit 2 ;;
            esac
        done
        sw=""; [ "$MODE" = switchall ] && sw="--switch-all"
        # shellcheck disable=SC2086
        AEGIS_ALLOW_SWITCH_ALL=vm "$AB" start $flags $guard $sw --duration "$((DUR+120))" --run-dir "$RD" >"$b.loader.log" 2>&1 & LPID=$!
        i=0; while [ "$(state)" != enabled ] && kill -0 "$LPID" 2>/dev/null && [ "$i" -lt 150 ]; do sleep .2; i=$((i+1)); done
        [ "$(state)" = enabled ] && kill -0 "$LPID" 2>/dev/null || { echo "$NAME load failed"; printf '%s\tload_failed\t%s\t-\n' "$NAME" "$(state)" >>"$O/status.tsv"; wait "$LPID" 2>/dev/null; LPID=""; continue; }
    fi
    sampler "$LPID" >"$b.mem.log" 2>/dev/null & MPID=$!
    run_scenario "$SCEN" "$DUR" "$b"
    stuck=0
    for p in $PIDS; do wait_bounded "$p" 90; rc=$?; [ "$rc" = 124 ] && stuck=$((stuck+1)); done
    PIDS=""
    kill "$MPID" 2>/dev/null; wait "$MPID" 2>/dev/null; MPID=""
    alive=baseline; lrc=-
    if [ -n "$LPID" ]; then
        alive=no; kill -0 "$LPID" 2>/dev/null && [ "$(state)" = enabled ] && alive=yes
        "$A" stop --run-dir "$RD" >"$b.stop.log" 2>&1 || :
        wait "$LPID"; lrc=$?; LPID=""
        cp "$RD/stats.json" "$b.stats.json" 2>/dev/null || :
    fi
    dmesg >"$b.dmesg" 2>&1 || :
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$NAME" "$alive" "$(state)" "$lrc" "$stuck" "$MODE" "$CONFIG" "$(( $(date +%s) - t_start ))" >>"$O/status.tsv"
    [ "$(state)" = disabled ] || { echo "$NAME: state $(state) after stop" >&2; exit 1; }
    for c in /sys/devices/system/cpu/cpu*/online; do [ -w "$c" ] && echo 1 >"$c" 2>/dev/null; done
    sleep 2
done 3<"$W/.p18-cases"

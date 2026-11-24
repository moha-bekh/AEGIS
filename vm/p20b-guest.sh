#!/bin/sh
# Phase 20b (conformance audit, root part) in an isolated distroproof guest. Never run on the host.
# Cases come from .p20b-cases (written by vm/p20b-run.sh), one per line:
#   NAME MODE CONFIG SCENARIO DURATION_S [TARGET_GLOB]
# MODE: partial | switchall (AEGIS_ALLOW_SWITCH_ALL=vm, guest only)
# CONFIG: eevdf (no BPF scheduler) or '+'-joined tokens:
#   p10 (default profile)  fk (--fair-keep)  cr (--cpu-release)  norestart (--no-restart)
#   cg (--cgroup-weight --cgroup-max)  im (--enq-immed)  vf (--vclock-fresh)
#   rmaxN (--restart-max N)
# SCENARIO:
#   hotplugK   K cycles: cpu c (rotating over 1..N-1) offline 2 s, online 2 s, under load
#   hpstormK   K fast cycles (offline / online every 0.3 s, two CPUs at once when N >= 4)
#   pmtest     suspend paths through /sys/power/pm_test (freezer, devices, core: the kernel
#              resumes by itself after 5 s), then a real s2idle with an RTC wake alarm
#   pm-LEVEL-STATE  one pm_test step only (LEVEL = freezer|devices|platform|processors|core,
#              STATE = freeze|mem), repeated 3 times
#   s2idle | s3     one real suspend (freeze / mem with mem_sleep=deep), woken by rtc0 (+5 s)
#   rtRUNTIME[-nosrv][-pin]  SCHED_FIFO hogs on CPUs 0..N/2-1 against SCHED_EXT/fair load;
#              RUNTIME = dflt | 950 (950000) | inf (-1) (kernel.sched_rt_runtime_us); -nosrv: ext_server
#              and fair_server runtime 0 (debugfs); -pin: one victim pinned on CPU 0
#   conform    nice / SCHED_IDLE / cgroup cpu.weight / cpu.max / affinity churn (C1..C5 of
#              benchmarks/scripts/phase20b.sh, with shell busy loops and CPU ticks)
# State transitions of /sys/kernel/sched_ext/state are logged every 10 ms (uptime, centiseconds).
# Progress: every step is announced BEFORE it runs on stdout (relayed live by the distroproof
# agent over the serial channel into the host's progress.log, so it survives a guest hang),
# on /dev/kmsg and in out/progress.log.
set -u
W=$(pwd); B=$W/build/bin; A=$B/aegis-sched; S=$B/synth-load; P=$B/wakeup-probe; L=$B/scale-load
O=$W/out; R=$O/raw; RD=/run/aegis-p20b; STATE=/sys/kernel/sched_ext/state
mkdir -p "$R" "$RD"
grep -qw hypervisor /proc/cpuinfo && [ "$(id -u)" = 0 ] || exit 3
N=$(nproc); LPID=""; PIDS=""; SPOLL=""
state() { cat "$STATE" 2>/dev/null || echo absent; }
# progress on the serial console (distroproof shows it on a timeout) and in out/progress.log
log() { m="$(up) p20b: $*"; echo "$m"; echo "<1>$m" >/dev/kmsg 2>/dev/null; echo "$m" >>"$O/progress.log"; }
# a step that may hang the guest: announce it and give the agent time to relay the line
risky() { log "$*"; sync; sleep 1; }
up() { read -r u _ </proc/uptime; echo "$u"; }
RT0=$(cat /proc/sys/kernel/sched_rt_runtime_us)
DBG=/sys/kernel/debug/sched
[ -d "$DBG" ] || mount -t debugfs none /sys/kernel/debug 2>/dev/null
restore_rt() {
    echo "$RT0" >/proc/sys/kernel/sched_rt_runtime_us 2>/dev/null
    for f in "$DBG"/ext_server/cpu*/runtime "$DBG"/fair_server/cpu*/runtime; do
        [ -w "$f" ] && echo 50000000 >"$f" 2>/dev/null
    done
}
cleanup() {
    for p in $PIDS $SPOLL; do kill -9 "$p" 2>/dev/null || :; done
    pkill -9 -f p20b-busy 2>/dev/null
    if [ -n "$LPID" ]; then timeout 30 "$A" stop --run-dir "$RD" >/dev/null 2>&1 || kill "$LPID" 2>/dev/null || :; wait_bounded "$LPID" 30 || :; fi
    for c in /sys/devices/system/cpu/cpu*/online; do [ -w "$c" ] && echo 1 >"$c" 2>/dev/null; done
    restore_rt
    [ -w /sys/power/pm_test ] && echo none >/sys/power/pm_test 2>/dev/null
    echo "sched_ext_state_end=$(state)" >>"$O/facts.env"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
{ echo "kernel=$(uname -r)"; echo "kernel_version=$(uname -v)"; echo "nproc=$N"
  echo "hz=$(getconf CLK_TCK 2>/dev/null)"
  echo "sched_rt_runtime_us=$RT0 sched_rt_period_us=$(cat /proc/sys/kernel/sched_rt_period_us)"
  echo "power_state=$(cat /sys/power/state 2>/dev/null) mem_sleep=$(cat /sys/power/mem_sleep 2>/dev/null) pm_test=$(cat /sys/power/pm_test 2>/dev/null | tr '\n' ' ')"
  echo "rtc_wakealarm=$(ls /sys/class/rtc/rtc0/wakealarm 2>/dev/null)"
  for f in "$DBG"/ext_server/cpu0/runtime "$DBG"/ext_server/cpu0/period "$DBG"/fair_server/cpu0/runtime; do
      [ -r "$f" ] && echo "$f=$(cat "$f")"; done
  echo "cgroup_controllers=$(cat /sys/fs/cgroup/cgroup.controllers 2>/dev/null)"
  for t in chrt taskset nice rtcwake; do echo "tool_$t=$(command -v $t || echo none)"; done
  grep -E 'CONFIG_EXT_GROUP_SCHED|CONFIG_PM_DEBUG|CONFIG_RT_GROUP_SCHED|CONFIG_HOTPLUG_CPU=' "/lib/modules/$(uname -r)/build/.config" 2>/dev/null
  zcat /proc/config.gz 2>/dev/null | grep -E 'CONFIG_EXT_GROUP_SCHED|CONFIG_PM_DEBUG|CONFIG_RT_GROUP_SCHED|CONFIG_HOTPLUG_CPU='
} >"$O/facts.env"
: >"$O/status.tsv"

# sched_ext state transitions, 10 ms poll: "<uptime> <state>"
poller() { last=""; while :; do read -r s <"$STATE"; if [ "$s" != "$last" ]; then echo "$(up) $s"; last=$s; fi; sleep 0.01; done; }
wait_bounded() {
    i=0; while kill -0 "$1" 2>/dev/null && [ "$i" -lt "$(($2 * 5))" ]; do sleep .2; i=$((i+1)); done
    if kill -0 "$1" 2>/dev/null; then kill -9 "$1" 2>/dev/null; wait "$1" 2>/dev/null; return 124; fi
    wait "$1"
}
# kill a process and all its descendants (children first found, then the process)
kill_tree() { for k in $(pgrep -P "$1"); do kill_tree "$k"; done; kill -9 "$1" 2>/dev/null; }
stop_wd() { pkill -9 -P "$WD" 2>/dev/null; kill -9 "$WD" 2>/dev/null; wait "$WD" 2>/dev/null; }
X() { if [ "$MODE" = partial ] && [ -n "$LPID" ]; then "$A" run -- "$@"; else "$@"; fi; }
bgx() { out=$1; shift; X "$@" >"$out" 2>"${out%.json}.err" & PIDS="$PIDS $!"; }
# CPU ticks (utime+stime) of a pid and its threads
ticks() { awk '{print $14+$15}' "/proc/$1/stat" 2>/dev/null || echo 0; }
BUSY='while :; do :; done # p20b-busy'   # a CPU hog (sh); the comment tags it for pkill -f

base_load() { # $1 base, $2 duration: N hogs + 200 sleepers + probe
    bgx "$1.hogs.json" "$S" cpu-burn --threads "$N" --duration "$(($2+2))s" --label "$1-hogs"
    bgx "$1.sleepers.json" "$L" sleepers --threads 200 --period-min 5ms --period-max 50ms --work 50us --duration "${2}s" --label "$1"
    ( sleep 2; X "$P" --duration "$(($2-4))s" --period 1ms --jitter 1ms --seed 1 --label "$1" >"$1.probe0.json" 2>"$1.probe0.err" ) & PIDS="$PIDS $!"
}
set_online() { # $1 cpu, $2 0|1, $3 log
    log "step cpu$1 online=$2 (sched_ext $(state))"
    echo "$(up) cpu$1 online=$2 begin state=$(state)" >>"$3"
    echo "$2" >"/sys/devices/system/cpu/cpu$1/online" 2>>"$3"; rc=$?
    echo "$(up) cpu$1 online=$2 rc=$rc state=$(state)" >>"$3"
}

# ---- conformance (C1..C5): shares of CPU ticks on CPU 1 (or the whole VM for C1d / C5)
CPU=1; CDUR=10   # conform window (not DUR: the case loop reads DUR)
window() { # pids... -> "[t1,t2,...]" ticks during CDUR s after 2 s of warm-up, then kill
    sleep 2; a=""; for p in "$@"; do a="$a $(ticks "$p")"; done; sleep "$CDUR"
    o=""; set -- "$@"; i=1
    for p in "$@"; do t=$(ticks "$p"); s=$(echo "$a" | awk -v i="$i" '{print $i}'); o="$o${o:+,}$((t - s))"; i=$((i+1)); done
    for p in "$@"; do kill -9 "$p" 2>/dev/null; done; for p in "$@"; do wait "$p" 2>/dev/null; done
    echo "[$o]"
}
# XP: prefix that enrolls a command in sched_ext in partial mode (a command, not a function, so
# that "$!" of a background job is the hog itself: aegis-sched run, nice, taskset all exec)
pinned() { "$@" taskset -c "$CPU" sh -c "$BUSY" >/dev/null 2>&1 & echo $!; }
record() { echo "{\"case\":\"$1\",\"test\":\"$2\",\"values\":$3}" >>"$O/conform.jsonl"; log "conform $2 $3"; }
conform() { # $1 case name
    cg=/sys/fs/cgroup; XP=""; [ "$MODE" = partial ] && [ -n "$LPID" ] && XP="$A run --"
    for t in C1:5 C1b:19; do n=${t#*:}; c=${t%%:*}
        P1=$(pinned $XP); P2=$(pinned $XP nice -n "$n"); record "$1" "$c" "$(window "$P1" "$P2")"; sleep 1; done
    P1=$(pinned $XP); P2=$(pinned $XP); P3=$(pinned $XP nice -n 10); record "$1" C1c "$(window "$P1" "$P2" "$P3")"; sleep 1
    # C1d: N nice-0 vs N nice-19 hogs, not pinned (one process per hog: sum their ticks)
    g0=""; g19=""; i=0
    while [ "$i" -lt "$N" ]; do $XP sh -c "$BUSY" >/dev/null 2>&1 & g0="$g0 $!"
        $XP nice -n 19 sh -c "$BUSY" >/dev/null 2>&1 & g19="$g19 $!"; i=$((i+1)); done
    sleep 2; a0=0; a19=0; for p in $g0; do a0=$((a0 + $(ticks "$p"))); done; for p in $g19; do a19=$((a19 + $(ticks "$p"))); done
    sleep "$CDUR"; b0=0; b19=0; for p in $g0; do b0=$((b0 + $(ticks "$p"))); done; for p in $g19; do b19=$((b19 + $(ticks "$p"))); done
    for p in $g0 $g19; do kill -9 "$p" 2>/dev/null; wait "$p" 2>/dev/null; done
    record "$1" C1d "[$((b0 - a0)),$((b19 - a19))]"; sleep 1
    # C2: SCHED_IDLE competitor (partial: chrt -i takes it out of sched_ext)
    P1=$(pinned $XP); P2=$(pinned chrt -i 0); record "$1" C2 "$(window "$P1" "$P2")"; sleep 1
    # C3 / C4: cgroup v2 cpu.weight and cpu.max (root in the guest: direct cgroupfs writes)
    if grep -qw cpu "$cg/cgroup.controllers" 2>/dev/null; then
        echo +cpu >"$cg/cgroup.subtree_control" 2>/dev/null
        for g in p20b-w100 p20b-w1000 p20b-max20; do rmdir "$cg/$g" 2>/dev/null; mkdir -p "$cg/$g"; done
        echo 100 >"$cg/p20b-w100/cpu.weight"; echo 1000 >"$cg/p20b-w1000/cpu.weight"
        echo "20000 100000" >"$cg/p20b-max20/cpu.max"
        # the shell moves itself into the group, then execs the (enrolled) hog
        cgrun() { g=$1; sh -c 'echo $$ >"$1"; shift; exec "$@"' sh "$cg/$g/cgroup.procs" $XP taskset -c "$CPU" sh -c "$BUSY" >/dev/null 2>&1 & echo $!; }
        P1=$(cgrun p20b-w100); P2=$(cgrun p20b-w1000); record "$1" C3 "$(window "$P1" "$P2")"; sleep 1
        P1=$(cgrun p20b-max20); v=$(window "$P1"); record "$1" C4 "$(echo "$v" | sed "s/]/,$((CDUR * $(getconf CLK_TCK)))]/")"; sleep 1
        for g in p20b-w100 p20b-w1000 p20b-max20; do echo "$g $(tr '\n' ' ' <"$cg/$g/cpu.stat")" >>"$R/$1.cgroup"; done
        for g in p20b-w100 p20b-w1000 p20b-max20; do rmdir "$cg/$g" 2>/dev/null; done
    else record "$1" C3 '"no cpu controller"'; fi
    # C5: affinity churn: N hogs, affinity flipped between halves every 20 ms for CDUR s
    hs=""; i=0; while [ "$i" -lt "$N" ]; do $XP sh -c "$BUSY" >/dev/null 2>&1 & hs="$hs $!"; i=$((i+1)); done
    half=$((N / 2)); flips=0; end=$(( $(date +%s) + CDUR ))
    while [ "$(date +%s)" -lt "$end" ]; do
        if [ $((flips % 2)) = 0 ]; then m="0-$((half - 1))"; else m="$half-$((N - 1))"; fi
        for p in $hs; do taskset -pc "$m" "$p" >/dev/null 2>&1; done; flips=$((flips + 1)); sleep 0.02; done
    t=0; for p in $hs; do t=$((t + $(ticks "$p"))); kill -9 "$p" 2>/dev/null; wait "$p" 2>/dev/null; done
    record "$1" C5 "[$t,$flips]"
    # policy actually seen by the kernel for a hog of each kind (sanity)
    $XP sh -c "$BUSY" >/dev/null 2>&1 & p=$!; sleep 0.5; echo "policy_probe $(awk '/^policy/ {print $3}' /proc/$p/sched 2>/dev/null)" >>"$R/$1.cgroup"; kill -9 $p; wait $p 2>/dev/null
}

run_scenario() { # $1 scenario, $2 duration, $3 base
    sc=$1; D=$2; b=$3
    case "$sc" in
        hotplug*|hpstorm*)
            k=${sc#hotplug}; [ "$k" = "$sc" ] && k=${sc#hpstorm}
            base_load "$b" "$D"
            sleep 4; i=0
            while [ "$i" -lt "$k" ]; do
                c=$(( 1 + i % (N - 1) ))
                case "$sc" in
                    hotplug*) set_online "$c" 0 "$b.hotplug"; sleep 2; set_online "$c" 1 "$b.hotplug"; sleep 2 ;;
                    hpstorm*)
                        c2=$(( 1 + (i + 1) % (N - 1) ))
                        set_online "$c" 0 "$b.hotplug"; [ "$N" -ge 4 ] && set_online "$c2" 0 "$b.hotplug"
                        sleep 0.3; set_online "$c" 1 "$b.hotplug"; [ "$N" -ge 4 ] && set_online "$c2" 1 "$b.hotplug"
                        sleep 0.3 ;;
                esac
                i=$((i+1))
            done
            echo "$(up) cycles done state=$(state)" >>"$b.hotplug"
            sleep 6 ;;
        pmtest)
            base_load "$b" "$D"
            sleep 4
            for lv in freezer devices platform processors core; do
                for st in freeze mem; do
                    grep -qw "$st" /sys/power/state || continue
                    grep -qw "$lv" /sys/power/pm_test 2>/dev/null || continue
                    echo "$lv" >/sys/power/pm_test 2>>"$b.pm" || continue
                    echo "$(up) pm_test=$lv state=$st begin sched_ext=$(state)" >>"$b.pm"
                    risky "step pm_test=$lv state=$st"
                    echo "$st" >/sys/power/state 2>>"$b.pm"; rc=$?
                    echo "$(up) pm_test=$lv state=$st rc=$rc sched_ext=$(state)" >>"$b.pm"
                    echo none >/sys/power/pm_test; sleep 3
                done
            done
            # a real suspend-to-idle, woken by the RTC alarm
            if [ -w /sys/class/rtc/rtc0/wakealarm ] && grep -qw freeze /sys/power/state; then
                echo 0 >/sys/class/rtc/rtc0/wakealarm; echo +5 >/sys/class/rtc/rtc0/wakealarm
                echo "$(up) s2idle begin sched_ext=$(state) $(date +%s)" >>"$b.pm"
                risky "step s2idle (rtc +5 s)"
                echo freeze >/sys/power/state 2>>"$b.pm"; rc=$?
                echo "$(up) s2idle rc=$rc sched_ext=$(state) $(date +%s)" >>"$b.pm"
                sleep 3
            else echo "no rtc wakealarm: s2idle skipped" >>"$b.pm"; fi
            sleep 3 ;;
        pm-*)
            spec=${sc#pm-}; lv=${spec%-*}; st=${spec#*-}
            base_load "$b" "$D"
            sleep 4
            if ! grep -qw "$st" /sys/power/state; then echo "state $st not supported" >>"$b.pm"
            elif ! grep -qw "$lv" /sys/power/pm_test 2>/dev/null; then echo "pm_test $lv not supported" >>"$b.pm"
            else
                for rep in 1 2 3; do
                    echo "$lv" >/sys/power/pm_test 2>>"$b.pm" || { echo "pm_test $lv refused" >>"$b.pm"; break; }
                    echo "$(up) rep=$rep pm_test=$lv state=$st begin sched_ext=$(state)" >>"$b.pm"
                    risky "step rep=$rep pm_test=$lv state=$st (sched_ext $(state))"
                    echo "$st" >/sys/power/state 2>>"$b.pm"; rc=$?
                    echo "$(up) rep=$rep pm_test=$lv state=$st rc=$rc sched_ext=$(state)" >>"$b.pm"
                    log "step done rep=$rep rc=$rc (sched_ext $(state))"
                    echo none >/sys/power/pm_test; sleep 4
                done
            fi
            sleep 3 ;;
        s2idle|s3)
            st=freeze; [ "$sc" = s3 ] && st=mem
            base_load "$b" "$D"
            sleep 4
            w=/sys/class/rtc/rtc0/device/power/wakeup
            echo "rtc_wakeup_before=$(cat $w 2>/dev/null) mem_sleep=$(cat /sys/power/mem_sleep 2>/dev/null)" >>"$b.pm"
            [ -w "$w" ] && echo enabled >"$w" 2>>"$b.pm"
            [ "$sc" = s3 ] && { echo deep >/sys/power/mem_sleep 2>>"$b.pm" || echo "mem_sleep deep refused" >>"$b.pm"; }
            if [ -w /sys/class/rtc/rtc0/wakealarm ] && grep -qw "$st" /sys/power/state; then
                echo 0 >/sys/class/rtc/rtc0/wakealarm; echo +5 >/sys/class/rtc/rtc0/wakealarm
                echo "$(up) $sc begin sched_ext=$(state) wall=$(date +%s) alarm=$(cat /sys/class/rtc/rtc0/wakealarm)" >>"$b.pm"
                risky "step $sc: echo $st >/sys/power/state, rtc wake +5 s (sched_ext $(state))"
                echo "$st" >/sys/power/state 2>>"$b.pm"; rc=$?
                echo "$(up) $sc rc=$rc sched_ext=$(state) wall=$(date +%s)" >>"$b.pm"
                log "step $sc done rc=$rc (sched_ext $(state))"
                cat /sys/power/suspend_stats/success /sys/power/suspend_stats/fail 2>/dev/null | tr '\n' ' ' | sed 's/^/suspend_stats success fail: /' >>"$b.pm"; echo >>"$b.pm"
            else echo "no rtc wakealarm or $st unsupported: $sc skipped" >>"$b.pm"; fi
            sleep 6 ;;
        rt*)
            spec=${sc#rt}; rtv=${spec%%-*}
            case "$rtv" in dflt) rtv="" ;; inf) rtv=-1 ;; 950) rtv=950000 ;; esac
            risky "step rt setup runtime=${rtv:-default} ($sc)"
            [ -n "$rtv" ] && { echo "$rtv" >/proc/sys/kernel/sched_rt_runtime_us 2>>"$b.rt" || echo "rt_runtime $rtv refused" >>"$b.rt"; }
            case "$sc" in *-nosrv*)
                for f in "$DBG"/ext_server/cpu*/runtime "$DBG"/fair_server/cpu*/runtime; do echo 0 >"$f" 2>>"$b.rt"; done ;; esac
            echo "rt_runtime=$(cat /proc/sys/kernel/sched_rt_runtime_us) ext_server0=$(cat "$DBG"/ext_server/cpu0/runtime 2>/dev/null) fair_server0=$(cat "$DBG"/fair_server/cpu0/runtime 2>/dev/null)" >>"$b.rt"
            base_load "$b" "$D"
            case "$sc" in *-pin*) bgx "$b.victim.json" taskset -c 0 "$S" cpu-burn --threads 1 --duration "$((D-2))s" --label "$b-victim" ;; esac
            sleep 2
            h=$((N / 2)); i=0
            while [ "$i" -lt "$h" ]; do
                taskset -c "$i" chrt -f 50 "$S" cpu-burn --threads 1 --duration "$((D-6))s" --label "$b-rt$i" >"$b.rt$i.json" 2>"$b.rt$i.err" & PIDS="$PIDS $!"
                i=$((i+1))
            done
            echo "$(up) $h FIFO hogs started state=$(state)" >>"$b.rt"
            log "step $h FIFO hogs running (sched_ext $(state))"
            sleep "$((D-4))"
            echo "$(up) end state=$(state)" >>"$b.rt" ;;
        conform)
            conform "$(basename "$b")" ;;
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
    log "case $NAME start (state $(state))"
    poller >"$b.state.log" 2>/dev/null & SPOLL=$!
    # per-case watchdog: a hung case must not eat the whole run (kills every child of this shell)
    # (its sleep must not hold stdout: the distroproof agent waits for EOF on it)
    ( sleep "$((DUR + 300))" >/dev/null 2>&1; read -r me _ </proc/self/stat
      log "case $NAME WATCHDOG: killing every descendant"; echo "case watchdog fired" >>"$b.notes"
      for c in $(pgrep -P $$); do [ "$c" = "$me" ] || kill_tree "$c"; done ) & WD=$!
    if [ "$CONFIG" != eevdf ]; then
        flags=""
        for tok in $(echo "$CONFIG" | tr '+' ' '); do
            case "$tok" in
                p10) ;;
                fk) flags="$flags --fair-keep" ;;
                cg) flags="$flags --cgroup-weight --cgroup-max" ;;
                cr) flags="$flags --cpu-release" ;;
                im) flags="$flags --enq-immed" ;;
                vf) flags="$flags --vclock-fresh" ;;
                vq) flags="$flags --vclock-queued" ;;
                nwl) flags="$flags --no-wake-llc" ;;
                nkb) flags="$flags --no-kthread-boost" ;;
                norestart) flags="$flags --no-restart" ;;
                rmax*) flags="$flags --restart-max ${tok#rmax}" ;;
                *) echo "unknown config token $tok" >&2; exit 2 ;;
            esac
        done
        sw=""; [ "$MODE" = switchall ] && sw="--switch-all"
        # shellcheck disable=SC2086
        AEGIS_ALLOW_SWITCH_ALL=vm "$A" start $flags $sw --duration "$((DUR+600))" --run-dir "$RD" >"$b.loader.log" 2>&1 & LPID=$!
        i=0; while [ "$(state)" != enabled ] && kill -0 "$LPID" 2>/dev/null && [ "$i" -lt 150 ]; do sleep .2; i=$((i+1)); done
        [ "$(state)" = enabled ] && kill -0 "$LPID" 2>/dev/null || { echo "$NAME load failed"; printf '%s\tload_failed\t%s\t-\n' "$NAME" "$(state)" >>"$O/status.tsv"; wait "$LPID" 2>/dev/null; LPID=""; kill "$SPOLL"; stop_wd; SPOLL=""; continue; }
    fi
    log "step scenario $SCEN ${DUR}s (sched_ext $(state))"
    run_scenario "$SCEN" "$DUR" "$b"
    log "step wait workloads (sched_ext $(state))"
    stuck=0
    for p in $PIDS; do wait_bounded "$p" 90; rc=$?; [ "$rc" = 124 ] && stuck=$((stuck+1)); done
    PIDS=""
    alive=baseline; lrc=-
    if [ -n "$LPID" ]; then
        alive=no; kill -0 "$LPID" 2>/dev/null && [ "$(state)" = enabled ] && alive=yes
        cp "$RD/stats.json" "$b.stats-live.json" 2>/dev/null || :
        log "step stop loader (sched_ext $(state))"
        timeout 60 "$A" stop --run-dir "$RD" >"$b.stop.log" 2>&1 || echo "stop rc=$?" >>"$b.notes"
        wait_bounded "$LPID" 60; lrc=$?; LPID=""
        cp "$RD/stats.json" "$b.stats.json" 2>/dev/null || :
    fi
    sleep 0.2; kill "$SPOLL" 2>/dev/null; wait "$SPOLL" 2>/dev/null; SPOLL=""
    dmesg >"$b.dmesg" 2>&1 || :
    restore_rt
    stop_wd
    log "case $NAME end alive=$alive state=$(state) loader_rc=$lrc stuck=$stuck"
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$NAME" "$alive" "$(state)" "$lrc" "$stuck" "$MODE" "$CONFIG" "$(( $(date +%s) - t_start ))" >>"$O/status.tsv"
    [ "$(state)" = disabled ] || { echo "$NAME: state $(state) after stop" >&2; exit 1; }
    for c in /sys/devices/system/cpu/cpu*/online; do [ -w "$c" ] && echo 1 >"$c" 2>/dev/null; done
    sleep 2
done 3<"$W/.p20b-cases"

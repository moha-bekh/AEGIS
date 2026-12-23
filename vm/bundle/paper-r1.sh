#!/bin/sh
# Aegis — paper v1, R1: the headline measures on another bare-metal machine
# (docs/paper/v1-readiness.md). Run as root from the unpacked battle bundle:
#
#   sudo sh ./paper-r1.sh                          # partial mode, 3 rounds, 15 s per measure
#   sudo AEGIS_R1_ROUNDS=5 AEGIS_R1_DUR=20 sh ./paper-r1.sh
#   sudo AEGIS_R1_MODE=switchall sh ./paper-r1.sh  # disposable machine with a console only
#   sudo AEGIS_R1_COMPILE=1 sh ./paper-r1.sh       # adds the kernel-build scenario (setup downloads Linux)
#
# Configurations, order rotated each round: eevdf (no BPF scheduler), aegis (binary default),
# and every published scx scheduler found in PATH (scx_lavd, scx_bpfland, scx_flash, ...; package
# scx-scheds). Partial mode: measured tasks and hogs run SCHED_EXT (aegis-sched run --), and only
# schedulers with a partial mode run (lavd, rusty, rustland). Switch-all: all of them, every task.
# Scenarios (N = nproc):
#   P2N   wakeup probe (1 ms ± 1 ms) + 2N CPU hogs: worst wakeups (p99.9)
#   I8N   8 interactive threads + N CPU hogs: wakeup p99
#   PP    hackbench-like: 2N ping-pong pairs + the probe: round trips/s and probe p99.9
#   SVC   client/server chain (synth-load svc, 24 clients, unix sockets), alone: requests/s
#   CMP   (AEGIS_R1_COMPILE=1) Linux build -j N in a loop + 8 interactive threads: wakeup p99
# Output: aegis-r1-<host>-<UTC>.tar.gz (facts, raw JSON, status). sched_ext left disabled.
set -u
cd "$(dirname "$0")" || exit 1
[ "$(id -u)" = 0 ] || { echo "paper-r1.sh: run as root" >&2; exit 1; }
W=$(pwd); B=$W/build/bin; A=$B/aegis-sched; P=$B/wakeup-probe; S=$B/synth-load
O=$W/out-r1; R=$O/raw; RD=/run/aegis-r1; STATE=/sys/kernel/sched_ext/state
ROUNDS=${AEGIS_R1_ROUNDS:-3}; DUR=${AEGIS_R1_DUR:-15}; MODE=${AEGIS_R1_MODE:-partial}
KSRC=${AEGIS_R1_KSRC:-/var/tmp/aegis-r1-linux}
rm -rf "$O"; mkdir -p "$R" "$RD"
N=$(nproc); H2=$((2 * N))
log() { echo "[r1 $(date +%H:%M:%S)] $*"; }
st() { cat $STATE 2>/dev/null || echo absent; }
[ -d /sys/kernel/sched_ext ] || { echo "this kernel has no sched_ext (CONFIG_SCHED_CLASS_EXT)" >&2; exit 2; }
[ "$(st)" = disabled ] || { echo "sched_ext is $(st): stop the running scheduler first" >&2; exit 2; }

# ---- setup: hog tool, scx schedulers, build deps (best effort, recorded)
if command -v dnf >/dev/null 2>&1; then PM="dnf -y -q install"
elif command -v apt-get >/dev/null 2>&1; then PM="apt-get -y -qq install"
elif command -v pacman >/dev/null 2>&1; then PM="pacman -S --needed --noconfirm"
else PM=""; fi
: >"$O/setup.log"
pm() { [ -n "$PM" ] && $PM "$@" >>"$O/setup.log" 2>&1; }
# The bundle's own tools come first (x86_64: static stress-ng, scx v1.1.4 = the paper's versions,
# same binaries on every machine, no network needed); the distro's packages are the fallback.
SNG_SRC=distro
if [ -x "$B/stress-ng" ] && "$B/stress-ng" --version >/dev/null 2>&1; then PATH=$B:$PATH; export PATH; SNG_SRC=bundle; fi
command -v stress-ng >/dev/null 2>&1 || pm stress-ng
command -v stress-ng >/dev/null 2>&1 || { echo "stress-ng missing (install it)" >&2; exit 2; }
if [ -x "$W/build/scx/scx_lavd" ]; then
    # runtime libraries of the bundled scx binaries, only if they do not run yet (names differ by
    # distro; one call each so a missing name does not cancel the others)
    "$W/build/scx/scx_lavd" --version >/dev/null 2>&1 || for p in elfutils-libelf libelf1t64 libelf1 libelf zlib libzstd libzstd1 zstd; do pm "$p"; done
    "$W/build/scx/scx_rustland" --version >/dev/null 2>&1 || for p in libseccomp libseccomp2; do pm "$p"; done
elif ! command -v scx_lavd >/dev/null 2>&1; then pm scx-scheds; fi
[ "${AEGIS_R1_COMPILE:-0}" = 1 ] && pm gcc make flex bison bc perl elfutils-libelf-devel openssl-devel \
    libelf-dev libssl-dev xz curl
if [ "${AEGIS_R1_COMPILE:-0}" = 1 ] && [ ! -f "$KSRC/Makefile" ]; then
    mkdir -p "$KSRC" && curl -fsSL https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.tar.xz \
        | tar xJ -C "$KSRC" --strip-components=1 && make -s -C "$KSRC" defconfig >/dev/null \
        || { echo "kernel source setup failed" >&2; exit 2; }
fi

# ---- configurations
# The schedulers shipped in the bundle (build/scx) if they run here; else the distro's scx package.
SCX_SRC=none
if [ -x "$W/build/scx/scx_lavd" ] && "$W/build/scx/scx_lavd" --version >/dev/null 2>&1; then
    PATH=$W/build/scx:$PATH; export PATH; SCX_SRC="bundle ($(cat "$W/build/scx/VERSION" 2>/dev/null))"
elif command -v scx_lavd >/dev/null 2>&1 || command -v scx_bpfland >/dev/null 2>&1; then
    SCX_SRC="distro$([ -x "$W/build/scx/scx_lavd" ] && echo ", bundled copy unusable: $("$W/build/scx/scx_lavd" --version 2>&1 | head -1)")"
fi
# Switch-all: aegis-sched --attended-host requires the emergency SysRq-S (kernel.sysrq 1 or bit
# 0x100); enabled for the run after the exit trap is set, previous value restored at exit.
SYSRQ0=$(cat /proc/sys/kernel/sysrq 2>/dev/null || echo "")
CFGS="eevdf aegis"
for n in lavd bpfland flash rusty cosmos p2dq rustland; do
    command -v "scx_$n" >/dev/null 2>&1 || continue
    case "$MODE:$n" in partial:lavd|partial:rusty|partial:rustland|switchall:*) CFGS="$CFGS scx-$n" ;; esac
done
SCN="P2N I8N PP SVC"; [ "${AEGIS_R1_COMPILE:-0}" = 1 ] && SCN="$SCN CMP"

{
    echo "host=$(hostname)"; echo "kernel=$(uname -r)"; echo "arch=$(uname -m)"; echo "nproc=$N"
    echo "os=$(. /etc/os-release 2>/dev/null; echo "${PRETTY_NAME:-?}")"
    echo "cpu_model=$(awk -F': ' '/model name/ {print $2; exit}' /proc/cpuinfo)"
    command -v lscpu >/dev/null 2>&1 && lscpu | sed -n 's/^\(Model name\|Socket(s)\|Core(s) per socket\|Thread(s) per core\|NUMA node(s)\|L3 cache\): */\1=/p' | tr ' ' '_'
    echo "mem_kb=$(awk '/MemTotal/ {print $2}' /proc/meminfo)"
    V=$(systemd-detect-virt 2>/dev/null); echo "virt=${V:-unknown}"
    echo "mode=$MODE"; echo "rounds=$ROUNDS"; echo "duration_s=$DUR"; echo "configs=$CFGS"; echo "scenarios=$SCN"
    echo "bundle_commit=$(cat "$W/COMMIT" 2>/dev/null)"; echo "scx_source=$SCX_SRC"; echo "sysrq_initial=$SYSRQ0"; echo "stress_ng=$(stress-ng --version 2>&1 | head -1) ($SNG_SRC)"
    for n in lavd bpfland flash rusty cosmos p2dq rustland; do
        command -v "scx_$n" >/dev/null 2>&1 && echo "scx_$n=$(scx_$n --version 2>&1 | head -1)"
    done
    echo "governor=$(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor 2>/dev/null || echo none)"
    KC=$( (zcat /proc/config.gz || cat "/boot/config-$(uname -r)") 2>/dev/null)
    echo "config_hz=$(echo "$KC" | sed -n 's/^CONFIG_HZ=//p')"
    echo "config_sched_class_ext=$(echo "$KC" | sed -n 's/^CONFIG_SCHED_CLASS_EXT=//p')"
    echo "microcode=$(awk '/^microcode/ {print $3; exit}' /proc/cpuinfo)"
    echo "smt=$(cat /sys/devices/system/cpu/smt/control 2>/dev/null || echo unknown)"
} >"$O/facts.env"
cat "$O/facts.env"

LPID=""
start_cfg() { # $1 cfg $2 tag
    case "$1" in
        eevdf) return 0 ;;
        aegis)
            if [ "$MODE" = switchall ]; then "$A" start --switch-all --attended-host --duration 1800 --run-dir "$RD" >"$R/$2.loader.log" 2>&1 &
            else "$A" start --duration 1800 --run-dir "$RD" >"$R/$2.loader.log" 2>&1 & fi
            LPID=$! ;;
        scx-*)
            n=${1#scx-}
            if [ "$MODE" = switchall ]; then "scx_$n" >"$R/$2.loader.log" 2>&1 &
            else "scx_$n" --partial >"$R/$2.loader.log" 2>&1 & fi
            LPID=$! ;;
    esac
    i=0; while [ $i -lt 150 ]; do [ "$(st)" = enabled ] && return 0; sleep 0.2; i=$((i + 1)); done
    return 1
}
stop_cfg() { # $1 cfg
    case "$1" in
        eevdf) return 0 ;;
        aegis) "$A" stop --run-dir "$RD" >/dev/null 2>&1 || kill -INT "$LPID" 2>/dev/null ;;
        scx-*) kill -INT "$LPID" 2>/dev/null ;;
    esac
    wait "$LPID" 2>/dev/null; LPID=""
    i=0; while [ $i -lt 50 ] && [ "$(st)" != disabled ]; do sleep 0.2; i=$((i + 1)); done
}
cleanup() {
    [ -n "$LPID" ] && kill -INT "$LPID" 2>/dev/null
    pkill -x stress-ng 2>/dev/null; pkill -f "make -s -C $KSRC" 2>/dev/null
    [ "$(st)" = disabled ] || { "$A" stop --run-dir "$RD" >/dev/null 2>&1; for n in lavd bpfland flash rusty cosmos p2dq rustland; do pkill -INT -x "scx_$n" 2>/dev/null; done; }
    [ -n "$SYSRQ0" ] && [ "$(cat /proc/sys/kernel/sysrq 2>/dev/null)" != "$SYSRQ0" ] && echo "$SYSRQ0" >/proc/sys/kernel/sysrq
    echo "sched_ext_state_end=$(st)" >>"$O/facts.env"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
if [ "$MODE" = switchall ] && [ -n "$SYSRQ0" ] && [ "$SYSRQ0" != 1 ] && [ $((SYSRQ0 & 256)) = 0 ]; then
    echo 1 >/proc/sys/kernel/sysrq && echo "paper-r1.sh: kernel.sysrq $SYSRQ0 -> 1 for the run (restored at exit)" >&2
fi

HPID=""
hogs() { "$@" stress-ng --cpu "$HN" --timeout "$((DUR + 3))s" --metrics --yaml "$base.stress.yaml" -q >/dev/null 2>&1 & HPID=$!; sleep 1; }
scenario() { # $1 scenario, prefix in "$@" after shift
    sc=$1; shift
    case "$sc" in
        P2N) HN=$H2; hogs "$@"
             "$@" "$P" --duration "${DUR}s" --period 1ms --jitter 1ms --seed "$rep" >"$base.probe.json" 2>"$base.err"; wait "$HPID" ;;
        I8N) HN=$N; hogs "$@"
             "$@" "$S" interactive --threads 8 --duration "${DUR}s" --seed "$rep" >"$base.synth.json" 2>"$base.err"; wait "$HPID" ;;
        PP)  "$@" "$S" pingpong --threads $((4 * N)) --duration "$((DUR + 2))s" --seed "$rep" >"$base.pp.json" 2>"$base.pp.err" &
             PPID_=$!; sleep 1
             "$@" "$P" --duration "${DUR}s" --period 1ms --jitter 1ms --seed "$rep" >"$base.probe.json" 2>"$base.err"; wait "$PPID_" ;;
        SVC) "$@" "$S" svc --clients 24 --duration "${DUR}s" --seed "$rep" >"$base.svc.json" 2>"$base.err" ;;
        CMP) ( while :; do "$@" make -s -C "$KSRC" -j"$N" clean >/dev/null 2>&1; "$@" make -s -C "$KSRC" -j"$N" >/dev/null 2>&1; done ) &
             CPID=$!; sleep 10
             "$@" "$S" interactive --threads 8 --duration "${DUR}s" --seed "$rep" >"$base.synth.json" 2>"$base.err"
             kill "$CPID" 2>/dev/null; pkill -f "make -s -C $KSRC" 2>/dev/null; wait "$CPID" 2>/dev/null; sleep 2 ;;
    esac
}

: >"$O/status.tsv"
set -- $CFGS; NC=$#
for rep in $(seq 1 "$ROUNDS"); do
    k=$(( (rep - 1) % NC )); i=0; ORDER=""
    for c in $CFGS; do [ $i -ge $k ] && ORDER="$ORDER $c"; i=$((i + 1)); done
    i=0; for c in $CFGS; do [ $i -lt $k ] && ORDER="$ORDER $c"; i=$((i + 1)); done
    for c in $ORDER; do
        tag=r$rep-$c; log "round $rep: $c"
        if ! start_cfg "$c" "$tag"; then
            log "$c did not enable"; printf '%s\t%s\tfail\n' "$rep" "$c" >>"$O/status.tsv"; stop_cfg "$c"; continue
        fi
        for sc in $SCN; do
            base=$R/$tag-$sc
            if [ "$c" != eevdf ] && [ "$MODE" = partial ]; then scenario "$sc" "$A" run --
            else scenario "$sc"; fi
        done
        alive=yes; [ "$c" = eevdf ] || [ "$(st)" = enabled ] || alive=no
        [ "$c" = aegis ] && cp "$RD/stats.json" "$R/$tag.aegis-stats.json" 2>/dev/null
        stop_cfg "$c"
        printf '%s\t%s\tok\t%s\n' "$rep" "$c" "$alive" >>"$O/status.tsv"
        [ "$(st)" = disabled ] || { log "sched_ext $(st) after $c: stopping"; exit 1; }
    done
done
T=$(date -u +%Y%m%dT%H%M%SZ); AR="aegis-r1-$(hostname)-$T.tar.gz"
echo "sched_ext_state_end=$(st)" >>"$O/facts.env"; echo "sysrq_end=$SYSRQ0 (restored at exit)" >>"$O/facts.env"
tar czf "$AR" -C "$W" out-r1
log "done; sched_ext $(st); results: $W/$AR"

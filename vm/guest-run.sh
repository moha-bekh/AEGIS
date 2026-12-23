#!/bin/sh
# Aegis VM matrix — guest side (docs/vm-matrix.md). Run by distroproof as root inside a
# disposable QEMU VM, from the copied vm/ directory. POSIX sh (Alpine has busybox only).
#
# For the distro kernel the VM boots, it records the facts (kernel, sched_ext, BTF, config),
# then, for each scheduler configuration:
#   eevdf          no BPF scheduler (fair class)
#   aegis          aegis-sched start (binary default, --profile p10)            partial | switch-all
#   p04            aegis-sched start --profile p04 --policy adaptive (first release, reference)
# Bare metal (no 'hypervisor' CPU flag, battle-test bundle): partial mode only, never switch-all.
# runs the short scenario set:
#   S1-load{0,N,2N}  wakeup-probe --period 1ms --jitter 1ms   + 0 / N / 2N CPU hogs
#   S2               synth-load interactive --threads 8        + N CPU hogs
# Partial mode: the measured tasks and the hogs are SCHED_EXT (`aegis-sched run --`, which
# sets the policy itself: chrt -e is missing from older util-linux and from busybox).
# Switch-all mode: everything runs as plain SCHED_OTHER (all of it is on sched_ext anyway).
# Hogs: stress-ng --cpu if installed (guest-setup.sh tries), else synth-load cpu-burn.
#
# Every configuration ends with the scheduler stopped and /sys/kernel/sched_ext/state checked;
# results go to out/ (brought back by distroproof's `collect`).
set -u
W=$(pwd)
B=$W/build/bin
A=$B/aegis-sched
P=$B/wakeup-probe
S=$B/synth-load
O=$W/out
R=$O/raw
RD=/run/aegis-vm
DUR=${AEGIS_VM_DUR:-$(cat "$W/.dur" 2>/dev/null || echo 6)}
STATE=/sys/kernel/sched_ext/state
mkdir -p "$R" "$RD"
STATUS=$O/status.tsv
: >"$STATUS"

log() { echo "[guest $(date +%H:%M:%S)] $*"; }

# Safety net: switch-all only inside a VM. On bare metal (battle-test bundle) partial mode only.
MODES="partial switchall"
IS_VM=no
grep -qw hypervisor /proc/cpuinfo && IS_VM=yes
# arm64 cpuinfo has no flags line: rely on systemd-detect-virt there (Lima/vz, UTM, QEMU)
[ "$IS_VM" = no ] && [ "$(uname -m)" = aarch64 ] && systemd-detect-virt --vm --quiet 2>/dev/null && IS_VM=yes
if [ "$IS_VM" = no ]; then
    echo "guest-run.sh: bare metal (no 'hypervisor' CPU flag): partial mode only" >&2
    MODES="partial"
fi
[ "$(id -u)" = 0 ] || { echo "guest-run.sh: must run as root (in the VM)" >&2; exit 3; }

N=$(nproc)
H2=$((2 * N))

# ---- facts (key=value, parsed on the host by vm/summarize.py)
kcfg() { # print the value of a kernel config option, or "unknown"
    v=""
    if [ -r /proc/config.gz ]; then
        v=$(zcat /proc/config.gz 2>/dev/null | grep -E "^($1=|# $1 is not set)" | head -1)
    fi
    if [ -z "$v" ]; then
        for f in "/boot/config-$(uname -r)" "/lib/modules/$(uname -r)/config" \
                 "/usr/lib/modules/$(uname -r)/config"; do
            [ -r "$f" ] && { v=$(grep -E "^($1=|# $1 is not set)" "$f" | head -1); break; }
        done
    fi
    case "$v" in
        "") echo unknown ;;
        "# "*) echo n ;;
        *) echo "${v#*=}" ;;
    esac
}
HOG=synth
command -v stress-ng >/dev/null 2>&1 && HOG=stress-ng
# run-matrix.sh --hog synth: force synth-load hogs (control for the hog tool)
[ "$(cat "$W/.hog" 2>/dev/null)" = synth ] && HOG=synth
{
    echo "target=${DP_TARGET:-?}"
    echo "image=${DP_IMAGE:-?}"
    echo "kernel=$(uname -r)"
    echo "kernel_version=$(uname -v)"
    echo "os=$(. /etc/os-release 2>/dev/null; echo "${PRETTY_NAME:-?}")"
    echo "nproc=$N"
    echo "mem_kb=$(awk '/MemTotal/ {print $2}' /proc/meminfo)"
    echo "sched_ext_sysfs=$([ -d /sys/kernel/sched_ext ] && echo yes || echo no)"
    echo "sched_ext_state_start=$(cat $STATE 2>/dev/null || echo absent)"
    echo "config_sched_class_ext=$(kcfg CONFIG_SCHED_CLASS_EXT)"
    echo "config_debug_info_btf=$(kcfg CONFIG_DEBUG_INFO_BTF)"
    echo "btf_vmlinux=$([ -r /sys/kernel/btf/vmlinux ] && echo yes || echo no)"
    echo "dmi_sys_vendor=$(cat /sys/class/dmi/id/sys_vendor 2>/dev/null || echo ?)"
    echo "hz_tick=$(kcfg CONFIG_HZ)"
    echo "preempt=$(uname -v | grep -oE 'PREEMPT[_A-Z]*' | head -1)"
    echo "hog_tool=$HOG"
    [ "$HOG" = stress-ng ] && echo "stress_ng_version=$(stress-ng --version 2>&1 | head -1)"
    echo "duration_s=$DUR"
    echo "modes=$MODES"
    m=$(awk -F': ' '/model name|^Model/ {print $2; exit}' /proc/cpuinfo)
    [ -z "$m" ] && command -v lscpu >/dev/null 2>&1 && m=$(lscpu | sed -n 's/^Model name: *//p' | head -1)
    echo "cpu_model=$m"
    echo "arch=$(uname -m)"
} >"$O/facts.env"
cat "$O/facts.env"
"$A" check --json >"$O/check.json" 2>"$O/check.err"
echo "aegis_check_rc=$?" >>"$O/facts.env"

LPID=""
loader_alive() { [ -n "$LPID" ] && kill -0 "$LPID" 2>/dev/null; }
st() { cat $STATE 2>/dev/null || echo absent; }

# start_aegis <tag> <mode partial|switchall> <flags...>; sets LPID; 0 if enabled
start_aegis() {
    tag=$1; mode=$2; shift 2
    if [ "$mode" = switchall ]; then
        AEGIS_ALLOW_SWITCH_ALL=vm "$A" start "$@" --switch-all --duration 900 --run-dir "$RD" \
            >"$R/$tag.loader.log" 2>&1 &
    else
        "$A" start "$@" --duration 900 --run-dir "$RD" >"$R/$tag.loader.log" 2>&1 &
    fi
    LPID=$!
    i=0
    while [ $i -lt 100 ]; do
        [ "$(st)" = enabled ] && loader_alive && return 0
        loader_alive || break
        sleep 0.2; i=$((i + 1))
    done
    return 1
}

# stop_aegis <tag>: graceful stop, then escalate; prints the final state
stop_aegis() {
    tag=$1
    how=none
    if loader_alive; then
        if "$A" stop --run-dir "$RD" >"$R/$tag.stop.log" 2>&1; then how=stop
        else
            kill -INT "$LPID" 2>/dev/null; sleep 3; how=sigint
            loader_alive && { kill -KILL "$LPID" 2>/dev/null; how=sigkill; }
        fi
    fi
    [ -n "$LPID" ] && wait "$LPID" 2>/dev/null
    echo "loader_rc=$?" >>"$R/$tag.stop.log"
    LPID=""
    i=0
    while [ $i -lt 50 ] && [ "$(st)" != disabled ] && [ "$(st)" != absent ]; do sleep 0.2; i=$((i + 1)); done
    cp "$RD/stats.json" "$R/$tag.aegis-stats.json" 2>/dev/null
    STOP_HOW=$how
}

cleanup() {
    if loader_alive; then
        "$A" stop --run-dir "$RD" >/dev/null 2>&1 || kill -KILL "$LPID" 2>/dev/null
    fi
    echo "sched_ext_state_end=$(st)" >>"$O/facts.env"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

HPID=""
hogs() { # hogs <n> <base> [prefix...]: background CPU hogs for DUR+2 s
    n=$1; base=$2; shift 2
    if [ "$HOG" = stress-ng ]; then
        "$@" stress-ng --cpu "$n" --timeout "$((DUR + 2))s" --metrics --yaml "$base.stress.yaml" -q \
            >/dev/null 2>"$base.hog.err" &
    else
        "$@" "$S" cpu-burn --threads "$n" --duration "$((DUR + 2))s" --label "$(basename "$base")-hogs" \
            >"$base.hog.json" 2>"$base.hog.err" &
    fi
    HPID=$!
    sleep 1
}

scenarios() { # scenarios <tag> [prefix...]
    tag=$1; shift
    for load in 0 "$N" "$H2"; do
        base=$R/$tag-S1-load$load; HPID=""
        [ "$load" -gt 0 ] && hogs "$load" "$base" "$@"
        "$@" "$P" --duration "${DUR}s" --period 1ms --jitter 1ms --seed 1 --label "$tag-S1-$load" \
            >"$base.probe.json" 2>"$base.probe.err"
        [ -n "$HPID" ] && wait "$HPID"
    done
    base=$R/$tag-S2
    hogs "$N" "$base" "$@"
    "$@" "$S" interactive --threads 8 --duration "${DUR}s" --seed 1 --label "$tag-S2" \
        >"$base.synth.json" 2>"$base.synth.err"
    wait "$HPID"
}

# record <tag> <sched> <mode> <load ok|fail|skip> <enabled_after yes|no|-> <stop how> <final state>
record() { printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$@" >>"$STATUS"; log "status: $*"; }

# ---- EEVDF baseline (always: also on kernels without sched_ext)
log "eevdf: scenarios (N=$N, ${DUR}s each, hogs=$HOG)"
scenarios eevdf
record eevdf eevdf none skip - - "$(st)"

if [ ! -d /sys/kernel/sched_ext ]; then
    log "no /sys/kernel/sched_ext: Aegis cannot load on this kernel"
    for c in aegis p04; do for m in $MODES; do
        record "$c-$m" "$c" "$m" fail - - absent
        echo "kernel has no /sys/kernel/sched_ext (CONFIG_SCHED_CLASS_EXT=$(kcfg CONFIG_SCHED_CLASS_EXT))" \
            >"$R/$c-$m.loader.log"
    done; done
    exit 0
fi

for c in aegis p04; do
    case $c in
        aegis) FLAGS="" ;;
        p04) FLAGS="--profile p04 --policy adaptive" ;;
    esac
    for m in $MODES; do
        tag=$c-$m
        [ "$(st)" = disabled ] || { log "state $(st) before $tag: skipping"; record "$tag" "$c" "$m" skip - - "$(st)"; continue; }
        log "$tag: start ($FLAGS)"
        # shellcheck disable=SC2086
        if start_aegis "$tag" "$m" $FLAGS; then
            if [ "$m" = partial ]; then scenarios "$tag" "$A" run --
            else scenarios "$tag"; fi
            alive=no; { [ "$(st)" = enabled ] && loader_alive; } && alive=yes
            stop_aegis "$tag"
            record "$tag" "$c" "$m" ok "$alive" "$STOP_HOW" "$(st)"
        else
            stop_aegis "$tag"
            record "$tag" "$c" "$m" fail - "$STOP_HOW" "$(st)"
            tail -5 "$R/$tag.loader.log" | sed "s/^/[$tag loader] /"
        fi
        if [ "$(st)" != disabled ]; then
            log "!! sched_ext state $(st) after $tag: stopping the matrix on this target"
            exit 1
        fi
    done
done
log "done; sched_ext state $(st)"

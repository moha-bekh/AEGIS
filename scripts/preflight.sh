#!/usr/bin/env bash
# Aegis Phase 00 — host qualification (read-only).
#
# Guarantees: never uses sudo, never writes to /proc or /sys, never loads BPF,
# never changes system configuration. Only reads state and runs `--version`.
#
# Usage: scripts/preflight.sh [--json FILE] [--quiet]
#   --json FILE   also write a machine-readable report (machine.json format)
#   --quiet       only print WARN/FAIL lines and the final verdict
# Exit code: 0 = no FAIL, 1 = at least one FAIL (blocker).

set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TP="$ROOT/third_party"
JSON_OUT=""
QUIET=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --json) JSON_OUT="${2:?--json needs a file}"; shift 2 ;;
    --quiet) QUIET=1; shift ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

NFAIL=0; NWARN=0
CHECKS_JSONL="$(mktemp)"; trap 'rm -f "$CHECKS_JSONL"' EXIT
HAVE_JQ=0; command -v jq >/dev/null && HAVE_JQ=1

# record STATUS ID MESSAGE  (STATUS: PASS | WARN | FAIL | INFO)
record() {
  local st="$1" id="$2" msg="$3"
  case "$st" in FAIL) NFAIL=$((NFAIL+1));; WARN) NWARN=$((NWARN+1));; esac
  if [[ $QUIET -eq 0 || $st == WARN || $st == FAIL ]]; then
    printf '%-4s  %-28s %s\n' "$st" "$id" "$msg"
  fi
  [[ $HAVE_JQ -eq 1 ]] && jq -cn --arg s "$st" --arg i "$id" --arg m "$msg" \
    '{status:$s,id:$i,message:$m}' >>"$CHECKS_JSONL"
}
section() { [[ $QUIET -eq 0 ]] && printf '\n== %s\n' "$1"; }
readf() { cat "$1" 2>/dev/null || echo "?"; }
ver() { "$@" 2>&1 | head -1; }

# ---------------------------------------------------------------- host
section "Host"
KREL="$(uname -r)"; ARCH="$(uname -m)"
record INFO kernel.release "$KREL ($(uname -v))"
record INFO arch "$ARCH"
[[ "$ARCH" == x86_64 || "$ARCH" == aarch64 ]] && record PASS arch.supported "$ARCH" \
  || record WARN arch.supported "$ARCH not tested by scx CI"
VIRT="$(systemd-detect-virt 2>/dev/null || true)"; VIRT="${VIRT:-unknown}"
if [[ "$VIRT" == none ]]; then record PASS host.physical "bare metal (systemd-detect-virt=none)"
else record WARN host.physical "virtualized ($VIRT): results must not be claimed as bare-metal"; fi
NUSERS="$(who | awk '{print $1}' | sort -u | wc -l)"
[[ "$NUSERS" -le 1 ]] && record PASS host.single_user "$(who | awk '{print $1}' | sort -u | tr '\n' ' ')" \
  || record WARN host.single_user "$NUSERS distinct users logged in — machine may not be dedicated"
record INFO host.board "$(readf /sys/class/dmi/id/board_vendor) $(readf /sys/class/dmi/id/board_name) BIOS $(readf /sys/class/dmi/id/bios_version)"
record INFO host.load "$(cut -d' ' -f1-3 /proc/loadavg)"

# ---------------------------------------------------------------- kernel config
section "Kernel configuration"
CFG=""
if [[ -r /proc/config.gz ]]; then CFG="$(zcat /proc/config.gz)"
elif [[ -r "/boot/config-$KREL" ]]; then CFG="$(cat "/boot/config-$KREL")"; fi
if [[ -z "$CFG" ]]; then
  record FAIL kconfig.available "no /proc/config.gz nor /boot/config-$KREL: cannot verify config"
else
  kval() { grep -E "^CONFIG_$1=" <<<"$CFG" | cut -d= -f2-; }
  for opt in SCHED_CLASS_EXT BPF BPF_SYSCALL BPF_JIT BPF_JIT_ALWAYS_ON BPF_JIT_DEFAULT_ON DEBUG_INFO_BTF; do
    v="$(kval $opt)"
    [[ "$v" == y ]] && record PASS "kconfig.$opt" "=y" || record FAIL "kconfig.$opt" "=${v:-unset} (required =y)"
  done
  for opt in EXT_GROUP_SCHED DEBUG_INFO_BTF_MODULES SCHEDSTATS SCHED_INFO BPF_EVENTS KPROBES FTRACE PERF_EVENTS TASK_DELAY_ACCT; do
    v="$(kval $opt)"
    [[ "$v" == y ]] && record PASS "kconfig.$opt" "=y (recommended)" || record WARN "kconfig.$opt" "=${v:-unset} (recommended for observability)"
  done
  record INFO kconfig.HZ "$(kval HZ)"
  pm="$(grep -oE '^CONFIG_PREEMPT(_VOLUNTARY|_NONE|_LAZY)?=y' <<<"$CFG" | tr '\n' ' ')"
  record INFO kconfig.preempt "$pm PREEMPT_DYNAMIC=$(kval PREEMPT_DYNAMIC)"
fi

# ---------------------------------------------------------------- sched_ext runtime
section "sched_ext runtime"
if [[ -r /sys/kernel/btf/vmlinux ]]; then
  record PASS btf.vmlinux "/sys/kernel/btf/vmlinux readable ($(stat -c %s /sys/kernel/btf/vmlinux) bytes)"
else record FAIL btf.vmlinux "/sys/kernel/btf/vmlinux missing: CO-RE impossible"; fi
SCX_STATE="absent"
if [[ -r /sys/kernel/sched_ext/state ]]; then
  SCX_STATE="$(cat /sys/kernel/sched_ext/state)"
  if [[ "$SCX_STATE" == disabled ]]; then
    record PASS scx.state "disabled (no BPF scheduler loaded — stock fair class active)"
  else
    record WARN scx.state "$SCX_STATE — a BPF scheduler is active: $(cat /sys/kernel/sched_ext/root/ops 2>/dev/null)"
  fi
  record INFO scx.switch_all "$(readf /sys/kernel/sched_ext/switch_all)"
  record INFO scx.enable_seq "$(readf /sys/kernel/sched_ext/enable_seq) (number of past scheduler loads since boot)"
  record INFO scx.nr_rejected "$(readf /sys/kernel/sched_ext/nr_rejected)"
else
  record FAIL scx.state "/sys/kernel/sched_ext missing: kernel lacks sched_ext"
fi
# user-space loaders only: the kernel keeps a "scx_enable_helper" kthread after the first load
LOADERS="$(ps -e -o pid=,ppid=,comm= | awk '$1 != 2 && $2 != 2 && $3 ~ /^(scx_|aegis-sched)/ {print $1" "$3}')"
KTHREADS="$(ps -e -o pid=,ppid=,comm= | awk '$2 == 2 && $3 ~ /^(scx_|sched_ext)/ {print $3}' | sort -u | tr '\n' ' ')"
[[ -n "$KTHREADS" ]] && record INFO scx.kthreads "kernel threads present (normal after a first load): $KTHREADS"
[[ -z "$LOADERS" ]] && record PASS scx.no_loader "no scx_* / aegis loader process running" \
  || record WARN scx.no_loader "running: $LOADERS"
if systemctl is-active --quiet scx_loader.service 2>/dev/null || systemctl is-active --quiet scx.service 2>/dev/null; then
  record WARN scx.service "an scx systemd service is active (would conflict with our loader)"
else record PASS scx.service "no scx systemd service active"; fi

# ---------------------------------------------------------------- security / permissions
section "Security & permissions"
SYSRQ="$(readf /proc/sys/kernel/sysrq)"
if [[ "$SYSRQ" == 1 ]] || { [[ "$SYSRQ" =~ ^[0-9]+$ ]] && (( SYSRQ & 256 )); }; then
  record PASS sysrq.S "kernel.sysrq=$SYSRQ allows keyboard SysRq-S (sched_ext emergency reset)"
else
  record WARN sysrq.S "kernel.sysrq=$SYSRQ: keyboard SysRq-S disabled (needs bit 256 / SYSRQ_ENABLE_RTNICE); root can still use /proc/sysrq-trigger"
fi
record INFO bpf.unprivileged_disabled "$(readf /proc/sys/kernel/unprivileged_bpf_disabled) (2 = unprivileged BPF off; loaders need root/CAP_BPF+CAP_SYS_ADMIN)"
record INFO perf.paranoid "$(readf /proc/sys/kernel/perf_event_paranoid) (>=2: no kernel profiling without privileges)"
LOCKDOWN="$(readf /sys/kernel/security/lockdown)"
if [[ "$LOCKDOWN" == *"[none]"* ]]; then record PASS lockdown "$LOCKDOWN"
else record WARN lockdown "$LOCKDOWN — lockdown may restrict BPF helpers"; fi
# Not probed: running even `sudo -n true` would contradict the guarantee above (reported by an
# agent, 2026-11-14). Privileged steps are listed in AGENTS.md / sudoers, not discovered here.
record INFO sudo "not probed (preflight never invokes sudo)"
record INFO lsm "$(readf /sys/kernel/security/lsm)"

# ---------------------------------------------------------------- CPU & power
section "CPU topology & power"
record INFO cpu.model "$(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- | sed 's/^ //')"
record INFO cpu.count "online=$(readf /sys/devices/system/cpu/online) nproc=$(nproc) smt=$(readf /sys/devices/system/cpu/smt/control)"
record INFO cpu.numa "$(ls -d /sys/devices/system/node/node* 2>/dev/null | wc -l) node(s)"
L3="$(for c in /sys/devices/system/cpu/cpu[0-9]*/cache/index3/shared_cpu_list; do cat "$c"; done 2>/dev/null | sort -u | tr '\n' ' ')"
record INFO cpu.l3_domains "$L3"
CF=/sys/devices/system/cpu/cpu0/cpufreq
record INFO power.cpufreq "driver=$(readf $CF/scaling_driver) governor=$(readf $CF/scaling_governor) epp=$(readf $CF/energy_performance_preference) boost=$(readf /sys/devices/system/cpu/cpufreq/boost)"
GOVS="$(cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor 2>/dev/null | sort -u | wc -l)"
[[ "$GOVS" -le 1 ]] && record PASS power.uniform_governor "same governor on all CPUs" \
  || record WARN power.uniform_governor "CPUs use different governors"
record INFO kernel.cmdline "$(cat /proc/cmdline)"
record INFO sched.autogroup "$(readf /proc/sys/kernel/sched_autogroup_enabled)"

# ---------------------------------------------------------------- toolchain
section "Toolchain"
tool() { # tool ID CMD REQUIRED(1/0) [version-cmd...]
  local id="$1" cmd="$2" req="$3"; shift 3
  if command -v "$cmd" >/dev/null; then record PASS "tool.$id" "$(command -v "$cmd") | $(ver "${@:-$cmd}")"
  elif [[ "$req" == 1 ]]; then record FAIL "tool.$id" "$cmd not found (required)"
  else record WARN "tool.$id" "$cmd not found (optional)"; fi
}
tool clang clang 1 clang --version
if command -v clang >/dev/null; then
  CV="$(clang -dumpversion | cut -d. -f1)"
  [[ "$CV" -ge 16 ]] && record PASS tool.clang_version "clang $CV >= 16" || record FAIL tool.clang_version "clang $CV < 16"
  if echo 'int x;' | clang -target bpf -c -x c - -o /dev/null 2>/dev/null; then record PASS tool.clang_bpf "clang can emit BPF objects"
  else record FAIL tool.clang_bpf "clang -target bpf failed"; fi
fi
tool llvm-strip llvm-strip 1 llvm-strip --version
tool gcc gcc 1 gcc --version
tool make make 1 make --version
tool git git 1 git --version
tool rustc rustc 1 rustc --version
tool cargo cargo 1 cargo --version
tool pkg-config pkg-config 1 pkg-config --version
if pkg-config --exists libbpf 2>/dev/null; then record PASS lib.libbpf "system libbpf $(pkg-config --modversion libbpf)"
else record WARN lib.libbpf "system libbpf dev files not found"; fi
for l in libelf zlib; do
  pkg-config --exists $l 2>/dev/null && record PASS "lib.$l" "$(pkg-config --modversion $l)" || record FAIL "lib.$l" "missing (needed by libbpf)"
done
if command -v bpftool >/dev/null; then record PASS tool.bpftool "system: $(ver bpftool version)"
elif [[ -x "$TP/linux/tools/sched_ext/build/sbin/bpftool" ]]; then
  record PASS tool.bpftool "local build: $("$TP/linux/tools/sched_ext/build/sbin/bpftool" version 2>&1 | head -1) (system package 'bpf' not installed)"
else record WARN tool.bpftool "not found: install Arch package 'bpf' or run scripts/fetch-third-party.sh"; fi
if [[ -d "/usr/lib/modules/$KREL/build" ]]; then record PASS kernel.headers "/usr/lib/modules/$KREL/build present"
else record WARN kernel.headers "no /usr/lib/modules/$KREL/build ('linux-headers' not installed); not needed for BPF CO-RE (vmlinux.h comes from BTF)"; fi
if chrt --help 2>&1 | grep -q -- '--ext'; then record PASS tool.chrt_ext "chrt supports --ext (SCHED_EXT enrollment)"
else record WARN tool.chrt_ext "chrt lacks --ext: use a custom sched_setattr helper"; fi
tool perf perf 0 perf --version
tool bpftrace bpftrace 0 bpftrace --version
tool stress-ng stress-ng 0 stress-ng --version
tool fio fio 0 fio --version
tool jq jq 0 jq --version
tool turbostat turbostat 0 turbostat --version
tool hyperfine hyperfine 0 hyperfine --version
tool schbench schbench 0 echo "present"
tool trace-cmd trace-cmd 0 trace-cmd --version
tool drgn drgn 0 drgn --version
tool shellcheck shellcheck 0 shellcheck --version

# ---------------------------------------------------------------- pinned sources
section "Pinned third-party sources"
if [[ -f "$TP/linux/Makefile" ]]; then
  SV="$(awk -F' = ' '/^VERSION/{v=$2}/^PATCHLEVEL/{p=$2}/^SUBLEVEL/{s=$2}END{print v"."p"."s}' "$TP/linux/Makefile")"
  if [[ "$KREL" == "$SV"* ]]; then record PASS src.kernel "third_party/linux = v$SV matches running $KREL"
  else record WARN src.kernel "third_party/linux = v$SV but running $KREL: samples may not match kernel API"; fi
  if [[ -x "$TP/linux/tools/sched_ext/build/bin/scx_simple" ]]; then record PASS src.scx_simple_built "tools/sched_ext samples built"
  else record WARN src.scx_simple_built "kernel samples not built (scripts/fetch-third-party.sh)"; fi
else record WARN src.kernel "third_party/linux missing (scripts/fetch-third-party.sh)"; fi
if [[ -d "$TP/scx/.git" ]]; then
  record PASS src.scx "third_party/scx @ $(git -C "$TP/scx" describe --tags --always 2>/dev/null) ($(git -C "$TP/scx" rev-parse --short HEAD))"
  for s in scx_rustland scx_lavd; do
    [[ -x "$TP/scx/target/release/$s" ]] && record PASS "src.$s" "built: $("$TP/scx/target/release/$s" --version 2>&1 | head -1)" \
      || record WARN "src.$s" "not built"
  done
else record WARN src.scx "third_party/scx missing (scripts/fetch-third-party.sh)"; fi

# ---------------------------------------------------------------- recovery paths
section "Recovery paths"
if systemctl is-active --quiet sshd.service 2>/dev/null || systemctl is-active --quiet sshd.socket 2>/dev/null \
   || pgrep -x sshd >/dev/null || pgrep -f 'sshd-session' >/dev/null; then
  record PASS recovery.sshd "OpenSSH sshd running (independent of tailscale)"
else record WARN recovery.sshd "OpenSSH sshd not running: no SSH path independent of tailscaled"; fi
if systemctl is-active --quiet tailscaled.service 2>/dev/null; then
  if command -v tailscale >/dev/null && tailscale debug prefs 2>/dev/null | grep -q '"RunSSH": true'; then
    record WARN recovery.tailscale_ssh "Tailscale SSH is served by tailscaled (userspace): with a switch-all BPF scheduler it is itself scheduled by it; keep a console/LAN path"
  else
    record INFO recovery.tailscale "tailscaled active"
  fi
fi
DEFIF="$(ip route show default 2>/dev/null | awk '{print $5; exit}')"
if [[ -n "$DEFIF" && -d "/sys/class/net/$DEFIF/wireless" ]]; then
  record WARN recovery.network "default route via Wi-Fi ($DEFIF): wpa_supplicant/NetworkManager are userspace tasks too; wired is preferable for tests"
else record INFO recovery.network "default route via ${DEFIF:-none}"; fi
[[ -n "${SSH_CONNECTION:-}" ]] && record INFO recovery.session "current session over SSH from ${SSH_CONNECTION%% *}"
if ls /sys/class/drm/*/status >/dev/null 2>&1 && grep -qx connected /sys/class/drm/*/status 2>/dev/null; then
  record PASS recovery.console "a display is connected (local console possible)"
else record INFO recovery.console "no connected display detected"; fi
record INFO recovery.watchdog "sched_ext watchdog aborts a scheduler that stalls a runnable task (max timeout 30s in 7.2)"

# ---------------------------------------------------------------- verdict
printf '\n== Verdict: %d FAIL, %d WARN\n' "$NFAIL" "$NWARN"

if [[ -n "$JSON_OUT" ]]; then
  if [[ $HAVE_JQ -eq 0 ]]; then echo "jq missing: cannot write $JSON_OUT" >&2
  else
    jq -s --arg kernel "$KREL" --arg arch "$ARCH" --arg ts "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
      --arg cpu "$(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- | sed 's/^ //')" \
      --arg mem_kb "$(awk '/MemTotal/{print $2}' /proc/meminfo)" --arg nproc "$(nproc)" \
      --arg cmdline "$(cat /proc/cmdline)" --arg scx_state "$SCX_STATE" \
      --argjson nfail "$NFAIL" --argjson nwarn "$NWARN" \
      '{schema:"aegis.machine/v1", timestamp_utc:$ts, kernel:$kernel, arch:$arch, cpu_model:$cpu,
        nproc:($nproc|tonumber), mem_total_kb:($mem_kb|tonumber), cmdline:$cmdline,
        sched_ext_state:$scx_state, n_fail:$nfail, n_warn:$nwarn, checks:.}' \
      "$CHECKS_JSONL" >"$JSON_OUT" && echo "wrote $JSON_OUT"
  fi
fi
[[ $NFAIL -eq 0 ]]

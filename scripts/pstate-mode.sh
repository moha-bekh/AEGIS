#!/bin/sh
# Aegis — switch the amd-pstate driver mode at run time (Phase 32 E3, frequency per class).
#
#   pstate-mode.sh status                  print mode, driver and governors (no root needed)
#   sudo pstate-mode.sh active|passive|guided
#
# Installed root-owned as /usr/local/sbin/aegis-pstate (sudoers 54-aegis-pstate): a sudoers rule
# on a user-writable file would let anyone who can edit it run anything as root.
# The mode is not persistent: a reboot goes back to the boot default (active). In passive and
# guided modes the cpufreq governor becomes schedutil, which scx_bpf_cpuperf_set() needs.
set -eu
S=/sys/devices/system/cpu/amd_pstate/status
P=/sys/devices/system/cpu/cpufreq/policy0
show() {
    echo "mode=$(cat "$S") driver=$(cat "$P/scaling_driver") governor=$(cat "$P/scaling_governor")"
    echo "available_governors=$(cat "$P/scaling_available_governors")"
}
case "${1:-}" in
    status) show; exit 0 ;;
    active|passive|guided) ;;
    *) echo "usage: $0 status|active|passive|guided" >&2; exit 2 ;;
esac
[ "$(id -u)" = 0 ] || { echo "root needed" >&2; exit 1; }
[ -w "$S" ] || { echo "$S not writable (not amd-pstate?)" >&2; exit 1; }
[ "$(cat "$S")" = "$1" ] || echo "$1" >"$S"
if [ "$1" != active ]; then
    # schedutil is the governor scx_bpf_cpuperf_set() drives; set it on every policy
    for g in /sys/devices/system/cpu/cpufreq/policy*/scaling_governor; do
        echo schedutil >"$g" 2>/dev/null || true
    done
fi
show

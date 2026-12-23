#!/bin/sh
# Aegis — sched_ext recovery: return the machine to the stock fair scheduler.
#
# Self-contained POSIX sh (no repo, no Rust, no jq needed) so it can be copied
# to e.g. /usr/local/sbin and run from a console or a second session.
#
# Usage:
#   recover.sh            show status only (default, changes nothing)
#   recover.sh --census   one-line per-thread census (SCHED_EXT / on sched_ext / violations)
#   recover.sh --apply    escalate until /sys/kernel/sched_ext/state == disabled:
#                           1. SIGINT  scheduler loader processes (graceful unregister)
#                           2. SIGKILL them (closing the struct_ops link unregisters)
#                           3. write 'S' to /proc/sysrq-trigger (kernel-side reset)
#
# Why this order: a sched_ext scheduler stays attached only while its
# struct_ops link is held (by the loader process). Ending the loader detaches
# it and the kernel moves every task back to the fair class. SysRq-S does the
# same from inside the kernel and works even if the loader is wedged.
# --apply needs root for loaders owned by root; it uses sudo if not root.
#
# Exit code: 0 if sched_ext ends disabled, 1 otherwise.

STATE_FILE=/sys/kernel/sched_ext/state
PATTERN='^(scx_|aegis-sched)'   # loader process names (ERE on comm)
WAIT_S=5

state() { cat "$STATE_FILE" 2>/dev/null || echo "unavailable"; }
ops()   { cat /sys/kernel/sched_ext/root/ops 2>/dev/null || echo "-"; }
# User-space loaders only. Kernel threads are excluded: after the first sched_ext load the
# kernel keeps a "scx_enable_helper" kthread (child of kthreadd, pid 2) until reboot.
loaders() {
  ps -e -o pid=,ppid=,comm= 2>/dev/null |
    awk -v pat="$PATTERN" '$1 != 2 && $2 != 2 && $3 ~ pat { print $1 }'
}

if [ "$(id -u)" -eq 0 ]; then SUDO=""; else SUDO="sudo"; fi

status() {
  echo "sched_ext state : $(state)"
  echo "active ops      : $(ops)"
  echo "switch_all      : $(cat /sys/kernel/sched_ext/switch_all 2>/dev/null || echo '?')"
  echo "enable_seq      : $(cat /sys/kernel/sched_ext/enable_seq 2>/dev/null || echo '?')"
  echo "kernel.sysrq    : $(cat /proc/sys/kernel/sysrq 2>/dev/null)"
  pids=$(loaders)
  if [ -n "$pids" ]; then
    echo "loader procs    :"; ps -o pid=,user=,etime=,args= -p "$(echo $pids | tr ' ' ',')" | sed 's/^/  /'
  else
    echo "loader procs    : none"
  fi
  census
}

# Per-thread census from /proc/<pid>/task/<tid>/sched (world-readable on 7.2):
#   policy      : 7 = SCHED_EXT
#   ext.enabled : 1 = thread currently scheduled by the BPF scheduler (task_on_scx)
# In partial mode every ext.enabled=1 thread must have policy 7 ("violations" otherwise).
census() {
  # gawk aborts (no END, no output) when a listed thread exits before its file is opened;
  # BEGINFILE + ERRNO skips such files (gate-a census returned empty twice under load).
  awk '
    BEGINFILE { if (ERRNO != "") nextfile }
    FNR==1 { if (seen) emit(); seen=1; pol=""; ext="" }
    /^policy /      { pol=$NF }
    /^ext\.enabled/ { ext=$NF }
    function emit() { t++; if (pol==7) p7++; if (ext==1) on++; if (ext==1 && pol!=7) bad++ }
    END { if (seen) emit(); printf "threads         : %d total, %d SCHED_EXT, %d on sched_ext, %d violations\n", t, p7, on, bad }
  ' /proc/[0-9]*/task/[0-9]*/sched 2>/dev/null
}

wait_disabled() {
  i=0
  while [ $i -lt $((WAIT_S * 10)) ]; do
    [ "$(state)" = disabled ] && return 0
    sleep 0.1; i=$((i+1))
  done
  return 1
}

log_tail() {
  echo "--- last sched_ext kernel messages:"
  { journalctl -k -n 200 --no-pager 2>/dev/null || $SUDO dmesg 2>/dev/null; } | grep -i 'sched_ext' | tail -n 10
}

case "${1:-}" in
  ""|--status) status; exit 0 ;;
  --census) census; exit 0 ;;
  --apply) ;;
  -h|--help) sed -n '2,22p' "$0"; exit 0 ;;
  *) echo "unknown argument: $1" >&2; exit 2 ;;
esac

echo "== before"; status
if [ "$(state)" = disabled ] && [ -z "$(loaders)" ]; then
  echo "== nothing to do: sched_ext already disabled"; exit 0
fi

pids=$(loaders)
if [ -n "$pids" ]; then
  echo "== step 1: SIGINT loaders: $pids"
  $SUDO kill -INT $pids 2>/dev/null
  if wait_disabled; then echo "== disabled after SIGINT"; else
    pids=$(loaders)
    if [ -n "$pids" ]; then
      echo "== step 2: SIGKILL loaders: $pids"
      $SUDO kill -KILL $pids 2>/dev/null
      wait_disabled && echo "== disabled after SIGKILL"
    fi
  fi
fi

if [ "$(state)" != disabled ] && [ "$(state)" != unavailable ]; then
  echo "== step 3: SysRq-S via /proc/sysrq-trigger (bypasses kernel.sysrq mask)"
  echo S | $SUDO tee /proc/sysrq-trigger >/dev/null
  wait_disabled && echo "== disabled after SysRq-S"
fi

echo "== after"; status
log_tail
[ "$(state)" = disabled ]

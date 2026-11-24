# Aegis — Phase 20 helpers shared by phase06.sh / phase09.sh (sourced, not executed).
#
# Scheduler names "scx-NAME" run third_party/scx/target/release/scx_NAME (sudoers 51-aegis-lavd,
# 53-aegis-scx: the binary and `pkill -INT -x scx_NAME`). Partial mode (--partial) is native in
# lavd, rusty and rustland only; the others run only with the campaign's --switch-all.
# --switch-all (host, operator at the keyboard, kernel.sysrq enabling SysRq-S): every task of the
# machine runs under the tested scheduler; Aegis gets `--switch-all --attended-host`; the
# workloads are not wrapped in `chrt -e 0` (everything is on sched_ext anyway).
SCXDIR="$ROOT/third_party/scx/target/release"
# Mechanism-only controls (docs/phase-42-kernel.md): the kernel's tools/sched_ext scx_null and
# scx_nullsel, built for the host by scripts/build-scx-ref.sh (sudoers 54-aegis-nullsel).
SCXREF="$ROOT/target/scx-ref-build/build/bin"
SCX_PARTIAL=" lavd rusty rustland null nullsel "
# "scx-NAME@MODE" (paper v1, R4) runs scx_NAME with the flags scx's own loader ships for that mode
# (sched-ext/scx-loader crates/scx_loader/src/config.rs, get_default_scx_flags_for_mode, read
# 2026-11-23). flash and the others define no mode.
scx_name() { local n=${1#scx-}; echo "${n%@*}"; }
scx_mode_flags() { # $1 scx-NAME@MODE -> flags (empty without @MODE)
  [[ "$1" == *@* ]] || return 0
  case "$(scx_name "$1")@${1##*@}" in
    lavd@gaming|lavd@lowlatency) echo "--performance --pinned-slice-us 500" ;;
    bpfland@gaming) echo "-m all" ;;
    bpfland@lowlatency) echo "-m performance -w" ;;
    *) echo "unknown mode: $1" >&2; return 1 ;;
  esac
}
scx_bin() { local n; n=$(scx_name "$1"); case "$n" in null|nullsel) echo "$SCXREF/scx_$n" ;; *) echo "$SCXDIR/scx_$n" ;; esac; }
SWITCH_ALL=${SWITCH_ALL:-0}
SWA=()

scx_mode_init() { # call after argument parsing
  if ((SWITCH_ALL)); then
    local v; v=$(cat /proc/sys/kernel/sysrq)
    (( v == 1 || (v & 0x100) )) || { echo "--switch-all: kernel.sysrq=$v does not enable SysRq-S (operator: sysctl kernel.sysrq=1)" >&2; exit 1; }
    SWA=(--switch-all --attended-host)
    export SWITCH_ALL
  fi
}
scx_check() { # $1 scx-NAME
  local n b; n=$(scx_name "$1"); b=$(scx_bin "$1")
  scx_mode_flags "$1" >/dev/null || exit 1
  [[ -x "$b" ]] || { echo "$1: missing $b (cargo build --release -p scx_$n in third_party/scx, or scripts/build-scx-ref.sh)" >&2; exit 1; }
  sudo -n -l "$b" >/dev/null 2>&1 || { echo "$1: sudo -n not allowed for $b (sudoers)" >&2; exit 1; }
  ((SWITCH_ALL)) || [[ "$SCX_PARTIAL" == *" $n "* ]] || { echo "$1: no partial mode; needs --switch-all" >&2; exit 1; }
}
scx_start() { # $1 scx-NAME $2 log $3 max seconds; sets SPID
  local args=() m
  case "$(scx_name "$1")" in
    null|nullsel) args=(-q); ((SWITCH_ALL)) || args+=(-p) ;; # queued wakeups, as Aegis (ADR 0020)
    *) ((SWITCH_ALL)) || args=(--partial) ;;
  esac
  m=$(scx_mode_flags "$1"); [[ -n "$m" ]] && read -ra margs <<<"$m" && args+=("${margs[@]}")
  timeout -s INT -k 5 "$3" sudo -n "$(scx_bin "$1")" "${args[@]}" >"$2" 2>&1 & SPID=$!
}
scx_stop() { sudo -n /usr/bin/pkill -INT -x "scx_$(scx_name "$1")" 2>/dev/null; }
# After stop: a normal unload prints "unregistered from user space"; anything else is recorded.
scx_exit_check() { # $1 sched $2 log $3 ejections file
  [[ "$1" == scx-* ]] || return 0
  grep -qi "unregistered from user space" "$2" || echo "$1 $(basename "$2"): $(grep -iE 'exit|error|stall' "$2" | tail -2 | tr '\n' ' ')" >>"$3"
}
scx_cleanup() { local n; for n in lavd rusty rustland bpfland cosmos flash p2dq layered null nullsel; do sudo -n /usr/bin/pkill -INT -x "scx_$n" 2>/dev/null; done; }

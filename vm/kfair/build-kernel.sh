#!/usr/bin/env bash
# Phase 28: build the in-kernel Aegis VM kernel (out of tree). Run through devlock:
#   DEVLOCK_AGENT=kport scripts/devlock.sh build -- vm/kfair/build-kernel.sh [--config-only]
# Source: git worktree KSRC (branch aegis-fair-7.3 on v7.3.5), objects in KOBJ. Never installs.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
KSRC="${KSRC:-~/dev/AEGIS-kernel}"
KOBJ="${KOBJ:-~/dev/AEGIS-kbuild-7.3}"
PAHOLE="${PAHOLE:-$(command -v pahole)}"   # system pahole (1.32 since 7.3; the hand-built one in AEGIS-tools is gone)
JOBS="${JOBS:-$(nproc)}"
mkdir -p "$KOBJ"
if [[ ! -f "$KOBJ/.config" || "${1:-}" == --reconfig || "${1:-}" == --config-only ]]; then
  make -s -C "$KSRC" O="$KOBJ" x86_64_defconfig
  "$KSRC/scripts/kconfig/merge_config.sh" -m -O "$KOBJ" "$KOBJ/.config" \
    "$KSRC/kernel/configs/kvm_guest.config" "$HERE/kfair.config" >/dev/null
  make -s -C "$KSRC" O="$KOBJ" PAHOLE="$PAHOLE" olddefconfig
  # every option of the fragment must have survived olddefconfig
  miss=0
  while IFS= read -r l; do
    case "$l" in
      CONFIG_*=*) grep -qx "$l" "$KOBJ/.config" || { echo "config: wanted $l, got: $(grep "^${l%%=*}=" "$KOBJ/.config" || echo unset)"; miss=1; } ;;
      "# CONFIG_"*" is not set") s=${l#\# }; s=${s%% *}; grep -q "^$s=" "$KOBJ/.config" && { echo "config: wanted $s unset"; miss=1; } ;;
    esac
  done <"$HERE/kfair.config"
  ((miss == 0)) || { echo "config fragment not applied" >&2; exit 1; }
fi
[[ "${1:-}" == --config-only ]] && exit 0
make -C "$KSRC" O="$KOBJ" PAHOLE="$PAHOLE" -j"$JOBS" bzImage 2>&1 | grep -E "warning|error|Kernel: arch" || true
test -f "$KOBJ/arch/x86/boot/bzImage"
ls -l "$KOBJ/arch/x86/boot/bzImage" "$KOBJ/vmlinux"

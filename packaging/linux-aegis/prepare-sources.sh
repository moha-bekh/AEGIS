#!/usr/bin/env bash
# Gather the local sources of linux-aegis next to the PKGBUILD (no download, no root):
# the v7.3.5 tree from the kernel worktree, the exported Aegis patches and the running kernel's config.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
KSRC="${KSRC:-~/dev/AEGIS-kernel}"
[[ -f "$HERE/linux-7.3.5.tar.zst" ]] || git -C "$KSRC" archive --format=tar --prefix=linux-7.3.5/ v7.3.5 | zstd -T0 -q -o "$HERE/linux-7.3.5.tar.zst"
cp "$ROOT"/vm/kfair/patches/aegis-fair-7.3/*.patch "$HERE/"
zcat /proc/config.gz >"$HERE/config"
grep -q '^CONFIG_SCHED_CLASS_EXT=y' "$HERE/config" || echo "warning: running kernel has no sched_ext" >&2
ls -l "$HERE"

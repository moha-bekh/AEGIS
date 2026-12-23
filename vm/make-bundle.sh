#!/usr/bin/env bash
# Battle-test bundle for other machines (docs/vm-matrix.md, "Battle-test bundle"):
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-portable.sh
#   vm/make-bundle.sh            -> vm/build/aegis-battle-<commit>.tar.gz (x86_64)
#   vm/make-bundle.sh aarch64    -> vm/build/aegis-battle-<commit>-aarch64.tar.gz (vm/arm64/build.sh first)
# Contents: static binaries (build/bin; x86_64 also a static stress-ng), guest-setup.sh, guest-run.sh, battle.sh, paper-r1.sh, and
# (x86_64) the published scx schedulers built from third_party/scx (build/scx, dynamic: glibc >= 2.39,
# libelf, zlib, zstd; rustland also libseccomp), used by paper-r1.sh when the distro has no scx package.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT/vm"
ARCH="${1:-x86_64}"; BIN=build/bin; SUF=""
[[ "$ARCH" == aarch64 ]] && { BIN=build/bin-aarch64; SUF=-aarch64; }
C=$(git -C "$ROOT" rev-parse --short HEAD)$SUF
D=$(mktemp -d); B="$D/aegis-battle-$C"
mkdir -p "$B/build/bin"
for b in aegis-sched wakeup-probe synth-load; do
  file "$BIN/$b" | grep -q 'statically linked\|static-pie' || { echo "$BIN/$b is not static" >&2; exit 1; }
  cp "$BIN/$b" "$B/build/bin/"
done
# Static stress-ng (x86_64, vm/build-stress-ng.sh): the hog tool, so a live USB needs no network.
[[ "$ARCH" == x86_64 && -x build/stress-ng/stress-ng ]] && cp build/stress-ng/stress-ng "$B/build/bin/" && cp build/stress-ng/VERSION "$B/build/bin/stress-ng.VERSION"
SCX="$ROOT/third_party/scx/target/release"
if [[ "$ARCH" == x86_64 && -x "$SCX/scx_lavd" ]]; then
  mkdir -p "$B/build/scx"
  for n in lavd bpfland flash rusty cosmos p2dq rustland; do [[ -x "$SCX/scx_$n" ]] && cp "$SCX/scx_$n" "$B/build/scx/"; done
  echo "scx $(git -C "$ROOT/third_party/scx" describe --tags 2>/dev/null || echo unknown), source github.com/sched-ext/scx (GPL-2.0)" >"$B/build/scx/VERSION"
fi
cp guest-setup.sh guest-run.sh bundle/battle.sh bundle/paper-r1.sh "$B/"
echo "$C" >"$B/COMMIT"
tar czf "build/aegis-battle-$C.tar.gz" -C "$D" "aegis-battle-$C"
rm -rf "$D"
ls -l "build/aegis-battle-$C.tar.gz"

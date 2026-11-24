#!/usr/bin/env bash
# Battle-test bundle for other machines (docs/vm-matrix.md, "Battle-test bundle"):
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-portable.sh
#   vm/make-bundle.sh            -> vm/build/aegis-battle-<commit>.tar.gz (x86_64)
#   vm/make-bundle.sh aarch64    -> vm/build/aegis-battle-<commit>-aarch64.tar.gz (vm/arm64/build.sh first)
# Contents: static binaries (build/bin), guest-setup.sh, guest-run.sh, battle.sh.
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
cp guest-setup.sh guest-run.sh bundle/battle.sh bundle/paper-r1.sh "$B/"
echo "$C" >"$B/COMMIT"
tar czf "build/aegis-battle-$C.tar.gz" -C "$D" "aegis-battle-$C"
rm -rf "$D"
ls -l "build/aegis-battle-$C.tar.gz"

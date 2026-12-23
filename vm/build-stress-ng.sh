#!/usr/bin/env bash
# Static stress-ng for the R1 bundle (vm/make-bundle.sh copies vm/build/stress-ng/stress-ng):
#   DEVLOCK_AGENT=<name> scripts/devlock.sh build -- vm/build-stress-ng.sh
# Same version as the campaigns (0.22.02), official tarball checked by sha256, optional libraries
# disabled (only libc, libm, libpthread, librt, libdl are linked, all available statically).
set -euo pipefail
VM="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
V=0.22.02; SHA=860004ce7484311b3296fc52796fbbc34dfb7f644a769bbd4e03935b7a1b0ccb
S="$VM/build/src-stress"; O="$VM/build/stress-ng"; mkdir -p "$S" "$O"
[[ -f "$S/sng-$V.tar.gz" ]] || curl -fsSL -o "$S/sng-$V.tar.gz" "https://github.com/ColinIanKing/stress-ng/archive/refs/tags/V$V.tar.gz"
echo "$SHA  $S/sng-$V.tar.gz" | sha256sum -c -
rm -rf "$S/stress-ng-$V"; tar xzf "$S/sng-$V.tar.gz" -C "$S"; cd "$S/stress-ng-$V"
OFF=$(sed -n 's/^\(LIB_[A-Z0-9_]*\) *:=.*/\1/p' Makefile.config | grep -vxE 'LIB_(MATH|PTHREAD|RT|DL|C|ORDER)' | sort -u | sed 's/$/=/')
# shellcheck disable=SC2086
make -j24 STATIC=1 $OFF >"$S/build.log" 2>&1 || { tail -5 "$S/build.log" >&2; exit 1; }
file stress-ng | grep -q 'statically linked' || { echo "stress-ng is not static" >&2; exit 1; }
cp stress-ng "$O/"; echo "stress-ng $V, github.com/ColinIanKing/stress-ng (GPL-2.0), static, optional libraries off" >"$O/VERSION"
"$O/stress-ng" --version

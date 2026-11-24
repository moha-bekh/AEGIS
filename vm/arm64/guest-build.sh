#!/bin/sh
# Native aarch64 build of the battle-test binaries, from a checkout of the repository, as root on
# an arm64 Fedora machine: a distroproof VM (vm/arm64/build.sh, TCG emulation, slow), or a native
# ARM VM such as Lima on Apple silicon (fast):
#
#   sudo sh vm/arm64/guest-build.sh
#
# The BPF object is compiled against this machine's kernel BTF (arm64 vmlinux.h), which an x86
# cross build cannot provide. Output:
#   out/bin/{aegis-sched,wakeup-probe,synth-load}   static glibc binaries
#   out/aegis-battle-aarch64/                       ready-to-run bundle (sudo sh ./battle.sh)
#   out/build.log
set -u
[ "$(id -u)" = 0 ] || { echo "guest-build.sh: run as root (sudo sh vm/arm64/guest-build.sh)" >&2; exit 1; }
mkdir -p out/bin
main() {
    set -e
    # libbpf, libelf (elfutils) and zlib are built from libbpf-sys's vendored sources (Fedora
    # ships no libelf.a), with gcc: elfutils passes gcc-only -Werror flags.
    dnf -y -q install rust cargo gcc clang llvm bpftool glibc-static libstdc++-static make file pkgconf-pkg-config autoconf automake libtool gettext-devel flex bison m4 gawk
    export RUSTFLAGS="-C target-feature=+crt-static"
    export CC="${CC:-gcc}"
    # arm64 asm/ptrace.h and asm/sigcontext.h use __u128, which the linux/types.h bundled with
    # libbpf (it shadows the system one) does not define. The cc crate passes CFLAGS to the make.
    # A forced-include typedef, not a -D macro: elfutils builds with -Werror=shadow, and a macro
    # naming __uint128_t shadows the builtin there.
    U=/tmp/aegis-u128.h
    printf '%s\n' '#ifndef AEGIS_U128_H' '#define AEGIS_U128_H' \
        'typedef unsigned __int128 __u128;' 'typedef __int128 __s128;' '#endif' >"$U"
    export CFLAGS="${CFLAGS:-} -include $U"
    T=aarch64-unknown-linux-gnu
    cargo build --release --target "$T" -p aegis-sched --features libbpf-rs/vendored
    cargo build --release --target "$T" -p aegis-workloads --bin wakeup-probe --bin synth-load
    for b in aegis-sched wakeup-probe synth-load; do
        install -m 0755 "target/$T/release/$b" out/bin/
        strip --strip-debug "out/bin/$b"
    done
    file out/bin/*
    B=out/aegis-battle-aarch64
    rm -rf "$B"; mkdir -p "$B/build/bin"
    cp out/bin/* "$B/build/bin/"
    cp vm/guest-setup.sh vm/guest-run.sh vm/bundle/battle.sh "$B/"
    git rev-parse --short HEAD >"$B/COMMIT" 2>/dev/null || true
}
( main ) >out/build.log 2>&1
rc=$?
tail -8 out/build.log
if [ $rc = 0 ]; then
    echo "== built. Run the battle test:  cd out/aegis-battle-aarch64 && sudo sh ./battle.sh"
else
    echo "== build failed (rc=$rc), see out/build.log" >&2
fi
exit $rc

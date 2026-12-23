#!/bin/sh
# Aegis VM matrix — guest setup (root, before the run). Best effort: tries to install
# stress-ng with the distro's package manager, bounded in time; on failure the run falls
# back to synth-load cpu-burn hogs (recorded as hog_tool in out/facts.env). Never fails.
set -u
command -v stress-ng >/dev/null 2>&1 && { echo "stress-ng already present"; exit 0; }
T="timeout 300"
command -v timeout >/dev/null 2>&1 || T=""
case "${DP_IMAGE:-}" in
    gentoo|nixos) echo "no binary stress-ng package path on $DP_IMAGE: synth-load hogs"; exit 0 ;;
esac
if command -v apt-get >/dev/null 2>&1; then
    $T sh -c 'DEBIAN_FRONTEND=noninteractive apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq stress-ng'
elif command -v dnf >/dev/null 2>&1; then
    $T dnf -y -q install stress-ng
elif command -v pacman >/dev/null 2>&1; then
    $T sh -c 'pacman-key --init >/dev/null 2>&1; pacman-key --populate archlinux >/dev/null 2>&1; pacman -Sy --noconfirm --needed stress-ng'
elif command -v apk >/dev/null 2>&1; then
    $T sh -c 'apk add -q stress-ng || { v=$(cut -d. -f1,2 /etc/alpine-release); echo "https://dl-cdn.alpinelinux.org/alpine/v$v/community" >>/etc/apk/repositories; apk update -q && apk add -q stress-ng; }'
fi
if command -v stress-ng >/dev/null 2>&1; then echo "stress-ng installed: $(stress-ng --version 2>&1 | head -1)"
else echo "stress-ng unavailable: synth-load hogs"; fi
exit 0

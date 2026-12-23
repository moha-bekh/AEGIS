#!/bin/sh
# Phase 18 guest setup (root, before the run): best effort, bounded in time, never fails.
# Installs make + a C compiler for the "make" scenario; without them the scenario is skipped.
set -u
command -v make >/dev/null 2>&1 && command -v cc >/dev/null 2>&1 && { echo "make and cc present"; exit 0; }
T="timeout 300"; command -v timeout >/dev/null 2>&1 || T=""
case "${DP_IMAGE:-}" in gentoo|nixos) echo "no package path on $DP_IMAGE"; exit 0 ;; esac
if command -v apt-get >/dev/null 2>&1; then
    $T sh -c 'DEBIAN_FRONTEND=noninteractive apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq gcc make'
elif command -v dnf >/dev/null 2>&1; then
    $T dnf -y -q install gcc make
elif command -v pacman >/dev/null 2>&1; then
    $T sh -c 'pacman-key --init >/dev/null 2>&1; pacman-key --populate archlinux >/dev/null 2>&1; pacman -Sy --noconfirm --needed gcc make'
fi
echo "make=$(command -v make || echo none) cc=$(command -v cc || echo none)"
exit 0

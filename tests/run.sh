#!/usr/bin/env bash
# Aegis test entry point: static checks, unit tests, unprivileged smoke tests.
# Never needs root, never loads BPF.
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"; cd "$ROOT"
PASS=0; FAIL=0
t() { local name="$1"; shift
  if out=$("$@" 2>&1); then echo "ok   $name"; PASS=$((PASS+1))
  else echo "FAIL $name"; echo "$out" | tail -15 | sed 's/^/     /'; FAIL=$((FAIL+1)); fi; }

for f in scripts/*.sh benchmarks/scripts/*.sh tests/*.sh; do t "bash -n $f" bash -n "$f"; done
t "no pgrep-based loader detection left (kthread scx_enable_helper would match)" bash -c "! grep -n \"pgrep.*scx_\" scripts/*.sh benchmarks/scripts/*.sh"
t "sh -n recover.sh (POSIX)" sh -n scripts/recover.sh
if command -v shellcheck >/dev/null; then
  t shellcheck shellcheck -S warning scripts/*.sh benchmarks/scripts/*.sh tests/*.sh
else echo "skip shellcheck (not installed)"; fi

# --- Phase 01: provenance of vendored sched_ext headers / upstream reference
if [[ -d third_party/linux/tools/sched_ext/include ]]; then
  t "vendored scx headers == linux v7.3.5" diff -r third_party/linux/tools/sched_ext/include/scx scheduler/bpf/include/scx
  t "vendored bpf-compat == linux v7.3.5" diff -r third_party/linux/tools/sched_ext/include/bpf-compat scheduler/bpf/include/bpf-compat
  t "scx_simple upstream copy unchanged" cmp third_party/linux/tools/sched_ext/scx_simple.bpf.c scheduler/bpf/scx_simple.bpf.c.upstream
else echo "skip header provenance (third_party missing)"; fi
t "PROVENANCE sha256 list matches files" bash -c 'cd scheduler/bpf/include && diff <(find . -type f ! -name PROVENANCE.md -exec sha256sum {} + | sort -k2) <(grep -E "^[0-9a-f]{64}  " PROVENANCE.md)'

t "cargo fmt --check" cargo fmt --check
t "cargo clippy -D warnings" cargo clippy --release --all-targets -q -- -D warnings
t "cargo test (workspace: unit + integration)" cargo test --release -q --workspace

TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
t "preflight exits 0 (no blocker)" scripts/preflight.sh --quiet --json "$TMP/machine.json"
t "preflight JSON schema" jq -e '.schema=="aegis.machine/v1" and (.checks|length)>40 and (.checks|all(.status|IN("PASS","WARN","FAIL","INFO")))' "$TMP/machine.json"
t "recover.sh status mode" scripts/recover.sh
t "recover.sh census" bash -c "scripts/recover.sh --census | grep -q ' 0 violations'"
t "gate-a dry-run prechecks" scripts/gate-a.sh --dry-run
t "gate-a refuses duration > 30s" bash -c "! scripts/gate-a.sh --dry-run --duration 31"
t "sched_ext still disabled" grep -qx disabled /sys/kernel/sched_ext/state
t "wakeup-probe JSON" bash -c "cargo build --release -q --workspace && ./target/release/wakeup-probe --duration 1s --warmup 100ms 2>/dev/null | jq -e '.latency.count>500 and .timer_slack_ns==1'"
t "wakeup-probe as SCHED_EXT (falls back to fair)" bash -c "chrt -e 0 ./target/release/wakeup-probe --duration 300ms --warmup 0ms 2>/dev/null | jq -e '.policy==\"SCHED_EXT\"'"
t "aegis-sched check (strict, nothing loaded)" ./target/release/aegis-sched check
t "aegis-sched dry-run sets SWITCH_PARTIAL" bash -c "./target/release/aegis-sched start --dry-run 2>/dev/null | jq -e '(.prepared.ops_flags % (.prepared.switch_partial_btf*2)) >= .prepared.switch_partial_btf and .prepared.switch_partial_btf > 0'"
if command -v strace >/dev/null; then
  t "aegis-sched dry-run makes zero bpf() syscalls" bash -c "strace -f -e trace=bpf -o $TMP/strace.txt ./target/release/aegis-sched start --dry-run >/dev/null 2>&1 && ! grep -q 'bpf(' $TMP/strace.txt"
fi
for at in off observe hill bandit ctx; do
  t "aegis-sched dry-run accepts --autotune $at (signals flag follows)" bash -c "./target/release/aegis-sched start --dry-run --autotune $at 2>/dev/null | jq -e '.config.autotune==\"$at\"'"
done
t "gate-a dry-run (aegis)" scripts/gate-a.sh --dry-run --scheduler aegis
t "gate-a dry-run (aegis, contention 48 hogs)" scripts/gate-a.sh --dry-run --scheduler aegis --ext-hogs 48
t "phase01 compare on phase-00 baseline" bash -c "benchmarks/scripts/phase01.sh compare benchmarks/results/20261113T083246Z-baseline-fair | grep -q '^20261113T083246Z-baseline-fair'"
t "baseline refuses when expected scheduler absent" bash -c "! benchmarks/scripts/baseline.sh --expect-ops aegis --duration 1 --reps 1 --loads 0 2>/dev/null"
t "refusal matrix (tests/refusals.sh)" tests/refusals.sh
t "wakeup-probe rejects bad args" bash -c "! ./target/release/wakeup-probe --period 0ms 2>/dev/null"

echo; echo "passed=$PASS failed=$FAIL"
[[ $FAIL -eq 0 ]]

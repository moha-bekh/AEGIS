# First real load procedure (Gate A → Phase 01 runtime validation)

> Prepared on 2026-11-13. **None of this has been executed.** Each step marked 🔐 requires
> `sudo` and your explicit approval. Stop at the first failing step and send me the evidence
> folder indicated. If in doubt at any time: `sudo scripts/recover.sh --apply`.

Reference commit: the one that contains this file (`git log -1`). Do not change the code between
steps; if you do, redo step 0.

## Step 0 — Preparation (unprivileged)

```sh
cd ~/dev/AEGIS
git status --short            # must be empty (otherwise commit or note the diff)
make build && make test       # expected: "passed=N failed=0"
scripts/preflight.sh          # expected: "0 FAIL"
target/release/aegis-sched check   # expected: no FAIL line
scripts/gate-a.sh --dry-run && scripts/gate-a.sh --dry-run --scheduler aegis
```

## Step 1 — Fallback access 🔐

Follow `docs/lan-ssh-procedure.md` §2 and §3 (temporary LAN OpenSSH). Criterion: from the Mac,
`ssh moha@192.168.1.36 'echo $SSH_CONNECTION'` prints a `192.168.1.x` IP, and
`scripts/preflight.sh` prints `PASS recovery.sshd`.

Optional, not persistent (lost on reboot) — keyboard SysRq-S:
```sh
sudo sysctl kernel.sysrq=272        # revert: sudo sysctl kernel.sysrq=16
```

## Step 2 — Session setup

- Terminal 1 (tmux `aegis`): the one where you run the tests.
- Terminal 2: **LAN SSH session** open on `test-host`, with the recovery command ready:
  `sudo ~/dev/AEGIS/scripts/recover.sh --apply`.
- Optional, terminal 3: `journalctl -kf | grep -i sched_ext` to follow the kernel live.

## Step 3 — Gate A-1: reference scheduler `scx_rustland --partial` 🔐 (≤ 30 s)

```sh
sudo scripts/gate-a.sh
```
Expected: `== Gate A: 0 failure(s)`. Evidence: `benchmarks/results/<UTC>-gate-a-rustland/`
(`result.json`, `loader.log`, `kernel.log`, `census.*`, `probe.json`, `threads-on-ext.txt`).

## Step 4 — Gate A-2: first load of Aegis 🔐 (≤ 30 s)

```sh
sudo scripts/gate-a.sh --scheduler aegis
```
What is checked automatically: activation (`state`, `ops=aegis`, `enable_seq`), partial mode
(`switch_all=0`, per-thread census, `init_task > enable`), probe run under sched_ext,
non-zero counters, **exact invariants**, clean exit `SCX_EXIT_UNREG`, return to `disabled`,
kernel logs without critical errors.
Evidence: `benchmarks/results/<UTC>-gate-a-aegis/`, including `run/stats.json` (counters, invariants,
kernel events, exit reason) and `loader.log`.

**If the BPF verifier rejects a program**: nothing is attached (the state stays `disabled`), the
script stops at "scheduler did not enable"; the verifier log is in `loader.log`
(`libbpf[...]` lines). Send me that file.

## Step 4b — Gate A-3: Aegis under contention 🔐 (≤ 30 s each)

Steps 3 and 4 succeeded on 2026-11-13 (see `docs/experiments.md`), but at idle all
wakeups went through direct insertion: the shared DSQ, preemption and
slice re-grant were not exercised.

```sh
sudo scripts/gate-a.sh --scheduler aegis --ext-hogs 48   # 2N: queueing, preemption, slice expiry
sudo scripts/gate-a.sh --scheduler aegis --ext-hogs 12   # N/2: tasks alone on their CPU → keep_prev
```
Expected: `0 failure(s)`, including `aegis.contention_queueing` (48), `aegis.keep_prev_regrants` (12)
`aegis.hogs_cpu_share` ≥ 0.8 and `aegis.run_ns_matches_rusage` (both).

> 2026-11-13: first pass "0 FAIL" but a **false success** — at 12 hogs, they received only
> 6.7 % of the expected CPU (`ENQ_LAST` bug, ADR 0007 revised). Throughput check added; to be redone.

## Step 5 — Stop path tests 🔐 (each ≤ 60 s, optional but recommended)

```sh
# 5a. stop via the CLI (SIGINT)
sudo target/release/aegis-sched start --duration 60 >/tmp/aegis-5a.log 2>&1 &
sleep 3; target/release/aegis-sched status | head -3
sudo target/release/aegis-sched stop          # expected: "stopped: sched_ext disabled"
scripts/recover.sh | head -2                  # expected: state disabled

# 5b. abrupt loader death (SIGKILL): the kernel must detach on its own
sudo target/release/aegis-sched start --duration 60 >/tmp/aegis-5b.log 2>&1 &
sleep 3; sudo kill -9 "$(cat /run/aegis-sched/pid)"; sleep 1
scripts/recover.sh | head -2                  # expected: state disabled
target/release/aegis-sched status | grep STALE   # expected: stats reported as stale

# 5c. kernel-side reset (SysRq-S)
sudo target/release/aegis-sched start --duration 60 >/tmp/aegis-5c.log 2>&1 &
sleep 3; echo S | sudo tee /proc/sysrq-trigger; sleep 1
scripts/recover.sh | head -2                  # expected: state disabled
grep 'exit kind' /tmp/aegis-5c.log            # expected: SCX_EXIT_SYSRQ
cp /tmp/aegis-5?.log benchmarks/results/
```

## Step 6 — EEVDF / Aegis comparison (ABA) 🔐 (~15 min per slice)

Same workloads, same affinity, same parameters; EEVDF measured before **and** after Aegis to
bound the drift. One run per slice:

```sh
sudo -v      # caches the credentials (the script then refreshes them)
benchmarks/scripts/phase01-aba.sh --slice-us 20000 --scenario all
benchmarks/scripts/phase01-aba.sh --slice-us 5000  --scenario all
benchmarks/scripts/phase01-aba.sh --slice-us 1000  --scenario all
# then the same with --scenario ccx0 (6 CPUs of one CCX, loads 0/3/6/12)
```
Each run produces three campaigns and `benchmarks/results/aba-<UTC>-<scenario>-slice<N>us.txt`
(verdict per load and per metric: `lower` / `higher` / `within-noise`, invariants, exit
reason). The script always stops Aegis at the end (trap + bounded `--duration` + recover.sh).

## Step 7 — Return to the initial configuration 🔐

`docs/lan-ssh-procedure.md` §4, then `sudo sysctl kernel.sysrq=16` if changed in step 1.

## What I will analyze next

Everything is under `benchmarks/results/` (`*-gate-a-*`, `*-phase01-*` folders, `aba-*.txt`, logs).
Just tell me which steps are done: I will read the evidence, check the
invariants and verdicts, and write the Phase 01 runtime validation report.

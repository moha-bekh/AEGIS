# Server roadmap (SERVER-00 to SERVER-07), refined after the audit

> 2026-11-19. Source: the user's brief "AEGIS — Server-Aware Scheduling Research"; audit and
> GO/NO-GO: `docs/server-00.md`; decision: ADR 0028 (accepted). Each phase follows the project
> method (`AGENTS.md`, `docs/test-strategy.md`): design note, test plan, results or "not
> tested", acceptance checklist; reproducer → quick → confirmation → full campaign.

Changes from the brief's order: the benchmarks (SERVER-02) carry the two measurements that
decide axis B, so they come before any policy and run in parallel with the observation mode
(SERVER-01). Axis D gets no new mechanism; its existing options are re-measured inside
SERVER-03.

## SERVER-01 — Workload model, observation only
- **Identity**: workload = cgroup v2 leaf (id from `scx_bpf_task_cgroup()`), optional
  grouping to an ancestor given by the loader (e.g. a systemd `*.service`/`*.scope`). Never
  process names alone.
- **Per-group state** (BPF hash keyed by cgroup id, created in `ops.cgroup_init`, removed in
  `ops.cgroup_exit`): weight, CPU time, runnable-wait time, wakeups in/out, last activity.
- **Trace**: per-interval export in `stats.json` (`groups[]`), plus a wakeup-edge sample at
  group level (from → to, count).
- **Hypothesis H-A** and refutation: per-group CPU time within 2% of `cpu.stat`; BPF cost
  < 100 ns per wakeup (`phase28-cost.sh`); 0 effect on scheduling (campaign within noise of
  `p10`).
- Safety: cgroup moved, deleted, recreated with a reused id; fork storms (Phase 18 tools).

## SERVER-02 — Service benchmarks and baselines
- **Scenarios** (extending `synth-load`, all with per-request stage timestamps as ground truth,
  closed loop and open loop at a fixed offered load, errors and application queue lengths):
  1. unix-socket and TCP-loopback request/response (R8 variants);
  2. API + N workers (fan-out), API + DB (one stateful, lock-holding stage);
  3. blocking chain client → API → worker → DB;
  4. two and three tenants with different `cpu.weight`, one batch tenant (build or hogs);
  5. each of the above at 0, N/2, N, 2N background hogs.
- **Measurements deciding axis B**: H-B0 (run-queue wait per stage, bpftrace
  sched_wakeup → sched_switch) and H-B1 (precision/recall of "blocked A, usual waker B
  runnable" against the stage timestamps).
- **Baselines**: EEVDF, EEVDF + cgroups (`systemd-run --user --scope -p CPUWeight= -p
  CPUQuota=`), Aegis `p10`; 3 rounds, rotated order; calibrate the noise band per metric first.

Run 2026-11-19: results in `docs/server-02.md`.

### Prepared (2026-11-19)
- `synth-load svc` (`workloads/src/svc.rs`, 6 unit tests): chain of up to 8 stages
  `NAME:THREADS:WORK_US[:lock]`, unix or TCP loopback, closed or open loop (Poisson, latency
  from the scheduled arrival, drops after `--timeout-ms`), per-stage ground truth in every
  message (tid, receipt, work end, downstream reply, lock wait), `--trace` raw records.
- `benchmarks/scripts/server02.sh`: scenarios V1–V5, M1–M2, configurations `eevdf`, `eevdf-cg`,
  `aegis`, `aegis-srv`, `aegis-x`; capacity calibrated at the start; tenants in transient user
  scopes with `CPUWeight=`; per-tenant CPU from `cpu.stat`; `--rqwait` adds a separate bpftrace
  round for H-B0. `--dry-run` checks arguments and tools.
- `benchmarks/scripts/server02-report.py`: tables per scenario, Δ against EEVDF and EEVDF +
  cgroups, H-B0 verdict per scenario.
- Before the first run: rebuild `target/release/synth-load` (not done while campaigns use it);
  the first `CPUWeight=` scope makes systemd enable the `cpu` controller in the user's
  `app.slice` (transient, user manager only).
- `scx-layered` configuration (sudoers `52-aegis-layered`, installed by the user on
  2026-11-19): one Open layer per tenant cgroup with the tenants' weights, restarted for each
  scenario; switch-all only (`--switch-all`, where Aegis also runs switch-all).
- Still to add: H-B1 analysis (waits-for inference against `--trace`), a fan-out scenario
  (API → N workers in parallel), real servers (nginx/redis/postgres) if available.

## SERVER-03 — Minimal server policy
- `p10` + `--cgroup-weight` + `--cgroup-max` as "Server minimal"; then the existing opt-ins
  alone on the SERVER-02 scenarios: `--no-sync-affine` (default since ADR 0029), `--llc-batch`, `--cache-spread`,
  `--sync-local`, `--wake-group`, class slices.
- Hypothesis H-D: some existing option wins on server scenarios. Refuted if within noise
  everywhere. No new algorithm in this phase.

## SERVER-04 — Critical-path scheduling (only if H-B0 and H-B1 hold)
- 2026-11-19: both hold on Aegis (`docs/server-02.md`): GO for the shadow mode; expected gain
  bounded by ~50 µs of run-queue wait per request under contention.
- Shadow mode: log the decision "boost B because A waits" with its expected effect; compare
  offline with the ground truth.
- Then a bounded boost: priority lent to the runnable holder, depth ≤ 2, budget ≤ one LAT
  slice, expiring at the holder's next block or after a fixed time, no re-lending inside a
  cycle (visited set), counted per group against starvation.
- Refuted if end-to-end p99 is not better beyond noise, or any other tenant's p99 is worse.

## SERVER-05 — Multi-tenant isolation
- Per-workload DSQs or per-group vtime with intra-group class ordering (latency tasks first
  inside the group's share); budgets via `--cgroup-max` semantics; `ops.cgroup_set_weight`
  and `ops.cgroup_set_bandwidth` instead of re-reading `tg`.
- Hypothesis H-C: latency tenant p99 better than EEVDF + cgroups at equal shares (±2 points).

## SERVER-06 — Profile integration
- `--server` = the fixed set of mechanisms that won in 03–05, each still available alone and
  documented; `--no-server` path identical to `p10` (Gate A, campaign A/A).
- 2026-11-20 status: SERVER-03 gives one member, `--wake-llc-mode 9` (not default: G6 game
  replay worse); SERVER-04 loan dropped (H-4b refuted); SERVER-05 `--cgroup-share` refuted,
  opt-in only. `--server` = `--wake-llc-mode 9` (`docs/server-06.md`, done).

## SERVER-07 — Final evaluation
- All configurations of the comparison strategy (`docs/server-00.md` §8), `scx_layered` if
  authorised, desktop campaigns (phase06 S1–S6, phase09 R1–R9) to prove no desktop regression.
- Report: gains, regressions, trade-offs, workloads better served by EEVDF.

## Gates (from the brief §13, applied to every phase)
Refutable hypothesis and metrics written before the run; cost measured; ≥ 2 references;
negative results kept; reproducible beyond the noise band; regression check on the other
workloads. A mechanism is not promoted because it improves Aegis Desktop alone.

## Prerequisites needing the user
- None left: the `scx_layered` sudoers entry was installed on 2026-11-19.

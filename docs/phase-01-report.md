# Runtime validation report — Phase 01

> 2026-11-13. Final version (`ccx0` series included). Machine `test-host` (Ryzen 9 3900X, 24 CPUs, kernel 7.2.11-arch1-1, HZ=1000).
> All raw evidence is under `benchmarks/results/`; the detailed chronological log
> is `docs/experiments.md`. Reference code: commit `29a6dab` and following.

## 1. Verdict

**Roadmap exit criterion met**: real tasks are scheduled by the Aegis
policy, the counters agree (including with a measurement independent of the BPF), and both stopping
and fallback work through every path tested.

**Gate B (roadmap §5)**: fallback ✅, first scheduling event ✅, **independent emergency
access ⚠️ partial** — the only remote access is still Tailscale SSH over Wi-Fi; SysRq-S
works through `/proc/sysrq-trigger` (root), not from the keyboard (`kernel.sysrq=16`); the LAN OpenSSH
procedure (`docs/lan-ssh-procedure.md`) has not been applied. User decision.

## 2. What was validated for real

| Item | Evidence | Result |
|---|---|---|
| BPF verifier | Gate A | 13 programs accepted, enable in ~110 ms |
| Strict partial mode | all Gate A runs | `switch_all=0`, only `SCHED_EXT` tasks on sched_ext (per-thread census + `init_task > enable`) |
| Scheduled task, at idle | `…095840Z-gate-a-aegis` | direct insertion path, invariants held |
| Under contention N/2 and 2N | `…134717Z-…-hogs12`, `…134747Z-…-hogs48` | hogs' CPU share 0.997 / 0.992; `run_ns` = stress-ng rusage at **1.000** |
| Invariants (12) | all runs | held, `acct_mismatch = 0` |
| Stop | `…143158Z-stop-paths` | CLI 113 ms, SIGKILL 131 ms, SysRq-S 115 ms (`SCX_EXIT_SYSRQ` decoded); end of `--duration`; `recover.sh` |
| EEVDF/Aegis ABA comparison | series with jitter (`aba-20261113T14*`) | see §4 |

## 3. Defects found and fixed during validation

None would have been found without a real run; each one left an automatic check behind.

| # | Defect | Signature | Fix | Check added |
|---|---|---|---|---|
| R1 | `SCX_OPS_ENQ_LAST` (audit fix D1) left a lone task **stuck on an idle CPU** | 12 hogs at 6.7 % of the CPU; probe at 20 ms | slice re-granted to `prev` in `dispatch` (`keep_prev`) | `aegis.hogs_cpu_share` (stress-ng rusage) |
| R2 | Re-granted slice not accounted | `run_ns` at 1.8 % | checkpoint `charge_used()` | `aegis.run_ns_matches_rusage` |
| R3 | `run_ns` derived from the slice delta: one-tick overrun per slice invisible | `run/oncpu` = 0.50 at 1 ms | `run_ns` and vtime from `se.sum_exec_runtime`; separate `slice_ns` | 5 % tolerance; `slice_ns_le_run_ns` |
| R4 | Probe period of 1 ms = tick: **phase locking** | p50 ≈ p99 within a run, random across runs | `wakeup-probe --jitter` (1 ms in campaigns) | noise bands ≈ 10 % |
| R5 | Tooling: rustland ops name, `stress.yaml` not written, stale `stats.json`, compiling during a campaign | script FAILs/aborts | scripts fixed, `devlock.sh` | tests + `AGENTS.md` rules |

Method lesson: "counter > 0" checks let R1 through; only **throughput** checks and
**agreement with an independent measurement** revealed it.

## 4. ABA results (`all` scenario, jittered probe, EEVDF measured before and after)

| load | EEVDF p50 / p99.9 | Aegis 1 ms | Aegis 5 ms | Aegis 20 ms | throughput |
|---|---|---|---|---|---|
| 0 (idle) | 119 / 130 µs | identical | identical | identical | — |
| 12 (N/2) | 6.2 / 14–18 µs | 16 / 21 µs | 17 / 21 µs | 5.7 / 13 µs | −7 % at 1 and 5 ms, 0 % at 20 ms |
| 24 (N) | 4.8 / 923 µs | 464 / 1,008 µs | 513 / 1,951 µs | 763 / 9,545 µs | equal |
| 48 (2N) | 5 / 2,580 µs | 496 / **1,015** µs | 526 / **1,980** µs | 791 / 9,966 µs | equal |

What this establishes about the policy inherited from `scx_simple`:
1. **Throughput identical to EEVDF** as soon as the CPUs are saturated.
2. **No wakeup preemption** → under saturation, a woken task waits for the next
   slice expiry, noticed at the tick (no hrtick in sched_ext; aligned ticks):
   **floor ≈ U[0, 1 ms]**. Below ~5 ms, shortening the slice no longer improves the median.
3. **Tail at 2N better than EEVDF** on 24 CPUs with 1–5 ms slices (p99.9 1.0–2.0 ms vs
   2.6 ms), at the cost of a median ~100× worse; **not** on 6 CPUs (`ccx0`).
4. **Effective slice ≈ requested + 1 tick** (`slice_ns/run_ns` ≈ S/(S+1 ms)).
5. Unexplained effect: −7 % throughput at N/2 with short slices (SMT/migrations hypothesis, to be
   instrumented in Phase 02).

`ccx0` scenario (6 CPUs of the same CCX, loads 0/3/6/12) — equal throughput under saturation; latency:

| load | EEVDF p50 / p99.9 | Aegis 1 ms | Aegis 5 ms | Aegis 20 ms |
|---|---|---|---|---|
| 6 (N) | 4.8 / 840 µs | 474 / 1,807 µs | 903 / 3,997 µs | 2,169 / 18,077 µs |
| 12 (2N) | 4.9 / 1,646 µs | 523 / 1,959 µs | 870 / 3,945 µs | 1,269 / 18,974 µs |

With fewer CPUs, there are fewer slice expiries per tick: latency follows the slice
sooner (≈ (slice + 1 tick) / (2 × nb CPU), floor ≈ ½ tick) and the tail at 2N exceeds that
of EEVDF even at 1 ms. The −9 % throughput at N/2 with a 1 ms slice reproduces.

## 5. Measurement limits

- A single machine, a single session; 3 repetitions per point; synthetic loads
  (timer probe + `stress-ng --cpu`) only.
- The probe measures timer → execution latency of **its own** thread, not an application.
- The idle regime measures exit from C-states (`cpuidle`), not the scheduler.
- The `run_ns` of runs prior to commit `24af09d` are underestimated (throughput and
  latencies not affected: measured outside BPF).

## 6. Next steps (inputs to Phase 04, not Phase 01 tasks)

- Wakeup preemption (`scx_bpf_kick_cpu(…, SCX_KICK_PREEMPT)`) to go below the tick.
- SMT / CCX-aware placement; migrations to be measured (Phase 02).
- Slices compensating for the one-tick overrun.

## 7. Acceptance checklist (roadmap Phase 01)

- [x] Start from `scx_simple` v7.2.11, diff kept; divergences documented (ADR 0007 revised).
- [x] Minimal working DSQ, configurable slice (50 µs–100 ms).
- [x] Life cycle verified (`init/exit_task`, `enable/disable` balanced after detach).
- [x] Partial switch, only enrolled tasks (`SCHED_EXT`).
- [x] Enable, scheduling of a real task, stop and restore demonstrated.
- [x] Agreeing counters, including with an independent measurement (rusage).
- [x] CLI start/stop/status/check/run; tests (37/37); reproducible ABA benchmarks.
- [~] Gate B: independent emergency access not set up (user decision).

# FAIR benchmark plan and hypotheses (FAIR-00 → FAIR-01)

> 2026-11-22. FAIR-01 is a measurement-only baseline: no scheduling code changes. The user asked
> to launch it ("lance la campagne pour le fair") after the lock-inversion and GPU fixes.

## Harness
`benchmarks/fair/fair01.py`: entities are bash busy loops, or `stress-ng --cpu-load 90` workers
for the adversarial case. Each entity has a nice value, a CPU set and a cgroup path (systemd
`--user` slices, one scope per task). The harness samples `/proc/PID/schedstat` every 100 ms for 10 s
after a 2 s warm-up, 3 rounds, with the config order rotated. `fair01-report.py` computes the
contract's quantities (`fairness-contract.md`).

## Baselines
| id | config | brief's letter |
|---|---|---|
| eevdf | no scheduler (native EEVDF; knobs: nice, cgroup weight and quota, as the scenario sets them) | A + B |
| aegis | Aegis default, partial | C |
| aegis-cg | Aegis `--cgroup-weight --cgroup-max` | D |
| aegis-x | Aegis `--cp-loan` (new, opt-in): its fairness cost | D |
| lavd | `scx_lavd --partial` (the sched_ext reference already authorised here) | E |
Switch-all is left for later: the kernel threads and the desktop would join the measured set.

## Scenarios (first matrix)
| id | what | tests |
|---|---|---|
| F1a / F1b | 4 equal hogs on 1 CPU / 48 on 24 CPUs | lag, window error, Jain |
| F2a–c | nice 0 vs 5, 0 vs 19, 0/5/19 on one CPU | weight ratios (T1) |
| F2d | 24 + 24 + 24 hogs at nice 0 / 5 / 19, unpinned | weights across CPUs |
| F3 | 48 hogs + 1 kHz wakeup probe | fairness vs latency (T6) |
| F4 | 24 hogs + 24 tasks running 90% of the time with frequent sleeps | adversarial monopoly of the LAT class |
| F5a | two slices, cpu.weight 100 vs 300 | group weights |
| F5b | slice P {12 hogs, 36 hogs} vs slice Q {12 hogs} | hierarchy, groups of unequal size |
| F5c | slice with cpu.max 400% vs a free slice | quota |
Not yet covered: affinity and cpuset mixes beyond one CPU, SMT siblings, task churn (fork
streams), long runs, and the application regression suite (it already exists: quick.sh, phase09).

## Hypotheses (written before the run)
- **H1 (weights):** Aegis's nice share error is within 3 points of EEVDF on one CPU (Phase 20b says so for
  whole-run shares). Refuted if > 5 points.
- **H2 (lag):** Aegis's max lag for equal hogs is larger than EEVDF's (20 ms BATCH slices vs 0.7 ms base slice),
  but below 40 ms. Refuted if > 40 ms: then a fair profile needs shorter BATCH slices.
- **H3 (adversarial):** in F4 the cpu-load-90 tasks get more than their fair 0.5 CPU under Aegis, because
  they look latency-like (frequent sleeps). Refuted if hogs keep ≥ 0.45 CPU each. If confirmed by more
  than 10 points, that is the first concrete case for FAIR-B (a bounded latency credit).
- **H4 (cgroups):** default Aegis ignores cpu.weight and quota (F5a ≈ 50/50, F5c 12 CPUs). `--cgroup-*` meets
  F5a and F5c but not F5b, because it is flat. Refuted if F5b holds with `--cgroup-weight`.
- **H5 (`--cp-loan`):** no measurable fairness change in F1–F5. No task there wakes latency tasks, except the
  probe in F3.

## GO / NO-GO for a `--fair` profile (FAIR-06 decides; FAIR-02 tests)
- **NO new profile (FAIR-A/E)** if Aegis meets T1–T5 within EEVDF's noise in F1–F5. The answer is then
  the default plus `--cgroup-*`, or native EEVDF for strict hierarchy.
- **GO for FAIR-B** if H3 is confirmed, a latency-class advantage beyond its share, and if a bounded credit
  is likely to fix it without losing the probe tail.
- **GO for FAIR-D** if only the hierarchy fails (H4 F5b) and a real tenant workload needs it. Otherwise,
  document EEVDF + cgroups.
- Any prototype needs the user's approval first (brief §7).

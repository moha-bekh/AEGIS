# Phase 16 — Application context (roles): report

> 2026-11-15. Host `test-host`, kernel 7.2.11, partial mode. No graphical session: roles come
> from a rules file, and the "media" workloads are synthetic (`synth-load
> media`). Only **level 1** of the test strategy (`docs/test-strategy.md`) was run; the full
> `phase16.sh` campaign was not launched.

## Design

- `--roles FILE` (`scheduler/userspace/src/roles.rs`): `audio|render|fg|bg` rules with
  `comm=PREFIX`, `cgroup=SUBSTRING` or `pid=N`; the first match wins. The
  loader walks `/proc` at each statistics interval, computes tid → role and publishes the
  differences in the BPF map `role_map` (hash by tid), then increments `role_gen`.
- BPF: the role is cached in task storage (`tw_state.role`, `role_gen`) and
  re-read only when `role_gen` changes (counter `ROLE_LOOKUP`). `task_cls` is forced:
  audio/render/fg → interactive class, bg → `cpu_bound` (never preempts, always preemptible).
- Campaign rules: `scheduler/roles/phase16-media.roles` (audio + render) and
  `scheduler/roles/phase16.roles` (additionally, `bg` for `cc1`, `as`, `ld`, `make`, `stress-ng`).
- `synth-load media` workload: 2 audio threads (period 5.333 ms, 1 ms of work, deadline = one
  period) and 1 render thread (60 Hz, 6 ms of work on average).

## Results

Gate A with `--roles=phase16` at 0 and 48 hogs: 0 failures.

Quick screening `quick.sh --media`, 2 paired rounds, candidate B = default + `--roles …` against A =
default. EEVDF reference: `20261115T133248Z-quick-ref`.

| metric | EEVDF | media only (`134030Z`) A → B | media + background (`133522Z`) A → B |
|---|---|---|---|
| Q7 frame p99 under 2N hogs (ms) | 38.6 | 49.3 → 42.8 (**−13%**) | 48.3 → 29.8 (**−38%**) |
| Q7 audio xruns | 58 | 1 → 0.5 (≈) | 1.5 → 0.5 (≈) |
| Q1 probe p99 under 2N hogs (µs) | 7.6 | 7.6 → 8.8 (worse, +16%) | 7.0 → 8.9 (worse, +27%) |
| Q1 probe p99.9 (µs) | 2,662 | 12.2 → 15.7 (worse, +28%) | 10.1 → 18.3 (worse, +83%) |
| Q3 compilation (s) | 11.6 | 11.1 → 11.2 (≈) | 11.2 → 10.6 (≈) |
| Q4 hackbench probe p99 (µs) | 2,813 | 2,294 → 1,705 (better) | 1,054 → 1,381 (to be confirmed) |
| Q2, Q5, Q6 | | ≈ | ≈ |

Findings:

1. **Render**: the current default does *worse* than EEVDF on frame interval under load
   (48 vs 39 ms), because the render thread (6 ms of compute per frame) is classified
   `cpu_bound`. The `render` role closes part of the gap. Additionally marking the background load
   `bg` gives the best result (30 ms, better than EEVDF).
2. **Audio**: already almost perfect with the default (1–2 xruns vs 58 under EEVDF): nothing to gain.
3. **Cost**: the probe degrades under 2N hogs. Probable cause: the full `/proc` walk
   by the loader (~10–15 ms per interval, up to 43–73 ms; `loop_timing` in
   `stats.json`). The loader runs in the fair class, which goes before sched_ext tasks in partial
   mode: each walk steals CPU from them. **Fixed** by the incremental walk (see
   below).
4. No throughput loss for the background (compilation ≈).

**Exit criterion** (fewer xruns / lower frame p99 than EEVDF and P10, without background throughput
loss): met for frame p99 with `phase16.roles` at level 1, to be confirmed at level 2
(the walk cost is fixed; frame p99 22 ms vs 39 under EEVDF and 49 under P10). Xruns: tie with P10.

## Incremental walk (`roles::Scanner`)

A thread's name is read when it first appears and a second time on the next pass (a
thread usually renames itself right after creation), then reused; everything is re-read every
10 passes (late renames, `exec`). Directory listings are re-read on every pass:
exits and new threads are seen immediately. Unit test
`scanner_matches_full_scan_and_sees_renames`.

Quick screening `20261115T143959Z-quick` (`phase16.roles`, with the incremental walk):

| metric | EEVDF | A (default) | B (+ roles) | verdict |
|---|---|---|---|---|
| Q7 frame p99 under 2N hogs (ms) | 38.6 | 48.9 | 21.9 | **−55%** (−56%, −55%) |
| Q7 audio xruns | 58 | 0.5 | 0.5 | ≈ |
| Q1 probe p99 / p99.9 (µs) | 7.6 / 2,662 | 7.0 / 10.2 | 7.0 / 10.0 | ≈ (the cost is gone) |
| Q3 compilation (s) | 11.6 | 11.2 | 10.7 | ≈ |
| Q4 hackbench probe p99 (µs) | 2,813 | 2,852 | 3,749 | worse (+50%, +21%), to be confirmed: this value varies from 1,054 to 3,046 µs for A across triages |
| Q2, Q5, Q6 | | | | ≈ |

## Limits

- No real graphical session (compositor, D-Bus): roles are static.
- `comm` is limited to 15 bytes; rules are prefixes.

## Acceptance checklist

- [x] Design, unit tests (`roles.rs`), Gate A.
- [x] Level 1 (2 rule variants).
- [x] Incremental `/proc` walk, then new triage.
- [ ] Level 2 / `phase16.sh` campaign.

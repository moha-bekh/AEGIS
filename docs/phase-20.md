# Phase 20 — Comparison with published sched_ext schedulers: report (passes 1 and 2)

> 2026-11-15. Host `test-host` (Ryzen 9 3900X, 24 threads, kernel 7.2.11, HZ 1000). **Switch-all
> mode on the real machine**, operator present, `kernel.sysrq=1` (SysRq-S usable),
> authorized by the user for this session. The whole machine runs under the tested scheduler;
> workloads are not wrapped in `chrt -e 0`.

## Configurations

| name | binary | options |
|---|---|---|
| EEVDF | kernel fair class | — |
| aegis | `target/release/aegis-sched` (default, ADR 0016) | `--switch-all --attended-host` |
| scx-lavd, -bpfland, -flash, -p2dq, -rusty, -rustland | `third_party/scx` (1.1.4, `e7b3a21`) | **default options** |
| scx-cosmos | same (1.1.7) | default options |

The scx schedulers run with their default settings (lavd: autopilot mode). Tuning specific
to each scheduler could change their results; that is not tested here.

Tooling: `benchmarks/scripts/lib/scx.sh` (names `scx-NAME`, `--switch-all`), guard
`vmguard::decide_attended_host` (refuses if `kernel.sysrq` does not allow SysRq-S). Preliminary trial
`20261115T154401Z-p20-smoke`: the 8 schedulers start, hold 12 hogs, unload.

## Results (3 rounds, rotated order, 0 ejections, 459 measurements)

S1–S6: `benchmarks/results/20261115T154619Z-phase06`; R1–R9: `20261115T163239Z-phase09`.
Medians; full tables in the `report.md` files.

### Wakeup latency under saturation

| metric | EEVDF | aegis | lavd | bpfland | cosmos | flash | p2dq | rusty | rustland |
|---|---|---|---|---|---|---|---|---|---|
| probe p50, N hogs (µs) | 4.79 | 4.96 | 709 | 462 | 482 | 488 | 922 | 683 | 507 |
| probe p99.9, 2N (µs) | 2,622 | **13.9** | 11,792 | 1,025 | 1,018 | 1,022 | 3,984 | 1,968 | 1,378 |
| interactive p50 + N (µs) | 6.29 | **5.58** | 707 | 395 | 407 | 344 | 1,500 | 808 | 467 |
| interactive p99 + N (µs) | 1,558 | **266** | 4,023 | 1,001 | 1,000 | 986 | 16,149 | 11,251 | 1,217 |
| compilation: probe p50 (µs) | 9.76 | 10.8 | 851 | 281 | 281 | 280 | 1,179 | 514 | 437 |
| desktop: interactive p99 (µs) | 4,076 | **155** | 3,983 | 1,029 | 1,600 | 992 | 12,856 | 5,938 | 2,555 |
| disk reads/s + N | 40,371 | **52,646** | 6,225 | 18,389 | 15,561 | 18,123 | 4,048 | 3,944 | 25,951 |

**Main finding**: as soon as all CPUs are busy, the 7 scx schedulers make a waking task
wait **0.3 to 1.5 ms at the median** (EEVDF: ~5 µs). Their p99 settles near
1 ms (bpfland, cosmos, flash), i.e. one clock period: without wakeup preemption
when no CPU is free, the task waits for the next tick. Aegis is the only one to keep
EEVDF's median **and** to divide its tail (p99.9 2N: 13.9 vs 2,622 µs). At N/2 hogs (free
CPUs), all are close (4.7–7.1 µs).

### Throughput and client/server

| metric | EEVDF | aegis | lavd | bpfland | cosmos | flash | p2dq | rusty | rustland |
|---|---|---|---|---|---|---|---|---|---|
| compilation -j48 (s) | 28.9 | 28.0 | 28.5 | 35.0 | 32.1 | 34.2 | 29.5 | 30.1 | 27.3 |
| hackbench (s) | 19.3 | 21.5 | 19.9 | 30.6 | 39.9 | 22.5 | 20.0 | 36.7 | 20.6 |
| hackbench: probe p99.9 (µs) | 7,482 | 12,463 | 16,448 | 1,257 | 3,171 | **66.6** | 18,674 | 2,519 | 18,113 |
| SQLite + 24 hogs (tx/s) | **612** | 506 | 150 | 291 | 288 | 296 | 106 | 120 | 324 |
| R8 req/s | **159,580** | 146,492 | 130,616 | 135,014 | 148,907 | 156,355 | 143,416 | 139,329 | 143,050 |
| R8 p99.9 (µs) | 291 | 285 | 356 | **207** | 324 | 263 | 313 | **21,096** | 2,197 |
| R9 req/s | **83,112** | 75,345 | 62,785 | 50,091 | 73,410 | 80,318 | 75,986 | 67,358 | 54,348 |
| desktop: encoding (s) | 16.7 | 10.9 | 12.7 | 10.2 | 9.47 | **9.24** | 20.0 | 12.7 | 11.4 |

- **flash** is the best scx in client/server throughput (R8 −2%, R9 −3% vs EEVDF, better
  than Aegis at −8%/−9%) and by far the best on the tail under hackbench (66.6 µs).
- Compilation: bpfland, cosmos, flash slower (+11 to +21%); Aegis, lavd, rustland ≈ EEVDF.
- **SQLite under 24 hogs**: in switch-all mode, Aegis loses to EEVDF (506 vs 612 tx/s, p99.9
  40 vs 17 ms), whereas in partial mode it won (840 vs 615, `20261115T151031Z`):
  in switch-all mode, the hogs too go through Aegis. To be analyzed.

### Sync wakeup: a known trap, quantified

**rusty** shows an R8 p99.9 of **21,096 µs**, the same value as Aegis before the sync guard
(ADR 0015). rusty does not go through `scx_bpf_select_cpu_dfl()` but through its own
`try_sync_wakeup()` (`scx_rusty/src/bpf/main.bpf.c:872`, called at l.953) which places the wakee on
the waker's CPU: same effect, the client waits behind a server that does not release the CPU.
The scx authors know this trap: **flash** always strips `SCX_WAKE_SYNC` before
`scx_bpf_select_cpu_dfl()` ("Don't trust user-space about waker releasing the CPU",
`scx_flash/src/bpf/main.bpf.c:430-436`), bpfland does it as an option (`no_wake_sync`, l.563).
**So this is not an unknown kernel bug.** Aegis's contributions: the measurement (21 ms of p99.9 on a
simple rpc workload), the precise cause in `scx_select_cpu_dfl` (`ext/idle.c:525-559`) and a
variant of the rule: keep the hint when the waker is a latency-class task rather than
always ignoring it (measured gain of this nuance vs "always ignore": **not measured**).

## Pass 2 (2026-11-15 evening)

### Switch-all mode: kernel threads (`--kthread-boost`)

In switch-all mode, Aegis lost on SQLite under 24 hogs (504 vs 606 tx/s, p50 1,990 vs
1,131 µs). Cause: per-CPU kernel threads (kworker, disk write helpers)
go through Aegis and wait behind a hog that holds a 20 ms slice. `--kthread-boost`:
such a thread that wakes up is inserted at the head of its CPU's local DSQ with
`SCX_ENQ_PREEMPT` (bpfland's `local_kthreads` rule, plus preemption). Counter `kthread_boost`.

Campaign `20261115T182107Z-phase06` + `20261115T183625Z-phase09` (switch-all mode, EEVDF / aegis /
aegis-kb, 3 rounds, 0 ejections):

| metric | EEVDF | aegis | aegis + kthread-boost |
|---|---|---|---|
| R6 SQLite tx/s | 606 | 504 | **706** |
| R6 p50 (µs) | 1,131 | 1,990 | 1,248 |
| R6 p99.9 (µs) | 17,874 | 42,995 | 21,197 |
| probe p99.9 2N (µs) | 2,647 | 14.2 | 11.5 |
| R1 compilation (s) | 28.9 | 28.1 | 27.4 |

Everything else (S1–S6, R1–R5, R7–R9) is within the noise band. Gate A (partial mode, 0 and 48
hogs): 0 failures. No effect in partial mode (kernel threads stay in the fair class there).

### Partial mode: tuned EEVDF, native scx, `--sync-strip`

Campaign `20261115T190432Z-phase06` + `20261115T194031Z-phase09`, 3 rounds. `eevdf-batch` /
`eevdf-nice`: EEVDF with the hogs (S1–S6, R6) and the compilation (R1, R7) in `SCHED_BATCH` or at
`nice 19`; the measured tasks stay normal.

| metric | EEVDF | EEVDF batch | EEVDF nice 19 | aegis | lavd | rustland |
|---|---|---|---|---|---|---|
| interactive p99 + N (µs) | 1,377 | 1,122 | **8.86** | 266 | 4,212 | 1,209 |
| probe p99.9 2N (µs) | 2,544 | 2,644 | 441 | **12.3** | 5,489 | 1,013 |
| disk reads/s + N | 39,390 | 40,286 | **53,179** | 52,978 | 4,162 | 26,978 |
| R1 probe p99.9 (µs) | 2,746 | 2,657 | 2,327 | **61.5** | 9,570 | 1,750 |
| R1 interactive p99 (µs) | 4,040 | 3,936 | **155** | 178 | 12,702 | 1,251 |
| R6 SQLite tx/s | 608 | 611 | 811 | **836** | 243 | 336 |
| R7 desktop: interactive p99 (µs) | 3,939 | 3,907 | 2,359 | **166** | 4,198 | 2,350 |
| R7 desktop: encoding (s) | 16.1 | 16.4 | 12.4 | 11.6 | 13.0 | **11.2** |
| R8 req/s | 159,422 | 159,478 | 159,478 | 146,733 | 125,815 | 142,837 |
| R9 req/s | 83,312 | 83,490 | 83,380 | 75,064 | 64,906 | 53,678 |

1. **`nice 19` on background work recovers a large part of Aegis's gain** on the simple
   cases: interactive p99 under hogs 8.9 µs (**better than Aegis**, 266 µs), disk and SQLite at
   Aegis's level, rpc throughput intact. It does **not** recover the extreme tail (probe p99.9: 441 µs
   to 2.3 ms vs 12–62 µs) nor the mixed desktop, where the heavy work is not fully marked
   (R7: encoding not marked, interactive p99 2.4 ms vs 166 µs). `SCHED_BATCH` alone changes
   almost nothing. Consequence for the argument: Aegis's contribution is to get this result
   **without manual marking** and to bound the tail; on a system where the user marks their
   background work, Aegis's gap shrinks to the tail.
2. **`--sync-strip`** (flash's rule) vs the current guard: R9 75,064 → 77,946 req/s (+4%),
   p99.9 346 → 307 µs; R8 ≈; the rest ≈. Gate A: 0 failures. Slight gain, below the 10% band,
   to be confirmed before any default change.
3. **rusty in partial mode is invalid**: in every round, it ejects itself from the first
   scenario (`scx_bpf_error` "cpu19 dom2 bucket1 load underflow", `main.bpf.c:386`, then
   "Expected nonzero load transfer"); its R1–R9 columns are actually EEVDF. A rusty bug in
   partial mode, to be reported to its authors (reproducible: `phase09.sh --scheds scx-rusty`).
4. lavd and rustland in partial mode confirm pass 1: wakeup medians of 0.5 to 0.7 ms
   under saturation.

## Limits

- One machine, one pass, default scx settings, switch-all mode only (the partial-mode pass
  for lavd/rusty/rustland remains to be done).
- The probe and the interactive workloads are synthetic; the interactivity heuristics of the
  scx schedulers (lavd, bpfland) target real games and desktops, which these workloads may not
  reproduce. R1–R9 are real applications, but latency there is still measured by the probe.
- EEVDF tuned by `nice`/`SCHED_BATCH` only; `base_slice_ns` (debugfs, system setting) not tested.

## Checklist

- [x] Switch-all mode tooling + SysRq guard; preliminary trial 8/8.
- [x] S1–S6 and R1–R9, 9 configurations, 3 rounds, 0 ejections, `disabled` state at the end.
- [x] Partial-mode pass (lavd, rustland; rusty ejects itself).
- [x] Tuned EEVDF references (`SCHED_BATCH`, `nice 19`); `--sync-strip` vs the current guard.
- [x] Switch-all mode SQLite analysis → `--kthread-boost`.
- [ ] Gate I: presentation to the user.

# Phase 38 — Closing the ping-pong gap in VM (`--sync-local`, opt-in)

In the VM matrix (Phases 34 and 35), Aegis is about 10% behind EEVDF on synchronous ping-pong
(`synth-pp`, two threads waking each other) when the guest is saturated. On the host the gap does
not exist: there is almost always an idle CPU, and the idle path already handles it.

## 1. Design

When the machine is saturated (no idle CPU in `select_cpu`), a synchronous wakeup (`SCX_WAKE_SYNC`
+ `SCX_WAKE_TTWU`) whose waker is known to block right after waking (learned sync score, ADR 0019:
`sync_n ≥ 4`, `sync_score ≥ 768`) is inserted directly into the waker's local DSQ, with the
wakee's slice. The wakee then runs on the waker's CPU, in its cache, as soon as the waker blocks.
Counter `sync_local`.

**Starvation bound** (`--sync-local-burst N`, default 4, range 1..64). The first VM trial, without
it, ended in `SCX_EXIT_ERROR_STALL` ("synth-pp-23 failed to run for 7.266s"): a ping-pong pair
chaining local inserts kept its CPU forever, and the tasks queued in the shared LAT/BATCH DSQs
never ran. Now, while tasks wait in that CPU's shared queues, at most N consecutive local inserts
are allowed. The next wakeup takes the normal path (counter `sync_local_yield`). The per-CPU
streak lives in `cpu_ctx` (still 64 bytes, `_Static_assert`).

## 2. VM results (Arch 7.2.11 guest, 4 and 8 vCPUs, saturated ping-pong)

`vm/results/20261118T190846Z-p12-sloc`, `20261118T191208Z-p12-sloc2`, `20261118T191824Z-p12-slocb`.
Round trips per second (thousands), and the probe p99 measured at the same time:

| configuration | 4 vCPUs | 8 vCPUs |
|---|---:|---:|
| Aegis (default) | 58.1k, p99 31 µs | 113.8k, p99 21 µs |
| `--sync-local --sync-local-burst 1` | 58.8k, 57 µs | 116.7k, 61 µs |
| `… burst 2` | 61.0k, 73 µs | 121.7k, 47 µs |
| `… burst 4` (default of the option) | 62.1k, 116 µs | 123.5k, 77 µs |
| `… burst 8` | 62.2k, 206 µs | 124.7k, 133 µs |
| EEVDF | 64.2k, 172 µs | 128.6k, 155 µs |

The option closes most of the gap: from −9.5% to −3.3% (4 vCPUs) and from −11.5% to −4.0%
(8 vCPUs) at burst 4. The burst bound is a direct trade-off: each extra local insert makes the
other waiting tasks wait one more ping-pong turn. The probe p99 grows almost linearly with the
burst, from 31 to 116 µs on 4 vCPUs. It stays below EEVDF up to burst 4.

## 3. Host results

Gate A: 0 failures at 0, 12 and 48 hogs (`20261118T192622Z-gate-a-aegis`, `…192703Z…-hogs12`,
`…192744Z…-hogs48`). Full campaign, 3 rounds, commit `109eddd`: `20261118T192824Z-phase06`
(S1 to S6) and `20261118T194353Z-phase09` (R1 to R9). `aegis-x` = default + `--sync-local`.

| measurement | EEVDF | Aegis | `--sync-local` |
|---|---:|---:|---:|
| S1 probe p99.9, 2N (µs) | 2,567 | 13.7 | 11.2 |
| S2 interactive p99 (µs) | 1,260 | 8.6 | 8.7 |
| S6 warm cache p99 (µs) | 1,195 | 10.2 | 8.9 |
| R1 interactive p99 (µs) | 3,907 | 42.2 | 42.2 |
| R3 xz (s) | 22.9 | 22.2 | 21.6 |
| R5 hackbench (s) | 19.4 | 18.5 | 18.3 |
| R7 interactive p99 (µs) | 3,878 | 38.8 | 39.8 |
| R8 requests/s | 159,073 | 156,050 | 156,262 |
| R9 requests/s | 83,420 | 80,397 | 80,345 |

Everything is within noise against the default. On the host, the option almost never fires: the
saturated path with a learned-blocking waker is rare, and R8/R9 keep their 2–4% gap. That gap is
therefore not the VM ping-pong effect; Phase 28 already traced it to the cost of the eBPF path.

## 4. Decision: stays opt-in

The host campaign shows no regression, but the gain exists only in a saturated VM, and it costs
a ×3.7 probe p99 there (31 → 116 µs on 4 vCPUs). Aegis' purpose is interactive latency: trading
it for 7% of ping-pong throughput in a saturated guest does not meet the promotion rule
("regresses nowhere"). `--sync-local` stays available for guests running message-passing
workloads, with `--sync-local-burst 1` or `2` as a gentler compromise.

The ADR 0026 numbers are confirmed by an independent campaign: S2 p99 8.6 µs (9.1 before),
R1 42.2 µs (43), R7 38.8 µs (40).

## 5. Note: BIOS change after this campaign

After this campaign (reboot at 2026-11-18 23:16), the host's BIOS overclocking was set back to
**Auto**: maximum boost 4.67 GHz instead of the 5.16 GHz reported before, frequency no longer
pinned near 4.2 GHz under all-core load. Every campaign measures EEVDF in the same run, so the
ratios stay valid, but absolute numbers from before and after this date must not be mixed. The
next full remeasurement serves as the new baseline.

## Acceptance checklist

- [x] design note, starvation bound after the first stall
- [x] Gate A 0/12/48: 0 failures
- [x] VM sweep (burst 1, 2, 4, 8) and host full campaign
- [x] decision: opt-in, reasons recorded

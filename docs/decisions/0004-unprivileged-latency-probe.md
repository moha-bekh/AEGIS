# ADR 0004 — Home-made, unprivileged wakeup latency probe

- Status: accepted

## Context
We need an "interactive latency" metric usable without root and independent of the scheduler.
`cyclictest`/`stress-ng --cyclic` require an RT policy (hence root, and outside sched_ext);
`perf sched`/bpftrace require root (`perf_event_paranoid=2`); `schbench` is not installed.

## Decision
`workloads/` → binary `wakeup-probe` (Rust, single dependency `libc`): periodic wakeup on an
absolute `CLOCK_MONOTONIC` deadline and measurement of `observed_wakeup − deadline`. It runs in the
inherited policy (`chrt -e 0` → SCHED_EXT). It lowers its **timer slack** to 1 ns
(`PR_SET_TIMERSLACK`), otherwise the default 50 µs slack of non-RT tasks dominates the measurement.

## Limits
End-to-end measurement (hrtimer expiry + IRQ + idle exit + runqueue wait): this is
not a pure "wakeup-to-running" measurement; that one will come from tracepoints/BPF in Phase 02
(with root). `schbench` will be added as a second instrument.

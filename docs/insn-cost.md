# Instructions per scheduling callback (2026-12-10)

A hardware-independent cost of the policy code: how many instructions each scheduler's BPF
callbacks execute, counted inside the programs. Wall-clock latency stays the measure of what a
scheduler does for tasks (instructions do not decide how long a ready task waits); this measures
what the scheduler costs as a program.

## Method
`benchmarks/scripts/insn-cost.sh`, report `benchmarks/scripts/insn-cost-report.py`. Ryzen 9 3900X,
kernel 7.3.7-arch1-1, governor powersave, partial mode (measured tasks SCHED_EXT through
`chrt -e 0`), 3 rounds × 10 s per pass, commit 3a3bc598, perf 7.3.8, bpftrace 0.27.1.
- The scheduler's programs are the new `fentry:bpf:<id>:<name>` targets after it starts.
- Pass A: bpftrace counts the runs of every program. Pass B: one `perf stat -a -b <all ids>
  -e instructions,cycles` (two hardware counters, no multiplexing) counts what runs inside the
  programs, their subprograms and the helpers/kfuncs they call. Pass C: the same, one program at a
  time, for the 8 most frequent; instructions per run = C's count / A's runs, scaled by each
  window's context switches. Every pass records the machine's context switches and wakeups
  (`perf stat -a`).
- Check: the per-program counts of pass C add up to pass B's total (257 M against 257 M in the
  smoke test).
- Pitfalls met and fixed in the smoke tests: 15 perf counters at once multiplexed the PMU and
  scaled the values wrongly; bpftrace and perf attached to the same programs in one window lost
  runs; a stopped scheduler's programs can stay loaded for seconds (the next run must wait).
- Scenarios: I8N = 8 interactive threads + N CPU hogs; SVC = synth-load client/server, 24 clients.
- Raw: `benchmarks/results/20261210T180811Z-insn-cost` (all five; its rustland rows are void,
  stale program ids) and `20261210T185408Z-insn-cost` (rustland rerun). Not in git.

## Results: scheduler BPF code per context switch and per wakeup (pass B, median of 3)

| scenario | scheduler | instructions / context switch | instructions / wakeup | cycles / context switch | IPC |
|---|---|---|---|---|---|
| SVC | scx_nullsel (select_cpu only: the floor) | 765 | 1,531 | 1,418 | 0.54 |
| SVC | **Aegis** | **4,928** | **9,893** | 8,218 | 0.60 |
| SVC | scx_rusty | 5,655 | 9,629 | 9,915 | 0.57 |
| SVC | scx_lavd | 10,449 | 19,651 | 18,983 | 0.55 |
| I8N | scx_nullsel | 616 | 1,186 | 1,713 | 0.36 |
| I8N | **Aegis** | **15,752** | **30,454** | 33,254 | 0.47 |
| I8N | scx_rusty | 7,315 | 13,780 | 19,702 | 0.37 |
| I8N | scx_lavd | 29,623 | 64,531 | 70,417 | 0.42 |

scx_rustland decides in user space; its BPF side alone (476 / 1,956 instructions per context switch)
is not comparable and is left out. scx_rusty also balances load from user space (not counted), and
has no tick callback. One rusty SVC round ended with rusty's own error ("Expected nonzero load
transfer"); its counts are kept.

## Aegis per callback (pass C, median of 3)

| callback | SVC: runs in 10 s | SVC: instructions/run | I8N: runs in 10 s | I8N: instructions/run |
|---|---|---|---|---|
| select_cpu | 1,630,205 | 1,812 | 7,640 | 985 |
| enqueue | 26,504 | 818 | 15,404 | 1,591 |
| dispatch | 1,667,122 | 2,139 | 21,449 | 3,878 |
| runnable | 1,646,732 | 1,178 | 7,683 | 1,145 |
| running | 1,657,193 | 1,367 | 20,050 | 1,334 |
| stopping | 1,657,193 | 1,977 | 20,050 | 1,766 |
| quiescent | 1,646,732 | 970 | 7,683 | 924 |
| tick | 31,377 | 1,076 | 215,971 | 1,175 |

## Reading
- **Aegis is not an expensive policy.** On the client/server load it runs about 4,900 instructions
  per context switch, level with scx_rusty (5,700) and half of scx_lavd (10,400). Each callback
  costs 0.8 to 2.1 thousand instructions; the kernel's own default CPU pick (scx_nullsel's
  select_cpu) costs 1.5 to 2.3 thousand.
- **Under CPU hogs the tick dominates**: 216,000 ticks in 10 s (1 kHz on 24 busy CPUs) at 1,175
  instructions each are 55% of Aegis's instructions in I8N. That is the price of the per-tick
  checks (preemption of hogs for waiting latency tasks); rusty has no tick callback.
- **Cross-check with the throughput cost.** In SVC Aegis's BPF code takes 26.6 G cycles in 10 s,
  2.7 G cycles/s, about 0.6 of the 24 CPUs at ~4 GHz: some 2.5–3% of the machine, the same order as
  the −3 to −4% client/server cost of §7. scx_lavd takes 4.4 G cycles/s.
- **Low IPC (0.4–0.6)**: the callbacks are short and touch per-task and per-CPU maps that are often
  out of cache; cycles, not instructions, are where the time goes.
- **What is hardware-independent**: instruction counts do not depend on clock speed, but they do
  depend on the code paths a load exercises (dispatch: 2,139 in SVC, 3,878 in I8N) and on the JIT
  (x86-64 here; arm64 would differ). Cycles and IPC are this machine's.
- **Not counted**: perf's own counter reads at entry and exit fall partly inside the window (a
  small constant per run, included in every figure, scx_nullsel's too); bpf_timer callbacks run
  outside their program; user-space work of rustland and rusty.

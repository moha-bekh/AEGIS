# Schema `aegis.taskwin/v1` (JSONL)

Produced by `aegis-sched observe`. One JSON line per record. Clock: `CLOCK_MONOTONIC`
in ns (`bpf_ktime_get_ns`), the same as `synth-load` (`aegis.synth/v1`) and `wakeup-probe`.

## Header line (first line)
```json
{"schema":"aegis.taskwin/v1","type":"header","window_ns":100000000,"hist":{"unit":"us","buckets":24,
 "bucket_rule":"0: <1us; i>=1: [2^(i-1), 2^i) us; 23: >= 2^22 us"},"mode":"pids|all",
 "watch_tgids":[1234],"kernel":"7.2.11-arch1-1","scheduler":"stock-fair (EEVDF)|sched_ext:aegis",
 "started_ns":123}
```

## Window record
```json
{"type":"win","reason":"window|exit",
 "pid":1235,"tgid":1234,"start_time_ns":987,"comm":"synth-int-0","policy":0,
 "win_start_ns":1,"win_end_ns":2,
 "cpu_ns":0,"rq_wait_ns":0,"blocked_s_ns":0,"blocked_d_ns":0,
 "wakeups":0,"switch_in":0,"preempt_vol":0,"preempt_invol":0,"migrations":0,
 "bursts":{"n":0,"sum_ns":0,"max_ns":0,"hist":[24 integers]},
 "wake_lat":{"n":0,"sum_ns":0,"max_ns":0,"hist":[...]},
 "rq_wait":{"n":0,"hist":[...]},
 "last_cpu":3}
```

## Definitions (`tp_btf` events)
| Field | Definition |
|---|---|
| `cpu_ns` | CPU time (`se.sum_exec_runtime`): runs completed within the window, plus, if the task is on CPU at close time, the part already accounted by the kernel (up to its last `update_curr`, ≤ 1 tick of imprecision) |
| burst | CPU consumed between two blockings: sum of runs up to a **voluntary** switch-out (or the task's exit, which closes the current burst); recorded in the window of the blocking |
| `preempt_vol` / `preempt_invol` | switch-out with `prev_state != TASK_RUNNING` and `preempt == false` / otherwise |
| `wake_lat` | `sched_wakeup(_new)` → next switch-in |
| `rq_wait` | any runnable wait: from a wakeup **or** a preemption, until switch-in |
| `blocked_s_ns` / `blocked_d_ns` | voluntary switch-out → wakeup, according to the state at blocking (`TASK_UNINTERRUPTIBLE` → D, otherwise S); charged to the window of the wakeup |
| `migrations` | switch-in on a different CPU from the previous switch-in |
| `reason` | `window` (window elapsed, emitted at the next event), `exit` (`sched_process_exit`). A window in progress when the observer stops is lost (known limitation) |

## End line
```json
{"type":"end","records":N,"lost":0,"ringbuf_bytes":4194304,"duration_ns":D}
```
`lost` > 0 must be reported, never hidden.

## Windowing rules
- A window closes at the **task's first event** after `window_ns`; the triggering
  event is charged to the **new** window. Use the real duration `win_end_ns − win_start_ns`.
- A purely CPU-bound task that never switches has no event: its window can be much
  longer than `window_ns` (up to its exit). Per-window ratios must be computed over
  the real duration.

## v2 (2026-11-13, Phase 03) — classifier
The header announces `"schema":"aegis.taskwin/v2"`. Each window adds the classifier's
decision trace (normative specification: ADR 0009):
`class` (`unknown|interactive|cpu_bound|sleepy_or_io_like|mixed`), `rule`
(`none|IO_D|CPU|INTERACTIVE|SLEEPY|DEFAULT|STAY`), `confidence` (‰), `class_changes` (cumulative),
`pending`, `e_cpu` (‰), `e_wake` (/s), `e_lburst` (≈ 1000·log2 µs), `e_blk` (‰), `e_dfrac` (‰),
`obs_ns`, `open_burst_ns`. The v1 fields are unchanged.

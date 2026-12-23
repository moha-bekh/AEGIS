# KYBER-02 — Four Kyber sessions on a saturated host

> Status: closed for the default (2026-12-04). No rule found that fixes this case without breaking
> services. `--lat-cpu-cap 100 --lat-cap-gate-pm 0` is the documented option for a streaming host. Data in
> `kyber-devutils-research/campaign/09-aegis/logs/` (K4, FX1, D7-20261204T043713Z).

## The case
Four Kyber sessions run at 1080p60, with 32 CPU hogs on the 16 host-side CPUs.

| scheduler | p99 (ms) | displayed frames/s | stalls per session |
|---|---|---|---|
| EEVDF | 215–250 | 31–32 | 103–153 |
| Aegis | 397–429 | 24.6 | 382–391 |
| scx_rustland | 144 | 42.6 | 14 |

- The fix of ADR 0038 does not change this case (FX1: 412 ms).
- Aegis gives Kyber's host side as much CPU as scx_rustland: `kyavserver` gets 6.2 against 6.0, and
  4.4 under EEVDF. It still displays the fewest frames.
- On an idle host the case is already encoder-bound under every scheduler (frames wait ~60 ms
  before encoding), so the saturated host only adds to an existing queue.

## What the per-thread capture shows (D7: Phase 02 observer, 30 s, same cell under each scheduler)

| thread (4 processes) | Aegis CPU | rustland CPU | EEVDF CPU | Aegis waits > 8 ms | rustland waits > 8 ms |
|---|---|---|---|---|---|
| `lavfi:graph` ×64 (pixel conversion, `interactive`) | 3.58 | 2.72 | 2.27 | 8 | 1 247 |
| `pulse` ×24 (x264 workers, mostly `mixed` or sleepy) | 1.90 | 2.63 | 1.80 | 5 393 | 837 |

- Aegis's counters for the same run: 258k of 270k LAT enqueues found no victim
  (`lat_novictim`). The LAT queue is congested by Kyber's own interactive threads.
- **Interpretation.** Each session has 16 `lavfi:graph` threads that convert every captured frame.
  Each thread is short and light, so it is `interactive`, and together they take 3.6 CPUs at LAT
  priority. They convert frames that the encoder then cannot keep up with. The x264 workers,
  which are the bottleneck, are `mixed`; they wait behind LAT and behind the hogs' 10 ms slices.
  x264's frame threads wait on each other, so each long wait stalls a frame.
- scx_rustland splits the same CPU the other way: less to the converter, more to the encoder.

## The gap in Aegis
Aegis grants latency priority per thread. A process that spreads its work over many light threads
gets as much LAT time as it wants, in total, including at the expense of its own heavier threads.
`--lat-cpu-cap` (ADR 0036) caps one thread's share, not a process's.

## What was screened (L3 V0 16 G1, 4 sessions, 2 rounds × 60 s, interleaved)

**V2** (`V2-20261204T065700Z`), existing knobs:

| variant | p99 (ms) | displayed frames/s | stalls | hogs (bogo/s) |
|---|---|---|---|---|
| EEVDF | 242 | 32.4 | 96 | 25 804 |
| Aegis (default, with ADR 0038) | 395 | 25.1 | 328 | 12 355 |
| `--codel` | 391 | 25.0 | 325 | 12 310 |
| `--no-wake-llc` | 327 | 24.8 | 345 | 12 182 |
| `--victim-any` | 359 | 24.8 | 349 | 12 259 |
| `--las` | 432 | 25.0 | 320 | 12 049 |
| `--slice-us 5000` | 374 | 24.1 | 357 | 12 589 |
| `--lat-cpu-cap 50 --lat-cap-gate-pm 0` | **172** | **41.8** | **122** | 26 169 |

**V3** (`V3-20261204T071848Z`), the cap's threshold and its gate:

| variant | p99 (ms) | displayed frames/s | stalls |
|---|---|---|---|
| cap 50, always on | 172 | 42.1 | 120 |
| cap 100, always on | 176 | 41.8 | 122 |
| cap 50, gate 250‰ | 400 | 35.5 | 211 |
| cap 50, gate 150‰ | 388 | 37.3 | 209 |
| cap 50, gate 80‰ | 261 | 41.6 | 164 |

The gate was on for 100–136 of the session's windows. The windows where it is off are enough to
fill the encoder's queue again.

**Quick screen** `20261204T073738Z-quick`:
- `--lat-cpu-cap 100 --lat-cap-gate-pm 0` costs the service chain Q9 80% of its requests/s
  (27.9k → 5.5k) and Q10 p99 ×4.
- With gate 80‰, Q9 loses 61%.
- With the default gate (250‰), it is neutral everywhere (Q3 build probe p99.9 −22%). On Kyber the
  same gate only gives part of the gain.

**V4** (`V4-20261204T075438Z`), a per-process rule written for this case and then removed
(`--proc-starve-us`):
- **Rule.** A mixed task that waited more than 4, 8 or 16 ms marked its process for 200 ms; the
  process's latency-class threads above 5% CPU then queued as mixed.
- **Result.** It made the case worse: p99 709–727 ms, with the acquire → encode queue at 250 ms.
  At a 10% threshold it had no effect (414 ms).

## What the pipeline shows
Medians from Kyber's own per-frame metrics (stage times in ms):

| variant | captured frames/s | displayed frames/s | acquire → encode | encode |
|---|---|---|---|---|
| EEVDF | 58.0 | 30.4 | 95 | 31 |
| Aegis | 59.3 | 25.0 | 94 | 26 |
| cap 100, always on | 55.7 | 41.8 | 49 | 20 |

- **Under Aegis.** The host captures 59 frames/s per session and displays 25. More than half the
  frames are dropped before they are sent, because the encoder cannot keep up. The converter's
  CPU (3.6 CPUs for 4 × 59 frames/s, D7) indicates that the frames are converted before they are
  dropped; this is inferred from CPU time, not traced frame by frame.
- **With the cap.** Taking the priority away from the light threads slows the capture a little
  (56 frames/s) and gives the encoder the CPU: 42 frames/s are displayed.
- **The trade-off.** Kyber does work for frames it later drops (no backpressure from the encoder to
  the capture). Aegis's per-thread latency priority amplifies that waste. The rule that removes it
  (cap every latency thread above 10%, always) is what breaks a service whose latency threads are
  themselves the bottleneck.

## Conclusion
- **Default.** Unchanged. No signal tried here separates "light threads feeding a saturated
  encoder" from "busy service threads".
- **Option.** For a host dedicated to streaming, `--lat-cpu-cap 100 --lat-cap-gate-pm 0` fixes the
  case: p99 176 ms (EEVDF 242), 42 frames/s (EEVDF 32), and the hogs get EEVDF's throughput back.
  Do not use it on a host that also serves requests.
- **Kyber side.** Dropping a frame before its conversion when the encoder queue is full would remove
  the waste under every scheduler: EEVDF also displays only 30 of 58 frames. This is a note for
  Kyber, to be sent only on the user's decision.

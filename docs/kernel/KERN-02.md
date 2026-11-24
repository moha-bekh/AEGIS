# KERN-02 — Variant A: Aegis as its own scheduling class (plan step 9), design note

> 2026-11-23. Plan step 9 ("A: Aegis as a full fair-class replacement, Project C-style, in a VM").
> User: "ok go tous faire". Status: **design only**, no code yet. Nothing on the host.

## Where step 8 left it
KERN-01 put the Aegis policy inside the fair class as 14 `SCHED_FEAT`s (patches 0001–0005). In the
VM it keeps the latency gains of the sched_ext version, handles short-lived tasks better
(p99 ÷19 against ÷2.8), and costs 0.6–1.4% of client/server throughput against 4% for sched_ext.
Hackbench is at +3%. So variant B already reaches step 9's stated goal ("minimal overhead without
sched_ext"). Step 9 is only worth its cost if it answers a question B cannot.

## The options
| option | what it is | size | what it would tell us |
|---|---|---|---|
| A1 Project C-style | replace `core.c`'s run queues and `fair.c` with Aegis's own design (BMQ/PDS replace the whole core) | 10k+ lines, weeks; a rebase per kernel release | whether Aegis's per-class queues beat EEVDF's tree at the core level |
| A2 native class | a new `sched_class` between `rt` and `fair` for `SCHED_NORMAL` tasks, written like Aegis's sched_ext design: a per-CPU latency FIFO, per-LLC shared queues for the rest, Aegis's victim choice and slices; `fair` keeps `SCHED_BATCH`/`IDLE` and cgroup groups | 2–4k lines, several days to a first VM run | the cost of Aegis's queue design without BPF or sched_ext glue: if A2 ≈ sched_ext, the 4% are the design; if A2 ≈ B, they were the sched_ext path |
| A3 pick replacement | inside `fair.c`, `AEGIS_PICK`: latency-class entities kept in the tree for `avg_vruntime` but picked from a FIFO list first, with a starvation bound; EEVDF picks the rest | ~300 lines, a day | whether ordering latency tasks FIFO (sched_ext Aegis) instead of by deadline (B) changes the tails; B's `AEGIS_HEAD` already approximates it |

Phase 28 and Phase 42 already showed that most of the sched_ext throughput gap is the
sched_ext wakeup path, not the Aegis policy, so A2's main question is largely answered.

## Proposal
1. **A3 first** (a day, VM): the only open policy question B leaves is FIFO versus deadline
   ordering of latency tasks. Same harness (`vm/kfair`, mode `b8`), configurations `kaegis` and
   `kaegis+pick`.
2. **A2 only if A3 shows a gain B cannot reach**, with a go/no-go after the first VM campaign:
   go if it beats B on at least one of W1 p99.9 / W9 p99 / hackbench without losing on rpc.
3. **A1 is not planned**: a core rewrite per kernel release is a maintenance burden with no
   measured gain to justify it.

Step 10 (`linux-aegis`, `packaging/linux-aegis`) does not wait for step 9: it ships variant B.

## Acceptance checklist
- [x] design note (this file)
- [ ] A3 patch behind `AEGIS_PICK` (off by default), VM b8 campaign
- [ ] go/no-go for A2 from that campaign

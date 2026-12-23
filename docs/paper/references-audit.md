# Paper v1 — reference audit

> 2026-12-23. Every source below was opened on 2026-12-23, independently of the ✓ marks in
> `related-work.md`. Scope: the 23 entries of `draft-v1.md` § References, the works §9 names without
> an entry, and label consistency. The French draft (`draft-v1-fr.md` §9) repeats the same passages,
> so every correction applies to both files. Neither the paper nor `related-work.md` was modified.
>
> Access limits. ACM DL returned 403 and dblp returned an anti-bot page, so ACM notices were checked
> against the **Crossref record** (`api.crossref.org/works/<DOI>`, the metadata the publisher
> deposits) and, where possible, against the authors' PDF. lore.kernel.org returned 403, so LKML
> threads were read on the lkml.iu.edu mirrors and LWN.

## 1. Summary

- **0 FAUSSE**: every reference exists and its identifier leads to the right work.
- **6 À CORRIGER, all in §9 wording or in a notice**:
  - Caladan is described with "dedicated cores", the opposite of what it argues.
  - "EEVDF replaced CFS, whose load balancer left cores idle" implies EEVDF fixed Lozi's bugs, but those bugs are in the load balancer, which EEVDF did not replace.
  - Ekiben is cited as a separate work, but it is the preprint of Enoki.
  - The "no heuristics whatsoever" quote comes from the kernel documentation, not kernelnewbies.
  - UFS is "selectively", not "deliberately", unfair.
  - MuQSS's "one tunable" needs nuance.
- **Notices to complete** (LEGIT but incomplete): Skyloft has no authors, Shinjuku and Caladan are missing their title prefix, and latency-nice gives the wrong title for v12.
- **Form**: five §9 citations use venue labels (`[SOSP 21]`×2, `[EuroSys 24]`, `[ASPLOS 23]`, `[SOSP 24]`) that match no entry, and 16 of the 23 entries are never cited by their label.
- **Candidates for removal** (context only, never used in the project): Plugsched, Skyloft, Shinjuku, Concord, LFOC+.
- **Status**: 16 LEGIT, 6 À CORRIGER, 1 NON VÉRIFIÉ in part (the v1 dates of the latency-nice series). All 23 were checked; nothing is missing.

## 2. Table

"Lu" means what was read: notice / résumé / texte complet (full text). "Rôle" means the trace the work left in `docs/` and `git log`.

| référence | verdict | URL ouverte (2026-12-23) | lu | rôle dans le projet |
|---|---|---|---|---|
| [Stoica 95] | LEGIT | https://people.eecs.berkeley.edu/~istoica/papers/eevdf-tr-95.pdf | full text (cover, abstract, refs) | the baseline's algorithm (EEVDF, 115 commits) |
| [sched_ext] | LEGIT | https://docs.kernel.org/scheduler/sched-ext.html, …/6.12/…, …/6.11/… (404), https://kernelnewbies.org/Linux_6.12 | full text | the substrate of all of Aegis |
| [scx] | LEGIT | GitHub API: `repos/sched-ext/scx/git/ref/tags/v1.1.4`, `contents/scheds/rust?ref=v1.1.4`, release v1.1.4 | notice + tree | the 7 comparison schedulers + layered |
| [BORE] | LEGIT | https://github.com/firelzrd/bore-scheduler, `api.github.com/repos/firelzrd/bore-scheduler`, patch `patches/stable/0001-linux7.3.10-bore-7.0.6.patch` | README + patch header | measured in §5.11 (`docs/paper/r6-bore.md`) |
| [Arpaci-Dusseau 23] | LEGIT | https://pages.cs.wisc.edu/~remzi/OSTEP/, `cpu-sched.pdf`, `cpu-sched-lottery.pdf` | index + 2 full chapters | Phase 35 textbook baselines (`docs/phase-35.md`) |
| [CFS 2.6.23] | À CORRIGER | https://kernelnewbies.org/Linux_2_6_23, https://docs.kernel.org/scheduler/sched-design-CFS.html | full text (kernel doc); ~40k of 133k characters + summary (kernelnewbies) | context (§9) |
| [Bilodeau-Savaria 26] | À CORRIGER (wording) | https://arxiv.org/abs/2605.02377 | abstract | SERVER-02 L1 lock-holder inversion → ADR 0034 (`docs/server-02.md`, `docs/decisions/0034-cp-loan.md`) |
| [Arpaci-Dusseau A. 26] | LEGIT | https://arxiv.org/abs/2611.23655 | abstract | tuned-EEVDF baseline (`benchmarks/scripts/server02.sh`, `docs/fair/FAIR-00-literature.md` §5) |
| [Lozi 16] | À CORRIGER (paper's sentence) | https://people.ece.ubc.ca/sasha/papers/eurosys16-final29.pdf | full text | context only (`v1-readiness.md`) |
| [MorphSched] | LEGIT (date anomaly noted) | https://arxiv.org/abs/2611.08509 | abstract | read for comparison, NO-GO (`docs/research/literature-aegis.md`) |
| [ghOSt] | LEGIT | Crossref 10.1145/3477132.3483542; https://storage.googleapis.com/gweb-research2023-media/pubtools/6413.pdf | notice + abstract (authors' PDF) | context only |
| [Enoki] | À CORRIGER (§9 cites Ekiben as well) | Crossref 10.1145/3627703.3629569; https://arxiv.org/abs/2306.15076 | notice; Ekiben abstract | context only |
| [Syrup] | LEGIT | Crossref 10.1145/3477132.3483548; https://www.scs.stanford.edu/~dm/home/papers/; https://mast.stanford.edu/pubs/syrup_user_defined_scheduling_across_the_stack/ | notice + abstract | context only |
| [Plugsched] | LEGIT / À RETIRER | Crossref 10.1145/3582016.3582054; https://github.com/aliyun/plugsched | notice | context only |
| [Skyloft] | À CORRIGER (notice) / À RETIRER | https://madsys.cs.tsinghua.edu.cn/publication/skyloft-a-general-high-efficient-scheduling-framework-in-user-space/; Crossref 10.1145/3694715.3695973 | notice + abstract | none (no trace in `docs/` or git) |
| [Shinjuku] | LEGIT (notice to complete) / À RETIRER | https://www.usenix.org/conference/nsdi19/presentation/kaffes | notice + abstract | context only |
| [Caladan] | À CORRIGER (paper's sentence) | https://www.usenix.org/conference/osdi20/presentation/fried | notice + abstract | Phase 26, on-the-fly core reallocation (`docs/phase-26.md`) |
| [Concord] | LEGIT / À RETIRER | https://dslab.epfl.ch/pubs/concord.pdf | full text (abstract, §3) | none (1 commit, citation only) |
| [LFOC] | LEGIT | https://arxiv.org/abs/2402.07578; Crossref 10.1145/3337821.3337925 | abstract + notice | FAIR-00 literature §7 |
| [LFOC+] | LEGIT / À RETIRER | https://arxiv.org/abs/2402.07693; Crossref 10.1109/TC.2021.3112970 | abstract + notice | FAIR-00 literature §7 (with LFOC) |
| [MuQSS] | À CORRIGER (wording) | https://lkml.iu.edu/hypermail/linux/kernel/1610.3/04905.html; https://ck-hack.blogspot.com/2016/10/muqss-multiple-queue-skiplist-scheduler.html | full text | context only |
| [latency-nice] | À CORRIGER (title) / NON VÉRIFIÉ in part | https://lkml.rescloud.iu.edu/2302.3/00173.html, https://lwn.net/Articles/813593/, https://lwn.net/Articles/887842/, https://lwn.net/Articles/925371/; lore.kernel.org (403); local `third_party/linux` v7.3.5 | cover letters + LWN | context (`docs/paper2/outline.md`) |
| [Kaushik 26] | LEGIT | https://arxiv.org/abs/2611.19893 | abstract + comments | checked: absent from 7.3.5, so no bias on the baseline; NO-GO (`literature-aegis.md`) |

## 3. Details of À CORRIGER, and notices to complete

### [CFS 2.6.23]: the quote is on the kernel doc page
- **Current text (§9)**: "CFS was introduced with "no heuristics whatsoever" [CFS 2.6.23]". The entry merges kernelnewbies and the kernel doc.
- **Problem**:
  - The phrase is in the kernel doc, `sched-design-CFS.html` §4: "Thus the CFS scheduler has no notion of "timeslices" in the way the previous scheduler had, and has no heuristics whatsoever."
  - It is not on kernelnewbies Linux_2_6_23. Caveat: that page was read only in part, so its absence there rests partly on a summary.
  - The doc calls it a property of CFS ("has"), not a statement made at its introduction.
- **Proposed fix**:
  - Text: "CFS was designed to have "no heuristics whatsoever" [CFS doc]".
  - Split the entry in two:
    - [CFS doc] *CFS Scheduler*, Linux kernel documentation, docs.kernel.org/scheduler/sched-design-CFS.html (§4);
    - [Linux 2.6.23] kernelnewbies.org/Linux_2_6_23, released 9 October 2007. This one supports the O(1) estimator line (see §3 "Works with no entry").

### [Lozi 16]: the paper's sentence assigns the fix to EEVDF
- **Current text**: "EEVDF [Stoica 95] replaced CFS, whose load balancer left cores idle while work waited [Lozi 16]."
- **Problem**:
  - Lozi et al. do describe that ("Cores may stay idle for seconds while ready threads are waiting in runqueues"), in CFS's load balancing.
  - But EEVDF (Linux 6.6) replaced the pick policy of the fair class, not its load balancer, which stays in `fair.c`.
  - Read as is, the sentence suggests EEVDF fixed those bugs.
- **Proposed fix**: "EEVDF [Stoica 95] replaced CFS's task selection in Linux 6.6. The fair class's load balancer, whose bugs once left cores idle while work waited [Lozi 16], was kept."
- **Notice to complete**: Jean-Pierre Lozi, Baptiste Lepers, Justin Funston, Fabien Gaud, Vivien Quéma, Alexandra Fedorova. EuroSys '16, London. DOI 10.1145/2901318.2901326.

### [Enoki] and Ekiben: one work, not two
- **Current text**: "Enoki [EuroSys 24], Ekiben and Plugsched [ASPLOS 23] make kernel schedulers…"
- **Problem**:
  - arXiv 2306.15076 *Agile Development of Linux Schedulers with Ekiben* (26 June 2023) is by Samantha Miller, Anirudh Kumar, Tanay Vakharia, Tom Anderson, Ang Chen and Danyang Zhuo. Its comment reads "submitted to Eurosys 2024", and its subject is Rust schedulers, live upgrade and userspace debugging.
  - Crossref for Enoki (EuroSys 2024, pp. 962–980) lists the same six people: Miller, Kumar, Vakharia, Ang Chen, Zhuo, Thomas Anderson.
  - Neither page says "Ekiben = Enoki" outright. The authors, topic and target venue all match, which points to the preprint of Enoki. `related-work.md` had already concluded "cite Enoki only", but §9 still names Ekiben.
- **Proposed fix**:
  - Remove "Ekiben," from §9 (EN and FR).
  - Complete the notice: Samantha Miller, Anirudh Kumar, Tanay Vakharia, Ang Chen, Danyang Zhuo, Thomas Anderson. EuroSys 2024, pp. 962–980, DOI 10.1145/3627703.3629569.

### [Caladan]: "dedicated cores" says the opposite of the paper
- **Current text**: "Shinjuku, Caladan and Concord solve the same tension … with dedicated cores, preemption at microsecond granularity, or cooperative runtimes. They require their own runtime or reserved cores."
- **Problem**:
  - The Caladan abstract argues against pinning to dedicated cores: "resource partitioning is neither necessary nor sufficient". It relies on "fast core allocation instead of resource partitioning".
  - Concord does use compiler-enforced cooperation and a dedicated dispatcher thread.
  - Shinjuku does use preemption "as often as every 5µsec".
- **Proposed fix**: "…with preemption at microsecond granularity (Shinjuku), fast core reallocation at microsecond timescales (Caladan), or a cooperative runtime with a dispatcher core (Concord). All three require their own runtime (kernel bypass) and cores the runtime controls."
- **Notice to complete**:
  - *Caladan: Mitigating Interference at Microsecond Timescales*, Joshua Fried, Zhenyuan Ruan, Amy Ousterhout, Adam Belay. OSDI '20, pp. 281–297.
  - This work did serve the project (Phase 26), so keep it.

### [Bilodeau-Savaria 26]: "deliberately" → "selectively"
- **Current text**: "UFS … is a deliberately unfair sched_ext scheduler for mixed database workloads."
- **Problem**:
  - The abstract says "a selectively unfair scheduler implemented as an eBPF-based sched_ext scheduler". The word "deliberately" is a paraphrase of the title ("Unfair by design").
  - Everything else checks out: the name UFS, sched_ext, mixed workloads, and priority inversion. The arXiv category is cs.DB, and there is a single version, 4 May 2026.
- **Proposed fix**:
  - Text: "UFS … is a selectively unfair sched_ext scheduler for mixed database workloads". FR: « sélectivement inéquitable ».
  - Notice with full names: Carl-Elliott Bilodeau-Savaria, Jan Kristof Nidzwetzki, Stefanie Scherzinger, Bettina Kemme.

### [MuQSS]: "one tunable"
- **Current text**: "BFS and MuQSS kept a simple deadline design with one tunable."
- **Problem**:
  - The LKML announcement (Con Kolivas, 29 Oct 2016, "[ANNOUNCE] Multiple Queue Skiplist Scheduler version 0.120") says "The one tunable in MuQSS is the rr_interval".
  - The same message also says "There are 3 optional tunables … The rr_interval, interactive, and iso_cpu tunables".
  - BFS is not covered by any source opened here.
- **Proposed fix**: "MuQSS (and BFS before it) kept a simple deadline design with essentially one tunable, the round-robin interval [MuQSS]". Add a BFS entry, or drop "BFS".

### [latency-nice]: series titles and dates
- **Current notice**: "Vincent Guittot. *Add latency_nice priority*, LKML patch series v1 (2022) to v12 (2023); Parth Shah, per-task `latency_nice`, LKML, 2019–2020."
- **Verified**:
  - Parth Shah's series. The v5 cover letter, "[PATCH v5 0/4] Introduce per-task latency_nice for scheduler hints", is dated 28 Feb 2020 (LWN 813593) and lists "v1: https://lkml.org/lkml/2019/11/25/151", so the series ran 2019–2020.
  - Guittot's restart. LWN 887842, 17 Mar 2022, says "Guittot has dusted this work off".
  - v12. The cover letter is "[PATCH v12 0/8] Add latency priority for CFS class", 24 Feb 2023, and patches 2–4 are by Parth.
  - Not merged. `latency_nice` does not appear in `kernel/` or `include/` of mainline 7.3.5 (local `third_party/linux`).
- **Not verified**:
  - the exact title and date of Guittot's v1 (lore 403);
  - the v1 page of Parth Shah (lkml.org blocked).
- **Proposed fix**: Vincent Guittot, *Add latency priority for CFS class*, LKML, v1 March 2022 (per LWN) to v12, 24 February 2023, building on Parth Shah, *Introduce per-task latency_nice for scheduler hints*, LKML, v1 November 2019 to v5 February 2020. Never merged.

### Notices that are LEGIT but incomplete
- **[Skyloft]**: *Skyloft: A General High-Efficient Scheduling Framework in User Space*. Yuekai Jia, Kaifu Tian, Yuyang You, Yu Chen, Kang Chen. SOSP 2024, pp. 265–279, DOI 10.1145/3694715.3695973. The abstract says "μs-scale preemption", so "schedules in user space at microsecond scale" holds.
- **[Shinjuku]**: *Shinjuku: Preemptive Scheduling for μsecond-scale Tail Latency*. Kostis Kaffes, Timothy Chong, Jack Tigar Humphries, Adam Belay, David Mazières, Christos Kozyrakis. NSDI '19, pp. 345–360.
- **[ghOSt]**: 10 authors (Humphries, Natu, Chaugule, Weisse, Rhoden, Don, Rizzo, Rombakh, Turner, Kozyrakis). SOSP '21, pp. 588–604, DOI 10.1145/3477132.3483542. The abstract says "delegating kernel scheduling decisions to userspace code", which confirms the paper.
- **[Syrup]**: SOSP '21, pp. 605–620, DOI 10.1145/3477132.3483548. The abstract says it lets developers "express application-specific scheduling policies", which confirms "per-application policies".
- **[Plugsched]**: the DOI leads to this paper (Crossref). Teng Ma, Shanpei Chen, Yihao Wu, Erwei Deng, Zhuo Song, Quan Chen, Minyi Guo. ASPLOS '23 Vol. 3, pp. 194–207. Only the notice was read.
- **[Concord]**: Rishabh Iyer, Musa Unal, Marios Kogias, George Candea. SOSP '23, DOI 10.1145/3600006.3613136. "Compiler-enforced cooperation" confirms "cooperative runtimes".
- **[LFOC]**: the arXiv journal-ref is ICPP 2019 (Kyoto), DOI 10.1145/3337821.3337925, and the authors are in the right order.
- **[LFOC+]**: IEEE TC 71(8), pp. 1952–1967, 2022 (arXiv journal-ref), DOI 10.1109/TC.2021.3112970. Crossref still shows the 2021 early-access version. The abstract confirms counter-based classification ("gathers data from performance monitoring counters to classify applications at runtime").
- **[Stoica 95]**: correct as written (TR-95-22, Old Dominion University). The PDF says "Revised January 26, 1996", so add "revised 1996" and the URL.
- **[sched_ext]**:
  - The 7.4 doc page does not state a version.
  - The 6.12 page exists and the 6.11 page returns 404. kernelnewbies Linux_6.12 (released 17 Nov 2024) says "This release includes the first pieces of sched_ext", so "Linux 6.12 onward" holds.
  - Possible addition: cite kernelnewbies 6.12 for the date.
- **[scx]**:
  - Tag v1.1.4 exists (release of 15 Oct 2026).
  - `scheds/rust/` at that tag contains scx_lavd, scx_bpfland, scx_flash, scx_rusty, scx_cosmos, scx_p2dq, scx_rustland and scx_layered: all eight.
- **[BORE]**:
  - Author: the 7.3 patch header gives "Masahito Suzuki" (`SCHED_BORE_AUTHOR`, "Copyright (C) 2021-2025 Masahito Suzuki").
  - "Since 2021": the repo was created on 2021-12-17. The patch header confirms both the name and the year.
  - "Never merged": no BORE symbol in mainline 7.3.5.
- **[MorphSched]**:
  - The anomaly is confirmed. The page shows "[Submitted on 27 Sep 2026]", v1 on 27 Sep 2026, under an identifier 2611 listed in cs.OS 2026-11. The page does not explain it.
  - 9 authors: Yifan Zhang, Hengxuan Lou, Xinkui Zhao, Rengrong Xiong, Naibo Wang, Chang Liu, Guanjie Cheng, Shuiguang Deng, Jianwei Yin.
  - The abstract matches the paper: "LLM-driven system", "Rust+BPF sched_ext schedulers".
  - Recommendation: cite "arXiv:2611.08509, 2026" with no month (as now), and re-check the page before submission.
- **[Arpaci-Dusseau A. 26]**: single author (Anna Arpaci-Dusseau), 18 Nov 2026, cs.OS. The abstract writes "sched idle policy" and measures under CFS. Nothing links her to the OSTEP authors, and this audit does not assume a link.
- **[Kaushik 26]**: author affiliated with Ampere Computing, 15 Nov 2026. The comment says "merged into the mainline Linux kernel as commit c72945693b90…". Possible addition to §9: "(merged in mainline after 7.3)". Per `literature-aegis.md` the fix is absent from 7.3.5, and this audit did not re-check that.

### Works named in §9 with no entry
- **O(1) interactivity estimator**: confirmed by kernelnewbies 2.6.23, which quotes "the 'interactivity estimator'" and says "CFS was finally chosen as replacement for the current 'O(1)' PS". Fix: cite [Linux 2.6.23].
- **BFS**: NON VÉRIFIÉ (no source opened). Add an entry from Con Kolivas's page, or remove the word.
- **Apple QoS classes**: confirmed by the Energy Efficiency Guide (archived page, 2016): User-interactive, User-initiated, Utility, Background, assigned by developers. Add an entry with the URL.
- **Windows EcoQoS**: confirmed by Microsoft Learn "Quality of Service". Apps tag processes and threads with `SetProcessInformation` and `SetThreadInformation`, and the release given is "Windows 11".
  - `related-work.md` says "Windows 10 build 21359", which the page does not say; that claim is not in the paper.
  - Add an entry with the URL.

### Form: labels
- **Citations with no matching entry**: `[SOSP 21]` (ghOSt), `[SOSP 21]` (Syrup), `[EuroSys 24]` (Enoki), `[ASPLOS 23]` (Plugsched), `[SOSP 24]` (Skyloft). Replace them with `[ghOSt]`, `[Syrup]`, `[Enoki]`, `[Plugsched]`, `[Skyloft]`.
- **Entries never cited by their label** (16): [BORE], [Caladan], [Concord], [Enoki], [ghOSt], [latency-nice], [LFOC], [LFOC+], [MorphSched], [MuQSS], [Plugsched], [sched_ext], [scx], [Shinjuku], [Skyloft], [Syrup].
  - Most are named in plain text in §9 or §4–5.
  - Add the label where each name first appears: sched_ext §1 and §9, scx §4, BORE §5.11 and §9, latency-nice, MuQSS, LFOC/LFOC+, Shinjuku/Caladan/Concord, MorphSched.
- **The note at the head of § References** says "Entries checked against the publisher or the authors' page". It is inaccurate given the points above. Replace it with a pointer to this audit once the fixes are made.

## 4. Reading list for the author

In order of importance.

1. **[sched_ext]**: the kernel doc, in full (ops, DSQs, dispatch, watchdog / fallback). It is the substrate: every Aegis claim (safe fallback, partial mode, cost per wakeup) rests on what this API guarantees.
2. **[Stoica 95]**:
   - What to read: §1–3 (the eligible-time / virtual-deadline model and the lag bound), skip the proofs.
   - What to retain: EEVDF is a provable proportional-share algorithm, with no workload heuristics. It is the baseline Aegis has to beat and the reason the paper contrasts "explicit heuristics" with "a provable algorithm".
3. **[Arpaci-Dusseau 23]**, OSTEP:
   - What to read: ch. 7 (FIFO, SJF, STCF, RR, the response vs. turnaround metrics), ch. 8 (MLFQ), and ch. 9 (lottery, stride, and §9.7 on CFS).
   - What to retain: MLFQ is Aegis's direct ancestor, since it already infers interactivity from behaviour. The paper also cites these chapters to justify the Phase 35 baselines.
4. **[scx]**:
   - What to read: the READMEs of lavd, bpfland and flash at tag v1.1.4.
   - What to retain: these are the main competitors. A reviewer will ask how their latency-criticality heuristics (wake/wait frequencies for lavd, voluntary switches for bpfland) differ from the Aegis classifier.
5. **[CFS doc]**:
   - What to read: `sched-design-CFS.html` §1–4.
   - What to retain: CFS has "no heuristics whatsoever". This is the quote the paper uses, and it is the design point Aegis deliberately leaves.
6. **[BORE]**:
   - What to read: the README and the header of the 7.3 patch.
   - What to retain: the closest rival measured (§5.11), with one burst heuristic grafted onto EEVDF, out of tree. Know its "burst score" to answer the comparison.
7. **[Lozi 16]**:
   - What to read: abstract, §1–2 (the invariant "ready threads are scheduled on available cores").
   - What to retain: Linux scheduler bugs are found with external tools, not with the scheduler's own counters. That is the justification for the paper's independent measurement (omn), and it is about the load balancer, not task selection.
8. **[Bilodeau-Savaria 26]**, UFS:
   - What to read: the abstract and the priority-inversion section.
   - What to retain: the closest concurrent sched_ext work. It inspired the lock-holder-inversion test (SERVER-02 L1 → ADR 0034), but it needs knowledge of the application (database), where Aegis does not.
9. **[Arpaci-Dusseau A. 26]**:
   - What to read: the abstract and the results.
   - What to retain: it measures how far cgroup + SCHED_IDLE go on a latency/background mix, i.e. the "EEVDF tuned by hand" baseline of §5.3. Aegis's argument is that this tuning needs someone to know which task is which.
10. **[ghOSt]** and **[Enoki]**:
    - What to read: their abstracts and introductions.
    - What to retain: the two mechanisms that came before sched_ext (delegation to user space; Rust schedulers with live upgrade). They are cited to explain why Aegis contributes a policy, not a mechanism.
11. **[Caladan]**:
    - What to read: the abstract and §3 (core allocation).
    - What to retain: it is the source of Phase 26 (core reallocation). Its message, "partitioning is neither necessary nor sufficient", is what the paper must not misquote.
12. **[MuQSS]**, **[latency-nice]** and **[Kaushik 26]**:
    - What to read: the announcement or the cover letters.
    - What to retain: the history of desktop attempts on Linux (deadline schedulers out of tree, a latency hint never merged, an EEVDF fix merged). A reviewer from the kernel community will expect them.

Optional, can be removed without loss:
- Plugsched, Skyloft, Shinjuku, Concord, Syrup: mechanism or data-plane works, never used in the project. Keep one sentence for Shinjuku/Caladan/Concord if §9 keeps the "microsecond data planes" paragraph.
- LFOC+: duplicates LFOC on the same idea (counter-based classification). Keep LFOC.
- MorphSched: concurrent work, but its arXiv date is inconsistent. Keep it only after re-checking the date.

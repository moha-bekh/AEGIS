//! Phase 15 (`docs/phase-15.md`): learned LAT/non-LAT decision, distilled to an integer
//! decision tree that can run in BPF.
//!
//! Pipeline:
//! 1. **Dataset**: every window `t` of every task becomes one sample. Features are the integer
//!    values the BPF classifier has in hand when window `t` closes (`tw_classify`, ADR 0009 r3,
//!    replayed bit-exactly by [`crate::classify::step`]); the label comes from the task's
//!    *next* window `t+1` (the period the decision taken at the close of `t` applies to), so
//!    no feature sees the outcome it is scored on.
//! 2. **Training**: a weighted CART (Gini), depth-bounded, thresholds are integers on the same
//!    fixed-point scales as BPF (`x <= thr` goes left).
//! 3. **Codegen**: the tree as nested integer compares, in C (`scheduler/bpf/learned_tree.h`)
//!    and in Rust (`src/learned_tree_gen.rs`), both checked against the in-memory tree.
//! 4. **Evaluation**: leave-one-workload-out; outcome proxies for the rule classifier r3
//!    (`lat_class(cls)`) and for the tree.

use crate::classify::{
    C_CPU, C_INTERACTIVE, C_SLEEPY, C_UNKNOWN, CAP, Inputs, Params, State, lg, step,
};
use crate::input::{Taskwin, Window, group_by_task};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Feature names, in the order of the feature vector, of `struct lt_in` (C) and of the Rust
/// mirror. Units: permille (`*_cpu`, `*_blk`, `e_dfrac`, `long_pm`), wakeups/s (`*_wake`),
/// lg(us) ~ 1000*log2(us) (`*_lburst`), 0/1 (`rule_*`).
pub const FEATURES: [&str; NF] = [
    "e_cpu", "e_wake", "e_lburst", "e_blk", "e_dfrac", "x_cpu", "x_wake", "x_lburst", "x_blk",
    "long_pm", "rule_lat", "rule_cpu",
];
pub const NF: usize = 12;
pub const F_LONG_PM: usize = 9;
pub const F_RULE_LAT: usize = 10;
pub const F_RULE_CPU: usize = 11;
/// First burst-histogram bucket counted as "long" by `long_pm`: bucket 12 = [2048, 4096) us.
pub const LONG_BUCKET: usize = 12;

/// Label and outcome thresholds.
#[derive(Debug, Clone, Serialize)]
pub struct LabelParams {
    /// Next window's mean burst (us, r3 formula) at or below which a waking task is LAT-positive.
    pub pos_burst_us: u64,
    /// Next window's mean burst (us) at or above which the task is LAT-negative.
    pub neg_burst_us: u64,
    /// Minimum wakeups in the next window for a positive label (each wakeup is a preemption
    /// opportunity; without one the decision is not exercised).
    pub min_wakes: u64,
    /// First wake-latency bucket counted as a "late" wakeup (11 = >= 1024 us).
    pub late_bucket: usize,
}

impl Default for LabelParams {
    fn default() -> Self {
        LabelParams {
            pos_burst_us: 2000,
            neg_burst_us: 4000,
            min_wakes: 1,
            late_bucket: 11,
        }
    }
}

/// One window of one task.
#[derive(Debug, Clone, Serialize)]
pub struct Sample {
    /// Workload group (leave-one-group-out unit): workload name, or `hogs` for stress-ng.
    pub group: String,
    /// Condition: `eevdf`, `aegis` (+ `+hogs` with stress-ng hogs in the trace).
    pub cond: String,
    pub file: usize,
    /// Task index (global, for flip counting) and window index within the task.
    pub task: usize,
    pub seq: usize,
    pub feat: [u64; NF],
    /// Raw burst histogram buckets >= LONG_BUCKET, bursts.n and open_burst_ns of window t
    /// (inputs of `lt_long_pm`, for the C check).
    pub hist_long: [u64; 24 - LONG_BUCKET],
    pub bursts_n: u64,
    pub open_burst_ns: u64,
    /// Classifier still in warm-up (class unknown): neither policy decides.
    pub warm: bool,
    /// Rule classifier r3 decision: latency class (interactive or sleepy_or_io_like).
    pub rule_lat: bool,
    pub has_next: bool,
    pub label: Option<bool>,
    pub next_wakes: u64,
    pub next_wl_n: u64,
    pub next_wl_late: u64,
    pub next_burst_us: u64,
    pub next_cpu_ns: u64,
}

/// r3 raw window values (`tw_classify` locals before smoothing): x_cpu, x_wake, x_lburst, x_blk.
pub fn raw_x(w: &Inputs, st: &State) -> [u64; 4] {
    let d = if w.d == 0 { 1 } else { w.d };
    let blk = w.blocked_s_ns.wrapping_add(w.blocked_d_ns);
    let own = w.cpu_ns.wrapping_add(blk);
    let share = |num: u64| -> u64 {
        num.wrapping_mul(1000)
            .checked_div(own)
            .map_or(0, |v| v.min(1000))
    };
    let mut x_cpu = share(w.cpu_ns);
    let x_wake = (w.wakeups.wrapping_mul(1_000_000_000) / d).min(CAP);
    let x_lburst = lg(mean_burst_us(w).min(CAP));
    let mut x_blk = share(blk);
    if own == 0 && st.init {
        x_cpu = st.e_cpu;
        x_blk = st.e_blk;
    }
    [x_cpu, x_wake, x_lburst, x_blk]
}

/// r3 mean burst in us: the open burst counts as one more burst.
pub fn mean_burst_us(w: &Inputs) -> u64 {
    let n = w.bursts_n + u64::from(w.open_burst_ns > 0);
    w.bursts_sum_ns
        .wrapping_add(w.open_burst_ns)
        .checked_div(n)
        .unwrap_or(0)
        / 1000
}

/// Permille of bursts (closed, plus the open one) that are >= 2048 us. Mirror of `lt_long_pm`.
pub fn long_pm(hist_long: &[u64], bursts_n: u64, open_ns: u64) -> u64 {
    let n = bursts_n + u64::from(open_ns > 0);
    let l: u64 = hist_long.iter().sum::<u64>() + u64::from(open_ns / 1000 >= 2048);
    (l * 1000).checked_div(n).unwrap_or(0)
}

fn lat_class(c: u8) -> bool {
    c == C_INTERACTIVE || c == C_SLEEPY
}

/// Condition prefix of a capture file name (`phase15-capture.sh`: `<cond>-<scenario>-r<rep>`;
/// Phase 02 observer files: `obs-<workload>`).
pub fn cond_prefix(name: &str) -> Option<(&str, &str)> {
    ["p10np-", "p10-", "eevdf-", "obs-"]
        .iter()
        .find_map(|p| name.strip_prefix(p).map(|r| (p.trim_end_matches('-'), r)))
}

/// Workload group from the file name and the thread name.
pub fn group_of(path: &str, comm: &str) -> Option<String> {
    if comm.starts_with("stress-ng") {
        return Some("hogs".into());
    }
    if comm == "synth-load" {
        return None; // parent process: not a measured thread (as in classify-eval)
    }
    let b = path.rsplit('/').next().unwrap_or(path);
    let mut s = b
        .trim_end_matches(".jsonl")
        .trim_end_matches(".taskwin")
        .to_string();
    if let Some(p) = s.rfind("-r")
        && s[p + 2..].chars().all(|c| c.is_ascii_digit())
        && p + 2 < s.len()
    {
        s.truncate(p);
    }
    if let Some((_, rest)) = cond_prefix(&s) {
        s = rest.to_string();
    }
    if s.starts_with("mixed") {
        s = "mixed".into();
    }
    Some(s)
}

fn label_of(next: &Window, lp: &LabelParams) -> (Option<bool>, u64) {
    let inp = Inputs::from_window(next);
    let own = next.cpu_ns + next.blocked_s_ns + next.blocked_d_ns;
    let mb = mean_burst_us(&inp);
    let lab = if own == 0 {
        None
    } else if mb <= lp.pos_burst_us && next.wakeups >= lp.min_wakes {
        Some(true)
    } else if mb >= lp.neg_burst_us {
        Some(false)
    } else {
        None
    };
    (lab, mb)
}

/// Build the samples of one trace file (`file` = index for provenance).
pub fn samples_of_file(
    tw: &Taskwin,
    path: &str,
    file: usize,
    task_base: usize,
    lp: &LabelParams,
) -> (Vec<Sample>, usize) {
    let mut p = Params::default(); // r3
    if let Some(w) = tw.header.as_ref().map(|h| h.window_ns).filter(|w| *w > 0) {
        p.window_ns = w;
    }
    let aegis = tw
        .header
        .as_ref()
        .is_some_and(|h| h.scheduler.contains("aegis"));
    // hogs may be untraced (observer watching the workload only): the campaign name says it
    let hogs =
        path.contains("contention") || tw.windows.iter().any(|w| w.comm.starts_with("stress-ng"));
    let base = path.rsplit('/').next().unwrap_or(path);
    let cond = match cond_prefix(base) {
        Some((c, _)) if c != "obs" => c.to_string(),
        _ => format!(
            "{}{}",
            if aegis { "aegis" } else { "eevdf" },
            if hogs { "+hogs" } else { "" }
        ),
    };
    let mut out = Vec::new();
    let mut task = task_base;
    for wins in group_by_task(&tw.windows).values() {
        // a thread may rename itself: group by its first non-parent name
        let Some(group) = wins.iter().find_map(|w| group_of(path, &w.comm)) else {
            continue;
        };
        let mut st = State::default();
        for (i, w) in wins.iter().enumerate() {
            let inp = Inputs::from_window(w);
            let x = raw_x(&inp, &st);
            let dec = step(&mut st, &inp, &p);
            let mut hist_long = [0u64; 24 - LONG_BUCKET];
            for (k, h) in hist_long.iter_mut().enumerate() {
                *h = w.bursts.hist.get(LONG_BUCKET + k).copied().unwrap_or(0);
            }
            let lpm = long_pm(&hist_long, w.bursts.n, w.open_burst_ns);
            let feat = [
                dec.e_cpu,
                dec.e_wake,
                dec.e_lburst,
                dec.e_blk,
                dec.e_dfrac,
                x[0],
                x[1],
                x[2],
                x[3],
                lpm,
                u64::from(lat_class(dec.class)),
                u64::from(dec.class == C_CPU),
            ];
            let next = wins.get(i + 1);
            let (label, nb) = next.map_or((None, 0), |n| label_of(n, lp));
            let (nwl_n, nwl_late) = next.map_or((0, 0), |n| {
                (
                    n.wake_lat.n,
                    n.wake_lat.hist.iter().skip(lp.late_bucket).sum(),
                )
            });
            out.push(Sample {
                group: group.clone(),
                cond: cond.clone(),
                file,
                task,
                seq: i,
                feat,
                hist_long,
                bursts_n: w.bursts.n,
                open_burst_ns: w.open_burst_ns,
                warm: dec.class == C_UNKNOWN,
                rule_lat: lat_class(dec.class),
                has_next: next.is_some(),
                label,
                next_wakes: next.map_or(0, |n| n.wakeups),
                next_wl_n: nwl_n,
                next_wl_late: nwl_late,
                next_burst_us: nb,
                next_cpu_ns: next.map_or(0, |n| n.cpu_ns),
            });
        }
        task += 1;
    }
    (out, task)
}

// ---------------------------------------------------------------------------
// CART
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Node {
    /// Internal node: `feat`, `thr`, children; leaf: `leaf = Some(decision)`.
    pub feat: usize,
    pub thr: u64,
    pub left: usize,
    pub right: usize,
    pub leaf: Option<bool>,
    pub w_pos: f64,
    pub w_neg: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Tree {
    pub nodes: Vec<Node>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrainParams {
    pub max_depth: usize,
    /// Minimum weight on each side of a split, as a fraction of the total training weight.
    pub min_leaf_frac: f64,
    /// Multiplier on the weight of positive samples (cost of a missed preemption relative to
    /// a harmful one).
    pub miss_cost: f64,
    /// Features the tree may split on.
    pub allowed: [bool; NF],
    /// Force the root split on this feature (arbitration: e.g. `rule_lat`, then the subtrees
    /// can only correct the rule classifier).
    pub root: Option<usize>,
}

impl Default for TrainParams {
    fn default() -> Self {
        TrainParams {
            max_depth: 4,
            min_leaf_frac: 0.01,
            miss_cost: 1.0,
            allowed: [true; NF],
            root: None,
        }
    }
}

pub struct TrainRow<'a> {
    pub feat: &'a [u64; NF],
    pub y: bool,
    pub w: f64,
}

impl Tree {
    pub fn decide(&self, f: &[u64; NF]) -> bool {
        let mut i = 0;
        loop {
            let n = &self.nodes[i];
            if let Some(d) = n.leaf {
                return d;
            }
            i = if f[n.feat] <= n.thr { n.left } else { n.right };
        }
    }

    pub fn depth(&self) -> usize {
        fn d(t: &Tree, i: usize) -> usize {
            let n = &t.nodes[i];
            if n.leaf.is_some() {
                0
            } else {
                1 + d(t, n.left).max(d(t, n.right))
            }
        }
        d(self, 0)
    }

    pub fn n_internal(&self) -> usize {
        self.reachable()
            .iter()
            .filter(|&&i| self.nodes[i].leaf.is_none())
            .count()
    }

    fn reachable(&self) -> Vec<usize> {
        let mut v = vec![0];
        let mut k = 0;
        while k < v.len() {
            let n = &self.nodes[v[k]];
            if n.leaf.is_none() {
                v.push(n.left);
                v.push(n.right);
            }
            k += 1;
        }
        v
    }

    /// Features used by reachable internal nodes.
    pub fn used_features(&self) -> Vec<usize> {
        let mut u: Vec<usize> = self
            .reachable()
            .iter()
            .filter(|&&i| self.nodes[i].leaf.is_none())
            .map(|&i| self.nodes[i].feat)
            .collect();
        u.sort_unstable();
        u.dedup();
        u
    }
}

fn gini_w(p: f64, n: f64) -> f64 {
    let w = p + n;
    if w <= 0.0 { 0.0 } else { 2.0 * p * n / w }
}

pub fn train(rows: &[TrainRow], tp: &TrainParams) -> Tree {
    let total: f64 = rows.iter().map(|r| r.w).sum();
    let min_leaf = tp.min_leaf_frac * total;
    let mut t = Tree { nodes: Vec::new() };
    let mut idx: Vec<usize> = (0..rows.len()).collect();
    grow(&mut t, rows, &mut idx, 0, tp, min_leaf);
    simplify(&mut t, 0);
    t
}

fn grow(
    t: &mut Tree,
    rows: &[TrainRow],
    idx: &mut [usize],
    depth: usize,
    tp: &TrainParams,
    min_leaf: f64,
) -> usize {
    let (mut wp, mut wn) = (0.0, 0.0);
    for &i in idx.iter() {
        if rows[i].y {
            wp += rows[i].w
        } else {
            wn += rows[i].w
        }
    }
    let me = t.nodes.len();
    t.nodes.push(Node {
        feat: 0,
        thr: 0,
        left: 0,
        right: 0,
        leaf: Some(wp > wn),
        w_pos: wp,
        w_neg: wn,
    });
    if depth >= tp.max_depth || wp == 0.0 || wn == 0.0 {
        return me;
    }
    let parent = gini_w(wp, wn);
    let mut best: Option<(f64, usize, u64)> = None;
    for f in 0..NF {
        let ok = match (depth, tp.root) {
            (0, Some(r)) => f == r,
            _ => tp.allowed[f],
        };
        if !ok {
            continue;
        }
        idx.sort_by_key(|&i| rows[i].feat[f]);
        let (mut lp, mut ln) = (0.0, 0.0);
        for k in 0..idx.len() - 1 {
            let r = &rows[idx[k]];
            if r.y {
                lp += r.w
            } else {
                ln += r.w
            }
            let (v, vn) = (r.feat[f], rows[idx[k + 1]].feat[f]);
            if v == vn {
                continue;
            }
            let (rp, rn) = (wp - lp, wn - ln);
            if lp + ln < min_leaf || rp + rn < min_leaf {
                continue;
            }
            let imp = gini_w(lp, ln) + gini_w(rp, rn);
            // strict improvement keeps the first (lowest feature index, lowest threshold) on ties
            if best.is_none_or(|(b, _, _)| imp < b - 1e-12) {
                best = Some((imp, f, v + (vn - v) / 2));
            }
        }
    }
    let Some((imp, f, thr)) = best else { return me };
    if imp >= parent - 1e-12 && !(depth == 0 && tp.root.is_some()) {
        return me;
    }
    idx.sort_by_key(|&i| (rows[i].feat[f] > thr, i));
    let cut = idx
        .iter()
        .position(|&i| rows[i].feat[f] > thr)
        .unwrap_or(idx.len());
    let (l, r) = idx.split_at_mut(cut);
    let li = grow(t, rows, l, depth + 1, tp, min_leaf);
    let ri = grow(t, rows, r, depth + 1, tp, min_leaf);
    let n = &mut t.nodes[me];
    n.leaf = None;
    n.feat = f;
    n.thr = thr;
    n.left = li;
    n.right = ri;
    me
}

/// Collapse internal nodes whose two subtrees are leaves with the same decision.
fn simplify(t: &mut Tree, i: usize) {
    if t.nodes[i].leaf.is_some() {
        return;
    }
    let (l, r) = (t.nodes[i].left, t.nodes[i].right);
    simplify(t, l);
    simplify(t, r);
    if let (Some(a), Some(b)) = (t.nodes[l].leaf, t.nodes[r].leaf)
        && a == b
    {
        t.nodes[i].leaf = Some(a);
    }
}

/// Training rows from samples: labeled, past warm-up; equal total weight per group, then
/// positives scaled by `miss_cost`.
pub fn rows_for<'a>(
    samples: &'a [Sample],
    keep: impl Fn(&Sample) -> bool,
    tp: &TrainParams,
) -> Vec<TrainRow<'a>> {
    let mut per_group: BTreeMap<&str, usize> = BTreeMap::new();
    let usable = |s: &Sample| !s.warm && s.label.is_some() && keep(s);
    for s in samples.iter().filter(|s| usable(s)) {
        *per_group.entry(s.group.as_str()).or_default() += 1;
    }
    samples
        .iter()
        .filter(|s| usable(s))
        .map(|s| {
            let y = s.label.unwrap();
            let w = 1.0 / per_group[s.group.as_str()] as f64;
            TrainRow {
                feat: &s.feat,
                y,
                w: if y { w * tp.miss_cost } else { w },
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Evaluation
// ---------------------------------------------------------------------------

/// Outcome proxies of one policy over a set of samples (past warm-up only).
#[derive(Debug, Clone, Default, Serialize)]
pub struct PolicyStats {
    pub lat_windows: u64,
    pub labeled: u64,
    pub correct: u64,
    /// non-LAT decision on a positive window: missed preemption
    pub missed: u64,
    /// wakeups of the next window in those windows (preemption opportunities lost)
    pub missed_wakes: u64,
    /// LAT decision on a negative window: harmful preemption / LAT privilege to a long burst
    pub harmful: u64,
    /// CPU ms of the next window in those windows
    pub harmful_cpu_ms: f64,
    /// decision changes between consecutive decided windows of a task
    pub flips: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct EvalStats {
    pub windows: u64,
    pub pos: u64,
    pub neg: u64,
    pub agree: u64,
    pub rule: PolicyStats,
    pub tree: PolicyStats,
}

fn account(ps: &mut PolicyStats, s: &Sample, lat: bool) {
    if lat {
        ps.lat_windows += 1;
    }
    if let Some(y) = s.label {
        ps.labeled += 1;
        if y == lat {
            ps.correct += 1;
        } else if y {
            ps.missed += 1;
            ps.missed_wakes += s.next_wakes;
        } else {
            ps.harmful += 1;
            ps.harmful_cpu_ms += s.next_cpu_ns as f64 / 1e6;
        }
    }
}

/// Evaluate `tree_dec` (one decision per sample, same order) against the rule on the samples
/// selected by `sel`. Flips are counted within each task over consecutive selected windows.
pub fn evaluate(samples: &[Sample], tree_dec: &[bool], sel: impl Fn(&Sample) -> bool) -> EvalStats {
    let mut e = EvalStats::default();
    let mut prev: Option<(usize, bool, bool)> = None;
    for (s, &t) in samples.iter().zip(tree_dec) {
        if s.warm || !sel(s) {
            continue;
        }
        e.windows += 1;
        match s.label {
            Some(true) => e.pos += 1,
            Some(false) => e.neg += 1,
            None => {}
        }
        if t == s.rule_lat {
            e.agree += 1;
        }
        account(&mut e.rule, s, s.rule_lat);
        account(&mut e.tree, s, t);
        if let Some((task, pr, pt)) = prev
            && task == s.task
        {
            e.rule.flips += u64::from(pr != s.rule_lat);
            e.tree.flips += u64::from(pt != t);
        }
        prev = Some((s.task, s.rule_lat, t));
    }
    e
}

/// Late-wakeup rate of the next window, by label and rule decision (label validation).
#[derive(Debug, Clone, Default, Serialize)]
pub struct LateCell {
    pub windows: u64,
    pub wakeups: u64,
    pub late: u64,
}

pub fn late_table(samples: &[Sample]) -> BTreeMap<String, LateCell> {
    let mut m: BTreeMap<String, LateCell> = BTreeMap::new();
    for s in samples.iter().filter(|s| !s.warm && s.has_next) {
        let lab = match s.label {
            Some(true) => "POS",
            Some(false) => "NEG",
            None => "gray",
        };
        let k = format!(
            "{} | {} | rule={}",
            s.cond,
            lab,
            if s.rule_lat { "LAT" } else { "non-LAT" }
        );
        let c = m.entry(k).or_default();
        c.windows += 1;
        c.wakeups += s.next_wl_n;
        c.late += s.next_wl_late;
    }
    m
}

// ---------------------------------------------------------------------------
// Codegen
// ---------------------------------------------------------------------------

fn emit_c(t: &Tree, i: usize, ind: usize, out: &mut String) {
    let pad = "\t".repeat(ind);
    let n = &t.nodes[i];
    if let Some(d) = n.leaf {
        let _ = writeln!(out, "{pad}return {};", if d { "true" } else { "false" });
        return;
    }
    let _ = writeln!(out, "{pad}if (f->{} <= {}ULL) {{", FEATURES[n.feat], n.thr);
    emit_c(t, n.left, ind + 1, out);
    let _ = writeln!(out, "{pad}}} else {{");
    emit_c(t, n.right, ind + 1, out);
    let _ = writeln!(out, "{pad}}}");
}

fn emit_rs(t: &Tree, i: usize, ind: usize, out: &mut String) {
    let pad = "    ".repeat(ind);
    let n = &t.nodes[i];
    if let Some(d) = n.leaf {
        let _ = writeln!(out, "{pad}{d}");
        return;
    }
    let _ = writeln!(out, "{pad}if f[{}] <= {} {{", n.feat, n.thr);
    emit_rs(t, n.left, ind + 1, out);
    let _ = writeln!(out, "{pad}}} else {{");
    emit_rs(t, n.right, ind + 1, out);
    let _ = writeln!(out, "{pad}}}");
}

/// The generated BPF header. `provenance` is copied verbatim into the leading comment.
pub fn codegen_c(t: &Tree, provenance: &str) -> String {
    let mut s = String::new();
    s.push_str("/* SPDX-License-Identifier: MIT OR GPL-2.0 */\n/*\n");
    s.push_str(" * GENERATED by `aegis-analyze learn --emit-c` (Phase 15, docs/phase-15.md). DO NOT EDIT.\n");
    for l in provenance.lines() {
        let _ = writeln!(s, " * {l}");
    }
    s.push_str(
        " *\n * Learned LAT / non-LAT decision: integer compares only, no loop, bounded depth; meant to\n \
         * be evaluated once per window close (tw_classify), never per wakeup. Features are the\n \
         * ADR 0009 r3 fixed-point values of the closing window (struct lt_in field comments).\n \
         * Rust mirror: analysis/src/learned_tree_gen.rs (bit-exact, checked by `learn --check`).\n */\n",
    );
    s.push_str("#ifndef __AEGIS_LEARNED_TREE_H\n#define __AEGIS_LEARNED_TREE_H\n\n#include \"taskwin.h\"\n\n");
    let _ = writeln!(
        s,
        "#define LT_DEPTH\t{}\n#define LT_NODES\t{}\n",
        t.depth(),
        t.n_internal()
    );
    s.push_str(
        "struct lt_in {\n\
         \t__u64 e_cpu;\t\t/* smoothed cpu share of own time, permille (st->e_cpu after update) */\n\
         \t__u64 e_wake;\t\t/* smoothed wakeups/s */\n\
         \t__u64 e_lburst;\t\t/* smoothed lg(burst us) */\n\
         \t__u64 e_blk;\t\t/* smoothed blocked share of own time, permille */\n\
         \t__u64 e_dfrac;\t\t/* smoothed D share of blocked time, permille */\n\
         \t__u64 x_cpu;\t\t/* this window's x_cpu (tw_classify local, after the own == 0 rule) */\n\
         \t__u64 x_wake;\t\t/* this window's x_wake */\n\
         \t__u64 x_lburst;\t\t/* this window's lg(mean burst us), open burst counted (r3) */\n\
         \t__u64 x_blk;\t\t/* this window's x_blk (after the own == 0 rule) */\n\
         \t__u64 long_pm;\t\t/* lt_long_pm(&rec->bursts, burst_acc) */\n\
         \t__u64 rule_lat;\t\t/* 1 if st->cls (after update) is interactive or sleepy_or_io_like */\n\
         \t__u64 rule_cpu;\t\t/* 1 if st->cls (after update) is cpu_bound */\n\
         };\n\n",
    );
    s.push_str(
        "/* Permille of the window's bursts (closed + the open one) that are >= 2048 us. */\n\
         static __always_inline __u64 lt_long_pm(const struct tw_hist *h, __u64 open_ns)\n{\n\
         \t__u64 n = (__u64)h->n + (open_ns ? 1 : 0);\n\
         \t__u64 l = (__u64)h->b[12] + h->b[13] + h->b[14] + h->b[15] + h->b[16] + h->b[17] +\n\
         \t\t    h->b[18] + h->b[19] + h->b[20] + h->b[21] + h->b[22] + h->b[23] +\n\
         \t\t    (open_ns / 1000 >= 2048 ? 1 : 0);\n\n\
         \treturn n ? l * 1000 / n : 0;\n}\n\n",
    );
    s.push_str("/* true: latency class (preempt at wakeup, LAT DSQ); false: not. */\n");
    s.push_str("static __always_inline bool lt_decide(const struct lt_in *f)\n{\n");
    emit_c(t, 0, 1, &mut s);
    s.push_str("}\n\n#endif /* __AEGIS_LEARNED_TREE_H */\n");
    s
}

/// The generated Rust mirror (`src/learned_tree_gen.rs`).
pub fn codegen_rs(t: &Tree, provenance: &str) -> String {
    let mut s = String::new();
    s.push_str("//! GENERATED by `aegis-analyze learn --emit-rs` (Phase 15). DO NOT EDIT.\n//!\n");
    for l in provenance.lines() {
        let _ = writeln!(s, "//! {l}");
    }
    s.push_str("//!\n//! Mirror of `scheduler/bpf/learned_tree.h` `lt_decide`; feature order = `learn::FEATURES`.\n\n");
    let _ = writeln!(
        s,
        "pub const PROVENANCE: &str = {:?};\n",
        provenance.lines().next().unwrap_or("")
    );
    s.push_str("#[rustfmt::skip]\n#[allow(clippy::all)]\npub fn decide(f: &[u64; 12]) -> bool {\n");
    emit_rs(t, 0, 1, &mut s);
    s.push_str("}\n");
    s
}

/// Human-readable tree.
pub fn render(t: &Tree) -> String {
    fn r(t: &Tree, i: usize, ind: usize, out: &mut String) {
        let n = &t.nodes[i];
        let pad = "  ".repeat(ind);
        match n.leaf {
            Some(d) => {
                let _ = writeln!(
                    out,
                    "{pad}-> {}  (w+ {:.3}, w- {:.3})",
                    if d { "LAT" } else { "non-LAT" },
                    n.w_pos,
                    n.w_neg
                );
            }
            None => {
                let _ = writeln!(out, "{pad}{} <= {}", FEATURES[n.feat], n.thr);
                r(t, n.left, ind + 1, out);
                let _ = writeln!(out, "{pad}{} > {}", FEATURES[n.feat], n.thr);
                r(t, n.right, ind + 1, out);
            }
        }
    }
    let mut s = String::new();
    r(t, 0, 0, &mut s);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(f0: u64, f1: u64, y: bool) -> ([u64; NF], bool) {
        let mut f = [0u64; NF];
        f[0] = f0;
        f[1] = f1;
        (f, y)
    }

    #[test]
    fn cart_finds_an_axis_split_with_integer_midpoint() {
        let data: Vec<_> = (0..100u64).map(|i| row(i, 7, i > 41)).collect();
        let rows: Vec<TrainRow> = data
            .iter()
            .map(|(f, y)| TrainRow {
                feat: f,
                y: *y,
                w: 1.0,
            })
            .collect();
        let t = train(&rows, &TrainParams::default());
        assert_eq!(t.n_internal(), 1);
        assert_eq!(t.nodes[0].feat, 0);
        assert_eq!(t.nodes[0].thr, 41); // 41 + (42 - 41) / 2
        for (f, y) in &data {
            assert_eq!(t.decide(f), *y);
        }
    }

    #[test]
    fn simplify_merges_same_decision_leaves_and_depth_is_bounded() {
        // a conjunction on two features needs depth 2 (greedy CART cannot learn xor: no first-split gain)
        let mut data = Vec::new();
        for a in 0..10u64 {
            for b in 0..10u64 {
                data.push(row(a, b, a < 5 && b < 7));
            }
        }
        let rows: Vec<TrainRow> = data
            .iter()
            .map(|(f, y)| TrainRow {
                feat: f,
                y: *y,
                w: 1.0,
            })
            .collect();
        let tp = TrainParams {
            max_depth: 2,
            min_leaf_frac: 0.0,
            ..Default::default()
        };
        let t = train(&rows, &tp);
        assert!(t.depth() <= 2);
        assert!(data.iter().all(|(f, y)| t.decide(f) == *y));
    }

    #[test]
    fn long_pm_counts_the_open_burst() {
        let mut h = [0u64; 12];
        h[0] = 1; // one closed burst in [2048, 4096) us
        assert_eq!(long_pm(&h, 3, 0), 333);
        assert_eq!(long_pm(&h, 3, 2_048_000), 500); // open 2048 us: long, n = 4
        assert_eq!(long_pm(&h, 3, 2_047_999), 250);
        assert_eq!(long_pm(&[0; 12], 0, 0), 0);
    }

    #[test]
    fn group_names() {
        assert_eq!(
            group_of("a/b/mixed-1s-r2.taskwin.jsonl", "synth-mix-0").as_deref(),
            Some("mixed")
        );
        assert_eq!(
            group_of("x/io-disk-r1.taskwin.jsonl", "synth-io-0").as_deref(),
            Some("io-disk")
        );
        assert_eq!(
            group_of("x/io-disk-r1.taskwin.jsonl", "stress-ng-cpu").as_deref(),
            Some("hogs")
        );
        assert_eq!(group_of("x/io-disk-r1.taskwin.jsonl", "synth-load"), None);
        assert_eq!(
            group_of("x/aegis-trace.jsonl", "t").as_deref(),
            Some("aegis-trace")
        );
        assert_eq!(
            group_of("raw/p10np-R8-r2.taskwin.jsonl", "synth-rpc").as_deref(),
            Some("R8")
        );
        assert_eq!(
            group_of("raw/eevdf-S2-r1.taskwin.jsonl", "synth-int-0").as_deref(),
            Some("S2")
        );
    }
}

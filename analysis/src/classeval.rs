//! Evaluation of classifier decisions against `synth-load` ground truth (ADR 0009,
//! "Correspondance attendue").
//!
//! Only `worker`, `ping` and `pong` threads listed in a synth JSON are evaluated (matched by
//! `(tgid, tid)`). Steady workloads have one expected class; for `mixed` the expected class
//! of a window is the one of the phase (from the thread's `phase_changes`) covering the
//! largest part of the window. Decisions are taken at window close, so delays are measured
//! to `win_end_ns`, and a window is attributed to the phase in force at its end for the
//! dynamic metrics (delay, oscillations).

use crate::classify::{C_CPU, C_INTERACTIVE, C_SLEEPY, C_UNKNOWN, CLASSES, Params, task_classes};
use crate::input::{Synth, SynthThread, Taskwin, Window, group_by_task};
use serde::Serialize;
use std::collections::BTreeMap;

/// Expected class of a steady workload kind; `None` for `mixed` (per instant) or unknown kinds.
pub fn expected_steady(kind: &str) -> Option<u8> {
    Some(match kind {
        "cpu-burn" => C_CPU,
        "interactive" | "pingpong" | "io-pipe" => C_INTERACTIVE,
        "sleepy" | "io-disk" => C_SLEEPY,
        _ => return None,
    })
}

/// Expected class of a `mixed` phase name.
pub fn expected_phase(phase: &str) -> Option<u8> {
    match phase {
        "cpu-burn" => Some(C_CPU),
        "interactive" => Some(C_INTERACTIVE),
        _ => None,
    }
}

/// Ground-truth timeline of one thread: phase `i` covers `[t_i, t_{i+1})`, the last one is
/// open-ended. Steady threads have a single phase starting at 0.
#[derive(Debug, Clone, PartialEq)]
pub struct Truth {
    pub phases: Vec<(u64, u8)>,
}

impl Truth {
    /// Expected class of window `[s, e)`: phase with the largest overlap; `None` when most
    /// of the window precedes the first phase.
    pub fn of_window(&self, s: u64, e: u64) -> Option<u8> {
        let first = self.phases.first()?.0;
        if e <= s {
            return self.at(s);
        }
        let mut best: (u64, Option<u8>) = (first.saturating_sub(s).min(e - s), None);
        for (i, (t, c)) in self.phases.iter().enumerate() {
            let end = self.phases.get(i + 1).map_or(u64::MAX, |p| p.0);
            let lo = s.max(*t);
            let hi = e.min(end);
            let ov = hi.saturating_sub(lo);
            if ov > best.0 {
                best = (ov, Some(*c));
            }
        }
        best.1
    }

    pub fn at(&self, t: u64) -> Option<u8> {
        self.phases.iter().rev().find(|p| p.0 <= t).map(|p| p.1)
    }
}

/// One evaluated window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvWin {
    pub s: u64,
    pub e: u64,
    pub pred: u8,
    pub truth: Option<u8>,
}

/// One evaluated thread.
#[derive(Debug, Clone)]
pub struct EvTask {
    pub variant: String,
    pub kind: String,
    pub file: String,
    pub tid: i64,
    pub role: String,
    pub truth: Truth,
    /// Reference for the acquisition delay: first phase start (mixed) or first window start.
    pub t_ref: u64,
    pub wins: Vec<EvWin>,
}

/// Build evaluated tasks from one taskwin file. `params == None`: BPF classes.
pub fn tasks_from_file(
    file: &str,
    tw: &Taskwin,
    synths: &[Synth],
    cpu_comms: &[String],
    params: Option<&Params>,
    warnings: &mut Vec<String>,
) -> Vec<EvTask> {
    let mut threads: BTreeMap<(i64, i64), (&Synth, &SynthThread)> = BTreeMap::new();
    for s in synths {
        for t in &s.threads {
            threads.insert((s.pid, t.tid), (s, t));
        }
    }
    let mut out = Vec::new();
    for (id, wins) in group_by_task(&tw.windows) {
        let Some((s, t)) = threads.get(&(id.tgid, id.pid)) else {
            // not in any synth file: extra ground truth by thread name (e.g. CPU hogs)
            let comm = wins
                .iter()
                .rev()
                .find(|w| !w.comm.is_empty())
                .map_or("", |w| w.comm.as_str());
            if cpu_comms.iter().any(|c| c == comm) {
                let truth = Truth {
                    phases: vec![(0, C_CPU)],
                };
                out.push(EvTask {
                    variant: format!("comm:{comm}"),
                    kind: "comm".into(),
                    file: file.to_string(),
                    tid: id.pid,
                    role: "comm".into(),
                    t_ref: wins[0].win_start_ns,
                    wins: ev_windows(file, id.pid, &wins, &truth, params, warnings),
                    truth,
                });
            }
            continue;
        };
        if !matches!(t.role.as_str(), "worker" | "ping" | "pong") {
            continue;
        }
        let truth = if s.kind == "mixed" {
            let mut phases = Vec::new();
            for pc in &t.phase_changes {
                match expected_phase(&pc.phase) {
                    Some(c) => phases.push((pc.t_ns, c)),
                    None => warnings.push(format!(
                        "{file}: tid {} phase {:?} has no expected class, skipped",
                        t.tid, pc.phase
                    )),
                }
            }
            Truth { phases }
        } else if let Some(c) = expected_steady(&s.kind) {
            Truth {
                phases: vec![(0, c)],
            }
        } else {
            warnings.push(format!(
                "{file}: synth kind {:?} has no expected class, tid {} skipped",
                s.kind, t.tid
            ));
            continue;
        };
        if truth.phases.is_empty() {
            warnings.push(format!("{file}: tid {} has no usable phase", t.tid));
            continue;
        }
        let evw = ev_windows(file, t.tid, &wins, &truth, params, warnings);
        let t_ref = if s.kind == "mixed" {
            truth.phases[0].0
        } else {
            wins.first().map_or(0, |w: &&Window| w.win_start_ns)
        };
        out.push(EvTask {
            variant: if s.label.is_empty() {
                s.kind.clone()
            } else {
                s.label.clone()
            },
            kind: s.kind.clone(),
            file: file.to_string(),
            tid: t.tid,
            role: t.role.clone(),
            truth,
            t_ref,
            wins: evw,
        });
    }
    out
}

fn ev_windows(
    file: &str,
    tid: i64,
    wins: &[&Window],
    truth: &Truth,
    params: Option<&Params>,
    warnings: &mut Vec<String>,
) -> Vec<EvWin> {
    let classes = task_classes(wins, params);
    let mut evw = Vec::with_capacity(wins.len());
    let mut missing = 0usize;
    for (w, c) in wins.iter().zip(classes) {
        let Some(pred) = c else {
            missing += 1;
            continue;
        };
        evw.push(EvWin {
            s: w.win_start_ns,
            e: w.win_end_ns,
            pred,
            truth: truth.of_window(w.win_start_ns, w.win_end_ns),
        });
    }
    if missing > 0 {
        warnings.push(format!(
            "{file}: tid {tid}: {missing} window(s) without a readable class (v1 file?)"
        ));
    }
    evw
}

// ---------------------------------------------------------------------------
// Static metrics
// ---------------------------------------------------------------------------

/// Confusion matrix `[true class][predicted class]`, windows and nanoseconds.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Confusion {
    pub windows: [[u64; 5]; 5],
    pub ns: [[u64; 5]; 5],
    /// Windows with no ground truth (mostly before the first mixed phase).
    pub excluded_windows: u64,
}

impl Confusion {
    pub fn add(&mut self, w: &EvWin) {
        match w.truth {
            Some(t) => {
                self.windows[t as usize][w.pred as usize] += 1;
                self.ns[t as usize][w.pred as usize] += w.e.saturating_sub(w.s);
            }
            None => self.excluded_windows += 1,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ClassScore {
    pub class: &'static str,
    /// Over windows predicted non-unknown (after warm-up).
    pub precision: Option<f64>,
    pub recall: Option<f64>,
    pub precision_time: Option<f64>,
    pub recall_time: Option<f64>,
    pub true_windows: u64,
    pub predicted_windows: u64,
}

fn div(a: u64, b: u64) -> Option<f64> {
    if b == 0 {
        None
    } else {
        Some(a as f64 / b as f64)
    }
}

/// Totals derived from a confusion matrix.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Scores {
    pub per_class: Vec<ClassScore>,
    pub windows: u64,
    pub unknown_windows: u64,
    pub unknown_share: Option<f64>,
    pub unknown_share_time: Option<f64>,
    /// Correct / windows predicted non-unknown.
    pub accuracy: Option<f64>,
    pub accuracy_time: Option<f64>,
    /// Correct / all windows (unknown counted as wrong).
    pub accuracy_incl_unknown: Option<f64>,
}

#[allow(clippy::needless_range_loop)] // [true][pred] indices read better than iterators
pub fn scores(m: &Confusion) -> Scores {
    let mut sc = Scores::default();
    let (mut tot, mut tot_ns, mut unk, mut unk_ns, mut ok, mut ok_ns) = (0, 0, 0, 0, 0, 0);
    for t in 0..5 {
        for p in 0..5 {
            tot += m.windows[t][p];
            tot_ns += m.ns[t][p];
            if p == C_UNKNOWN as usize {
                unk += m.windows[t][p];
                unk_ns += m.ns[t][p];
            } else if p == t {
                ok += m.windows[t][p];
                ok_ns += m.ns[t][p];
            }
        }
    }
    for c in 1..5 {
        let tp = m.windows[c][c];
        let tp_ns = m.ns[c][c];
        let pred: u64 = (0..5).map(|t| m.windows[t][c]).sum();
        let pred_ns: u64 = (0..5).map(|t| m.ns[t][c]).sum();
        let truec: u64 = (1..5).map(|p| m.windows[c][p]).sum();
        let truec_ns: u64 = (1..5).map(|p| m.ns[c][p]).sum();
        let true_all: u64 = (0..5).map(|p| m.windows[c][p]).sum();
        if pred == 0 && true_all == 0 {
            continue;
        }
        sc.per_class.push(ClassScore {
            class: CLASSES[c],
            precision: div(tp, pred),
            recall: div(tp, truec),
            precision_time: div(tp_ns, pred_ns),
            recall_time: div(tp_ns, truec_ns),
            true_windows: true_all,
            predicted_windows: pred,
        });
    }
    sc.windows = tot;
    sc.unknown_windows = unk;
    sc.unknown_share = div(unk, tot);
    sc.unknown_share_time = div(unk_ns, tot_ns);
    sc.accuracy = div(ok, tot - unk);
    sc.accuracy_time = div(ok_ns, tot_ns - unk_ns);
    sc.accuracy_incl_unknown = div(ok, tot);
    sc
}

// ---------------------------------------------------------------------------
// Dynamic metrics
// ---------------------------------------------------------------------------

/// A maximal run of decisions with the same off-target class.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Run {
    pub class: &'static str,
    /// From the close of the first window of the run to the close of the first window
    /// after it (time the decision was in force).
    pub dur_ns: u64,
    pub windows: usize,
}

/// One phase of a thread (phase 0 = acquisition from the start of observation).
#[derive(Debug, Clone, Serialize)]
pub struct PhaseEval {
    pub index: usize,
    pub t_ns: u64,
    pub from: Option<&'static str>,
    pub to: &'static str,
    pub phase_len_ns: Option<u64>,
    /// `win_end` of the first window with the expected class minus the phase start
    /// (phase 0: minus `t_ref`). `None` = missed.
    pub delay_ns: Option<u64>,
    /// The last decision before the phase (by window close) already had the expected class
    /// (typically: the previous phase was missed). The delay is then not a reaction time
    /// and is excluded from the delay statistics.
    pub held: bool,
    /// Off-target classes before reaching the expected one, other than the previous
    /// phase's class and `unknown`.
    pub intermediate: Vec<Run>,
    /// Off-target runs after the expected class was reached.
    pub relapses: Vec<Run>,
    /// Class changes in this phase other than the first arrival at the expected class
    /// (unknown -> X at the end of warm-up excluded).
    pub unjustified_changes: usize,
    pub changes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskDyn {
    pub variant: String,
    pub file: String,
    pub tid: i64,
    pub role: String,
    pub windows: usize,
    /// First window with a non-unknown class: its close minus `t_ref`.
    pub warmup_ns: Option<u64>,
    /// Observed time after the first non-unknown decision (to the last window close).
    pub classified_ns: u64,
    pub changes_after_warmup: usize,
    pub phases: Vec<PhaseEval>,
}

/// Index of the phase in force at `t` (phase 0 also covers times before `t_0`).
fn phase_at(phases: &[(u64, u8)], t: u64) -> usize {
    phases.iter().rposition(|p| p.0 < t).unwrap_or(0)
}

pub fn dynamics(t: &EvTask) -> TaskDyn {
    let ph = &t.truth.phases;
    let w = &t.wins;
    let first_cls = w.iter().position(|x| x.pred != C_UNKNOWN);
    let mut d = TaskDyn {
        variant: t.variant.clone(),
        file: t.file.clone(),
        tid: t.tid,
        role: t.role.clone(),
        windows: w.len(),
        warmup_ns: first_cls.map(|i| w[i].e.saturating_sub(t.t_ref)),
        classified_ns: first_cls.map_or(0, |i| w.last().map_or(0, |l| l.e) - w[i].e),
        changes_after_warmup: 0,
        phases: Vec::new(),
    };
    for i in 1..w.len() {
        if w[i].pred != w[i - 1].pred && w[i - 1].pred != C_UNKNOWN {
            d.changes_after_warmup += 1;
        }
    }
    // window index ranges per phase, by window close
    let mut by_phase: Vec<Vec<usize>> = vec![Vec::new(); ph.len()];
    for (i, x) in w.iter().enumerate() {
        by_phase[phase_at(ph, x.e)].push(i);
    }
    // close of window i+1 (end of the decision taken at window i)
    let until = |i: usize| w.get(i + 1).map_or(w[i].e, |n| n.e);
    for (pi, idx) in by_phase.iter().enumerate() {
        let target = ph[pi].1;
        let prev = if pi == 0 { None } else { Some(ph[pi - 1].1) };
        let mut pe = PhaseEval {
            index: pi,
            t_ns: ph[pi].0,
            from: prev.map(|c| CLASSES[c as usize]),
            to: CLASSES[target as usize],
            phase_len_ns: ph.get(pi + 1).map(|n| n.0 - ph[pi].0),
            delay_ns: None,
            held: pi > 0
                && idx
                    .first()
                    .is_some_and(|&i| i > 0 && w[i - 1].pred == target),
            intermediate: Vec::new(),
            relapses: Vec::new(),
            unjustified_changes: 0,
            changes: 0,
        };
        let t0 = if pi == 0 { t.t_ref } else { ph[pi].0 };
        let mut reached = false;
        let mut cur: Option<Run> = None;
        let flush = |cur: &mut Option<Run>, reached: bool, pe: &mut PhaseEval| {
            if let Some(r) = cur.take() {
                if reached {
                    pe.relapses.push(r);
                } else {
                    pe.intermediate.push(r);
                }
            }
        };
        for &i in idx {
            let c = w[i].pred;
            if i > 0 && c != w[i - 1].pred && w[i - 1].pred != C_UNKNOWN {
                pe.changes += 1;
                if !(c == target && !reached) {
                    pe.unjustified_changes += 1;
                }
            }
            if c == target {
                flush(&mut cur, reached, &mut pe);
                if !reached {
                    reached = true;
                    pe.delay_ns = Some(w[i].e.saturating_sub(t0));
                }
                continue;
            }
            let off = if reached {
                true
            } else {
                c != C_UNKNOWN && Some(c) != prev
            };
            if !off {
                flush(&mut cur, reached, &mut pe);
                continue;
            }
            let name = CLASSES[c as usize];
            match &mut cur {
                Some(r) if r.class == name => {
                    r.windows += 1;
                    r.dur_ns += until(i) - w[i].e;
                }
                _ => {
                    flush(&mut cur, reached, &mut pe);
                    cur = Some(Run {
                        class: name,
                        dur_ns: until(i) - w[i].e,
                        windows: 1,
                    });
                }
            }
        }
        flush(&mut cur, reached, &mut pe);
        d.phases.push(pe);
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::C_MIXED;

    const MS: u64 = 1_000_000;

    #[test]
    fn truth_majority() {
        let t = Truth {
            phases: vec![(1000 * MS, C_CPU), (2000 * MS, C_INTERACTIVE)],
        };
        assert_eq!(t.of_window(900 * MS, 1000 * MS), None);
        assert_eq!(t.of_window(950 * MS, 1060 * MS), Some(C_CPU));
        assert_eq!(t.of_window(980 * MS, 1010 * MS), None);
        assert_eq!(t.of_window(1960 * MS, 2100 * MS), Some(C_INTERACTIVE));
        assert_eq!(t.of_window(1000 * MS, 2010 * MS), Some(C_CPU));
        assert_eq!(t.of_window(5000 * MS, 5000 * MS), Some(C_INTERACTIVE));
    }

    fn task(phases: Vec<(u64, u8)>, preds: &[u8]) -> EvTask {
        let truth = Truth { phases };
        let wins = preds
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let s = i as u64 * 100 * MS;
                EvWin {
                    s,
                    e: s + 100 * MS,
                    pred: p,
                    truth: truth.of_window(s, s + 100 * MS),
                }
            })
            .collect();
        EvTask {
            variant: "v".into(),
            kind: "mixed".into(),
            file: "f".into(),
            tid: 1,
            role: "worker".into(),
            t_ref: truth.phases[0].0,
            truth,
            wins,
        }
    }

    #[test]
    fn dynamics_delay_intermediate_relapse() {
        const U: u8 = C_UNKNOWN;
        const C: u8 = C_CPU;
        const I: u8 = C_INTERACTIVE;
        const M: u8 = C_MIXED;
        // phases: cpu from 0, interactive from 1000 ms
        // windows close at 100, 200, ...
        let preds = [U, U, C, C, C, C, C, C, C, C, C, M, M, I, I, M, I, I, I, I];
        let t = task(vec![(0, C), (1000 * MS, I)], &preds);
        let d = dynamics(&t);
        assert_eq!(d.warmup_ns, Some(300 * MS));
        assert_eq!(d.phases[0].delay_ns, Some(300 * MS));
        assert_eq!(d.phases[0].unjustified_changes, 0);
        assert!(!d.phases[1].held);
        let p1 = &d.phases[1];
        // first I window: index 13, closes at 1400 ms
        assert_eq!(p1.delay_ns, Some(400 * MS));
        assert_eq!(p1.intermediate.len(), 1);
        assert_eq!(p1.intermediate[0].class, "mixed");
        assert_eq!(p1.intermediate[0].windows, 2);
        assert_eq!(p1.intermediate[0].dur_ns, 200 * MS);
        assert_eq!(p1.relapses.len(), 1);
        assert_eq!(p1.relapses[0].dur_ns, 100 * MS);
        // changes: C->M (unjustified), M->I (justified), I->M, M->I (both unjustified)
        assert_eq!((p1.changes, p1.unjustified_changes), (4, 3));
        assert_eq!(d.changes_after_warmup, 4);
        let mut m = Confusion::default();
        t.wins.iter().for_each(|w| m.add(w));
        let s = scores(&m);
        assert_eq!(s.unknown_windows, 2);
        assert_eq!(s.windows, 20);
        // correct: C idx 2..9 (8) + I idx 13,14,16..19 (6) = 14; idx 10 is cpu-truth? no:
        // window 10 = [1000,1100) interactive truth, predicted C -> wrong
        assert_eq!(s.accuracy, Some(14.0 / 18.0));
    }

    #[test]
    fn missed_phase() {
        let t = task(
            vec![(0, C_CPU), (500 * MS, C_INTERACTIVE), (1000 * MS, C_CPU)],
            &[2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2],
        );
        let d = dynamics(&t);
        assert_eq!(d.phases[1].delay_ns, None);
        assert_eq!(d.phases[2].delay_ns, Some(100 * MS));
        assert!(d.phases[2].held, "cpu never left: not a reaction");
        assert!(d.phases[1].intermediate.is_empty());
    }

    #[test]
    fn steady_expected() {
        assert_eq!(expected_steady("io-pipe"), Some(C_INTERACTIVE));
        assert_eq!(expected_steady("io-disk"), Some(C_SLEEPY));
        assert_eq!(expected_steady("mixed"), None);
    }
}

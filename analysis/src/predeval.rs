//! Burst predictor evaluation (ADR 0011, `docs/phase-05-predeval.md`).
//!
//! The BPF observer scores three per-task predictors of the next CPU burst (EWMA with
//! alpha = 250 and 500 permille, and alpha = 1000, i.e. "last value") against every
//! completed burst, using the prediction made *before* the burst was observed (no
//! leakage). Each `aegis.taskwin/v2` window carries the sums of those scores in its
//! `pred` object; this module adds them up per task, per workload and overall.
//!
//! Only sums are exported, so the metrics are ratios of sums: MAE = sum|err| / n,
//! MAE% = sum|err| / sum(actual), MAPE = sum(capped ape) / n. Per-burst distributions
//! (percentiles) and any baseline needing per-burst values (e.g. a class-mean
//! predictor) cannot be computed from these files.

use crate::input::{Synth, SynthThread, Taskwin, Window, group_by_task};
use serde::Serialize;
use std::collections::BTreeMap;

/// Alphas (permille) of the three predictors, in the order of the `pred` arrays.
pub const ALPHAS_PM: [u64; 3] = [250, 500, 1000];
/// Short names, same order.
pub const NAMES: [&str; 3] = ["ewma250", "ewma500", "last"];
/// Per-burst cap of the relative error, permille (10x).
pub const APE_CAP_PM: u64 = 10_000;

/// Sums of the `pred` objects of a set of windows.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PredAgg {
    /// Windows seen (with or without a `pred` object).
    pub windows: u64,
    /// Windows that carried a usable `pred` object.
    pub pred_windows: u64,
    /// Windows whose `pred` object was malformed or used other alphas (skipped).
    pub skipped_windows: u64,
    pub n: u64,
    pub actual_ns: u64,
    pub abs_err_ns: [u64; 3],
    pub ape_pm: [u64; 3],
}

/// Why a `pred` object cannot be used, if it cannot.
pub fn pred_problem(w: &Window) -> Option<String> {
    let p = w.pred.as_ref()?;
    if p.abs_err_ns.len() != 3 || p.ape_pm.len() != 3 {
        return Some(format!(
            "pred arrays have {}/{} entries, expected 3",
            p.abs_err_ns.len(),
            p.ape_pm.len()
        ));
    }
    if !p.alphas_pm.is_empty() && p.alphas_pm != ALPHAS_PM {
        return Some(format!(
            "pred.alphas_pm = {:?}, this analysis expects {ALPHAS_PM:?}",
            p.alphas_pm
        ));
    }
    if p.ape_pm.iter().any(|&a| a > APE_CAP_PM.saturating_mul(p.n)) {
        return Some(format!(
            "pred.ape_pm {:?} exceeds {APE_CAP_PM} x n = {}",
            p.ape_pm, p.n
        ));
    }
    None
}

impl PredAgg {
    /// Adds one window. Returns a description of the problem if its `pred` object was
    /// present but unusable (the window then counts in `skipped_windows`).
    pub fn add_window(&mut self, w: &Window) -> Option<String> {
        self.windows += 1;
        let p = w.pred.as_ref()?;
        if let Some(e) = pred_problem(w) {
            self.skipped_windows += 1;
            return Some(e);
        }
        self.pred_windows += 1;
        self.n += p.n;
        self.actual_ns += p.actual_ns;
        for i in 0..3 {
            self.abs_err_ns[i] += p.abs_err_ns[i];
            self.ape_pm[i] += p.ape_pm[i];
        }
        None
    }

    pub fn merge(&mut self, o: &PredAgg) {
        self.windows += o.windows;
        self.pred_windows += o.pred_windows;
        self.skipped_windows += o.skipped_windows;
        self.n += o.n;
        self.actual_ns += o.actual_ns;
        for i in 0..3 {
            self.abs_err_ns[i] += o.abs_err_ns[i];
            self.ape_pm[i] += o.ape_pm[i];
        }
    }

    pub fn summary(&self) -> PredSummary {
        let status = if self.pred_windows == 0 {
            Status::NoPredictorData
        } else if self.n == 0 {
            Status::NoScoredBursts
        } else {
            Status::Ok
        };
        let ok = status == Status::Ok;
        let n = self.n as f64;
        let predictors = (0..3)
            .map(|i| PredictorScore {
                name: NAMES[i],
                alpha_pm: ALPHAS_PM[i],
                mae_ns: ok.then(|| self.abs_err_ns[i] as f64 / n),
                mae_pct_of_mean: (ok && self.actual_ns > 0)
                    .then(|| 100.0 * self.abs_err_ns[i] as f64 / self.actual_ns as f64),
                mape_pct: ok.then(|| self.ape_pm[i] as f64 / n / 10.0),
            })
            .collect();
        PredSummary {
            status,
            windows: self.windows,
            pred_windows: self.pred_windows,
            skipped_windows: self.skipped_windows,
            n: self.n,
            mean_burst_ns: ok.then(|| self.actual_ns as f64 / n),
            predictors,
            best_mae: if ok { best(&self.abs_err_ns) } else { None },
            best_mape: if ok { best(&self.ape_pm) } else { None },
        }
    }
}

/// Name(s) of the predictor(s) with the smallest sum; exact ties joined with `=`.
/// The three sums are over the same bursts, so comparing sums is comparing means.
fn best(sums: &[u64; 3]) -> Option<String> {
    let m = *sums.iter().min()?;
    Some(
        (0..3)
            .filter(|&i| sums[i] == m)
            .map(|i| NAMES[i])
            .collect::<Vec<_>>()
            .join("="),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// No window with a `pred` object (file older than ADR 0011).
    NoPredictorData,
    /// `pred` objects present but zero scored bursts.
    NoScoredBursts,
    Ok,
}

impl Status {
    pub fn text(self) -> &'static str {
        match self {
            Status::NoPredictorData => "no predictor data",
            Status::NoScoredBursts => "no scored bursts",
            Status::Ok => "ok",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PredictorScore {
    pub name: &'static str,
    pub alpha_pm: u64,
    /// Mean absolute error per scored burst.
    pub mae_ns: Option<f64>,
    /// sum|err| / sum(actual), in percent (MAE relative to the mean burst).
    pub mae_pct_of_mean: Option<f64>,
    /// Mean of the per-burst capped relative errors, in percent (cap 1000 %).
    pub mape_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PredSummary {
    pub status: Status,
    pub windows: u64,
    pub pred_windows: u64,
    pub skipped_windows: u64,
    pub n: u64,
    pub mean_burst_ns: Option<f64>,
    pub predictors: Vec<PredictorScore>,
    pub best_mae: Option<String>,
    pub best_mape: Option<String>,
}

/// Workload label of an unlabeled task.
pub const OTHER: &str = "other";

/// One task of one file.
#[derive(Debug, Clone, Serialize)]
pub struct PredTask {
    pub file: String,
    pub pid: i64,
    pub tgid: i64,
    pub start_time_ns: u64,
    pub comm: String,
    /// Synth label (or kind) for worker/ping/pong threads, `label/role` for other synth
    /// threads (io-pipe feeder), `other` for threads absent from every synth file.
    pub workload: String,
    pub role: String,
    pub agg: PredAgg,
}

impl PredTask {
    /// A thread listed in a synth file (any role).
    pub fn labeled(&self) -> bool {
        self.workload != OTHER
    }
}

fn synth_threads(synths: &[Synth]) -> BTreeMap<(i64, i64), (&Synth, &SynthThread)> {
    let mut m = BTreeMap::new();
    for s in synths {
        for t in &s.threads {
            m.insert((s.pid, t.tid), (s, t));
        }
    }
    m
}

fn find_thread<'a>(
    m: &BTreeMap<(i64, i64), (&'a Synth, &'a SynthThread)>,
    tgid: i64,
    tid: i64,
) -> Option<(&'a Synth, &'a SynthThread)> {
    // A synth file with pid 0 (unknown) matches any tgid, as in `tasks::synth_labels`.
    m.get(&(tgid, tid)).or_else(|| m.get(&(0, tid))).copied()
}

fn variant(s: &Synth) -> String {
    if s.label.is_empty() {
        s.kind.clone()
    } else {
        s.label.clone()
    }
}

/// Per-task aggregates of one taskwin file. Problems are pushed to `warnings` (at most
/// three detailed messages per file, then a count).
pub fn tasks_from_file(
    file: &str,
    tw: &Taskwin,
    synths: &[Synth],
    warnings: &mut Vec<String>,
) -> Vec<PredTask> {
    let threads = synth_threads(synths);
    let mut out = Vec::new();
    let mut problems = 0usize;
    for (id, wins) in group_by_task(&tw.windows) {
        let mut agg = PredAgg::default();
        for w in &wins {
            if let Some(e) = agg.add_window(w) {
                problems += 1;
                if problems <= 3 {
                    warnings.push(format!(
                        "{file}: pid {} window [{}, {}]: {e}; window skipped",
                        w.pid, w.win_start_ns, w.win_end_ns
                    ));
                }
            }
        }
        let comm = wins
            .iter()
            .rev()
            .find(|w| !w.comm.is_empty())
            .map_or(String::new(), |w| w.comm.clone());
        let (workload, role) = match find_thread(&threads, id.tgid, id.pid) {
            Some((s, t)) if matches!(t.role.as_str(), "worker" | "ping" | "pong") => {
                (variant(s), t.role.clone())
            }
            Some((s, t)) => (format!("{}/{}", variant(s), t.role), t.role.clone()),
            None => (OTHER.to_string(), String::new()),
        };
        out.push(PredTask {
            file: file.to_string(),
            pid: id.pid,
            tgid: id.tgid,
            start_time_ns: id.start_time_ns,
            comm,
            workload,
            role,
            agg,
        });
    }
    if problems > 3 {
        warnings.push(format!(
            "{file}: {problems} window(s) with an unusable pred object skipped in total"
        ));
    }
    out
}

/// Aggregates per workload label (sorted by name) and overall.
pub fn by_workload(tasks: &[PredTask]) -> (BTreeMap<String, (usize, PredAgg)>, PredAgg) {
    let mut m: BTreeMap<String, (usize, PredAgg)> = BTreeMap::new();
    let mut all = PredAgg::default();
    for t in tasks {
        let e = m.entry(t.workload.clone()).or_default();
        e.0 += 1;
        e.1.merge(&t.agg);
        all.merge(&t.agg);
    }
    (m, all)
}

// ---------------------------------------------------------------------------
// Per-window series of one thread
// ---------------------------------------------------------------------------

/// One window of the `--series` output.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SeriesPoint {
    pub file: String,
    pub pid: i64,
    pub tgid: i64,
    pub start_time_ns: u64,
    pub win_start_ns: u64,
    pub win_end_ns: u64,
    /// Window start relative to the first window of the task, ms.
    pub t_ms: f64,
    /// True phase (mixed synth threads): phase at window start, `a>b` if it changes
    /// inside the window.
    pub phase: Option<String>,
    pub has_pred: bool,
    /// Scored bursts in the window.
    pub n: u64,
    /// pred.actual_ns / pred.n.
    pub observed_mean_ns: Option<f64>,
    /// Alpha-500 prediction at the start of the window (previous window's
    /// `pred.burst_ns`; `None` for the first window or if not yet initialised).
    pub pred_before_ns: Option<u64>,
    /// Alpha-500 prediction at the end of the window (`pred.burst_ns`).
    pub pred_after_ns: Option<u64>,
    /// Per predictor, mean absolute error over the window's scored bursts.
    pub mae_ns: [Option<f64>; 3],
}

fn phase_label(t: &SynthThread, s: u64, e: u64) -> Option<String> {
    if t.phase_changes.is_empty() {
        return None;
    }
    let at = |x: u64| {
        t.phase_changes
            .iter()
            .rev()
            .find(|p| p.t_ns <= x)
            .map_or("-", |p| p.phase.as_str())
    };
    let mut label = at(s).to_string();
    for p in t.phase_changes.iter().filter(|p| p.t_ns > s && p.t_ns < e) {
        label.push('>');
        label.push_str(&p.phase);
    }
    Some(label)
}

/// Per-window predictor trace of thread `tid` in one file (every task identity with
/// that pid, e.g. after pid reuse, in task order).
pub fn series(file: &str, tw: &Taskwin, tid: i64, synths: &[Synth]) -> Vec<SeriesPoint> {
    let threads = synth_threads(synths);
    let mut out = Vec::new();
    for (id, wins) in group_by_task(&tw.windows) {
        if id.pid != tid {
            continue;
        }
        let st = find_thread(&threads, id.tgid, id.pid).map(|(_, t)| t);
        let t0 = wins.first().map_or(0, |w| w.win_start_ns);
        let mut prev: Option<u64> = None;
        for w in &wins {
            let usable = w.pred.is_some() && pred_problem(w).is_none();
            let p = w.pred.as_ref().filter(|_| usable);
            let n = p.map_or(0, |p| p.n);
            let after = p.map(|p| p.burst_ns).filter(|&b| b > 0);
            out.push(SeriesPoint {
                file: file.to_string(),
                pid: id.pid,
                tgid: id.tgid,
                start_time_ns: id.start_time_ns,
                win_start_ns: w.win_start_ns,
                win_end_ns: w.win_end_ns,
                t_ms: w.win_start_ns.saturating_sub(t0) as f64 / 1e6,
                phase: st.and_then(|t| phase_label(t, w.win_start_ns, w.win_end_ns)),
                has_pred: usable,
                n,
                observed_mean_ns: p
                    .filter(|p| p.n > 0)
                    .map(|p| p.actual_ns as f64 / p.n as f64),
                pred_before_ns: prev,
                pred_after_ns: after,
                mae_ns: std::array::from_fn(|i| {
                    p.filter(|p| p.n > 0)
                        .map(|p| p.abs_err_ns[i] as f64 / p.n as f64)
                }),
            });
            prev = after;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::PredRec;

    fn pw(pid: i64, s: u64, n: u64, actual: u64, abs: [u64; 3], ape: [u64; 3], b: u64) -> Window {
        Window {
            pid,
            tgid: 100,
            start_time_ns: 1,
            comm: format!("t{pid}"),
            win_start_ns: s,
            win_end_ns: s + 100,
            pred: Some(PredRec {
                alphas_pm: vec![250, 500, 1000],
                n,
                actual_ns: actual,
                abs_err_ns: abs.to_vec(),
                ape_pm: ape.to_vec(),
                burst_ns: b,
            }),
            ..Default::default()
        }
    }

    fn tw(windows: Vec<Window>) -> Taskwin {
        Taskwin {
            windows,
            ..Default::default()
        }
    }

    fn close(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-9)
    }

    #[test]
    fn ratios_of_sums_and_best_predictor() {
        let t = tw(vec![
            pw(
                1,
                0,
                4,
                400_000,
                [40_000, 20_000, 10_000],
                [400, 200, 100],
                100_000,
            ),
            pw(
                1,
                100,
                6,
                1_200_000,
                [300_000, 200_000, 150_000],
                [1500, 1000, 750],
                190_000,
            ),
        ]);
        let mut w = Vec::new();
        let tasks = tasks_from_file("f", &t, &[], &mut w);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].workload, OTHER);
        let s = tasks[0].agg.summary();
        assert_eq!(s.status, Status::Ok);
        assert_eq!(s.n, 10);
        assert!(close(s.mean_burst_ns, 160_000.0));
        assert!(close(s.predictors[0].mae_ns, 34_000.0));
        assert!(close(s.predictors[2].mae_ns, 16_000.0));
        assert!(close(s.predictors[0].mae_pct_of_mean, 21.25));
        assert!(close(s.predictors[1].mae_pct_of_mean, 13.75));
        assert!(close(s.predictors[0].mape_pct, 19.0));
        assert!(close(s.predictors[2].mape_pct, 8.5));
        assert_eq!(s.best_mae.as_deref(), Some("last"));
        assert_eq!(s.best_mape.as_deref(), Some("last"));
    }

    #[test]
    fn mae_and_mape_can_disagree_and_ties_are_reported() {
        let mut a = PredAgg::default();
        a.add_window(&pw(1, 0, 10, 1000, [100, 200, 300], [900, 500, 900], 1));
        let s = a.summary();
        assert_eq!(s.best_mae.as_deref(), Some("ewma250"));
        assert_eq!(s.best_mape.as_deref(), Some("ewma500"));
        let mut b = PredAgg::default();
        b.add_window(&pw(1, 0, 10, 1000, [100, 300, 100], [5, 5, 5], 1));
        let s = b.summary();
        assert_eq!(s.best_mae.as_deref(), Some("ewma250=last"));
        assert_eq!(s.best_mape.as_deref(), Some("ewma250=ewma500=last"));
    }

    #[test]
    fn missing_or_empty_pred_is_reported_not_zero() {
        let old = Window {
            pid: 2,
            win_end_ns: 100,
            ..Default::default()
        };
        let mut a = PredAgg::default();
        assert!(a.add_window(&old).is_none());
        let s = a.summary();
        assert_eq!(s.status, Status::NoPredictorData);
        assert_eq!(s.windows, 1);
        assert!(s.mean_burst_ns.is_none() && s.best_mae.is_none());
        assert!(s.predictors.iter().all(|p| p.mae_ns.is_none()));

        let mut b = PredAgg::default();
        b.add_window(&pw(3, 0, 0, 0, [0; 3], [0; 3], 0));
        assert_eq!(b.summary().status, Status::NoScoredBursts);
        assert!(b.summary().predictors[1].mape_pct.is_none());
    }

    #[test]
    fn malformed_pred_is_skipped_with_a_warning() {
        let mut bad = pw(4, 0, 1, 10, [1, 2, 3], [1, 2, 3], 10);
        bad.pred.as_mut().unwrap().abs_err_ns.pop();
        let mut other_alphas = pw(4, 100, 1, 10, [1, 2, 3], [1, 2, 3], 10);
        other_alphas.pred.as_mut().unwrap().alphas_pm = vec![125, 500, 1000];
        let mut over_cap = pw(4, 200, 1, 10, [1, 2, 3], [10_001, 2, 3], 10);
        over_cap.pred.as_mut().unwrap().n = 1;
        let good = pw(4, 300, 2, 20, [2, 4, 6], [10, 20, 30], 10);
        let mut w = Vec::new();
        let tasks = tasks_from_file(
            "f",
            &tw(vec![bad, other_alphas, over_cap, good]),
            &[],
            &mut w,
        );
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w[0].contains("expected 3"), "{w:?}");
        assert!(w[1].contains("alphas_pm"), "{w:?}");
        assert!(w[2].contains("exceeds"), "{w:?}");
        let a = &tasks[0].agg;
        assert_eq!(
            (a.windows, a.pred_windows, a.skipped_windows, a.n),
            (4, 1, 3, 2)
        );
    }

    #[test]
    fn labels_from_synth_and_workload_totals() {
        let synth: Synth = serde_json::from_str(
            r#"{"schema":"aegis.synth/v1","kind":"io-pipe","label":"io","pid":100,
                "threads":[{"index":0,"role":"worker","tid":1},
                           {"index":1,"role":"feeder","tid":2}]}"#,
        )
        .unwrap();
        let t = tw(vec![
            pw(1, 0, 2, 200, [20, 10, 30], [200, 100, 300], 100),
            pw(2, 0, 3, 30, [3, 3, 3], [100, 100, 100], 10),
            Window {
                tgid: 999,
                pid: 3,
                ..pw(3, 0, 5, 50, [5, 5, 5], [50, 50, 50], 10)
            },
        ]);
        let mut w = Vec::new();
        let tasks = tasks_from_file("f", &t, std::slice::from_ref(&synth), &mut w);
        let wl: Vec<&str> = tasks.iter().map(|t| t.workload.as_str()).collect();
        assert_eq!(wl, ["io", "io/feeder", "other"]);
        assert!(tasks[0].labeled() && tasks[1].labeled() && !tasks[2].labeled());
        let (m, all) = by_workload(&tasks);
        assert_eq!(m["io"].0, 1);
        assert_eq!(m["io"].1.n, 2);
        assert_eq!(all.n, 10);
        assert_eq!(all.abs_err_ns, [28, 18, 38]);
    }

    #[test]
    fn series_uses_previous_window_prediction_and_phases() {
        let synth: Synth = serde_json::from_str(
            r#"{"kind":"mixed","label":"mixed","pid":100,"threads":[{"index":0,"role":"worker",
                "tid":1,"phase_changes":[{"t_ns":0,"phase":"cpu-burn"},
                                         {"t_ns":150,"phase":"interactive"}]}]}"#,
        )
        .unwrap();
        let old = Window {
            pid: 1,
            tgid: 100,
            start_time_ns: 1,
            win_start_ns: 200,
            win_end_ns: 300,
            ..Default::default()
        };
        let t = tw(vec![
            pw(1, 0, 0, 0, [0; 3], [0; 3], 5_000_000),
            pw(
                1,
                100,
                4,
                800_000,
                [400_000, 300_000, 100_000],
                [9, 9, 9],
                2_000_000,
            ),
            old,
            pw(2, 0, 1, 1, [1; 3], [1; 3], 1),
        ]);
        let s = series("f", &t, 1, std::slice::from_ref(&synth));
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].pred_before_ns, None);
        assert_eq!(s[0].pred_after_ns, Some(5_000_000));
        assert_eq!(s[0].observed_mean_ns, None);
        assert_eq!(s[0].phase.as_deref(), Some("cpu-burn"));
        assert_eq!(s[1].pred_before_ns, Some(5_000_000));
        assert_eq!(s[1].observed_mean_ns, Some(200_000.0));
        assert_eq!(s[1].mae_ns[2], Some(25_000.0));
        assert_eq!(s[1].phase.as_deref(), Some("cpu-burn>interactive"));
        assert!((s[1].t_ms - 100e-6).abs() < 1e-12);
        assert!(!s[2].has_pred);
        assert_eq!(s[2].pred_before_ns, Some(2_000_000));
        assert_eq!(s[2].pred_after_ns, None);
        assert_eq!(s[2].phase.as_deref(), Some("interactive"));
    }
}

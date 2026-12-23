//! Cross-check of BPF window counters against procfs (`procstat-sampler`).
//!
//! For each tid seen by the sampler:
//! 1. pick the taskwin task with `pid == tid` (and `tgid == procstat pid` when known);
//!    if several identities exist (pid reuse) the one with the largest time overlap wins;
//! 2. comparison span `[ta, tb]` = first and last procstat samples of the tid that fall
//!    inside the BPF coverage `[first win_start, last win_end]`;
//! 3. procfs value = counter(tb) - counter(ta) (cumulative counters);
//! 4. BPF value = sum over windows of `counter * overlap(window, [ta, tb]) / duration`
//!    (uniform pro-rating of the two edge windows; `edge_fraction` reports how much of
//!    the BPF value comes from partially covered windows, i.e. the part that is
//!    approximate);
//! 5. relative error `(bpf - procfs) / procfs`, flagged when `|err| > tolerance` and the
//!    larger value is above a floor (tiny counts make percentages meaningless);
//!    not judged (`edge`) when more than `max_edge` of the BPF value comes from
//!    pro-rated edge windows: a long window (sleeping task) makes uniform pro-rating
//!    meaningless.
//!
//! Pairs compared: `cpu_ns`/schedstat sum_exec_runtime, `rq_wait_ns`/schedstat run_delay,
//! `preempt_vol`/voluntary_ctxt_switches, `preempt_invol`/nonvoluntary_ctxt_switches,
//! `switch_in`/schedstat pcount.

use crate::input::{ProcTask, Procstat, Taskwin, Window, group_by_task};
use serde::Serialize;

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub tolerance: f64,
    pub min_ns: f64,
    pub min_count: f64,
    pub max_edge: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            tolerance: 0.05,
            min_ns: 1e6,
            min_count: 20.0,
            max_edge: 0.2,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MetricCheck {
    pub bpf_field: &'static str,
    pub procfs_field: &'static str,
    pub bpf: f64,
    pub procfs: f64,
    pub rel_err: Option<f64>,
    pub edge_fraction: Option<f64>,
    /// `ok`, `FLAG`, `small` (below the floor) or `edge` (mostly pro-rated): the
    /// last two are not judged.
    pub status: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct TidCheck {
    pub tid: i64,
    pub comm: String,
    pub bpf_identity: Option<(i64, i64, u64)>,
    pub span_start_ns: Option<u64>,
    pub span_end_ns: Option<u64>,
    pub note: Option<String>,
    pub metrics: Vec<MetricCheck>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Crosscheck {
    pub tolerance: f64,
    pub min_ns: f64,
    pub min_count: f64,
    pub max_edge: f64,
    pub tids: Vec<TidCheck>,
    pub compared: usize,
    pub flagged: usize,
}

type Getter = fn(&Window) -> u64;
type PGetter = fn(&ProcTask) -> u64;

const PAIRS: [(&str, &str, Getter, PGetter, bool); 5] = [
    (
        "cpu_ns",
        "schedstat.cpu_ns",
        |w| w.cpu_ns,
        |p| p.cpu_ns,
        true,
    ),
    (
        "rq_wait_ns",
        "schedstat.rq_wait_ns",
        |w| w.rq_wait_ns,
        |p| p.rq_wait_ns,
        true,
    ),
    (
        "preempt_vol",
        "status.voluntary_ctxt_switches",
        |w| w.preempt_vol,
        |p| p.vol_cs,
        false,
    ),
    (
        "preempt_invol",
        "status.nonvoluntary_ctxt_switches",
        |w| w.preempt_invol,
        |p| p.invol_cs,
        false,
    ),
    (
        "switch_in",
        "schedstat.timeslices",
        |w| w.switch_in,
        |p| p.timeslices,
        false,
    ),
];

fn overlap(a0: u64, a1: u64, b0: u64, b1: u64) -> u64 {
    a1.min(b1).saturating_sub(a0.max(b0))
}

/// Pro-rated sum of `get` over windows for `[ta, tb]`: (value, part from edge windows).
fn prorate(wins: &[&Window], ta: u64, tb: u64, get: Getter) -> (f64, f64) {
    let (mut total, mut edge) = (0.0, 0.0);
    for w in wins {
        let d = w.dur_ns();
        let v = get(w) as f64;
        if d == 0 {
            if w.win_start_ns >= ta && w.win_start_ns <= tb {
                total += v;
            }
            continue;
        }
        let ov = overlap(w.win_start_ns, w.win_end_ns, ta, tb);
        if ov == 0 {
            continue;
        }
        let part = v * ov as f64 / d as f64;
        total += part;
        if ov < d {
            edge += part;
        }
    }
    (total, edge)
}

pub fn crosscheck(tw: &Taskwin, ps: &Procstat, opt: Options) -> Crosscheck {
    let groups = group_by_task(&tw.windows);
    let mut tids = Vec::new();
    let (mut compared, mut flagged) = (0, 0);
    for (tid, series) in ps.series() {
        let comm = series
            .last()
            .map(|(_, t)| t.comm.clone())
            .unwrap_or_default();
        let mut tc = TidCheck {
            tid,
            comm,
            bpf_identity: None,
            span_start_ns: None,
            span_end_ns: None,
            note: None,
            metrics: Vec::new(),
        };
        let (p_first, p_last) = (series[0].0, series[series.len() - 1].0);
        let candidates: Vec<_> = groups
            .iter()
            .filter(|(id, _)| id.pid == tid && ps.pid.is_none_or(|p| p == id.tgid))
            .map(|(id, w)| {
                let lo = w.iter().map(|x| x.win_start_ns).min().unwrap_or(0);
                let hi = w.iter().map(|x| x.win_end_ns).max().unwrap_or(0);
                (id, w, lo, hi, overlap(lo, hi, p_first, p_last))
            })
            .collect();
        let Some(&(id, wins, lo, hi, _)) = candidates.iter().max_by_key(|c| c.4) else {
            tc.note = Some("no BPF windows for this tid".into());
            tids.push(tc);
            continue;
        };
        if candidates.len() > 1 {
            tc.note = Some(format!(
                "{} BPF identities share this tid (pid reuse); kept the best-overlapping one",
                candidates.len()
            ));
        }
        tc.bpf_identity = Some((id.pid, id.tgid, id.start_time_ns));
        let inside: Vec<&(u64, ProcTask)> = series
            .iter()
            .filter(|(t, _)| *t >= lo && *t <= hi)
            .collect();
        if inside.len() < 2 {
            tc.note = Some("fewer than 2 procstat samples inside the BPF coverage".into());
            tids.push(tc);
            continue;
        }
        let (ta, pa) = inside[0];
        let (tb, pb) = inside[inside.len() - 1];
        tc.span_start_ns = Some(*ta);
        tc.span_end_ns = Some(*tb);
        for (bf, pf, get, pget, is_time) in PAIRS {
            let (bpf, edge) = prorate(wins, *ta, *tb, get);
            let procfs = pget(pb).saturating_sub(pget(pa)) as f64;
            let floor = if is_time { opt.min_ns } else { opt.min_count };
            let rel_err = if procfs > 0.0 {
                Some((bpf - procfs) / procfs)
            } else {
                None
            };
            let edge_fraction = if bpf > 0.0 { Some(edge / bpf) } else { None };
            let status = if bpf.max(procfs) < floor {
                "small"
            } else if edge_fraction.is_some_and(|e| e > opt.max_edge) {
                "edge"
            } else {
                compared += 1;
                if rel_err.is_none_or(|e| e.abs() > opt.tolerance) {
                    flagged += 1;
                    "FLAG"
                } else {
                    "ok"
                }
            };
            tc.metrics.push(MetricCheck {
                bpf_field: bf,
                procfs_field: pf,
                bpf,
                procfs,
                rel_err,
                edge_fraction,
                status,
            });
        }
        tids.push(tc);
    }
    Crosscheck {
        tolerance: opt.tolerance,
        min_ns: opt.min_ns,
        min_count: opt.min_count,
        max_edge: opt.max_edge,
        tids,
        compared,
        flagged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prorating_edges() {
        let w1 = Window {
            win_start_ns: 0,
            win_end_ns: 100,
            cpu_ns: 50,
            ..Default::default()
        };
        let w2 = Window {
            win_start_ns: 100,
            win_end_ns: 200,
            cpu_ns: 100,
            ..Default::default()
        };
        // [50, 150]: half of w1 (25) + half of w2 (50).
        let (v, e) = prorate(&[&w1, &w2], 50, 150, |w| w.cpu_ns);
        assert_eq!(v, 75.0);
        assert_eq!(e, 75.0);
        let (v, e) = prorate(&[&w1, &w2], 0, 200, |w| w.cpu_ns);
        assert_eq!((v, e), (150.0, 0.0));
    }
}

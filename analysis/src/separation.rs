//! Do the per-window metric distributions of labeled workload kinds separate?
//!
//! Method (deliberately simple, see `docs/phase-02-analysis.md`):
//! - population of a kind = every window (duration >= `min_window_ns`) of every task
//!   labeled with that kind and a workload role (`worker`, `ping`, `pong`);
//! - per metric and kind: p10, p50, p90 of the per-window values (type-7 percentiles);
//! - a pair (A, B) is **separated on a metric** when the [p10, p90] ranges do not
//!   overlap (at least 80 % of each population lies outside the other's central range);
//!   the ratio of medians (larger / smaller) is reported as the effect size;
//! - fewer than `min_n` windows with a defined value on either side gives `n/a`;
//! - pair verdict: separated if at least one metric separates, listing which.

use crate::input::Window;
use crate::tasks::{Label, WINDOW_METRICS, window_metrics};
use crate::util::percentile;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
pub struct Dist {
    pub n: usize,
    pub tasks: usize,
    pub p10: Option<f64>,
    pub p50: Option<f64>,
    pub p90: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Separated,
    Overlap,
    NotApplicable,
}

#[derive(Debug, Clone, Serialize)]
pub struct PairMetric {
    pub metric: &'static str,
    pub outcome: Outcome,
    /// larger median / smaller median; `None` if a median is zero or undefined.
    pub median_ratio: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PairVerdict {
    pub a: String,
    pub b: String,
    pub metrics: Vec<PairMetric>,
    pub separated_on: Vec<&'static str>,
    pub verdict: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Separation {
    pub min_window_ns: u64,
    pub min_n: usize,
    pub windows_excluded_short: usize,
    /// kind -> metric -> distribution
    pub kinds: BTreeMap<String, BTreeMap<&'static str, Dist>>,
    pub pairs: Vec<PairVerdict>,
}

/// `tasks`: (label, windows) for each labeled task.
pub fn separation(tasks: &[(Label, Vec<&Window>)], min_window_ns: u64, min_n: usize) -> Separation {
    // kind -> metric index -> (values, contributing task count)
    let mut vals: BTreeMap<String, Vec<(Vec<f64>, usize)>> = BTreeMap::new();
    let mut excluded = 0usize;
    for (label, wins) in tasks {
        if !label.is_workload_thread() {
            continue;
        }
        let entry = vals
            .entry(label.kind.clone())
            .or_insert_with(|| vec![(Vec::new(), 0); WINDOW_METRICS.len()]);
        let mut contributed = [false; WINDOW_METRICS.len()];
        for w in wins {
            if w.dur_ns() < min_window_ns {
                excluded += 1;
                continue;
            }
            for (i, v) in window_metrics(w).into_iter().enumerate() {
                if let Some(v) = v {
                    entry[i].0.push(v);
                    contributed[i] = true;
                }
            }
        }
        for (i, c) in contributed.iter().enumerate() {
            if *c {
                entry[i].1 += 1;
            }
        }
    }
    let kinds: BTreeMap<String, BTreeMap<&'static str, Dist>> = vals
        .iter()
        .map(|(k, per)| {
            let m = per
                .iter()
                .enumerate()
                .map(|(i, (v, t))| {
                    (
                        WINDOW_METRICS[i].0,
                        Dist {
                            n: v.len(),
                            tasks: *t,
                            p10: percentile(v, 0.1),
                            p50: percentile(v, 0.5),
                            p90: percentile(v, 0.9),
                        },
                    )
                })
                .collect();
            (k.clone(), m)
        })
        .collect();
    let names: Vec<&String> = kinds.keys().collect();
    let mut pairs = Vec::new();
    for (i, a) in names.iter().enumerate() {
        for b in &names[i + 1..] {
            let metrics: Vec<PairMetric> = WINDOW_METRICS
                .iter()
                .map(|(m, _)| compare(m, &kinds[*a][m], &kinds[*b][m], min_n))
                .collect();
            let separated_on: Vec<&'static str> = metrics
                .iter()
                .filter(|m| m.outcome == Outcome::Separated)
                .map(|m| m.metric)
                .collect();
            let applicable = metrics
                .iter()
                .filter(|m| m.outcome != Outcome::NotApplicable)
                .count();
            let verdict = if applicable == 0 {
                "NOT TESTABLE (too few windows)".to_string()
            } else if separated_on.is_empty() {
                format!("NOT SEPARATED (0/{applicable} metrics)")
            } else {
                format!(
                    "SEPARATED on {}/{applicable}: {}",
                    separated_on.len(),
                    separated_on.join(", ")
                )
            };
            pairs.push(PairVerdict {
                a: (*a).clone(),
                b: (*b).clone(),
                metrics,
                separated_on,
                verdict,
            });
        }
    }
    Separation {
        min_window_ns,
        min_n,
        windows_excluded_short: excluded,
        kinds,
        pairs,
    }
}

fn compare(metric: &'static str, a: &Dist, b: &Dist, min_n: usize) -> PairMetric {
    let na = PairMetric {
        metric,
        outcome: Outcome::NotApplicable,
        median_ratio: None,
    };
    if a.n < min_n || b.n < min_n {
        return na;
    }
    let (Some(a10), Some(a50), Some(a90), Some(b10), Some(b50), Some(b90)) =
        (a.p10, a.p50, a.p90, b.p10, b.p50, b.p90)
    else {
        return na;
    };
    let separated = a90 < b10 || b90 < a10;
    let (hi, lo) = if a50 >= b50 { (a50, b50) } else { (b50, a50) };
    PairMetric {
        metric,
        outcome: if separated {
            Outcome::Separated
        } else {
            Outcome::Overlap
        },
        median_ratio: if lo > 0.0 { Some(hi / lo) } else { None },
    }
}

impl PairMetric {
    /// Matrix cell: `SEP x12` / `ovl x1.3` / `n/a`.
    pub fn cell(&self) -> String {
        let r = match self.median_ratio {
            Some(r) if r >= 100.0 => format!("x{r:.0}"),
            Some(r) => format!("x{r:.1}"),
            None => "x-".into(),
        };
        match self.outcome {
            Outcome::Separated => format!("SEP {r}"),
            Outcome::Overlap => format!("ovl {r}"),
            Outcome::NotApplicable => "n/a".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(v: &[f64]) -> Dist {
        Dist {
            n: v.len(),
            tasks: 1,
            p10: percentile(v, 0.1),
            p50: percentile(v, 0.5),
            p90: percentile(v, 0.9),
        }
    }

    #[test]
    fn compare_detects_disjoint_ranges() {
        let a = d(&[1.0, 1.1, 0.9, 1.0, 1.05]);
        let b = d(&[0.03, 0.04, 0.02, 0.05, 0.03]);
        let r = compare("cpu_share", &a, &b, 5);
        assert_eq!(r.outcome, Outcome::Separated);
        assert!((r.median_ratio.unwrap() - 1.0 / 0.03).abs() < 1e-9);
        let c = d(&[0.5, 1.0, 1.5, 0.8, 1.2]);
        assert_eq!(compare("x", &a, &c, 5).outcome, Outcome::Overlap);
        assert_eq!(
            compare("x", &a, &d(&[1.0, 2.0]), 5).outcome,
            Outcome::NotApplicable
        );
        let z = d(&[0.0; 6]);
        assert_eq!(compare("x", &a, &z, 5).median_ratio, None);
    }
}

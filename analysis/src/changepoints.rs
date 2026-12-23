//! Offline change detection on per-window series of `mixed` threads, scored against
//! the ground-truth phase change instants recorded by `synth-load`.
//!
//! Detector: two-sided Page-Hinkley test (Page 1954, Hinkley 1971), online form:
//! ```text
//!   mean_t = running mean of x_1..x_t (since the last reset)
//!   U_t = sum (x_i - mean_i - delta)        alarm "increase" if U_t - min U > lambda
//!   L_t = sum (x_i - mean_i + delta)        alarm "decrease" if max L - L_t > lambda
//! ```
//! `delta` = tolerated drift per sample (noise magnitude), `lambda` = alarm threshold.
//! After an alarm the test restarts from scratch with the **next** sample: the alarming
//! window often straddles the change (mixed value) and seeding the new regime with it
//! causes a spurious second alarm. Detection instant = `win_end_ns` of the alarming window (the earliest
//! moment an online consumer of the stream could have known).

use crate::input::{Synth, Window};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Increase,
    Decrease,
}

#[derive(Debug, Clone)]
pub struct PageHinkley {
    pub delta: f64,
    pub lambda: f64,
    n: u64,
    mean: f64,
    up: f64,
    up_min: f64,
    down: f64,
    down_max: f64,
}

impl PageHinkley {
    pub fn new(delta: f64, lambda: f64) -> Self {
        PageHinkley {
            delta,
            lambda,
            n: 0,
            mean: 0.0,
            up: 0.0,
            up_min: 0.0,
            down: 0.0,
            down_max: 0.0,
        }
    }

    fn reset(&mut self) {
        *self = PageHinkley::new(self.delta, self.lambda);
    }

    /// Feed one sample; returns the direction of an alarm, if any.
    pub fn update(&mut self, x: f64) -> Option<Direction> {
        self.n += 1;
        self.mean += (x - self.mean) / self.n as f64;
        self.up += x - self.mean - self.delta;
        self.up_min = self.up_min.min(self.up);
        self.down += x - self.mean + self.delta;
        self.down_max = self.down_max.max(self.down);
        let alarm = if self.up - self.up_min > self.lambda {
            Some(Direction::Increase)
        } else if self.down_max - self.down > self.lambda {
            Some(Direction::Decrease)
        } else {
            None
        };
        if alarm.is_some() {
            self.reset();
        }
        alarm
    }
}

/// A monitored series: name, transform description, default PH parameters.
pub struct SeriesDef {
    pub name: &'static str,
    pub definition: &'static str,
    pub delta: f64,
    pub lambda: f64,
    pub value: fn(&Window) -> Option<f64>,
}

fn cpu_share(w: &Window) -> Option<f64> {
    let d = w.dur_ns();
    (d > 0).then(|| w.cpu_ns as f64 / d as f64)
}

fn busy_share(w: &Window) -> Option<f64> {
    let d = w.dur_ns();
    (d > 0).then(|| {
        let idle = w.rq_wait_ns + w.blocked_s_ns + w.blocked_d_ns;
        (1.0 - idle as f64 / d as f64).clamp(0.0, 1.0)
    })
}

fn log_burst(w: &Window) -> Option<f64> {
    if w.bursts.n > 0 {
        let mean_us = w.bursts.sum_ns.unwrap_or(0) as f64 / w.bursts.n as f64 / 1000.0;
        Some(mean_us.max(1.0).ln())
    } else if w.cpu_ns > 0 {
        // No burst completed: the task never blocked in this window, so all of its
        // CPU time belongs to one ongoing burst at least that long (lower bound).
        Some((w.cpu_ns as f64 / 1000.0).max(1.0).ln())
    } else {
        None
    }
}

fn log_wakeups(w: &Window) -> Option<f64> {
    let d = w.dur_ns();
    (d > 0).then(|| (1.0 + w.wakeups as f64 * 1e9 / d as f64).ln())
}

pub const SERIES: [SeriesDef; 4] = [
    SeriesDef {
        name: "cpu_share",
        definition: "cpu_ns / window duration (noisy for CPU-bound tasks: a whole slice is charged at switch-out)",
        delta: 0.05,
        lambda: 0.5,
        value: cpu_share,
    },
    SeriesDef {
        name: "busy_share",
        definition: "1 - (rq_wait_ns + blocked_s_ns + blocked_d_ns) / window duration, clamped to [0, 1]",
        delta: 0.05,
        lambda: 0.5,
        value: busy_share,
    },
    SeriesDef {
        name: "log_burst_us",
        definition: "ln(mean burst in us); window without completed burst: ln(cpu_ns in us) (lower bound of the ongoing burst)",
        delta: 0.25,
        lambda: 3.0,
        value: log_burst,
    },
    SeriesDef {
        name: "log1p_wakeups_per_s",
        definition: "ln(1 + wakeups per second)",
        delta: 0.25,
        lambda: 3.0,
        value: log_wakeups,
    },
];

#[derive(Debug, Clone, Serialize)]
pub struct Detection {
    pub t_ns: u64,
    pub direction: Direction,
    /// Index of the matched true change, `None` = false positive.
    pub matched_change: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChangeScore {
    pub t_ns: u64,
    pub phase: String,
    pub detected: bool,
    pub delay_ns: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SeriesResult {
    pub series: &'static str,
    pub delta: f64,
    pub lambda: f64,
    pub samples: usize,
    pub detections: Vec<Detection>,
    pub changes: Vec<ChangeScore>,
    pub missed: usize,
    pub false_positives: usize,
    pub mean_delay_ms: Option<f64>,
    pub max_delay_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreadResult {
    pub tid: i64,
    pub index: i64,
    pub windows: usize,
    pub true_changes: usize,
    pub series: Vec<SeriesResult>,
    pub note: Option<String>,
}

/// Score detections against true change instants. Each true change `c_k` owns the
/// interval `[c_k, c_{k+1})`; the first detection in it is a hit (delay = detection -
/// c_k), any other detection (in it or before the first change) is a false positive.
pub fn score(detections: &mut [Detection], changes: &[(u64, String)]) -> Vec<ChangeScore> {
    let mut out = Vec::new();
    for (k, (c, phase)) in changes.iter().enumerate() {
        let next = changes.get(k + 1).map_or(u64::MAX, |n| n.0);
        let hit = detections
            .iter_mut()
            .find(|d| d.t_ns >= *c && d.t_ns < next && d.matched_change.is_none());
        let delay = hit.map(|d| {
            d.matched_change = Some(k);
            d.t_ns - c
        });
        out.push(ChangeScore {
            t_ns: *c,
            phase: phase.clone(),
            detected: delay.is_some(),
            delay_ns: delay,
        });
    }
    out
}

pub fn run_series(
    def: &SeriesDef,
    wins: &[&Window],
    changes: &[(u64, String)],
    lambda_scale: f64,
) -> SeriesResult {
    let lambda = def.lambda * lambda_scale;
    let mut ph = PageHinkley::new(def.delta, lambda);
    let mut detections = Vec::new();
    let mut samples = 0;
    for w in wins {
        if let Some(x) = (def.value)(w) {
            samples += 1;
            if let Some(direction) = ph.update(x) {
                detections.push(Detection {
                    t_ns: w.win_end_ns,
                    direction,
                    matched_change: None,
                });
            }
        }
    }
    let scored = score(&mut detections, changes);
    let delays: Vec<f64> = scored
        .iter()
        .filter_map(|c| c.delay_ns.map(|d| d as f64 / 1e6))
        .collect();
    SeriesResult {
        series: def.name,
        delta: def.delta,
        lambda,
        samples,
        missed: scored.iter().filter(|c| !c.detected).count(),
        false_positives: detections
            .iter()
            .filter(|d| d.matched_change.is_none())
            .count(),
        mean_delay_ms: (!delays.is_empty())
            .then(|| delays.iter().sum::<f64>() / delays.len() as f64),
        max_delay_ms: delays.iter().copied().reduce(f64::max),
        detections,
        changes: scored,
    }
}

/// Run all series for every `mixed` thread of `synth` found in `windows`.
pub fn changepoints(
    windows: &[Window],
    synth: &Synth,
    lambda_scale: f64,
    min_window_ns: u64,
) -> Vec<ThreadResult> {
    let groups = crate::input::group_by_task(windows);
    let mut out = Vec::new();
    for t in synth.threads.iter().filter(|t| t.role == "worker") {
        // phase_changes[0] is the entry into the first phase at start, not a change.
        let changes: Vec<(u64, String)> = t
            .phase_changes
            .iter()
            .skip(1)
            .map(|p| (p.t_ns, p.phase.clone()))
            .collect();
        let found: Vec<_> = groups
            .iter()
            .filter(|(id, _)| id.pid == t.tid && (synth.pid == 0 || id.tgid == synth.pid))
            .collect();
        let mut res = ThreadResult {
            tid: t.tid,
            index: t.index,
            windows: 0,
            true_changes: changes.len(),
            series: Vec::new(),
            note: None,
        };
        let Some((_, wins)) = found.iter().max_by_key(|(_, w)| w.len()) else {
            res.note = Some("no taskwin windows for this tid".into());
            out.push(res);
            continue;
        };
        if found.len() > 1 {
            res.note = Some("several identities for this tid; kept the longest".into());
        }
        // Only windows that start inside the workload's run: the first window of a thread
        // also covers its pre-start sleep, which is not part of any phase.
        let wins: Vec<&Window> = wins
            .iter()
            .copied()
            .filter(|w| {
                w.dur_ns() >= min_window_ns
                    && w.win_start_ns >= synth.start_ns
                    && (synth.end_ns == 0 || w.win_start_ns < synth.end_ns)
            })
            .collect();
        res.windows = wins.len();
        res.series = SERIES
            .iter()
            .map(|d| run_series(d, &wins, &changes, lambda_scale))
            .collect();
        out.push(res);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ph_quiet_on_constant_and_noisy_stationary_input() {
        let mut ph = PageHinkley::new(0.05, 0.5);
        for i in 0..1000 {
            let x = 0.5 + if i % 2 == 0 { 0.02 } else { -0.02 };
            assert_eq!(ph.update(x), None, "false alarm at {i}");
        }
    }

    #[test]
    fn ph_detects_step_down_and_up_with_expected_delay() {
        let mut ph = PageHinkley::new(0.05, 0.5);
        for _ in 0..10 {
            assert_eq!(ph.update(1.0), None);
        }
        // Step 1.0 -> 0.03: first new sample moves the mean to ~0.91,
        // L drops by 0.83 > 0.5 -> alarm on the first post-change sample.
        assert_eq!(ph.update(0.03), Some(Direction::Decrease));
        for _ in 0..10 {
            assert_eq!(ph.update(0.03), None);
        }
        // Back up: 0.03 -> 1.0 alarms immediately too (fresh test after the reset).
        assert_eq!(ph.update(1.0), Some(Direction::Increase));
    }

    #[test]
    fn ph_no_second_alarm_after_transitional_sample() {
        // 1.0 ... then a straddling window (0.5) then 0.03 ...: exactly one alarm.
        let mut ph = PageHinkley::new(0.05, 0.5);
        let mut seq = vec![1.0; 10];
        seq.push(0.5);
        seq.extend(std::iter::repeat_n(0.03, 30));
        let alarms = seq.iter().filter_map(|&x| ph.update(x)).count();
        assert_eq!(alarms, 1);
    }

    #[test]
    fn ph_small_step_needs_several_samples() {
        // Step of 0.2 with delta 0.05, lambda 0.5: accumulates ~0.15/sample minus the
        // mean catching up -> alarm after a few samples, not immediately.
        let mut ph = PageHinkley::new(0.05, 0.5);
        for _ in 0..20 {
            ph.update(0.0);
        }
        let n = (1..=20).find(|_| ph.update(0.2).is_some()).unwrap();
        assert!((3..=8).contains(&n), "alarm after {n} samples");
    }

    #[test]
    fn scoring_hits_misses_false_positives() {
        let mk = |t| Detection {
            t_ns: t,
            direction: Direction::Increase,
            matched_change: None,
        };
        let changes = vec![(1000, "interactive".to_string()), (2000, "cpu-burn".into())];
        let mut d = vec![mk(500), mk(1150), mk(1200)];
        let s = score(&mut d, &changes);
        assert!(s[0].detected && s[0].delay_ns == Some(150));
        assert!(!s[1].detected);
        let fp = d.iter().filter(|x| x.matched_change.is_none()).count();
        assert_eq!(fp, 2); // 500 (before any change) and 1200 (duplicate)
    }

    #[test]
    fn busy_share_is_clamped() {
        let w = Window {
            win_start_ns: 0,
            win_end_ns: 100,
            rq_wait_ns: 10,
            blocked_s_ns: 5,
            blocked_d_ns: 5,
            ..Default::default()
        };
        assert!((busy_share(&w).unwrap() - 0.8).abs() < 1e-12);
        let long_sleep = Window {
            win_end_ns: 100,
            blocked_s_ns: 500,
            ..Default::default()
        };
        assert_eq!(busy_share(&long_sleep), Some(0.0));
    }

    #[test]
    fn log_burst_falls_back_to_ongoing_cpu() {
        let w = Window {
            win_start_ns: 0,
            win_end_ns: 100_000_000,
            cpu_ns: 98_000_000,
            ..Default::default()
        };
        assert!((log_burst(&w).unwrap() - 98_000f64.ln()).abs() < 1e-9);
        let idle = Window {
            win_end_ns: 100,
            ..Default::default()
        };
        assert_eq!(log_burst(&idle), None);
    }
}

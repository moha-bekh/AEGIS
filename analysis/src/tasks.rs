//! Per-task aggregation of taskwin windows ("signatures") and ground-truth labels.

use crate::hist::Hist;
use crate::input::{Synth, TaskId, Window, group_by_task};
use serde::Serialize;
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Labels
// ---------------------------------------------------------------------------

/// Ground-truth label of a task: workload kind (`synth-load` kind name), thread role
/// (`worker`, `feeder`, `ping`, `pong`) and where the label came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Label {
    pub kind: String,
    pub role: String,
    pub index: Option<i64>,
    /// `synth` (tid listed in a synth JSON, tgid matching) or `comm` (thread name).
    pub source: &'static str,
}

impl Label {
    /// Roles that carry the workload's signature (the io-pipe feeder does not).
    pub fn is_workload_thread(&self) -> bool {
        matches!(self.role.as_str(), "worker" | "ping" | "pong")
    }
}

/// Map the short names used in thread names (`synth-load.rs`) to kind names.
fn kind_of_short(short: &str) -> Option<&'static str> {
    Some(match short {
        "cpu" => "cpu-burn",
        "int" => "interactive",
        "slp" => "sleepy",
        "io" => "io-pipe",
        "mix" => "mixed",
        "pp" => "pingpong",
        _ => return None,
    })
}

/// Label from a thread name: `synth-<short>-<i>` or `synth-io-feed`.
pub fn label_from_comm(comm: &str) -> Option<Label> {
    if comm == "synth-io-feed" {
        return Some(Label {
            kind: "io-pipe".into(),
            role: "feeder".into(),
            index: None,
            source: "comm",
        });
    }
    let rest = comm.strip_prefix("synth-")?;
    let (short, idx) = rest.rsplit_once('-')?;
    let kind = kind_of_short(short)?;
    let index: i64 = idx.parse().ok()?;
    let role = match kind {
        "pingpong" if index % 2 == 0 => "ping",
        "pingpong" => "pong",
        _ => "worker",
    };
    Some(Label {
        kind: kind.into(),
        role: role.into(),
        index: Some(index),
        source: "comm",
    })
}

/// Labels from synth JSON files, keyed by (tgid, tid). A synth file with `pid == 0`
/// (unknown) matches any tgid (key tgid = 0).
pub fn synth_labels(synths: &[Synth]) -> BTreeMap<(i64, i64), Label> {
    let mut m = BTreeMap::new();
    for s in synths {
        for t in &s.threads {
            m.insert(
                (s.pid, t.tid),
                Label {
                    kind: s.kind.clone(),
                    role: t.role.clone(),
                    index: Some(t.index),
                    source: "synth",
                },
            );
        }
    }
    m
}

fn lookup_label(labels: &BTreeMap<(i64, i64), Label>, id: &TaskId, comm: &str) -> Option<Label> {
    labels
        .get(&(id.tgid, id.pid))
        .or_else(|| labels.get(&(0, id.pid)))
        .cloned()
        .or_else(|| label_from_comm(comm))
}

// ---------------------------------------------------------------------------
// Signatures
// ---------------------------------------------------------------------------

/// Aggregate of all windows of one task. Rates are per second of observed window
/// time (`span_ns` = sum of window durations), shares are fractions of `span_ns`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TaskSig {
    pub pid: i64,
    pub tgid: i64,
    pub start_time_ns: u64,
    /// Last non-empty comm seen (a thread is renamed after it starts).
    pub comm: String,
    /// Every distinct comm seen, in order.
    pub comms: Vec<String>,
    pub label: Option<Label>,
    pub windows: usize,
    pub exit_seen: bool,
    pub first_ns: u64,
    pub last_ns: u64,
    pub span_ns: u64,
    pub cpu_ns: u64,
    pub cpu_share: Option<f64>,
    pub bursts_n: u64,
    pub burst_mean_us: Option<f64>,
    pub burst_p50_us: Option<f64>,
    pub burst_p90_us: Option<f64>,
    pub burst_p99_us: Option<f64>,
    pub burst_max_us: Option<f64>,
    pub wake_n: u64,
    pub wake_lat_mean_us: Option<f64>,
    pub wake_lat_p50_us: Option<f64>,
    pub wake_lat_p99_us: Option<f64>,
    pub rq_wait_ns: u64,
    pub rq_wait_share: Option<f64>,
    pub rq_wait_p50_us: Option<f64>,
    pub rq_wait_p99_us: Option<f64>,
    pub blocked_s_ns: u64,
    pub blocked_d_ns: u64,
    /// (S + D) / span. Can exceed 1 slightly: blocked time is charged to the
    /// window of the wakeup, so a long sleep lands in one window.
    pub blocked_share: Option<f64>,
    /// S / (S + D) and D / (S + D).
    pub s_share_of_blocked: Option<f64>,
    pub d_share_of_blocked: Option<f64>,
    pub wakeups: u64,
    pub switch_in: u64,
    pub preempt_vol: u64,
    pub preempt_invol: u64,
    pub migrations: u64,
    pub wakeups_per_s: Option<f64>,
    pub vol_per_s: Option<f64>,
    pub invol_per_s: Option<f64>,
    pub migrations_per_s: Option<f64>,
    /// Windows overlapping the previous one of the same task (should be 0).
    pub overlapping_windows: usize,
}

fn us(ns: f64) -> f64 {
    ns / 1000.0
}

fn per_s(count: u64, span_ns: u64) -> Option<f64> {
    if span_ns == 0 {
        None
    } else {
        Some(count as f64 * 1e9 / span_ns as f64)
    }
}

fn share(part: u64, whole: u64) -> Option<f64> {
    if whole == 0 {
        None
    } else {
        Some(part as f64 / whole as f64)
    }
}

pub fn aggregate(id: &TaskId, wins: &[&Window], label: Option<Label>) -> TaskSig {
    let mut s = TaskSig {
        pid: id.pid,
        tgid: id.tgid,
        start_time_ns: id.start_time_ns,
        label,
        windows: wins.len(),
        first_ns: wins.iter().map(|w| w.win_start_ns).min().unwrap_or(0),
        last_ns: wins.iter().map(|w| w.win_end_ns).max().unwrap_or(0),
        ..Default::default()
    };
    let (mut hb, mut hw, mut hr) = (Hist::default(), Hist::default(), Hist::default());
    let (mut burst_sum, mut wake_sum) = (0u64, 0u64);
    let mut prev_end = 0u64;
    for (i, w) in wins.iter().enumerate() {
        if !w.comm.is_empty() {
            if !s.comms.contains(&w.comm) {
                s.comms.push(w.comm.clone());
            }
            s.comm = w.comm.clone();
        }
        if i > 0 && w.win_start_ns < prev_end {
            s.overlapping_windows += 1;
        }
        prev_end = prev_end.max(w.win_end_ns);
        s.exit_seen |= w.reason == "exit";
        s.span_ns += w.dur_ns();
        s.cpu_ns += w.cpu_ns;
        s.rq_wait_ns += w.rq_wait_ns;
        s.blocked_s_ns += w.blocked_s_ns;
        s.blocked_d_ns += w.blocked_d_ns;
        s.wakeups += w.wakeups;
        s.switch_in += w.switch_in;
        s.preempt_vol += w.preempt_vol;
        s.preempt_invol += w.preempt_invol;
        s.migrations += w.migrations;
        s.bursts_n += w.bursts.n;
        burst_sum += w.bursts.sum_ns.unwrap_or(0);
        s.wake_n += w.wake_lat.n;
        wake_sum += w.wake_lat.sum_ns.unwrap_or(0);
        hb.add(&w.bursts.hist, w.bursts.max_ns);
        hw.add(&w.wake_lat.hist, w.wake_lat.max_ns);
        hr.add(&w.rq_wait.hist, w.rq_wait.max_ns);
    }
    let q = |h: &Hist, p: f64| h.quantile_ns(p).map(us);
    s.cpu_share = share(s.cpu_ns, s.span_ns);
    s.burst_mean_us = share(burst_sum, s.bursts_n).map(us);
    s.burst_p50_us = q(&hb, 0.5);
    s.burst_p90_us = q(&hb, 0.9);
    s.burst_p99_us = q(&hb, 0.99);
    s.burst_max_us = hb.max_ns.filter(|_| s.bursts_n > 0).map(|m| us(m as f64));
    s.wake_lat_mean_us = share(wake_sum, s.wake_n).map(us);
    s.wake_lat_p50_us = q(&hw, 0.5);
    s.wake_lat_p99_us = q(&hw, 0.99);
    s.rq_wait_share = share(s.rq_wait_ns, s.span_ns);
    s.rq_wait_p50_us = q(&hr, 0.5);
    s.rq_wait_p99_us = q(&hr, 0.99);
    let blocked = s.blocked_s_ns + s.blocked_d_ns;
    s.blocked_share = share(blocked, s.span_ns);
    s.s_share_of_blocked = share(s.blocked_s_ns, blocked);
    s.d_share_of_blocked = share(s.blocked_d_ns, blocked);
    s.wakeups_per_s = per_s(s.wakeups, s.span_ns);
    s.vol_per_s = per_s(s.preempt_vol, s.span_ns);
    s.invol_per_s = per_s(s.preempt_invol, s.span_ns);
    s.migrations_per_s = per_s(s.migrations, s.span_ns);
    s
}

/// Signatures of every task in the file, plus one empty entry per synth thread that
/// has no window at all (the observer never saw it: worth knowing).
pub fn signatures(windows: &[Window], synths: &[Synth]) -> Vec<TaskSig> {
    let labels = synth_labels(synths);
    let groups = group_by_task(windows);
    let mut out: Vec<TaskSig> = groups
        .iter()
        .map(|(id, wins)| {
            let comm = wins
                .iter()
                .rev()
                .find(|w| !w.comm.is_empty())
                .map_or("", |w| w.comm.as_str());
            aggregate(id, wins, lookup_label(&labels, id, comm))
        })
        .collect();
    for s in synths {
        for t in &s.threads {
            let seen = groups
                .keys()
                .any(|id| id.pid == t.tid && (s.pid == 0 || id.tgid == s.pid));
            if !seen {
                out.push(TaskSig {
                    pid: t.tid,
                    tgid: s.pid,
                    label: labels.get(&(s.pid, t.tid)).cloned(),
                    ..Default::default()
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Per-window metrics (shared by `separation` and `changepoints`)
// ---------------------------------------------------------------------------

/// Metrics computable on a single window. Names are stable (used in JSON).
pub const WINDOW_METRICS: [(&str, &str); 10] = [
    ("cpu_share", "cpu_ns / window duration"),
    (
        "burst_mean_us",
        "bursts.sum_ns / bursts.n (windows with >= 1 burst)",
    ),
    (
        "wake_lat_mean_us",
        "wake_lat.sum_ns / wake_lat.n (windows with >= 1 wakeup)",
    ),
    ("rq_wait_share", "rq_wait_ns / window duration"),
    (
        "blocked_share",
        "(blocked_s_ns + blocked_d_ns) / window duration",
    ),
    (
        "d_share_of_blocked",
        "blocked_d_ns / (blocked_s_ns + blocked_d_ns)",
    ),
    ("wakeups_per_s", "wakeups / window duration"),
    ("vol_per_s", "preempt_vol / window duration"),
    ("invol_per_s", "preempt_invol / window duration"),
    ("migrations_per_s", "migrations / window duration"),
];

/// Value of each `WINDOW_METRICS` entry for one window (`None` = undefined there).
pub fn window_metrics(w: &Window) -> [Option<f64>; 10] {
    let d = w.dur_ns();
    let blocked = w.blocked_s_ns + w.blocked_d_ns;
    [
        share(w.cpu_ns, d),
        share(w.bursts.sum_ns.unwrap_or(0), w.bursts.n).map(us),
        share(w.wake_lat.sum_ns.unwrap_or(0), w.wake_lat.n).map(us),
        share(w.rq_wait_ns, d),
        share(blocked, d),
        share(w.blocked_d_ns, blocked),
        per_s(w.wakeups, d),
        per_s(w.preempt_vol, d),
        per_s(w.preempt_invol, d),
        per_s(w.migrations, d),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comm_labels() {
        let l = label_from_comm("synth-int-3").unwrap();
        assert_eq!(
            (l.kind.as_str(), l.role.as_str()),
            ("interactive", "worker")
        );
        assert_eq!(l.index, Some(3));
        assert_eq!(label_from_comm("synth-pp-0").unwrap().role, "ping");
        assert_eq!(label_from_comm("synth-pp-1").unwrap().role, "pong");
        let f = label_from_comm("synth-io-feed").unwrap();
        assert_eq!((f.kind.as_str(), f.role.as_str()), ("io-pipe", "feeder"));
        assert!(!f.is_workload_thread());
        assert!(label_from_comm("synth-load").is_none());
        assert!(label_from_comm("synth-foo-1").is_none());
        assert!(label_from_comm("bash").is_none());
        assert!(label_from_comm("synth-cpu-x").is_none());
    }

    fn win(start: u64, end: u64, cpu: u64) -> Window {
        Window {
            pid: 1,
            tgid: 1,
            comm: "synth-cpu-0".into(),
            win_start_ns: start,
            win_end_ns: end,
            cpu_ns: cpu,
            wakeups: 2,
            preempt_invol: 1,
            blocked_s_ns: 30,
            blocked_d_ns: 10,
            ..Default::default()
        }
    }

    #[test]
    fn aggregate_rates_and_shares() {
        let a = win(0, 1_000_000_000, 250_000_000);
        let b = win(1_000_000_000, 2_000_000_000, 750_000_000);
        let id = TaskId {
            pid: 1,
            tgid: 1,
            start_time_ns: 0,
        };
        let s = aggregate(&id, &[&a, &b], label_from_comm("synth-cpu-0"));
        assert_eq!(s.span_ns, 2_000_000_000);
        assert_eq!(s.cpu_share, Some(0.5));
        assert_eq!(s.wakeups_per_s, Some(2.0));
        assert_eq!(s.invol_per_s, Some(1.0));
        assert_eq!(s.d_share_of_blocked, Some(0.25));
        assert_eq!(s.bursts_n, 0);
        assert_eq!(s.burst_p50_us, None);
        assert_eq!(s.overlapping_windows, 0);
    }
}

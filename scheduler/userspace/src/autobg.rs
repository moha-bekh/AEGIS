//! EXP-01 (ADR 0021): automatic "massive background work" label.
//!
//! Every statistics interval the loader groups the system's threads by exact `comm`. A group
//! with at least `min_tasks` live threads that together used at least `min_cpus` CPUs over the
//! interval (from `/proc/PID/task/TID/schedstat`) is labelled `bg` (cpu_bound class: never
//! preempts, always preemptible), the label published through the Phase 16 `role_map`. The
//! label is held for `hold` intervals after the condition stops (no flapping). Explicit
//! `--roles` rules always win. In shadow mode the label is computed and reported in stats.json
//! but never published.
//!
//! Target (EXP-00, docs/exp-00.md): hackbench-like pools (hundreds of `sched-messaging`
//! tasks), parallel builds (`cc1`), hog farms. Single latency-critical threads, small pools
//! and idle thread pools are never labelled.

use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub min_tasks: u32,
    pub min_cpus: f64,
    /// maximum mean CPU burst per timeslice (µs): chatty pools only, not compute farms
    pub max_slice_us: f64,
    pub hold: u32,
}

/// One comm group seen in an interval: live threads and CPU seconds used in the interval.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub n: u32,
    pub cpu_s: f64,
    /// timeslices (runs on a CPU) in the interval
    pub slices: u64,
    /// use estimated from a short window (first sighting): judged against half the burst
    /// limit, since a 100 ms window of a compute pool near the limit can dip under it
    pub quick: bool,
}

/// Pure decision (unit-tested): which groups are labelled after this interval, given the
/// groups seen, the interval length and the hold counters (updated in place).
pub fn decide(
    groups: &HashMap<String, Group>,
    interval_s: f64,
    p: &Params,
    hold_left: &mut HashMap<String, u32>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut active = HashSet::new();
    for (comm, g) in groups {
        let cpus = if interval_s > 0.0 {
            g.cpu_s / interval_s
        } else {
            0.0
        };
        let mean_us = if g.slices > 0 {
            g.cpu_s * 1e6 / g.slices as f64
        } else {
            f64::INFINITY
        };
        let max_us = if g.quick {
            p.max_slice_us / 2.0
        } else {
            p.max_slice_us
        };
        if g.n >= p.min_tasks && cpus >= p.min_cpus && mean_us <= max_us {
            active.insert(comm.clone());
            hold_left.insert(comm.clone(), p.hold);
        }
    }
    hold_left.retain(|comm, left| {
        if !groups.contains_key(comm) {
            return false;
        }
        if !active.contains(comm) {
            if *left == 0 {
                return false;
            }
            *left -= 1;
        }
        out.insert(comm.clone());
        true
    });
    out
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct GroupStatus {
    pub tasks: u32,
    pub cpus: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub shadow: bool,
    pub min_tasks: u32,
    pub min_cpus: f64,
    /// groups labelled now, with their size and CPU use over the last interval
    pub labelled: BTreeMap<String, GroupStatus>,
    pub tasks_labelled: u64,
    /// every comm ever labelled during the run, with the number of intervals it was labelled
    pub history: BTreeMap<String, u64>,
    pub last_scan_ms: f64,
    pub max_scan_ms: f64,
    /// passes that took a quick second sample of a newly seen large group
    pub quick_samples: u64,
}

pub struct AutoBg {
    pub p: Params,
    pub shadow: bool,
    /// tid -> (tgid, comm) read once per thread (re-read every `full_every` passes)
    comms: HashMap<u32, (u32, String)>,
    /// tid -> CPU ns at the previous pass
    prev_cpu: HashMap<u32, (u64, u64)>,
    hold_left: HashMap<String, u32>,
    pass: u32,
    full_every: u32,
    /// window of the quick second sample taken for a group seen for the first time
    pub quick: std::time::Duration,
    pub status: Status,
}

/// (CPU ns, timeslices) from /proc/PID/task/TID/schedstat ("cpu_ns wait_ns timeslices").
fn read_schedstat(path: &Path) -> Option<(u64, u64)> {
    let s = std::fs::read_to_string(path).ok()?;
    let mut it = s.split_whitespace();
    let cpu = it.next()?.parse().ok()?;
    let slices = it.nth(1)?.parse().ok()?;
    Some((cpu, slices))
}

impl AutoBg {
    pub fn new(p: Params, shadow: bool) -> Self {
        AutoBg {
            p,
            shadow,
            comms: HashMap::new(),
            prev_cpu: HashMap::new(),
            hold_left: HashMap::new(),
            pass: 0,
            full_every: 10,
            quick: std::time::Duration::from_millis(100),
            status: Status {
                shadow,
                min_tasks: p.min_tasks,
                min_cpus: p.min_cpus,
                ..Default::default()
            },
        }
    }

    /// One pass: returns the tids to label `bg` (empty in shadow mode is the caller's job).
    pub fn scan(&mut self, proc_root: &Path, interval_s: f64) -> HashSet<u32> {
        let t0 = std::time::Instant::now();
        let full = self.pass.is_multiple_of(self.full_every);
        self.pass = self.pass.wrapping_add(1);
        // 1) live threads and their comm (cached)
        let mut comms = HashMap::with_capacity(self.comms.len());
        let mut members: HashMap<String, Vec<(u32, u32)>> = HashMap::new();
        if let Ok(rd) = std::fs::read_dir(proc_root) {
            for e in rd.flatten() {
                let Some(tgid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                    continue;
                };
                let Ok(tasks) = std::fs::read_dir(e.path().join("task")) else {
                    continue;
                };
                for t in tasks.flatten() {
                    let Some(tid) = t.file_name().to_str().and_then(|s| s.parse::<u32>().ok())
                    else {
                        continue;
                    };
                    let comm = match self.comms.get(&tid) {
                        Some((g, c)) if !full && *g == tgid => c.clone(),
                        _ => std::fs::read_to_string(t.path().join("comm"))
                            .unwrap_or_default()
                            .trim_end()
                            .to_string(),
                    };
                    members.entry(comm.clone()).or_default().push((tgid, tid));
                    comms.insert(tid, (tgid, comm));
                }
            }
        }
        self.comms = comms;
        // 2) CPU use, only for groups large enough to matter
        let mut groups = HashMap::new();
        let mut prev_cpu = HashMap::new();
        for (comm, v) in &members {
            if (v.len() as u32) < self.p.min_tasks {
                continue;
            }
            let (mut cpu_ns, mut slices) = (0u64, 0u64);
            for &(tgid, tid) in v {
                let path = proc_root.join(format!("{tgid}/task/{tid}/schedstat"));
                if let Some((c, n)) = read_schedstat(&path) {
                    if let Some(&(pc, pn)) = self.prev_cpu.get(&tid) {
                        cpu_ns += c.saturating_sub(pc);
                        slices += n.saturating_sub(pn);
                    }
                    prev_cpu.insert(tid, (c, n));
                }
            }
            groups.insert(
                comm.clone(),
                Group {
                    n: v.len() as u32,
                    cpu_s: cpu_ns as f64 / 1e9,
                    slices,
                    quick: false,
                },
            );
        }
        // 2b) a large group seen for the first time (most members without a previous sample)
        // has no delta yet: sample it again after a short window instead of waiting a whole
        // interval, and scale the measured use to the interval (same filter, real behaviour)
        let fresh: Vec<&String> = members
            .iter()
            .filter(|(c, v)| {
                groups.contains_key(*c)
                    && v.iter()
                        .filter(|(_, t)| !self.prev_cpu.contains_key(t))
                        .count()
                        * 2
                        > v.len()
            })
            .map(|(c, _)| c)
            .collect();
        if !fresh.is_empty() && !self.quick.is_zero() && interval_s > 0.0 {
            let t1 = std::time::Instant::now();
            std::thread::sleep(self.quick);
            let w = t1.elapsed().as_secs_f64();
            for comm in fresh {
                let (mut cpu_ns, mut slices) = (0u64, 0u64);
                for &(tgid, tid) in &members[comm] {
                    let path = proc_root.join(format!("{tgid}/task/{tid}/schedstat"));
                    if let (Some((c, n)), Some(&(pc, pn))) =
                        (read_schedstat(&path), prev_cpu.get(&tid))
                    {
                        cpu_ns += c.saturating_sub(pc);
                        slices += n.saturating_sub(pn);
                        prev_cpu.insert(tid, (c, n));
                    }
                }
                let k = interval_s / w;
                if let Some(g) = groups.get_mut(comm) {
                    g.cpu_s = cpu_ns as f64 / 1e9 * k;
                    g.slices = (slices as f64 * k) as u64;
                    g.quick = true;
                }
            }
            self.status.quick_samples += 1;
        }
        self.prev_cpu = prev_cpu;
        // 3) decision
        let lab = decide(&groups, interval_s, &self.p, &mut self.hold_left);
        let mut tids = HashSet::new();
        let mut labelled = BTreeMap::new();
        for comm in &lab {
            if let Some(v) = members.get(comm) {
                tids.extend(v.iter().map(|&(_, t)| t));
            }
            let g = &groups[comm];
            labelled.insert(
                comm.clone(),
                GroupStatus {
                    tasks: g.n,
                    cpus: if interval_s > 0.0 {
                        g.cpu_s / interval_s
                    } else {
                        0.0
                    },
                },
            );
            *self.status.history.entry(comm.clone()).or_insert(0) += 1;
        }
        self.status.labelled = labelled;
        self.status.tasks_labelled = tids.len() as u64;
        self.status.last_scan_ms = t0.elapsed().as_secs_f64() * 1e3;
        self.status.max_scan_ms = self.status.max_scan_ms.max(self.status.last_scan_ms);
        tids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // short bursts (100 µs mean): a chatty pool
    fn g(n: u32, cpu_s: f64) -> Group {
        Group {
            n,
            cpu_s,
            slices: (cpu_s * 1e4) as u64 + 1,
            quick: false,
        }
    }

    #[test]
    fn labels_only_large_busy_groups_and_holds() {
        let p = Params {
            min_tasks: 32,
            min_cpus: 4.0,
            max_slice_us: 500.0,
            hold: 2,
        };
        let mut hold = HashMap::new();
        let mut gs = HashMap::new();
        gs.insert("sched-messaging".to_string(), g(960, 18.0));
        gs.insert("rpc-cli-1".to_string(), g(1, 0.9));
        gs.insert("tokio-rt-worker".to_string(), g(51, 0.01)); // idle pool
        gs.insert("cc1".to_string(), g(20, 19.0)); // too few
        // compute farm: 40 threads, 10 CPUs, 5 ms mean bursts (an encoder): not labelled
        gs.insert(
            "vf#0:0".to_string(),
            Group {
                n: 40,
                cpu_s: 10.0,
                slices: 2000,
                quick: false,
            },
        );
        let l = decide(&gs, 1.0, &p, &mut hold);
        assert_eq!(l, HashSet::from(["sched-messaging".to_string()]));
        // condition gone: held for `hold` more intervals, then dropped
        gs.insert("sched-messaging".to_string(), g(960, 0.5));
        assert!(decide(&gs, 1.0, &p, &mut hold).contains("sched-messaging"));
        assert!(decide(&gs, 1.0, &p, &mut hold).contains("sched-messaging"));
        assert!(!decide(&gs, 1.0, &p, &mut hold).contains("sched-messaging"));
        // group vanished: dropped at once
        let mut hold2 = HashMap::new();
        let mut gs2 = HashMap::new();
        gs2.insert("x".to_string(), g(40, 10.0));
        assert!(decide(&gs2, 1.0, &p, &mut hold2).contains("x"));
        gs2.clear();
        assert!(decide(&gs2, 1.0, &p, &mut hold2).is_empty());
    }

    #[test]
    fn quick_sample_uses_half_the_burst_limit() {
        let p = Params {
            min_tasks: 32,
            min_cpus: 4.0,
            max_slice_us: 500.0,
            hold: 3,
        };
        // encoder pool seen on a 100 ms window: 56 threads, 6 CPUs, 330 µs bursts
        let enc = |quick| Group {
            n: 56,
            cpu_s: 6.0,
            slices: 18_182,
            quick,
        };
        let mut gs = HashMap::new();
        gs.insert("vf#0:0".to_string(), enc(true));
        assert!(decide(&gs, 1.0, &p, &mut HashMap::new()).is_empty());
        gs.insert("vf#0:0".to_string(), enc(false));
        assert!(decide(&gs, 1.0, &p, &mut HashMap::new()).contains("vf#0:0"));
        // hackbench pool on a quick window (~60 µs bursts): labelled
        let mut hb = g(961, 36.0);
        hb.quick = true;
        gs.clear();
        gs.insert("sched-messaging".to_string(), hb);
        assert!(decide(&gs, 1.0, &p, &mut HashMap::new()).contains("sched-messaging"));
    }

    #[test]
    fn scan_runs_on_real_proc() {
        let mut a = AutoBg::new(
            Params {
                min_tasks: 1,
                min_cpus: 1e9,
                max_slice_us: 500.0,
                hold: 0,
            },
            true,
        );
        let t = a.scan(Path::new("/proc"), 1.0);
        assert!(t.is_empty());
        assert!(a.status.last_scan_ms >= 0.0);
    }
}

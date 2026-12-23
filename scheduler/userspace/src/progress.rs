//! Phase 18: progress guard (`aegis-sched start --progress-guard`, off by default).
//!
//! The sched_ext watchdog ejects a scheduler when a runnable task has not been *run* for
//! `timeout_ms`. It cannot see a livelock in which tasks run constantly but for a few
//! microseconds each, as with the Phase 13d `--local-yield` + `--local-timer` bug (docs/phase-13.md):
//! two cpu_bound tasks in a local DSQ yielded the CPU to each other ~490 000 times per second on
//! 24 CPUs, each run lasting ~1.8 us, and a 28 s kernel build took 1 748 s.
//!
//! Signature, from counters the BPF side already maintains (no hot-path cost), per stats interval:
//! - **churn**: `stop_preempted` (task left the CPU while still runnable) per online CPU per
//!   second is high;
//! - **no blocking**: those runnable stops are nearly all the stops (`stop_preempted /
//!   (stop_preempted + stop_blocked)`), i.e. tasks are not giving the CPU away by sleeping;
//! - **no progress**: CPU time charged to SCHED_EXT tasks per stop (`run_ns / stops`) is tiny;
//! - **scheduler bypassed**: the preempted tasks do not come back through `ops.enqueue`
//!   (`enqueue / stop_preempted` small): they bounce between the CPU and a local DSQ without the
//!   BPF policy being consulted. In the 13d livelock this ratio was 0. A program calling
//!   `sched_yield()` in a loop has the first three signatures too (VM, 4 vCPU: 80 000-290 000
//!   runnable stops/s per CPU, 3.5-5 us per stop) but every yield goes through `ops.enqueue`
//!   (ratio 1.0): it is a legitimate busy-waiter, not a scheduler livelock.
//!
//! All four for `window` consecutive intervals trip the guard: the loader detaches, records
//! the reason in stats.json and exits non-zero. Calibration (docs/phase-18.md): on 29 446 host
//! intervals of earlier campaigns (332 loader logs, hackbench included) only the 13d livelock
//! matches; hackbench reaches 730 000 preemptions/s with ~12 us per stop but a runnable share
//! of ~0.49 (its tasks block on pipes).
//!
//! Pure logic: the loader feeds counter deltas, the tests below exercise the decisions.

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Params {
    /// Consecutive suspicious intervals before tripping.
    pub window: u32,
    /// Minimum runnable stops per online CPU per second.
    pub min_preempt_per_cpu_s: f64,
    /// Minimum share of runnable stops among all stops.
    pub min_runnable_share: f64,
    /// Maximum CPU time charged per stop (us).
    pub max_run_us_per_stop: f64,
    /// Maximum `ops.enqueue` calls per runnable stop.
    pub max_enqueue_per_preempt: f64,
}

pub const WINDOW_MIN: u32 = 2;
pub const WINDOW_MAX: u32 = 60;

impl Params {
    pub fn new(window: u32) -> Self {
        Self {
            window,
            min_preempt_per_cpu_s: 2_000.0,
            min_runnable_share: 0.8,
            max_run_us_per_stop: 10.0,
            max_enqueue_per_preempt: 0.2,
        }
    }
}

/// Counter deltas over one stats interval.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    pub interval_s: f64,
    pub nr_cpus: u64,
    pub stop_preempted: u64,
    pub stop_blocked: u64,
    pub run_ns: u64,
    pub enqueue: u64,
}

/// Derived metrics of one interval (recorded in stats.json).
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq)]
pub struct Metrics {
    pub preempt_per_cpu_s: f64,
    pub runnable_share: f64,
    pub run_us_per_stop: f64,
    /// CPU time charged to SCHED_EXT tasks / CPU capacity of the interval
    pub ext_cpu_share: f64,
    pub enqueue_per_preempt: f64,
}

impl Metrics {
    pub fn of(s: &Sample) -> Self {
        let stops = s.stop_preempted + s.stop_blocked;
        let cap = s.interval_s * s.nr_cpus.max(1) as f64;
        Metrics {
            preempt_per_cpu_s: if cap > 0.0 {
                s.stop_preempted as f64 / cap
            } else {
                0.0
            },
            runnable_share: if stops > 0 {
                s.stop_preempted as f64 / stops as f64
            } else {
                0.0
            },
            run_us_per_stop: if stops > 0 {
                s.run_ns as f64 / 1e3 / stops as f64
            } else {
                f64::INFINITY
            },
            ext_cpu_share: if cap > 0.0 {
                s.run_ns as f64 / 1e9 / cap
            } else {
                0.0
            },
            enqueue_per_preempt: if s.stop_preempted > 0 {
                s.enqueue as f64 / s.stop_preempted as f64
            } else {
                f64::INFINITY
            },
        }
    }
}

/// Why an interval is suspicious, or None. Pure.
pub fn assess(m: &Metrics, p: &Params) -> Option<String> {
    (m.preempt_per_cpu_s >= p.min_preempt_per_cpu_s
        && m.runnable_share >= p.min_runnable_share
        && m.run_us_per_stop <= p.max_run_us_per_stop
        && m.enqueue_per_preempt <= p.max_enqueue_per_preempt)
        .then(|| {
            format!(
                "livelock: {:.0} runnable stops/s per CPU (>= {:.0}), {:.1}% of stops runnable (>= {:.0}%), {:.2} us of CPU per stop (<= {:.1}), {:.3} enqueue per runnable stop (<= {:.1})",
                m.preempt_per_cpu_s,
                p.min_preempt_per_cpu_s,
                m.runnable_share * 100.0,
                p.min_runnable_share * 100.0,
                m.run_us_per_stop,
                p.max_run_us_per_stop,
                m.enqueue_per_preempt,
                p.max_enqueue_per_preempt
            )
        })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Trip {
    /// seconds since attach when the guard tripped
    pub t_s: f64,
    pub reason: String,
    pub metrics: Metrics,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Status {
    pub params: Params,
    pub intervals: u64,
    pub streak: u32,
    pub max_streak: u32,
    pub suspicious_intervals: u64,
    pub last: Option<Metrics>,
    pub tripped: Option<Trip>,
}

#[derive(Debug, Clone)]
pub struct Guard {
    st: Status,
}

impl Guard {
    pub fn new(params: Params) -> Self {
        Guard {
            st: Status {
                params,
                intervals: 0,
                streak: 0,
                max_streak: 0,
                suspicious_intervals: 0,
                last: None,
                tripped: None,
            },
        }
    }

    /// Feed one interval; returns the trip the first time the window is reached.
    pub fn step(&mut self, s: &Sample, t_s: f64) -> Option<Trip> {
        let m = Metrics::of(s);
        self.st.intervals += 1;
        self.st.last = Some(m);
        // An interval too short to be meaningful (or with no CPU) neither counts nor resets.
        if s.interval_s <= 0.0 || s.nr_cpus == 0 {
            return None;
        }
        match assess(&m, &self.st.params) {
            Some(reason) => {
                self.st.streak += 1;
                self.st.suspicious_intervals += 1;
                self.st.max_streak = self.st.max_streak.max(self.st.streak);
                if self.st.streak >= self.st.params.window && self.st.tripped.is_none() {
                    let t = Trip {
                        t_s,
                        reason: format!("{} for {} consecutive intervals", reason, self.st.streak),
                        metrics: m,
                    };
                    self.st.tripped = Some(t.clone());
                    return Some(t);
                }
            }
            None => self.st.streak = 0,
        }
        None
    }

    pub fn status(&self) -> Status {
        self.st.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One interval of the 13d host livelock (r1-p13ly.loader.log, t = 100 s, 24 CPUs):
    /// preempt/s = 490 549, block/s = 0, cpu_ms/s = 906.2.
    fn livelock() -> Sample {
        Sample {
            interval_s: 1.0,
            nr_cpus: 24,
            stop_preempted: 490_549,
            stop_blocked: 0,
            run_ns: 906_200_000,
            enqueue: 0,
        }
    }

    #[test]
    fn host_livelock_interval_is_suspicious() {
        let m = Metrics::of(&livelock());
        assert!((m.run_us_per_stop - 1.847).abs() < 0.01, "{m:?}");
        assert_eq!(m.runnable_share, 1.0);
        assert!(assess(&m, &Params::new(5)).is_some());
    }

    #[test]
    fn known_normal_loads_are_not() {
        let p = Params::new(5);
        for (what, s) in [
            // hackbench on the host (phase10-hackbench-probe d3, t = 6.2 s): 731 630 preempt/s,
            // 750 652 block/s, 24 481 cpu_ms/s: share 0.494, 16.4 us per stop
            (
                "hackbench",
                Sample {
                    interval_s: 1.0,
                    nr_cpus: 24,
                    stop_preempted: 731_630,
                    stop_blocked: 750_652,
                    run_ns: 24_481_000_000,
                    enqueue: 1_480_452,
                },
            ),
            // sched_yield() spinners, VM arch-c4 (vm/results/20261115T084031Z-p18-smoke,
            // p10-part-yield, t = 2.1 s, rates per second): 8 threads on 4 vCPUs
            (
                "yield-partial",
                Sample {
                    interval_s: 1.0,
                    nr_cpus: 4,
                    stop_preempted: 309_559,
                    stop_blocked: 142,
                    run_ns: 1_592_800_000,
                    enqueue: 309_656,
                },
            ),
            // same, switch-all (p10-sw-yield, t = 2.0 s)
            (
                "yield-switch-all",
                Sample {
                    interval_s: 1.0,
                    nr_cpus: 4,
                    stop_preempted: 1_150_857,
                    stop_blocked: 639,
                    run_ns: 4_002_200_000,
                    enqueue: 1_151_491,
                },
            ),
            // synthetic samples below carry enqueue = 0 (the 13d value): another condition must
            // reject them
            // 2N cpu hogs, 20 ms slices: 50 stops/s per CPU, all runnable, 20 ms per stop
            (
                "hogs",
                Sample {
                    interval_s: 1.0,
                    nr_cpus: 24,
                    stop_preempted: 1_200,
                    stop_blocked: 0,
                    run_ns: 24_000_000_000,
                    enqueue: 0,
                },
            ),
            // LAT timer at 250 us preempting every hog CPU constantly: 4 000/s per CPU, 250 us
            (
                "lat-timer",
                Sample {
                    interval_s: 1.0,
                    nr_cpus: 24,
                    stop_preempted: 96_000,
                    stop_blocked: 50_000,
                    run_ns: 23_000_000_000,
                    enqueue: 0,
                },
            ),
            // pingpong: tiny runs but they end by blocking
            (
                "pingpong",
                Sample {
                    interval_s: 1.0,
                    nr_cpus: 8,
                    stop_preempted: 1_000,
                    stop_blocked: 2_000_000,
                    run_ns: 6_000_000_000,
                    enqueue: 0,
                },
            ),
            (
                "idle",
                Sample {
                    interval_s: 1.0,
                    nr_cpus: 8,
                    ..Default::default()
                },
            ),
        ] {
            assert_eq!(assess(&Metrics::of(&s), &p), None, "{what}");
        }
    }

    #[test]
    fn trips_after_window_consecutive_intervals_only() {
        let mut g = Guard::new(Params::new(3));
        let ok = Sample {
            interval_s: 1.0,
            nr_cpus: 24,
            stop_blocked: 1000,
            run_ns: 1_000_000_000,
            ..Default::default()
        };
        assert!(g.step(&livelock(), 1.0).is_none());
        assert!(g.step(&livelock(), 2.0).is_none());
        assert!(
            g.step(&ok, 3.0).is_none(),
            "a normal interval resets the streak"
        );
        assert_eq!(g.status().streak, 0);
        assert!(g.step(&livelock(), 4.0).is_none());
        assert!(g.step(&livelock(), 5.0).is_none());
        let t = g
            .step(&livelock(), 6.0)
            .expect("third consecutive interval trips");
        assert_eq!(t.t_s, 6.0);
        assert!(t.reason.contains("3 consecutive"), "{}", t.reason);
        // trips once
        assert!(g.step(&livelock(), 7.0).is_none());
        let st = g.status();
        assert_eq!(st.max_streak, 4);
        assert_eq!(st.suspicious_intervals, 6);
        assert_eq!(st.intervals, 7);
        assert!(st.tripped.is_some());
    }

    #[test]
    fn degenerate_intervals_neither_count_nor_reset() {
        let mut g = Guard::new(Params::new(2));
        assert!(g.step(&livelock(), 1.0).is_none());
        assert!(
            g.step(
                &Sample {
                    interval_s: 0.0,
                    ..livelock()
                },
                1.0
            )
            .is_none()
        );
        assert!(
            g.step(
                &Sample {
                    nr_cpus: 0,
                    ..livelock()
                },
                1.0
            )
            .is_none()
        );
        assert_eq!(g.status().streak, 1);
        assert!(g.step(&livelock(), 2.0).is_some());
    }

    #[test]
    fn thresholds_are_each_necessary() {
        let p = Params::new(5);
        let base = livelock();
        // low churn rate
        let s = Sample {
            stop_preempted: 24_000,
            run_ns: 40_000_000,
            ..base
        };
        assert!(assess(&Metrics::of(&s), &p).is_none());
        // tasks block (share 0.5)
        let s = Sample {
            stop_blocked: 490_549,
            ..base
        };
        assert!(assess(&Metrics::of(&s), &p).is_none());
        // runs are long enough (20 us per stop)
        let s = Sample {
            run_ns: 490_549 * 20_000,
            ..base
        };
        assert!(assess(&Metrics::of(&s), &p).is_none());
        // the preempted tasks come back through ops.enqueue (a sched_yield loop)
        let s = Sample {
            enqueue: 490_549,
            ..base
        };
        assert!(assess(&Metrics::of(&s), &p).is_none());
        // ... the yield spinners alone, without the enqueue condition, would trip
        let loose = Params {
            max_enqueue_per_preempt: f64::INFINITY,
            ..p
        };
        let y = Sample {
            interval_s: 1.0,
            nr_cpus: 4,
            stop_preempted: 309_559,
            stop_blocked: 142,
            run_ns: 1_592_800_000,
            enqueue: 309_656,
        };
        assert!(assess(&Metrics::of(&y), &loose).is_some());
        assert!(assess(&Metrics::of(&y), &p).is_none());
    }
}

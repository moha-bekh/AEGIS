//! Event counters exported by the BPF scheduler (per-CPU array, one slot per counter).

use serde::Serialize;
use std::collections::BTreeMap;

include!(concat!(env!("OUT_DIR"), "/counters.rs"));

/// Index of a counter by name (names come from intf.h, lower-cased, without AEGIS_CNT_).
pub fn index(name: &str) -> Option<usize> {
    COUNTER_NAMES.iter().position(|(n, _)| *n == name)
}

/// Sum one per-CPU map value (one native-endian u64 per CPU).
pub fn sum_percpu(per_cpu: &[Vec<u8>]) -> u64 {
    per_cpu
        .iter()
        .filter_map(|b| {
            b.get(..8)
                .map(|s| u64::from_ne_bytes(s.try_into().unwrap()))
        })
        .fold(0u64, |a, v| a.wrapping_add(v))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counters {
    pub values: Vec<u64>,
}

impl Counters {
    pub fn zero() -> Self {
        Self {
            values: vec![0; COUNTER_NAMES.len()],
        }
    }

    pub fn get(&self, name: &str) -> u64 {
        index(name)
            .and_then(|i| self.values.get(i).copied())
            .unwrap_or(0)
    }

    /// self - prev, per counter (counters are monotonic; saturate defensively).
    pub fn delta(&self, prev: &Counters) -> Counters {
        Counters {
            values: self
                .values
                .iter()
                .zip(prev.values.iter().chain(std::iter::repeat(&0)))
                .map(|(a, b)| a.saturating_sub(*b))
                .collect(),
        }
    }

    pub fn to_map(&self) -> BTreeMap<String, u64> {
        COUNTER_NAMES
            .iter()
            .zip(&self.values)
            .map(|((n, _), v)| (n.to_string(), *v))
            .collect()
    }

    /// Tasks currently inside sched_ext according to our callbacks (enable - disable).
    pub fn tasks_on_ext(&self) -> i64 {
        self.get("enable") as i64 - self.get("disable") as i64
    }
}

/// Derived, human-meaningful metrics over an interval.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Rates {
    pub interval_s: f64,
    pub wakeups_per_s: f64,
    pub direct_local_ratio: f64,
    pub enqueues_per_s: f64,
    pub dispatch_hit_ratio: f64,
    pub preemptions_per_s: f64,
    pub slice_expired_per_s: f64,
    pub blocks_per_s: f64,
    pub cpu_time_ms_per_s: f64,
}

fn ratio(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { a as f64 / b as f64 }
}

impl Rates {
    pub fn from_delta(d: &Counters, interval_s: f64) -> Rates {
        let per_s = |n: &str| {
            if interval_s > 0.0 {
                d.get(n) as f64 / interval_s
            } else {
                0.0
            }
        };
        Rates {
            interval_s,
            wakeups_per_s: per_s("select_cpu"),
            direct_local_ratio: ratio(d.get("direct_local"), d.get("select_cpu")),
            enqueues_per_s: per_s("enqueue"),
            dispatch_hit_ratio: ratio(d.get("dispatch_hit"), d.get("dispatch")),
            preemptions_per_s: per_s("stop_preempted"),
            slice_expired_per_s: per_s("stop_slice_expired"),
            blocks_per_s: per_s("stop_blocked"),
            cpu_time_ms_per_s: per_s("run_ns") / 1e6,
        }
    }

    pub fn line(&self, tasks_on_ext: i64) -> String {
        format!(
            "tasks={tasks_on_ext:<4} wake/s={:<8.0} direct={:>5.1}% enq/s={:<8.0} disp_hit={:>5.1}% preempt/s={:<7.0} slice_exp/s={:<7.0} block/s={:<8.0} cpu_ms/s={:.1}",
            self.wakeups_per_s,
            self.direct_local_ratio * 100.0,
            self.enqueues_per_s,
            self.dispatch_hit_ratio * 100.0,
            self.preemptions_per_s,
            self.slice_expired_per_s,
            self.blocks_per_s,
            self.cpu_time_ms_per_s
        )
    }
}

/// A consistency rule between counters. `exact` rules follow from a single callback updating
/// several counters together (a failure means a bug); approximate ones depend on callback
/// ordering across CPUs or on kernel paths that bypass the BPF scheduler (a failure is a WARN).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Invariant {
    pub name: &'static str,
    pub holds: bool,
    pub exact: bool,
    pub detail: String,
}

/// Evaluate invariants. Snapshots are not atomic across counters, so evaluate on the final
/// counters (after detach) for the exact rules; `nr_cpus` bounds in-flight transitions.
pub fn invariants(c: &Counters, nr_cpus: u64, elapsed_s: f64) -> Vec<Invariant> {
    let g = |n| c.get(n);
    let stops = g("stop_preempted") + g("stop_blocked");
    let quiesc = g("quiescent_sleep") + g("quiescent_other");
    let mut v = vec![
        Invariant {
            name: "dispatch_split",
            // Phase 20b: --fair-keep returns before hit/miss (prev kept on its CPU);
            // Phase 41: the fast exit (nothing queued anywhere) returns before them too.
            holds: g("dispatch")
                == g("dispatch_hit") + g("dispatch_miss") + g("fair_keep") + g("dispatch_empty"),
            exact: true,
            detail: format!(
                "dispatch={} hit={} miss={} fair_keep={} empty={}",
                g("dispatch"),
                g("dispatch_hit"),
                g("dispatch_miss"),
                g("fair_keep"),
                g("dispatch_empty")
            ),
        },
        Invariant {
            name: "slice_expired_subset",
            holds: g("stop_slice_expired") <= g("stop_preempted"),
            exact: true,
            detail: format!(
                "slice_expired={} preempted={}",
                g("stop_slice_expired"),
                g("stop_preempted")
            ),
        },
        Invariant {
            name: "enqueue_reasons_subset",
            holds: g("enqueue_wakeup") <= g("enqueue"),
            exact: false,
            detail: format!("wakeup={} enqueue={}", g("enqueue_wakeup"), g("enqueue")),
        },
        Invariant {
            name: "keep_prev_subset_of_miss",
            holds: g("keep_prev") <= g("dispatch_miss"),
            exact: true,
            detail: format!(
                "keep_prev={} dispatch_miss={}",
                g("keep_prev"),
                g("dispatch_miss")
            ),
        },
        Invariant {
            name: "direct_subset_of_select",
            holds: g("direct_local") <= g("select_cpu"),
            exact: true,
            detail: format!(
                "direct_local={} select_cpu={}",
                g("direct_local"),
                g("select_cpu")
            ),
        },
        Invariant {
            name: "accounting_records_match",
            holds: g("acct_mismatch") == 0,
            exact: false,
            detail: format!("acct_mismatch={}", g("acct_mismatch")),
        },
        Invariant {
            name: "running_vs_stopping",
            holds: g("running").abs_diff(stops) <= nr_cpus,
            exact: false,
            detail: format!(
                "running={} stopping={} (|diff| <= {nr_cpus} CPUs)",
                g("running"),
                stops
            ),
        },
        Invariant {
            name: "runnable_vs_quiescent",
            holds: g("runnable") >= quiesc,
            exact: false,
            detail: format!("runnable={} quiescent={}", g("runnable"), quiesc),
        },
        Invariant {
            name: "enable_disable_balanced",
            holds: g("enable") >= g("disable"),
            exact: false,
            detail: format!(
                "enable={} disable={} (equal after detach)",
                g("enable"),
                g("disable")
            ),
        },
        Invariant {
            name: "init_exit_balanced",
            holds: g("init_task") >= g("exit_task"),
            exact: false,
            detail: format!("init_task={} exit_task={}", g("init_task"), g("exit_task")),
        },
        Invariant {
            name: "autotune_slow_le_wakes",
            holds: g("at_wake_slow") <= g("at_wake_n"),
            exact: true,
            detail: format!(
                "at_wake_slow={} at_wake_n={}",
                g("at_wake_slow"),
                g("at_wake_n")
            ),
        },
        Invariant {
            name: "preempt_le_wakeups",
            holds: g("preempt_wake") <= g("enqueue_wakeup"),
            exact: true,
            detail: format!(
                "preempt_wake={} enqueue_wakeup={}",
                g("preempt_wake"),
                g("enqueue_wakeup")
            ),
        },
        Invariant {
            name: "dsq_inserts_le_enqueue",
            holds: g("enq_lat") + g("enq_batch") + g("preempt_wake") <= g("enqueue"),
            exact: true,
            detail: format!(
                "lat={} batch={} preempt={} enqueue={}",
                g("enq_lat"),
                g("enq_batch"),
                g("preempt_wake"),
                g("enqueue")
            ),
        },
        Invariant {
            name: "smt_moves_match_skips",
            // every declined re-grant leads to one ENQ_LAST enqueue (moved or kept locally)
            holds: g("smt_migrate") + g("enq_last_local") <= g("smt_skip_keep"),
            exact: false,
            detail: format!(
                "migrate={} local={} skip_keep={}",
                g("smt_migrate"),
                g("enq_last_local"),
                g("smt_skip_keep")
            ),
        },
        Invariant {
            name: "victim_local_le_preempt",
            // only a task preempted by a wakeup (one per preempt_wake) is re-queued locally
            holds: g("victim_local") <= g("preempt_wake"),
            exact: false,
            detail: format!(
                "victim_local={} preempt_wake={}",
                g("victim_local"),
                g("preempt_wake")
            ),
        },
        Invariant {
            name: "lat_timer_fire_le_arm",
            // one callback per successful start (a start is never issued while one is pending);
            // kicks are bounded by the waiters seen at each fire, failures must not happen
            holds: g("lat_timer_fire") <= g("lat_timer_arm") && g("lat_timer_err") == 0,
            exact: false,
            detail: format!(
                "arm={} fire={} kick={} err={}",
                g("lat_timer_arm"),
                g("lat_timer_fire"),
                g("lat_timer_kick"),
                g("lat_timer_err")
            ),
        },
        Invariant {
            name: "slice_ns_le_run_ns",
            // update_curr_scx() takes min(slice, delta) from the slice while sum_exec_runtime
            // gets the full delta: the slice can only under-count CPU time. Informative only:
            // under the adaptive policy SCX_ENQ_PREEMPT zeroes the victim's slice, which the
            // slice delta then counts as consumed (slice_ns > run_ns is expected there).
            holds: g("slice_ns") as f64 <= g("run_ns") as f64 * 1.01 + 1e6,
            exact: false,
            detail: format!(
                "slice_ns={} run_ns={} (gap = tick-granularity overrun)",
                g("slice_ns"),
                g("run_ns")
            ),
        },
        Invariant {
            name: "run_ns_le_oncpu_ns",
            // Informative only. run_ns excludes IRQ time, but oncpu_ns (running() -> stopping()
            // wall time) also misses the end of every run that ends in sleep: stopping() is
            // called from dequeue, before the actual switch (ext.c:2214). With millions of
            // very short runs (pingpong) run_ns exceeds oncpu_ns by ~5% while matching an
            // independent measurement (observer) to 0.003% (2026-11-13).
            holds: g("run_ns") as f64 <= g("oncpu_ns") as f64 * 1.01 + 1e6,
            exact: false,
            detail: format!("run_ns={} oncpu_ns={}", g("run_ns"), g("oncpu_ns")),
        },
    ];
    if elapsed_s > 0.0 {
        v.push(Invariant {
            name: "run_ns_le_capacity",
            holds: (g("run_ns") as f64) <= elapsed_s * nr_cpus as f64 * 1e9 * 1.01,
            exact: true,
            detail: format!(
                "run_ns={} capacity={:.0}",
                g("run_ns"),
                elapsed_s * nr_cpus as f64 * 1e9
            ),
        });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(pairs: &[(&str, u64)]) -> Counters {
        let mut c = Counters::zero();
        for (n, v) in pairs {
            c.values[index(n).unwrap()] = *v;
        }
        c
    }

    #[test]
    fn names_are_unique_and_match_intf() {
        let mut n: Vec<_> = COUNTER_NAMES.iter().map(|(n, _)| *n).collect();
        let len = n.len();
        n.sort();
        n.dedup();
        assert_eq!(n.len(), len, "duplicate counter names");
        for required in [
            "select_cpu",
            "enqueue",
            "dispatch",
            "stop_preempted",
            "enable",
            "run_ns",
        ] {
            assert!(index(required).is_some(), "{required} missing");
        }
        assert!(
            COUNTER_NAMES.iter().all(|(_, d)| !d.is_empty()),
            "every counter needs a description"
        );
    }

    #[test]
    fn slice_bounds_are_sane() {
        const { assert!(SLICE_MIN_NS < SLICE_DFL_NS && SLICE_DFL_NS < SLICE_MAX_NS) };
        assert_eq!(SLICE_MIN_NS, 50_000);
        assert_eq!(SLICE_DFL_NS, 20_000_000);
        assert_eq!(SLICE_MAX_NS, 100_000_000);
    }

    #[test]
    fn percpu_sum() {
        let v = vec![
            3u64.to_ne_bytes().to_vec(),
            4u64.to_ne_bytes().to_vec(),
            vec![],
        ];
        assert_eq!(sum_percpu(&v), 7);
    }

    #[test]
    fn delta_and_rates() {
        let a = with(&[
            ("select_cpu", 100),
            ("direct_local", 10),
            ("dispatch", 50),
            ("dispatch_hit", 40),
        ]);
        let b = with(&[
            ("select_cpu", 300),
            ("direct_local", 110),
            ("dispatch", 150),
            ("dispatch_hit", 90),
            ("run_ns", 2_000_000_000),
        ]);
        let d = b.delta(&a);
        assert_eq!(d.get("select_cpu"), 200);
        let r = Rates::from_delta(&d, 2.0);
        assert_eq!(r.wakeups_per_s, 100.0);
        assert!((r.direct_local_ratio - 0.5).abs() < 1e-9);
        assert!((r.dispatch_hit_ratio - 0.5).abs() < 1e-9);
        assert!((r.cpu_time_ms_per_s - 1000.0).abs() < 1e-9);
        assert!(r.line(3).starts_with("tasks=3"));
        // a counter going backwards (should not happen) saturates instead of panicking
        assert_eq!(a.delta(&b).get("select_cpu"), 0);
    }

    #[test]
    fn invariants_hold_on_consistent_counters() {
        let c = with(&[
            ("select_cpu", 100),
            ("direct_local", 60),
            ("enqueue", 70),
            ("enqueue_wakeup", 40),
            ("keep_prev", 5),
            ("dispatch", 50),
            ("dispatch_hit", 30),
            ("dispatch_miss", 20),
            ("runnable", 90),
            ("running", 120),
            ("stop_preempted", 70),
            ("stop_slice_expired", 10),
            ("stop_blocked", 49),
            ("quiescent_sleep", 85),
            ("quiescent_other", 2),
            ("run_ns", 900_000_000),
            ("slice_ns", 850_000_000),
            ("oncpu_ns", 950_000_000),
            ("init_task", 500),
            ("exit_task", 498),
            ("enable", 3),
            ("disable", 3),
        ]);
        let inv = invariants(&c, 24, 1.0);
        assert!(inv.iter().all(|i| i.holds), "{inv:#?}");
    }

    #[test]
    fn invariants_detect_inconsistencies() {
        let c = with(&[
            ("dispatch", 10),
            ("dispatch_hit", 3),
            ("dispatch_miss", 3),
            ("acct_mismatch", 1),
            ("run_ns", 30_000_000_000),
        ]);
        let bad: Vec<_> = invariants(&c, 2, 1.0)
            .into_iter()
            .filter(|i| !i.holds)
            .map(|i| i.name)
            .collect();
        assert!(bad.contains(&"dispatch_split"));
        assert!(bad.contains(&"accounting_records_match"));
        assert!(bad.contains(&"run_ns_le_capacity"));
        assert!(bad.contains(&"run_ns_le_oncpu_ns"));
        let t = with(&[("lat_timer_arm", 3), ("lat_timer_fire", 4)]);
        assert!(
            invariants(&t, 2, 1.0)
                .iter()
                .any(|i| i.name == "lat_timer_fire_le_arm" && !i.holds)
        );
    }

    #[test]
    fn tasks_on_ext() {
        assert_eq!(with(&[("enable", 5), ("disable", 2)]).tasks_on_ext(), 3);
    }
}

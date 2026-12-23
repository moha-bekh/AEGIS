//! Shared helpers for Aegis workloads and probes.
//!
//! Kept dependency-free (except `libc`) so probes stay cheap and their own
//! overhead is easy to reason about.

use std::time::Duration;

pub mod game;
pub mod media;
pub mod procstat;
pub mod rpc;
pub mod svc;
pub mod synth;

/// CPU time consumed by the calling thread (CLOCK_THREAD_CPUTIME_ID), in ns.
/// Unlike wall time, it does not advance while the thread is preempted or blocked,
/// so "work for X us" means X us of actual CPU even under contention.
pub fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid pointer to a stack timespec.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    assert_eq!(rc, 0, "clock_gettime(CLOCK_THREAD_CPUTIME_ID) failed");
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Kernel thread id of the calling thread (what /proc/<pid>/task/<tid> uses).
pub fn gettid() -> i32 {
    // SAFETY: gettid has no arguments and cannot fail.
    unsafe { libc::gettid() }
}

/// Quote and escape a string as a JSON string literal.
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Monotonic clock in nanoseconds (CLOCK_MONOTONIC, same clock the kernel
/// uses for timer expiry, so latency = observed - target is meaningful).
pub fn mono_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid pointer to a stack timespec.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    assert_eq!(rc, 0, "clock_gettime(CLOCK_MONOTONIC) failed");
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Sleep until an absolute CLOCK_MONOTONIC deadline (TIMER_ABSTIME), so that
/// drift does not accumulate between iterations.
pub fn sleep_until_ns(deadline_ns: u64) {
    let ts = libc::timespec {
        tv_sec: (deadline_ns / 1_000_000_000) as libc::time_t,
        tv_nsec: (deadline_ns % 1_000_000_000) as libc::c_long,
    };
    loop {
        // SAFETY: valid timespec pointer, null remainder is allowed with TIMER_ABSTIME.
        let rc = unsafe {
            libc::clock_nanosleep(
                libc::CLOCK_MONOTONIC,
                libc::TIMER_ABSTIME,
                &ts,
                std::ptr::null_mut(),
            )
        };
        if rc != libc::EINTR {
            return;
        }
    }
}

/// Set this thread's timer slack (ns). Non-RT tasks default to 50us of slack,
/// which the kernel adds to hrtimer expiry to batch wakeups; a latency probe
/// must remove it or it measures timer coalescing rather than scheduling.
/// Inherited by threads created afterwards. Returns the previous value.
pub fn set_timer_slack_ns(ns: u64) -> u64 {
    // SAFETY: PR_GET/SET_TIMERSLACK take plain integer arguments.
    unsafe {
        let prev = libc::prctl(libc::PR_GET_TIMERSLACK, 0, 0, 0, 0);
        libc::prctl(libc::PR_SET_TIMERSLACK, ns as libc::c_ulong, 0, 0, 0);
        prev.max(0) as u64
    }
}

/// Current scheduling policy of the calling thread (e.g. 0 = SCHED_OTHER, 7 = SCHED_EXT).
pub fn current_policy() -> i32 {
    // SAFETY: pid 0 means the calling thread.
    unsafe { libc::sched_getscheduler(0) }
}

pub fn policy_name(policy: i32) -> &'static str {
    match policy {
        0 => "SCHED_OTHER",
        1 => "SCHED_FIFO",
        2 => "SCHED_RR",
        3 => "SCHED_BATCH",
        5 => "SCHED_IDLE",
        6 => "SCHED_DEADLINE",
        7 => "SCHED_EXT",
        _ => "UNKNOWN",
    }
}

/// Summary statistics over latency samples (nanoseconds).
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub count: usize,
    pub min: u64,
    pub mean: f64,
    pub p50: u64,
    pub p90: u64,
    pub p95: u64,
    pub p99: u64,
    pub p999: u64,
    pub max: u64,
}

/// Nearest-rank percentile on a sorted slice. `q` in [0, 100].
pub fn percentile(sorted: &[u64], q: f64) -> u64 {
    assert!(!sorted.is_empty(), "percentile of empty set");
    assert!((0.0..=100.0).contains(&q));
    if q == 0.0 {
        return sorted[0];
    }
    let rank = ((q / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

pub fn summarize(samples: &mut [u64]) -> Option<Summary> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    let sum: u128 = samples.iter().map(|&v| v as u128).sum();
    Some(Summary {
        count: samples.len(),
        min: samples[0],
        mean: sum as f64 / samples.len() as f64,
        p50: percentile(samples, 50.0),
        p90: percentile(samples, 90.0),
        p95: percentile(samples, 95.0),
        p99: percentile(samples, 99.0),
        p999: percentile(samples, 99.9),
        max: *samples.last().unwrap(),
    })
}

impl Summary {
    /// Minimal hand-written JSON (avoids a serde dependency for one struct).
    pub fn to_json(&self) -> String {
        format!(
            "{{\"count\":{},\"min_ns\":{},\"mean_ns\":{:.1},\"p50_ns\":{},\"p90_ns\":{},\"p95_ns\":{},\"p99_ns\":{},\"p999_ns\":{},\"max_ns\":{}}}",
            self.count,
            self.min,
            self.mean,
            self.p50,
            self.p90,
            self.p95,
            self.p99,
            self.p999,
            self.max
        )
    }
}

pub fn parse_duration_arg(s: &str) -> Result<Duration, String> {
    let (num, unit) = s
        .find(|c: char| !c.is_ascii_digit())
        .map_or((s, "s"), |i| s.split_at(i));
    let n: u64 = num.parse().map_err(|_| format!("invalid duration: {s}"))?;
    match unit {
        "ns" => Ok(Duration::from_nanos(n)),
        "us" => Ok(Duration::from_micros(n)),
        "ms" => Ok(Duration::from_millis(n)),
        "s" => Ok(Duration::from_secs(n)),
        _ => Err(format!("unknown duration unit in {s} (use ns/us/ms/s)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_nearest_rank() {
        let v: Vec<u64> = (1..=100).collect();
        assert_eq!(percentile(&v, 0.0), 1);
        assert_eq!(percentile(&v, 50.0), 50);
        assert_eq!(percentile(&v, 99.0), 99);
        assert_eq!(percentile(&v, 100.0), 100);
        assert_eq!(percentile(&[7], 99.9), 7);
    }

    #[test]
    fn summarize_basic() {
        let mut v = vec![5, 1, 3, 2, 4];
        let s = summarize(&mut v).unwrap();
        assert_eq!((s.count, s.min, s.max, s.p50), (5, 1, 5, 3));
        assert!((s.mean - 3.0).abs() < 1e-9);
        assert!(summarize(&mut []).is_none());
    }

    #[test]
    fn json_is_well_formed_shape() {
        let mut v = vec![10, 20];
        let j = summarize(&mut v).unwrap().to_json();
        assert!(j.starts_with('{') && j.ends_with('}'));
        assert!(j.contains("\"p99_ns\":20"));
    }

    #[test]
    fn durations() {
        assert_eq!(
            parse_duration_arg("250us").unwrap(),
            Duration::from_micros(250)
        );
        assert_eq!(parse_duration_arg("3").unwrap(), Duration::from_secs(3));
        assert_eq!(parse_duration_arg("2ms").unwrap(), Duration::from_millis(2));
        assert!(parse_duration_arg("5h").is_err());
        assert!(parse_duration_arg("x").is_err());
    }

    #[test]
    fn json_str_escapes() {
        assert_eq!(json_str("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
        assert_eq!(json_str("\u{1}"), "\"\\u0001\"");
    }

    #[test]
    fn sleep_until_does_not_return_early() {
        let target = mono_ns() + 2_000_000;
        sleep_until_ns(target);
        assert!(mono_ns() >= target);
    }
}

//! scale-load: Phase 18 scale and robustness workloads (docs/phase-18.md).
//!
//! Modes (all bounded in time and/or count, unprivileged, inherit the caller's policy):
//!   sleepers  N periodic threads (sleep until a random deadline, short CPU burst); per-thread
//!             fixed-size log2 histogram of wakeup lateness, so 10 000 threads cost little memory
//!   fork      bounded fork storm: at most --concurrency live children, --total in all, paced at
//!             --rate per second (0 = as fast as possible); each child spins --work then _exit,
//!             or execs --exec PATH (exec storm)
//!   threads   bounded thread create/exit storm (same knobs, threads instead of processes)
//!   yield     N threads calling sched_yield() in a loop (legitimate busy-waiters: false-positive
//!             check for the progress guard)
//!
//! Output: one JSON object (schema "aegis.scale/v1") on stdout; summary on stderr.

use aegis_workloads::synth::{Rng, work_cpu_ns};
use aegis_workloads::{current_policy, mono_ns, parse_duration_arg, policy_name, sleep_until_ns};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

const USAGE: &str = "\
usage: scale-load <MODE> [options]
modes: sleepers | fork | threads | yield
  --duration D       max run time (default 10s, max 3600s)
  --threads N        sleepers/yield: thread count (default 100, max 20000)
  --period-min D --period-max D   sleepers: wakeup interval (default 10ms..100ms)
  --work D           CPU burst per wakeup / per child (default 50us)
  --total N          fork/threads: children to create in all (default 10000)
  --concurrency N    fork/threads: max live children (default 64)
  --rate R           fork/threads: creations per second, 0 = unpaced (default 0)
  --exec PATH        fork: the child execs PATH (no arguments) instead of spinning
  --stack-kb K       thread stack size (default 64)
  --seed S --label NAME
Durations take ns/us/ms/s suffixes.";

#[derive(Debug, Clone)]
struct Args {
    mode: String,
    duration: Duration,
    threads: usize,
    period_min: Duration,
    period_max: Duration,
    work: Duration,
    total: u64,
    concurrency: u64,
    rate: f64,
    exec: Option<String>,
    stack_kb: usize,
    seed: u64,
    label: String,
}

fn die(msg: &str) -> ! {
    eprintln!("scale-load: {msg}\n{USAGE}");
    std::process::exit(2);
}

fn parse(argv: &[String]) -> Args {
    let mut a = Args {
        mode: String::new(),
        duration: Duration::from_secs(10),
        threads: 100,
        period_min: Duration::from_millis(10),
        period_max: Duration::from_millis(100),
        work: Duration::from_micros(50),
        total: 10_000,
        concurrency: 64,
        rate: 0.0,
        exec: None,
        stack_kb: 64,
        seed: 1,
        label: String::new(),
    };
    let mut it = argv.iter();
    while let Some(k) = it.next() {
        if !k.starts_with('-') && a.mode.is_empty() {
            a.mode = k.clone();
            continue;
        }
        if k == "-h" || k == "--help" {
            println!("{USAGE}");
            std::process::exit(0);
        }
        let v = it
            .next()
            .unwrap_or_else(|| die(&format!("{k} needs a value")));
        let dur = |v: &str| parse_duration_arg(v).unwrap_or_else(|e| die(&e));
        let num = |v: &str| {
            v.parse::<u64>()
                .unwrap_or_else(|_| die(&format!("bad number {v}")))
        };
        match k.as_str() {
            "--duration" => a.duration = dur(v),
            "--threads" => a.threads = num(v) as usize,
            "--period-min" => a.period_min = dur(v),
            "--period-max" => a.period_max = dur(v),
            "--work" => a.work = dur(v),
            "--total" => a.total = num(v),
            "--concurrency" => a.concurrency = num(v),
            "--rate" => a.rate = v.parse().unwrap_or_else(|_| die("bad --rate")),
            "--exec" => a.exec = Some(v.clone()),
            "--stack-kb" => a.stack_kb = num(v) as usize,
            "--seed" => a.seed = num(v),
            "--label" => a.label = v.clone(),
            _ => die(&format!("unknown option {k}")),
        }
    }
    if !["sleepers", "fork", "threads", "yield"].contains(&a.mode.as_str()) {
        die("mode must be sleepers, fork, threads or yield");
    }
    if a.duration.is_zero() || a.duration > Duration::from_secs(3600) {
        die("--duration must be in (0, 3600s]");
    }
    if a.threads == 0 || a.threads > 20_000 {
        die("--threads must be in [1, 20000]");
    }
    if a.period_min.is_zero() || a.period_min > a.period_max {
        die("need 0 < --period-min <= --period-max");
    }
    if a.concurrency == 0 || a.concurrency > 10_000 || a.total == 0 {
        die("--concurrency in [1, 10000], --total >= 1");
    }
    if a.stack_kb < 16 {
        die("--stack-kb must be >= 16");
    }
    a
}

/// log2 histogram of lateness in us: bucket 0 < 1 us, bucket i in [2^(i-1), 2^i) us.
const NB: usize = 32;
fn bucket(ns: u64) -> usize {
    let us = ns / 1000;
    if us == 0 {
        0
    } else {
        (64 - us.leading_zeros() as usize).min(NB - 1)
    }
}
/// Upper bound (us) of the bucket holding quantile q of the merged histogram.
fn hist_quantile(h: &[u64; NB], q: f64) -> u64 {
    let n: u64 = h.iter().sum();
    if n == 0 {
        return 0;
    }
    let target = ((n as f64) * q).ceil().max(1.0) as u64;
    let mut acc = 0;
    for (i, c) in h.iter().enumerate() {
        acc += c;
        if acc >= target {
            return if i == 0 { 1 } else { 1u64 << i };
        }
    }
    1u64 << (NB - 1)
}

fn spawn_with_stack<F: FnOnce() -> T + Send + 'static, T: Send + 'static>(
    kb: usize,
    f: F,
) -> std::io::Result<std::thread::JoinHandle<T>> {
    std::thread::Builder::new().stack_size(kb * 1024).spawn(f)
}

fn sleepers(a: &Args) -> String {
    let start = mono_ns() + 100_000_000 + a.threads as u64 * 20_000; // let every thread spawn
    let end = start + a.duration.as_nanos() as u64;
    let mut hs = Vec::with_capacity(a.threads);
    let mut spawn_fail = 0u64;
    for i in 0..a.threads {
        let (pmin, pmax, work, seed) = (
            a.period_min.as_nanos() as u64,
            a.period_max.as_nanos() as u64,
            a.work.as_nanos() as u64,
            a.seed,
        );
        match spawn_with_stack(a.stack_kb, move || {
            let mut rng = Rng::for_thread(seed, i);
            let mut h = [0u64; NB];
            let mut max = 0u64;
            let mut st = 1u64;
            // stagger the first deadline over one period so wakeups do not align
            let mut next = start + rng.range_inclusive(0, pmax);
            while next < end {
                sleep_until_ns(next);
                let late = mono_ns().saturating_sub(next);
                h[bucket(late)] += 1;
                max = max.max(late);
                work_cpu_ns(work, &mut st);
                next += rng.range_inclusive(pmin, pmax);
            }
            (h, max)
        }) {
            Ok(j) => hs.push(j),
            Err(_) => spawn_fail += 1,
        }
    }
    let mut h = [0u64; NB];
    let mut max = 0u64;
    for j in hs {
        if let Ok((th, tm)) = j.join() {
            for (a, b) in h.iter_mut().zip(th.iter()) {
                *a += b;
            }
            max = max.max(tm);
        }
    }
    let n: u64 = h.iter().sum();
    eprintln!(
        "scale-load sleepers: {} threads ({} spawn failures), {n} wakeups, lateness p50<={}us p99<={}us p99.9<={}us max={}us",
        a.threads - spawn_fail as usize,
        spawn_fail,
        hist_quantile(&h, 0.5),
        hist_quantile(&h, 0.99),
        hist_quantile(&h, 0.999),
        max / 1000
    );
    format!(
        "\"threads_started\":{},\"spawn_failures\":{spawn_fail},\"wakeups\":{n},\"lateness_us\":{{\"p50_le\":{},\"p99_le\":{},\"p999_le\":{},\"max\":{}}},\"hist_log2_us\":{:?}",
        a.threads - spawn_fail as usize,
        hist_quantile(&h, 0.5),
        hist_quantile(&h, 0.99),
        hist_quantile(&h, 0.999),
        max / 1000,
        h
    )
}

fn yielders(a: &Args) -> String {
    let stop = Arc::new(AtomicBool::new(false));
    let total = Arc::new(AtomicU64::new(0));
    let hs: Vec<_> = (0..a.threads)
        .filter_map(|_| {
            let (stop, total) = (stop.clone(), total.clone());
            spawn_with_stack(a.stack_kb, move || {
                let mut n = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    // SAFETY: sched_yield has no arguments.
                    unsafe { libc::sched_yield() };
                    n += 1;
                }
                total.fetch_add(n, Ordering::Relaxed);
            })
            .ok()
        })
        .collect();
    let started = hs.len();
    std::thread::sleep(a.duration);
    stop.store(true, Ordering::Relaxed);
    for h in hs {
        let _ = h.join();
    }
    let y = total.load(Ordering::Relaxed);
    let per_s = y as f64 / a.duration.as_secs_f64();
    eprintln!("scale-load yield: {started} threads, {y} yields ({per_s:.0}/s)");
    format!("\"threads_started\":{started},\"yields\":{y},\"yields_per_s\":{per_s:.0}")
}

/// Pacing helper: the creation k is due at t0 + k / rate.
fn pace(t0: u64, k: u64, rate: f64) {
    if rate > 0.0 {
        sleep_until_ns(t0 + (k as f64 * 1e9 / rate) as u64);
    }
}

fn forks(a: &Args) -> String {
    let t0 = mono_ns();
    let end = t0 + a.duration.as_nanos() as u64;
    let work = a.work.as_nanos() as u64;
    let exec = a
        .exec
        .as_ref()
        .map(|p| std::ffi::CString::new(p.as_str()).unwrap());
    let (mut created, mut failed, mut reaped, mut bad_exit) = (0u64, 0u64, 0u64, 0u64);
    let mut live = 0u64;
    let mut max_fork_ns = 0u64;
    let reap = |blocking: bool, live: &mut u64, reaped: &mut u64, bad: &mut u64| loop {
        let mut status = 0;
        // SAFETY: plain waitpid on any child.
        let r = unsafe { libc::waitpid(-1, &mut status, if blocking { 0 } else { libc::WNOHANG }) };
        if r <= 0 {
            return;
        }
        *live -= 1;
        *reaped += 1;
        if !(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0) {
            *bad += 1;
        }
        if blocking {
            return;
        }
    };
    while created < a.total && mono_ns() < end {
        while live >= a.concurrency {
            reap(true, &mut live, &mut reaped, &mut bad_exit);
        }
        pace(t0, created, a.rate);
        let f0 = mono_ns();
        // SAFETY: the child only spins on clock_gettime / execs / _exits (async-signal-safe).
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            if let Some(p) = &exec {
                let argv = [p.as_ptr(), std::ptr::null()];
                // SAFETY: NUL-terminated argv; on failure fall through to _exit(127).
                unsafe { libc::execv(p.as_ptr(), argv.as_ptr()) };
                unsafe { libc::_exit(127) };
            }
            let mut st = 1u64;
            work_cpu_ns(work, &mut st);
            // SAFETY: terminate the child without running the parent's destructors.
            unsafe { libc::_exit(0) };
        }
        max_fork_ns = max_fork_ns.max(mono_ns() - f0);
        if pid < 0 {
            failed += 1;
            std::thread::sleep(Duration::from_millis(1));
        } else {
            created += 1;
            live += 1;
        }
        reap(false, &mut live, &mut reaped, &mut bad_exit);
    }
    while live > 0 {
        reap(true, &mut live, &mut reaped, &mut bad_exit);
    }
    let el = (mono_ns() - t0) as f64 / 1e9;
    eprintln!(
        "scale-load fork: {created} created ({:.0}/s), {failed} fork failures, {reaped} reaped, {bad_exit} bad exits, max fork {} us, {el:.1}s",
        created as f64 / el,
        max_fork_ns / 1000
    );
    format!(
        "\"created\":{created},\"fork_failures\":{failed},\"reaped\":{reaped},\"bad_exits\":{bad_exit},\"per_s\":{:.0},\"max_fork_us\":{},\"elapsed_s\":{el:.3}",
        created as f64 / el,
        max_fork_ns / 1000
    )
}

fn thread_storm(a: &Args) -> String {
    let t0 = mono_ns();
    let end = t0 + a.duration.as_nanos() as u64;
    let work = a.work.as_nanos() as u64;
    let (mut created, mut failed) = (0u64, 0u64);
    let mut live: std::collections::VecDeque<std::thread::JoinHandle<()>> =
        std::collections::VecDeque::new();
    while created < a.total && mono_ns() < end {
        if live.len() as u64 >= a.concurrency {
            let _ = live.pop_front().unwrap().join();
        }
        pace(t0, created, a.rate);
        match spawn_with_stack(a.stack_kb, move || {
            let mut st = 1u64;
            work_cpu_ns(work, &mut st);
        }) {
            Ok(h) => {
                created += 1;
                live.push_back(h);
            }
            Err(_) => failed += 1,
        }
    }
    for h in live {
        let _ = h.join();
    }
    let el = (mono_ns() - t0) as f64 / 1e9;
    eprintln!(
        "scale-load threads: {created} created ({:.0}/s), {failed} failures, {el:.1}s",
        created as f64 / el
    );
    format!(
        "\"created\":{created},\"spawn_failures\":{failed},\"per_s\":{:.0},\"elapsed_s\":{el:.3}",
        created as f64 / el
    )
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let a = parse(&argv);
    let pol = current_policy();
    let body = match a.mode.as_str() {
        "sleepers" => sleepers(&a),
        "fork" => forks(&a),
        "threads" => thread_storm(&a),
        _ => yielders(&a),
    };
    println!(
        "{{\"schema\":\"aegis.scale/v1\",\"mode\":\"{}\",\"label\":{},\"policy\":\"{}\",\"params\":{{\"duration_s\":{},\"threads\":{},\"period_min_ns\":{},\"period_max_ns\":{},\"work_ns\":{},\"total\":{},\"concurrency\":{},\"rate\":{},\"exec\":{},\"seed\":{}}},{body}}}",
        a.mode,
        aegis_workloads::json_str(&a.label),
        policy_name(pol),
        a.duration.as_secs_f64(),
        a.threads,
        a.period_min.as_nanos(),
        a.period_max.as_nanos(),
        a.work.as_nanos(),
        a.total,
        a.concurrency,
        a.rate,
        a.exec
            .as_deref()
            .map(aegis_workloads::json_str)
            .unwrap_or("null".into()),
        a.seed
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_and_quantiles() {
        assert_eq!(bucket(0), 0);
        assert_eq!(bucket(999), 0);
        assert_eq!(bucket(1_000), 1);
        assert_eq!(bucket(3_000), 2);
        assert_eq!(bucket(u64::MAX), NB - 1);
        let mut h = [0u64; NB];
        h[1] = 99;
        h[10] = 1;
        assert_eq!(hist_quantile(&h, 0.5), 2);
        assert_eq!(hist_quantile(&h, 0.99), 2);
        assert_eq!(hist_quantile(&h, 1.0), 1024);
        assert_eq!(hist_quantile(&[0; NB], 0.5), 0);
    }
}

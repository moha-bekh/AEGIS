//! wakeup-probe: unprivileged timer-wakeup latency probe.
//!
//! Each thread repeatedly sleeps until an absolute CLOCK_MONOTONIC deadline
//! and measures `observed_wakeup - deadline`. That overshoot is the sum of
//! timer expiry slack + hrtimer/IRQ latency + *runqueue wait until the
//! scheduler actually runs the thread*. Under CPU contention the last term
//! dominates, which is the "interactive tail latency" Aegis wants to improve.
//!
//! It runs under whatever policy it inherits: launch it with `chrt -e 0 ...`
//! to make it a SCHED_EXT task (only scheduled by a BPF scheduler if one is
//! loaded; otherwise the fair class runs it).
//!
//! Output: one JSON object on stdout (machine-readable), human summary on stderr.

use aegis_workloads::synth::Rng;
use aegis_workloads::{
    current_policy, mono_ns, parse_duration_arg, policy_name, set_timer_slack_ns, sleep_until_ns,
    summarize,
};
use std::time::Duration;

struct Args {
    period: Duration,
    duration: Duration,
    threads: usize,
    warmup: Duration,
    label: String,
    jitter: Duration,
    seed: u64,
}

fn usage() -> ! {
    eprintln!(
        "usage: wakeup-probe [--period 1ms] [--duration 10s] [--threads 1] [--warmup 500ms] [--label NAME]\n\
         \x20                   [--jitter 0] [--seed 1]\n\
         --jitter D adds a uniform random delay in [0, D] to every period, so the wakeups do not\n\
         phase-lock with the scheduler tick (period == 1/HZ). Deterministic per --seed.\n\
         Prints a JSON summary of wakeup latency (ns) to stdout."
    );
    std::process::exit(2);
}

fn parse_args() -> Args {
    let mut a = Args {
        period: Duration::from_millis(1),
        duration: Duration::from_secs(10),
        threads: 1,
        warmup: Duration::from_millis(500),
        label: "wakeup-probe".into(),
        jitter: Duration::ZERO,
        seed: 1,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| usage());
        match flag.as_str() {
            "--period" => {
                a.period = parse_duration_arg(&val()).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    usage()
                })
            }
            "--duration" => {
                a.duration = parse_duration_arg(&val()).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    usage()
                })
            }
            "--warmup" => {
                a.warmup = parse_duration_arg(&val()).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    usage()
                })
            }
            "--threads" => a.threads = val().parse().unwrap_or_else(|_| usage()),
            "--label" => a.label = val(),
            "--jitter" => {
                a.jitter = parse_duration_arg(&val()).unwrap_or_else(|e| {
                    eprintln!("{e}");
                    usage()
                })
            }
            "--seed" => a.seed = val().parse().unwrap_or_else(|_| usage()),
            "-h" | "--help" => usage(),
            _ => usage(),
        }
    }
    if a.threads == 0 || a.period.is_zero() || a.jitter > a.period * 10 {
        usage();
    }
    a
}

/// One measuring thread. Samples are pre-allocated so the hot loop never allocates.
fn run_thread(
    period_ns: u64,
    jitter_ns: u64,
    mut rng: Rng,
    start_ns: u64,
    warmup_ns: u64,
    end_ns: u64,
) -> (Vec<u64>, u64) {
    let mut step = || {
        period_ns
            + if jitter_ns > 0 {
                rng.range_inclusive(0, jitter_ns)
            } else {
                0
            }
    };
    let cap = ((end_ns - start_ns) / period_ns + 16) as usize;
    let mut samples = Vec::with_capacity(cap);
    let mut missed = 0u64; // deadlines already in the past when we woke (overran a full period)
    let mut deadline = start_ns + step();
    while deadline < end_ns {
        sleep_until_ns(deadline);
        let now = mono_ns();
        let lat = now.saturating_sub(deadline);
        if deadline >= start_ns + warmup_ns {
            samples.push(lat);
        }
        deadline += step();
        // If we overslept past following deadlines, skip them (count as missed) instead of bursting.
        while deadline <= now {
            missed += 1;
            deadline += step();
        }
    }
    (samples, missed)
}

fn main() {
    let a = parse_args();
    // Must happen before spawning threads: timer slack is inherited at clone().
    let default_slack_ns = set_timer_slack_ns(1);
    let period_ns = a.period.as_nanos() as u64;
    let warmup_ns = a.warmup.as_nanos() as u64;
    let start_ns = mono_ns();
    let end_ns = start_ns + warmup_ns + a.duration.as_nanos() as u64;
    let policy = current_policy();

    let jitter_ns = a.jitter.as_nanos() as u64;
    let handles: Vec<_> = (0..a.threads)
        .map(|i| {
            let rng = Rng::for_thread(a.seed, i);
            std::thread::spawn(move || {
                run_thread(period_ns, jitter_ns, rng, start_ns, warmup_ns, end_ns)
            })
        })
        .collect();

    let mut all = Vec::new();
    let mut missed = 0;
    for h in handles {
        let (s, m) = h.join().expect("probe thread panicked");
        all.extend(s);
        missed += m;
    }

    let Some(sum) = summarize(&mut all) else {
        eprintln!("no samples collected (duration too short?)");
        std::process::exit(1);
    };
    eprintln!(
        "[{}] policy={} threads={} period={:?}: n={} p50={:.1}us p99={:.1}us p99.9={:.1}us max={:.1}us missed={}",
        a.label,
        policy_name(policy),
        a.threads,
        a.period,
        sum.count,
        sum.p50 as f64 / 1e3,
        sum.p99 as f64 / 1e3,
        sum.p999 as f64 / 1e3,
        sum.max as f64 / 1e3,
        missed
    );
    println!(
        "{{\"probe\":\"wakeup-probe\",\"label\":\"{}\",\"policy\":\"{}\",\"threads\":{},\"period_ns\":{},\"jitter_ns\":{},\"seed\":{},\"duration_ns\":{},\"warmup_ns\":{},\"missed_periods\":{},\"timer_slack_ns\":1,\"default_timer_slack_ns\":{},\"latency\":{}}}",
        a.label.replace('"', "'"),
        policy_name(policy),
        a.threads,
        period_ns,
        jitter_ns,
        a.seed,
        a.duration.as_nanos(),
        warmup_ns,
        missed,
        default_slack_ns,
        sum.to_json()
    );
}

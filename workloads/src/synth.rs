//! Building blocks for `synth-load`: deterministic PRNG, argument parsing and
//! validation, the `mixed` phase plan, and the fixed-cost CPU work kernel.
//!
//! Everything here is pure (no threads, no syscalls except clocks) so it can be
//! unit-tested; the binary only wires it to threads and pipes.

use crate::{parse_duration_arg, thread_cpu_ns};
use std::time::Duration;

/// Upper bound on `--duration`: a synthetic load must never run unattended for long.
pub const MAX_DURATION: Duration = Duration::from_secs(600);
/// Upper bound on `--threads`.
pub const MAX_THREADS: usize = 1024;
/// Minimum sleep for `sleepy`: below this it is no longer a "mostly blocked" task.
pub const SLEEPY_MIN_SLEEP: Duration = Duration::from_millis(50);
/// Iterations of the mixing loop in one work unit (~2 us on a Ryzen 9 3900X).
pub const UNIT_ITERS: u32 = 1024;

// ---------------------------------------------------------------------------
// PRNG: xoshiro256** seeded through SplitMix64 (public-domain reference
// algorithms by Blackman & Vigna). Implemented locally to avoid a dependency
// and to keep the sequence stable across crate versions.
// ---------------------------------------------------------------------------

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[derive(Debug, Clone)]
pub struct Rng {
    s: [u64; 4],
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut sm = seed;
        let s = [
            splitmix64(&mut sm),
            splitmix64(&mut sm),
            splitmix64(&mut sm),
            splitmix64(&mut sm),
        ];
        Rng { s }
    }

    /// Independent stream for thread `index` derived from the global seed.
    pub fn for_thread(seed: u64, index: usize) -> Self {
        let mut sm = seed ^ (index as u64).wrapping_mul(0xD1B5_4A32_D192_ED03);
        Rng::new(splitmix64(&mut sm))
    }

    pub fn next_u64(&mut self) -> u64 {
        let result = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    /// Uniform integer in `[lo, hi]` (inclusive). Uses the multiply-shift
    /// reduction; the bias is < 2^-64 * range, negligible here.
    pub fn range_inclusive(&mut self, lo: u64, hi: u64) -> u64 {
        assert!(lo <= hi, "empty range");
        let span = hi - lo;
        if span == u64::MAX {
            return self.next_u64();
        }
        lo + ((self.next_u64() as u128 * (span as u128 + 1)) >> 64) as u64
    }
}

// ---------------------------------------------------------------------------
// Workload kinds and parameters
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    CpuBurn,
    Interactive,
    Sleepy,
    IoPipe,
    IoDisk,
    Mixed,
    PingPong,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::CpuBurn,
        Kind::Interactive,
        Kind::Sleepy,
        Kind::IoPipe,
        Kind::IoDisk,
        Kind::Mixed,
        Kind::PingPong,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::CpuBurn => "cpu-burn",
            Kind::Interactive => "interactive",
            Kind::Sleepy => "sleepy",
            Kind::IoPipe => "io-pipe",
            Kind::IoDisk => "io-disk",
            Kind::Mixed => "mixed",
            Kind::PingPong => "pingpong",
        }
    }

    pub fn parse(s: &str) -> Result<Kind, String> {
        Kind::ALL
            .into_iter()
            .find(|k| k.name() == s)
            .ok_or_else(|| format!("unknown kind: {s}"))
    }
}

/// A phase of the `mixed` workload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Cpu,
    Interactive,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Cpu => "cpu-burn",
            Phase::Interactive => "interactive",
        }
    }

    fn other(self) -> Phase {
        match self {
            Phase::Cpu => Phase::Interactive,
            Phase::Interactive => Phase::Cpu,
        }
    }
}

/// Inclusive range of durations, sampled uniformly at ns granularity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DurRange {
    pub min: Duration,
    pub max: Duration,
}

impl DurRange {
    pub const fn new(min: Duration, max: Duration) -> Self {
        DurRange { min, max }
    }

    pub fn sample_ns(&self, rng: &mut Rng) -> u64 {
        rng.range_inclusive(self.min.as_nanos() as u64, self.max.as_nanos() as u64)
    }

    fn to_json(self) -> String {
        format!(
            "{{\"min_ns\":{},\"max_ns\":{}}}",
            self.min.as_nanos(),
            self.max.as_nanos()
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    pub kind: Kind,
    pub threads: usize,
    pub duration: Duration,
    pub seed: u64,
    pub label: String,
    /// interactive / mixed: interval between periodic wakeups.
    pub period: DurRange,
    /// CPU time of one work burst (interactive, sleepy, io-pipe, mixed, pingpong).
    pub work: DurRange,
    /// sleepy: sleep between bursts.
    pub sleep: DurRange,
    /// io-pipe: messages per second sent to each worker by the feeder thread.
    pub rate_hz: u64,
    /// mixed: length of each phase and which comes first.
    pub cpu_phase: Duration,
    pub interactive_phase: Duration,
    pub first_phase: Phase,
    /// io-disk: data file read with O_DIRECT (created and filled if missing) and its size.
    pub file: Option<String>,
    pub file_size: u64,
    /// interactive / mixed: probability (permille) that a burst is `long_work` instead.
    pub long_pm: u64,
    pub long_work: Duration,
    /// interactive / mixed: KiB of a private buffer walked (one write per cache line) after each
    /// burst; its duration measures how warm the cache was (Phase 07 locality).
    pub touch_kb: u64,
}

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
const fn us(n: u64) -> Duration {
    Duration::from_micros(n)
}

impl Params {
    /// Defaults for a kind (before command-line overrides).
    pub fn defaults(kind: Kind) -> Params {
        Params {
            kind,
            threads: if kind == Kind::PingPong { 2 } else { 1 },
            duration: Duration::from_secs(10),
            seed: 1,
            label: kind.name().to_string(),
            period: DurRange::new(ms(1), ms(16)),
            work: if kind == Kind::PingPong {
                DurRange::new(Duration::ZERO, Duration::ZERO)
            } else if kind == Kind::IoDisk {
                // I/O-bound: short CPU work per ~50 us NVMe read
                DurRange::new(us(5), us(20))
            } else {
                DurRange::new(us(50), us(500))
            },
            sleep: DurRange::new(ms(50), ms(200)),
            rate_hz: 200,
            cpu_phase: Duration::from_secs(2),
            interactive_phase: Duration::from_secs(2),
            first_phase: Phase::Cpu,
            file: None,
            file_size: 256 << 20,
            long_pm: 0,
            long_work: ms(10),
            touch_kb: 0,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.threads == 0 || self.threads > MAX_THREADS {
            return Err(format!("--threads must be in 1..={MAX_THREADS}"));
        }
        if self.kind == Kind::PingPong && !self.threads.is_multiple_of(2) {
            return Err("pingpong needs an even --threads (pairs)".into());
        }
        if self.duration.is_zero() || self.duration > MAX_DURATION {
            return Err(format!(
                "--duration must be in (0, {}s]",
                MAX_DURATION.as_secs()
            ));
        }
        for (name, r) in [
            ("period", self.period),
            ("work", self.work),
            ("sleep", self.sleep),
        ] {
            if r.min > r.max {
                return Err(format!("--{name}-min must be <= --{name}-max"));
            }
        }
        match self.kind {
            Kind::Interactive | Kind::Mixed if self.period.min.is_zero() => {
                return Err("--period-min must be > 0".into());
            }
            Kind::Sleepy if self.sleep.min < SLEEPY_MIN_SLEEP => {
                return Err(format!(
                    "sleepy requires --sleep-min >= {}ms",
                    SLEEPY_MIN_SLEEP.as_millis()
                ));
            }
            Kind::IoPipe if self.rate_hz == 0 || self.rate_hz > 100_000 => {
                return Err("--rate must be in 1..=100000".into());
            }
            Kind::IoDisk if self.file_size < (1 << 20) || self.file_size > (16 << 30) => {
                return Err("--file-size must be in [1 MiB, 16 GiB]".into());
            }
            Kind::Mixed if self.cpu_phase.is_zero() || self.interactive_phase.is_zero() => {
                return Err("--cpu-phase and --interactive-phase must be > 0".into());
            }
            _ => {}
        }
        if self.touch_kb > 65536 {
            return Err("--touch-kb must be <= 65536".into());
        }
        if self.long_pm > 1000 || self.long_work > Duration::from_secs(1) {
            return Err("--long-pm must be <= 1000 and --long-work <= 1s".into());
        }
        if self.work.max > Duration::from_secs(1) {
            return Err("--work-max must be <= 1s".into());
        }
        Ok(())
    }

    /// Kind-relevant parameters as a JSON object (ground truth for analysis).
    pub fn to_json(&self) -> String {
        let mut f = vec![
            format!("\"threads\":{}", self.threads),
            format!("\"duration_ns\":{}", self.duration.as_nanos()),
        ];
        match self.kind {
            Kind::CpuBurn => {}
            Kind::Interactive => {
                f.push(format!("\"period\":{}", self.period.to_json()));
                f.push(format!("\"work\":{}", self.work.to_json()));
                f.push(format!("\"long_pm\":{}", self.long_pm));
                f.push(format!("\"long_work_ns\":{}", self.long_work.as_nanos()));
                f.push(format!("\"touch_kb\":{}", self.touch_kb));
            }
            Kind::Sleepy => {
                f.push(format!("\"sleep\":{}", self.sleep.to_json()));
                f.push(format!("\"work\":{}", self.work.to_json()));
            }
            Kind::IoPipe => {
                f.push(format!("\"rate_hz\":{}", self.rate_hz));
                f.push(format!("\"work\":{}", self.work.to_json()));
            }
            Kind::IoDisk => {
                f.push(format!("\"file_size\":{}", self.file_size));
                f.push("\"block\":4096".to_string());
                f.push(format!("\"work\":{}", self.work.to_json()));
            }
            Kind::Mixed => {
                f.push(format!("\"period\":{}", self.period.to_json()));
                f.push(format!("\"work\":{}", self.work.to_json()));
                f.push(format!("\"cpu_phase_ns\":{}", self.cpu_phase.as_nanos()));
                f.push(format!(
                    "\"interactive_phase_ns\":{}",
                    self.interactive_phase.as_nanos()
                ));
                f.push(format!("\"first_phase\":\"{}\"", self.first_phase.name()));
            }
            Kind::PingPong => {
                f.push(format!("\"pairs\":{}", self.threads / 2));
                f.push(format!("\"work\":{}", self.work.to_json()));
            }
        }
        format!("{{{}}}", f.join(","))
    }
}

pub const USAGE: &str = "\
usage: synth-load <KIND> [options]      (or --kind KIND)
kinds: cpu-burn | interactive | sleepy | io-pipe | io-disk | mixed | pingpong
common:
  --threads N          worker threads (default 1; pingpong: 2, must be even)
  --duration D         run time, max 600s (default 10s)
  --seed S             PRNG seed, u64 (default 1)
  --label NAME         free-form label copied into the JSON
work bursts (CPU time per burst, uniform in [min,max]):
  --work-min D --work-max D        default 50us..500us (pingpong: 0..0, io-disk: 5us..20us)
interactive / mixed:
  --period-min D --period-max D    wakeup interval, default 1ms..16ms
  --long-pm N --long-work D        heavy tail: N permille of bursts last D (default 0, 10ms)
  --touch-kb K                     walk a private K KiB buffer after each burst (cache warmth)
sleepy:
  --sleep-min D --sleep-max D      default 50ms..200ms (min >= 50ms)
io-pipe:
  --rate HZ            messages/s fed to each worker (default 200)
io-disk (random 4 KiB O_DIRECT reads, blocks in D state; then one work burst):
  --file PATH          data file (default ~/.cache/aegis/io-disk.dat; created, filled with
                       incompressible data, if missing or too small; not on tmpfs)
  --file-size BYTES    default 268435456 (256 MiB)
mixed:
  --cpu-phase D --interactive-phase D   default 2s / 2s
  --first-phase cpu|interactive         default cpu
Durations take ns/us/ms/s suffixes (bare number = seconds).
Output: one JSON object (schema aegis.synth/v1) on stdout.";

/// Parse arguments (without argv[0]). `Ok(None)` means `--help` was requested.
pub fn parse_args(args: &[String]) -> Result<Option<Params>, String> {
    let mut rest: &[String] = args;
    let mut kind: Option<Kind> = None;
    if let Some(first) = rest.first()
        && !first.starts_with('-')
    {
        kind = Some(Kind::parse(first)?);
        rest = &rest[1..];
    }
    // The kind selects defaults, so find --kind first.
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == "-h" || rest[i] == "--help" {
            return Ok(None);
        }
        if rest[i] == "--kind" {
            let v = rest.get(i + 1).ok_or("--kind needs a value")?;
            let k = Kind::parse(v)?;
            if kind.is_some_and(|prev| prev != k) {
                return Err("kind given twice with different values".into());
            }
            kind = Some(k);
        }
        i += 1;
    }
    let kind = kind.ok_or("missing workload kind")?;
    let mut p = Params::defaults(kind);

    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        let val = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value"))?
            .as_str();
        let dur = || parse_duration_arg(val);
        match flag.as_str() {
            "--kind" => {}
            "--threads" => p.threads = val.parse().map_err(|_| format!("bad --threads {val}"))?,
            "--duration" => p.duration = dur()?,
            "--seed" => p.seed = val.parse().map_err(|_| format!("bad --seed {val}"))?,
            "--label" => p.label = val.to_string(),
            "--work-min" => p.work.min = dur()?,
            "--work-max" => p.work.max = dur()?,
            "--period-min" => p.period.min = dur()?,
            "--period-max" => p.period.max = dur()?,
            "--sleep-min" => p.sleep.min = dur()?,
            "--sleep-max" => p.sleep.max = dur()?,
            "--rate" => p.rate_hz = val.parse().map_err(|_| format!("bad --rate {val}"))?,
            "--file" => p.file = Some(val.to_string()),
            "--long-pm" => p.long_pm = val.parse().map_err(|_| format!("bad --long-pm {val}"))?,
            "--long-work" => p.long_work = dur()?,
            "--touch-kb" => {
                p.touch_kb = val.parse().map_err(|_| format!("bad --touch-kb {val}"))?
            }
            "--file-size" => {
                p.file_size = val.parse().map_err(|_| format!("bad --file-size {val}"))?
            }
            "--cpu-phase" => p.cpu_phase = dur()?,
            "--interactive-phase" => p.interactive_phase = dur()?,
            "--first-phase" => {
                p.first_phase = match val {
                    "cpu" | "cpu-burn" => Phase::Cpu,
                    "interactive" => Phase::Interactive,
                    _ => return Err(format!("bad --first-phase {val}")),
                }
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    p.validate()?;
    Ok(Some(p))
}

// ---------------------------------------------------------------------------
// Phase plan for `mixed`
// ---------------------------------------------------------------------------

/// Alternating phases, all relative to the common start instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhasePlan {
    pub cpu_ns: u64,
    pub interactive_ns: u64,
    pub first: Phase,
}

impl PhasePlan {
    pub fn from_params(p: &Params) -> Self {
        PhasePlan {
            cpu_ns: p.cpu_phase.as_nanos() as u64,
            interactive_ns: p.interactive_phase.as_nanos() as u64,
            first: p.first_phase,
        }
    }

    fn len_of(&self, ph: Phase) -> u64 {
        match ph {
            Phase::Cpu => self.cpu_ns,
            Phase::Interactive => self.interactive_ns,
        }
    }

    /// Phase active at `offset_ns` after start: (phase index, phase, end offset).
    /// The end offset is exclusive: at exactly `end` the next phase is active.
    pub fn phase_at(&self, offset_ns: u64) -> (u64, Phase, u64) {
        let cycle = self.cpu_ns + self.interactive_ns;
        let first_len = self.len_of(self.first);
        let n_cycles = offset_ns / cycle;
        let in_cycle = offset_ns % cycle;
        let base = n_cycles * cycle;
        if in_cycle < first_len {
            (2 * n_cycles, self.first, base + first_len)
        } else {
            (2 * n_cycles + 1, self.first.other(), base + cycle)
        }
    }

    /// Planned phases covering `[0, total_ns)`, last one truncated: (start, end, phase).
    pub fn schedule(&self, total_ns: u64) -> Vec<(u64, u64, Phase)> {
        let mut v = Vec::new();
        let mut t = 0;
        while t < total_ns {
            let (_, ph, end) = self.phase_at(t);
            v.push((t, end.min(total_ns), ph));
            t = end;
        }
        v
    }
}

// ---------------------------------------------------------------------------
// CPU work kernel
// ---------------------------------------------------------------------------

/// One work unit: a fixed amount of integer mixing that the optimizer cannot remove.
/// Throughput is reported in units, so it is comparable across kinds and runs on the
/// same machine (not across machines).
#[inline(never)]
pub fn work_unit(state: &mut u64) {
    let mut x = *state;
    for _ in 0..UNIT_ITERS {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
    }
    *state = std::hint::black_box(x);
}

/// Burn `cpu_ns` of this thread's CPU time (not wall time). Returns units done.
/// Always performs at least one unit when `cpu_ns > 0`.
pub fn work_cpu_ns(cpu_ns: u64, state: &mut u64) -> u64 {
    if cpu_ns == 0 {
        return 0;
    }
    let start = thread_cpu_ns();
    let mut units = 0;
    loop {
        work_unit(state);
        units += 1;
        if thread_cpu_ns() - start >= cpu_ns {
            return units;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn prng_is_deterministic_and_seed_sensitive() {
        let a: Vec<u64> = {
            let mut r = Rng::new(42);
            (0..8).map(|_| r.next_u64()).collect()
        };
        let b: Vec<u64> = {
            let mut r = Rng::new(42);
            (0..8).map(|_| r.next_u64()).collect()
        };
        let c: Vec<u64> = {
            let mut r = Rng::new(43);
            (0..8).map(|_| r.next_u64()).collect()
        };
        assert_eq!(a, b);
        assert_ne!(a, c);
        // Per-thread streams differ from each other and are reproducible.
        let t0 = Rng::for_thread(42, 0).next_u64();
        let t1 = Rng::for_thread(42, 1).next_u64();
        assert_ne!(t0, t1);
        assert_eq!(t1, Rng::for_thread(42, 1).next_u64());
    }

    #[test]
    fn prng_known_answer() {
        // Pin the sequence: a change here silently changes every past experiment.
        let mut sm = 0u64;
        assert_eq!(splitmix64(&mut sm), 0xE220_A839_7B1D_CDAF);
        let mut r = Rng::new(0);
        let first = r.next_u64();
        let mut r2 = Rng::new(0);
        assert_eq!(first, r2.next_u64());
    }

    #[test]
    fn prng_range_bounds() {
        let mut r = Rng::new(7);
        let mut seen_lo = false;
        let mut seen_hi = false;
        for _ in 0..10_000 {
            let v = r.range_inclusive(3, 6);
            assert!((3..=6).contains(&v));
            seen_lo |= v == 3;
            seen_hi |= v == 6;
        }
        assert!(seen_lo && seen_hi);
        assert_eq!(r.range_inclusive(5, 5), 5);
        let _ = r.range_inclusive(0, u64::MAX);
    }

    #[test]
    fn args_positional_and_flag_kind() {
        let p = parse_args(&args("interactive --threads 3 --seed 9"))
            .unwrap()
            .unwrap();
        assert_eq!((p.kind, p.threads, p.seed), (Kind::Interactive, 3, 9));
        let q = parse_args(&args("--threads 2 --kind sleepy"))
            .unwrap()
            .unwrap();
        assert_eq!(q.kind, Kind::Sleepy);
        assert_eq!(q.sleep.min, Duration::from_millis(50));
        assert!(parse_args(&args("--help")).unwrap().is_none());
    }

    #[test]
    fn args_kind_specific_defaults() {
        let p = parse_args(&args("pingpong")).unwrap().unwrap();
        assert_eq!(p.threads, 2);
        assert!(p.work.max.is_zero());
        let i = parse_args(&args("interactive")).unwrap().unwrap();
        assert_eq!(i.period, DurRange::new(ms(1), ms(16)));
        assert_eq!(i.work, DurRange::new(us(50), us(500)));
    }

    #[test]
    fn args_rejected() {
        for bad in [
            "",                         // no kind
            "bogus",                    // unknown kind
            "cpu-burn --threads 0",     // zero threads
            "cpu-burn --threads 5000",  // too many
            "cpu-burn --duration 601s", // too long
            "cpu-burn --duration 0",    // zero
            "cpu-burn --frobnicate 1",  // unknown option
            "cpu-burn --threads",       // missing value
            "pingpong --threads 3",     // odd pairs
            "sleepy --sleep-min 10ms",  // not sleepy
            "interactive --work-min 2ms --work-max 1ms",
            "interactive --period-min 0 --period-max 1ms",
            "io-pipe --rate 0",
            "mixed --cpu-phase 0",
            "mixed --first-phase sideways",
            "cpu-burn --kind sleepy", // conflicting kinds
        ] {
            assert!(parse_args(&args(bad)).is_err(), "accepted: {bad:?}");
        }
        assert!(parse_args(&args("cpu-burn --duration 600s")).is_ok());
    }

    #[test]
    fn phase_plan_alternates() {
        let plan = PhasePlan {
            cpu_ns: 2_000,
            interactive_ns: 1_000,
            first: Phase::Cpu,
        };
        assert_eq!(plan.phase_at(0), (0, Phase::Cpu, 2_000));
        assert_eq!(plan.phase_at(1_999), (0, Phase::Cpu, 2_000));
        assert_eq!(plan.phase_at(2_000), (1, Phase::Interactive, 3_000));
        assert_eq!(plan.phase_at(3_000), (2, Phase::Cpu, 5_000));
        assert_eq!(plan.phase_at(5_500), (3, Phase::Interactive, 6_000));
        let sched = plan.schedule(5_500);
        assert_eq!(
            sched,
            vec![
                (0, 2_000, Phase::Cpu),
                (2_000, 3_000, Phase::Interactive),
                (3_000, 5_000, Phase::Cpu),
                (5_000, 5_500, Phase::Interactive),
            ]
        );
    }

    #[test]
    fn phase_plan_interactive_first() {
        let plan = PhasePlan {
            cpu_ns: 2_000,
            interactive_ns: 1_000,
            first: Phase::Interactive,
        };
        assert_eq!(plan.phase_at(0), (0, Phase::Interactive, 1_000));
        assert_eq!(plan.phase_at(1_000), (1, Phase::Cpu, 3_000));
        assert_eq!(plan.phase_at(3_000), (2, Phase::Interactive, 4_000));
        // Schedule tiles [0, total) without gaps or overlaps.
        let s = plan.schedule(10_000);
        assert_eq!(s.first().unwrap().0, 0);
        assert_eq!(s.last().unwrap().1, 10_000);
        assert!(s.windows(2).all(|w| w[0].1 == w[1].0 && w[0].2 != w[1].2));
    }

    #[test]
    fn work_burns_requested_cpu_time() {
        let mut st = 1;
        assert_eq!(work_cpu_ns(0, &mut st), 0);
        let t0 = thread_cpu_ns();
        let units = work_cpu_ns(2_000_000, &mut st);
        assert!(units >= 1);
        assert!(thread_cpu_ns() - t0 >= 2_000_000);
    }

    #[test]
    fn params_json_has_kind_fields() {
        let p = Params::defaults(Kind::Mixed);
        let j = p.to_json();
        assert!(j.contains("\"cpu_phase_ns\":2000000000"));
        assert!(j.contains("\"first_phase\":\"cpu-burn\""));
        assert!(
            Params::defaults(Kind::PingPong)
                .to_json()
                .contains("\"pairs\":1")
        );
    }
}

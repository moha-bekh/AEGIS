//! Phase 14: online self-tuning (closed loop in user space, docs/phase-14.md).
//!
//! The controller runs inside the loader's stats loop: once per interval it receives the counter
//! deltas, turns them into [`Signals`], scores them with [`objective`] and may move the runtime
//! tunables (Phase 11, ADR 0014). Everything here is pure and deterministic (seeded PRNG): the
//! loader owns the I/O (freeze file, autotune.jsonl, writing the BPF `.data` section).
//!
//! Policies: `observe` (score only, never changes anything), `hill` (bounded hill climbing, one
//! knob at a time, revert if not better), `bandit` (epsilon-greedy over a few predefined
//! configurations), `ctx` (the same bandit with one table per workload signature).

use crate::config::Tunables;
use crate::counters::Counters;
use anyhow::{Result, bail};
use serde::Serialize;

pub const POLICIES: [&str; 5] = ["off", "observe", "hill", "bandit", "ctx"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    Off,
    Observe,
    Hill,
    Bandit,
    Ctx,
}

impl Policy {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "off" => Self::Off,
            "observe" => Self::Observe,
            "hill" => Self::Hill,
            "bandit" => Self::Bandit,
            "ctx" => Self::Ctx,
            _ => bail!("--autotune must be one of {}", POLICIES.join(", ")),
        })
    }
}

/// Signals of one stats interval, from counter deltas only (no new hot-path work beyond the
/// optional AEGIS_CNT_AT_* counters, enabled with the controller).
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq)]
pub struct Signals {
    pub interval_s: f64,
    /// wakeups of latency-class tasks that reached a CPU in the interval
    pub lat_wakes: u64,
    /// mean wakeup-to-running wait of those wakeups (us)
    pub lat_wait_mean_us: f64,
    /// fraction of those wakeups that waited more than the slow threshold
    pub lat_slow_frac: f64,
    /// CPU time of cpu_bound tasks / (CPUs x interval)
    pub batch_util: f64,
    /// CPU time of all sched_ext tasks / (CPUs x interval)
    pub util: f64,
    /// BATCH served by anti-starvation / dispatch hits
    pub starve_frac: f64,
    /// switch-ins on another CPU than the last one / switch-ins
    pub mig_frac: f64,
    /// forced preemptions (wakeup preemption + LAT timer kicks + tick bound) per CPU per second
    pub preempt_per_cpu_s: f64,
    /// latency-class wakeups per CPU per second (workload signature)
    pub lat_wake_per_cpu_s: f64,
}

fn frac(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { a as f64 / b as f64 }
}

impl Signals {
    pub fn from_delta(d: &Counters, interval_s: f64, nr_cpus: u64) -> Self {
        let cap = interval_s.max(1e-3) * nr_cpus.max(1) as f64;
        let n = d.get("at_wake_n");
        Signals {
            interval_s,
            lat_wakes: n,
            lat_wait_mean_us: frac(d.get("at_wake_ns"), n) / 1e3,
            lat_slow_frac: frac(d.get("at_wake_slow"), n),
            batch_util: d.get("at_run_batch_ns") as f64 / 1e9 / cap,
            util: d.get("run_ns") as f64 / 1e9 / cap,
            starve_frac: frac(d.get("starve_pick"), d.get("dispatch_hit")),
            mig_frac: frac(d.get("at_migrate"), d.get("running")),
            preempt_per_cpu_s: (d.get("preempt_wake")
                + d.get("lat_timer_kick")
                + d.get("tick_bound")) as f64
                / cap,
            lat_wake_per_cpu_s: n as f64 / cap,
        }
    }
}

/// Explicit objective weights (higher objective is better). Documented in docs/phase-14.md.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Weights {
    /// interactive tail proxy: fraction of LAT wakeups waiting > slow threshold
    pub tail: f64,
    /// interactive mean wait, as min(mean / slow threshold, 4) / 4
    pub mean: f64,
    /// throughput proxy: cpu_bound CPU share
    pub tput: f64,
    /// starvation proxy: anti-starvation picks / dispatch hits
    pub starve: f64,
    /// migrations per switch-in
    pub mig: f64,
    /// forced preemptions, as min(per CPU per s / 1000, 1)
    pub preempt: f64,
}

impl Default for Weights {
    fn default() -> Self {
        Self {
            tail: 1.0,
            mean: 0.25,
            tput: 0.5,
            starve: 0.25,
            mig: 0.1,
            preempt: 0.05,
        }
    }
}

/// Fewer LAT wakeups than this in an interval: the latency terms are noise and count as 0.
pub const MIN_LAT_WAKES: u64 = 50;

/// The objective (pure). Every term is bounded to [0, 1] before weighting, so the objective lies
/// in [-(tail+mean+starve+mig+preempt), tput].
pub fn objective(s: &Signals, w: &Weights, slow_us: f64) -> f64 {
    let c = |x: f64| x.clamp(0.0, 1.0);
    let (tail, mean) = if s.lat_wakes >= MIN_LAT_WAKES {
        (
            c(s.lat_slow_frac),
            (s.lat_wait_mean_us / slow_us.max(1.0)).clamp(0.0, 4.0) / 4.0,
        )
    } else {
        (0.0, 0.0)
    };
    w.tput * c(s.batch_util)
        - w.tail * tail
        - w.mean * mean
        - w.starve * c(s.starve_frac)
        - w.mig * c(s.mig_frac)
        - w.preempt * c(s.preempt_per_cpu_s / 1000.0)
}

/// Workload signature: 3 buckets of LAT wakeup rate x 3 buckets of cpu_bound share (0..=8).
pub fn context(s: &Signals) -> u8 {
    let l = if s.lat_wake_per_cpu_s < 50.0 {
        0
    } else if s.lat_wake_per_cpu_s < 500.0 {
        1
    } else {
        2
    };
    let b = if s.batch_util < 0.25 {
        0
    } else if s.batch_util < 0.75 {
        1
    } else {
        2
    };
    l * 3 + b
}

/// One tunable the hill climber may move, on a fixed grid (steps of one grid index).
pub struct Knob {
    pub name: &'static str,
    pub grid: &'static [u64],
    get: fn(&Tunables) -> u64,
    set: fn(&mut Tunables, u64),
}

pub const KNOBS: [Knob; 5] = [
    Knob {
        name: "lat_timer_us",
        grid: &[100, 250, 500, 1000, 2000],
        get: |t| t.lat_timer_ns / 1000,
        set: |t, v| t.lat_timer_ns = v * 1000,
    },
    Knob {
        name: "clamp_head_pm",
        grid: &[0, 15, 30, 60],
        get: |t| t.clamp_head_pm as u64,
        set: |t, v| t.clamp_head_pm = v as u32,
    },
    Knob {
        name: "lat_burst",
        grid: &[2, 4, 8, 16],
        get: |t| t.lat_burst as u64,
        set: |t, v| t.lat_burst = v as u32,
    },
    // The two class slices only act with class slices on (not in the default P10 profile).
    Knob {
        name: "slice_batch_us",
        grid: &[5_000, 10_000, 20_000, 40_000],
        get: |t| t.slice_batch_ns / 1000,
        set: |t, v| t.slice_batch_ns = v * 1000,
    },
    Knob {
        name: "slice_lat_us",
        grid: &[1_000, 3_000, 6_000],
        get: |t| t.slice_lat_ns / 1000,
        set: |t, v| t.slice_lat_ns = v * 1000,
    },
];

/// Index of the grid value nearest to `v` (a start value may lie off the grid).
fn nearest(grid: &[u64], v: u64) -> usize {
    (0..grid.len())
        .min_by_key(|&i| grid[i].abs_diff(v))
        .unwrap_or(0)
}

/// Bounded step: the neighbouring grid value in direction `dir` (+1/-1), or None at the edge or
/// if the result fails `Tunables::validate`.
pub fn step_knob(t: &Tunables, knob: &Knob, dir: i8) -> Option<Tunables> {
    let i = nearest(knob.grid, (knob.get)(t)) as i64 + dir as i64;
    let v = *knob.grid.get(usize::try_from(i).ok()?)?;
    let mut n = *t;
    (knob.set)(&mut n, v);
    (n != *t && n.validate().is_ok()).then_some(n)
}

/// Bandit arms: the start configuration first, then lat_timer {250, 500, 1000} us x
/// clamp_head {0, 30} permille (other tunables as at start), duplicates removed.
pub fn bandit_arms(base: &Tunables) -> Vec<Tunables> {
    let mut v = vec![*base];
    for lt in [250u64, 500, 1000] {
        for ch in [0u32, 30] {
            let a = Tunables {
                lat_timer_ns: lt * 1000,
                clamp_head_pm: ch,
                ..*base
            };
            if !v.contains(&a) && a.validate().is_ok() {
                v.push(a);
            }
        }
    }
    v
}

/// SplitMix64: tiny deterministic PRNG (no dependency), enough for epsilon-greedy.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct ArmStat {
    pub n: u32,
    /// recency-weighted mean objective (EWMA, alpha = ARM_ALPHA after the first pull)
    pub mean: f64,
    /// same for the slow-wakeup fraction (regression guard reference)
    pub tail: f64,
}

pub const ARM_ALPHA: f64 = 0.3;

impl ArmStat {
    const NEW: ArmStat = ArmStat {
        n: 0,
        mean: 0.0,
        tail: 0.0,
    };
    fn update(&mut self, j: f64, tail: f64) {
        if self.n == 0 {
            self.mean = j;
            self.tail = tail;
        } else {
            self.mean += ARM_ALPHA * (j - self.mean);
            self.tail += ARM_ALPHA * (tail - self.tail);
        }
        self.n += 1;
    }
}

/// Bandit arm selection (pure given the RNG): untried arms first in order, then
/// epsilon-greedy over the means.
pub fn select_arm(stats: &[ArmStat], eps: f64, rng: &mut Rng) -> (usize, &'static str) {
    if let Some(i) = stats.iter().position(|a| a.n == 0) {
        return (i, "init");
    }
    if rng.unit() < eps {
        return (rng.below(stats.len()), "explore");
    }
    (best_arm(stats), "exploit")
}

fn best_arm(stats: &[ArmStat]) -> usize {
    let mut b = 0;
    for (i, a) in stats.iter().enumerate() {
        if a.n > 0 && (stats[b].n == 0 || a.mean > stats[b].mean) {
            b = i;
        }
    }
    b
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Params {
    pub policy: Policy,
    /// intervals measured per evaluation window
    pub window: u32,
    /// intervals discarded after each change (transient)
    pub settle: u32,
    /// minimum objective gain to accept a hill step
    pub margin: f64,
    /// bandit exploration probability
    pub eps: f64,
    /// immediate revert if the slow-wakeup fraction exceeds the reference by more than this
    pub regress_tail: f64,
    /// consecutive intervals with a new signature before the context is considered changed
    pub ctx_confirm: u32,
    pub slow_us: f64,
    pub seed: u64,
    /// class slices active (otherwise the slice knobs are inert and not explored)
    pub class_slices: bool,
    pub weights: Weights,
}

impl Params {
    pub fn new(policy: Policy, window: u32, seed: u64, slow_us: u64, class_slices: bool) -> Self {
        Self {
            policy,
            window: window.max(1),
            settle: 1,
            margin: 0.005,
            eps: 0.15,
            regress_tail: 0.15,
            ctx_confirm: 2,
            slow_us: slow_us as f64,
            seed,
            class_slices,
            weights: Weights::default(),
        }
    }
}

/// What a step did; the loader logs each one (stdout + autotune.jsonl).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Event {
    /// try | accept | revert | pull | freeze | unfreeze | context | window | adopt
    pub kind: &'static str,
    pub old: Tunables,
    pub new: Tunables,
    pub reason: String,
    /// mean objective of the window that triggered the event (last interval if none)
    pub objective: f64,
    pub context: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Regime {
    /// measuring the accepted configuration
    Baseline,
    /// hill: measuring a one-step candidate of knob `knob` in direction `dir`
    Trial { knob: usize, dir: i8 },
    /// bandit: measuring arm `arm`
    Pull { arm: usize },
}

#[derive(Debug, Clone, Copy)]
struct WindowStat {
    mean: f64,
    sem: f64,
    tail: f64,
}

fn window_stat(v: &[(f64, f64)]) -> WindowStat {
    let n = v.len().max(1) as f64;
    let mean = v.iter().map(|x| x.0).sum::<f64>() / n;
    let tail = v.iter().map(|x| x.1).sum::<f64>() / n;
    let var = if v.len() > 1 {
        v.iter().map(|x| (x.0 - mean).powi(2)).sum::<f64>() / (n - 1.0)
    } else {
        0.0
    };
    WindowStat {
        mean,
        sem: (var / n).sqrt(),
        tail,
    }
}

/// Published in stats.json (`autotune`).
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub policy: Policy,
    pub state: String,
    pub frozen: bool,
    pub context: Option<u8>,
    pub last_objective: Option<f64>,
    pub base_objective: Option<f64>,
    pub accepted: Tunables,
    pub current: Tunables,
    pub changes: u32,
    pub reverts: u32,
    pub windows: u32,
    pub arms: Vec<(Tunables, ArmStat)>,
    pub params: Params,
}

pub struct Controller {
    p: Params,
    /// last known good configuration (freeze and regression revert target)
    accepted: Tunables,
    /// configuration the controller wants in BPF
    current: Tunables,
    regime: Regime,
    settle_left: u32,
    samples: Vec<(f64, f64)>,
    base: Option<WindowStat>,
    next_knob: usize,
    dirs: [i8; KNOBS.len()],
    rng: Rng,
    arms: Vec<Tunables>,
    /// arm statistics per context (bandit: only context 0 is used)
    arm_stats: Vec<Vec<ArmStat>>,
    ctx: Option<u8>,
    ctx_pending: Option<(u8, u32)>,
    frozen: bool,
    last_j: Option<f64>,
    changes: u32,
    reverts: u32,
    windows: u32,
}

impl Controller {
    pub fn new(p: Params, start: Tunables) -> Self {
        let arms = bandit_arms(&start);
        let n = arms.len();
        Self {
            p,
            accepted: start,
            current: start,
            regime: Regime::Baseline,
            settle_left: 0,
            samples: Vec::new(),
            base: None,
            next_knob: 0,
            dirs: [1; KNOBS.len()],
            rng: Rng::new(p.seed),
            arms,
            arm_stats: vec![vec![ArmStat::NEW; n]; 9],
            ctx: None,
            ctx_pending: None,
            frozen: false,
            last_j: None,
            changes: 0,
            reverts: 0,
            windows: 0,
        }
    }

    /// Configuration to have in BPF after the last step.
    pub fn current(&self) -> Tunables {
        self.current
    }

    fn knob_active(&self, k: usize) -> bool {
        self.p.class_slices || !KNOBS[k].name.starts_with("slice_")
    }

    fn table(&self) -> usize {
        match self.p.policy {
            Policy::Ctx => self.ctx.unwrap_or(0) as usize,
            _ => 0,
        }
    }

    fn ev(&self, kind: &'static str, old: Tunables, reason: String, j: f64) -> Event {
        Event {
            kind,
            old,
            new: self.current,
            reason,
            objective: j,
            context: self.ctx,
        }
    }

    fn restart(&mut self, regime: Regime, settle: bool) {
        self.regime = regime;
        self.samples.clear();
        self.settle_left = if settle { self.p.settle } else { 0 };
    }

    fn set_current(&mut self, t: Tunables) {
        if t != self.current {
            self.changes += 1;
        }
        self.current = t;
    }

    /// A tune applied by hand (`aegis-sched tune`) becomes the accepted configuration; the
    /// loader also freezes the controller.
    pub fn adopt(&mut self, t: Tunables) -> Event {
        let old = self.current;
        self.accepted = t;
        self.current = t;
        self.base = None;
        self.arms = bandit_arms(&t);
        let n = self.arms.len();
        self.arm_stats = vec![vec![ArmStat::NEW; n]; 9];
        self.restart(Regime::Baseline, false);
        self.ev(
            "adopt",
            old,
            "manual tune: adopted as accepted".into(),
            self.last_j.unwrap_or(0.0),
        )
    }

    /// One stats interval. `frozen`: the freeze switch is set.
    pub fn step(&mut self, s: &Signals, frozen: bool) -> Vec<Event> {
        let mut out = Vec::new();
        if self.p.policy == Policy::Off {
            return out;
        }
        let j = objective(s, &self.p.weights, self.p.slow_us);
        self.last_j = Some(j);
        let tail = if s.lat_wakes >= MIN_LAT_WAKES {
            s.lat_slow_frac
        } else {
            0.0
        };

        // ---- freeze switch: back to the accepted configuration, then hold
        if frozen {
            if !self.frozen {
                self.frozen = true;
                let old = self.current;
                if self.current != self.accepted {
                    self.set_current(self.accepted);
                    self.reverts += 1;
                }
                self.restart(Regime::Baseline, false);
                out.push(self.ev("freeze", old, "freeze switch set".into(), j));
            }
            return out;
        }
        if self.frozen {
            self.frozen = false;
            self.base = None;
            self.restart(Regime::Baseline, true);
            out.push(self.ev("unfreeze", self.current, "freeze switch cleared".into(), j));
        }

        // ---- workload signature: a change confirmed over ctx_confirm intervals restarts the
        // evaluation (a comparison across workloads is meaningless); unconfirmed intervals are
        // discarded.
        let c = context(s);
        match self.ctx {
            None => self.ctx = Some(c),
            Some(cur) if cur != c => {
                let n = match self.ctx_pending {
                    Some((pc, n)) if pc == c => n + 1,
                    _ => 1,
                };
                if n < self.p.ctx_confirm {
                    self.ctx_pending = Some((c, n));
                    return out;
                }
                self.ctx_pending = None;
                self.ctx = Some(c);
                let old = self.current;
                self.base = None;
                match self.p.policy {
                    Policy::Hill => {
                        if self.current != self.accepted {
                            self.set_current(self.accepted);
                            self.reverts += 1;
                        }
                        self.restart(Regime::Baseline, false);
                    }
                    Policy::Bandit | Policy::Ctx => {
                        // Rewards are only comparable within one workload: the plain bandit
                        // forgets (VM pilot: it "exploited" an arm scored under another
                        // workload); ctx keeps one table per signature instead.
                        if self.p.policy == Policy::Bandit {
                            let n = self.arms.len();
                            self.arm_stats[0] = vec![ArmStat::NEW; n];
                        }
                        self.pull_next(&mut out, j, "context change");
                    }
                    _ => self.restart(Regime::Baseline, false),
                }
                out.insert(
                    0,
                    self.ev("context", old, format!("signature {cur} -> {c}"), j),
                );
                return out;
            }
            _ => self.ctx_pending = None,
        }

        if self.settle_left > 0 {
            self.settle_left -= 1;
            return out;
        }

        // ---- revert on regression: a candidate that blows the tail is reverted at once
        let reference_tail = match self.regime {
            Regime::Trial { .. } => self.base.map(|b| b.tail),
            Regime::Pull { arm } => {
                let st = &self.arm_stats[self.table()];
                let b = best_arm(st);
                (b != arm && st[b].n > 0).then(|| st[b].tail)
            }
            Regime::Baseline => None,
        };
        if let Some(rt) = reference_tail
            && s.lat_wakes >= MIN_LAT_WAKES
            && tail > rt + self.p.regress_tail
        {
            let old = self.current;
            let reason = format!(
                "regression: slow-wakeup fraction {tail:.3} > reference {rt:.3} + {}",
                self.p.regress_tail
            );
            self.reverts += 1;
            match self.regime {
                Regime::Trial { knob, .. } => {
                    self.dirs[knob] = -self.dirs[knob];
                    self.next_knob = (knob + 1) % KNOBS.len();
                    self.set_current(self.accepted);
                    self.restart(Regime::Baseline, true);
                    out.push(self.ev("revert", old, reason, j));
                }
                Regime::Pull { arm } => {
                    let t = self.table();
                    self.arm_stats[t][arm].update(j, tail);
                    let b = best_arm(&self.arm_stats[t]);
                    self.accepted = self.arms[b];
                    self.set_current(self.arms[b]);
                    self.restart(Regime::Pull { arm: b }, true);
                    out.push(self.ev("revert", old, reason, j));
                }
                Regime::Baseline => {}
            }
            return out;
        }

        self.samples.push((j, tail));
        if (self.samples.len() as u32) < self.p.window {
            return out;
        }
        let w = window_stat(&self.samples);
        self.windows += 1;
        match (self.p.policy, self.regime) {
            (Policy::Observe, _) => {
                self.restart(Regime::Baseline, false);
                out.push(self.ev(
                    "window",
                    self.current,
                    format!("observe: sem {:.4} tail {:.3}", w.sem, w.tail),
                    w.mean,
                ));
            }
            (Policy::Hill, Regime::Baseline) => {
                self.base = Some(w);
                self.try_next(&mut out, w.mean);
            }
            (Policy::Hill, Regime::Trial { knob, dir }) => {
                let b = self.base.expect("trial without baseline");
                let margin = self.p.margin.max(b.sem + w.sem);
                let old = self.current;
                if w.mean > b.mean + margin {
                    self.accepted = self.current;
                    self.base = Some(w);
                    out.push(self.ev(
                        "accept",
                        old,
                        format!(
                            "{}: {:.4} > base {:.4} + margin {margin:.4}",
                            KNOBS[knob].name, w.mean, b.mean
                        ),
                        w.mean,
                    ));
                    // momentum: same knob, same direction next
                    self.next_knob = knob;
                    self.dirs[knob] = dir;
                    self.try_next(&mut out, w.mean);
                } else {
                    self.reverts += 1;
                    self.set_current(self.accepted);
                    self.dirs[knob] = -dir;
                    self.next_knob = (knob + 1) % KNOBS.len();
                    self.restart(Regime::Baseline, true);
                    out.push(self.ev(
                        "revert",
                        old,
                        format!(
                            "{}: {:.4} not > base {:.4} + margin {margin:.4}",
                            KNOBS[knob].name, w.mean, b.mean
                        ),
                        w.mean,
                    ));
                }
            }
            (Policy::Bandit | Policy::Ctx, Regime::Pull { arm }) => {
                let t = self.table();
                self.arm_stats[t][arm].update(w.mean, w.tail);
                self.pull_next(&mut out, w.mean, "window done");
            }
            (Policy::Bandit | Policy::Ctx, _) => {
                // first window (start configuration = arm 0) or after a freeze
                let t = self.table();
                let a = self
                    .arms
                    .iter()
                    .position(|x| *x == self.current)
                    .unwrap_or(0);
                self.arm_stats[t][a].update(w.mean, w.tail);
                self.pull_next(&mut out, w.mean, "window done");
            }
            (Policy::Hill | Policy::Off, Regime::Pull { .. }) | (Policy::Off, _) => {}
        }
        out
    }

    /// Hill: propose a one-step move of the next active knob that can move.
    fn try_next(&mut self, out: &mut Vec<Event>, j: f64) {
        for i in 0..KNOBS.len() {
            let k = (self.next_knob + i) % KNOBS.len();
            if !self.knob_active(k) {
                continue;
            }
            for dir in [self.dirs[k], -self.dirs[k]] {
                if let Some(n) = step_knob(&self.accepted, &KNOBS[k], dir) {
                    let old = self.current;
                    self.set_current(n);
                    self.dirs[k] = dir;
                    self.restart(Regime::Trial { knob: k, dir }, true);
                    out.push(self.ev(
                        "try",
                        old,
                        format!(
                            "{} {} -> {}",
                            KNOBS[k].name,
                            (KNOBS[k].get)(&old),
                            (KNOBS[k].get)(&n)
                        ),
                        j,
                    ));
                    return;
                }
            }
        }
        self.restart(Regime::Baseline, false);
    }

    /// Bandit: select and apply the next arm in the current table.
    fn pull_next(&mut self, out: &mut Vec<Event>, j: f64, why: &str) {
        let t = self.table();
        let (arm, how) = select_arm(&self.arm_stats[t], self.p.eps, &mut self.rng);
        let b = best_arm(&self.arm_stats[t]);
        if self.arm_stats[t][b].n > 0 {
            self.accepted = self.arms[b];
        }
        let old = self.current;
        self.set_current(self.arms[arm]);
        self.restart(Regime::Pull { arm }, old != self.current);
        out.push(self.ev(
            "pull",
            old,
            format!("{why}: arm {arm} ({how}), table {t}"),
            j,
        ));
    }

    pub fn status(&self) -> Status {
        let t = self.table();
        Status {
            policy: self.p.policy,
            state: if self.frozen {
                "frozen".into()
            } else {
                match self.regime {
                    Regime::Baseline => "baseline".into(),
                    Regime::Trial { knob, .. } => format!("trial {}", KNOBS[knob].name),
                    Regime::Pull { arm } => format!("pull {arm}"),
                }
            },
            frozen: self.frozen,
            context: self.ctx,
            last_objective: self.last_j,
            base_objective: self.base.map(|b| b.mean),
            accepted: self.accepted,
            current: self.current,
            changes: self.changes,
            reverts: self.reverts,
            windows: self.windows,
            arms: if matches!(self.p.policy, Policy::Bandit | Policy::Ctx) {
                self.arms
                    .iter()
                    .copied()
                    .zip(self.arm_stats[t].iter().copied())
                    .collect()
            } else {
                Vec::new()
            },
            params: self.p,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p10() -> Tunables {
        Tunables {
            lat_timer_ns: 250_000,
            clamp_head_pm: 30,
            ..Tunables::default()
        }
    }

    /// Signals with a given objective-driving tail fraction (constant workload signature).
    fn sig(slow_frac: f64) -> Signals {
        Signals {
            interval_s: 1.0,
            lat_wakes: 1000,
            lat_wait_mean_us: 100.0,
            lat_slow_frac: slow_frac,
            batch_util: 0.8,
            util: 0.9,
            lat_wake_per_cpu_s: 100.0,
            ..Default::default()
        }
    }

    fn params(policy: Policy) -> Params {
        Params::new(policy, 3, 7, 500, false)
    }

    #[test]
    fn policy_parse() {
        for s in POLICIES {
            Policy::parse(s).unwrap();
        }
        assert!(Policy::parse("random").is_err());
    }

    #[test]
    fn objective_terms_and_bounds() {
        let w = Weights::default();
        let good = sig(0.0);
        let bad = sig(0.5);
        assert!(objective(&good, &w, 500.0) > objective(&bad, &w, 500.0));
        // exact value: 0.5*0.8 - 1*0 - 0.25*(100/500/4) = 0.4 - 0.0125
        assert!((objective(&good, &w, 500.0) - 0.3875).abs() < 1e-12);
        // more cpu_bound throughput is better
        let more = Signals {
            batch_util: 0.9,
            ..good
        };
        assert!(objective(&more, &w, 500.0) > objective(&good, &w, 500.0));
        // too few LAT samples: latency terms ignored
        let few = Signals {
            lat_wakes: 10,
            lat_slow_frac: 1.0,
            ..good
        };
        assert!((objective(&few, &w, 500.0) - 0.4).abs() < 1e-12);
        // every term clamped: worst case is bounded
        let worst = Signals {
            lat_wakes: 1000,
            lat_slow_frac: 7.0,
            lat_wait_mean_us: 1e9,
            batch_util: -1.0,
            starve_frac: 9.0,
            mig_frac: 9.0,
            preempt_per_cpu_s: 1e9,
            ..Default::default()
        };
        let lo = -(w.tail + w.mean + w.starve + w.mig + w.preempt);
        assert!((objective(&worst, &w, 500.0) - lo).abs() < 1e-12);
    }

    #[test]
    fn signals_from_counters() {
        let mut d = Counters::zero();
        let set = |d: &mut Counters, n: &str, v: u64| {
            d.values[crate::counters::index(n).unwrap()] = v;
        };
        set(&mut d, "at_wake_n", 200);
        set(&mut d, "at_wake_ns", 200 * 50_000);
        set(&mut d, "at_wake_slow", 20);
        set(&mut d, "at_run_batch_ns", 2_000_000_000);
        set(&mut d, "run_ns", 3_000_000_000);
        set(&mut d, "starve_pick", 5);
        set(&mut d, "dispatch_hit", 100);
        set(&mut d, "at_migrate", 10);
        set(&mut d, "running", 1000);
        let s = Signals::from_delta(&d, 1.0, 4);
        assert_eq!(s.lat_wakes, 200);
        assert!((s.lat_wait_mean_us - 50.0).abs() < 1e-9);
        assert!((s.lat_slow_frac - 0.1).abs() < 1e-12);
        assert!((s.batch_util - 0.5).abs() < 1e-12);
        assert!((s.util - 0.75).abs() < 1e-12);
        assert!((s.starve_frac - 0.05).abs() < 1e-12);
        assert!((s.mig_frac - 0.01).abs() < 1e-12);
        assert!((s.lat_wake_per_cpu_s - 50.0).abs() < 1e-12);
        assert_eq!(context(&s), 3 + 1);
        // empty delta: no division by zero
        let z = Signals::from_delta(&Counters::zero(), 0.0, 0);
        assert_eq!(z.lat_slow_frac, 0.0);
        assert!(z.batch_util.is_finite());
    }

    #[test]
    fn steps_are_bounded_and_valid() {
        let t = p10();
        let lt = &KNOBS[0];
        assert_eq!(step_knob(&t, lt, 1).unwrap().lat_timer_ns, 500_000);
        assert_eq!(step_knob(&t, lt, -1).unwrap().lat_timer_ns, 100_000);
        let top = Tunables {
            lat_timer_ns: 2_000_000,
            ..t
        };
        assert!(step_knob(&top, lt, 1).is_none(), "edge of the grid");
        // off-grid start snaps to the nearest grid value and moves one index
        let off = Tunables {
            lat_timer_ns: 300_000,
            ..t
        };
        assert_eq!(step_knob(&off, lt, 1).unwrap().lat_timer_ns, 500_000);
        // every reachable grid value passes the loader validation
        for k in &KNOBS {
            for &v in k.grid {
                let mut n = t;
                (k.set)(&mut n, v);
                n.validate().unwrap();
            }
        }
    }

    #[test]
    fn hill_accepts_improvement_and_reverts_otherwise() {
        let mut c = Controller::new(params(Policy::Hill), p10());
        // baseline window: 3 intervals, then a trial of lat_timer 250 -> 500
        for _ in 0..2 {
            assert!(c.step(&sig(0.10), false).is_empty());
        }
        let e = c.step(&sig(0.10), false);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, "try");
        assert_eq!(c.current().lat_timer_ns, 500_000);
        // settle 1 + window 3, better tail -> accept, then momentum: 500 -> 1000
        for _ in 0..3 {
            assert!(c.step(&sig(0.02), false).is_empty());
        }
        let e = c.step(&sig(0.02), false);
        assert_eq!(e[0].kind, "accept");
        assert_eq!(e[1].kind, "try");
        assert_eq!(c.status().accepted.lat_timer_ns, 500_000);
        assert_eq!(c.current().lat_timer_ns, 1_000_000);
        // worse -> revert to the accepted 500 us, re-baseline
        for _ in 0..3 {
            c.step(&sig(0.05), false);
        }
        let e = c.step(&sig(0.05), false);
        assert_eq!(e[0].kind, "revert");
        assert_eq!(c.current().lat_timer_ns, 500_000);
        assert_eq!(c.status().reverts, 1);
        assert_eq!(c.status().state, "baseline");
    }

    #[test]
    fn hill_reverts_immediately_on_regression() {
        let mut c = Controller::new(params(Policy::Hill), p10());
        for _ in 0..3 {
            c.step(&sig(0.05), false);
        }
        assert_ne!(c.current(), p10());
        c.step(&sig(0.9), false); // settle interval: ignored
        let e = c.step(&sig(0.9), false);
        assert_eq!(e[0].kind, "revert");
        assert!(e[0].reason.starts_with("regression"));
        assert_eq!(c.current(), p10());
    }

    #[test]
    fn hill_noise_within_margin_is_not_accepted() {
        let mut c = Controller::new(params(Policy::Hill), p10());
        for _ in 0..3 {
            c.step(&sig(0.050), false);
        }
        for _ in 0..3 {
            c.step(&sig(0.049), false); // +0.001 objective < margin 0.005
        }
        let e = c.step(&sig(0.049), false);
        assert_eq!(e[0].kind, "revert");
        assert_eq!(c.current(), p10());
    }

    #[test]
    fn freeze_reverts_to_accepted_and_holds() {
        let mut c = Controller::new(params(Policy::Hill), p10());
        for _ in 0..3 {
            c.step(&sig(0.05), false);
        }
        assert_ne!(c.current(), p10()); // a trial is in flight
        let e = c.step(&sig(0.05), true);
        assert_eq!(e[0].kind, "freeze");
        assert_eq!(c.current(), p10());
        for _ in 0..20 {
            assert!(c.step(&sig(0.0), true).is_empty());
            assert_eq!(c.current(), p10());
        }
        assert_eq!(c.status().state, "frozen");
        let e = c.step(&sig(0.05), false);
        assert_eq!(e[0].kind, "unfreeze");
    }

    #[test]
    fn context_change_aborts_trial() {
        let mut c = Controller::new(params(Policy::Hill), p10());
        for _ in 0..3 {
            c.step(&sig(0.05), false);
        }
        assert_ne!(c.current(), p10());
        let other = Signals {
            batch_util: 0.1,
            lat_wake_per_cpu_s: 1000.0,
            ..sig(0.05)
        };
        assert!(c.step(&other, false).is_empty()); // unconfirmed: discarded
        let e = c.step(&other, false);
        assert_eq!(e[0].kind, "context");
        assert_eq!(c.current(), p10());
        assert_eq!(c.status().context, Some(context(&other)));
    }

    #[test]
    fn rng_is_deterministic() {
        let mut a = Rng::new(42);
        let mut b = Rng::new(42);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let mut r = Rng::new(1);
        for _ in 0..1000 {
            let u = r.unit();
            assert!((0.0..1.0).contains(&u));
            assert!(r.below(6) < 6);
        }
    }

    #[test]
    fn arm_selection() {
        let mut rng = Rng::new(3);
        let mut st = vec![ArmStat::NEW; 4];
        assert_eq!(select_arm(&st, 0.15, &mut rng), (0, "init"));
        for (i, a) in st.iter_mut().enumerate() {
            a.update(i as f64 * 0.1, 0.0);
        }
        // eps = 0: always the best arm
        for _ in 0..50 {
            assert_eq!(select_arm(&st, 0.0, &mut rng), (3, "exploit"));
        }
        // eps = 1: always explores, uniformly enough to hit every arm
        let mut seen = [false; 4];
        for _ in 0..200 {
            let (i, how) = select_arm(&st, 1.0, &mut rng);
            assert_eq!(how, "explore");
            seen[i] = true;
        }
        assert!(seen.iter().all(|&x| x));
        // seeded: identical sequences
        let mut r1 = Rng::new(9);
        let mut r2 = Rng::new(9);
        let s1: Vec<_> = (0..30).map(|_| select_arm(&st, 0.3, &mut r1)).collect();
        let s2: Vec<_> = (0..30).map(|_| select_arm(&st, 0.3, &mut r2)).collect();
        assert_eq!(s1, s2);
    }

    #[test]
    fn bandit_arms_start_with_base() {
        let a = bandit_arms(&p10());
        assert_eq!(a[0], p10());
        assert_eq!(a.len(), 6);
        for x in &a {
            x.validate().unwrap();
        }
    }

    #[test]
    fn bandit_tries_every_arm_then_exploits_best() {
        let mut c = Controller::new(params(Policy::Bandit), p10());
        let arms = bandit_arms(&p10());
        // arm 3 (lat_timer 1000, clamp 0... whatever it is) is the best one
        let best = arms[3];
        let quality = |t: Tunables| if t == best { 0.0 } else { 0.10 };
        for _ in 0..400 {
            let s = sig(quality(c.current()));
            c.step(&s, false);
        }
        let st = c.status();
        assert!(st.arms.iter().all(|(_, a)| a.n > 0), "every arm tried");
        assert_eq!(st.accepted, best);
        let pulls_best = st.arms.iter().find(|(t, _)| *t == best).unwrap().1.n;
        let pulls_max = st.arms.iter().map(|(_, a)| a.n).max().unwrap();
        assert_eq!(pulls_best, pulls_max, "best arm pulled most");
    }

    #[test]
    fn ctx_keeps_one_table_per_signature() {
        let mut c = Controller::new(params(Policy::Ctx), p10());
        for _ in 0..40 {
            c.step(&sig(0.05), false);
        }
        let ctx_a = c.status().context;
        let tried_a = c.status().arms.iter().filter(|(_, a)| a.n > 0).count();
        assert!(tried_a > 0);
        let other = Signals {
            batch_util: 0.1,
            lat_wake_per_cpu_s: 1000.0,
            ..sig(0.05)
        };
        let mut saw_ctx = false;
        for _ in 0..2 {
            saw_ctx |= c.step(&other, false).iter().any(|e| e.kind == "context");
        }
        assert!(saw_ctx);
        assert_ne!(c.status().context, ctx_a);
        // the new table starts empty (its first pull is in flight, nothing recorded yet)
        assert!(c.status().arms.iter().all(|(_, a)| a.n == 0));
    }

    #[test]
    fn bandit_forgets_on_context_change() {
        let mut c = Controller::new(params(Policy::Bandit), p10());
        for _ in 0..40 {
            c.step(&sig(0.05), false);
        }
        assert!(c.status().arms.iter().any(|(_, a)| a.n > 0));
        let other = Signals {
            batch_util: 0.1,
            lat_wake_per_cpu_s: 1000.0,
            ..sig(0.05)
        };
        c.step(&other, false);
        let e = c.step(&other, false);
        assert_eq!(e[0].kind, "context");
        assert!(c.status().arms.iter().all(|(_, a)| a.n == 0));
    }

    #[test]
    fn observe_never_changes() {
        let mut c = Controller::new(params(Policy::Observe), p10());
        let mut windows = 0;
        for i in 0..30 {
            for e in c.step(&sig((i % 5) as f64 * 0.1), false) {
                assert_eq!(e.kind, "window");
                windows += 1;
            }
            assert_eq!(c.current(), p10());
        }
        assert_eq!(windows, 10);
        assert_eq!(c.status().changes, 0);
    }

    #[test]
    fn adopt_manual_tune() {
        let mut c = Controller::new(params(Policy::Hill), p10());
        let m = Tunables {
            lat_timer_ns: 1_000_000,
            ..p10()
        };
        let e = c.adopt(m);
        assert_eq!(e.kind, "adopt");
        assert_eq!(c.current(), m);
        assert_eq!(c.status().accepted, m);
    }

    #[test]
    fn slice_knobs_only_with_class_slices() {
        // P10 (no class slices): the hill climber cycles through the 3 active knobs only
        let mut c = Controller::new(params(Policy::Hill), p10());
        let mut tried = std::collections::BTreeSet::new();
        for _ in 0..200 {
            for e in c.step(&sig(0.05), false) {
                if e.kind == "try" {
                    tried.insert(e.reason.split(' ').next().unwrap().to_string());
                }
            }
        }
        assert!(tried.iter().all(|k| !k.starts_with("slice_")), "{tried:?}");
        assert_eq!(tried.len(), 3);
        let mut c = Controller::new(Params::new(Policy::Hill, 3, 7, 500, true), p10());
        let mut tried = std::collections::BTreeSet::new();
        for _ in 0..400 {
            for e in c.step(&sig(0.05), false) {
                if e.kind == "try" {
                    tried.insert(e.reason.split(' ').next().unwrap().to_string());
                }
            }
        }
        assert_eq!(tried.len(), 5);
    }
}

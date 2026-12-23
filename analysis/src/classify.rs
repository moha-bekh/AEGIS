//! Offline replay of the rule-based classifier (ADR 0009, revision r2; r1 selectable).
//!
//! This is a bit-exact mirror of `tw_classify()` in `scheduler/bpf/taskwin.bpf.h`: u64
//! integer arithmetic, truncating division, same order of operations, same caps. With the
//! default parameters, replaying the windows of a `taskwin/v2` file must reproduce the
//! decision trace written by the BPF observer field for field (`replay_file` checks it).
//! Parameters can be overridden for offline tuning experiments; the ADR stays normative.

use crate::input::{TaskId, Taskwin, Window, group_by_task};
use serde::Serialize;

pub const CLASSES: [&str; 5] = [
    "unknown",
    "interactive",
    "cpu_bound",
    "sleepy_or_io_like",
    "mixed",
];
pub const RULES: [&str; 7] = [
    "none",
    "IO_D",
    "CPU",
    "INTERACTIVE",
    "SLEEPY",
    "DEFAULT",
    "STAY",
];

pub const C_UNKNOWN: u8 = 0;
pub const C_INTERACTIVE: u8 = 1;
pub const C_CPU: u8 = 2;
pub const C_SLEEPY: u8 = 3;
pub const C_MIXED: u8 = 4;

pub const R_IO_D: u8 = 1;
pub const R_CPU: u8 = 2;
pub const R_INTERACTIVE: u8 = 3;
pub const R_SLEEPY: u8 = 4;
pub const R_DEFAULT: u8 = 5;
pub const R_STAY: u8 = 6;

/// Cap of `x_burst` and `x_wake` (ADR 0009).
pub const CAP: u64 = 10_000_000;

pub fn class_index(name: &str) -> Option<u8> {
    CLASSES.iter().position(|c| *c == name).map(|i| i as u8)
}

pub fn rule_index(name: &str) -> Option<u8> {
    RULES.iter().position(|c| *c == name).map(|i| i as u8)
}

/// `lg(x) = 1000*floor(log2 x) + 1000*(x - 2^k)/2^k`, `lg(0) = 0` (ADR 0009).
pub fn lg(x: u64) -> u64 {
    if x == 0 {
        return 0;
    }
    let k = 63 - u64::from(x.leading_zeros());
    let p = 1u64 << k;
    1000 * k + 1000 * (x - p) / p
}

/// Duration-weighted EWMA step, `a` in per mille (ADR 0009).
pub fn ewma(e: u64, x: u64, a: u64) -> u64 {
    if x >= e {
        e + (x - e).wrapping_mul(a) / 1000
    } else {
        e - (e - x).wrapping_mul(a) / 1000
    }
}

/// Classifier parameters. Defaults = ADR 0009 r2 (`window_ns` = header `window_ns`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Params {
    /// ADR revision of the input shares: 1 = `x_cpu`/`x_blk` over the window duration `d`;
    /// 2 = over the task's own time `cpu + blocked` (excluding runnable wait).
    pub rev: u64,
    /// W: reference window (ns); from the taskwin header unless overridden.
    pub window_ns: u64,
    /// EWMA weight of a window of duration W (per mille).
    pub alpha: u64,
    /// Confirmation: consecutive differing candidates needed to change class.
    pub k: u64,
    /// Minimum observation, in multiples of W (`obs_ns < min_obs * W` => unknown).
    pub min_obs: u64,
    pub io_d_blk: u64,
    pub io_d_dfrac: u64,
    pub cpu_cpu: u64,
    pub cpu_lburst: u64,
    pub int_lburst: u64,
    pub int_wake: u64,
    pub slp_blk: u64,
    pub slp_wake: u64,
    pub stay_cpu_cpu: u64,
    pub stay_cpu_lburst: u64,
    pub stay_int_lburst: u64,
    pub stay_int_wake: u64,
    pub stay_slp_d_blk: u64,
    pub stay_slp_d_dfrac: u64,
    pub stay_slp_blk: u64,
    pub stay_slp_wake: u64,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            rev: 3,
            window_ns: 100_000_000,
            alpha: 500,
            k: 2,
            min_obs: 3,
            io_d_blk: 300,
            io_d_dfrac: 500,
            cpu_cpu: 700,
            cpu_lburst: 12220,
            int_lburst: 10953,
            int_wake: 20,
            slp_blk: 500,
            slp_wake: 20,
            stay_cpu_cpu: 500,
            stay_cpu_lburst: 10953,
            stay_int_lburst: 11953,
            stay_int_wake: 10,
            stay_slp_d_blk: 200,
            stay_slp_d_dfrac: 300,
            stay_slp_blk: 400,
            stay_slp_wake: 40,
        }
    }
}

/// `--param` names, in the order of the ADR, with a short description.
pub const PARAM_NAMES: [(&str, &str); 21] = [
    (
        "rev",
        "ADR 0009 revision of x_cpu/x_blk: 1 (over d) or 2 (over own time) (2)",
    ),
    (
        "window_ns",
        "W, reference window in ns (default: taskwin header window_ns)",
    ),
    ("alpha", "EWMA weight per W, per mille (400)"),
    ("k", "confirmation count K (2)"),
    ("min_obs", "minimum observation in multiples of W (3)"),
    ("io_d.blk", "IO_D entry: e_blk >= (300)"),
    ("io_d.dfrac", "IO_D entry: e_dfrac >= (500)"),
    ("cpu.cpu", "CPU entry: e_cpu >= (700)"),
    ("cpu.lburst", "CPU entry: e_lburst >= (12220 = 5 ms)"),
    (
        "int.lburst",
        "INTERACTIVE entry: e_lburst <= (10953 = 2 ms)",
    ),
    ("int.wake", "INTERACTIVE entry: e_wake >= (20)"),
    ("slp.blk", "SLEEPY entry: e_blk >= (500)"),
    ("slp.wake", "SLEEPY entry: e_wake < (20)"),
    ("stay_cpu.cpu", "cpu_bound stay: e_cpu >= (500)"),
    ("stay_cpu.lburst", "cpu_bound stay: e_lburst >= (10953)"),
    (
        "stay_int.lburst",
        "interactive stay: e_lburst <= (11953 = 4 ms)",
    ),
    ("stay_int.wake", "interactive stay: e_wake >= (10)"),
    ("stay_slp.d_blk", "sleepy stay (D branch): e_blk >= (200)"),
    (
        "stay_slp.d_dfrac",
        "sleepy stay (D branch): e_dfrac >= (300)",
    ),
    ("stay_slp.blk", "sleepy stay (S branch): e_blk >= (400)"),
    ("stay_slp.wake", "sleepy stay (S branch): e_wake < (40)"),
];

impl Params {
    /// Apply one `name=value` override (value: unsigned integer).
    pub fn set(&mut self, kv: &str) -> Result<(), String> {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| format!("--param expects name=value, got {kv:?}"))?;
        let v: u64 = v
            .trim()
            .parse()
            .map_err(|_| format!("--param {k}: value must be an unsigned integer, got {v:?}"))?;
        if k.trim() == "rev" && !(1..=3).contains(&v) {
            return Err(format!("--param rev must be 1, 2 or 3, got {v}"));
        }
        let slot = match k.trim() {
            "rev" => &mut self.rev,
            "window_ns" => &mut self.window_ns,
            "alpha" => &mut self.alpha,
            "k" => &mut self.k,
            "min_obs" => &mut self.min_obs,
            "io_d.blk" => &mut self.io_d_blk,
            "io_d.dfrac" => &mut self.io_d_dfrac,
            "cpu.cpu" => &mut self.cpu_cpu,
            "cpu.lburst" => &mut self.cpu_lburst,
            "int.lburst" => &mut self.int_lburst,
            "int.wake" => &mut self.int_wake,
            "slp.blk" => &mut self.slp_blk,
            "slp.wake" => &mut self.slp_wake,
            "stay_cpu.cpu" => &mut self.stay_cpu_cpu,
            "stay_cpu.lburst" => &mut self.stay_cpu_lburst,
            "stay_int.lburst" => &mut self.stay_int_lburst,
            "stay_int.wake" => &mut self.stay_int_wake,
            "stay_slp.d_blk" => &mut self.stay_slp_d_blk,
            "stay_slp.d_dfrac" => &mut self.stay_slp_d_dfrac,
            "stay_slp.blk" => &mut self.stay_slp_blk,
            "stay_slp.wake" => &mut self.stay_slp_wake,
            other => {
                let names: Vec<&str> = PARAM_NAMES.iter().map(|(n, _)| *n).collect();
                return Err(format!(
                    "unknown --param {other:?} (known: {})",
                    names.join(", ")
                ));
            }
        };
        if (k.trim() == "window_ns" || k.trim() == "k") && v == 0 {
            return Err(format!("--param {k} must be > 0"));
        }
        *slot = v;
        Ok(())
    }
}

/// The raw fields of a closed window the classifier reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Inputs {
    pub d: u64,
    pub cpu_ns: u64,
    pub wakeups: u64,
    pub bursts_n: u64,
    pub bursts_sum_ns: u64,
    /// `burst_acc` at window close (burst still in progress).
    pub open_burst_ns: u64,
    pub blocked_s_ns: u64,
    pub blocked_d_ns: u64,
}

impl Inputs {
    pub fn from_window(w: &Window) -> Inputs {
        Inputs {
            d: w.win_end_ns.wrapping_sub(w.win_start_ns),
            cpu_ns: w.cpu_ns,
            wakeups: w.wakeups,
            bursts_n: w.bursts.n,
            bursts_sum_ns: w.bursts.sum_ns.unwrap_or(0),
            open_burst_ns: w.open_burst_ns,
            blocked_s_ns: w.blocked_s_ns,
            blocked_d_ns: w.blocked_d_ns,
        }
    }
}

/// Per-task classifier state (`struct tw_state` classifier part).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
    pub init: bool,
    pub cls: u8,
    pub pending: u64,
    pub streak: u64,
    pub class_changes: u64,
    pub e_cpu: u64,
    pub e_wake: u64,
    pub e_lburst: u64,
    pub e_blk: u64,
    pub e_dfrac: u64,
    pub obs_ns: u64,
}

/// What the BPF writes into the emitted window (`r->cls` ... `r->obs_ns`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub class: u8,
    pub rule: u8,
    pub confidence: u64,
    pub class_changes: u64,
    pub pending: u64,
    pub e_cpu: u64,
    pub e_wake: u64,
    pub e_lburst: u64,
    pub e_blk: u64,
    pub e_dfrac: u64,
    pub obs_ns: u64,
}

impl Decision {
    /// Decision recorded by the BPF in a v2 window; `None` if class/rule names are unknown.
    pub fn from_window(w: &Window) -> Option<Decision> {
        Some(Decision {
            class: class_index(&w.class)?,
            rule: rule_index(&w.rule)?,
            confidence: w.confidence,
            class_changes: w.class_changes,
            pending: w.pending,
            e_cpu: w.e_cpu,
            e_wake: w.e_wake,
            e_lburst: w.e_lburst,
            e_blk: w.e_blk,
            e_dfrac: w.e_dfrac,
            obs_ns: w.obs_ns,
        })
    }

    pub fn class_name(&self) -> &'static str {
        CLASSES.get(self.class as usize).copied().unwrap_or("?")
    }

    pub fn rule_name(&self) -> &'static str {
        RULES.get(self.rule as usize).copied().unwrap_or("?")
    }
}

fn stay(c: u8, st: &State, p: &Params) -> bool {
    match c {
        C_CPU => st.e_cpu >= p.stay_cpu_cpu && st.e_lburst >= p.stay_cpu_lburst,
        C_INTERACTIVE => st.e_lburst <= p.stay_int_lburst && st.e_wake >= p.stay_int_wake,
        C_SLEEPY => {
            (st.e_blk >= p.stay_slp_d_blk && st.e_dfrac >= p.stay_slp_d_dfrac)
                || (st.e_blk >= p.stay_slp_blk && st.e_wake < p.stay_slp_wake)
        }
        _ => false,
    }
}

/// Entry rules in ADR order; first true wins.
fn entry(st: &State, p: &Params) -> (u8, u8) {
    if st.e_blk >= p.io_d_blk && st.e_dfrac >= p.io_d_dfrac {
        (C_SLEEPY, R_IO_D)
    } else if st.e_cpu >= p.cpu_cpu && st.e_lburst >= p.cpu_lburst {
        (C_CPU, R_CPU)
    } else if st.e_lburst <= p.int_lburst && st.e_wake >= p.int_wake {
        (C_INTERACTIVE, R_INTERACTIVE)
    } else if st.e_blk >= p.slp_blk && st.e_wake < p.slp_wake {
        (C_SLEEPY, R_SLEEPY)
    } else {
        (C_MIXED, R_DEFAULT)
    }
}

/// One window close: mirror of `tw_classify()`.
pub fn step(st: &mut State, w: &Inputs, p: &Params) -> Decision {
    let d = if w.d == 0 { 1 } else { w.d };
    let blk = w.blocked_s_ns.wrapping_add(w.blocked_d_ns);
    // r1: shares over the window duration; r2: over the task's own time (cpu + blocked)
    let own = w.cpu_ns.wrapping_add(blk);
    let share = |num: u64| -> u64 {
        if p.rev == 1 {
            (num.wrapping_mul(1000) / d).min(1000)
        } else {
            // own == 0 => 0
            num.wrapping_mul(1000)
                .checked_div(own)
                .map_or(0, |v| v.min(1000))
        }
    };
    let mut x_cpu = share(w.cpu_ns);
    let x_wake = (w.wakeups.wrapping_mul(1_000_000_000) / d).min(CAP);
    // r1/r2: mean closed burst, or the burst still open at close when none was closed.
    // r3: the open burst counts as one more burst: (sum + open) / (n + [open > 0]).
    let x_burst = if p.rev >= 3 {
        let n = w.bursts_n + u64::from(w.open_burst_ns > 0);
        w.bursts_sum_ns
            .wrapping_add(w.open_burst_ns)
            .checked_div(n)
            .unwrap_or(0)
            / 1000
    } else {
        w.bursts_sum_ns
            .checked_div(w.bursts_n)
            .unwrap_or(w.open_burst_ns)
            / 1000
    };
    let x_lburst = lg(x_burst.min(CAP));
    let mut x_blk = share(blk);
    // blk == 0 => 0
    let x_dfrac = w
        .blocked_d_ns
        .wrapping_mul(1000)
        .checked_div(blk)
        .unwrap_or(0);

    if p.rev != 1 && own == 0 && st.init {
        // r2: the window only contains runnable wait: no information, averages unchanged
        x_cpu = st.e_cpu;
        x_blk = st.e_blk;
    }
    if !st.init {
        st.e_cpu = x_cpu;
        st.e_wake = x_wake;
        st.e_lburst = x_lburst;
        st.e_blk = x_blk;
        st.e_dfrac = x_dfrac;
        st.init = true;
    } else {
        let a = (p.alpha.wrapping_mul(d) / p.window_ns).min(1000);
        st.e_cpu = ewma(st.e_cpu, x_cpu, a);
        st.e_wake = ewma(st.e_wake, x_wake, a);
        st.e_lburst = ewma(st.e_lburst, x_lburst, a);
        st.e_blk = ewma(st.e_blk, x_blk, a);
        st.e_dfrac = ewma(st.e_dfrac, x_dfrac, a);
    }
    st.obs_ns = st.obs_ns.wrapping_add(d);

    let (cand, rule) = if stay(st.cls, st, p) {
        (st.cls, R_STAY)
    } else {
        entry(st, p)
    };

    if st.obs_ns < p.min_obs.wrapping_mul(p.window_ns) {
        st.cls = C_UNKNOWN;
        st.pending = 0;
        st.streak = 0;
    } else if st.cls == C_UNKNOWN {
        st.cls = cand;
        st.class_changes += 1;
    } else if cand == st.cls {
        st.pending = 0;
        if st.streak < 4 {
            st.streak += 1;
        }
    } else if p.rev >= 3 {
        // r3: confirmation by time, not by window count (long event-free windows of a
        // CPU-bound thread used to leave short phases unconfirmed)
        st.pending = st.pending.wrapping_add(d);
        if st.pending >= p.k.wrapping_mul(p.window_ns) {
            st.cls = cand;
            st.pending = 0;
            st.streak = 0;
            st.class_changes += 1;
        }
    } else {
        st.pending += 1;
        if st.pending >= p.k {
            st.cls = cand;
            st.pending = 0;
            st.streak = 0;
            st.class_changes += 1;
        }
    }

    Decision {
        class: st.cls,
        rule,
        confidence: st.streak * 250,
        class_changes: st.class_changes,
        // r3 exports the pending time in ms; r1/r2 the pending window count
        pending: if p.rev >= 3 {
            st.pending / 1_000_000
        } else {
            st.pending
        },
        e_cpu: st.e_cpu,
        e_wake: st.e_wake,
        e_lburst: st.e_lburst,
        e_blk: st.e_blk,
        e_dfrac: st.e_dfrac,
        obs_ns: st.obs_ns,
    }
}

/// One replayed window with the BPF decision found in the file (if any).
#[derive(Debug, Clone, Serialize)]
pub struct ReplayedWindow {
    pub pid: i64,
    pub tgid: i64,
    pub start_time_ns: u64,
    pub comm: String,
    pub reason: String,
    pub win_start_ns: u64,
    pub win_end_ns: u64,
    #[serde(serialize_with = "ser_decision")]
    pub replay: Decision,
    #[serde(serialize_with = "ser_opt_decision")]
    pub bpf: Option<Decision>,
    /// Names of the fields that differ (empty = equal or not compared).
    pub mismatched_fields: Vec<&'static str>,
}

fn decision_json(d: &Decision) -> serde_json::Value {
    serde_json::json!({
        "class": d.class_name(), "rule": d.rule_name(), "confidence": d.confidence,
        "class_changes": d.class_changes, "pending": d.pending,
        "e_cpu": d.e_cpu, "e_wake": d.e_wake, "e_lburst": d.e_lburst,
        "e_blk": d.e_blk, "e_dfrac": d.e_dfrac, "obs_ns": d.obs_ns,
    })
}

fn ser_decision<S: serde::Serializer>(d: &Decision, s: S) -> Result<S::Ok, S::Error> {
    decision_json(d).serialize(s)
}

fn ser_opt_decision<S: serde::Serializer>(d: &Option<Decision>, s: S) -> Result<S::Ok, S::Error> {
    d.as_ref().map(decision_json).serialize(s)
}

/// Field-by-field comparison; returns the names of the differing fields.
pub fn diff(a: &Decision, b: &Decision) -> Vec<&'static str> {
    let mut v = Vec::new();
    let pairs: [(&'static str, u64, u64); 11] = [
        ("class", a.class.into(), b.class.into()),
        ("rule", a.rule.into(), b.rule.into()),
        ("confidence", a.confidence, b.confidence),
        ("class_changes", a.class_changes, b.class_changes),
        ("pending", a.pending, b.pending),
        ("e_cpu", a.e_cpu, b.e_cpu),
        ("e_wake", a.e_wake, b.e_wake),
        ("e_lburst", a.e_lburst, b.e_lburst),
        ("e_blk", a.e_blk, b.e_blk),
        ("e_dfrac", a.e_dfrac, b.e_dfrac),
        ("obs_ns", a.obs_ns, b.obs_ns),
    ];
    for (n, x, y) in pairs {
        if x != y {
            v.push(n);
        }
    }
    v
}

/// Replay of one file.
#[derive(Debug, Clone, Serialize)]
pub struct Replay {
    pub params: Params,
    pub defaults: bool,
    pub tasks: usize,
    pub windows: Vec<ReplayedWindow>,
    /// Windows whose BPF decision could be read (v2 fields with known class/rule names).
    pub compared: usize,
    /// Windows with at least one differing field (only when `defaults`).
    pub mismatches: usize,
    /// Windows without a readable BPF decision (v1 file, unknown names).
    pub no_bpf_decision: usize,
}

/// Parameters for a file: ADR defaults with W from the header, then `overrides`.
/// Returns `(params, are_defaults)`; `rev` does not count as an override (the defaults of
/// the selected revision are what the BPF of that revision computes).
pub fn params_for(tw: &Taskwin, overrides: &[String]) -> Result<(Params, bool), String> {
    let mut def = Params::default();
    if let Some(w) = tw.header.as_ref().map(|h| h.window_ns).filter(|w| *w > 0) {
        def.window_ns = w;
    }
    let mut p = def.clone();
    for kv in overrides {
        p.set(kv)?;
    }
    // alpha default depends on the revision: 400 up to r2, 500 from r3 (ADR 0009 r3)
    let rev_alpha = if p.rev >= 3 { 500 } else { 400 };
    let alpha_overridden = overrides
        .iter()
        .any(|kv| kv.split('=').next().map(str::trim) == Some("alpha"));
    if !alpha_overridden {
        p.alpha = rev_alpha;
    }
    def.rev = p.rev;
    def.alpha = rev_alpha;
    let is_def = p == def;
    Ok((p, is_def))
}

/// Classes of one task's windows (in order): the BPF trace (`params == None`) or a replay.
/// `None` entries: BPF class missing/unknown name (v1 file).
pub fn task_classes(wins: &[&Window], params: Option<&Params>) -> Vec<Option<u8>> {
    match params {
        None => wins.iter().map(|w| class_index(&w.class)).collect(),
        Some(p) => {
            let mut st = State::default();
            wins.iter()
                .map(|w| Some(step(&mut st, &Inputs::from_window(w), p).class))
                .collect()
        }
    }
}

/// Replay every task of the file in window order, per task identity
/// `(pid, tgid, start_time_ns)`, and compare with the BPF trace when `defaults`.
pub fn replay_file(tw: &Taskwin, p: &Params, defaults: bool) -> Replay {
    let groups = group_by_task(&tw.windows);
    let mut out = Replay {
        params: p.clone(),
        defaults,
        tasks: groups.len(),
        windows: Vec::with_capacity(tw.windows.len()),
        compared: 0,
        mismatches: 0,
        no_bpf_decision: 0,
    };
    for (id, wins) in &groups {
        replay_task(id, wins, p, defaults, &mut out);
    }
    out
}

fn replay_task(id: &TaskId, wins: &[&Window], p: &Params, defaults: bool, out: &mut Replay) {
    let mut st = State::default();
    for w in wins {
        let dec = step(&mut st, &Inputs::from_window(w), p);
        let bpf = Decision::from_window(w);
        let mut mismatched = Vec::new();
        match &bpf {
            Some(b) => {
                out.compared += 1;
                if defaults {
                    mismatched = diff(&dec, b);
                    if !mismatched.is_empty() {
                        out.mismatches += 1;
                    }
                }
            }
            None => out.no_bpf_decision += 1,
        }
        out.windows.push(ReplayedWindow {
            pid: id.pid,
            tgid: id.tgid,
            start_time_ns: id.start_time_ns,
            comm: w.comm.clone(),
            reason: w.reason.clone(),
            win_start_ns: w.win_start_ns,
            win_end_ns: w.win_end_ns,
            replay: dec,
            bpf,
            mismatched_fields: mismatched,
        });
    }
}

#[cfg(test)]
mod tests {
    /// r1/r2 unit tests pin revision 2 (the default is r3 since ADR 0009 r3).
    fn p2() -> Params {
        Params {
            rev: 2,
            alpha: 400,
            ..Params::default()
        }
    }

    use super::*;

    const MS: u64 = 1_000_000;
    const W: u64 = 100 * MS;

    #[test]
    fn lg_reference_points() {
        assert_eq!(lg(0), 0);
        assert_eq!(lg(1), 0);
        assert_eq!(lg(2), 1000);
        assert_eq!(lg(3), 1500);
        assert_eq!(lg(1000), 9953);
        assert_eq!(lg(2000), 10953);
        assert_eq!(lg(4000), 11953);
        assert_eq!(lg(5000), 12220);
        assert_eq!(lg(CAP), 23000 + 1000 * (CAP - (1 << 23)) / (1 << 23));
    }

    /// Same loop as the BPF `tw_lg`, to check the leading_zeros shortcut.
    fn lg_bpf(x: u64) -> u64 {
        if x == 0 {
            return 0;
        }
        let (mut k, mut p) = (0u64, 1u64);
        for _ in 0..40 {
            if p << 1 > x {
                break;
            }
            p <<= 1;
            k += 1;
        }
        1000 * k + 1000 * (x - p) / p
    }

    #[test]
    fn lg_matches_bpf_loop() {
        for x in (0..5000).chain([CAP - 1, CAP, 1 << 23, (1 << 23) - 1, 65535, 65536]) {
            assert_eq!(lg(x), lg_bpf(x), "x={x}");
        }
    }

    #[test]
    fn ewma_truncates_toward_e() {
        assert_eq!(ewma(0, 1000, 400), 400);
        assert_eq!(ewma(1000, 0, 400), 600);
        assert_eq!(ewma(10, 13, 400), 11); // 10 + 3*400/1000 = 10 + 1
        assert_eq!(ewma(13, 10, 400), 12); // 13 - 1
        assert_eq!(ewma(5, 5, 400), 5);
        assert_eq!(ewma(0, 1000, 1000), 1000);
        assert_eq!(ewma(0, 1000, 0), 0);
    }

    fn inp(d: u64) -> Inputs {
        Inputs {
            d,
            ..Default::default()
        }
    }

    fn cpu_win() -> Inputs {
        Inputs {
            cpu_ns: W,
            open_burst_ns: 50 * MS,
            ..inp(W)
        }
    }

    fn int_win() -> Inputs {
        // 100 wakeups/s, 300 us bursts, 3% cpu, 97% blocked (S)
        Inputs {
            cpu_ns: 3 * MS,
            wakeups: 10,
            bursts_n: 10,
            bursts_sum_ns: 3 * MS,
            blocked_s_ns: 97 * MS,
            ..inp(W)
        }
    }

    #[test]
    fn first_window_initialises_and_alpha_is_duration_weighted() {
        let p = p2();
        let mut st = State::default();
        let d = step(&mut st, &cpu_win(), &p);
        assert_eq!((d.e_cpu, d.e_lburst, d.e_wake), (1000, lg(50_000), 0));
        assert_eq!(d.class, C_UNKNOWN);
        // half a window: a = 200
        let mut half = int_win();
        half.d = W / 2;
        half.cpu_ns = 0;
        let d = step(&mut st, &half, &p);
        assert_eq!(d.e_cpu, 1000 - 1000 * 200 / 1000);
        // very long window: a capped at 1000 => e = x
        let mut long = int_win();
        long.d = 10 * W;
        long.blocked_s_ns = 10 * W;
        long.cpu_ns = 0;
        let d = step(&mut st, &long, &p);
        assert_eq!(d.e_blk, 1000);
    }

    #[test]
    fn x_burst_uses_open_burst_only_without_closed_bursts() {
        let p = p2();
        let mut st = State::default();
        let w = Inputs {
            bursts_n: 2,
            bursts_sum_ns: 4 * MS,
            open_burst_ns: 900 * MS,
            ..inp(W)
        };
        assert_eq!(step(&mut st, &w, &p).e_lburst, lg(2000));
        let mut st = State::default();
        let w = Inputs {
            open_burst_ns: 3 * MS,
            ..inp(W)
        };
        assert_eq!(step(&mut st, &w, &p).e_lburst, lg(3000));
    }

    #[test]
    fn min_observation_then_immediate_first_class() {
        let p = p2();
        let mut st = State::default();
        let a = step(&mut st, &cpu_win(), &p);
        let b = step(&mut st, &cpu_win(), &p);
        assert_eq!((a.class, b.class), (C_UNKNOWN, C_UNKNOWN));
        assert_eq!(b.rule, R_CPU, "rule is exported during warm-up too");
        let c = step(&mut st, &cpu_win(), &p); // obs = 3W: not < 3W
        assert_eq!(c.class, C_CPU);
        assert_eq!((c.class_changes, c.confidence), (1, 0));
        let d = step(&mut st, &cpu_win(), &p);
        assert_eq!((d.rule, d.confidence), (R_STAY, 250));
        let mut q = p2();
        q.set("min_obs=5").unwrap();
        let mut st = State::default();
        let cls: Vec<u8> = (0..5)
            .map(|_| step(&mut st, &cpu_win(), &q).class)
            .collect();
        assert_eq!(cls, [0, 0, 0, 0, C_CPU]);
    }

    #[test]
    fn k_confirmation_and_streak_cap() {
        let p = p2();
        let mut st = State {
            init: true,
            cls: C_CPU,
            e_cpu: 1000,
            e_lburst: lg(50_000),
            obs_ns: 10 * W,
            ..Default::default()
        };
        for i in 1..=6 {
            let d = step(&mut st, &cpu_win(), &p);
            assert_eq!(d.confidence, 250 * i.min(4));
        }
        // force an interactive candidate immediately (stay fails, INTERACTIVE entry true)
        st.e_cpu = 0;
        st.e_lburst = lg(300);
        st.e_wake = 100;
        st.e_blk = 970;
        let d1 = step(&mut st, &int_win(), &p);
        assert_eq!((d1.class, d1.pending, d1.rule), (C_CPU, 1, R_INTERACTIVE));
        assert_eq!(d1.confidence, 1000, "streak kept while pending");
        let d2 = step(&mut st, &int_win(), &p);
        assert_eq!((d2.class, d2.pending, d2.confidence), (C_INTERACTIVE, 0, 0));
        assert_eq!(d2.class_changes, 1);
        // K = 1: immediate
        let mut q = p2();
        q.set("k=1").unwrap();
        st.cls = C_CPU;
        let d = step(&mut st, &int_win(), &q);
        assert_eq!(d.class, C_INTERACTIVE);
    }

    #[test]
    fn pending_resets_when_candidate_returns() {
        let p = p2();
        let mut st = State {
            init: true,
            cls: C_INTERACTIVE,
            e_lburst: lg(300),
            e_wake: 100,
            obs_ns: 10 * W,
            ..Default::default()
        };
        st.e_wake = 5; // stay fails (wake < 10), entry -> mixed (DEFAULT)
        let mut w = inp(W);
        w.bursts_n = 1;
        w.bursts_sum_ns = 300_000;
        let d = step(&mut st, &w, &p);
        assert_eq!((d.class, d.pending, d.rule), (C_INTERACTIVE, 1, R_DEFAULT));
        st.e_wake = 1000;
        let d = step(&mut st, &int_win(), &p);
        assert_eq!((d.class, d.pending, d.rule), (C_INTERACTIVE, 0, R_STAY));
    }

    fn st_with(e_cpu: u64, e_wake: u64, e_lburst: u64, e_blk: u64, e_dfrac: u64) -> State {
        State {
            init: true,
            e_cpu,
            e_wake,
            e_lburst,
            e_blk,
            e_dfrac,
            ..Default::default()
        }
    }

    #[test]
    fn entry_rule_order() {
        let p = p2();
        // IO_D beats CPU
        assert_eq!(
            entry(&st_with(900, 0, 13000, 300, 500), &p),
            (C_SLEEPY, R_IO_D)
        );
        // CPU beats INTERACTIVE? (exclusive on lburst) CPU needs lburst >= 12220
        assert_eq!(entry(&st_with(700, 50, 12220, 0, 0), &p), (C_CPU, R_CPU));
        assert_eq!(
            entry(&st_with(699, 50, 12220, 0, 0), &p),
            (C_MIXED, R_DEFAULT)
        );
        // INTERACTIVE beats SLEEPY when wake >= 20
        assert_eq!(
            entry(&st_with(10, 20, 10953, 900, 0), &p),
            (C_INTERACTIVE, R_INTERACTIVE)
        );
        assert_eq!(
            entry(&st_with(10, 19, 10953, 900, 0), &p),
            (C_SLEEPY, R_SLEEPY)
        );
        assert_eq!(
            entry(&st_with(10, 19, 10954, 499, 0), &p),
            (C_MIXED, R_DEFAULT)
        );
    }

    #[test]
    fn hysteresis_thresholds() {
        let p = p2();
        // cpu_bound stays at e_cpu 500 / 2 ms, would not enter (700 / 5 ms)
        let s = st_with(500, 0, 10953, 0, 0);
        assert!(stay(C_CPU, &s, &p));
        assert_eq!(entry(&s, &p).0, C_MIXED);
        assert!(!stay(C_CPU, &st_with(499, 0, 10953, 0, 0), &p));
        // interactive stays up to 4 ms and 10 wakeups/s
        assert!(stay(C_INTERACTIVE, &st_with(0, 10, 11953, 0, 0), &p));
        assert!(!stay(C_INTERACTIVE, &st_with(0, 9, 11953, 0, 0), &p));
        assert!(!stay(C_INTERACTIVE, &st_with(0, 10, 11954, 0, 0), &p));
        // sleepy: D branch or S branch with wake < 40
        assert!(stay(C_SLEEPY, &st_with(0, 100, 0, 200, 300), &p));
        assert!(stay(C_SLEEPY, &st_with(0, 39, 0, 400, 0), &p));
        assert!(!stay(C_SLEEPY, &st_with(0, 40, 0, 400, 0), &p));
        // mixed / unknown never stay
        assert!(!stay(C_MIXED, &st_with(0, 0, 0, 0, 0), &p));
        assert!(!stay(C_UNKNOWN, &st_with(1000, 0, 20000, 0, 0), &p));
    }

    #[test]
    fn rev2_shares_exclude_runnable_wait() {
        // 10 ms cpu, 20 ms blocked, 70 ms waiting in the runqueue
        let w = Inputs {
            cpu_ns: 10 * MS,
            blocked_s_ns: 15 * MS,
            blocked_d_ns: 5 * MS,
            ..inp(W)
        };
        let mut st = State::default();
        let d2 = step(&mut st, &w, &p2());
        assert_eq!((d2.e_cpu, d2.e_blk, d2.e_dfrac), (333, 666, 250));
        let mut r1 = p2();
        r1.set("rev=1").unwrap();
        let mut st = State::default();
        let d1 = step(&mut st, &w, &r1);
        assert_eq!((d1.e_cpu, d1.e_blk, d1.e_dfrac), (100, 200, 250));
        // nothing but runqueue wait: own = 0 -> shares 0 on the first window...
        let mut st = State::default();
        let d = step(&mut st, &inp(W), &p2());
        assert_eq!((d.e_cpu, d.e_blk), (0, 0));
        // ...and averages unchanged afterwards (x = e), while e_wake still decays
        let mut st = State::default();
        step(&mut st, &w, &p2());
        st.e_wake = 1000;
        let d = step(&mut st, &inp(W), &p2());
        assert_eq!((d.e_cpu, d.e_blk, d.e_wake), (333, 666, 600));
        // r1 has no such rule: shares fall to 0
        let mut st = State::default();
        step(&mut st, &w, &r1);
        let d = step(&mut st, &inp(W), &r1);
        assert_eq!((d.e_cpu, d.e_blk), (60, 120));
    }

    #[test]
    fn params_for_rev_is_not_an_override() {
        let tw = Taskwin::default();
        let (p, def) = params_for(&tw, &["rev=1".into()]).unwrap();
        assert!(def);
        assert_eq!(p.rev, 1);
        let (_, def) = params_for(&tw, &["rev=1".into(), "alpha=300".into()]).unwrap();
        assert!(!def);
    }

    #[test]
    fn zero_duration_window_counts_as_one_ns() {
        let p = p2();
        let mut st = State::default();
        let d = step(
            &mut st,
            &Inputs {
                cpu_ns: 5,
                wakeups: 1,
                ..inp(0)
            },
            &p,
        );
        assert_eq!((d.obs_ns, d.e_cpu, d.e_wake), (1, 1000, CAP));
    }

    #[test]
    fn params_set_and_reject() {
        let mut p = p2();
        p.set("alpha=300").unwrap();
        p.set("int.lburst=11000").unwrap();
        assert_eq!((p.alpha, p.int_lburst), (300, 11000));
        assert!(p.set("alpha").is_err());
        assert!(p.set("alpha=-1").is_err());
        assert!(p.set("bogus=1").is_err());
        assert!(p.set("k=0").is_err());
        assert!(p.set("rev=4").is_err());
        assert!(p.set("rev=3").is_ok());
        assert!(p.set("rev=0").is_err());
        assert_eq!(PARAM_NAMES.len(), 21);
        for (n, _) in PARAM_NAMES {
            assert!(p2().set(&format!("{n}=1")).is_ok(), "{n}");
        }
    }

    #[test]
    fn r3_open_burst_counts_and_time_confirmation() {
        let p3 = Params::default();
        assert_eq!((p3.rev, p3.alpha), (3, 500));
        // open burst counts as one more burst: (2*100us + 1000us) / 3 = 400us
        let w = Inputs {
            d: 100_000_000,
            cpu_ns: 1_200_000,
            wakeups: 2,
            bursts_n: 2,
            bursts_sum_ns: 200_000,
            open_burst_ns: 1_000_000,
            blocked_s_ns: 98_000_000,
            blocked_d_ns: 0,
        };
        let mut st = State::default();
        let d = step(&mut st, &w, &p3);
        assert_eq!(d.e_lburst, lg(400));
        // time-based confirmation: one long (300 ms) window of another candidate is enough
        let mut st = State {
            init: true,
            cls: C_INTERACTIVE,
            streak: 4,
            e_cpu: 30,
            e_wake: 100,
            e_lburst: lg(300),
            e_blk: 970,
            obs_ns: 10_000_000_000,
            ..State::default()
        };
        let cpu = Inputs {
            d: 300_000_000,
            cpu_ns: 300_000_000,
            wakeups: 0,
            bursts_n: 0,
            bursts_sum_ns: 0,
            open_burst_ns: 300_000_000,
            blocked_s_ns: 0,
            blocked_d_ns: 0,
        };
        let d = step(&mut st, &cpu, &p3);
        assert_eq!(d.class, C_CPU, "300 ms >= K*W = 200 ms confirms at once");
        assert_eq!(d.pending, 0);
        // with r2 the same long window would only be pending (count 1 < K)
        let mut st2 = State {
            init: true,
            cls: C_INTERACTIVE,
            streak: 4,
            e_cpu: 30,
            e_wake: 100,
            e_lburst: lg(300),
            e_blk: 970,
            obs_ns: 10_000_000_000,
            ..State::default()
        };
        let d2 = step(&mut st2, &cpu, &p2());
        assert_eq!((d2.class, d2.pending), (C_INTERACTIVE, 1));
    }
}

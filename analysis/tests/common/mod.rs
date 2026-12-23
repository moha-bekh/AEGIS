//! Deterministic fixture generator.
//!
//! A tiny event-level simulator produces, per thread, the sequence of CPU slices
//! (became runnable -> switch-in -> switch-out), then derives from the *same* events:
//! - `taskwin/v1` windows, following the attribution rules of `docs/schemas/taskwin-v1.md`
//!   and of the observer implementation `scheduler/bpf/taskwin.bpf.h` (cpu at switch-out,
//!   rq wait and wake latency at switch-in, blocked time at wakeup, burst recorded at the
//!   voluntary switch-out, window rolled by the first event after `window_ns` *before*
//!   that event is applied, final window with reason `exit` emitted while the task is
//!   still on CPU: no switch-out and no burst for the last slice);
//! - `procstat/v1` samples (cumulative counters as procfs would show them at the sample
//!   instants: sum_exec_runtime includes the running slice, run_delay and pcount are
//!   updated at switch-in, ctxt switch counters at switch-out);
//! - a `synth/v1` JSON for the `mixed` process with its real phase change instants.
//!
//! Parameters are taken from the 2026-11-13 demonstration in `docs/phase-02-workloads.md`
//! (cpu share, switches per second, wake latencies) so that the files look like real
//! runs. They are NOT measurements.

#![allow(dead_code)]

use std::fmt::Write as _;

pub const T0: u64 = 5_000_000_000_000; // synth start_ns
pub const DURATION: u64 = 3_000_000_000;
pub const T1: u64 = T0 + DURATION;
pub const WINDOW: u64 = 100_000_000;
pub const MS: u64 = 1_000_000;
pub const US: u64 = 1_000;

pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn unif(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
    pub fn prob(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
    /// Log-uniform in [lo, hi].
    pub fn logu(&mut self, lo: u64, hi: u64) -> u64 {
        let u = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        ((lo as f64).ln() + u * ((hi as f64).ln() - (lo as f64).ln())).exp() as u64
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Ready {
    New,
    Preempt,
    Wake { from: u64, d: bool },
}

#[derive(Clone, Copy, PartialEq)]
pub enum Out {
    Preempt,
    Block,
    Exit,
}

#[derive(Clone, Copy)]
pub struct Slice {
    pub ready: u64,
    pub kind: Ready,
    pub t_in: u64,
    pub t_out: u64,
    pub out: Out,
    pub cpu: i32,
}

/// Builds the slice sequence of one thread.
pub struct Sim {
    pub rng: Rng,
    pub slices: Vec<Slice>,
    cur: Option<(u64, Ready, u64, i32)>,
    pub now: u64,
    cpu: i32,
    migrate_p: f64,
}

impl Sim {
    pub fn new(seed: u64, t_new: u64, migrate_p: f64) -> Self {
        let mut rng = Rng::new(seed);
        let cpu = rng.unif(0, 23) as i32;
        let lat = rng.unif(5 * US, 30 * US);
        Sim {
            rng,
            slices: Vec::new(),
            cur: Some((t_new, Ready::New, t_new + lat, cpu)),
            now: t_new + lat,
            cpu,
            migrate_p,
        }
    }
    fn close(&mut self, out: Out) {
        let (ready, kind, t_in, cpu) = self.cur.take().expect("no open slice");
        self.slices.push(Slice {
            ready,
            kind,
            t_in,
            t_out: self.now,
            out,
            cpu,
        });
    }
    fn maybe_migrate(&mut self) {
        if self.rng.prob(self.migrate_p) {
            self.cpu = (self.cpu + 1 + self.rng.unif(0, 22) as i32) % 24;
        }
    }
    pub fn run(&mut self, dur: u64) {
        self.now += dur;
    }
    pub fn preempt(&mut self, wait: u64) {
        self.close(Out::Preempt);
        self.maybe_migrate();
        self.cur = Some((self.now, Ready::Preempt, self.now + wait, self.cpu));
        self.now += wait;
    }
    /// Block (S or D) until `wake_at`, then wait `lat` before running again.
    pub fn block_until(&mut self, wake_at: u64, d: bool, lat: u64) {
        let from = self.now;
        self.close(Out::Block);
        self.maybe_migrate();
        let r = wake_at.max(from);
        self.cur = Some((r, Ready::Wake { from, d }, r + lat, self.cpu));
        self.now = r + lat;
    }
    pub fn exit(mut self) -> Vec<Slice> {
        self.close(Out::Exit);
        self.slices
    }
}

// ---------------------------------------------------------------------------
// Workload models (one function per synth kind)
// ---------------------------------------------------------------------------

/// Common prologue: thread created at `t_new`, ~30 us of setup, sleeps until T0.
fn prologue(seed: u64, t_new: u64, migrate_p: f64) -> Sim {
    let mut s = Sim::new(seed, t_new, migrate_p);
    s.run(30 * US);
    let lat = s.rng.unif(3 * US, 20 * US);
    s.block_until(T0, false, lat);
    s
}

/// cpu-burn: runs continuously, preempted ~10 times/s (tick preemption by other work).
fn cpu_phase(s: &mut Sim, until: u64) {
    while s.now < until {
        let q = s.rng.unif(50 * MS, 150 * MS).min(until - s.now);
        s.run(q);
        if s.now < until {
            let w = s.rng.unif(100 * US, 4 * MS);
            s.preempt(w);
        }
    }
}

/// interactive: absolute deadlines every U(1,16) ms, burst U(50,500) us.
/// Returns the deadline schedule state (next deadline).
fn interactive_phase(s: &mut Sim, mut next: u64, until: u64) -> u64 {
    loop {
        let burst = s.rng.unif(50 * US, 500 * US);
        s.run(burst);
        if s.rng.prob(0.01) {
            let w = s.rng.unif(50 * US, 500 * US);
            s.preempt(w);
        }
        next += s.rng.unif(MS, 16 * MS);
        if next < s.now {
            next = s.now; // overrun: schedule restarts
        }
        if next >= until {
            return next;
        }
        let lat = s.rng.logu(3 * US, 40 * US);
        s.block_until(next, false, lat);
    }
}

pub fn sim_cpu_burn(seed: u64, t_new: u64) -> Vec<Slice> {
    let mut s = prologue(seed, t_new, 0.2);
    cpu_phase(&mut s, T1);
    s.exit()
}

pub fn sim_interactive(seed: u64, t_new: u64) -> Vec<Slice> {
    let mut s = prologue(seed, t_new, 0.3);
    let start = s.now;
    interactive_phase(&mut s, start, T1);
    s.exit()
}

pub fn sim_sleepy(seed: u64, t_new: u64) -> Vec<Slice> {
    let mut s = prologue(seed, t_new, 0.5);
    loop {
        let burst = s.rng.unif(50 * US, 500 * US);
        s.run(burst);
        let wake = s.now + s.rng.unif(50 * MS, 200 * MS);
        if wake >= T1 {
            break;
        }
        let lat = s.rng.logu(80 * US, 500 * US);
        s.block_until(wake, false, lat);
    }
    s.exit()
}

/// io-pipe worker: one message every 5 ms (rate 200/s) from the feeder.
pub fn sim_io_worker(seed: u64, t_new: u64) -> Vec<Slice> {
    let mut s = Sim::new(seed, t_new, 0.3);
    s.run(20 * US);
    let mut k = 1;
    loop {
        let msg = T0 + k * 5 * MS + s.rng.unif(2 * US, 8 * US);
        if msg >= T1 {
            break;
        }
        let lat = s.rng.logu(3 * US, 35 * US);
        s.block_until(msg, false, lat);
        let burst = s.rng.unif(50 * US, 500 * US);
        s.run(burst);
        k += 1;
    }
    s.exit()
}

pub fn sim_io_feeder(seed: u64, t_new: u64) -> Vec<Slice> {
    let mut s = prologue(seed, t_new, 0.2);
    let mut k = 1;
    loop {
        let r = s.rng.unif(4 * US, 8 * US);
        s.run(r);
        let next = T0 + k * 5 * MS;
        if next >= T1 {
            break;
        }
        let lat = s.rng.logu(3 * US, 60 * US);
        s.block_until(next, false, lat);
        k += 1;
    }
    s.exit()
}

/// pingpong thread: ~3 us of CPU, blocked ~4 us waiting for the peer, tiny wakeup delay.
pub fn sim_pingpong(seed: u64, t_new: u64) -> Vec<Slice> {
    let mut s = prologue(seed, t_new, 0.02);
    while s.now < T1 {
        let r = s.rng.unif(2500, 3500);
        s.run(r);
        if s.rng.prob(0.00012) {
            let w = s.rng.unif(20 * US, 200 * US);
            s.preempt(w);
        }
        let wake = s.now + s.rng.unif(3500, 4500);
        let lat = s.rng.unif(20, 80);
        s.block_until(wake, false, lat);
    }
    s.exit()
}

/// mixed: cpu-burn [0,1s), interactive [1s,2s), cpu-burn [2s,3s).
/// Returns the slices and the real phase change instants (t_ns, phase).
pub fn sim_mixed(seed: u64, t_new: u64) -> (Vec<Slice>, Vec<(u64, &'static str)>) {
    let mut s = prologue(seed, t_new, 0.25);
    let mut changes = vec![(s.now, "cpu-burn")];
    cpu_phase(&mut s, T0 + 1000 * MS);
    changes.push((s.now, "interactive"));
    let start = s.now;
    let next = interactive_phase(&mut s, start, T0 + 2000 * MS);
    // The thread notices the cpu phase at its next wakeup.
    let lat = s.rng.logu(3 * US, 40 * US);
    s.block_until(next.max(T0 + 2000 * MS), false, lat);
    changes.push((s.now, "cpu-burn"));
    cpu_phase(&mut s, T1);
    (s.exit(), changes)
}

/// Main thread of a synth-load process: setup, join (sleep) until the end, print, exit.
pub fn sim_main(seed: u64, t_new: u64) -> Vec<Slice> {
    let mut s = Sim::new(seed, t_new, 0.0);
    s.run(2 * MS);
    let lat = s.rng.unif(5 * US, 20 * US);
    s.block_until(T1 + 400 * US, false, lat);
    s.run(300 * US);
    s.exit()
}

// ---------------------------------------------------------------------------
// taskwin windows
// ---------------------------------------------------------------------------

pub struct Thread {
    pub pid: i64,
    pub tgid: i64,
    pub start_time: u64,
    pub comm: String,
    /// Name in the first window (a thread is renamed right after it starts).
    pub first_comm: Option<String>,
    pub slices: Vec<Slice>,
}

#[derive(Default, Clone)]
struct H {
    n: u64,
    sum: u64,
    max: u64,
    hist: [u64; 24],
}
impl H {
    fn add(&mut self, v: u64) {
        self.n += 1;
        self.sum += v;
        self.max = self.max.max(v);
        let us = v / 1000;
        let b = if us == 0 {
            0
        } else {
            ((64 - us.leading_zeros()) as usize).min(23)
        };
        self.hist[b] += 1;
    }
    fn hist_json(&self) -> String {
        let v: Vec<String> = self.hist.iter().map(|x| x.to_string()).collect();
        format!("[{}]", v.join(","))
    }
}

#[derive(Default, Clone)]
struct Acc {
    start: u64,
    cpu: u64,
    rq: u64,
    bs: u64,
    bd: u64,
    wakeups: u64,
    switch_in: u64,
    vol: u64,
    invol: u64,
    migr: u64,
    bursts: H,
    wake: H,
    rqh: H,
    last_cpu: i32,
}

enum Ev {
    Ready(Ready, u64),
    In(u64, u64, Ready, i32), // t_in, ready, kind, cpu
    Out(u64, u64, Out),       // t_out, t_in, out
}

impl Ev {
    fn t(&self) -> u64 {
        match self {
            Ev::Ready(_, t) => *t,
            Ev::In(t, ..) | Ev::Out(t, ..) => *t,
        }
    }
}

/// Window records of one thread: `(win_end_ns, json line)`.
pub fn windows(th: &Thread) -> Vec<(u64, String)> {
    let mut evs = Vec::new();
    for s in &th.slices {
        evs.push(Ev::Ready(s.kind, s.ready));
        evs.push(Ev::In(s.t_in, s.ready, s.kind, s.cpu));
        evs.push(Ev::Out(s.t_out, s.t_in, s.out));
    }
    let mut out = Vec::new();
    let mut acc = Acc {
        start: th.start_time,
        ..Default::default()
    };
    let mut prev_cpu: Option<i32> = None;
    let mut burst_acc = 0u64;
    let mut first = true;
    let emit = |acc: &Acc, end: u64, reason: &str, comm: &str, out: &mut Vec<(u64, String)>| {
        let mut l = String::new();
        write!(
            l,
            "{{\"type\":\"win\",\"reason\":\"{reason}\",\"pid\":{},\"tgid\":{},\"start_time_ns\":{},\"comm\":\"{comm}\",\"policy\":0,\
\"win_start_ns\":{},\"win_end_ns\":{end},\"cpu_ns\":{},\"rq_wait_ns\":{},\"blocked_s_ns\":{},\"blocked_d_ns\":{},\
\"wakeups\":{},\"switch_in\":{},\"preempt_vol\":{},\"preempt_invol\":{},\"migrations\":{},\
\"bursts\":{{\"n\":{},\"sum_ns\":{},\"max_ns\":{},\"hist\":{}}},\
\"wake_lat\":{{\"n\":{},\"sum_ns\":{},\"max_ns\":{},\"hist\":{}}},\
\"rq_wait\":{{\"n\":{},\"hist\":{}}},\"last_cpu\":{}}}",
            th.pid,
            th.tgid,
            th.start_time,
            acc.start,
            acc.cpu,
            acc.rq,
            acc.bs,
            acc.bd,
            acc.wakeups,
            acc.switch_in,
            acc.vol,
            acc.invol,
            acc.migr,
            acc.bursts.n,
            acc.bursts.sum,
            acc.bursts.max,
            acc.bursts.hist_json(),
            acc.wake.n,
            acc.wake.sum,
            acc.wake.max,
            acc.wake.hist_json(),
            acc.rqh.n,
            acc.rqh.hist_json(),
            acc.last_cpu
        )
        .unwrap();
        out.push((end, l));
    };
    for ev in &evs {
        let t = ev.t();
        // Like tw_get() in scheduler/bpf/taskwin.bpf.h: roll the window *before* applying
        // the event (the event lands in the new window). Exit does not roll (tw_on_exit).
        let is_exit = matches!(ev, Ev::Out(_, _, Out::Exit));
        if !is_exit && t >= acc.start + WINDOW {
            let comm = if first {
                th.first_comm.as_deref().unwrap_or(&th.comm)
            } else {
                &th.comm
            };
            emit(&acc, t, "window", comm, &mut out);
            first = false;
            acc = Acc {
                start: t,
                last_cpu: acc.last_cpu,
                ..Default::default()
            };
        }
        match *ev {
            Ev::Ready(kind, t) => match kind {
                Ready::New => acc.wakeups += 1,
                Ready::Wake { from, d } => {
                    acc.wakeups += 1;
                    if d {
                        acc.bd += t - from;
                    } else {
                        acc.bs += t - from;
                    }
                }
                Ready::Preempt => {}
            },
            Ev::In(t_in, ready, kind, cpu) => {
                acc.switch_in += 1;
                acc.rq += t_in - ready;
                acc.rqh.add(t_in - ready);
                if kind != Ready::Preempt {
                    acc.wake.add(t_in - ready);
                }
                if prev_cpu.is_some_and(|p| p != cpu) {
                    acc.migr += 1;
                }
                prev_cpu = Some(cpu);
                acc.last_cpu = cpu;
            }
            Ev::Out(t_out, t_in, o) => {
                acc.cpu += t_out - t_in;
                burst_acc += t_out - t_in;
                match o {
                    Out::Preempt => acc.invol += 1,
                    Out::Block => {
                        acc.vol += 1;
                        acc.bursts.add(burst_acc);
                        burst_acc = 0;
                    }
                    // sched_process_exit runs while the task is still on CPU: its CPU time
                    // is added but no switch-out (hence no burst) is seen before the
                    // final window is emitted.
                    Out::Exit => {}
                }
                if o == Out::Exit {
                    let comm = if first {
                        th.first_comm.as_deref().unwrap_or(&th.comm)
                    } else {
                        &th.comm
                    };
                    emit(&acc, t_out, "exit", comm, &mut out);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// procstat samples
// ---------------------------------------------------------------------------

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct Counters {
    pub cpu: u64,
    pub rq: u64,
    pub slices: u64,
    pub vol: u64,
    pub invol: u64,
    pub running: bool,
}

pub fn counters_at(slices: &[Slice], t: u64) -> Counters {
    let mut c = Counters::default();
    for s in slices {
        if s.t_in <= t {
            c.slices += 1;
            c.rq += s.t_in - s.ready;
            c.cpu += s.t_out.min(t) - s.t_in;
        }
        if s.ready <= t && t < s.t_out {
            c.running = true;
        }
        if s.t_out <= t {
            match s.out {
                Out::Preempt => c.invol += 1,
                _ => c.vol += 1,
            }
        }
    }
    c
}

/// procstat/v1 JSONL for the threads of one process, sampled every `interval` from `t_first`.
/// `rq_scale` lets a test inject a discrepancy for one tid: (tid, factor).
pub fn procstat(
    pid: i64,
    threads: &[&Thread],
    t_first: u64,
    interval: u64,
    rq_scale: Option<(i64, f64)>,
) -> String {
    let mut s = String::new();
    writeln!(
        s,
        "{{\"schema\":\"aegis.procstat/v1\",\"pid\":{pid},\"interval_ns\":{interval},\"clock\":\"CLOCK_MONOTONIC\",\"start_ns\":{},\"fields\":\"schedstat(cpu_ns rq_wait_ns timeslices) + status(state vol_cs invol_cs)\"}}",
        t_first - 300 * US
    )
    .unwrap();
    let mut prev: Vec<i64> = Vec::new();
    let mut t = t_first;
    let mut n = 0;
    loop {
        let alive: Vec<&&Thread> = threads
            .iter()
            .filter(|th| th.start_time <= t && th.slices.last().is_some_and(|l| l.t_out > t))
            .collect();
        if alive.is_empty() {
            break;
        }
        let mut tasks = Vec::new();
        for th in &alive {
            let c = counters_at(&th.slices, t);
            let rq = match rq_scale {
                Some((tid, f)) if tid == th.pid => (c.rq as f64 * f) as u64,
                _ => c.rq,
            };
            tasks.push(format!(
                "{{\"tid\":{},\"comm\":\"{}\",\"state\":\"{}\",\"cpu_ns\":{},\"rq_wait_ns\":{rq},\"timeslices\":{},\"vol_cs\":{},\"invol_cs\":{}}}",
                th.pid,
                th.comm,
                if c.running { 'R' } else { 'S' },
                c.cpu,
                c.slices,
                c.vol,
                c.invol
            ));
        }
        let seen: Vec<i64> = alive.iter().map(|th| th.pid).collect();
        let fmt = |v: Vec<i64>| {
            format!(
                "[{}]",
                v.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            )
        };
        let appeared = fmt(seen.iter().copied().filter(|x| !prev.contains(x)).collect());
        let gone = fmt(prev.iter().copied().filter(|x| !seen.contains(x)).collect());
        writeln!(
            s,
            "{{\"t_ns\":{t},\"tasks\":[{}],\"appeared\":{appeared},\"gone\":{gone}}}",
            tasks.join(",")
        )
        .unwrap();
        prev = seen;
        n += 1;
        t += interval;
    }
    writeln!(
        s,
        "{{\"event\":\"end\",\"t_ns\":{},\"reason\":\"pid_exited\",\"samples\":{n}}}",
        t + 50 * US
    )
    .unwrap();
    s
}

// ---------------------------------------------------------------------------
// The fixture set
// ---------------------------------------------------------------------------

/// A workload model: (seed, thread creation time) -> slices.
type Model = fn(u64, u64) -> Vec<Slice>;

pub struct Fixtures {
    pub taskwin: String,
    pub procstat: String,
    pub synth_mixed: String,
    /// Ground truth for assertions: tid of the interactive thread whose procstat
    /// run_delay was inflated by 25 %.
    pub inflated_tid: i64,
}

fn thread(pid: i64, tgid: i64, start: u64, comm: &str, slices: Vec<Slice>) -> Thread {
    Thread {
        pid,
        tgid,
        start_time: start,
        comm: comm.into(),
        first_comm: None,
        slices,
    }
}

pub fn generate() -> Fixtures {
    let base = T0 - 50 * MS;
    let mut ths: Vec<Thread> = Vec::new();
    // One process per kind, as synth-load runs one kind per process.
    let mut add_proc = |tgid: i64, workers: Vec<(&str, Model)>| {
        let t_main = base - 10 * MS;
        ths.push(thread(
            tgid,
            tgid,
            t_main,
            "synth-load",
            sim_main(tgid as u64, t_main),
        ));
        for (i, (comm, f)) in workers.into_iter().enumerate() {
            let pid = tgid + 1 + i as i64;
            let st = base + i as u64 * 20 * US;
            ths.push(thread(pid, tgid, st, comm, f(pid as u64, st)));
        }
    };
    add_proc(
        4100,
        vec![("synth-cpu-0", sim_cpu_burn), ("synth-cpu-1", sim_cpu_burn)],
    );
    add_proc(
        4200,
        vec![
            ("synth-int-0", sim_interactive),
            ("synth-int-1", sim_interactive),
        ],
    );
    add_proc(
        4300,
        vec![("synth-slp-0", sim_sleepy), ("synth-slp-1", sim_sleepy)],
    );
    add_proc(
        4400,
        vec![
            ("synth-io-0", sim_io_worker),
            ("synth-io-1", sim_io_worker),
            ("synth-io-feed", sim_io_feeder),
        ],
    );
    add_proc(
        4500,
        vec![("synth-pp-0", sim_pingpong), ("synth-pp-1", sim_pingpong)],
    );

    // mixed: tracked separately to keep the phase change instants.
    let t_main = base - 10 * MS;
    ths.push(thread(
        4600,
        4600,
        t_main,
        "synth-load",
        sim_main(4600, t_main),
    ));
    let mut synth_threads = Vec::new();
    for i in 0..2i64 {
        let pid = 4601 + i;
        let st = base + i as u64 * 20 * US;
        let (sl, changes) = sim_mixed(pid as u64, st);
        let cpu: u64 = sl.iter().map(|s| s.t_out - s.t_in).sum();
        let bursts = sl.iter().filter(|s| s.out != Out::Preempt).count();
        let end = sl.last().unwrap().t_out;
        let ch: Vec<String> = changes
            .iter()
            .map(|(t, p)| format!("{{\"t_ns\":{t},\"phase\":\"{p}\"}}"))
            .collect();
        synth_threads.push(format!(
            "{{\"index\":{i},\"role\":\"worker\",\"tid\":{pid},\"start_ns\":{st},\"end_ns\":{end},\"cpu_ns\":{cpu},\"work_units\":{},\"bursts\":{bursts},\"overruns\":0,\"roundtrips\":0,\"messages\":0,\"wake_latency\":null,\"phase_changes\":[{}]}}",
            cpu / 2200,
            ch.join(",")
        ));
        let mut th = thread(pid, 4600, st, &format!("synth-mix-{i}"), sl);
        if i == 0 {
            // First window still carries the parent's name: exercises tid-based labels.
            th.first_comm = Some("synth-load".into());
        }
        ths.push(th);
    }
    let plan = format!(
        "[{{\"phase\":\"cpu-burn\",\"start_ns\":{T0},\"end_ns\":{}}},{{\"phase\":\"interactive\",\"start_ns\":{},\"end_ns\":{}}},{{\"phase\":\"cpu-burn\",\"start_ns\":{},\"end_ns\":{T1}}}]",
        T0 + 1000 * MS,
        T0 + 1000 * MS,
        T0 + 2000 * MS,
        T0 + 2000 * MS
    );
    let synth_mixed = format!(
        "{{\"schema\":\"aegis.synth/v1\",\"kind\":\"mixed\",\"label\":\"mixed\",\"pid\":4600,\"seed\":7,\"policy\":\"SCHED_OTHER\",\"clock\":\"CLOCK_MONOTONIC\",\"timer_slack_ns\":1,\"default_timer_slack_ns\":50000,\"start_ns\":{T0},\"end_ns\":{T1},\"finished_ns\":{},\"params\":{{\"threads\":2,\"duration_ns\":{DURATION},\"period\":{{\"min_ns\":1000000,\"max_ns\":16000000}},\"work\":{{\"min_ns\":50000,\"max_ns\":500000}},\"cpu_phase_ns\":1000000000,\"interactive_phase_ns\":1000000000,\"first_phase\":\"cpu-burn\"}},\"phase_plan\":{plan},\"threads\":[{}],\"totals\":{{\"work_units\":0,\"work_units_per_s\":0.0,\"cpu_ns\":0,\"roundtrips\":0,\"messages\":0}}}}\n",
        T1 + 500 * US,
        synth_threads.join(",")
    );

    let mut lines: Vec<(u64, String)> = ths.iter().flat_map(windows).collect();
    lines.sort_by_key(|(t, _)| *t);
    let mut taskwin = format!(
        "{{\"schema\":\"aegis.taskwin/v1\",\"type\":\"header\",\"window_ns\":{WINDOW},\"hist\":{{\"unit\":\"us\",\"buckets\":24,\"bucket_rule\":\"0: <1us; i>=1: [2^(i-1), 2^i) us; 23: >= 2^22 us\"}},\"mode\":\"pids\",\"watch_tgids\":[4100,4200,4300,4400,4500,4600],\"kernel\":\"7.2.11-arch1-1\",\"scheduler\":\"stock-fair (EEVDF)\",\"started_ns\":{}}}\n",
        base - 20 * MS
    );
    for (_, l) in &lines {
        taskwin.push_str(l);
        taskwin.push('\n');
    }
    taskwin.push_str(&format!(
        "{{\"type\":\"end\",\"records\":{},\"lost\":0,\"ringbuf_bytes\":4194304,\"duration_ns\":{}}}\n",
        lines.len(),
        T1 + 10 * MS - (base - 20 * MS)
    ));

    let inflated_tid = 4202;
    let procs: Vec<&Thread> = ths.iter().filter(|t| t.tgid == 4200).collect();
    let procstat = procstat(
        4200,
        &procs,
        base - 5 * MS + 37 * US,
        WINDOW,
        Some((inflated_tid, 1.25)),
    );
    Fixtures {
        taskwin,
        procstat,
        synth_mixed,
        inflated_tid,
    }
}

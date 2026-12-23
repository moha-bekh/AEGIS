//! synth-load: labeled synthetic workloads with ground truth (Phase 02).
//!
//! Each kind has a known scheduling signature (see docs/phase-02-workloads.md):
//! cpu-burn (always runnable), interactive (periodic wakeups + short bursts),
//! sleepy (long sleeps + short bursts), io-pipe (blocks in S state on a pipe fed
//! at a fixed rate), mixed (alternating cpu-burn / interactive phases at known
//! instants), pingpong (thread pairs bouncing a message over two pipes) and rpc
//! (closed-loop clients, servers and an optional backend tier over Unix sockets,
//! see `aegis_workloads::rpc`).
//!
//! All threads start at a common CLOCK_MONOTONIC instant and stop at
//! start + duration. Work bursts are measured in thread CPU time, so a burst is
//! the same amount of work whether or not the thread is preempted.
//!
//! Output: one JSON object (schema "aegis.synth/v1") on stdout with the
//! parameters, seed, per-thread tid, work counters and, for `mixed`, the phase
//! plan and the actual phase-change timestamps. Human summary on stderr.
//! It runs under whatever scheduling policy it inherits.

use aegis_workloads::synth::{
    Kind, Params, Phase, PhasePlan, Rng, USAGE, parse_args, work_cpu_ns, work_unit,
};
use aegis_workloads::{
    current_policy, gettid, json_str, mono_ns, policy_name, set_timer_slack_ns, sleep_until_ns,
    summarize, thread_cpu_ns,
};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::thread::JoinHandle;

/// Time between process start and the common start instant, to let every thread spawn.
const START_MARGIN_NS: u64 = 50_000_000;

#[derive(Debug, Default)]
struct ThreadReport {
    index: usize,
    role: &'static str,
    tid: i32,
    start_ns: u64,
    end_ns: u64,
    cpu_ns: u64,
    /// Fixed-cost work units completed (throughput measure).
    work_units: u64,
    /// Work bursts executed (one per wakeup / message).
    bursts: u64,
    /// interactive/mixed with --long-pm: how many of them were long bursts.
    long_bursts: u64,
    /// --touch-kb: total thread-CPU ns spent walking the buffer, and number of walks.
    touch_ns: u64,
    touches: u64,
    /// interactive: CPU after a wakeup vs before the sleep: same CPU / same core (SMT
    /// sibling) / same LLC / other LLC (Phase 07 placement metric).
    place: [u64; 4],
    /// Deadlines already past when the thread was ready to sleep again.
    overruns: u64,
    /// pingpong: completed round trips (ping side) or replies (pong side).
    roundtrips: u64,
    /// Messages received (io-pipe worker) or sent (io-pipe feeder).
    messages: u64,
    /// Wakeup lateness vs. target (timer kinds) or message delivery delay (io-pipe), ns.
    wake_lat: Vec<u64>,
    /// mixed: (CLOCK_MONOTONIC ns when the thread entered the phase, phase).
    phase_changes: Vec<(u64, Phase)>,
}

impl ThreadReport {
    fn begin(index: usize, role: &'static str) -> Self {
        ThreadReport {
            index,
            role,
            tid: gettid(),
            ..Default::default()
        }
    }

    fn finish(mut self) -> Self {
        self.end_ns = mono_ns();
        self.cpu_ns = thread_cpu_ns();
        self
    }

    fn into_json(mut self) -> String {
        let lat = summarize(&mut self.wake_lat).map_or("null".to_string(), |s| s.to_json());
        let phases: Vec<String> = self
            .phase_changes
            .iter()
            .map(|(t, p)| format!("{{\"t_ns\":{t},\"phase\":\"{}\"}}", p.name()))
            .collect();
        format!(
            "{{\"index\":{},\"role\":\"{}\",\"tid\":{},\"start_ns\":{},\"end_ns\":{},\"cpu_ns\":{},\"work_units\":{},\"bursts\":{},\"long_bursts\":{},\"touch_ns\":{},\"touches\":{},\"placement\":{{\"same_cpu\":{},\"same_core\":{},\"same_llc\":{},\"other_llc\":{}}},\"overruns\":{},\"roundtrips\":{},\"messages\":{},\"wake_latency\":{},\"phase_changes\":[{}]}}",
            self.index,
            self.role,
            self.tid,
            self.start_ns,
            self.end_ns,
            self.cpu_ns,
            self.work_units,
            self.bursts,
            self.long_bursts,
            self.touch_ns,
            self.touches,
            self.place[0],
            self.place[1],
            self.place[2],
            self.place[3],
            self.overruns,
            self.roundtrips,
            self.messages,
            lat,
            phases.join(",")
        )
    }
}

fn die(msg: &str) -> ! {
    eprintln!("synth-load: {msg}");
    std::process::exit(1);
}

fn pipe() -> (File, File) {
    let mut fds = [0; 2];
    // SAFETY: fds is a valid 2-element array.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        die(&format!("pipe2: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: pipe2 returned two fresh descriptors that we now own.
    unsafe {
        (
            File::from(OwnedFd::from_raw_fd(fds[0])),
            File::from(OwnedFd::from_raw_fd(fds[1])),
        )
    }
}

fn spawn<F>(name: String, f: F) -> JoinHandle<ThreadReport>
where
    F: FnOnce() -> ThreadReport + Send + 'static,
{
    std::thread::Builder::new()
        .name(name)
        .spawn(f)
        .unwrap_or_else(|e| die(&format!("spawn: {e}")))
}

// ---------------------------------------------------------------------------
// Per-kind thread bodies
// ---------------------------------------------------------------------------

/// Burn CPU until `until_ns` (wall clock). Checks the vDSO clock once per unit.
fn burn_until(until_ns: u64, st: &mut u64, r: &mut ThreadReport) {
    while mono_ns() < until_ns {
        work_unit(st);
        r.work_units += 1;
    }
}

/// Periodic wakeups at random intervals with a random CPU burst after each,
/// until `until_ns`. `deadline` carries the schedule across calls (mixed).
/// (SMT sibling, LLC id) per CPU from sysfs; empty entries if unreadable.
fn topology() -> Vec<(i32, i32)> {
    let mut v = Vec::new();
    for cpu in 0.. {
        let base = format!("/sys/devices/system/cpu/cpu{cpu}");
        if !std::path::Path::new(&base).exists() {
            break;
        }
        let sib = std::fs::read_to_string(format!("{base}/topology/thread_siblings_list"))
            .unwrap_or_default()
            .trim()
            .split([',', '-'])
            .filter_map(|x| x.parse::<i32>().ok())
            .find(|&c| c != cpu)
            .unwrap_or(-1);
        let llc = std::fs::read_to_string(format!("{base}/cache/index3/id"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(-1);
        v.push((sib, llc));
    }
    v
}

fn current_cpu() -> i32 {
    // SAFETY: sched_getcpu has no preconditions.
    unsafe { libc::sched_getcpu() }
}

/// 0 same CPU, 1 same core (SMT sibling), 2 same LLC, 3 other LLC (or unknown).
fn placement(topo: &[(i32, i32)], a: i32, b: i32) -> usize {
    if a == b {
        return 0;
    }
    let (Some(&(sib, la)), Some(&(_, lb))) = (topo.get(a as usize), topo.get(b as usize)) else {
        return 3;
    };
    if sib == b {
        1
    } else if la >= 0 && la == lb {
        2
    } else {
        3
    }
}

fn interactive_until(p: &Params, until_ns: u64, rng: &mut Rng, st: &mut u64, r: &mut ThreadReport) {
    let mut buf = vec![0u64; (p.touch_kb as usize) * 1024 / 8];
    for v in buf.iter_mut().step_by(512) {
        *v = 1; // pre-fault the pages so the first walk does not pay the faults
    }
    let topo = topology();
    let mut deadline = mono_ns() + p.period.sample_ns(rng);
    while deadline < until_ns {
        let before = current_cpu();
        sleep_until_ns(deadline);
        let after = current_cpu();
        r.place[placement(&topo, before, after)] += 1;
        let now = mono_ns();
        r.wake_lat.push(now.saturating_sub(deadline));
        // optional heavy tail: with probability long_pm/1000 the burst is long_work instead
        let w = if p.long_pm > 0 && rng.range_inclusive(0, 999) < p.long_pm {
            r.long_bursts += 1;
            p.long_work.as_nanos() as u64
        } else {
            p.work.sample_ns(rng)
        };
        r.work_units += work_cpu_ns(w, st);
        if !buf.is_empty() {
            // one write per 64-byte cache line, timed in thread CPU time (not disturbed by a
            // preemption during the walk); sequential, so prefetchers soften the cold cost
            let t0 = thread_cpu_ns();
            for v in buf.iter_mut().step_by(8) {
                *v = v.wrapping_add(1);
            }
            std::hint::black_box(&buf);
            r.touch_ns += thread_cpu_ns() - t0;
            r.touches += 1;
        }
        r.bursts += 1;
        deadline += p.period.sample_ns(rng);
        let now = mono_ns();
        if deadline <= now {
            // Overran the next wakeup: restart the schedule from now instead of bursting.
            r.overruns += 1;
            deadline = now + p.period.sample_ns(rng);
        }
    }
    // Idle (blocked) until the boundary so the phase ends on time.
    if mono_ns() < until_ns {
        sleep_until_ns(until_ns);
    }
}

fn run_cpu_burn(i: usize, end: u64) -> ThreadReport {
    let mut r = ThreadReport::begin(i, "worker");
    let mut st = i as u64 + 1;
    r.start_ns = mono_ns();
    burn_until(end, &mut st, &mut r);
    r.finish()
}

fn run_interactive(i: usize, p: &Params, end: u64) -> ThreadReport {
    let mut r = ThreadReport::begin(i, "worker");
    let mut rng = Rng::for_thread(p.seed, i);
    let mut st = i as u64 + 1;
    r.start_ns = mono_ns();
    interactive_until(p, end, &mut rng, &mut st, &mut r);
    r.finish()
}

fn run_sleepy(i: usize, p: &Params, end: u64) -> ThreadReport {
    let mut r = ThreadReport::begin(i, "worker");
    let mut rng = Rng::for_thread(p.seed, i);
    let mut st = i as u64 + 1;
    r.start_ns = mono_ns();
    loop {
        let deadline = mono_ns() + p.sleep.sample_ns(&mut rng);
        if deadline >= end {
            sleep_until_ns(end);
            break;
        }
        sleep_until_ns(deadline);
        r.wake_lat.push(mono_ns().saturating_sub(deadline));
        r.work_units += work_cpu_ns(p.work.sample_ns(&mut rng), &mut st);
        r.bursts += 1;
    }
    r.finish()
}

/// Create (or reuse) the io-disk data file: at least `file_size` bytes of incompressible
/// pseudo-random data, so O_DIRECT reads hit the device (btrfs stores incompressible data
/// uncompressed; holes or zeros would be served without I/O).
fn prepare_disk_file(p: &Params) -> Result<String, String> {
    let path = match &p.file {
        Some(f) => f.clone(),
        None => {
            let home =
                std::env::var("HOME").map_err(|_| "HOME not set: pass --file".to_string())?;
            let dir = format!("{home}/.cache/aegis");
            std::fs::create_dir_all(&dir).map_err(|e| format!("{dir}: {e}"))?;
            format!("{dir}/io-disk.dat")
        }
    };
    let have = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if have < p.file_size {
        eprintln!("[io-disk] filling {path} with {} MiB", p.file_size >> 20);
        let mut f = File::create(&path).map_err(|e| format!("{path}: {e}"))?;
        let mut rng = Rng::for_thread(0x5eed_d15c, 0);
        let mut buf = vec![0u8; 1 << 20];
        for _ in 0..p.file_size.div_ceil(1 << 20) {
            for c in buf.as_chunks_mut::<8>().0 {
                *c = rng.next_u64().to_ne_bytes();
            }
            f.write_all(&buf).map_err(|e| format!("{path}: {e}"))?;
        }
        f.sync_all().map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(path)
}

/// Random aligned 4 KiB O_DIRECT reads until `end`; each read blocks the thread in D state.
/// wake_lat records the I/O latency (pread duration).
fn run_io_disk(i: usize, p: &Params, path: &str, end: u64) -> ThreadReport {
    use std::os::unix::fs::{FileExt, OpenOptionsExt};
    const BLOCK: usize = 4096;
    let mut r = ThreadReport::begin(i, "worker");
    let mut rng = Rng::for_thread(p.seed, i);
    let mut st = i as u64 + 1;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECT)
        .open(path)
        .unwrap_or_else(|e| die(&format!("{path}: open O_DIRECT: {e}")));
    let blocks = (std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) / BLOCK as u64).max(1);
    let layout = std::alloc::Layout::from_size_align(BLOCK, BLOCK).unwrap();
    // SAFETY: non-zero size layout; freed below with the same layout.
    let ptr = unsafe { std::alloc::alloc(layout) };
    if ptr.is_null() {
        die("aligned buffer allocation failed");
    }
    // SAFETY: ptr is valid for BLOCK bytes until dealloc.
    let buf = unsafe { std::slice::from_raw_parts_mut(ptr, BLOCK) };
    r.start_ns = mono_ns();
    while mono_ns() < end {
        let off = rng.range_inclusive(0, blocks - 1) * BLOCK as u64;
        let t0 = mono_ns();
        match f.read_at(buf, off) {
            Ok(n) if n == BLOCK => {}
            Ok(n) => die(&format!("short O_DIRECT read: {n} bytes")),
            Err(e) => die(&format!("O_DIRECT read: {e}")),
        }
        r.wake_lat.push(mono_ns() - t0);
        r.messages += 1;
        r.work_units += work_cpu_ns(p.work.sample_ns(&mut rng), &mut st);
        r.bursts += 1;
    }
    // SAFETY: same pointer and layout as the allocation.
    unsafe { std::alloc::dealloc(ptr, layout) };
    r.finish()
}

fn run_mixed(i: usize, p: &Params, start: u64, end: u64) -> ThreadReport {
    let mut r = ThreadReport::begin(i, "worker");
    let mut rng = Rng::for_thread(p.seed, i);
    let mut st = i as u64 + 1;
    let plan = PhasePlan::from_params(p);
    r.start_ns = mono_ns();
    loop {
        let now = mono_ns();
        if now >= end {
            break;
        }
        let (_, phase, phase_end) = plan.phase_at(now - start);
        let phase_end = (start + phase_end).min(end);
        r.phase_changes.push((now, phase));
        match phase {
            Phase::Cpu => burn_until(phase_end, &mut st, &mut r),
            Phase::Interactive => interactive_until(p, phase_end, &mut rng, &mut st, &mut r),
        }
    }
    r.finish()
}

/// io-pipe worker: block on read() until the feeder sends an 8-byte timestamp,
/// then run one burst per message. Exits when the feeder closes the pipe.
fn run_io_worker(i: usize, p: &Params, mut rx: File) -> ThreadReport {
    let mut r = ThreadReport::begin(i, "worker");
    let mut rng = Rng::for_thread(p.seed, i);
    let mut st = i as u64 + 1;
    let mut buf = [0u8; 512];
    let mut pending = Vec::with_capacity(16);
    r.start_ns = mono_ns();
    loop {
        let n = match rx.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => die(&format!("io-pipe read: {e}")),
        };
        let now = mono_ns();
        pending.extend_from_slice(&buf[..n]);
        let whole = pending.len() / 8 * 8;
        for msg in pending[..whole].as_chunks::<8>().0 {
            let sent = u64::from_le_bytes(*msg);
            r.wake_lat.push(now.saturating_sub(sent));
            r.messages += 1;
            r.work_units += work_cpu_ns(p.work.sample_ns(&mut rng), &mut st);
            r.bursts += 1;
        }
        pending.drain(..whole);
    }
    r.finish()
}

/// io-pipe feeder: every 1/rate s, write the send timestamp to every worker pipe.
/// Writes are 8 bytes (< PIPE_BUF) hence atomic.
fn run_io_feeder(index: usize, rate_hz: u64, mut txs: Vec<File>, end: u64) -> ThreadReport {
    let mut r = ThreadReport::begin(index, "feeder");
    let period = 1_000_000_000 / rate_hz;
    r.start_ns = mono_ns();
    let mut deadline = r.start_ns + period;
    while deadline < end {
        sleep_until_ns(deadline);
        for tx in &mut txs {
            let msg = mono_ns().to_le_bytes();
            if let Err(e) = tx.write_all(&msg) {
                die(&format!("io-pipe write: {e}"));
            }
            r.messages += 1;
        }
        deadline += period;
        let now = mono_ns();
        while deadline <= now {
            r.overruns += 1;
            deadline += period;
        }
    }
    drop(txs); // EOF wakes every worker
    r.finish()
}

/// pingpong "ping" side: send a byte, wait for the reply; closes its write end at
/// the end so the "pong" side sees EOF.
fn run_ping(i: usize, p: &Params, tx: File, mut rx: File, end: u64) -> ThreadReport {
    let mut r = ThreadReport::begin(i, "ping");
    let mut rng = Rng::for_thread(p.seed, i);
    let mut st = i as u64 + 1;
    let mut tx = tx;
    let mut b = [0u8; 1];
    r.start_ns = mono_ns();
    while mono_ns() < end {
        tx.write_all(&b)
            .unwrap_or_else(|e| die(&format!("ping write: {e}")));
        rx.read_exact(&mut b)
            .unwrap_or_else(|e| die(&format!("ping read: {e}")));
        r.roundtrips += 1;
        r.work_units += work_cpu_ns(p.work.sample_ns(&mut rng), &mut st);
        r.bursts += 1;
    }
    drop(tx);
    r.finish()
}

fn run_pong(i: usize, p: &Params, mut tx: File, mut rx: File) -> ThreadReport {
    let mut r = ThreadReport::begin(i, "pong");
    let mut rng = Rng::for_thread(p.seed, i);
    let mut st = i as u64 + 1;
    let mut b = [0u8; 1];
    r.start_ns = mono_ns();
    loop {
        match rx.read(&mut b) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => die(&format!("pong read: {e}")),
        }
        r.work_units += work_cpu_ns(p.work.sample_ns(&mut rng), &mut st);
        r.bursts += 1;
        if tx.write_all(&b).is_err() {
            break; // ping side already gone
        }
        r.roundtrips += 1;
    }
    r.finish()
}

// ---------------------------------------------------------------------------

/// `synth-load rpc ...`: separate parameter set and report (see `aegis_workloads::rpc`).
fn main_rpc(argv: &[String]) -> ! {
    use aegis_workloads::rpc::{RPC_USAGE, parse_rpc_args, run};
    let p = match parse_rpc_args(argv) {
        Ok(Some(p)) => p,
        Ok(None) => {
            eprintln!("{RPC_USAGE}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("synth-load rpc: {e}\n{RPC_USAGE}");
            std::process::exit(2);
        }
    };
    set_timer_slack_ns(1);
    let pid = std::process::id();
    eprintln!(
        "[{}] synth-load pid={pid} kind=rpc clients={} servers={} backends={} req={:?} think={:?} duration={:?}",
        p.label, p.clients, p.servers, p.backends, p.req, p.think, p.duration
    );
    let r = run(&p, mono_ns() + START_MARGIN_NS);
    eprintln!(
        "[{}] done: requests={} ({:.0}/s) mismatches={}",
        p.label,
        r.requests(),
        r.requests() as f64 / p.duration.as_secs_f64(),
        r.mismatches()
    );
    println!("{}", r.to_json(&p, pid, policy_name(current_policy())));
    std::process::exit(if r.mismatches() == 0 { 0 } else { 1 });
}

/// `synth-load svc ...`: multi-stage service chain with ground truth (SERVER-02, see
/// `aegis_workloads::svc`).
fn main_svc(argv: &[String]) -> ! {
    use aegis_workloads::svc::{SVC_USAGE, parse_svc_args, run};
    let p = match parse_svc_args(argv) {
        Ok(Some(p)) => p,
        Ok(None) => {
            eprintln!("{SVC_USAGE}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("synth-load svc: {e}\n{SVC_USAGE}");
            std::process::exit(2);
        }
    };
    set_timer_slack_ns(1);
    let pid = std::process::id();
    let spec: Vec<String> = p
        .stages
        .iter()
        .map(|s| {
            format!(
                "{}:{}:{:?}{}",
                s.name,
                s.threads,
                s.work,
                if s.lock { ":lock" } else { "" }
            )
        })
        .collect();
    eprintln!(
        "[{}] synth-load pid={pid} kind=svc stages={} clients={} rate={} transport={} duration={:?}",
        p.label,
        spec.join(","),
        p.clients,
        p.rate,
        p.transport.name(),
        p.duration
    );
    let r = run(&p, mono_ns() + START_MARGIN_NS);
    eprintln!(
        "[{}] done: requests={} ({:.0}/s) dropped={} mismatches={}",
        p.label,
        r.requests(),
        r.requests() as f64 / p.duration.as_secs_f64(),
        r.dropped(),
        r.mismatches()
    );
    if let Some(path) = &p.trace
        && let Err(e) = std::fs::write(path, r.trace_lines(&p))
    {
        eprintln!("synth-load svc: trace {path}: {e}");
        std::process::exit(1);
    }
    println!("{}", r.to_json(&p, pid, policy_name(current_policy())));
    std::process::exit(if r.mismatches() == 0 { 0 } else { 1 });
}

/// `synth-load media ...`: periodic audio/render loops (see `aegis_workloads::media`).
fn main_media(argv: &[String]) -> ! {
    use aegis_workloads::media::{MEDIA_USAGE, parse_media_args, run};
    let p = match parse_media_args(argv) {
        Ok(Some(p)) => p,
        Ok(None) => {
            eprintln!("{MEDIA_USAGE}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("synth-load media: {e}\n{MEDIA_USAGE}");
            std::process::exit(2);
        }
    };
    set_timer_slack_ns(1);
    let pid = std::process::id();
    eprintln!(
        "[{}] synth-load pid={pid} kind=media audio={} ({:?}/{:?}) render={} ({:?}/{:?}) duration={:?}",
        p.label,
        p.audio,
        p.audio_work,
        p.audio_period,
        p.render,
        p.render_work,
        p.render_period,
        p.duration
    );
    let mut r = run(&p, mono_ns() + START_MARGIN_NS);
    eprintln!("[{}] done: misses={}", p.label, r.misses());
    println!("{}", r.to_json(&p, pid, policy_name(current_policy())));
    std::process::exit(0);
}

fn main_game(argv: &[String]) -> ! {
    use aegis_workloads::game::{GAME_USAGE, parse_game_args, run};
    let p = match parse_game_args(argv) {
        Ok(Some(p)) => p,
        Ok(None) => {
            eprintln!("{GAME_USAGE}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("synth-load game: {e}\n{GAME_USAGE}");
            std::process::exit(2);
        }
    };
    set_timer_slack_ns(1);
    let pid = std::process::id();
    eprintln!(
        "[{}] synth-load pid={pid} kind=game fps={} workers={} jobs={}x{:?} main={:?} render={:?} audio={} duration={:?}",
        p.label, p.fps, p.workers, p.jobs, p.job, p.main, p.render, p.audio, p.duration
    );
    let mut r = run(&p, mono_ns() + START_MARGIN_NS);
    eprintln!(
        "[{}] done: frames={} stutters={} audio_misses={}",
        p.label,
        r.frames,
        r.stutters(&p),
        r.audio_misses
    );
    println!("{}", r.to_json(&p, pid, policy_name(current_policy())));
    std::process::exit(0);
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.first().is_some_and(|a| a == "rpc") {
        main_rpc(&argv[1..]);
    }
    if argv.first().is_some_and(|a| a == "svc") {
        main_svc(&argv[1..]);
    }
    if argv.first().is_some_and(|a| a == "media") {
        main_media(&argv[1..]);
    }
    if argv.first().is_some_and(|a| a == "game") {
        main_game(&argv[1..]);
    }
    let p = match parse_args(&argv) {
        Ok(Some(p)) => p,
        Ok(None) => {
            eprintln!("{USAGE}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("synth-load: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    // Before spawning: timer slack is inherited at clone(). 1 ns so that wakeup
    // lateness reflects scheduling rather than timer coalescing.
    let default_slack_ns = set_timer_slack_ns(1);
    let policy = current_policy();
    let pid = std::process::id();
    let start = mono_ns() + START_MARGIN_NS;
    let end = start + p.duration.as_nanos() as u64;
    eprintln!(
        "[{}] synth-load pid={pid} kind={} threads={} duration={:?} seed={}",
        p.label,
        p.kind.name(),
        p.threads,
        p.duration,
        p.seed
    );

    // Each thread waits for the common start instant before working.
    let mut handles: Vec<JoinHandle<ThreadReport>> = Vec::new();
    let short = |k: Kind| match k {
        Kind::CpuBurn => "cpu",
        Kind::Interactive => "int",
        Kind::Sleepy => "slp",
        Kind::IoPipe => "io",
        Kind::IoDisk => "dsk",
        Kind::Mixed => "mix",
        Kind::PingPong => "pp",
    };
    match p.kind {
        Kind::CpuBurn | Kind::Interactive | Kind::Sleepy | Kind::Mixed => {
            for i in 0..p.threads {
                let pc = p.clone();
                handles.push(spawn(format!("synth-{}-{i}", short(p.kind)), move || {
                    sleep_until_ns(start);
                    match pc.kind {
                        Kind::CpuBurn => run_cpu_burn(i, end),
                        Kind::Interactive => run_interactive(i, &pc, end),
                        Kind::Sleepy => run_sleepy(i, &pc, end),
                        _ => run_mixed(i, &pc, start, end),
                    }
                }));
            }
        }
        Kind::IoPipe => {
            let mut txs = Vec::new();
            for i in 0..p.threads {
                let (rx, tx) = pipe();
                txs.push(tx);
                let pc = p.clone();
                handles.push(spawn(format!("synth-io-{i}"), move || {
                    run_io_worker(i, &pc, rx)
                }));
            }
            let (idx, rate) = (p.threads, p.rate_hz);
            handles.push(spawn("synth-io-feed".into(), move || {
                sleep_until_ns(start);
                run_io_feeder(idx, rate, txs, end)
            }));
        }
        Kind::IoDisk => {
            let path = prepare_disk_file(&p).unwrap_or_else(|e| die(&e));
            for i in 0..p.threads {
                let pc = p.clone();
                let path = path.clone();
                handles.push(spawn(format!("synth-dsk-{i}"), move || {
                    sleep_until_ns(start);
                    run_io_disk(i, &pc, &path, end)
                }));
            }
        }
        Kind::PingPong => {
            for pair in 0..p.threads / 2 {
                let (a_rx, b_tx) = pipe(); // pong -> ping
                let (b_rx, a_tx) = pipe(); // ping -> pong
                let (ia, ib) = (2 * pair, 2 * pair + 1);
                let pa = p.clone();
                let pb = p.clone();
                handles.push(spawn(format!("synth-pp-{ia}"), move || {
                    sleep_until_ns(start);
                    run_ping(ia, &pa, a_tx, a_rx, end)
                }));
                handles.push(spawn(format!("synth-pp-{ib}"), move || {
                    run_pong(ib, &pb, b_tx, b_rx)
                }));
            }
        }
    }

    let reports: Vec<ThreadReport> = handles
        .into_iter()
        .map(|h| h.join().unwrap_or_else(|_| die("worker thread panicked")))
        .collect();
    let finished = mono_ns();

    let total_units: u64 = reports.iter().map(|r| r.work_units).sum();
    let total_cpu: u64 = reports.iter().map(|r| r.cpu_ns).sum();
    let total_rt: u64 = reports
        .iter()
        .filter(|r| r.role == "ping")
        .map(|r| r.roundtrips)
        .sum();
    let total_msgs: u64 = reports
        .iter()
        .filter(|r| r.role == "worker")
        .map(|r| r.messages)
        .sum();
    let secs = p.duration.as_secs_f64();

    let phase_plan = if p.kind == Kind::Mixed {
        let plan = PhasePlan::from_params(&p);
        let v: Vec<String> = plan
            .schedule(end - start)
            .into_iter()
            .map(|(s, e, ph)| {
                format!(
                    "{{\"phase\":\"{}\",\"start_ns\":{},\"end_ns\":{}}}",
                    ph.name(),
                    start + s,
                    start + e
                )
            })
            .collect();
        format!("[{}]", v.join(","))
    } else {
        "null".into()
    };

    eprintln!(
        "[{}] done: work_units={total_units} ({:.0}/s) cpu={:.3}s roundtrips={total_rt} messages={total_msgs}",
        p.label,
        total_units as f64 / secs,
        total_cpu as f64 / 1e9
    );
    let threads: Vec<String> = reports.into_iter().map(ThreadReport::into_json).collect();
    println!(
        "{{\"schema\":\"aegis.synth/v1\",\"kind\":\"{}\",\"label\":{},\"pid\":{pid},\"seed\":{},\"policy\":\"{}\",\"clock\":\"CLOCK_MONOTONIC\",\"timer_slack_ns\":1,\"default_timer_slack_ns\":{default_slack_ns},\"start_ns\":{start},\"end_ns\":{end},\"finished_ns\":{finished},\"params\":{},\"phase_plan\":{phase_plan},\"threads\":[{}],\"totals\":{{\"work_units\":{total_units},\"work_units_per_s\":{:.1},\"cpu_ns\":{total_cpu},\"roundtrips\":{total_rt},\"messages\":{total_msgs}}}}}",
        p.kind.name(),
        json_str(&p.label),
        p.seed,
        policy_name(policy),
        p.to_json(),
        threads.join(","),
        total_units as f64 / secs
    );
}

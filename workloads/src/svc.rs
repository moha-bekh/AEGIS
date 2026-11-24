//! `synth-load svc`: a multi-stage service chain with per-request ground truth (SERVER-02).
//!
//! Topology (all threads of one process; one tenant = one process, so a tenant can be put in
//! its own cgroup by the campaign script):
//!
//! ```text
//!   client i --> stage0 thread (i % n0) --> stage1 thread (k % n1) --> ... --> last stage
//!   client i <--          reply          <--        reply          <-- ...
//! ```
//!
//! Each stage thread multiplexes its upstream connections with `poll(2)`, burns its CPU time
//! per request (holding a per-stage mutex when the stage is declared `lock`, to model a
//! database or any lock-holding service), then forwards the request synchronously to its
//! downstream thread and waits for the reply before answering. A stage thread blocked on its
//! downstream is a real execution dependency: this is the chain the SERVER-04 hypothesis is
//! about.
//!
//! Load: closed loop (`--clients C`, optional think time), or open loop (`--rate R`: Poisson
//! arrivals at R requests/s in total, spread over the C client connections). In open loop the
//! latency runs from the *scheduled* arrival, so a request delayed by a busy connection counts
//! its wait (no coordinated omission); a request whose arrival is older than `--timeout-ms`
//! when its connection frees up is dropped and counted as an error.
//!
//! Ground truth: every message carries, per stage, the thread's tid and the CLOCK_MONOTONIC
//! instants of receipt, of the end of its work, of the downstream reply and its lock wait.
//! The report splits each request into hops (wakeup + transport + run-queue wait) and work,
//! per stage. `--trace FILE` writes raw records (one in `--trace-every`) as JSON lines.
//!
//! Lock-holder inversion (`--bg-lock`, literature: UFS, arXiv 2605.02377): background threads
//! in the same process loop "burn CPU outside the lock, then take the mutex of the last `lock`
//! stage and burn HOLD inside it", optionally at nice 19 or SCHED_IDLE. A background holder
//! preempted inside its critical section makes the latency stage wait behind it; the report
//! gives the holders' wall time per hold (`bg.hold_wall`): far above HOLD = preempted while
//! holding.

use crate::synth::{Rng, work_cpu_ns};
use crate::{
    gettid, json_str, mono_ns, parse_duration_arg, sleep_until_ns, summarize, thread_cpu_ns,
};
use std::cell::UnsafeCell;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const MAX_STAGES: usize = 8;
pub const MAX_THREADS: usize = 256;
pub const MAX_CLIENTS: usize = 1024;
pub const MAX_DURATION: Duration = Duration::from_secs(600);
/// Header words: client index, sequence, scheduled arrival (ns), send instant (ns).
const HDR: usize = 4;
/// Words per stage: tid, receipt, work done (= forward), downstream reply, lock wait (ns).
const PER: usize = 5;
pub const WORDS: usize = HDR + PER * MAX_STAGES;
pub const SVC_MSG_LEN: usize = WORDS * 8;
/// Stage breakdown is recorded for one request in this many (end-to-end latency: all).
pub const STAGE_SAMPLE: u64 = 8;

#[derive(Debug, Clone, PartialEq)]
pub struct Stage {
    pub name: String,
    pub threads: usize,
    pub work: Duration,
    pub lock: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BgPolicy {
    Same,
    Nice,
    Idle,
}

/// The mutex of a `lock` stage (`--lock-impl`). `Std` is Rust's std mutex (a bare futex word,
/// no owner). `Pthread` is a glibc `pthread_mutex_t` (PTHREAD_MUTEX_NORMAL): glibc stores the
/// holder's tid in `__owner` (offset 8 on x86-64 glibc), which a scheduler can read when a waiter
/// blocks in futex(FUTEX_WAIT) on the lock word (Aegis `--futex-boost`, SERVER-02 L1).
pub enum SvcLock {
    Std(Mutex<()>),
    Pthread(Box<UnsafeCell<libc::pthread_mutex_t>>),
}

// SAFETY: a pthread mutex is made to be shared between threads; it is never moved (boxed).
unsafe impl Sync for SvcLock {}
unsafe impl Send for SvcLock {}

impl SvcLock {
    pub fn new(imp: LockImpl) -> Self {
        match imp {
            LockImpl::Std => SvcLock::Std(Mutex::new(())),
            LockImpl::Pthread => {
                SvcLock::Pthread(Box::new(UnsafeCell::new(libc::PTHREAD_MUTEX_INITIALIZER)))
            }
        }
    }
    /// Run `f` with the lock held.
    pub fn with<R>(&self, f: impl FnOnce() -> R) -> R {
        match self {
            SvcLock::Std(m) => {
                let _g = m.lock().unwrap_or_else(|e| e.into_inner());
                f()
            }
            SvcLock::Pthread(m) => {
                // SAFETY: the mutex is initialised, boxed (stable address) and outlives the call.
                unsafe {
                    if libc::pthread_mutex_lock(m.get()) != 0 {
                        die("pthread_mutex_lock failed");
                    }
                    let r = f();
                    libc::pthread_mutex_unlock(m.get());
                    r
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockImpl {
    Std,
    Pthread,
}

/// `--bg-lock N:CPU_US:HOLD_US[:nice|idle]`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BgLock {
    pub threads: usize,
    pub cpu: Duration,
    pub hold: Duration,
    pub policy: BgPolicy,
}

pub fn parse_bg_lock(spec: &str) -> Result<BgLock, String> {
    let f: Vec<&str> = spec.split(':').collect();
    if f.len() != 3 && f.len() != 4 {
        return Err(format!(
            "bad --bg-lock {spec:?} (N:CPU_US:HOLD_US[:nice|idle])"
        ));
    }
    let num = |x: &str| {
        x.parse::<u64>()
            .map_err(|_| format!("bad number {x:?} in --bg-lock"))
    };
    let (threads, cpu, hold) = (num(f[0])? as usize, num(f[1])?, num(f[2])?);
    let policy = match f.get(3) {
        None => BgPolicy::Same,
        Some(&"nice") => BgPolicy::Nice,
        Some(&"idle") => BgPolicy::Idle,
        Some(x) => return Err(format!("bad --bg-lock policy {x:?} (nice | idle)")),
    };
    if threads == 0 || threads > MAX_THREADS || hold == 0 || hold > 100_000 || cpu > 1_000_000 {
        return Err("--bg-lock: N in 1..=256, HOLD_US in 1..=100000, CPU_US <= 1000000".into());
    }
    Ok(BgLock {
        threads,
        cpu: Duration::from_micros(cpu),
        hold: Duration::from_micros(hold),
        policy,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Transport {
    Unix,
    Tcp,
}

impl Transport {
    pub fn name(self) -> &'static str {
        match self {
            Transport::Unix => "unix-stream",
            Transport::Tcp => "tcp-loopback",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SvcParams {
    pub stages: Vec<Stage>,
    pub clients: usize,
    /// Closed loop only: mean think time (uniform in [0, 2 * think]).
    pub think: Duration,
    /// Open loop: total offered requests/s (0 = closed loop).
    pub rate: u64,
    /// Open loop: drop a request whose arrival is older than this when it could be sent.
    pub timeout: Duration,
    /// Latency objective for the `slo_ok` fraction (0 = none).
    pub slo: Duration,
    pub transport: Transport,
    pub duration: Duration,
    pub seed: u64,
    pub label: String,
    pub trace: Option<String>,
    pub trace_every: u64,
    pub bg_lock: Option<BgLock>,
    pub lock_impl: LockImpl,
}

impl Default for SvcParams {
    fn default() -> Self {
        SvcParams {
            stages: parse_stages("api:4:20,db:2:30").unwrap(),
            clients: 8,
            think: Duration::ZERO,
            rate: 0,
            timeout: Duration::from_secs(1),
            slo: Duration::ZERO,
            transport: Transport::Unix,
            duration: Duration::from_secs(10),
            seed: 1,
            label: "svc".into(),
            trace: None,
            trace_every: 100,
            bg_lock: None,
            lock_impl: LockImpl::Std,
        }
    }
}

pub const SVC_USAGE: &str = "\
usage: synth-load svc [options]
  --stages SPEC     chain of stages NAME:THREADS:WORK_US[:lock], comma-separated, in call
                    order (default api:4:20,db:2:30; at most 8 stages of 256 threads).
                    lock = the stage's threads hold one shared mutex during their work.
  --clients C       client connections (default 8, max 1024); client i -> stage-0 thread i % n0
  --think-us T      closed loop: think time, uniform in [0, 2T] us (default 0)
  --rate R          open loop: R requests/s in total, Poisson arrivals (default 0 = closed loop)
  --timeout-ms M    open loop: drop a request M ms after its arrival if not yet sent (default 1000)
  --slo-us S        report the fraction of requests completed within S us (default: none)
  --transport T     unix | tcp (loopback, TCP_NODELAY) (default unix)
  --duration D      run time, max 600s (default 10s)
  --seed S          PRNG seed (default 1)
  --label NAME      free-form label copied into the JSON
  --trace FILE      write one raw record per --trace-every requests as JSON lines
  --trace-every N   (default 100)
  --bg-lock SPEC    N:CPU_US:HOLD_US[:nice|idle]: N background threads loop (CPU_US of CPU outside
                    the lock, then HOLD_US inside the mutex of the last lock stage), at the
                    process's policy, nice 19 or SCHED_IDLE (lock-holder inversion test)
  --lock-impl I     std | pthread: the lock stages' mutex (default std = Rust std::sync::Mutex,
                    no owner field; pthread = glibc pthread_mutex_t, which records its owner)
Output: one JSON object (schema aegis.synth/v1, kind svc) on stdout: end-to-end latency
(from the scheduled arrival), service latency (from the send), client queueing, per-stage hop
and work times, throughput, drops, per-thread tids and roles.";

/// `NAME:THREADS:WORK_US[:lock],...`
pub fn parse_stages(spec: &str) -> Result<Vec<Stage>, String> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let f: Vec<&str> = part.split(':').collect();
        if f.len() != 3 && f.len() != 4 {
            return Err(format!("bad stage {part:?} (NAME:THREADS:WORK_US[:lock])"));
        }
        let name = f[0];
        if name.is_empty()
            || name.len() > 8
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(format!("bad stage name {name:?} (1-8 of [A-Za-z0-9_])"));
        }
        let threads: usize = f[1]
            .parse()
            .map_err(|_| format!("bad thread count in {part:?}"))?;
        let work: u64 = f[2].parse().map_err(|_| format!("bad work in {part:?}"))?;
        let lock = match f.get(3) {
            None => false,
            Some(&"lock") => true,
            Some(x) => return Err(format!("bad stage flag {x:?} (only lock)")),
        };
        if threads == 0 || threads > MAX_THREADS {
            return Err(format!(
                "stage {name}: threads must be in 1..={MAX_THREADS}"
            ));
        }
        if work > 1_000_000 {
            return Err(format!("stage {name}: work must be <= 1000000 us"));
        }
        if out.iter().any(|s: &Stage| s.name == name) {
            return Err(format!("duplicate stage name {name}"));
        }
        out.push(Stage {
            name: name.into(),
            threads,
            work: Duration::from_micros(work),
            lock,
        });
    }
    if out.is_empty() || out.len() > MAX_STAGES {
        return Err(format!("--stages needs 1..={MAX_STAGES} stages"));
    }
    Ok(out)
}

/// Parse `svc` options (argv without the `svc` word). `Ok(None)` means `--help`.
pub fn parse_svc_args(args: &[String]) -> Result<Option<SvcParams>, String> {
    let mut p = SvcParams::default();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        if flag == "-h" || flag == "--help" {
            return Ok(None);
        }
        let val = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value"))?
            .as_str();
        let int = |name: &str| val.parse::<u64>().map_err(|_| format!("bad {name} {val}"));
        match flag.as_str() {
            "--stages" => p.stages = parse_stages(val)?,
            "--clients" => p.clients = int("--clients")? as usize,
            "--think-us" => p.think = Duration::from_micros(int("--think-us")?),
            "--rate" => p.rate = int("--rate")?,
            "--timeout-ms" => p.timeout = Duration::from_millis(int("--timeout-ms")?),
            "--slo-us" => p.slo = Duration::from_micros(int("--slo-us")?),
            "--transport" => {
                p.transport = match val {
                    "unix" => Transport::Unix,
                    "tcp" => Transport::Tcp,
                    _ => return Err(format!("bad --transport {val} (unix | tcp)")),
                }
            }
            "--duration" => p.duration = parse_duration_arg(val)?,
            "--seed" => p.seed = int("--seed")?,
            "--label" => p.label = val.to_string(),
            "--trace" => p.trace = Some(val.to_string()),
            "--trace-every" => p.trace_every = int("--trace-every")?,
            "--bg-lock" => p.bg_lock = Some(parse_bg_lock(val)?),
            "--lock-impl" => {
                p.lock_impl = match val {
                    "std" => LockImpl::Std,
                    "pthread" => LockImpl::Pthread,
                    _ => return Err(format!("bad --lock-impl {val} (std | pthread)")),
                }
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    p.validate()?;
    Ok(Some(p))
}

impl SvcParams {
    pub fn validate(&self) -> Result<(), String> {
        if self.clients == 0 || self.clients > MAX_CLIENTS {
            return Err(format!("--clients must be in 1..={MAX_CLIENTS}"));
        }
        if self.think > Duration::from_secs(1) {
            return Err("--think-us must be <= 1000000".into());
        }
        if self.rate > 10_000_000 {
            return Err("--rate must be <= 10000000".into());
        }
        if self.rate > 0 && !self.think.is_zero() {
            return Err("--think-us is for the closed loop; do not combine with --rate".into());
        }
        if self.timeout.is_zero() || self.timeout > Duration::from_secs(60) {
            return Err("--timeout-ms must be in 1..=60000".into());
        }
        if self.duration.is_zero() || self.duration > MAX_DURATION {
            return Err(format!(
                "--duration must be in (0, {}s]",
                MAX_DURATION.as_secs()
            ));
        }
        if self.bg_lock.is_some() && !self.stages.iter().any(|s| s.lock) {
            return Err("--bg-lock needs a lock stage".into());
        }
        if self.trace.is_some() && self.trace_every == 0 {
            return Err("--trace-every must be >= 1".into());
        }
        Ok(())
    }

    pub fn to_json(&self) -> String {
        let st: Vec<String> = self
            .stages
            .iter()
            .map(|s| {
                format!(
                    "{{\"name\":{},\"threads\":{},\"work_ns\":{},\"lock\":{}}}",
                    json_str(&s.name),
                    s.threads,
                    s.work.as_nanos(),
                    s.lock
                )
            })
            .collect();
        format!(
            "{{\"stages\":[{}],\"clients\":{},\"think_mean_ns\":{},\"rate\":{},\"loop\":\"{}\",\"timeout_ns\":{},\"slo_ns\":{},\"duration_ns\":{},\"transport\":\"{}\",\"msg_bytes\":{SVC_MSG_LEN},\"stage_sample\":{STAGE_SAMPLE},\"lock_impl\":\"{}\",\"bg_lock\":{}}}",
            st.join(","),
            self.clients,
            self.think.as_nanos(),
            self.rate,
            if self.rate > 0 { "open" } else { "closed" },
            self.timeout.as_nanos(),
            self.slo.as_nanos(),
            self.duration.as_nanos(),
            self.transport.name(),
            match self.lock_impl {
                LockImpl::Std => "std",
                LockImpl::Pthread => "pthread",
            },
            self.bg_lock.map_or("null".into(), |b| format!(
                "{{\"threads\":{},\"cpu_ns\":{},\"hold_ns\":{},\"policy\":\"{}\"}}",
                b.threads,
                b.cpu.as_nanos(),
                b.hold.as_nanos(),
                match b.policy {
                    BgPolicy::Same => "same",
                    BgPolicy::Nice => "nice",
                    BgPolicy::Idle => "idle",
                }
            ))
        )
    }
}

/// Downstream thread of a thread `k` of the previous tier that has `n` threads.
pub fn peer_of(k: usize, n: usize) -> usize {
    k % n
}

pub type Msg = [u64; WORDS];

pub fn encode(m: &Msg) -> [u8; SVC_MSG_LEN] {
    let mut b = [0u8; SVC_MSG_LEN];
    for (i, w) in m.iter().enumerate() {
        b[i * 8..i * 8 + 8].copy_from_slice(&w.to_le_bytes());
    }
    b
}

pub fn decode(b: &[u8; SVC_MSG_LEN]) -> Msg {
    let mut m = [0u64; WORDS];
    for (i, w) in m.iter_mut().enumerate() {
        *w = u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    }
    m
}

/// Index of field `f` (0 = tid, 1 = recv, 2 = fwd, 3 = back, 4 = lock wait) of stage `s`.
pub fn fld(s: usize, f: usize) -> usize {
    HDR + s * PER + f
}

/// Per-request breakdown derived from a returned message and the completion instant.
#[derive(Debug, Clone, PartialEq)]
pub struct Breakdown {
    /// Into stage s: from the upstream send (client send or previous stage's forward).
    pub hop_in: Vec<u64>,
    /// Work of stage s, lock wait included (receipt -> forward).
    pub work: Vec<u64>,
    pub lock_wait: Vec<u64>,
    /// Back out of stage s: from its reply (its `back`) to the upstream receipt of it.
    pub hop_back: Vec<u64>,
}

pub fn breakdown(m: &Msg, n: usize, done_ns: u64) -> Breakdown {
    let sent = m[3];
    let mut b = Breakdown {
        hop_in: Vec::with_capacity(n),
        work: Vec::with_capacity(n),
        lock_wait: Vec::with_capacity(n),
        hop_back: Vec::with_capacity(n),
    };
    for s in 0..n {
        let up_send = if s == 0 { sent } else { m[fld(s - 1, 2)] };
        let up_recv = if s == 0 { done_ns } else { m[fld(s - 1, 3)] };
        b.hop_in.push(m[fld(s, 1)].saturating_sub(up_send));
        b.work.push(m[fld(s, 2)].saturating_sub(m[fld(s, 1)]));
        b.lock_wait.push(m[fld(s, 4)]);
        b.hop_back.push(up_recv.saturating_sub(m[fld(s, 3)]));
    }
    b
}

/// A connected byte stream: Unix socket pair or TCP loopback connection.
pub enum Conn {
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Read for Conn {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Unix(s) => s.read(b),
            Conn::Tcp(s) => s.read(b),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Unix(s) => s.write(b),
            Conn::Tcp(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl AsRawFd for Conn {
    fn as_raw_fd(&self) -> RawFd {
        match self {
            Conn::Unix(s) => s.as_raw_fd(),
            Conn::Tcp(s) => s.as_raw_fd(),
        }
    }
}

fn die(msg: &str) -> ! {
    eprintln!("synth-load svc: {msg}");
    std::process::exit(1);
}

/// Connection factory: `pair()` returns the two ends of a new connection.
struct Wire {
    t: Transport,
    lst: Option<TcpListener>,
}

impl Wire {
    fn new(t: Transport) -> Wire {
        let lst = (t == Transport::Tcp).then(|| {
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .unwrap_or_else(|e| die(&format!("bind: {e}")))
        });
        Wire { t, lst }
    }

    fn pair(&self) -> (Conn, Conn) {
        match self.t {
            Transport::Unix => {
                let (a, z) =
                    UnixStream::pair().unwrap_or_else(|e| die(&format!("socketpair: {e}")));
                (Conn::Unix(a), Conn::Unix(z))
            }
            Transport::Tcp => {
                let l = self.lst.as_ref().unwrap();
                let addr = l.local_addr().unwrap();
                // connect() completes into the backlog; the accept right after returns it
                let a = TcpStream::connect(addr).unwrap_or_else(|e| die(&format!("connect: {e}")));
                let (z, _) = l.accept().unwrap_or_else(|e| die(&format!("accept: {e}")));
                for s in [&a, &z] {
                    s.set_nodelay(true)
                        .unwrap_or_else(|e| die(&format!("nodelay: {e}")));
                }
                (Conn::Tcp(a), Conn::Tcp(z))
            }
        }
    }
}

/// Read exactly one message; `None` on EOF at a message boundary.
fn read_msg(s: &mut Conn) -> Option<Msg> {
    let mut b = [0u8; SVC_MSG_LEN];
    let mut got = 0;
    while got < SVC_MSG_LEN {
        match s.read(&mut b[got..]) {
            Ok(0) if got == 0 => return None,
            Ok(0) => die("short message (peer closed mid-message)"),
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::ConnectionReset => return None,
            Err(e) => die(&format!("read: {e}")),
        }
    }
    Some(decode(&b))
}

/// What one thread did.
#[derive(Debug, Default, Clone)]
pub struct SvcThread {
    pub role: &'static str,
    /// stage index (stage threads) or none (clients)
    pub stage: Option<usize>,
    pub index: usize,
    pub tid: i32,
    pub peer: Option<usize>,
    pub cpu_ns: u64,
    /// client: completed requests; stage: requests served
    pub requests: u64,
    /// client only
    pub dropped: u64,
    pub mismatches: u64,
    pub e2e: Vec<u64>,
    pub service: Vec<u64>,
    pub queue: Vec<u64>,
    /// client only, sampled: per stage
    pub stages: Vec<Breakdown>,
    pub trace: Vec<(Msg, u64)>,
    /// background lock holder only: wall time of each hold (lock acquired -> released)
    pub holds: Vec<u64>,
    /// background lock holder only: wait to acquire the lock
    pub hold_waits: Vec<u64>,
}

impl SvcThread {
    fn new(role: &'static str, stage: Option<usize>, index: usize, peer: Option<usize>) -> Self {
        SvcThread {
            role,
            stage,
            index,
            tid: gettid(),
            peer,
            ..Default::default()
        }
    }

    fn json(&self, p: &SvcParams) -> String {
        format!(
            "{{\"role\":\"{}\",\"stage\":{},\"index\":{},\"tid\":{},\"peer\":{},\"cpu_ns\":{},\"requests\":{},\"dropped\":{},\"mismatches\":{}}}",
            self.role,
            self.stage
                .map_or("null".into(), |s| json_str(&p.stages[s].name)),
            self.index,
            self.tid,
            self.peer.map_or("null".into(), |x| x.to_string()),
            self.cpu_ns,
            self.requests,
            self.dropped,
            self.mismatches
        )
    }
}

/// Serve the upstream connections until all are closed (see the module doc).
fn serve(
    mut me: SvcThread,
    mut conns: Vec<Conn>,
    work: Duration,
    lock: Option<Arc<SvcLock>>,
    mut forward: Option<Conn>,
) -> SvcThread {
    let s = me.stage.unwrap();
    let mut st = (s * 1000 + me.index) as u64 + 0x5e47;
    let work_ns = work.as_nanos() as u64;
    let tid = me.tid as u64;
    let mut pfds: Vec<libc::pollfd> = Vec::with_capacity(conns.len());
    while !conns.is_empty() {
        pfds.clear();
        pfds.extend(conns.iter().map(|c| libc::pollfd {
            fd: c.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }));
        // SAFETY: pfds is a valid array of pollfd for its length.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, -1) };
        if rc < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == ErrorKind::Interrupted {
                continue;
            }
            die(&format!("poll: {e}"));
        }
        let mut closed = Vec::new();
        for (k, pfd) in pfds.iter().enumerate() {
            if pfd.revents == 0 {
                continue;
            }
            let Some(mut m) = read_msg(&mut conns[k]) else {
                closed.push(k);
                continue;
            };
            m[fld(s, 0)] = tid;
            m[fld(s, 1)] = mono_ns();
            match lock.as_ref() {
                Some(l) => {
                    let t = mono_ns();
                    l.with(|| {
                        m[fld(s, 4)] = mono_ns() - t;
                        work_cpu_ns(work_ns, &mut st);
                    });
                }
                None => {
                    work_cpu_ns(work_ns, &mut st);
                }
            }
            m[fld(s, 2)] = mono_ns();
            let mut reply = match forward.as_mut() {
                Some(down) => {
                    down.write_all(&encode(&m))
                        .unwrap_or_else(|e| die(&format!("forward: {e}")));
                    read_msg(down).unwrap_or_else(|| die("downstream closed"))
                }
                None => m,
            };
            reply[fld(s, 3)] = mono_ns();
            me.requests += 1;
            if conns[k].write_all(&encode(&reply)).is_err() {
                closed.push(k);
            }
        }
        closed.sort_unstable();
        closed.dedup();
        for k in closed.into_iter().rev() {
            conns.swap_remove(k);
        }
    }
    drop(forward); // EOF downstream
    me.cpu_ns = thread_cpu_ns();
    me
}

/// Background lock holder (`--bg-lock`): from `start` to `end`, CPU outside the lock, then the
/// hold inside it. `requests` counts the holds.
fn bg_holder(mut me: SvcThread, lock: Arc<SvcLock>, b: BgLock, start: u64, end: u64) -> SvcThread {
    // SAFETY: plain syscalls on the calling thread (Linux: nice and policy are per thread).
    match b.policy {
        BgPolicy::Same => {}
        BgPolicy::Nice => unsafe {
            if libc::setpriority(libc::PRIO_PROCESS, me.tid as libc::id_t, 19) != 0 {
                die("bg-lock: setpriority failed");
            }
        },
        BgPolicy::Idle => unsafe {
            let sp = libc::sched_param { sched_priority: 0 };
            if libc::sched_setscheduler(0, libc::SCHED_IDLE, &sp) != 0 {
                die("bg-lock: sched_setscheduler(SCHED_IDLE) failed");
            }
        },
    }
    let mut st = 0xb6_u64 + me.index as u64;
    let (cpu, hold) = (b.cpu.as_nanos() as u64, b.hold.as_nanos() as u64);
    sleep_until_ns(start);
    while mono_ns() < end {
        work_cpu_ns(cpu, &mut st);
        let t0 = mono_ns();
        let t1 = lock.with(|| {
            let t1 = mono_ns();
            work_cpu_ns(hold, &mut st);
            t1
        });
        me.holds.push(mono_ns() - t1);
        me.hold_waits.push(t1 - t0);
        me.requests += 1;
    }
    me.cpu_ns = thread_cpu_ns();
    me
}

/// Exponential inter-arrival with mean `mean_ns` (inverse transform).
pub fn exp_ns(rng: &mut Rng, mean_ns: f64) -> u64 {
    let u = (rng.next_u64() >> 11) as f64 / (1u64 << 53) as f64; // [0, 1)
    (-(1.0 - u).ln() * mean_ns) as u64
}

fn client(mut me: SvcThread, mut conn: Conn, p: &SvcParams, start: u64, end: u64) -> SvcThread {
    let mut rng = Rng::for_thread(p.seed, me.index);
    let n = p.stages.len();
    let think_max = 2 * p.think.as_nanos() as u64;
    let open = p.rate > 0;
    let mean_ns = if open {
        1e9 * p.clients as f64 / p.rate as f64
    } else {
        0.0
    };
    let timeout = p.timeout.as_nanos() as u64;
    let cap = (p.duration.as_secs_f64() * 100_000.0).min(4e6) as usize;
    me.e2e.reserve(cap.max(1024));
    me.service.reserve(cap.max(1024));
    let mut seq = 0u64;
    let mut sched = start;
    if open {
        sched += exp_ns(&mut rng, mean_ns);
    }
    sleep_until_ns(start);
    loop {
        if open {
            if sched >= end {
                break;
            }
            sleep_until_ns(sched);
        }
        let t0 = mono_ns();
        if t0 >= end {
            break;
        }
        let arrival = if open { sched } else { t0 };
        if open && t0 - arrival > timeout {
            me.dropped += 1;
            seq += 1;
            sched += exp_ns(&mut rng, mean_ns);
            continue;
        }
        let mut m = [0u64; WORDS];
        m[0] = me.index as u64;
        m[1] = seq;
        m[2] = arrival;
        m[3] = t0;
        conn.write_all(&encode(&m))
            .unwrap_or_else(|e| die(&format!("client write: {e}")));
        let r = read_msg(&mut conn).unwrap_or_else(|| die("server closed"));
        let t1 = mono_ns();
        if r[0] != me.index as u64 || r[1] != seq || r[2] != arrival || r[3] != t0 {
            me.mismatches += 1;
        }
        me.e2e.push(t1 - arrival);
        me.service.push(t1 - t0);
        if open {
            me.queue.push(t0 - arrival);
        }
        if seq.is_multiple_of(STAGE_SAMPLE) {
            me.stages.push(breakdown(&r, n, t1));
        }
        if p.trace.is_some() && seq.is_multiple_of(p.trace_every) {
            me.trace.push((r, t1));
        }
        me.requests += 1;
        seq += 1;
        if open {
            sched += exp_ns(&mut rng, mean_ns);
        } else if think_max > 0 {
            let t = rng.range_inclusive(0, think_max);
            sleep_until_ns(t1 + t);
        }
    }
    drop(conn);
    me.cpu_ns = thread_cpu_ns();
    me
}

fn spawn<F>(name: String, f: F) -> std::thread::JoinHandle<SvcThread>
where
    F: FnOnce() -> SvcThread + Send + 'static,
{
    std::thread::Builder::new()
        .name(name)
        .spawn(f)
        .unwrap_or_else(|e| die(&format!("spawn: {e}")))
}

#[derive(Debug)]
pub struct SvcReport {
    pub start_ns: u64,
    pub end_ns: u64,
    pub finished_ns: u64,
    pub threads: Vec<SvcThread>,
}

/// Run the chain. Clients start at `start_ns` and stop at `start_ns + duration`; stage
/// threads exit when all their upstream peers have closed.
pub fn run(p: &SvcParams, start_ns: u64) -> SvcReport {
    let end_ns = start_ns + p.duration.as_nanos() as u64;
    let wire = Wire::new(p.transport);
    let n = p.stages.len();
    // inbound[s][k]: upstream connections of thread k of stage s;
    // outbound[s][k]: connection of thread k of stage s to stage s+1.
    let mut inbound: Vec<Vec<Vec<Conn>>> = p
        .stages
        .iter()
        .map(|st| (0..st.threads).map(|_| Vec::new()).collect())
        .collect();
    let mut outbound: Vec<Vec<Option<Conn>>> = p
        .stages
        .iter()
        .map(|st| (0..st.threads).map(|_| None).collect())
        .collect();
    for s in 0..n.saturating_sub(1) {
        for k in 0..p.stages[s].threads {
            let (a, z) = wire.pair();
            outbound[s][k] = Some(a);
            inbound[s + 1][peer_of(k, p.stages[s + 1].threads)].push(z);
        }
    }
    let mut cli = Vec::with_capacity(p.clients);
    for i in 0..p.clients {
        let (a, z) = wire.pair();
        cli.push(a);
        inbound[0][peer_of(i, p.stages[0].threads)].push(z);
    }
    drop(wire);

    let mut handles = Vec::new();
    let mut bg_lock_of: Option<Arc<SvcLock>> = None;
    for (s, (ins, outs)) in inbound.into_iter().zip(outbound).enumerate().rev() {
        let st = &p.stages[s];
        let lock = st.lock.then(|| Arc::new(SvcLock::new(p.lock_impl)));
        if bg_lock_of.is_none() {
            bg_lock_of = lock.clone(); // stages are walked from the last one
        }
        let down = (s + 1 < n).then(|| p.stages[s + 1].threads);
        for (k, (conns, f)) in ins.into_iter().zip(outs).enumerate() {
            let (w, l) = (st.work, lock.clone());
            let peer = down.map(|d| peer_of(k, d));
            handles.push(spawn(format!("svc-{}-{k}", st.name), move || {
                serve(SvcThread::new("stage", Some(s), k, peer), conns, w, l, f)
            }));
        }
    }
    if let (Some(b), Some(l)) = (p.bg_lock, bg_lock_of) {
        for i in 0..b.threads {
            let l = l.clone();
            handles.push(spawn(format!("svc-bg-{i}"), move || {
                bg_holder(SvcThread::new("bg", None, i, None), l, b, start_ns, end_ns)
            }));
        }
    }
    for (i, conn) in cli.into_iter().enumerate() {
        let pc = p.clone();
        let peer = Some(peer_of(i, p.stages[0].threads));
        handles.push(spawn(format!("svc-cli-{i}"), move || {
            client(
                SvcThread::new("client", None, i, peer),
                conn,
                &pc,
                start_ns,
                end_ns,
            )
        }));
    }
    let threads = handles
        .into_iter()
        .map(|h| h.join().unwrap_or_else(|_| die("thread panicked")))
        .collect();
    SvcReport {
        start_ns,
        end_ns,
        finished_ns: mono_ns(),
        threads,
    }
}

fn summ(v: &mut [u64]) -> String {
    summarize(v).map_or("null".to_string(), |s| s.to_json())
}

impl SvcReport {
    fn clients(&self) -> impl Iterator<Item = &SvcThread> {
        self.threads.iter().filter(|t| t.role == "client")
    }

    pub fn requests(&self) -> u64 {
        self.clients().map(|t| t.requests).sum()
    }

    pub fn dropped(&self) -> u64 {
        self.clients().map(|t| t.dropped).sum()
    }

    pub fn mismatches(&self) -> u64 {
        self.clients().map(|t| t.mismatches).sum()
    }

    /// Raw records as JSON lines (for `--trace`).
    pub fn trace_lines(&self, p: &SvcParams) -> String {
        let n = p.stages.len();
        let mut out = String::new();
        for t in self.clients() {
            for (m, done) in &t.trace {
                let st: Vec<String> = (0..n)
                    .map(|s| {
                        format!(
                            "[{},{},{},{},{}]",
                            m[fld(s, 0)],
                            m[fld(s, 1)],
                            m[fld(s, 2)],
                            m[fld(s, 3)],
                            m[fld(s, 4)]
                        )
                    })
                    .collect();
                out.push_str(&format!(
                    "{{\"client\":{},\"seq\":{},\"arrival\":{},\"sent\":{},\"done\":{done},\"stages\":[{}]}}\n",
                    m[0],
                    m[1],
                    m[2],
                    m[3],
                    st.join(",")
                ));
            }
        }
        out
    }

    /// The `"kind":"svc"` JSON document printed by `synth-load svc`.
    pub fn to_json(&self, p: &SvcParams, pid: u32, policy: &str) -> String {
        let collect = |f: fn(&SvcThread) -> &Vec<u64>| -> Vec<u64> {
            self.clients().flat_map(|t| f(t).iter().copied()).collect()
        };
        let mut e2e = collect(|t| &t.e2e);
        let slo_ok = if p.slo.is_zero() || e2e.is_empty() {
            "null".to_string()
        } else {
            let lim = p.slo.as_nanos() as u64;
            format!(
                "{:.5}",
                e2e.iter().filter(|&&v| v <= lim).count() as f64 / e2e.len() as f64
            )
        };
        let e2e_j = summ(&mut e2e);
        let svc_j = summ(&mut collect(|t| &t.service));
        let q_j = summ(&mut collect(|t| &t.queue));
        let stages: Vec<String> = p
            .stages
            .iter()
            .enumerate()
            .map(|(s, st)| {
                let pick = |f: fn(&Breakdown) -> &Vec<u64>| -> Vec<u64> {
                    self.clients()
                        .flat_map(|t| t.stages.iter().map(move |b| f(b)[s]))
                        .collect()
                };
                let served: u64 = self
                    .threads
                    .iter()
                    .filter(|t| t.stage == Some(s))
                    .map(|t| t.requests)
                    .sum();
                let cpu: u64 = self
                    .threads
                    .iter()
                    .filter(|t| t.stage == Some(s))
                    .map(|t| t.cpu_ns)
                    .sum();
                format!(
                    "{{\"name\":{},\"served\":{served},\"cpu_ns\":{cpu},\"hop_in\":{},\"work\":{},\"lock_wait\":{},\"hop_back\":{}}}",
                    json_str(&st.name),
                    summ(&mut pick(|b| &b.hop_in)),
                    summ(&mut pick(|b| &b.work)),
                    summ(&mut pick(|b| &b.lock_wait)),
                    summ(&mut pick(|b| &b.hop_back))
                )
            })
            .collect();
        let secs = p.duration.as_secs_f64();
        let offered = self.requests() + self.dropped();
        let threads: Vec<String> = self.threads.iter().map(|t| t.json(p)).collect();
        let bgs: Vec<&SvcThread> = self.threads.iter().filter(|t| t.role == "bg").collect();
        let bg_j = if bgs.is_empty() {
            "null".to_string()
        } else {
            let mut h: Vec<u64> = bgs.iter().flat_map(|t| t.holds.iter().copied()).collect();
            let mut w: Vec<u64> = bgs
                .iter()
                .flat_map(|t| t.hold_waits.iter().copied())
                .collect();
            format!(
                "{{\"holds\":{},\"cpu_ns\":{},\"hold_wall\":{},\"hold_wait\":{}}}",
                bgs.iter().map(|t| t.requests).sum::<u64>(),
                bgs.iter().map(|t| t.cpu_ns).sum::<u64>(),
                summ(&mut h),
                summ(&mut w)
            )
        };
        format!(
            "{{\"schema\":\"aegis.synth/v1\",\"kind\":\"svc\",\"label\":{},\"pid\":{pid},\"seed\":{},\"policy\":{},\"clock\":\"CLOCK_MONOTONIC\",\"start_ns\":{},\"end_ns\":{},\"finished_ns\":{},\"params\":{},\"threads\":[{}],\"latency\":{e2e_j},\"service_latency\":{svc_j},\"client_queue\":{q_j},\"stages\":[{}],\"totals\":{{\"requests\":{},\"requests_per_s\":{:.1},\"offered\":{offered},\"dropped\":{},\"error_rate\":{:.6},\"slo_ok\":{slo_ok},\"mismatches\":{}}},\"bg\":{bg_j}}}",
            json_str(&p.label),
            p.seed,
            json_str(policy),
            self.start_ns,
            self.end_ns,
            self.finished_ns,
            p.to_json(),
            threads.join(","),
            stages.join(","),
            self.requests(),
            self.requests() as f64 / secs,
            self.dropped(),
            if offered == 0 {
                0.0
            } else {
                self.dropped() as f64 / offered as f64
            },
            self.mismatches()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn parse_defaults_and_overrides() {
        let p = parse_svc_args(&[]).unwrap().unwrap();
        assert_eq!(p, SvcParams::default());
        assert_eq!(p.stages.len(), 2);
        let q = parse_svc_args(&args(
            "--stages api:4:20,work:8:50,db:2:30:lock --clients 16 --rate 5000 --timeout-ms 50 --slo-us 500 --transport tcp --duration 2s --seed 3 --label x",
        ))
        .unwrap()
        .unwrap();
        assert_eq!(q.stages.len(), 3);
        assert!(q.stages[2].lock && !q.stages[0].lock);
        assert_eq!(q.stages[1].work, Duration::from_micros(50));
        assert_eq!((q.clients, q.rate), (16, 5000));
        assert_eq!(q.transport, Transport::Tcp);
        assert_eq!(q.timeout, Duration::from_millis(50));
        assert!(parse_svc_args(&args("--help")).unwrap().is_none());
    }

    #[test]
    fn parse_bg_lock_spec() {
        let b = parse_bg_lock("4:2000:100:idle").unwrap();
        assert_eq!((b.threads, b.policy), (4, BgPolicy::Idle));
        assert_eq!(b.hold, Duration::from_micros(100));
        assert_eq!(parse_bg_lock("1:0:5").unwrap().policy, BgPolicy::Same);
        assert!(parse_bg_lock("0:10:10").is_err());
        assert!(parse_bg_lock("1:10:0").is_err());
        assert!(parse_bg_lock("1:10:10:rt").is_err());
        // needs a lock stage
        assert!(parse_svc_args(&args("--stages a:1:5 --bg-lock 1:10:10")).is_err());
    }

    #[test]
    fn bg_lock_holders_run_and_report() {
        let p = SvcParams {
            stages: parse_stages("api:1:5,db:1:5:lock").unwrap(),
            clients: 2,
            duration: Duration::from_millis(200),
            bg_lock: Some(parse_bg_lock("2:200:50").unwrap()),
            lock_impl: LockImpl::Pthread,
            ..Default::default()
        };
        let r = run(&p, mono_ns() + 5_000_000);
        let bg: Vec<_> = r.threads.iter().filter(|t| t.role == "bg").collect();
        assert_eq!(bg.len(), 2);
        assert!(
            bg.iter()
                .all(|t| t.requests > 0 && t.holds.len() as u64 == t.requests)
        );
        assert!(r.requests() > 0);
        let j = r.to_json(&p, 1, "other");
        assert!(j.contains("\"bg\":{\"holds\":") && j.contains("\"bg_lock\":{\"threads\":2"));
        assert!(j.contains("\"lock_impl\":\"pthread\""));
    }

    #[test]
    fn parse_rejects() {
        for bad in [
            "--stages api",
            "--stages api:0:10",
            "--stages api:2:x",
            "--stages api:2:10:foo",
            "--stages a:1:1,a:1:1",
            "--stages toolongname:1:1",
            "--stages a:1:1,b:1:1,c:1:1,d:1:1,e:1:1,f:1:1,g:1:1,h:1:1,i:1:1",
            "--clients 0",
            "--rate 100 --think-us 10",
            "--timeout-ms 0",
            "--transport udp",
            "--duration 0",
            "--trace f --trace-every 0",
            "--bogus 1",
        ] {
            assert!(parse_svc_args(&args(bad)).is_err(), "accepted: {bad:?}");
        }
    }

    #[test]
    fn wire_roundtrip_and_breakdown() {
        let mut m = [0u64; WORDS];
        for (i, w) in m.iter_mut().enumerate() {
            *w = i as u64 * 1_000_003;
        }
        assert_eq!(decode(&encode(&m)), m);
        // two stages: sent 100, s0 recv 110 fwd 130 back 200, s1 recv 140 fwd 170 back 170
        let mut m = [0u64; WORDS];
        m[3] = 100;
        (m[fld(0, 1)], m[fld(0, 2)], m[fld(0, 3)]) = (110, 130, 200);
        (m[fld(1, 1)], m[fld(1, 2)], m[fld(1, 3)], m[fld(1, 4)]) = (140, 170, 170, 5);
        let b = breakdown(&m, 2, 215);
        assert_eq!(b.hop_in, vec![10, 10]);
        assert_eq!(b.work, vec![20, 30]);
        assert_eq!(b.lock_wait, vec![0, 5]);
        assert_eq!(b.hop_back, vec![15, 30]);
    }

    #[test]
    fn exp_mean_is_close() {
        let mut r = Rng::new(7);
        let n = 200_000;
        let sum: u64 = (0..n).map(|_| exp_ns(&mut r, 1000.0)).sum();
        let mean = sum as f64 / n as f64;
        assert!((mean - 1000.0).abs() < 20.0, "mean {mean}");
    }

    fn short(p: &SvcParams) -> SvcReport {
        let r = run(p, mono_ns() + 5_000_000);
        assert_eq!(r.mismatches(), 0);
        let reqs = r.requests();
        for (s, _) in p.stages.iter().enumerate() {
            let served: u64 = r
                .threads
                .iter()
                .filter(|t| t.stage == Some(s))
                .map(|t| t.requests)
                .sum();
            assert_eq!(served, reqs, "stage {s}");
        }
        r
    }

    #[test]
    fn closed_loop_unix_chain() {
        let p = SvcParams {
            stages: parse_stages("api:2:5,work:3:5,db:1:5:lock").unwrap(),
            clients: 4,
            duration: Duration::from_millis(200),
            slo: Duration::from_millis(50),
            ..Default::default()
        };
        let r = short(&p);
        assert!(r.requests() > 100, "only {}", r.requests());
        assert_eq!(r.threads.len(), 4 + 2 + 3 + 1);
        let j = r.to_json(&p, 1, "SCHED_OTHER");
        assert!(j.contains("\"kind\":\"svc\"") && j.contains("\"hop_in\""));
        assert!(j.contains("\"loop\":\"closed\""));
    }

    #[test]
    fn open_loop_tcp_with_trace() {
        let p = SvcParams {
            stages: parse_stages("api:2:5,db:1:5").unwrap(),
            clients: 4,
            rate: 2000,
            transport: Transport::Tcp,
            duration: Duration::from_millis(300),
            trace: Some(String::new()),
            trace_every: 10,
            ..Default::default()
        };
        let r = short(&p);
        // ~600 offered; Poisson and start-up leave a wide margin
        let off = r.requests() + r.dropped();
        assert!((300..=1000).contains(&off), "offered {off}");
        let lines = r.trace_lines(&p);
        assert!(lines.lines().count() >= 10);
        assert!(lines.contains("\"stages\":[["));
        let j = r.to_json(&p, 1, "SCHED_OTHER");
        assert!(j.contains("\"transport\":\"tcp-loopback\"") && j.contains("\"loop\":\"open\""));
    }
}

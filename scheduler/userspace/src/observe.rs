//! `aegis-sched observe`: Phase 02 scheduler-independent observer (ADR 0008).
//!
//! Loads `observe.bpf.c` (tp_btf on sched_wakeup(_new) / sched_switch / sched_process_fork /
//! sched_process_exit), watches the given processes (or the command it launches, with its
//! children), and writes one `aegis.taskwin/v1` JSON line per task window
//! (docs/schemas/taskwin-v1.md). Requires root (BPF tracing). It does not change scheduling.

use crate::bpf_observe::*;
use anyhow::{Context, Result, bail, ensure};
use libbpf_rs::skel::{OpenSkel, Skel, SkelBuilder};
use libbpf_rs::{MapCore, MapFlags, RingBufferBuilder};
use serde_json::json;
use std::cell::RefCell;
use std::io::Write;
use std::mem::MaybeUninit;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const NR_BUCKETS: usize = 24;
const COUNTER_NAMES: [&str; 7] = [
    "events",
    "emitted",
    "lost",
    "storage_fail",
    "fork_watch",
    "watch_full",
    "watch_done",
];

/// Mirror of `struct tw_hist` (scheduler/bpf/taskwin.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TwHist {
    pub n: u32,
    pub b: [u32; NR_BUCKETS],
    pub sum_ns: u64,
    pub max_ns: u64,
}

/// Mirror of `struct taskwin_rec`; size checked against the BPF object at load time.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TaskwinRec {
    pub win_start_ns: u64,
    pub win_end_ns: u64,
    pub start_time_ns: u64,
    pub pid: i32,
    pub tgid: i32,
    pub comm: [u8; 16],
    pub policy: u32,
    pub reason: u32,
    pub cpu_ns: u64,
    pub rq_wait_ns: u64,
    pub blocked_s_ns: u64,
    pub blocked_d_ns: u64,
    pub wakeups: u32,
    pub switch_in: u32,
    pub preempt_vol: u32,
    pub preempt_invol: u32,
    pub migrations: u32,
    pub last_cpu: u32,
    pub bursts: TwHist,
    pub wake_lat: TwHist,
    pub rq_wait: TwHist,
    pub cls: u32,
    pub rule: u32,
    pub confidence: u32,
    pub class_changes: u32,
    pub pending: u32,
    pub pad0: u32,
    pub e_cpu: u64,
    pub e_wake: u64,
    pub e_lburst: u64,
    pub e_blk: u64,
    pub e_dfrac: u64,
    pub obs_ns: u64,
    pub open_burst_ns: u64,
    pub pred_n: u32,
    pub pad1: u32,
    pub pred_actual_ns: u64,
    pub pred_abs_err_ns: [u64; 3],
    pub pred_ape_pm: [u64; 3],
    pub pred_burst_ns: u64,
}

pub const CLASS_NAMES: [&str; 5] = [
    "unknown",
    "interactive",
    "cpu_bound",
    "sleepy_or_io_like",
    "mixed",
];
pub const RULE_NAMES: [&str; 7] = [
    "none",
    "IO_D",
    "CPU",
    "INTERACTIVE",
    "SLEEPY",
    "DEFAULT",
    "STAY",
];

impl TaskwinRec {
    pub fn parse(data: &[u8]) -> Option<Self> {
        if data.len() < std::mem::size_of::<Self>() {
            return None;
        }
        // SAFETY: length checked; the struct is plain old data; unaligned read.
        Some(unsafe { std::ptr::read_unaligned(data.as_ptr() as *const Self) })
    }

    pub fn json(&self) -> serde_json::Value {
        let comm_end = self.comm.iter().position(|&c| c == 0).unwrap_or(16);
        let h = |h: &TwHist| json!({"n": h.n, "sum_ns": h.sum_ns, "max_ns": h.max_ns, "hist": h.b.to_vec()});
        json!({
            "type": "win",
            "reason": if self.reason == 1 { "exit" } else { "window" },
            "pid": self.pid, "tgid": self.tgid, "start_time_ns": self.start_time_ns,
            "comm": String::from_utf8_lossy(&self.comm[..comm_end]),
            "policy": self.policy,
            "win_start_ns": self.win_start_ns, "win_end_ns": self.win_end_ns,
            "cpu_ns": self.cpu_ns, "rq_wait_ns": self.rq_wait_ns,
            "blocked_s_ns": self.blocked_s_ns, "blocked_d_ns": self.blocked_d_ns,
            "wakeups": self.wakeups, "switch_in": self.switch_in,
            "preempt_vol": self.preempt_vol, "preempt_invol": self.preempt_invol,
            "migrations": self.migrations,
            "bursts": h(&self.bursts),
            "wake_lat": h(&self.wake_lat),
            "rq_wait": {"n": self.rq_wait.n, "sum_ns": self.rq_wait.sum_ns, "max_ns": self.rq_wait.max_ns, "hist": self.rq_wait.b.to_vec()},
            "last_cpu": self.last_cpu,
            "class": CLASS_NAMES.get(self.cls as usize).copied().unwrap_or("?"),
            "rule": RULE_NAMES.get(self.rule as usize).copied().unwrap_or("?"),
            "confidence": self.confidence, "class_changes": self.class_changes,
            "pending": self.pending,
            "e_cpu": self.e_cpu, "e_wake": self.e_wake, "e_lburst": self.e_lburst,
            "e_blk": self.e_blk, "e_dfrac": self.e_dfrac,
            "obs_ns": self.obs_ns, "open_burst_ns": self.open_burst_ns,
            "pred": {"alphas_pm": [250, 500, 1000], "n": self.pred_n,
                     "actual_ns": self.pred_actual_ns,
                     "abs_err_ns": self.pred_abs_err_ns.to_vec(),
                     "ape_pm": self.pred_ape_pm.to_vec(),
                     "burst_ns": self.pred_burst_ns},
        })
    }
}

pub struct ObserveConfig {
    pub window: Duration,
    pub duration: Duration,
    pub pids: Vec<i32>,
    pub all: bool,
    pub output: Option<PathBuf>,
    pub cmd: Vec<String>,
}

impl ObserveConfig {
    pub fn validate(&self) -> Result<()> {
        let w = self.window.as_millis();
        ensure!(
            (1..=60_000).contains(&w),
            "--window-ms must be in [1, 60000]"
        );
        ensure!(
            !self.duration.is_zero() && self.duration <= Duration::from_secs(3600),
            "--duration must be in [1, 3600] s"
        );
        ensure!(
            self.all || !self.pids.is_empty() || !self.cmd.is_empty(),
            "nothing to observe: give --pid, --all, or -- CMD"
        );
        ensure!(
            !(self.all && !self.pids.is_empty()),
            "--all and --pid are exclusive"
        );
        Ok(())
    }
}

pub(crate) fn now_mono_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid pointer to a stack timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Spawn CMD as the invoking user (SUDO_UID/SUDO_GID) when under sudo. No gate is possible
/// here: Command::spawn blocks until the child has exec'd. The caller instead watches its own
/// tgid around this call, so sched_process_fork adds the child before it can run anything.
pub(crate) fn spawn_as_user(cmd: &[String]) -> Result<std::process::Child> {
    let ids = match (std::env::var("SUDO_UID"), std::env::var("SUDO_GID")) {
        (Ok(u), Ok(g)) => Some((u.parse::<u32>()?, g.parse::<u32>()?)),
        _ => None,
    };
    let mut c = std::process::Command::new(&cmd[0]);
    c.args(&cmd[1..]);
    if let Some((uid, _)) = ids {
        // sudo resets HOME/USER to root's: give the workload the invoking user's environment.
        // SAFETY: getpwuid returns a pointer to static storage or NULL; read immediately.
        let pw = unsafe { libc::getpwuid(uid) };
        if !pw.is_null() {
            // SAFETY: pw is non-null; pw_dir / pw_name are NUL-terminated C strings.
            let (dir, name) = unsafe {
                (
                    std::ffi::CStr::from_ptr((*pw).pw_dir)
                        .to_string_lossy()
                        .into_owned(),
                    std::ffi::CStr::from_ptr((*pw).pw_name)
                        .to_string_lossy()
                        .into_owned(),
                )
            };
            c.env("HOME", dir).env("USER", &name).env("LOGNAME", &name);
        }
    }
    if let Some((uid, gid)) = ids {
        // SAFETY: only async-signal-safe calls (setgroups, setgid, setuid) in the child.
        unsafe {
            c.pre_exec(move || {
                if libc::setgroups(0, std::ptr::null()) != 0
                    || libc::setgid(gid) != 0
                    || libc::setuid(uid) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    c.spawn().with_context(|| format!("spawning {cmd:?}"))
}

/// Per-program (run_cnt, run_time_ns) from the kernel. Non-zero only while
/// `kernel.bpf_stats_enabled=1` (used to measure the observer's own cost, ADR 0008).
fn prog_stats(skel: &ObserveSkel<'_>) -> serde_json::Value {
    progs_stats(skel.object())
}

/// Per-program (run_cnt, run_time_ns) of any loaded BPF object (bpf_stats_enabled=1 needed).
pub fn progs_stats(obj: &libbpf_rs::Object) -> serde_json::Value {
    use std::os::fd::{AsFd, AsRawFd};
    let mut v = serde_json::Map::new();
    for prog in obj.progs() {
        let mut info = libbpf_rs::libbpf_sys::bpf_prog_info::default();
        let mut len = std::mem::size_of_val(&info) as u32;
        // SAFETY: info is a properly sized, zeroed bpf_prog_info; fd is valid while skel lives.
        let rc = unsafe {
            libbpf_rs::libbpf_sys::bpf_obj_get_info_by_fd(
                prog.as_fd().as_raw_fd(),
                (&mut info as *mut libbpf_rs::libbpf_sys::bpf_prog_info).cast(),
                &mut len,
            )
        };
        if rc == 0 {
            v.insert(
                prog.name().to_string_lossy().into_owned(),
                json!({"run_cnt": info.run_cnt, "run_time_ns": info.run_time_ns,
                       "avg_ns": info.run_time_ns.checked_div(info.run_cnt).unwrap_or(0)}),
            );
        }
    }
    serde_json::Value::Object(v)
}

pub fn run(cfg: &ObserveConfig) -> Result<()> {
    cfg.validate()?;
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        bail!("observe needs root (BPF tracing): run it with sudo");
    }
    let mut open_object = MaybeUninit::uninit();
    let mut open = ObserveSkelBuilder::default()
        .open(&mut open_object)
        .context("opening observer BPF object")?;
    let ro = open
        .maps
        .rodata_data
        .as_mut()
        .context("observer object has no .rodata")?;
    ensure!(
        ro.taskwin_rec_size as usize == std::mem::size_of::<TaskwinRec>(),
        "struct taskwin_rec: BPF {} bytes, Rust {} bytes (taskwin.h / observe.rs out of sync)",
        ro.taskwin_rec_size,
        std::mem::size_of::<TaskwinRec>()
    );
    ro.tw_window_ns = cfg.window.as_nanos() as u64;
    ro.watch_all = cfg.all;
    let mut skel = open.load().context("loading observer (BPF verifier)")?;

    let one = 1u8.to_ne_bytes();
    let watch = |skel: &ObserveSkel<'_>, pid: i32| -> Result<()> {
        skel.maps
            .watch_tgids
            .update(&pid.to_ne_bytes(), &one, MapFlags::ANY)
            .with_context(|| format!("watching pid {pid}"))
    };
    for &p in &cfg.pids {
        ensure!(
            std::path::Path::new(&format!("/proc/{p}")).exists(),
            "no process {p}"
        );
        watch(&skel, p)?;
    }
    skel.attach().context("attaching tracepoints")?;

    let mut out: Box<dyn Write> = match &cfg.output {
        Some(p) => Box::new(std::io::BufWriter::new(
            std::fs::File::create(p).with_context(|| format!("creating {}", p.display()))?,
        )),
        None => Box::new(std::io::BufWriter::new(std::io::stdout())),
    };
    let started = now_mono_ns();

    let mut child = None;
    if !cfg.cmd.is_empty() {
        // Watch ourselves only for the fork: the fork tracepoint then adds the child's tgid.
        let me = std::process::id() as i32;
        watch(&skel, me)?;
        let spawned = spawn_as_user(&cfg.cmd);
        let _ = skel.maps.watch_tgids.delete(&me.to_ne_bytes());
        let c = spawned?;
        watch(&skel, c.id() as i32)?; // idempotent safety net
        child = Some(c);
    }
    let mut watched = cfg.pids.clone();
    if let Some(c) = &child {
        watched.push(c.id() as i32);
    }
    let rd = |p: &str| {
        std::fs::read_to_string(p)
            .map(|s| s.trim().to_string())
            .ok()
    };
    let sched = match rd("/sys/kernel/sched_ext/state").as_deref() {
        Some("enabled") => format!(
            "sched_ext:{}",
            rd("/sys/kernel/sched_ext/root/ops").unwrap_or_default()
        ),
        _ => "stock-fair (EEVDF)".into(),
    };
    writeln!(
        out,
        "{}",
        json!({"schema": "aegis.taskwin/v2", "type": "header",
            "window_ns": cfg.window.as_nanos() as u64,
            "hist": {"unit": "us", "buckets": NR_BUCKETS,
                     "bucket_rule": "0: <1us; i>=1: [2^(i-1), 2^i) us; 23: >= 2^22 us"},
            "mode": if cfg.all { "all" } else { "pids" }, "watch_tgids": watched,
            "kernel": crate::loader::running_kernel(), "scheduler": sched,
            "cmd": cfg.cmd, "started_ns": started})
    )?;

    let records = Rc::new(RefCell::new(0u64));
    let sink = Rc::new(RefCell::new(out));
    let (r2, s2) = (records.clone(), sink.clone());
    let mut rbb = RingBufferBuilder::new();
    rbb.add(&skel.maps.tw_ringbuf, move |data: &[u8]| {
        if let Some(rec) = TaskwinRec::parse(data) {
            let _ = writeln!(s2.borrow_mut(), "{}", rec.json());
            *r2.borrow_mut() += 1;
        }
        0
    })?;
    let rb = rbb.build()?;

    let stop = Arc::new(AtomicBool::new(false));
    {
        let s = stop.clone();
        ctrlc::set_handler(move || s.store(true, Ordering::SeqCst)).context("signal handler")?;
    }
    let t0 = Instant::now();
    let mut child_status = None;
    while !stop.load(Ordering::SeqCst) && t0.elapsed() < cfg.duration {
        rb.poll(Duration::from_millis(100))?;
        if let Some(c) = child.as_mut()
            && let Some(st) = c.try_wait()?
        {
            child_status = Some(st);
            break;
        }
    }
    // Let the exit records of the last threads arrive, then drain.
    std::thread::sleep(Duration::from_millis(50));
    rb.consume()?;
    if let Some(c) = child.as_mut()
        && child_status.is_none()
    {
        let _ = c.kill();
        child_status = c.wait().ok();
    }
    let mut totals = [0u64; COUNTER_NAMES.len()];
    for (i, t) in totals.iter_mut().enumerate() {
        let key = (i as u32).to_ne_bytes();
        if let Some(v) = skel.maps.tw_counters.lookup_percpu(&key, MapFlags::ANY)? {
            *t = v
                .iter()
                .map(|b| u64::from_ne_bytes(b[..8].try_into().unwrap()))
                .sum();
        }
    }
    let counters: serde_json::Map<String, serde_json::Value> = COUNTER_NAMES
        .iter()
        .zip(totals)
        .map(|(n, v)| (n.to_string(), json!(v)))
        .collect();
    let n = *records.borrow();
    writeln!(
        sink.borrow_mut(),
        "{}",
        json!({"type": "end", "records": n, "lost": totals[2], "untracked_children": totals[5], "counters": counters,
            "ringbuf_bytes": 4 * 1024 * 1024, "prog_stats": prog_stats(&skel), "duration_ns": now_mono_ns() - started,
            "cmd_exit": child_status.map(|s| s.code())})
    )?;
    sink.borrow_mut().flush()?;
    eprintln!(
        "observe: {n} records, lost={} storage_fail={} events={} fork_watch={}",
        totals[2], totals[3], totals[0], totals[4]
    );
    if totals[2] > 0 {
        eprintln!(
            "observe: WARNING: {} records lost (ring buffer full)",
            totals[2]
        );
    }
    drop(rb);
    drop(skel);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_layout_matches_c() {
        // 3*8 + 2*4 + 16 + 2*4 + 4*8 + 6*4 + 3 * (4 + 24*4 + 4 pad + 8 + 8)
        assert_eq!(std::mem::size_of::<TwHist>(), 4 + 24 * 4 + 4 + 8 + 8);
        assert_eq!(
            std::mem::size_of::<TaskwinRec>(),
            24 + 8 + 16 + 8 + 32 + 24 + 3 * 120 + 6 * 4 + 7 * 8 + 8 + 8 + 3 * 8 + 3 * 8 + 8
        );
    }

    #[test]
    fn parse_and_json_roundtrip() {
        let mut r: TaskwinRec = unsafe { std::mem::zeroed() };
        r.pid = 42;
        r.tgid = 41;
        r.comm[..5].copy_from_slice(b"synth");
        r.reason = 1;
        r.bursts.b[3] = 7;
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&r as *const TaskwinRec).cast::<u8>(),
                std::mem::size_of::<TaskwinRec>(),
            )
        };
        let j = TaskwinRec::parse(bytes).unwrap().json();
        assert_eq!(j["pid"], 42);
        assert_eq!(j["comm"], "synth");
        assert_eq!(j["reason"], "exit");
        assert_eq!(j["bursts"]["hist"][3], 7);
        assert!(TaskwinRec::parse(&bytes[..10]).is_none());
    }

    #[test]
    fn config_validation() {
        let base = ObserveConfig {
            window: Duration::from_millis(100),
            duration: Duration::from_secs(10),
            pids: vec![],
            all: false,
            output: None,
            cmd: vec![],
        };
        assert!(base.validate().is_err());
        let ok = ObserveConfig {
            pids: vec![1],
            ..base
        };
        assert!(ok.validate().is_ok());
    }
}

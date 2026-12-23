//! `aegis-sched eevdf-tune` (TUNE-01, docs/tune/TUNE-01.md): Aegis's classifier driving the stock fair
//! class (EEVDF), with no sched_ext scheduler loaded.
//!
//! The Phase 02 observer (`observe.bpf.c`, tp_btf only) classifies every task each window. On a
//! class held for `--stable` windows in a row, the task gets a fair-class policy through
//! sched_setattr(2):
//! - `interactive` / `sleepy_or_io_like`: SCHED_OTHER with a short slice request
//!   (`sched_runtime`, honoured by EEVDF since 6.12). That gives an earlier virtual deadline,
//!   and a waking task with a shorter slice may preempt.
//! - `cpu_bound`: SCHED_BATCH. EEVDF does not let it preempt on wakeup, and it keeps the default
//!   slice.
//! - `mixed` / `unknown`: the task's original attributes.
//!
//! Only SCHED_OTHER / SCHED_BATCH user tasks are touched, never RT, DL, IDLE or kernel threads,
//! and never our own process. The task's nice value is kept. Every changed task gets its original
//! attributes back on exit (end of `--duration`, SIGINT/SIGTERM, or CMD exit).

use crate::bpf_observe::*;
use crate::observe::{CLASS_NAMES, TaskwinRec, now_mono_ns, spawn_as_user};
use anyhow::{Context, Result, bail, ensure};
use libbpf_rs::skel::{OpenSkel, Skel, SkelBuilder};
use libbpf_rs::{MapCore, MapFlags, RingBufferBuilder};
use serde_json::json;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::mem::MaybeUninit;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SCHED_OTHER: u32 = 0;
const SCHED_BATCH: u32 = 3;
const CLS_UNKNOWN: u32 = 0;
const CLS_INTERACTIVE: u32 = 1;
const CLS_CPU_BOUND: u32 = 2;
const CLS_SLEEPY: u32 = 3;

pub struct TuneConfig {
    pub window: Duration,
    pub duration: Duration,
    pub pids: Vec<i32>,
    pub all: bool,
    pub stable: u32,
    pub lat_slice: Duration,
    pub batch: bool,
    pub dry_run: bool,
    pub log: Option<PathBuf>,
    /// Stop (and restore) when this file appears: lets an unprivileged campaign script end a
    /// root tune process without a signal.
    pub stop_file: Option<PathBuf>,
    pub cmd: Vec<String>,
}

/// struct sched_attr (include/uapi/linux/sched/types.h), SCHED_ATTR_SIZE_VER1.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct SchedAttr {
    size: u32,
    policy: u32,
    flags: u64,
    nice: i32,
    priority: u32,
    runtime: u64,
    deadline: u64,
    period: u64,
    util_min: u32,
    util_max: u32,
}

fn getattr(tid: i32) -> Option<SchedAttr> {
    let mut a = SchedAttr::default();
    // SAFETY: a is a valid, writable sched_attr of the size passed.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_sched_getattr,
            tid,
            &mut a as *mut SchedAttr,
            std::mem::size_of::<SchedAttr>() as u32,
            0u32,
        )
    };
    (rc == 0).then_some(a)
}

fn setattr(tid: i32, a: &SchedAttr) -> bool {
    let mut a = *a;
    a.size = std::mem::size_of::<SchedAttr>() as u32;
    a.flags = 0;
    // SAFETY: a is a valid sched_attr; the kernel copies it.
    unsafe { libc::syscall(libc::SYS_sched_setattr, tid, &a as *const SchedAttr, 0u32) == 0 }
}

/// Kernel threads have an empty /proc/PID/task/TID/cmdline. Our own process is never touched.
fn eligible(tgid: i32, tid: i32, me: i32) -> bool {
    if tgid == me {
        return false;
    }
    std::fs::read(format!("/proc/{tgid}/task/{tid}/cmdline"))
        .map(|c| !c.is_empty())
        .unwrap_or(false)
}

#[derive(Default)]
struct TaskState {
    orig: Option<SchedAttr>,
    last_cls: u32,
    streak: u32,
    applied: Option<u32>,
}

struct Tuner {
    cfg_lat_ns: u64,
    batch: bool,
    stable: u32,
    dry_run: bool,
    me: i32,
    tasks: HashMap<i32, TaskState>,
    applied: u64,
    restored: u64,
    failed: u64,
    skipped: u64,
}

impl Tuner {
    /// Target attributes for a class, from the task's original ones.
    fn target(&self, cls: u32, orig: &SchedAttr) -> SchedAttr {
        let mut t = *orig;
        match cls {
            CLS_INTERACTIVE | CLS_SLEEPY => {
                t.policy = SCHED_OTHER;
                t.runtime = self.cfg_lat_ns;
            }
            CLS_CPU_BOUND if self.batch => {
                t.policy = SCHED_BATCH;
                t.runtime = 0;
            }
            _ => {}
        }
        t
    }

    fn on_window(&mut self, rec: &TaskwinRec, log: &mut Option<Box<dyn Write>>) {
        let (tid, tgid, cls) = (rec.pid, rec.tgid, rec.cls);
        if rec.reason == 1 {
            // task exit: forget it
            self.tasks.remove(&tid);
            return;
        }
        let mut st = self.tasks.remove(&tid).unwrap_or_default();
        self.step(&mut st, tid, tgid, cls, rec, log);
        self.tasks.insert(tid, st);
    }

    fn step(
        &mut self,
        st: &mut TaskState,
        tid: i32,
        tgid: i32,
        cls: u32,
        rec: &TaskwinRec,
        log: &mut Option<Box<dyn Write>>,
    ) {
        if cls == st.last_cls {
            st.streak = st.streak.saturating_add(1);
        } else {
            st.last_cls = cls;
            st.streak = 1;
        }
        let want = if cls == CLS_UNKNOWN { None } else { Some(cls) };
        if st.streak < self.stable || st.applied == want {
            return;
        }
        if st.orig.is_none() {
            if !eligible(tgid, tid, self.me) {
                self.skipped += 1;
                st.applied = want; // do not look again until the class changes
                return;
            }
            match getattr(tid) {
                Some(a) if a.policy == SCHED_OTHER || a.policy == SCHED_BATCH => st.orig = Some(a),
                _ => {
                    self.skipped += 1;
                    st.applied = want;
                    return;
                }
            }
        }
        let orig = st.orig.unwrap();
        let tgt = match want {
            Some(c) => self.target(c, &orig),
            None => orig,
        };
        let ok = self.dry_run || setattr(tid, &tgt);
        st.applied = want;
        if ok {
            self.applied += 1;
        } else {
            self.failed += 1;
        }
        if let Some(w) = log.as_mut() {
            let _ = writeln!(
                w,
                "{}",
                json!({"t_ns": now_mono_ns(), "tid": tid, "tgid": tgid,
                    "comm": String::from_utf8_lossy(&rec.comm).trim_end_matches('\0'),
                    "class": CLASS_NAMES.get(cls as usize).unwrap_or(&"?"),
                    "policy": tgt.policy, "runtime_ns": tgt.runtime, "nice": tgt.nice, "ok": ok})
            );
        }
    }

    /// Put every changed task back to its original attributes.
    fn restore_all(&mut self) {
        for (&tid, st) in &self.tasks {
            if let (Some(o), Some(_)) = (st.orig, st.applied)
                && (self.dry_run || setattr(tid, &o))
            {
                self.restored += 1;
            }
        }
    }
}

pub fn run(cfg: &TuneConfig) -> Result<()> {
    ensure!(
        (1..=60_000).contains(&cfg.window.as_millis()),
        "--window-ms out of range [1, 60000]"
    );
    ensure!(
        (1..=86_400).contains(&cfg.duration.as_secs()),
        "--duration out of range [1, 86400]"
    );
    ensure!(
        (1..=20).contains(&cfg.stable),
        "--stable out of range [1, 20]"
    );
    let lat_us = cfg.lat_slice.as_micros();
    ensure!(
        (100..=100_000).contains(&lat_us),
        "--lat-slice-us out of range [100, 100000]"
    );
    ensure!(
        cfg.all || !cfg.pids.is_empty() || !cfg.cmd.is_empty(),
        "tune needs --all, --pid or a CMD"
    );
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        bail!(
            "tune needs root (BPF tracing, sched_setattr on other users' tasks): run it with sudo"
        );
    }
    let state = std::fs::read_to_string("/sys/kernel/sched_ext/state").unwrap_or_default();
    ensure!(
        state.trim() != "enabled",
        "a sched_ext scheduler is loaded: tune drives the fair class only"
    );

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
        "struct taskwin_rec size mismatch (taskwin.h / observe.rs out of sync)"
    );
    ro.tw_window_ns = cfg.window.as_nanos() as u64;
    ro.watch_all = cfg.all;
    let mut skel = open.load().context("loading observer (BPF verifier)")?;
    let one = 1u8.to_ne_bytes();
    for &p in &cfg.pids {
        skel.maps
            .watch_tgids
            .update(&p.to_ne_bytes(), &one, MapFlags::ANY)
            .with_context(|| format!("watching pid {p}"))?;
    }
    skel.attach().context("attaching tracepoints")?;

    let me = std::process::id() as i32;
    let mut child = None;
    if !cfg.cmd.is_empty() {
        skel.maps
            .watch_tgids
            .update(&me.to_ne_bytes(), &one, MapFlags::ANY)?;
        let spawned = spawn_as_user(&cfg.cmd);
        let _ = skel.maps.watch_tgids.delete(&me.to_ne_bytes());
        let c = spawned?;
        skel.maps
            .watch_tgids
            .update(&(c.id() as i32).to_ne_bytes(), &one, MapFlags::ANY)?;
        child = Some(c);
    }

    let log: Option<Box<dyn Write>> = match &cfg.log {
        Some(p) => Some(Box::new(std::io::BufWriter::new(
            std::fs::File::create(p).with_context(|| format!("creating {}", p.display()))?,
        ))),
        None => None,
    };
    let tuner = Rc::new(RefCell::new(Tuner {
        cfg_lat_ns: cfg.lat_slice.as_nanos() as u64,
        batch: cfg.batch,
        stable: cfg.stable,
        dry_run: cfg.dry_run,
        me,
        tasks: HashMap::new(),
        applied: 0,
        restored: 0,
        failed: 0,
        skipped: 0,
    }));
    let log = Rc::new(RefCell::new(log));
    let (t2, l2) = (tuner.clone(), log.clone());
    let mut rbb = RingBufferBuilder::new();
    rbb.add(&skel.maps.tw_ringbuf, move |data: &[u8]| {
        if let Some(rec) = TaskwinRec::parse(data) {
            t2.borrow_mut().on_window(&rec, &mut l2.borrow_mut());
        }
        0
    })?;
    let rb = rbb.build()?;

    let stop = Arc::new(AtomicBool::new(false));
    {
        let s = stop.clone();
        ctrlc::set_handler(move || s.store(true, Ordering::SeqCst)).context("signal handler")?;
    }
    eprintln!(
        "aegis-sched eevdf-tune: {} window {} ms, stable {}, lat slice {} us, cpu_bound -> {}{}",
        if cfg.all {
            "all tasks,"
        } else {
            "watched tasks,"
        },
        cfg.window.as_millis(),
        cfg.stable,
        lat_us,
        if cfg.batch {
            "SCHED_BATCH"
        } else {
            "unchanged"
        },
        if cfg.dry_run { " (dry run)" } else { "" }
    );
    let t0 = Instant::now();
    let mut child_status = None;
    let mut res = Ok(());
    while !stop.load(Ordering::SeqCst) && t0.elapsed() < cfg.duration {
        if cfg.stop_file.as_ref().is_some_and(|f| f.exists()) {
            break;
        }
        if let Err(e) = rb.poll(Duration::from_millis(100)) {
            res = Err(e.into());
            break;
        }
        if let Some(c) = child.as_mut()
            && let Some(st) = c.try_wait()?
        {
            child_status = Some(st);
            break;
        }
    }
    let _ = rb.consume();
    drop(rb);
    let mut t = tuner.borrow_mut();
    t.restore_all();
    if let Some(c) = child.as_mut()
        && child_status.is_none()
    {
        let _ = c.kill();
        child_status = c.wait().ok();
    }
    if let Some(w) = log.borrow_mut().as_mut() {
        let _ = w.flush();
    }
    println!(
        "{}",
        json!({"schema": "aegis.tune/v1", "applied": t.applied, "restored": t.restored,
            "failed": t.failed, "skipped": t.skipped, "tracked": t.tasks.len(),
            "duration_ns": t0.elapsed().as_nanos() as u64, "dry_run": cfg.dry_run,
            "cmd_exit": child_status.map(|s| s.code())})
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tuner() -> Tuner {
        Tuner {
            cfg_lat_ns: 500_000,
            batch: true,
            stable: 2,
            dry_run: true,
            me: 1,
            tasks: HashMap::new(),
            applied: 0,
            restored: 0,
            failed: 0,
            skipped: 0,
        }
    }

    #[test]
    fn targets_keep_nice_and_map_classes() {
        let t = tuner();
        let orig = SchedAttr {
            policy: SCHED_OTHER,
            nice: 5,
            ..Default::default()
        };
        let i = t.target(CLS_INTERACTIVE, &orig);
        assert_eq!((i.policy, i.runtime, i.nice), (SCHED_OTHER, 500_000, 5));
        let c = t.target(CLS_CPU_BOUND, &orig);
        assert_eq!((c.policy, c.runtime, c.nice), (SCHED_BATCH, 0, 5));
        assert_eq!(t.target(4, &orig), orig); // mixed: original
    }

    #[test]
    fn attr_struct_is_ver1_size() {
        assert_eq!(std::mem::size_of::<SchedAttr>(), 56);
    }
}

//! scx-textbook: classic CPU scheduling policies on sched_ext (Phase 35, docs/phase-35.md).
//!
//!   sudo scx-textbook --policy fifo|rr|mlfq|lottery|stride|cfs|o1|bfs|sjf [--slice-us 10000]
//!                     [--duration 900] [--dry-run]
//!
//! Partial mode only (SCX_OPS_SWITCH_PARTIAL, checked against the running kernel's BTF before
//! load and through /sys/kernel/sched_ext after attach): only SCHED_EXT tasks (`chrt -e 0`) are
//! scheduled by it. Stops on SIGINT/SIGTERM, at --duration, or when the kernel ejects it, and
//! prints one JSON line with the counters and the exit reason.

#[path = "../btf.rs"]
#[allow(dead_code)]
mod btf;
#[path = "../sysfs.rs"]
#[allow(dead_code)]
mod sysfs;

#[allow(
    clippy::all,
    dead_code,
    non_snake_case,
    non_camel_case_types,
    unused_imports
)]
mod bpf {
    include!(concat!(env!("OUT_DIR"), "/textbook.skel.rs"));
}
#[allow(dead_code)]
mod scx_enums {
    include!(concat!(env!("OUT_DIR"), "/textbook_enums.rs"));
}

use anyhow::{Context, Result, bail, ensure};
use bpf::*;
use clap::Parser;
use libbpf_rs::skel::{OpenSkel, SkelBuilder};
use std::mem::MaybeUninit;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const POLICIES: &[&str] = &[
    "fifo", "rr", "mlfq", "lottery", "stride", "cfs", "o1", "bfs", "sjf",
];
const OPS_NAME: &str = "textbook";

#[derive(Parser)]
#[command(about = "Classic CPU scheduling policies on sched_ext (partial mode)")]
struct Args {
    /// fifo, rr, mlfq, lottery, stride, cfs, o1, bfs or sjf
    #[arg(long)]
    policy: String,
    /// quantum for rr, lottery and stride (µs)
    #[arg(long, default_value_t = 10_000)]
    slice_us: u64,
    /// MLFQ priority boost period (ms)
    #[arg(long, default_value_t = 1000)]
    boost_ms: u64,
    /// stop after this many seconds (0 = until signal)
    #[arg(long, default_value_t = 900)]
    duration: u64,
    /// open and configure, print the plan, load nothing
    #[arg(long)]
    dry_run: bool,
}

fn c_str(b: &[i8]) -> String {
    let u: Vec<u8> = b
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&u).into_owned()
}

fn main() -> Result<()> {
    let a = Args::parse();
    let pol = POLICIES
        .iter()
        .position(|p| *p == a.policy)
        .with_context(|| format!("unknown policy {:?} (one of {POLICIES:?})", a.policy))?;
    ensure!(
        (100..=1_000_000).contains(&a.slice_us),
        "--slice-us out of 100..1000000"
    );
    ensure!(
        (10..=60_000).contains(&a.boost_ms),
        "--boost-ms out of 10..60000"
    );
    let nr_cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1) as u32;
    let possible = libbpf_rs::num_possible_cpus().context("possible CPUs")? as u32;
    ensure!(possible <= 512, "more than 512 possible CPUs");
    // CFS scales its tunables by 1 + ilog2(min(ncpus, 8)) (SCHED_TUNABLESCALING_LOG)
    let factor = 1 + (nr_cpus.clamp(1, 8)).ilog2() as u64;

    let kbtf = btf::vmlinux()?;
    let partial = btf::enum_value(&kbtf, "scx_ops_flags", "SCX_OPS_SWITCH_PARTIAL")
        .context("SCX_OPS_SWITCH_PARTIAL unavailable: refusing (would mean switch-all)")?;
    ensure!(
        partial != 0,
        "SCX_OPS_SWITCH_PARTIAL resolved to 0: refusing"
    );

    let mut obj = MaybeUninit::uninit();
    let mut skel = TextbookSkelBuilder::default()
        .open(&mut obj)
        .context("opening BPF object")?;
    let rodata = skel.maps.rodata_data.as_mut().context("no .rodata")?;
    ensure!(
        rodata.compiled_switch_partial == partial,
        "SCX_OPS_SWITCH_PARTIAL compiled as {:#x}, running kernel has {:#x}: rebuild",
        rodata.compiled_switch_partial,
        partial
    );
    scx_enums::apply_scx_enums(
        rodata,
        &|ty, name, used| match btf::enum_value(&kbtf, ty, name) {
            Ok(v) => Ok(v),
            Err(e) if used => Err(e.context(format!("{name} is used by the BPF scheduler"))),
            Err(_) => Ok(0),
        },
    )?;
    rodata.policy = pol as u32;
    rodata.slice_ns = a.slice_us * 1000;
    rodata.boost_ns = a.boost_ms * 1_000_000;
    rodata.nr_cpus_rd = possible;
    rodata.cfs_latency_ns = 6_000_000 * factor;
    rodata.cfs_min_gran_ns = 750_000 * factor;
    rodata.cfs_wakeup_gran_ns = 1_000_000 * factor;

    let ops = skel.struct_ops.textbook_ops_mut();
    ops.flags = partial;
    ensure!(ops.flags & partial != 0, "ops.flags lacks SWITCH_PARTIAL");
    ensure!(c_str(&ops.name) == OPS_NAME, "unexpected ops name");
    let plan = serde_json::json!({"kind":"scx-textbook-plan","policy":a.policy,"slice_us":a.slice_us,
        "boost_ms":a.boost_ms,"nr_cpus":nr_cpus,"cfs_factor":factor,"flags":ops.flags,"partial":true});
    if a.dry_run {
        println!("{plan}");
        return Ok(());
    }

    let sysfs = sysfs::ScxSysfs::default();
    ensure!(sysfs.available(), "sched_ext not available");
    ensure!(
        sysfs.state() == "disabled",
        "another sched_ext scheduler is active: {}",
        sysfs.state()
    );
    let stop = Arc::new(AtomicBool::new(false));
    {
        let s = stop.clone();
        ctrlc::set_handler(move || s.store(true, Ordering::SeqCst)).context("signal handler")?;
    }
    let mut skel = skel
        .load()
        .context("loading BPF scheduler (verifier log above)")?;
    let link = skel
        .maps
        .textbook_ops
        .attach_struct_ops()
        .context("attaching struct_ops")?;
    let snap = sysfs.snapshot();
    if snap.switch_all != Some(false)
        || snap.ops.as_deref() != Some(OPS_NAME)
        || snap.state != "enabled"
    {
        drop(link);
        bail!("post-attach check failed (detached): {snap:?}");
    }
    eprintln!("scx-textbook: {} enabled (partial)", a.policy);
    let t0 = Instant::now();
    let mut why = "duration";
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if stop.load(Ordering::SeqCst) {
            why = "signal";
            break;
        }
        let d = skel.maps.data_data.as_ref().context("no .data")?;
        let kind = unsafe { std::ptr::read_volatile(&d.uei.kind) };
        if kind != 0 {
            why = "ejected";
            break;
        }
        if a.duration > 0 && t0.elapsed().as_secs() >= a.duration {
            break;
        }
    }
    drop(link);
    sysfs.wait_state("disabled", Duration::from_secs(5));
    let b = skel.maps.bss_data.as_ref().context("no .bss")?;
    let d = skel.maps.data_data.as_ref().context("no .data")?;
    let uei = unsafe { std::ptr::read_volatile(&d.uei) };
    let out = serde_json::json!({"kind":"scx-textbook","policy":a.policy,"stop":why,
        "elapsed_s":(t0.elapsed().as_secs_f64()*10.0).round()/10.0,
        "dispatch":b.nr_dispatch,"direct":b.nr_direct,"preempt":b.nr_preempt,"lottery_miss":b.nr_lottery_miss,
        "exit":{"kind":uei.kind,"kind_name":btf::enum_name(&kbtf,"scx_exit_kind",uei.kind as u64),
                "reason":c_str(&uei.reason),"msg":c_str(&uei.msg)},
        "final_state":sysfs.state()});
    println!("{out}");
    std::fs::create_dir_all("/run/scx-textbook").ok();
    std::fs::write("/run/scx-textbook/last.json", out.to_string()).ok();
    if why == "ejected" {
        bail!("ejected by the kernel: {}", c_str(&uei.msg));
    }
    Ok(())
}

//! Phase 32: export of the classifier's per-task classes (ADR 0009) for policies outside the
//! CPU scheduler (cgroups daemon, qdisc marker, ...).
//!
//! The BPF side keeps `aegis_classes` (tid -> [`ClsRec`]) up to date on class changes and task
//! exits only (`taskwin.bpf.h`, `tw_export_classes`). The loader pins it at [`PIN_PATH`] for BPF
//! consumers and, every stats interval, writes a JSON snapshot (`classes.json`, per task and per
//! cgroup) for unprivileged consumers. The pin is removed when the scheduler stops.

use anyhow::{Context, Result};
use libbpf_rs::{MapCore, MapFlags};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const PIN_DIR: &str = "/sys/fs/bpf/aegis";
pub const PIN_PATH: &str = "/sys/fs/bpf/aegis/classes";
pub const JSON_NAME: &str = "classes.json";

/// Mirror of `struct tw_cls_rec` (scheduler/bpf/taskwin.h).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClsRec {
    pub tgid: u32,
    pub cls: u32,
    pub cgid: u64,
    pub since_ns: u64,
}

impl ClsRec {
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 24 {
            return None;
        }
        Some(Self {
            tgid: u32::from_ne_bytes(b[0..4].try_into().ok()?),
            cls: u32::from_ne_bytes(b[4..8].try_into().ok()?),
            cgid: u64::from_ne_bytes(b[8..16].try_into().ok()?),
            since_ns: u64::from_ne_bytes(b[16..24].try_into().ok()?),
        })
    }
}

pub fn class_name(c: u32) -> &'static str {
    match c {
        1 => "interactive",
        2 => "cpu_bound",
        3 => "sleepy_io",
        4 => "mixed",
        _ => "unknown",
    }
}

/// Removes the pin on drop (every exit path of the loader).
pub struct Pin {
    path: PathBuf,
}

impl Pin {
    pub fn create(map: &mut libbpf_rs::MapMut<'_>) -> Result<Self> {
        fs::create_dir_all(PIN_DIR)
            .with_context(|| format!("create {PIN_DIR} (bpffs mounted?)"))?;
        // A stale pin from a killed loader would make pinning fail.
        let _ = fs::remove_file(PIN_PATH);
        map.pin(PIN_PATH)
            .with_context(|| format!("pin class map at {PIN_PATH}"))?;
        Ok(Self {
            path: PathBuf::from(PIN_PATH),
        })
    }
}

impl Drop for Pin {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(PIN_DIR);
    }
}

#[derive(Serialize, Debug, PartialEq)]
pub struct TaskEntry {
    pub tid: u32,
    pub tgid: u32,
    pub class: &'static str,
    pub cgid: u64,
    /// Time since the last class change (ms).
    pub age_ms: u64,
}

#[derive(Serialize, Debug, Default, PartialEq)]
pub struct CgroupEntry {
    pub cgid: u64,
    /// cgroup v2 path (from /proc/<tid>/cgroup of one member), "" if it vanished.
    pub path: String,
    pub interactive: u32,
    pub cpu_bound: u32,
    pub sleepy_io: u32,
    pub mixed: u32,
}

#[derive(Serialize, Debug)]
pub struct Snapshot {
    pub schema: &'static str,
    pub unix_s: f64,
    pub tasks: Vec<TaskEntry>,
    pub cgroups: Vec<CgroupEntry>,
}

fn monotonic_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // CLOCK_MONOTONIC is the clock of bpf_ktime_get_ns().
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

fn cgroup_path(proc_root: &Path, tid: u32) -> String {
    fs::read_to_string(proc_root.join(tid.to_string()).join("cgroup"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("0::").map(str::to_string))
        })
        .unwrap_or_default()
}

/// Builds a snapshot from (tid, record) pairs; pure except for the /proc path lookups.
pub fn build(recs: &[(u32, ClsRec)], now_ns: u64, unix_s: f64, proc_root: &Path) -> Snapshot {
    let mut tasks = Vec::with_capacity(recs.len());
    let mut cg: BTreeMap<u64, CgroupEntry> = BTreeMap::new();
    for &(tid, r) in recs {
        tasks.push(TaskEntry {
            tid,
            tgid: r.tgid,
            class: class_name(r.cls),
            cgid: r.cgid,
            age_ms: now_ns.saturating_sub(r.since_ns) / 1_000_000,
        });
        let e = cg.entry(r.cgid).or_insert_with(|| CgroupEntry {
            cgid: r.cgid,
            ..Default::default()
        });
        if e.path.is_empty() {
            // first member with a readable /proc entry names the cgroup
            e.path = cgroup_path(proc_root, tid);
        }
        match r.cls {
            1 => e.interactive += 1,
            2 => e.cpu_bound += 1,
            3 => e.sleepy_io += 1,
            4 => e.mixed += 1,
            _ => {}
        }
    }
    tasks.sort_by_key(|t| t.tid);
    Snapshot {
        schema: "aegis.classes/v1",
        unix_s,
        tasks,
        cgroups: cg.into_values().collect(),
    }
}

/// Reads the whole map and writes `classes.json` atomically in `run_dir`. Returns the entry count.
pub fn dump<M: MapCore>(map: &M, run_dir: &Path) -> Result<usize> {
    let mut recs = Vec::new();
    for k in map.keys() {
        if k.len() != 4 {
            continue;
        }
        // An entry can be deleted between keys() and lookup() (task exit): skip it.
        if let Some(v) = map.lookup(&k, MapFlags::ANY)?
            && let Some(r) = ClsRec::from_bytes(&v)
        {
            recs.push((u32::from_ne_bytes(k[..4].try_into().unwrap()), r));
        }
    }
    let unix_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let snap = build(&recs, monotonic_ns(), unix_s, Path::new("/proc"));
    let tmp = run_dir.join("classes.json.tmp");
    fs::write(&tmp, serde_json::to_vec(&snap)?)?;
    fs::rename(&tmp, run_dir.join(JSON_NAME))?;
    Ok(recs.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_layout_round_trips() {
        let r = ClsRec {
            tgid: 7,
            cls: 2,
            cgid: 1234,
            since_ns: 99,
        };
        let mut b = Vec::new();
        b.extend_from_slice(&r.tgid.to_ne_bytes());
        b.extend_from_slice(&r.cls.to_ne_bytes());
        b.extend_from_slice(&r.cgid.to_ne_bytes());
        b.extend_from_slice(&r.since_ns.to_ne_bytes());
        assert_eq!(std::mem::size_of::<ClsRec>(), 24);
        assert_eq!(ClsRec::from_bytes(&b), Some(r));
        assert_eq!(ClsRec::from_bytes(&b[..20]), None);
    }

    #[test]
    fn snapshot_groups_tasks_by_cgroup() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("10")).unwrap();
        fs::write(dir.path().join("10/cgroup"), "0::/user.slice/app.scope\n").unwrap();
        let recs = [
            (
                11,
                ClsRec {
                    tgid: 10,
                    cls: 2,
                    cgid: 5,
                    since_ns: 0,
                },
            ),
            (
                10,
                ClsRec {
                    tgid: 10,
                    cls: 1,
                    cgid: 5,
                    since_ns: 1_000_000_000,
                },
            ),
            (
                20,
                ClsRec {
                    tgid: 20,
                    cls: 3,
                    cgid: 6,
                    since_ns: 0,
                },
            ),
        ];
        let s = build(&recs, 3_000_000_000, 1.0, dir.path());
        assert_eq!(
            s.tasks.iter().map(|t| t.tid).collect::<Vec<_>>(),
            vec![10, 11, 20]
        );
        assert_eq!(s.tasks[0].age_ms, 2000);
        assert_eq!(s.cgroups.len(), 2);
        // tid 11 has no /proc entry here: the path comes from tid 10; none for cgid 6
        assert_eq!(s.cgroups[0].cgid, 5);
        assert_eq!(s.cgroups[0].path, "/user.slice/app.scope");
        assert_eq!(s.cgroups[1].path, "");
        assert_eq!((s.cgroups[0].interactive, s.cgroups[0].cpu_bound), (1, 1));
        assert_eq!(s.cgroups[1].sleepy_io, 1);
    }
}

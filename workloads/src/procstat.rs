//! Read-only per-thread scheduling counters from procfs.
//!
//! - `/proc/<pid>/task/<tid>/schedstat`: `cpu_ns rq_wait_ns timeslices`
//!   (sum_exec_runtime, run_delay, pcount; needs CONFIG_SCHED_INFO).
//! - `/proc/<pid>/task/<tid>/status`: `Name`, `State`,
//!   `voluntary_ctxt_switches`, `nonvoluntary_ctxt_switches`.
//!
//! Threads can exit between listing and reading: every read returns `None`
//! in that case instead of failing.

use crate::json_str;
use std::fs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSample {
    pub tid: i32,
    pub comm: String,
    /// Single-letter state from `status` (R, S, D, T, Z, ...).
    pub state: char,
    pub cpu_ns: u64,
    pub rq_wait_ns: u64,
    pub timeslices: u64,
    pub vol_cs: u64,
    pub invol_cs: u64,
}

impl TaskSample {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"tid\":{},\"comm\":{},\"state\":\"{}\",\"cpu_ns\":{},\"rq_wait_ns\":{},\"timeslices\":{},\"vol_cs\":{},\"invol_cs\":{}}}",
            self.tid,
            json_str(&self.comm),
            self.state,
            self.cpu_ns,
            self.rq_wait_ns,
            self.timeslices,
            self.vol_cs,
            self.invol_cs
        )
    }
}

/// Parse `/proc/.../schedstat`: three unsigned integers.
pub fn parse_schedstat(s: &str) -> Option<(u64, u64, u64)> {
    let mut it = s.split_whitespace().map(|f| f.parse::<u64>());
    let a = it.next()?.ok()?;
    let b = it.next()?.ok()?;
    let c = it.next()?.ok()?;
    Some((a, b, c))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusInfo {
    pub name: String,
    pub state: char,
    pub vol_cs: u64,
    pub invol_cs: u64,
}

/// Parse the fields we need from `/proc/.../status`.
pub fn parse_status(s: &str) -> Option<StatusInfo> {
    let mut name = None;
    let mut state = None;
    let mut vol = None;
    let mut invol = None;
    for line in s.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let val = val.trim();
        match key {
            "Name" => name = Some(val.to_string()),
            "State" => state = val.chars().next(),
            "voluntary_ctxt_switches" => vol = val.parse().ok(),
            "nonvoluntary_ctxt_switches" => invol = val.parse().ok(),
            _ => {}
        }
    }
    Some(StatusInfo {
        name: name?,
        state: state?,
        vol_cs: vol?,
        invol_cs: invol?,
    })
}

/// Thread ids of `pid`, sorted. `None` if the process is gone.
pub fn list_tids(pid: i32) -> Option<Vec<i32>> {
    let rd = fs::read_dir(format!("/proc/{pid}/task")).ok()?;
    let mut v: Vec<i32> = rd
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    v.sort_unstable();
    Some(v)
}

/// Read one thread's counters. `None` if it vanished or the files are unreadable.
pub fn read_task(pid: i32, tid: i32) -> Option<TaskSample> {
    let base = format!("/proc/{pid}/task/{tid}");
    let (cpu_ns, rq_wait_ns, timeslices) =
        parse_schedstat(&fs::read_to_string(format!("{base}/schedstat")).ok()?)?;
    let st = parse_status(&fs::read_to_string(format!("{base}/status")).ok()?)?;
    Some(TaskSample {
        tid,
        comm: st.name,
        state: st.state,
        cpu_ns,
        rq_wait_ns,
        timeslices,
        vol_cs: st.vol_cs,
        invol_cs: st.invol_cs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedstat_parses() {
        assert_eq!(parse_schedstat("612170 0 1\n"), Some((612170, 0, 1)));
        assert_eq!(parse_schedstat("1 2"), None);
        assert_eq!(parse_schedstat("a b c"), None);
    }

    #[test]
    fn status_parses() {
        let s = "Name:\tsynth-cpu-0\nUmask:\t0022\nState:\tS (sleeping)\nTgid:\t1\n\
                 voluntary_ctxt_switches:\t12\nnonvoluntary_ctxt_switches:\t3\n";
        let st = parse_status(s).unwrap();
        assert_eq!(st.name, "synth-cpu-0");
        assert_eq!(st.state, 'S');
        assert_eq!((st.vol_cs, st.invol_cs), (12, 3));
        assert!(parse_status("Name:\tx\n").is_none());
    }

    #[test]
    fn reads_own_thread() {
        let pid = std::process::id() as i32;
        let tid = crate::gettid();
        assert!(list_tids(pid).unwrap().contains(&tid));
        let t = read_task(pid, tid).expect("own task readable");
        assert_eq!(t.state, 'R');
        assert!(read_task(pid, i32::MAX).is_none());
    }
}

//! Read-only views of sched_ext state: /sys/kernel/sched_ext and per-thread /proc census.
//! Roots are injectable so the parsers are unit-tested against fixtures.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

pub const SCHED_EXT_POLICY: i32 = 7;

#[derive(Debug, Clone)]
pub struct ScxSysfs {
    root: PathBuf,
}

impl Default for ScxSysfs {
    fn default() -> Self {
        Self::new("/sys/kernel/sched_ext")
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ScxSnapshot {
    pub state: String,
    pub ops: Option<String>,
    pub switch_all: Option<bool>,
    pub enable_seq: Option<u64>,
    pub nr_rejected: Option<u64>,
    pub events: Vec<(String, u64)>,
}

impl ScxSysfs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn read(&self, rel: &str) -> Option<String> {
        fs::read_to_string(self.root.join(rel))
            .ok()
            .map(|s| s.trim().to_string())
    }

    pub fn available(&self) -> bool {
        self.root.join("state").exists()
    }

    pub fn state(&self) -> String {
        self.read("state").unwrap_or_else(|| "unavailable".into())
    }

    pub fn ops(&self) -> Option<String> {
        self.read("root/ops")
    }

    pub fn switch_all(&self) -> Option<bool> {
        self.read("switch_all").map(|s| s != "0")
    }

    pub fn snapshot(&self) -> ScxSnapshot {
        ScxSnapshot {
            state: self.state(),
            ops: self.ops(),
            switch_all: self.switch_all(),
            enable_seq: self.read("enable_seq").and_then(|s| s.parse().ok()),
            nr_rejected: self.read("nr_rejected").and_then(|s| s.parse().ok()),
            events: self
                .read("root/events")
                .map(|t| parse_events(&t))
                .unwrap_or_default(),
        }
    }

    /// Poll until `state` equals `want` or `timeout` elapses.
    pub fn wait_state(&self, want: &str, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if self.state() == want {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// sched_ext refuses to enable with boot-time `isolcpus=` domain isolation (ext.c:8014).
pub fn cmdline_has_isolcpus(cmdline: &str) -> bool {
    cmdline
        .split_whitespace()
        .any(|w| w.starts_with("isolcpus="))
}

/// `/sys/kernel/sched_ext/<sched>/events`: lines "SCX_EV_NAME value".
pub fn parse_events(text: &str) -> Vec<(String, u64)> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            Some((it.next()?.to_string(), it.next()?.parse().ok()?))
        })
        .collect()
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Census {
    pub threads: u64,
    /// threads whose policy is SCHED_EXT
    pub sched_ext_policy: u64,
    /// threads currently run by the BPF scheduler (`ext.enabled: 1`)
    pub on_ext: u64,
    /// on_ext threads whose policy is NOT SCHED_EXT — must be 0 in partial mode
    pub violations: u64,
}

/// Parse `/proc/<pid>/task/<tid>/sched` -> (policy, ext.enabled).
pub fn parse_task_sched(text: &str) -> (Option<i32>, Option<bool>) {
    let mut policy = None;
    let mut ext = None;
    for l in text.lines() {
        let field = |l: &str| l.rsplit(':').next().map(|v| v.trim().to_string());
        if l.starts_with("policy ") {
            policy = field(l).and_then(|v| v.parse().ok());
        } else if l.starts_with("ext.enabled") {
            ext = field(l).map(|v| v == "1");
        }
    }
    (policy, ext)
}

pub fn census(proc_root: &Path) -> Census {
    let mut c = Census::default();
    let Ok(procs) = fs::read_dir(proc_root) else {
        return c;
    };
    for p in procs.flatten() {
        if !p
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let Ok(tasks) = fs::read_dir(p.path().join("task")) else {
            continue;
        };
        for t in tasks.flatten() {
            let Ok(text) = fs::read_to_string(t.path().join("sched")) else {
                continue;
            };
            let (policy, ext) = parse_task_sched(&text);
            c.threads += 1;
            let is_ext_policy = policy == Some(SCHED_EXT_POLICY);
            c.sched_ext_policy += is_ext_policy as u64;
            if ext == Some(true) {
                c.on_ext += 1;
                c.violations += !is_ext_policy as u64;
            }
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHED_EXT_TASK: &str = "wakeup-probe (1234, #threads: 1)\n\
        -------------------------------------------------------------------\n\
        se.exec_start                                :      12345.678901\n\
        policy                                       :                    7\n\
        prio                                         :                  120\n\
        ext.enabled                                  :                    1\n";

    fn write_task(root: &Path, pid: u32, tid: u32, text: &str) {
        let d = root
            .join(pid.to_string())
            .join("task")
            .join(tid.to_string());
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("sched"), text).unwrap();
    }

    #[test]
    fn parses_policy_and_ext() {
        assert_eq!(parse_task_sched(SCHED_EXT_TASK), (Some(7), Some(true)));
        assert_eq!(
            parse_task_sched("policy : 0\next.enabled : 0\n"),
            (Some(0), Some(false))
        );
        assert_eq!(parse_task_sched("garbage"), (None, None));
    }

    #[test]
    fn census_counts_and_flags_violations() {
        let d = tempfile::tempdir().unwrap();
        write_task(d.path(), 10, 10, SCHED_EXT_TASK);
        write_task(d.path(), 10, 11, "policy : 7\next.enabled : 0\n"); // SCHED_EXT, not (yet) on ext
        write_task(d.path(), 20, 20, "policy : 0\next.enabled : 0\n"); // fair
        write_task(d.path(), 30, 30, "policy : 0\next.enabled : 1\n"); // violation
        fs::create_dir_all(d.path().join("self")).unwrap(); // non-numeric ignored
        let c = census(d.path());
        assert_eq!(
            c,
            Census {
                threads: 4,
                sched_ext_policy: 2,
                on_ext: 2,
                violations: 1
            }
        );
    }

    #[test]
    fn sysfs_snapshot_from_fixture() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        fs::create_dir_all(r.join("root")).unwrap();
        for (f, v) in [
            ("state", "enabled\n"),
            ("switch_all", "0\n"),
            ("enable_seq", "3\n"),
            ("nr_rejected", "0\n"),
        ] {
            fs::write(r.join(f), v).unwrap();
        }
        fs::write(r.join("root/ops"), "aegis\n").unwrap();
        fs::write(
            r.join("root/events"),
            "SCX_EV_SELECT_CPU_FALLBACK 0\nSCX_EV_DISPATCH_KEEP_LAST 12\n",
        )
        .unwrap();
        let s = ScxSysfs::new(r).snapshot();
        assert_eq!(s.state, "enabled");
        assert_eq!(s.ops.as_deref(), Some("aegis"));
        assert_eq!(s.switch_all, Some(false));
        assert_eq!(s.enable_seq, Some(3));
        assert_eq!(s.events[1], ("SCX_EV_DISPATCH_KEEP_LAST".into(), 12));
        assert!(ScxSysfs::new(r).wait_state("enabled", std::time::Duration::from_millis(1)));
        assert!(!ScxSysfs::new(r).wait_state("disabled", std::time::Duration::from_millis(30)));
    }

    #[test]
    fn isolcpus_detection() {
        assert!(cmdline_has_isolcpus("root=/dev/x isolcpus=2-3 quiet"));
        assert!(!cmdline_has_isolcpus("root=/dev/x nohz_full=2-3"));
        assert!(!cmdline_has_isolcpus(
            &std::fs::read_to_string("/proc/cmdline").unwrap()
        ));
    }

    #[test]
    fn missing_sysfs_is_unavailable() {
        let s = ScxSysfs::new("/nonexistent/aegis");
        assert!(!s.available());
        assert_eq!(s.state(), "unavailable");
    }

    #[test]
    fn real_host_census_has_no_violation() {
        // Read-only on the real /proc; valid whatever scheduler state.
        let c = census(Path::new("/proc"));
        assert!(c.threads > 0);
        assert_eq!(c.violations, 0);
    }
}

/// SMT sibling of each CPU (index = CPU id), -1 if none, from
/// `<root>/cpuN/topology/thread_siblings_list` (e.g. "0,12" or "0-1"). Offline CPUs: -1.
pub fn smt_siblings(root: &Path) -> Vec<i32> {
    let mut n = 0usize;
    while root.join(format!("cpu{n}")).exists() {
        n += 1;
    }
    (0..n)
        .map(|cpu| {
            let list = std::fs::read_to_string(
                root.join(format!("cpu{cpu}/topology/thread_siblings_list")),
            )
            .unwrap_or_default();
            parse_cpu_list(list.trim())
                .into_iter()
                .find(|&c| c != cpu as i32)
                .unwrap_or(-1)
        })
        .collect()
}

/// Phase 17: CPU fill order for --pack: LLC by LLC, whole cores (both SMT threads) together.
/// Key (llc id, lowest CPU of the core, cpu); unknown LLC (-1) sorts last.
pub fn pack_order(smt: &[i32], llc: &[i32]) -> Vec<i32> {
    let mut v: Vec<i32> = (0..smt.len() as i32).collect();
    v.sort_by_key(|&c| {
        let l = llc.get(c as usize).copied().unwrap_or(-1);
        let s = smt[c as usize];
        let core = if s >= 0 { c.min(s) } else { c };
        (if l < 0 { i32::MAX } else { l }, core, c)
    });
    v
}

/// Phase 25: CPUs sorted by CPPC `acpi_cppc/highest_perf` (best first; ties: lower core first,
/// then lower CPU). Empty if any CPU lacks the file or all ranks are equal (no preferred cores).
pub fn prefcore_order(root: &Path, smt: &[i32]) -> Vec<i32> {
    let mut perf = Vec::with_capacity(smt.len());
    for cpu in 0..smt.len() {
        match std::fs::read_to_string(root.join(format!("cpu{cpu}/acpi_cppc/highest_perf")))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            Some(v) => perf.push(v),
            None => return Vec::new(),
        }
    }
    if perf.iter().all(|&p| p == perf[0]) {
        return Vec::new();
    }
    let mut v: Vec<i32> = (0..smt.len() as i32).collect();
    v.sort_by_key(|&c| {
        let s = smt[c as usize];
        let core = if s >= 0 { c.min(s) } else { c };
        (std::cmp::Reverse(perf[c as usize]), core, c)
    });
    v
}

/// L3 (LLC) id of each CPU from `<root>/cpuN/cache/index3/id`, -1 if unknown.
pub fn llc_ids(root: &Path, n: usize) -> Vec<i32> {
    (0..n)
        .map(|cpu| {
            std::fs::read_to_string(root.join(format!("cpu{cpu}/cache/index3/id")))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(-1)
        })
        .collect()
}

/// Phase 12 B: LLC group key per CPU = lowest CPU of `cpuN/cache/index3/shared_cpu_list`, -1 if
/// unknown. Used instead of `index3/id`, which is not reliable in guests (QEMU 11 with `-cpu host`
/// on AMD reported one id per vCPU while shared_cpu_list showed two 4-CPU L3s).
pub fn llc_groups(root: &Path, n: usize) -> Vec<i32> {
    (0..n)
        .map(|cpu| {
            std::fs::read_to_string(root.join(format!("cpu{cpu}/cache/index3/shared_cpu_list")))
                .ok()
                .and_then(|s| parse_cpu_list(s.trim()).into_iter().min())
                .unwrap_or(-1)
        })
        .collect()
}

/// Must match AEGIS_MAX_LLCS in scheduler/bpf/intf.h (one BATCH DSQ per LLC, Phase 12 B).
pub const AEGIS_MAX_LLCS: usize = 32;

/// Phase 12 B: dense LLC index per CPU (order of first appearance) and the number of LLCs.
/// CPUs whose LLC is unknown (-1) share index 0.
pub fn dense_llc_index(llc: &[i32]) -> (Vec<u32>, usize) {
    let mut seen: Vec<i32> = Vec::new();
    let idx = llc
        .iter()
        .map(|&l| {
            if l < 0 {
                return 0;
            }
            match seen.iter().position(|&x| x == l) {
                Some(i) => i as u32,
                None => {
                    seen.push(l);
                    (seen.len() - 1) as u32
                }
            }
        })
        .collect();
    (idx, seen.len().max(1))
}

/// "0,12" / "0-1" / "3" -> CPU ids.
pub fn parse_cpu_list(s: &str) -> Vec<i32> {
    let mut v = Vec::new();
    for part in s.split(',').filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.trim().parse::<i32>(), b.trim().parse::<i32>()) {
                    v.extend(a..=b);
                }
            }
            None => {
                if let Ok(a) = part.trim().parse() {
                    v.push(a);
                }
            }
        }
    }
    v
}

#[cfg(test)]
mod topo_tests {
    use super::*;

    #[test]
    fn llc_groups_from_shared_list() {
        let root = std::env::temp_dir().join(format!("aegis-llc-{}", std::process::id()));
        for (cpu, list) in [(0, "0-1"), (1, "0-1"), (2, "2,3"), (3, "2,3")] {
            let d = root.join(format!("cpu{cpu}/cache/index3"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("shared_cpu_list"), format!("{list}\n")).unwrap();
        }
        let g = llc_groups(&root, 5);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(g, vec![0, 0, 2, 2, -1]);
        assert_eq!(dense_llc_index(&g), (vec![0, 0, 1, 1, 0], 2));
    }

    #[test]
    fn dense_llc() {
        assert_eq!(dense_llc_index(&[5, 5, 9, 9, 5]), (vec![0, 0, 1, 1, 0], 2));
        assert_eq!(dense_llc_index(&[-1, -1]), (vec![0, 0], 1));
        assert_eq!(dense_llc_index(&[]), (vec![], 1));
        assert_eq!(dense_llc_index(&[3, -1, 7]), (vec![0, 0, 1], 2));
    }

    #[test]
    fn cpu_list_parsing() {
        assert_eq!(parse_cpu_list("0,12"), vec![0, 12]);
        assert_eq!(parse_cpu_list("0-1"), vec![0, 1]);
        assert_eq!(parse_cpu_list("7"), vec![7]);
        assert!(parse_cpu_list("").is_empty());
    }

    #[test]
    fn this_host_has_sibling_pairs() {
        let t = smt_siblings(Path::new("/sys/devices/system/cpu"));
        assert!(!t.is_empty());
        for (i, &s) in t.iter().enumerate() {
            if s >= 0 {
                assert_eq!(
                    t[s as usize], i as i32,
                    "sibling relation must be symmetric"
                );
            }
        }
    }

    #[test]
    fn pack_order_groups_cores_by_llc() {
        // 3900X-like: 4 CPUs/2 cores per LLC shown small: cpus 0,1 | 2,3 first threads, 4..7 siblings
        let smt = vec![4, 5, 6, 7, 0, 1, 2, 3];
        let llc = vec![0, 0, 1, 1, 0, 0, 1, 1];
        assert_eq!(pack_order(&smt, &llc), vec![0, 4, 1, 5, 2, 6, 3, 7]);
    }
}

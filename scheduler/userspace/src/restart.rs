//! Phase 20b: automatic restart after a kernel-requested unload (docs/phase-20b-vm.md).
//!
//! Aegis implements neither ops.cpu_online nor ops.cpu_offline, so on every CPU hotplug event
//! the kernel unloads it (kernel/sched/ext/ext.c handle_hotplug():
//! `scx_exit(sch, SCX_EXIT_UNREG_KERN, SCX_ECODE_ACT_RESTART | SCX_ECODE_RSN_HOTPLUG,
//! "cpu %d going %s, exiting scheduler")`). The same exit is reported when a hotplug happens
//! between open and attach (check_hotplug_seq()). The exit code layout is
//! `[63..48 SYS ACT][47..32 SYS RSN][31..0 USR]` (kernel/sched/ext/internal.h enum
//! scx_exit_code). Like scx_utils' `UserExitInfo::should_restart()`, the loader reloads the
//! scheduler when the ACT_RESTART bit is set and the exit kind is UNREG_BPF or UNREG_KERN.
//!
//! Pure logic only (decision, rate limit, record): the loop itself is in loader.rs.

use serde::Serialize;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Fallback values, used only when the running kernel's BTF lacks the enumerators (the loader
/// resolves them from BTF first). Same as kernel/sched/ext/internal.h on 7.2.11.
pub const ECODE_ACT_RESTART_DFL: u64 = 1 << 48;
pub const ECODE_RSN_HOTPLUG_DFL: u64 = 1 << 32;
pub const ECODE_RSN_CGROUP_OFFLINE_DFL: u64 = 2 << 32;
/// Rate-limit window of --restart-max.
pub const WINDOW: Duration = Duration::from_secs(60);

/// Exit code constants, as valued by the running kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Ecodes {
    pub act_restart: u64,
    pub rsn_hotplug: u64,
    pub rsn_cgroup_offline: u64,
}

impl Default for Ecodes {
    fn default() -> Self {
        Self {
            act_restart: ECODE_ACT_RESTART_DFL,
            rsn_hotplug: ECODE_RSN_HOTPLUG_DFL,
            rsn_cgroup_offline: ECODE_RSN_CGROUP_OFFLINE_DFL,
        }
    }
}

const SYS_RSN_MASK: u64 = 0xffff << 32;

impl Ecodes {
    /// True when the kernel (or the BPF side) asked user space to load the scheduler again.
    /// `kind_name` is the scx_exit_kind enumerator name of the exit (from the kernel BTF).
    pub fn should_restart(&self, kind_name: Option<&str>, exit_code: i64) -> bool {
        matches!(
            kind_name,
            Some("SCX_EXIT_UNREG_KERN" | "SCX_EXIT_UNREG_BPF")
        ) && self.act_restart != 0
            && (exit_code as u64) & self.act_restart != 0
    }

    /// Human-readable system reason of an exit code.
    pub fn reason(&self, exit_code: i64) -> &'static str {
        match (exit_code as u64) & SYS_RSN_MASK {
            0 => "none",
            r if r == self.rsn_hotplug => "hotplug",
            r if r == self.rsn_cgroup_offline => "cgroup_offline",
            _ => "other",
        }
    }
}

/// At most `max` restarts in any `window`.
#[derive(Debug)]
pub struct Limiter {
    max: u32,
    window: Duration,
    history: VecDeque<Instant>,
}

impl Limiter {
    pub fn new(max: u32, window: Duration) -> Self {
        Self {
            max,
            window,
            history: VecDeque::new(),
        }
    }

    /// Records a restart at `now` and returns true if it is within the budget.
    pub fn allow(&mut self, now: Instant) -> bool {
        while self
            .history
            .front()
            .is_some_and(|&t| now.duration_since(t) >= self.window)
        {
            self.history.pop_front();
        }
        if self.history.len() as u32 >= self.max {
            return false;
        }
        self.history.push_back(now);
        true
    }
}

/// One automatic restart, as recorded in stats.json (`restarts.events`).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Event {
    /// 1-based restart number
    pub n: u32,
    /// seconds since the loader's first attach when the unload was detected
    pub t_s: f64,
    pub exit_kind: Option<String>,
    /// exit code in hex (bits 48..63 action, 32..47 reason)
    pub exit_code: String,
    pub reason: &'static str,
    pub msg: String,
    /// lifetime of the instance that was unloaded (s)
    pub instance_s: f64,
    /// from detection of the unload to the new instance enabled (ms); None until it is
    pub downtime_ms: Option<f64>,
    /// load/attach attempts this restart needed (a hotplug during load makes one fail)
    pub attempts: u32,
    /// exact invariants that failed on the unloaded instance's counters
    pub invariant_failures: Vec<String>,
}

/// Restart history of the loader session (stats.json field `restarts`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub max_per_min: u32,
    pub count: u32,
    /// restarts refused by --restart-max (the loader stopped instead)
    pub refused: u32,
    pub total_downtime_ms: f64,
    pub max_downtime_ms: f64,
    pub events: Vec<Event>,
}

impl Status {
    pub fn new(enabled: bool, max_per_min: u32) -> Self {
        Self {
            enabled,
            max_per_min,
            ..Default::default()
        }
    }

    /// Records the downtime of the last restart once its instance is enabled.
    pub fn enabled_after(&mut self, downtime: Duration, attempts: u32) {
        if let Some(e) = self.events.last_mut() {
            let ms = downtime.as_secs_f64() * 1e3;
            e.downtime_ms = Some(ms);
            e.attempts = attempts;
            self.total_downtime_ms += ms;
            self.max_downtime_ms = self.max_downtime_ms.max(ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOTPLUG: i64 = ((1u64 << 48) | (1u64 << 32)) as i64;

    #[test]
    fn restart_on_hotplug_unreg_kern() {
        let e = Ecodes::default();
        assert!(e.should_restart(Some("SCX_EXIT_UNREG_KERN"), HOTPLUG));
        assert!(e.should_restart(Some("SCX_EXIT_UNREG_BPF"), (1i64 << 48) | 7));
        assert_eq!(e.reason(HOTPLUG), "hotplug");
        assert_eq!(e.reason(2i64 << 32), "cgroup_offline");
        assert_eq!(e.reason(5), "none");
        assert_eq!(e.reason(7i64 << 32), "other");
    }

    #[test]
    fn no_restart_without_action_or_on_errors() {
        let e = Ecodes::default();
        // reason without the action bit (cgroup offline is reported that way)
        assert!(!e.should_restart(Some("SCX_EXIT_UNREG_KERN"), 2i64 << 32));
        // watchdog, BPF errors, SysRq, user unregistration: never restarted
        for k in [
            "SCX_EXIT_ERROR_STALL",
            "SCX_EXIT_ERROR",
            "SCX_EXIT_ERROR_BPF",
            "SCX_EXIT_SYSRQ",
            "SCX_EXIT_UNREG",
        ] {
            assert!(!e.should_restart(Some(k), HOTPLUG), "{k}");
        }
        assert!(!e.should_restart(None, HOTPLUG));
        // a kernel without the enumerator (resolved to 0) never restarts
        let z = Ecodes {
            act_restart: 0,
            ..Ecodes::default()
        };
        assert!(!z.should_restart(Some("SCX_EXIT_UNREG_KERN"), HOTPLUG));
    }

    #[test]
    fn limiter_sliding_window() {
        let t = Instant::now();
        let mut l = Limiter::new(3, Duration::from_secs(60));
        assert!(l.allow(t));
        assert!(l.allow(t + Duration::from_secs(1)));
        assert!(l.allow(t + Duration::from_secs(2)));
        assert!(!l.allow(t + Duration::from_secs(3)));
        // a refusal is not recorded: once the first one leaves the window, one more is allowed
        assert!(!l.allow(t + Duration::from_secs(59)));
        assert!(l.allow(t + Duration::from_secs(60)));
        assert!(!l.allow(t + Duration::from_secs(60)));
        assert!(l.allow(t + Duration::from_secs(122)));
    }

    #[test]
    fn status_downtime() {
        let mut s = Status::new(true, 10);
        s.events.push(Event {
            n: 1,
            t_s: 1.0,
            exit_kind: Some("SCX_EXIT_UNREG_KERN".into()),
            exit_code: format!("{HOTPLUG:#x}"),
            reason: "hotplug",
            msg: "cpu 3 going offline, exiting scheduler".into(),
            instance_s: 1.0,
            downtime_ms: None,
            attempts: 0,
            invariant_failures: vec![],
        });
        s.count = 1;
        s.enabled_after(Duration::from_millis(120), 2);
        assert_eq!(s.events[0].downtime_ms, Some(120.0));
        assert_eq!(s.events[0].attempts, 2);
        assert_eq!(s.max_downtime_ms, 120.0);
        let j = serde_json::to_value(&s).unwrap();
        assert_eq!(j["events"][0]["exit_code"], "0x1000100000000");
        assert_eq!(j["count"], 1);
    }
}

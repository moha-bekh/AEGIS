//! Phase 16: application/user context. Maps threads to roles from user-space knowledge and
//! publishes them to BPF (`role_map`, keyed by tid), which overrides the per-task classifier:
//! audio / render / fg -> latency class, bg -> cpu_bound (never preempts, always preemptible).
//!
//! Rules file (`--roles FILE`), one rule per line, first match wins, `#` starts a comment:
//!
//! ```text
//! audio   comm=media-audio-       # thread name prefix
//! render  comm=media-render-
//! bg      cgroup=/build.slice     # substring of the process cgroup path (/proc/PID/cgroup)
//! fg      pid=1234                # every thread of a process
//! fg      dev=/dev/nvidia         # every thread of a process holding an open fd to such a path
//! fg      gfx=/dev/dri/renderD    # same, and the process maps a graphics API library
//! fg      cmp=/dev/nvidia         # same, and the process maps a GPU compute runtime
//! ```
//!
//! `cmp=` (INF-04): like `dev=`, and the process also maps a GPU compute runtime (CUDA, HIP,
//! OpenCL, Level Zero: [`CMP_LIBS`]). `--gpu-fg-compute` appends [`GPU_CMP_RULES`]: an inference
//! engine or a llama.cpp with partial offload is matched, while a process that only holds the
//! device node open (ADR 0033's measured worst case, `phase06 --gpu-hogs`) is not.
//!
//! `gfx=` (DECK-01, docs/steam-deck.md): like `dev=`, and the process also maps a graphics API
//! library (Vulkan, GLX, EGL, OpenGL, GLES: [`GFX_LIBS`]) in /proc/PID/maps. `--gpu-fg-gfx`
//! appends [`GPU_GFX_RULES`]: a game's render thread runs flat out and looks `cpu_bound`, but it
//! sets the frame rate; headless GPU compute (an inference engine, a training job, a CPU hog that
//! only holds the device, ADR 0033's worst case) maps none of these libraries and is not matched.
//! The maps are read only for processes whose devices already match, on first sight and on
//! full passes.
//!
//! `dev=` (INF-03): a process is matched by the targets of its open file descriptors
//! (/proc/PID/fd, readable by the root loader). `--gpu-fg` appends the GPU device rules
//! ([`GPU_FG_RULES`]): an inference engine's loop thread, starved behind a compiler's jobs, looks
//! `cpu_bound` (it really runs flat out while its request backlog grows), and only the fact that
//! it feeds an accelerator says it is latency work. Device lists are read when a process is first
//! seen and on full passes, so a process that opens the device later is matched within
//! `full_every` intervals.
//!
//! Thread names come from /proc/PID/task/TID/comm (15 bytes max), so rules match prefixes.
//! The scan runs once per statistics interval, off the hot path; BPF caches the role in task
//! storage and re-reads the map only when `role_gen` changes.

use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Audio = 1,
    Render = 2,
    Fg = 3,
    Bg = 4,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        Some(match s {
            "audio" => Role::Audio,
            "render" => Role::Render,
            "fg" => Role::Fg,
            "bg" => Role::Bg,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Role::Audio => "audio",
            Role::Render => "render",
            Role::Fg => "fg",
            Role::Bg => "bg",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Match {
    Comm(String),
    Cgroup(String),
    Pid(u32),
    Dev(String),
    Gfx(String),
    Cmp(String),
}

/// Rules appended by `--gpu-fg`: processes holding a GPU / accelerator device open are `fg`.
pub const GPU_FG_RULES: &str =
    "fg dev=/dev/nvidia\nfg dev=/dev/dri/renderD\nfg dev=/dev/kfd\nfg dev=/dev/accel/\n";

/// Rules appended by `--gpu-fg-gfx`: GPU device holders that also map a graphics API are `fg`.
pub const GPU_GFX_RULES: &str = "fg gfx=/dev/nvidia\nfg gfx=/dev/dri/renderD\n";

/// Rules appended by `--gpu-fg-compute`: GPU device holders that also map a compute runtime.
pub const GPU_CMP_RULES: &str =
    "fg cmp=/dev/nvidia\nfg cmp=/dev/dri/renderD\nfg cmp=/dev/kfd\nfg cmp=/dev/accel/\n";

/// Library name prefixes that mark a process as a GPU compute client (`cmp=` rules).
pub const CMP_LIBS: [&str; 5] = [
    "libcuda.so",
    "libamdhip64.so",
    "libOpenCL.so",
    "libze_loader.so",
    "libnvcuda.so",
];

/// Library name prefixes that mark a process as a graphics client (`gfx=` rules).
pub const GFX_LIBS: [&str; 5] = [
    "libvulkan.so",
    "libGLX.so",
    "libEGL.so",
    "libGL.so",
    "libGLESv2.so",
];

/// Pseudo-line appended to a process's device list when it maps a graphics API library.
const GFX_MARK: &str = "@gfx";
/// Pseudo-line appended to a process's device list when it maps a GPU compute runtime.
const CMP_MARK: &str = "@cmp";

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub role: Role,
    pub m: Match,
}

pub fn parse_rules(text: &str) -> Result<Vec<Rule>> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut it = line.split_whitespace();
        let (r, m) = (it.next().unwrap(), it.next());
        let role = Role::parse(r).with_context(|| format!("line {}: unknown role {r:?}", n + 1))?;
        let Some(m) = m else {
            bail!("line {}: missing match", n + 1)
        };
        if it.next().is_some() {
            bail!("line {}: trailing text", n + 1);
        }
        let m = match m.split_once('=') {
            Some(("comm", v)) if !v.is_empty() && v.len() <= 15 => Match::Comm(v.into()),
            Some(("cgroup", v)) if !v.is_empty() => Match::Cgroup(v.into()),
            Some(("dev", v)) if v.starts_with("/dev/") && v.len() > 5 => Match::Dev(v.into()),
            Some(("gfx", v)) if v.starts_with("/dev/") && v.len() > 5 => Match::Gfx(v.into()),
            Some(("cmp", v)) if v.starts_with("/dev/") && v.len() > 5 => Match::Cmp(v.into()),
            Some(("pid", v)) => {
                Match::Pid(v.parse().with_context(|| format!("line {}: pid", n + 1))?)
            }
            _ => bail!(
                "line {}: match must be comm=PREFIX (<= 15 bytes), cgroup=SUBSTR, pid=N, dev=/dev/PREFIX, gfx=/dev/PREFIX or cmp=/dev/PREFIX",
                n + 1
            ),
        };
        out.push(Rule { role, m });
    }
    Ok(out)
}

/// First rule matching a thread (pure; unit-tested). `devs`: the process's open-fd targets under
/// /dev, one per line (empty when no `dev=` / `gfx=` rule exists), plus a `@gfx` line when the
/// process maps a graphics API library ([`with_gfx`]).
pub fn match_role(rules: &[Rule], tgid: u32, comm: &str, cgroup: &str, devs: &str) -> Option<Role> {
    rules
        .iter()
        .find(|r| match &r.m {
            Match::Comm(p) => comm.starts_with(p.as_str()),
            Match::Cgroup(s) => cgroup.contains(s.as_str()),
            Match::Pid(p) => *p == tgid,
            Match::Dev(d) => devs.lines().any(|l| l.starts_with(d.as_str())),
            Match::Gfx(d) => {
                devs.lines().any(|l| l == GFX_MARK)
                    && devs.lines().any(|l| l.starts_with(d.as_str()))
            }
            Match::Cmp(d) => {
                devs.lines().any(|l| l == CMP_MARK)
                    && devs.lines().any(|l| l.starts_with(d.as_str()))
            }
        })
        .map(|r| r.role)
}

fn needs_dev(rules: &[Rule]) -> bool {
    rules
        .iter()
        .any(|r| matches!(r.m, Match::Dev(_) | Match::Gfx(_) | Match::Cmp(_)))
}

fn maps_any(maps: &str, libs: &[&str]) -> bool {
    maps.lines().any(|l| {
        l.rsplit('/')
            .next()
            .is_some_and(|f| libs.iter().any(|g| f.starts_with(g)))
    })
}

/// Whether a /proc/PID/maps text maps a graphics API library ([`GFX_LIBS`]).
pub fn maps_gfx(maps: &str) -> bool {
    maps_any(maps, &GFX_LIBS)
}

/// Whether a /proc/PID/maps text maps a GPU compute runtime ([`CMP_LIBS`]).
pub fn maps_cmp(maps: &str) -> bool {
    maps_any(maps, &CMP_LIBS)
}

/// `devs` plus the `@gfx` / `@cmp` marks when a `gfx=` / `cmp=` rule's device matches and the
/// process maps a graphics API library / a compute runtime; /proc/PID/maps is read only then.
pub fn with_gfx(rules: &[Rule], proc_dir: &Path, devs: String) -> String {
    let hit = |d: &String| devs.lines().any(|l| l.starts_with(d.as_str()));
    let want_g = rules
        .iter()
        .any(|r| matches!(&r.m, Match::Gfx(d) if hit(d)));
    let want_c = rules
        .iter()
        .any(|r| matches!(&r.m, Match::Cmp(d) if hit(d)));
    if !want_g && !want_c {
        return devs;
    }
    let maps = std::fs::read_to_string(proc_dir.join("maps")).unwrap_or_default();
    let mut out = devs;
    if want_g && maps_gfx(&maps) {
        out = format!("{out}\n{GFX_MARK}");
    }
    if want_c && maps_cmp(&maps) {
        out = format!("{out}\n{CMP_MARK}");
    }
    out
}

/// Distinct /dev targets of a process's open file descriptors, one per line, sorted.
pub fn proc_devs(proc_dir: &Path) -> String {
    let mut v: Vec<String> = std::fs::read_dir(proc_dir.join("fd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| std::fs::read_link(f.path()).ok())
        .filter_map(|t| t.to_str().map(str::to_owned))
        .filter(|t| t.starts_with("/dev/"))
        .collect();
    v.sort();
    v.dedup();
    v.join("\n")
}

/// tid -> role for every thread on the system that a rule matches (reference for [`Scanner`]).
#[cfg(test)]
pub fn scan(proc_root: &Path, rules: &[Rule]) -> HashMap<u32, Role> {
    let mut out = HashMap::new();
    let Ok(rd) = std::fs::read_dir(proc_root) else {
        return out;
    };
    let need_cg = rules.iter().any(|r| matches!(r.m, Match::Cgroup(_)));
    let need_dev = needs_dev(rules);
    for e in rd.flatten() {
        let Some(tgid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let cg = if need_cg {
            std::fs::read_to_string(e.path().join("cgroup")).unwrap_or_default()
        } else {
            String::new()
        };
        let devs = if need_dev {
            with_gfx(rules, &e.path(), proc_devs(&e.path()))
        } else {
            String::new()
        };
        let Ok(tasks) = std::fs::read_dir(e.path().join("task")) else {
            continue;
        };
        for t in tasks.flatten() {
            let Some(tid) = t.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let comm = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
            if let Some(r) = match_role(rules, tgid, comm.trim_end(), &cg, &devs) {
                out.insert(tid, r);
            }
        }
    }
    out
}

/// Incremental version of [`scan`]: the per-thread `comm` (and per-process cgroup) reads are
/// the cost (~5 ms per interval on a loaded desktop, run by the loader in the fair class, which
/// in partial mode preempts every sched_ext task). A thread's name is read when it first
/// appears and once more on the next pass (threads usually rename themselves right after
/// creation), then reused; every `full_every` passes everything is read again (late renames,
/// exec). Directory listings still run every pass, so exits and new threads are seen at once.
pub struct Scanner {
    full_every: u32,
    pass: u32,
    /// tid -> (tgid, role, confirmed: read on two passes)
    seen: HashMap<u32, (u32, Option<Role>, bool)>,
    cgroups: HashMap<u32, String>,
    devs: HashMap<u32, String>,
}

impl Scanner {
    pub fn new(full_every: u32) -> Self {
        Scanner {
            full_every: full_every.max(1),
            pass: 0,
            seen: HashMap::new(),
            cgroups: HashMap::new(),
            devs: HashMap::new(),
        }
    }

    pub fn scan(&mut self, proc_root: &Path, rules: &[Rule]) -> HashMap<u32, Role> {
        let full = self.pass.is_multiple_of(self.full_every);
        self.pass = self.pass.wrapping_add(1);
        let need_cg = rules.iter().any(|r| matches!(r.m, Match::Cgroup(_)));
        let need_dev = needs_dev(rules);
        let mut out = HashMap::new();
        let mut seen = HashMap::with_capacity(self.seen.len());
        let mut cgroups = HashMap::with_capacity(self.cgroups.len());
        let mut devs = HashMap::with_capacity(self.devs.len());
        let Ok(rd) = std::fs::read_dir(proc_root) else {
            return out;
        };
        for e in rd.flatten() {
            let Some(tgid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(tasks) = std::fs::read_dir(e.path().join("task")) else {
                continue;
            };
            let mut cg: Option<String> = None;
            let mut dv: Option<String> = None;
            for t in tasks.flatten() {
                let Some(tid) = t.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                    continue;
                };
                let role = match self.seen.get(&tid) {
                    Some(&(g, r, true)) if !full && g == tgid => {
                        seen.insert(tid, (g, r, true));
                        r
                    }
                    prev => {
                        if need_cg && cg.is_none() {
                            cg = Some(match self.cgroups.get(&tgid) {
                                Some(c) if !full => c.clone(),
                                _ => std::fs::read_to_string(e.path().join("cgroup"))
                                    .unwrap_or_default(),
                            });
                        }
                        if need_dev && dv.is_none() {
                            dv = Some(match self.devs.get(&tgid) {
                                Some(d) if !full => d.clone(),
                                _ => with_gfx(rules, &e.path(), proc_devs(&e.path())),
                            });
                        }
                        let comm =
                            std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
                        let r = match_role(
                            rules,
                            tgid,
                            comm.trim_end(),
                            cg.as_deref().unwrap_or(""),
                            dv.as_deref().unwrap_or(""),
                        );
                        seen.insert(tid, (tgid, r, prev.is_some_and(|p| p.0 == tgid)));
                        r
                    }
                };
                if let Some(r) = role {
                    out.insert(tid, r);
                }
            }
            if let Some(c) = cg {
                cgroups.insert(tgid, c);
            } else if let Some(c) = self.cgroups.get(&tgid) {
                cgroups.insert(tgid, c.clone());
            }
            if let Some(d) = dv {
                devs.insert(tgid, d);
            } else if let Some(d) = self.devs.get(&tgid) {
                devs.insert(tgid, d.clone());
            }
        }
        self.seen = seen;
        self.cgroups = cgroups;
        self.devs = devs;
        out
    }
}

/// Changes needed to go from `old` to `new`: (inserts/updates, deletions).
pub fn diff(old: &HashMap<u32, Role>, new: &HashMap<u32, Role>) -> (Vec<(u32, Role)>, Vec<u32>) {
    let mut up: Vec<(u32, Role)> = new
        .iter()
        .filter(|(k, v)| old.get(k) != Some(v))
        .map(|(k, v)| (*k, *v))
        .collect();
    let mut del: Vec<u32> = old
        .keys()
        .filter(|k| !new.contains_key(k))
        .copied()
        .collect();
    up.sort_unstable_by_key(|x| x.0);
    del.sort_unstable();
    (up, del)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = "\
# comment
audio  comm=media-audio-
render comm=media-render-   # trailing comment
bg     cgroup=/build.slice
fg     pid=42
bg     comm=cc1
";

    #[test]
    fn parse_and_match() {
        let r = parse_rules(RULES).unwrap();
        assert_eq!(r.len(), 5);
        assert_eq!(
            match_role(&r, 1, "media-audio-0", "", ""),
            Some(Role::Audio)
        );
        assert_eq!(
            match_role(&r, 1, "media-render-3", "", ""),
            Some(Role::Render)
        );
        assert_eq!(
            match_role(&r, 1, "make", "0::/user.slice/build.slice/x", ""),
            Some(Role::Bg)
        );
        assert_eq!(match_role(&r, 42, "anything", "", ""), Some(Role::Fg));
        assert_eq!(match_role(&r, 1, "cc1plus", "", ""), Some(Role::Bg));
        assert_eq!(match_role(&r, 1, "bash", "0::/user.slice", ""), None);
        // first match wins: an audio thread inside the build cgroup stays audio
        assert_eq!(
            match_role(&r, 1, "media-audio-1", "/build.slice", ""),
            Some(Role::Audio)
        );
    }

    #[test]
    fn dev_rules_match_fd_targets() {
        let r = parse_rules(GPU_FG_RULES).unwrap();
        assert_eq!(r.len(), 4);
        let gpu = "/dev/null\n/dev/nvidia-uvm\n/dev/nvidiactl";
        assert_eq!(match_role(&r, 1, "vllm", "", gpu), Some(Role::Fg));
        assert_eq!(
            match_role(&r, 1, "game", "", "/dev/dri/renderD128"),
            Some(Role::Fg)
        );
        assert_eq!(match_role(&r, 1, "cc1", "", "/dev/null\n/dev/pts/3"), None);
        assert_eq!(match_role(&r, 1, "x", "", "/dev/dri/card0"), None);
        assert!(parse_rules("fg dev=nvidia").is_err());
        assert!(parse_rules("fg dev=/dev/").is_err());
        // own process: /dev/null opened here is seen through /proc/self/fd
        let _f = std::fs::File::open("/dev/null").unwrap();
        assert!(
            proc_devs(Path::new("/proc/self"))
                .lines()
                .any(|l| l == "/dev/null")
        );
    }

    #[test]
    fn gfx_rules_need_device_and_graphics_api() {
        let r = parse_rules(GPU_GFX_RULES).unwrap();
        assert_eq!(r.len(), 2);
        let game = "/dev/dri/renderD128\n@gfx";
        assert_eq!(match_role(&r, 1, "RenderThread", "", game), Some(Role::Fg));
        // headless GPU compute or a hog holding the device: no graphics API mapped
        assert_eq!(
            match_role(&r, 1, "vllm", "", "/dev/nvidia0\n/dev/nvidiactl"),
            None
        );
        assert_eq!(
            match_role(&r, 1, "stress-ng", "", "/dev/dri/renderD128"),
            None
        );
        // graphics API without a GPU device (software rendering): not matched
        assert_eq!(match_role(&r, 1, "x", "", "/dev/null\n@gfx"), None);
        assert!(parse_rules("fg gfx=renderD").is_err());
        let maps = "7f00-7f01 r-xp 0 00:00 0 /usr/lib/libvulkan.so.1.4.350\n\
                    7f02-7f03 r-xp 0 00:00 0 /usr/lib/libc.so.6";
        assert!(maps_gfx(maps));
        assert!(maps_gfx("x /run/host/usr/lib/libGLX.so.0.0.0"));
        assert!(!maps_gfx(
            "x /usr/lib/libvulkan_radeon.so\nx /usr/lib/libGLdispatch.so.0"
        ));
        assert!(!maps_gfx("x /usr/lib/libcuda.so.1\nx /usr/lib/libc.so.6"));
        // own process: no gfx= device matches, so maps are not read and devs are unchanged
        assert_eq!(
            with_gfx(&r, Path::new("/proc/self"), "/dev/null".into()),
            "/dev/null"
        );
    }

    #[test]
    fn cmp_rules_need_device_and_compute_runtime() {
        let r = parse_rules(GPU_CMP_RULES).unwrap();
        assert_eq!(r.len(), 4);
        let llama = "/dev/nvidia-uvm\n/dev/nvidia0\n/dev/nvidiactl\n@cmp";
        assert_eq!(match_role(&r, 1, "llama-bench", "", llama), Some(Role::Fg));
        assert_eq!(match_role(&r, 1, "x", "", "/dev/kfd\n@cmp"), Some(Role::Fg));
        // ADR 0033's worst case: a hog that only holds the device node open
        assert_eq!(match_role(&r, 1, "stress-ng", "", "/dev/nvidiactl"), None);
        // a game maps a graphics API, not a compute runtime
        assert_eq!(
            match_role(&r, 1, "game", "", "/dev/dri/renderD128\n@gfx"),
            None
        );
        // compute runtime without a device (CPU OpenCL): not matched
        assert_eq!(match_role(&r, 1, "x", "", "/dev/null\n@cmp"), None);
        assert!(maps_cmp(
            "x /usr/lib/libcuda.so.620.73.04\nx /usr/lib/libc.so.6"
        ));
        assert!(maps_cmp("x /opt/rocm/lib/libamdhip64.so.6"));
        assert!(!maps_cmp(
            "x /usr/lib/libcudart.so.12\nx /usr/lib/libvulkan.so.1"
        ));
        assert!(!maps_gfx("x /usr/lib/libcuda.so.1"));
        assert!(parse_rules("fg cmp=nvidia").is_err());
        // own process holds no GPU device: maps are not read, devs unchanged
        assert_eq!(
            with_gfx(&r, Path::new("/proc/self"), "/dev/null".into()),
            "/dev/null"
        );
    }

    #[test]
    fn parse_errors() {
        assert!(parse_rules("loud comm=x").is_err());
        assert!(parse_rules("audio").is_err());
        assert!(parse_rules("audio comm=").is_err());
        assert!(parse_rules("audio comm=0123456789abcdef").is_err());
        assert!(parse_rules("audio name=x").is_err());
        assert!(parse_rules("audio pid=x").is_err());
        assert!(parse_rules("audio comm=x extra").is_err());
    }

    #[test]
    fn diff_updates_and_deletes() {
        let old: HashMap<u32, Role> = [(1, Role::Audio), (2, Role::Bg), (3, Role::Fg)].into();
        let new: HashMap<u32, Role> = [(1, Role::Audio), (2, Role::Fg), (4, Role::Render)].into();
        let (up, del) = diff(&old, &new);
        assert_eq!(up, vec![(2, Role::Fg), (4, Role::Render)]);
        assert_eq!(del, vec![3]);
    }

    #[test]
    fn scanner_matches_full_scan_and_sees_renames() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let h = std::thread::Builder::new()
            .name("aegis-scanA".into())
            .spawn(move || {
                rx.recv().unwrap();
                // rename after the scanner confirmed the old name
                let n = std::ffi::CString::new("aegis-scanB").unwrap();
                unsafe { libc::prctl(libc::PR_SET_NAME, n.as_ptr()) };
                rx.recv().unwrap();
            })
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let r = parse_rules("render comm=aegis-scanA\nbg comm=aegis-scanB").unwrap();
        let mut sc = Scanner::new(3);
        let full = scan(Path::new("/proc"), &r);
        let a = sc.scan(Path::new("/proc"), &r); // pass 0: full
        assert_eq!(
            a.values().filter(|v| **v == Role::Render).count(),
            1,
            "{a:?}"
        );
        assert_eq!(full.values().filter(|v| **v == Role::Render).count(), 1);
        sc.scan(Path::new("/proc"), &r); // pass 1: confirms
        tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let c = sc.scan(Path::new("/proc"), &r); // pass 2: cached, rename not seen yet
        assert!(c.values().any(|v| *v == Role::Render), "{c:?}");
        let d = sc.scan(Path::new("/proc"), &r); // pass 3: full refresh sees the rename
        assert!(
            d.values().any(|v| *v == Role::Bg) && !d.values().any(|v| *v == Role::Render),
            "{d:?}"
        );
        tx.send(()).unwrap();
        h.join().unwrap();
    }

    #[test]
    fn scan_finds_own_thread() {
        let name = "aegis-roletest";
        let h = std::thread::Builder::new()
            .name(name.into())
            .spawn(|| std::thread::sleep(std::time::Duration::from_millis(300)))
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let r = parse_rules("render comm=aegis-roletest").unwrap();
        let m = scan(Path::new("/proc"), &r);
        assert!(m.values().any(|v| *v == Role::Render), "{m:?}");
        h.join().unwrap();
    }
}

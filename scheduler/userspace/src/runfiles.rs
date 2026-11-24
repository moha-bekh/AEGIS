//! Run-directory files: pid file (for `stop`) and stats JSON (for `status`).
//! Default directory /run/aegis-sched (root-owned, tmpfs: vanishes at reboot).

use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_RUN_DIR: &str = "/run/aegis-sched";
pub const LOADER_COMM: &str = "aegis-sched";

pub struct PidFile(PathBuf);

impl PidFile {
    pub fn create(dir: &Path) -> Result<PidFile> {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let p = dir.join("pid");
        if let Some(pid) = read_pid(dir).filter(|p| process_is_loader(*p)) {
            bail!("another aegis-sched (pid {pid}) is running");
        }
        fs::write(&p, format!("{}\n", std::process::id()))?;
        Ok(PidFile(p))
    }
}

impl Drop for PidFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn read_pid(dir: &Path) -> Option<i32> {
    fs::read_to_string(dir.join("pid"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// True only if `pid` exists and its comm is aegis-sched (guards against PID reuse).
pub fn process_is_loader(pid: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == LOADER_COMM)
}

/// Atomic write (tmp + rename) so readers never see a partial file.
pub fn write_stats<T: Serialize>(dir: &Path, v: &T) -> Result<()> {
    fs::create_dir_all(dir)?;
    let tmp = dir.join("stats.json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    fs::rename(&tmp, dir.join("stats.json"))?;
    Ok(())
}

pub fn read_stats(dir: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&fs::read(dir.join("stats.json")).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pid_file_lifecycle() {
        let d = tempfile::tempdir().unwrap();
        {
            let _p = PidFile::create(d.path()).unwrap();
            assert_eq!(read_pid(d.path()), Some(std::process::id() as i32));
        }
        assert_eq!(read_pid(d.path()), None, "removed on drop");
    }

    #[test]
    fn stale_pid_is_not_a_loader() {
        // pid 1 is systemd, not aegis-sched: must not be treated as a running loader
        assert!(!process_is_loader(1));
        assert!(!process_is_loader(i32::MAX));
    }

    #[test]
    fn stats_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        write_stats(d.path(), &serde_json::json!({"running": true, "n": 3})).unwrap();
        assert_eq!(read_stats(d.path()).unwrap()["n"], 3);
        assert!(!d.path().join("stats.json.tmp").exists());
    }
}

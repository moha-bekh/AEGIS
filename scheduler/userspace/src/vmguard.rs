//! Guard for `start --switch-all` (VM matrix only, docs/vm-matrix.md).
//!
//! Switch-all mode (SCX_OPS_SWITCH_PARTIAL cleared, kernel/sched/ext/internal.h:133) puts every
//! SCHED_NORMAL task, sshd/tailscaled included, under the BPF scheduler. On the development host
//! (remote access only, ADR 0003) that is forbidden. It is allowed only inside a disposable VM,
//! and only when all of the following hold:
//!
//!   1. the operator opted in explicitly: `AEGIS_ALLOW_SWITCH_ALL=vm`;
//!   2. the CPU reports the `hypervisor` flag in /proc/cpuinfo (never set on bare metal);
//!   3. the platform identifies itself as a VM: DMI sys_vendor is "QEMU", or
//!      `systemd-detect-virt --vm --quiet` succeeds.
//!
//! The decision itself is a pure function (`decide`) so that the refusals are unit-tested;
//! `probe()` only gathers the facts.

use anyhow::{Result, bail};
use std::path::Path;

pub const ENV_VAR: &str = "AEGIS_ALLOW_SWITCH_ALL";
pub const ENV_VALUE: &str = "vm";

/// Facts the guard decides on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmFacts {
    /// value of AEGIS_ALLOW_SWITCH_ALL, if set
    pub env: Option<String>,
    /// `hypervisor` flag present in /proc/cpuinfo
    pub cpu_hypervisor_flag: bool,
    /// /sys/class/dmi/id/sys_vendor, trimmed
    pub dmi_sys_vendor: Option<String>,
    /// `systemd-detect-virt --vm --quiet` exit status 0 (None: tool absent)
    pub systemd_detect_virt_vm: Option<bool>,
}

fn cpuinfo_has_hypervisor(cpuinfo: &str) -> bool {
    cpuinfo
        .lines()
        .filter(|l| l.starts_with("flags"))
        .any(|l| l.split_whitespace().any(|w| w == "hypervisor"))
}

/// Gather the facts from the running system (no privilege needed).
pub fn probe(root: &Path) -> VmFacts {
    let cpuinfo = std::fs::read_to_string(root.join("proc/cpuinfo")).unwrap_or_default();
    let vendor = std::fs::read_to_string(root.join("sys/class/dmi/id/sys_vendor"))
        .ok()
        .map(|s| s.trim().to_string());
    let sdv = std::process::Command::new("systemd-detect-virt")
        .args(["--vm", "--quiet"])
        .status()
        .ok()
        .map(|s| s.success());
    VmFacts {
        env: std::env::var(ENV_VAR).ok(),
        cpu_hypervisor_flag: cpuinfo_has_hypervisor(&cpuinfo),
        dmi_sys_vendor: vendor,
        systemd_detect_virt_vm: sdv,
    }
}

/// Allow switch-all only if every condition holds; the error names the first one that fails.
pub fn decide(f: &VmFacts) -> Result<()> {
    if f.env.as_deref() != Some(ENV_VALUE) {
        bail!(
            "--switch-all refused: {ENV_VAR}={ENV_VALUE} is not set (switch-all is for disposable \
             VMs only; the host must stay in partial mode, ADR 0003)"
        );
    }
    // arm64 /proc/cpuinfo has no flags line at all (no 'hypervisor' flag even in a VM): there,
    // systemd-detect-virt must positively identify a VM instead. x86 keeps the CPU-flag rule.
    let hv = f.cpu_hypervisor_flag
        || (cfg!(target_arch = "aarch64") && f.systemd_detect_virt_vm == Some(true));
    if !hv {
        bail!("--switch-all refused: no 'hypervisor' CPU flag in /proc/cpuinfo (bare metal?)");
    }
    let dmi_qemu = f.dmi_sys_vendor.as_deref() == Some("QEMU");
    if !dmi_qemu && f.systemd_detect_virt_vm != Some(true) {
        bail!(
            "--switch-all refused: not identified as a VM (DMI sys_vendor={:?}, \
             systemd-detect-virt --vm={:?})",
            f.dmi_sys_vendor,
            f.systemd_detect_virt_vm
        );
    }
    Ok(())
}

/// SysRq-S (sched_ext reset) is registered with SYSRQ_ENABLE_RTNICE
/// (kernel/sched/ext/ext.c:8487-8491, include/linux/sysrq.h:30).
pub const SYSRQ_ENABLE_RTNICE: u32 = 0x100;

/// Phase 20, `--switch-all --attended-host`: bare metal is allowed when the operator is at the
/// keyboard, but only if the keyboard can always undo it: kernel.sysrq must enable SysRq-S
/// (1 = everything, or a mask with SYSRQ_ENABLE_RTNICE). The operator sets it for the session.
pub fn decide_attended_host(sysrq: &str) -> Result<()> {
    let v: u32 = sysrq.parse().map_err(|_| {
        anyhow::anyhow!("--attended-host refused: cannot read kernel.sysrq ({sysrq:?})")
    })?;
    if v == 1 || (v & SYSRQ_ENABLE_RTNICE) != 0 {
        return Ok(());
    }
    bail!(
        "--attended-host refused: kernel.sysrq={v} does not enable SysRq-S (needs 1 or bit 0x100); \
         the operator must enable it for the session (sysctl kernel.sysrq=1)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attended_host_needs_sysrq_s() {
        assert!(decide_attended_host("1").is_ok());
        assert!(decide_attended_host("256").is_ok());
        assert!(decide_attended_host("438").is_ok());
        assert!(decide_attended_host("16").is_err());
        assert!(decide_attended_host("0").is_err());
        assert!(decide_attended_host("").is_err());
    }

    fn vm() -> VmFacts {
        VmFacts {
            env: Some("vm".into()),
            cpu_hypervisor_flag: true,
            dmi_sys_vendor: Some("QEMU".into()),
            systemd_detect_virt_vm: None,
        }
    }

    #[test]
    fn accepts_qemu_vm_with_opt_in() {
        decide(&vm()).unwrap();
        decide(&VmFacts {
            dmi_sys_vendor: Some("Other".into()),
            systemd_detect_virt_vm: Some(true),
            ..vm()
        })
        .unwrap();
    }

    #[test]
    fn refuses_without_env_opt_in() {
        for env in [
            None,
            Some(String::new()),
            Some("1".into()),
            Some("VM".into()),
        ] {
            let e = decide(&VmFacts { env, ..vm() }).unwrap_err().to_string();
            assert!(e.contains(ENV_VAR), "{e}");
        }
    }

    #[test]
    fn refuses_bare_metal_even_with_env() {
        // What the development host looks like (2026-11-13): no hypervisor flag, MSI vendor,
        // systemd-detect-virt says "none" (exit 1).
        let host = VmFacts {
            env: Some("vm".into()),
            cpu_hypervisor_flag: false,
            dmi_sys_vendor: Some("Micro-Star International Co., Ltd.".into()),
            systemd_detect_virt_vm: Some(false),
        };
        assert!(decide(&host).is_err());
        // hypervisor flag alone (e.g. a container on a VM host) is not enough either
        assert!(
            decide(&VmFacts {
                cpu_hypervisor_flag: true,
                ..host.clone()
            })
            .is_err()
        );
        // DMI says QEMU but no hypervisor flag: refused
        assert!(
            decide(&VmFacts {
                dmi_sys_vendor: Some("QEMU".into()),
                ..host
            })
            .is_err()
        );
    }

    #[test]
    fn cpuinfo_flag_parsing() {
        assert!(cpuinfo_has_hypervisor(
            "processor\t: 0\nflags\t\t: fpu vme hypervisor lahf_lm\n"
        ));
        assert!(!cpuinfo_has_hypervisor(
            "flags\t\t: fpu vme lahf_lm\nbugs\t\t: hypervisor_x\n"
        ));
    }

    #[test]
    fn this_host_is_refused_unless_really_a_vm() {
        // On the bare-metal development host this must refuse; inside a VM it may pass.
        let f = probe(Path::new("/"));
        if !f.cpu_hypervisor_flag {
            assert!(decide(&f).is_err());
        }
    }
}

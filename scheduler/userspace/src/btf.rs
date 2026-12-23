//! Strict lookups of kernel enum values in BTF.
//!
//! Upstream loaders resolve sched_ext constants at runtime and fall back to 0 when a name is
//! missing (`read_enum(...).unwrap_or(0)` in scx_utils, `*val = 0` in tools/sched_ext). For
//! SCX_OPS_SWITCH_PARTIAL a silent 0 means "switch every task", and for SCX_DSQ_LOCAL it means
//! dispatching to a wrong queue. Here, any missing type or enumerator is an error.

use anyhow::{Result, bail};
use libbpf_rs::btf::{Btf, types};

/// Value of enumerator `name` in BTF enum type `ty` (ENUM or ENUM64). Never defaults.
pub fn enum_value(btf: &Btf<'_>, ty: &str, name: &str) -> Result<u64> {
    if let Some(e) = btf.type_by_name::<types::Enum64>(ty) {
        for m in e.iter() {
            if m.name.is_some_and(|n| n == name) {
                return Ok(m.value as u64);
            }
        }
        bail!("enumerator {name} not found in BTF enum64 {ty}");
    }
    if let Some(e) = btf.type_by_name::<types::Enum>(ty) {
        for m in e.iter() {
            if m.name.is_some_and(|n| n == name) {
                return Ok(m.value as u64);
            }
        }
        bail!("enumerator {name} not found in BTF enum {ty}");
    }
    bail!("BTF enum type {ty} not found (kernel too old/new for this build?)")
}

/// Name of the enumerator of `ty` whose value is `value` (for decoding, e.g. scx_exit_kind).
pub fn enum_name(btf: &Btf<'_>, ty: &str, value: u64) -> Option<String> {
    if let Some(e) = btf.type_by_name::<types::Enum64>(ty) {
        return e
            .iter()
            .find(|m| m.value as u64 == value)
            .and_then(|m| m.name.map(|n| n.to_string_lossy().into_owned()));
    }
    let e = btf.type_by_name::<types::Enum>(ty)?;
    e.iter()
        .find(|m| m.value as u64 == value)
        .and_then(|m| m.name.map(|n| n.to_string_lossy().into_owned()))
}

pub fn vmlinux() -> Result<Btf<'static>> {
    Ok(Btf::from_vmlinux()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    // These tests read /sys/kernel/btf/vmlinux (world-readable): no privilege needed.

    #[test]
    fn switch_partial_is_present_and_nonzero() {
        let btf = vmlinux().expect("kernel BTF");
        let v = enum_value(&btf, "scx_ops_flags", "SCX_OPS_SWITCH_PARTIAL").unwrap();
        assert_eq!(
            v, 8,
            "value observed on 7.2.11; update if the kernel changes"
        );
    }

    #[test]
    fn enum64_large_values_are_read() {
        let btf = vmlinux().unwrap();
        // 1 << 56, only representable in an ENUM64
        let v = enum_value(&btf, "scx_ops_flags", "SCX_OPS_HAS_CPU_PREEMPT").unwrap();
        assert_eq!(v, 1u64 << 56);
    }

    #[test]
    fn exit_kinds_decode() {
        let btf = vmlinux().unwrap();
        let unreg = enum_value(&btf, "scx_exit_kind", "SCX_EXIT_UNREG").unwrap();
        assert_eq!(
            enum_name(&btf, "scx_exit_kind", unreg).as_deref(),
            Some("SCX_EXIT_UNREG")
        );
        assert!(enum_value(&btf, "scx_exit_kind", "SCX_EXIT_ERROR_STALL").is_ok());
    }

    #[test]
    fn missing_enumerator_is_an_error_not_zero() {
        let btf = vmlinux().unwrap();
        assert!(enum_value(&btf, "scx_ops_flags", "SCX_OPS_DOES_NOT_EXIST").is_err());
        assert!(enum_value(&btf, "aegis_no_such_enum", "X").is_err());
    }

    #[test]
    fn every_scx_constant_used_by_bpf_resolves() {
        let btf = vmlinux().unwrap();
        use crate::scx_enums::{SCX_ENUMS, SCX_ENUMS_USED};
        // (shared by aegis-sched and scx-textbook: only constants both objects use)
        assert!(SCX_ENUMS_USED.contains(&"SCX_DSQ_LOCAL"));
        for name in SCX_ENUMS_USED {
            let (ty, _) = SCX_ENUMS
                .iter()
                .find(|(_, n)| n == name)
                .expect("used constant not in enums.autogen.h");
            enum_value(&btf, ty, name).unwrap_or_else(|e| panic!("{e}"));
        }
    }

    #[test]
    fn known_stale_upstream_constants_are_absent_but_unused() {
        // Observed on 7.2.11: tools/sched_ext/include/scx/enums.autogen.h lists constants the
        // kernel no longer has. They must not be used by our BPF code.
        let btf = vmlinux().unwrap();
        use crate::scx_enums::{SCX_ENUMS, SCX_ENUMS_USED};
        let missing: Vec<_> = SCX_ENUMS
            .iter()
            .filter(|(t, n)| enum_value(&btf, t, n).is_err())
            .map(|(_, n)| *n)
            .collect();
        for m in &missing {
            assert!(
                !SCX_ENUMS_USED.contains(m),
                "{m} is used by BPF but missing from kernel BTF"
            );
        }
    }
}

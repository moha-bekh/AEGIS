//! Build script for aegis-sched.
//!
//! 1. Generates `vmlinux.h` from the BTF of the kernel we build on (`/sys/kernel/btf/vmlinux`,
//!    world-readable, no privilege needed) with bpftool.
//! 2. Compiles `scheduler/bpf/aegis.bpf.c` with clang and generates the libbpf-rs skeleton.
//! 3. Generates `counters.rs` (counter names) from `scheduler/bpf/intf.h`.
//! 4. Generates `scx_enums.rs`: strict initialisation of the `__SCX_*` rodata constants listed in
//!    the vendored `enums.autogen.h` (the C loaders' SCX_ENUM_INIT silently writes 0 when a
//!    value is missing; we fail instead).
//!
//! Nothing here loads BPF.

use libbpf_cargo::SkeletonBuilder;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let bpf_dir = manifest
        .join("../bpf")
        .canonicalize()
        .expect("scheduler/bpf");
    let repo = manifest.join("../..").canonicalize().unwrap();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let gen_inc = out.join("include");
    fs::create_dir_all(&gen_inc).unwrap();

    for f in [
        "aegis.bpf.c",
        "textbook.bpf.c",
        "intf.h",
        "include",
        "observe.bpf.c",
        "taskwin.h",
        "taskwin.bpf.h",
    ] {
        println!("cargo:rerun-if-changed={}", bpf_dir.join(f).display());
    }
    println!("cargo:rerun-if-env-changed=AEGIS_BPFTOOL");
    println!("cargo:rerun-if-env-changed=AEGIS_VMLINUX_BTF");

    // ---- 1. vmlinux.h from the build host's kernel BTF
    let btf = env::var("AEGIS_VMLINUX_BTF").unwrap_or_else(|_| "/sys/kernel/btf/vmlinux".into());
    let bpftool = find_bpftool(&repo);
    let dump = Command::new(&bpftool)
        .args(["btf", "dump", "file", &btf, "format", "c"])
        .output()
        .unwrap_or_else(|e| panic!("running {}: {e}", bpftool.display()));
    assert!(
        dump.status.success(),
        "bpftool btf dump failed: {}",
        String::from_utf8_lossy(&dump.stderr)
    );
    fs::write(gen_inc.join("vmlinux.h"), &dump.stdout).unwrap();
    let release = Command::new("uname").arg("-r").output().unwrap();
    println!(
        "cargo:rustc-env=AEGIS_BUILD_KERNEL={}",
        String::from_utf8_lossy(&release.stdout).trim()
    );
    println!(
        "cargo:rustc-env=AEGIS_BUILD_BTF_SIZE={}",
        fs::metadata(&btf).map(|m| m.len()).unwrap_or(0)
    );

    // ---- 2. BPF object + skeleton (same flags as tools/sched_ext/Makefile, plus -Werror)
    let mut args: Vec<String> = vec![
        format!("-I{}", bpf_dir.join("include").display()),
        format!("-I{}", bpf_dir.join("include/bpf-compat").display()),
        format!("-I{}", bpf_dir.display()),
        format!("-I{}", gen_inc.display()),
        "-mcpu=v3".into(),
        "-mlittle-endian".into(),
        "-Wall".into(),
        "-Werror".into(),
        "-Wno-compare-distinct-pointer-types".into(),
        "-Wno-microsoft-anon-tag".into(),
        "-fms-extensions".into(),
    ];
    args.extend(clang_sys_includes());
    SkeletonBuilder::new()
        .source(bpf_dir.join("aegis.bpf.c"))
        .obj(out.join("aegis.bpf.o"))
        .clang_args(args.clone())
        .build_and_generate(out.join("aegis.skel.rs"))
        .expect("BPF build / skeleton generation failed");
    // Phase 35: classic policies (scx-textbook), independent object, same flags.
    SkeletonBuilder::new()
        .source(bpf_dir.join("textbook.bpf.c"))
        .obj(out.join("textbook.bpf.o"))
        .clang_args(args.clone())
        .build_and_generate(out.join("textbook.skel.rs"))
        .expect("textbook BPF build / skeleton generation failed");
    // Phase 02 observer (tp_btf, ADR 0008): independent object, same flags.
    SkeletonBuilder::new()
        .source(bpf_dir.join("observe.bpf.c"))
        .obj(out.join("observe.bpf.o"))
        .clang_args(args)
        .build_and_generate(out.join("observe.skel.rs"))
        .expect("observer BPF build / skeleton generation failed");

    // ---- 3. counters.rs from intf.h
    let intf = fs::read_to_string(bpf_dir.join("intf.h")).unwrap();
    let mut names = Vec::new();
    for line in intf.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("AEGIS_CNT_") {
            let (ident, tail) = rest
                .split_once(',')
                .expect("AEGIS_CNT_* line must end with ','");
            let desc = tail
                .split_once("/*")
                .map(|(_, d)| d.trim_end_matches("*/").trim())
                .unwrap_or("");
            names.push((ident.to_lowercase(), desc.replace('"', "'")));
        }
    }
    assert!(!names.is_empty(), "no AEGIS_CNT_* found in intf.h");
    let mut src = String::from("/// Generated from scheduler/bpf/intf.h — do not edit.\n");
    src += "pub const COUNTER_NAMES: &[(&str, &str)] = &[\n";
    for (n, d) in &names {
        src += &format!("    (\"{n}\", \"{d}\"),\n");
    }
    src += "];\n";
    // #define AEGIS_SLICE_MIN_NS	(50ULL * 1000)	/* ... */  ->  pub const SLICE_MIN_NS: u64 = 50000;
    for line in intf.lines() {
        if let Some(rest) = line.trim().strip_prefix("#define AEGIS_SLICE_") {
            let mut it = rest.split_whitespace();
            let name = it.next().unwrap();
            let expr = rest[name.len()..].split("/*").next().unwrap();
            let val: u64 = expr
                .trim()
                .trim_matches(|c| c == '(' || c == ')')
                .split('*')
                .map(|f| {
                    f.trim()
                        .trim_end_matches("ULL")
                        .parse::<u64>()
                        .expect("slice const")
                })
                .product();
            src += &format!("pub const SLICE_{name}: u64 = {val};\n");
        }
    }
    fs::write(out.join("counters.rs"), src).unwrap();

    // ---- 4. scx_enums.rs from the vendored enums.autogen.h + what the object really uses.
    // The BPF code reads sched_ext constants through `__SCX_*` rodata globals; every use is a
    // relocation against that symbol in the object, so `llvm-readelf -r` tells exactly which
    // ones matter. Used ones are resolved strictly; unused ones may be absent (they are on
    // 7.2.11: the kernel's own enums.autogen.h lags the kernel) and are reported, not hidden.
    let enums = fs::read_to_string(bpf_dir.join("include/scx/enums.autogen.h")).unwrap();
    gen_enums(
        &out.join("aegis.bpf.o"),
        &enums,
        "crate::bpf::types::rodata",
        &out.join("scx_enums.rs"),
    );
    gen_enums(
        &out.join("textbook.bpf.o"),
        &enums,
        "crate::bpf::types::rodata",
        &out.join("textbook_enums.rs"),
    );
}

/// `scx_enums.rs`-style setters for every `__SCX_*` rodata constant of one BPF object.
fn gen_enums(obj: &Path, enums: &str, rodata_ty: &str, dest: &Path) {
    let relocs = Command::new("llvm-readelf")
        .args(["-r"])
        .arg(obj)
        .output()
        .expect("llvm-readelf (from llvm) is required");
    assert!(relocs.status.success(), "llvm-readelf -r failed");
    let relocs = String::from_utf8_lossy(&relocs.stdout);
    let mut used: Vec<String> = relocs
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter_map(|w| w.strip_prefix("__SCX_"))
        .map(|w| format!("SCX_{w}"))
        .collect();
    used.sort();
    used.dedup();
    assert!(
        used.iter().any(|u| u == "SCX_DSQ_LOCAL"),
        "relocation scan found no SCX_DSQ_LOCAL use: scanner broken?"
    );

    let mut src = String::from(
        "/// Generated from scheduler/bpf/include/scx/enums.autogen.h — do not edit.\n\
         /// (BTF enum type, enumerator) pairs whose values the BPF side reads from rodata.\n\
         pub const SCX_ENUMS: &[(&str, &str)] = &[\n",
    );
    let mut setters = format!(
        "/// Set every `__SCX_*` rodata constant. `lookup(type, name, used_by_bpf)` decides the\n\
         /// policy (strict for used ones).\n\
         pub fn apply_scx_enums(\n    rodata: &mut {rodata_ty},\n    \
         lookup: &dyn Fn(&str, &str, bool) -> anyhow::Result<u64>,\n) -> anyhow::Result<()> {{\n",
    );
    let mut n = 0;
    for line in enums.lines() {
        // SCX_ENUM_SET(skel, scx_public_consts, SCX_SLICE_DFL); \
        if let Some(rest) = line.trim().strip_prefix("SCX_ENUM_SET(skel,") {
            let inner = rest.split(')').next().unwrap();
            let mut parts = inner.split(',').map(str::trim);
            let (ty, name) = (parts.next().unwrap(), parts.next().unwrap());
            let is_used = used.iter().any(|u| u == name);
            src += &format!("    (\"{ty}\", \"{name}\"),\n");
            setters +=
                &format!("    rodata.__{name} = lookup(\"{ty}\", \"{name}\", {is_used})?;\n");
            n += 1;
        }
    }
    assert!(n > 0, "no SCX_ENUM_SET found");
    src += "];\n\n";
    src +=
        "/// `__SCX_*` constants actually referenced by the BPF object (from its relocations).\n";
    src += &format!("pub const SCX_ENUMS_USED: &[&str] = &{used:?};\n\n");
    src += &setters;
    src += "    Ok(())\n}\n";
    fs::write(dest, src).unwrap();
}
fn find_bpftool(repo: &Path) -> PathBuf {
    if let Ok(p) = env::var("AEGIS_BPFTOOL") {
        return p.into();
    }
    if let Ok(o) = Command::new("sh")
        .args(["-c", "command -v bpftool"])
        .output()
    {
        let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if o.status.success() && !s.is_empty() {
            return s.into();
        }
    }
    let local = repo.join("third_party/linux/tools/sched_ext/build/sbin/bpftool");
    if local.exists() {
        return local;
    }
    panic!("bpftool not found: set AEGIS_BPFTOOL, install it, or run scripts/fetch-third-party.sh");
}

/// clang's default system include dirs as `-idirafter` (same trick as tools/sched_ext/Makefile:
/// '-target bpf' otherwise misses asm/ and sys/ headers on some distros).
fn clang_sys_includes() -> Vec<String> {
    let out = Command::new("clang")
        .args(["-v", "-E", "-"])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("clang");
    let text = String::from_utf8_lossy(&out.stderr);
    let mut on = false;
    let mut v = Vec::new();
    for l in text.lines() {
        if l.contains("<...> search starts here:") {
            on = true;
        } else if l.contains("End of search list.") {
            break;
        } else if on && l.starts_with(' ') {
            v.push(format!("-idirafter{}", l.trim()));
        }
    }
    v
}

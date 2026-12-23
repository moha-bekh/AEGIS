//! `learn` (Phase 15, `docs/phase-15.md`): dataset from taskwin traces, leave-one-workload-out
//! evaluation of a depth-bounded integer tree against the rule classifier r3, codegen (C header
//! + Rust mirror) and bit-exact checks of both against the in-memory tree.

use super::CmdError;
use crate::input::Taskwin;
use crate::learn::{
    EvalStats, F_RULE_CPU, F_RULE_LAT, FEATURES, LabelParams, NF, Sample, TrainParams, Tree,
    codegen_c, codegen_rs, evaluate, late_table, render, rows_for, samples_of_file, train,
};
use crate::learned_tree_gen;
use crate::util::Table;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;

pub const LEARN_USAGE: &str = "\
usage: aegis-analyze learn (--taskwin F.jsonl ... | --taskwin-list LIST) [options]
  dataset: one sample per task window; features = ADR 0009 r3 values at the window close,
           label from the task's next window (POS: mean burst <= --pos-burst-us and >= 1
           wakeup; NEG: mean burst >= --neg-burst-us; otherwise unlabeled)
  --depths 2,3,4,5      depths of the leave-one-workload-out sweep (default 2,3,4,5)
  --depth N             depth of the final tree (default 4)
  --min-leaf F          minimum leaf weight, fraction of the training weight (default 0.01)
  --miss-cost X         weight multiplier of positive samples (default 1)
  --no-rule-feats       do not let the tree split on the rule classifier's decision
  --features a,b,...    only these features may be split on (names: see the JSON `features`)
  --root FEATURE        force the root split on FEATURE (arbitration: --root rule_lat)
  --pos-burst-us N --neg-burst-us N --late-bucket N   label/outcome thresholds (2000 4000 11)
  --emit-c PATH --emit-rs PATH   write the final tree as C header / Rust mirror
  --check-c BIN         run the compiled C harness (analysis/tools/lt_check.c) on every sample
                        and require bit-exact agreement (long_pm and decision); exit 3 if not
  --dump CSV            write the dataset (features, label, outcome fields)
  --json OUT            machine-readable results";

#[derive(Default)]
struct LArgs {
    files: Vec<String>,
    depths: Vec<usize>,
    depth: usize,
    tp: TrainParams,
    lp: LabelParams,
    emit_c: Option<String>,
    emit_rs: Option<String>,
    check_c: Option<String>,
    dump: Option<String>,
    json: Option<String>,
}

fn parse(rest: &[String]) -> Result<LArgs, CmdError> {
    let mut a = LArgs {
        depths: vec![2, 3, 4, 5],
        depth: 4,
        ..Default::default()
    };
    let mut it = rest.iter();
    let num = |v: Option<&String>, f: &str| -> Result<u64, CmdError> {
        v.ok_or_else(|| CmdError::Usage(format!("{f} needs a value")))?
            .parse::<u64>()
            .map_err(|_| CmdError::Usage(format!("bad value for {f}")))
    };
    while let Some(f) = it.next() {
        match f.as_str() {
            "--taskwin" => a.files.push(
                it.next()
                    .ok_or(CmdError::Usage("--taskwin F".into()))?
                    .clone(),
            ),
            "--taskwin-list" => {
                let p = it
                    .next()
                    .ok_or(CmdError::Usage("--taskwin-list F".into()))?;
                let t =
                    std::fs::read_to_string(p).map_err(|e| CmdError::Input(format!("{p}: {e}")))?;
                a.files.extend(
                    t.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !l.starts_with('#'))
                        .map(String::from),
                );
            }
            "--depths" => {
                let v = it.next().ok_or(CmdError::Usage("--depths".into()))?;
                a.depths = v
                    .split(',')
                    .map(|x| {
                        x.parse()
                            .map_err(|_| CmdError::Usage("bad --depths".into()))
                    })
                    .collect::<Result<_, _>>()?;
            }
            "--depth" => a.depth = num(it.next(), f)? as usize,
            "--min-leaf" => {
                a.tp.min_leaf_frac = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or(CmdError::Usage("bad --min-leaf".into()))?
            }
            "--miss-cost" => {
                a.tp.miss_cost = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or(CmdError::Usage("bad --miss-cost".into()))?
            }
            "--no-rule-feats" => {
                a.tp.allowed[F_RULE_LAT] = false;
                a.tp.allowed[F_RULE_CPU] = false;
            }
            "--features" => {
                let v = it.next().ok_or(CmdError::Usage("--features a,b".into()))?;
                a.tp.allowed = [false; NF];
                for name in v.split(',') {
                    let i = FEATURES
                        .iter()
                        .position(|f| *f == name.trim())
                        .ok_or_else(|| CmdError::Usage(format!("unknown feature {name}")))?;
                    a.tp.allowed[i] = true;
                }
            }
            "--root" => {
                let v = it.next().ok_or(CmdError::Usage("--root FEATURE".into()))?;
                a.tp.root = Some(
                    FEATURES
                        .iter()
                        .position(|f| *f == v.as_str())
                        .ok_or_else(|| CmdError::Usage(format!("unknown feature {v}")))?,
                );
            }
            "--pos-burst-us" => a.lp.pos_burst_us = num(it.next(), f)?,
            "--neg-burst-us" => a.lp.neg_burst_us = num(it.next(), f)?,
            "--late-bucket" => a.lp.late_bucket = num(it.next(), f)? as usize,
            "--emit-c" => a.emit_c = it.next().cloned(),
            "--emit-rs" => a.emit_rs = it.next().cloned(),
            "--check-c" => a.check_c = it.next().cloned(),
            "--dump" => a.dump = it.next().cloned(),
            "--json" => a.json = it.next().cloned(),
            "-h" | "--help" => return Err(CmdError::Usage("help".into())),
            x => return Err(CmdError::Usage(format!("learn: unknown option {x}"))),
        }
    }
    if a.files.is_empty() {
        return Err(CmdError::Usage("learn: no --taskwin".into()));
    }
    Ok(a)
}

fn pct(a: u64, b: u64) -> String {
    if b == 0 {
        "-".into()
    } else {
        format!("{:.1}", 100.0 * a as f64 / b as f64)
    }
}

/// FNV-1a over the reachable structure: identifies a tree in provenance comments.
fn tree_hash(t: &Tree) -> u64 {
    fn h(t: &Tree, i: usize, acc: &mut u64) {
        let n = &t.nodes[i];
        let mut eat = |v: u64| {
            for b in v.to_le_bytes() {
                *acc ^= u64::from(b);
                *acc = acc.wrapping_mul(0x100000001b3);
            }
        };
        match n.leaf {
            Some(d) => eat(2 + u64::from(d)),
            None => {
                eat(n.feat as u64);
                eat(n.thr);
                h(t, n.left, acc);
                h(t, n.right, acc);
            }
        }
    }
    let mut acc = 0xcbf29ce484222325;
    h(t, 0, &mut acc);
    acc
}

fn stats_row(name: &str, e: &EvalStats) -> Vec<String> {
    vec![
        name.to_string(),
        e.windows.to_string(),
        e.pos.to_string(),
        e.neg.to_string(),
        pct(e.agree, e.windows),
        pct(e.rule.correct, e.rule.labeled),
        pct(e.tree.correct, e.tree.labeled),
        format!("{} / {}", e.rule.missed, e.tree.missed),
        format!("{} / {}", e.rule.missed_wakes, e.tree.missed_wakes),
        format!("{} / {}", e.rule.harmful, e.tree.harmful),
        format!(
            "{:.0} / {:.0}",
            e.rule.harmful_cpu_ms, e.tree.harmful_cpu_ms
        ),
        format!("{} / {}", e.rule.flips, e.tree.flips),
    ]
}

const STATS_HDR: [&str; 12] = [
    "set",
    "windows",
    "POS",
    "NEG",
    "agree%",
    "rule acc%",
    "tree acc%",
    "missed r/t",
    "missed wakes r/t",
    "harmful r/t",
    "harmful cpu ms r/t",
    "flips r/t",
];

/// Leave-one-group-out: one tree per held-out group, each sample decided by the tree that did
/// not see its group. Returns the decisions (rule decision where the group could not be held out).
fn lowo(
    samples: &[Sample],
    groups: &[String],
    tp: &TrainParams,
) -> (Vec<bool>, BTreeMap<String, Tree>) {
    let mut dec: Vec<bool> = samples.iter().map(|s| s.rule_lat).collect();
    let mut trees = BTreeMap::new();
    for g in groups {
        let rows = rows_for(samples, |s| &s.group != g, tp);
        let t = train(&rows, tp);
        for (i, s) in samples.iter().enumerate() {
            if &s.group == g {
                dec[i] = t.decide(&s.feat);
            }
        }
        trees.insert(g.clone(), t);
    }
    (dec, trees)
}

/// Macro average over groups of an error count normalised by labeled windows.
fn macro_err(samples: &[Sample], dec: &[bool], groups: &[String]) -> (f64, f64) {
    let (mut r, mut t, mut n) = (0.0, 0.0, 0.0);
    for g in groups {
        let e = evaluate(samples, dec, |s| &s.group == g);
        if e.rule.labeled == 0 {
            continue;
        }
        r += (e.rule.labeled - e.rule.correct) as f64 / e.rule.labeled as f64;
        t += (e.tree.labeled - e.tree.correct) as f64 / e.tree.labeled as f64;
        n += 1.0;
    }
    (100.0 * r / n, 100.0 * t / n)
}

fn check_c(bin: &str, samples: &[Sample], tree: &Tree) -> Result<(u64, u64), CmdError> {
    let dir = std::env::temp_dir().join(format!("aegis-learn-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let inp = dir.join("lt_in.txt");
    let mut s = String::new();
    for x in samples {
        for v in x.feat {
            s.push_str(&v.to_string());
            s.push(' ');
        }
        s.push_str(&x.bursts_n.to_string());
        for h in x.hist_long {
            s.push(' ');
            s.push_str(&h.to_string());
        }
        s.push(' ');
        s.push_str(&x.open_burst_ns.to_string());
        s.push('\n');
    }
    std::fs::write(&inp, s).map_err(|e| e.to_string())?;
    let out = std::process::Command::new(bin)
        .stdin(std::fs::File::open(&inp).map_err(|e| e.to_string())?)
        .output()
        .map_err(|e| CmdError::Input(format!("{bin}: {e}")))?;
    let _ = std::fs::remove_dir_all(&dir);
    if !out.status.success() {
        return Err(CmdError::Input(format!("{bin} failed")));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() != samples.len() {
        return Err(CmdError::Check(format!(
            "C harness: {} lines for {} samples",
            lines.len(),
            samples.len()
        )));
    }
    let (mut bad_pm, mut bad_dec) = (0, 0);
    for (l, x) in lines.iter().zip(samples) {
        let mut it = l
            .split_whitespace()
            .map(|v| v.parse::<u64>().unwrap_or(u64::MAX));
        let (pm, d) = (it.next().unwrap_or(u64::MAX), it.next().unwrap_or(u64::MAX));
        bad_pm += u64::from(pm != x.feat[crate::learn::F_LONG_PM]);
        bad_dec += u64::from(d != u64::from(tree.decide(&x.feat)));
    }
    Ok((bad_pm, bad_dec))
}

pub(super) fn cmd_learn(rest: &[String]) -> Result<(), CmdError> {
    let a = parse(rest)?;
    let mut samples = Vec::new();
    let mut task = 0;
    let mut files = Vec::new();
    for (i, p) in a.files.iter().enumerate() {
        let tw = Taskwin::load(p)?;
        if tw.lost() > 0 {
            println!("!!! WARNING: {p}: {} record(s) lost", tw.lost());
        }
        let (mut s, t) = samples_of_file(&tw, p, i, task, &a.lp);
        task = t;
        files.push(json!({"path": p, "samples": s.len(),
            "scheduler": tw.header.as_ref().map(|h| h.scheduler.clone())}));
        samples.append(&mut s);
    }
    let groups: Vec<String> = samples
        .iter()
        .map(|s| s.group.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    // ---- dataset summary
    println!(
        "== dataset: {} files, {} tasks, {} windows",
        a.files.len(),
        task,
        samples.len()
    );
    let mut t = Table::new(&[
        "group",
        "conds",
        "windows",
        "past warm-up",
        "POS",
        "NEG",
        "unlabeled",
        "rule LAT%",
    ])
    .left_align(&[0, 1]);
    for g in &groups {
        let v: Vec<&Sample> = samples.iter().filter(|s| &s.group == g).collect();
        let conds: BTreeSet<&str> = v.iter().map(|s| s.cond.as_str()).collect();
        let pw: Vec<&&Sample> = v.iter().filter(|s| !s.warm).collect();
        let pos = pw.iter().filter(|s| s.label == Some(true)).count();
        let neg = pw.iter().filter(|s| s.label == Some(false)).count();
        let lat = pw.iter().filter(|s| s.rule_lat).count();
        t.row(vec![
            g.clone(),
            conds.into_iter().collect::<Vec<_>>().join(","),
            v.len().to_string(),
            pw.len().to_string(),
            pos.to_string(),
            neg.to_string(),
            (pw.len() - pos - neg).to_string(),
            pct(lat as u64, pw.len() as u64),
        ]);
    }
    print!("{}", t.render());

    // ---- label validation: late wakeups of the next window
    println!(
        "\n== label validation: next-window wakeups with latency >= bucket {} (>= {} us)",
        a.lp.late_bucket,
        if a.lp.late_bucket == 0 {
            0
        } else {
            1u64 << (a.lp.late_bucket - 1)
        }
    );
    let lt = late_table(&samples);
    let mut t = Table::new(&[
        "cond | label | rule",
        "windows",
        "wakeups",
        "late",
        "late %",
    ])
    .left_align(&[0]);
    for (k, c) in &lt {
        t.row(vec![
            k.clone(),
            c.windows.to_string(),
            c.wakeups.to_string(),
            c.late.to_string(),
            pct(c.late, c.wakeups),
        ]);
    }
    print!("{}", t.render());

    // ---- leave-one-workload-out sweep
    println!(
        "\n== leave-one-workload-out (each window decided by a tree that never saw its workload)"
    );
    let mut t = Table::new(&[
        "depth",
        "macro err% rule",
        "macro err% tree",
        "agree%",
        "missed r/t",
        "harmful r/t",
        "flips r/t",
    ]);
    let mut sweep = Vec::new();
    let mut chosen: Option<(Vec<bool>, BTreeMap<String, Tree>)> = None;
    for &d in &a.depths {
        let tp = TrainParams {
            max_depth: d,
            ..a.tp.clone()
        };
        let (dec, trees) = lowo(&samples, &groups, &tp);
        let e = evaluate(&samples, &dec, |_| true);
        let (mr, mt) = macro_err(&samples, &dec, &groups);
        t.row(vec![
            d.to_string(),
            format!("{mr:.2}"),
            format!("{mt:.2}"),
            pct(e.agree, e.windows),
            format!("{} / {}", e.rule.missed, e.tree.missed),
            format!("{} / {}", e.rule.harmful, e.tree.harmful),
            format!("{} / {}", e.rule.flips, e.tree.flips),
        ]);
        sweep.push(
            json!({"depth": d, "macro_err_rule_pct": mr, "macro_err_tree_pct": mt, "pooled": e}),
        );
        if d == a.depth {
            chosen = Some((dec, trees));
        }
    }
    print!("{}", t.render());
    let (dec, trees) = match chosen {
        Some(c) => c,
        None => lowo(
            &samples,
            &groups,
            &TrainParams {
                max_depth: a.depth,
                ..a.tp.clone()
            },
        ),
    };
    println!(
        "\n== per held-out workload, depth {} (r/t = rule / tree)",
        a.depth
    );
    let mut t = Table::new(&STATS_HDR).left_align(&[0]);
    let mut per_group = BTreeMap::new();
    for g in &groups {
        let e = evaluate(&samples, &dec, |s| &s.group == g);
        t.row(stats_row(g, &e));
        per_group.insert(g.clone(), e);
    }
    let pooled = evaluate(&samples, &dec, |_| true);
    t.row(stats_row("ALL (pooled)", &pooled));
    let no_hogs = evaluate(&samples, &dec, |s| s.group != "hogs");
    t.row(stats_row("ALL except hogs", &no_hogs));
    print!("{}", t.render());
    let mut by_cond = BTreeMap::new();
    let conds: BTreeSet<String> = samples.iter().map(|s| s.cond.clone()).collect();
    let mut t = Table::new(&STATS_HDR).left_align(&[0]);
    for c in &conds {
        let e = evaluate(&samples, &dec, |s| &s.cond == c && s.group != "hogs");
        t.row(stats_row(c, &e));
        by_cond.insert(c.clone(), e);
    }
    println!("\n== per condition (held-out decisions, hogs excluded)");
    print!("{}", t.render());

    // ---- final tree on all data
    let tp = TrainParams {
        max_depth: a.depth,
        ..a.tp.clone()
    };
    let rows = rows_for(&samples, |_| true, &tp);
    let tree = train(&rows, &tp);
    let h = tree_hash(&tree);
    let fin: Vec<bool> = samples.iter().map(|s| tree.decide(&s.feat)).collect();
    let ins = evaluate(&samples, &fin, |s| s.group != "hogs");
    println!(
        "\n== final tree (all workloads, depth <= {}): depth {}, {} compares, hash {h:016x}",
        a.depth,
        tree.depth(),
        tree.n_internal()
    );
    print!("{}", render(&tree));
    println!(
        "used features: {}",
        tree.used_features()
            .iter()
            .map(|&f| FEATURES[f])
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("in-sample (NOT a held-out result), hogs excluded:");
    let mut t = Table::new(&STATS_HDR).left_align(&[0]);
    t.row(stats_row("in-sample", &ins));
    print!("{}", t.render());
    let held_out_trees: Vec<String> = trees
        .iter()
        .map(|(g, t)| {
            format!(
                "{g}: depth {} compares {} hash {:016x}",
                t.depth(),
                t.n_internal(),
                tree_hash(t)
            )
        })
        .collect();

    // ---- codegen + checks
    let prov = format!(
        "tree {h:016x}: depth {}, {} compares; {} samples from {} files; label pos<= {} us neg>= {} us; \
         min_leaf {} miss_cost {} depth_max {} root {} features {}",
        tree.depth(),
        tree.n_internal(),
        samples.len(),
        a.files.len(),
        a.lp.pos_burst_us,
        a.lp.neg_burst_us,
        a.tp.min_leaf_frac,
        a.tp.miss_cost,
        a.depth,
        a.tp.root.map_or("-", |r| FEATURES[r]),
        FEATURES
            .iter()
            .zip(a.tp.allowed)
            .filter(|(_, ok)| *ok)
            .map(|(f, _)| *f)
            .collect::<Vec<_>>()
            .join(",")
    );
    if let Some(p) = &a.emit_c {
        std::fs::write(p, codegen_c(&tree, &prov)).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
    }
    if let Some(p) = &a.emit_rs {
        std::fs::write(p, codegen_rs(&tree, &prov)).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
    }
    let gen_matches = learned_tree_gen::PROVENANCE.starts_with(&format!("tree {h:016x}"));
    let mut checks = json!({});
    if gen_matches {
        let bad = samples
            .iter()
            .filter(|s| learned_tree_gen::decide(&s.feat) != tree.decide(&s.feat))
            .count();
        println!(
            "Rust mirror (learned_tree_gen.rs, compiled in): {bad} mismatches on {} samples",
            samples.len()
        );
        checks["rust_mirror_mismatches"] = json!(bad);
        if bad > 0 {
            return Err(CmdError::Check("Rust mirror differs from the tree".into()));
        }
    } else {
        println!(
            "Rust mirror: compiled-in tree is {:?}, not this one: regenerate with --emit-rs and rebuild",
            learned_tree_gen::PROVENANCE
        );
    }
    if let Some(bin) = &a.check_c {
        let (bpm, bd) = check_c(bin, &samples, &tree)?;
        println!(
            "C header (via {bin}): long_pm mismatches {bpm}, decision mismatches {bd} on {} samples",
            samples.len()
        );
        checks["c_long_pm_mismatches"] = json!(bpm);
        checks["c_decision_mismatches"] = json!(bd);
        if bpm + bd > 0 {
            return Err(CmdError::Check("C header differs from the tree".into()));
        }
    }

    if let Some(p) = &a.dump {
        let mut f = std::fs::File::create(p).map_err(|e| format!("{p}: {e}"))?;
        let mut hdr = vec!["group", "cond", "file", "task", "seq", "warm", "rule_lat"];
        hdr.extend(FEATURES.iter());
        hdr.extend([
            "label",
            "next_wakes",
            "next_wl_n",
            "next_wl_late",
            "next_burst_us",
            "next_cpu_ns",
            "lowo_tree",
            "final_tree",
        ]);
        writeln!(f, "{}", hdr.join(",")).map_err(|e| e.to_string())?;
        for (i, s) in samples.iter().enumerate() {
            let feats: Vec<String> = s.feat.iter().map(u64::to_string).collect();
            let lab = match s.label {
                Some(true) => "1",
                Some(false) => "0",
                None => "",
            };
            writeln!(
                f,
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                s.group,
                s.cond,
                s.file,
                s.task,
                s.seq,
                u8::from(s.warm),
                u8::from(s.rule_lat),
                feats.join(","),
                lab,
                s.next_wakes,
                s.next_wl_n,
                s.next_wl_late,
                s.next_burst_us,
                s.next_cpu_ns,
                u8::from(dec[i]),
                u8::from(fin[i])
            )
            .map_err(|e| e.to_string())?;
        }
        println!("wrote {p}");
    }
    if let Some(p) = &a.json {
        let v: Value = json!({
            "schema": "aegis.learn/v1",
            "features": FEATURES, "nf": NF,
            "label_params": a.lp, "train_params": a.tp, "depth": a.depth,
            "files": files, "groups": groups,
            "late_table": lt, "lowo_sweep": sweep,
            "lowo_per_group": per_group, "lowo_pooled": pooled, "lowo_no_hogs": no_hogs,
            "lowo_by_cond": by_cond, "lowo_trees": held_out_trees,
            "final_tree": {"hash": format!("{h:016x}"), "depth": tree.depth(),
                "compares": tree.n_internal(), "nodes": tree.nodes, "render": render(&tree),
                "in_sample_no_hogs": ins},
            "checks": checks,
        });
        let s = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
        std::fs::write(p, s + "\n").map_err(|e| format!("cannot write {p}: {e}"))?;
    }
    Ok(())
}

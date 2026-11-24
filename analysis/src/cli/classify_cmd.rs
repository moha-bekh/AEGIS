//! `classify-replay` and `classify-eval` (ADR 0009 classifier, `docs/phase-03-eval.md`).

use super::{Args, CmdError, to_value, write_json};
use crate::classeval::{Confusion, EvTask, TaskDyn, dynamics, scores, tasks_from_file};
use crate::classify::{CLASSES, Decision, Params, params_for, replay_file};
use crate::input::{Synth, Taskwin};
use crate::util::{Table, fmt_opt, percentile};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn load_tw(path: &str, warnings: &mut Vec<String>) -> Result<Taskwin, CmdError> {
    let tw = Taskwin::load(path)?;
    for w in &tw.warnings {
        eprintln!("aegis-analyze: warning: {w}");
    }
    warnings.extend(tw.warnings.iter().cloned());
    if tw.lost() > 0 {
        println!(
            "!!! WARNING: {path}: {} taskwin record(s) LOST: the replay of the affected tasks \
             cannot match the BPF state",
            tw.lost()
        );
    }
    Ok(tw)
}

/// Short run name: file basename without `.taskwin.jsonl` / `.jsonl`.
pub(super) fn run_name(path: &str) -> String {
    let b = path.rsplit('/').next().unwrap_or(path);
    b.trim_end_matches(".jsonl")
        .trim_end_matches(".taskwin")
        .to_string()
}

fn params_desc(p: &Params, defaults: bool) -> String {
    let d = Params {
        rev: p.rev,
        window_ns: p.window_ns,
        ..Params::default()
    };
    let mut diffs = Vec::new();
    let (a, b) = (to_value(p), to_value(&d));
    if let (Value::Object(a), Value::Object(b)) = (a, b) {
        for (k, v) in &a {
            if b.get(k) != Some(v) {
                diffs.push(format!("{k}={v}"));
            }
        }
    }
    format!(
        "ADR 0009 r{} {}  (W = {:.1} ms)",
        p.rev,
        if defaults {
            "defaults".to_string()
        } else {
            format!("OVERRIDDEN: {}", diffs.join(" "))
        },
        p.window_ns as f64 / 1e6
    )
}

fn dec_cell(d: &Decision) -> String {
    format!(
        "{}/{} conf={} pend={} chg={} e_cpu={} e_wake={} e_lburst={} e_blk={} e_dfrac={} obs={}",
        d.class_name(),
        d.rule_name(),
        d.confidence,
        d.pending,
        d.class_changes,
        d.e_cpu,
        d.e_wake,
        d.e_lburst,
        d.e_blk,
        d.e_dfrac,
        d.obs_ns
    )
}

// ---------------------------------------------------------------------------
// classify-replay
// ---------------------------------------------------------------------------

pub(super) fn cmd_classify_replay(a: &Args) -> Result<(), CmdError> {
    if a.taskwin.is_empty() {
        return Err(CmdError::Usage("--taskwin is required".into()));
    }
    let mut warnings = Vec::new();
    let mut files = Vec::new();
    let (mut tot_cmp, mut tot_mis, mut any_def, mut tot_win) = (0usize, 0usize, false, 0usize);
    let mut t = Table::new(&[
        "file",
        "tasks",
        "windows",
        "compared",
        "mismatches",
        "no_bpf",
    ]);
    for path in &a.taskwin {
        let tw = load_tw(path, &mut warnings)?;
        let (p, defaults) = params_for(&tw, &a.params).map_err(CmdError::Usage)?;
        let r = replay_file(&tw, &p, defaults);
        println!("{}: {}", run_name(path), params_desc(&p, defaults));
        any_def |= defaults;
        tot_win += r.windows.len();
        if defaults {
            tot_cmp += r.compared;
            tot_mis += r.mismatches;
        }
        t.row(vec![
            run_name(path),
            r.tasks.to_string(),
            r.windows.len().to_string(),
            r.compared.to_string(),
            if defaults {
                r.mismatches.to_string()
            } else {
                "n/c".into()
            },
            r.no_bpf_decision.to_string(),
        ]);
        let mis: Vec<_> = r
            .windows
            .iter()
            .filter(|w| !w.mismatched_fields.is_empty())
            .collect();
        for w in mis.iter().take(5) {
            println!(
                "  MISMATCH pid {} ({}) win [{}, {}] fields {:?}\n    replay: {}\n    bpf:    {}",
                w.pid,
                w.comm,
                w.win_start_ns,
                w.win_end_ns,
                w.mismatched_fields,
                dec_cell(&w.replay),
                w.bpf.as_ref().map_or("-".into(), dec_cell)
            );
        }
        if a.windows {
            let mut wt = Table::new(&[
                "pid", "comm", "t.ms", "d.ms", "reason", "class", "rule", "conf", "pend", "chg",
                "e_cpu", "e_wake", "e_lburst", "e_blk", "e_dfrac", "bpf",
            ])
            .left_align(&[1, 4, 5, 6, 15]);
            let t0 = r.windows.iter().map(|w| w.win_start_ns).min().unwrap_or(0);
            for w in &r.windows {
                let d = &w.replay;
                wt.row(vec![
                    w.pid.to_string(),
                    w.comm.clone(),
                    format!("{:.1}", (w.win_start_ns - t0) as f64 / 1e6),
                    format!(
                        "{:.1}",
                        w.win_end_ns.saturating_sub(w.win_start_ns) as f64 / 1e6
                    ),
                    w.reason.clone(),
                    d.class_name().into(),
                    d.rule_name().into(),
                    d.confidence.to_string(),
                    d.pending.to_string(),
                    d.class_changes.to_string(),
                    d.e_cpu.to_string(),
                    d.e_wake.to_string(),
                    d.e_lburst.to_string(),
                    d.e_blk.to_string(),
                    d.e_dfrac.to_string(),
                    match (&w.bpf, defaults) {
                        (None, _) => "-".into(),
                        (Some(_), false) => "n/c".into(),
                        (Some(_), true) if w.mismatched_fields.is_empty() => "=".into(),
                        (Some(b), true) => format!("DIFF {}/{}", b.class_name(), b.rule_name()),
                    },
                ]);
            }
            print!("{}", wt.render());
        }
        files.push(json!({
            "taskwin": path,
            "header": tw.header,
            "end": tw.end,
            "lost": tw.lost(),
            "replay": to_value(&r),
        }));
    }
    print!("{}", t.render());
    let verdict = if !any_def {
        "NOT CHECKED (parameters overridden)".to_string()
    } else if tot_mis == 0 && tot_cmp > 0 {
        format!("OK: {tot_cmp} windows compared, 0 mismatch")
    } else if tot_cmp == 0 {
        "NOT CHECKED (no BPF decision in the files: taskwin/v1?)".to_string()
    } else {
        format!("FAILED: {tot_mis} of {tot_cmp} windows differ")
    };
    println!("windows replayed: {tot_win}  EQUIVALENCE {verdict}");
    let v = json!({
        "tool": "aegis-analyze",
        "version": env!("CARGO_PKG_VERSION"),
        "command": "classify-replay",
        "params_overrides": a.params,
        "warnings": warnings,
        "result": {
            "compared": tot_cmp,
            "mismatches": tot_mis,
            "equivalence": verdict,
            "files": files,
        },
    });
    write_json(a, &v)?;
    if any_def && tot_mis > 0 {
        return Err(CmdError::Check(format!(
            "equivalence check failed: {tot_mis} mismatching window(s)"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// classify-eval
// ---------------------------------------------------------------------------

const EVAL_TRUE: [usize; 3] = [1, 2, 3];

fn pct(v: Option<f64>) -> String {
    fmt_opt(v.map(|x| 100.0 * x), 1)
}

fn ms(ns: u64) -> String {
    format!("{:.0}", ns as f64 / 1e6)
}

fn confusion_table(m: &Confusion, time: bool) -> String {
    let mut head = vec!["true \\ pred"];
    head.extend(CLASSES.iter().copied());
    head.push("total");
    let mut t = Table::new(&head);
    for &tc in &EVAL_TRUE {
        let row = if time { m.ns[tc] } else { m.windows[tc] };
        let tot: u64 = row.iter().sum();
        if tot == 0 {
            continue;
        }
        let cell = |x: u64| {
            if time {
                format!("{:.2}", x as f64 / 1e9)
            } else {
                x.to_string()
            }
        };
        let mut r = vec![CLASSES[tc].to_string()];
        r.extend(row.iter().map(|x| cell(*x)));
        r.push(cell(tot));
        t.row(r);
    }
    t.render()
}

#[derive(Default)]
struct VariantAgg {
    m: Confusion,
    tasks: usize,
    warmup: Vec<f64>,
    changes: usize,
    classified_ns: u64,
    rates: Vec<f64>,
}

pub(super) fn cmd_classify_eval(a: &Args) -> Result<(), CmdError> {
    if a.taskwin.is_empty() || a.synth.is_empty() {
        return Err(CmdError::Usage(
            "--taskwin and --synth are required (one or more each)".into(),
        ));
    }
    let mut warnings = Vec::new();
    let mut synths = Vec::new();
    for p in &a.synth {
        let (s, w) = Synth::load(p)?;
        for x in &w {
            eprintln!("aegis-analyze: warning: {x}");
        }
        warnings.extend(w);
        synths.push(s);
    }
    let use_replay = a.replay || !a.params.is_empty();
    let mut tasks: Vec<EvTask> = Vec::new();
    let mut source = String::from("BPF classes recorded in the files");
    for path in &a.taskwin {
        let tw = load_tw(path, &mut warnings)?;
        let params = if use_replay {
            let (p, def) = params_for(&tw, &a.params).map_err(CmdError::Usage)?;
            source = format!("REPLAYED, {}", params_desc(&p, def));
            Some(p)
        } else {
            None
        };
        let n0 = tasks.len();
        let mut w = Vec::new();
        tasks.extend(tasks_from_file(
            &run_name(path),
            &tw,
            &synths,
            &a.cpu_comm,
            params.as_ref(),
            &mut w,
        ));
        if tasks.len() == n0 {
            w.push(format!(
                "{path}: no evaluated thread (no matching synth file?)"
            ));
        }
        for x in &w {
            eprintln!("aegis-analyze: warning: {x}");
        }
        warnings.extend(w);
    }
    println!("classes: {source}");
    println!(
        "files: {}  synth: {}  evaluated threads: {}",
        a.taskwin.len(),
        synths.len(),
        tasks.len()
    );

    let dyns: Vec<TaskDyn> = tasks.iter().map(dynamics).collect();
    let mut all = Confusion::default();
    let mut per_var: BTreeMap<String, VariantAgg> = BTreeMap::new();
    for (t, d) in tasks.iter().zip(&dyns) {
        let va = per_var.entry(t.variant.clone()).or_default();
        va.tasks += 1;
        for w in &t.wins {
            all.add(w);
            va.m.add(w);
        }
        if let Some(x) = d.warmup_ns {
            va.warmup.push(x as f64 / 1e6);
        }
        va.changes += d.changes_after_warmup;
        va.classified_ns += d.classified_ns;
        if d.classified_ns > 0 {
            va.rates
                .push(d.changes_after_warmup as f64 / (d.classified_ns as f64 / 1e9));
        }
    }

    println!("\nConfusion matrix, windows (rows: expected class, columns: decision)");
    print!("{}", confusion_table(&all, false));
    println!("\nConfusion matrix, time-weighted (seconds of window duration)");
    print!("{}", confusion_table(&all, true));
    let sc = scores(&all);
    println!(
        "\nPer class, over windows decided (unknown excluded); P/R = by windows, Pt/Rt = by time"
    );
    let mut t = Table::new(&["class", "true win", "pred win", "P%", "R%", "Pt%", "Rt%"]);
    for c in &sc.per_class {
        t.row(vec![
            c.class.into(),
            c.true_windows.to_string(),
            c.predicted_windows.to_string(),
            pct(c.precision),
            pct(c.recall),
            pct(c.precision_time),
            pct(c.recall_time),
        ]);
    }
    print!("{}", t.render());
    println!(
        "windows {}  excluded (no truth) {}  unknown {} ({}% of windows, {}% of time)  \
         accuracy after warm-up {}% (time {}%)  incl. unknown {}%",
        sc.windows,
        all.excluded_windows,
        sc.unknown_windows,
        pct(sc.unknown_share),
        pct(sc.unknown_share_time),
        pct(sc.accuracy),
        pct(sc.accuracy_time),
        pct(sc.accuracy_incl_unknown)
    );

    println!(
        "\nPer variant (warm-up = first decided window close - observation start; changes = \
         class changes after warm-up; rate = changes per task per second of decided time)"
    );
    let mut t = Table::new(&[
        "variant",
        "threads",
        "win",
        "unk%",
        "acc%",
        "acc.t%",
        "warmup.ms",
        "changes",
        "rate/s",
        "decided time by class (%): int/cpu/slp/mix",
    ])
    .left_align(&[0, 9]);
    let mut steady_changes = 0usize;
    let mut steady_ns = 0u64;
    let mut var_json = Vec::new();
    for (name, va) in &per_var {
        let s = scores(&va.m);
        let mut by_class = [0u64; 5];
        for tc in 0..5 {
            for (pc, slot) in by_class.iter_mut().enumerate() {
                *slot += va.m.ns[tc][pc];
            }
        }
        let decided: u64 = by_class[1..].iter().sum();
        let dist: Vec<String> = (1..5)
            .map(|c| {
                if decided == 0 {
                    "-".into()
                } else {
                    format!("{:.0}", 100.0 * by_class[c] as f64 / decided as f64)
                }
            })
            .collect();
        let rate = if va.classified_ns > 0 {
            Some(va.changes as f64 / (va.classified_ns as f64 / 1e9))
        } else {
            None
        };
        if !name.starts_with("mixed") && !name.starts_with("comm:") {
            steady_changes += va.changes;
            steady_ns += va.classified_ns;
        }
        t.row(vec![
            name.clone(),
            va.tasks.to_string(),
            s.windows.to_string(),
            pct(s.unknown_share),
            pct(s.accuracy),
            pct(s.accuracy_time),
            fmt_opt(
                if va.warmup.is_empty() {
                    None
                } else {
                    Some(va.warmup.iter().sum::<f64>() / va.warmup.len() as f64)
                },
                0,
            ),
            va.changes.to_string(),
            fmt_opt(rate, 3),
            dist.join("/"),
        ]);
        var_json.push(json!({
            "variant": name, "threads": va.tasks, "scores": to_value(&s),
            "confusion": to_value(&va.m), "changes_after_warmup": va.changes,
            "decided_ns": va.classified_ns, "rate_per_task_s": rate,
            "warmup_ms": va.warmup,
        }));
    }
    print!("{}", t.render());
    let steady_rate = if steady_ns > 0 {
        Some(steady_changes as f64 / (steady_ns as f64 / 1e9))
    } else {
        None
    };
    println!(
        "steady workloads: {steady_changes} class change(s) after warm-up over {:.1} s of \
         decided thread time => {} changes/(task*s)",
        steady_ns as f64 / 1e9,
        fmt_opt(steady_rate, 4)
    );

    // ---- mixed: phase changes ----
    let mut mixed_rows = Vec::new();
    let mut t = Table::new(&[
        "run",
        "tid",
        "#",
        "change",
        "t.ms",
        "delay.ms",
        "intermediate (class:ms)",
        "relapses (class:ms)",
        "unjust.",
    ])
    .left_align(&[0, 3, 6, 7]);
    #[derive(Default)]
    struct MixAgg {
        changes: usize,
        missed: usize,
        held: usize,
        delays: Vec<f64>,
        unjust: usize,
        inter_runs: usize,
        inter_ns: u64,
        inter_max: u64,
        relapse_runs: usize,
        relapse_ns: u64,
    }
    let mut mix: BTreeMap<String, MixAgg> = BTreeMap::new();
    let runs_str = |r: &[crate::classeval::Run]| {
        if r.is_empty() {
            "-".to_string()
        } else {
            r.iter()
                .map(|x| format!("{}:{}", x.class, ms(x.dur_ns)))
                .collect::<Vec<_>>()
                .join(" ")
        }
    };
    for (task, d) in tasks.iter().zip(&dyns) {
        if task.kind != "mixed" {
            continue;
        }
        let agg = mix.entry(task.variant.clone()).or_default();
        for p in &d.phases {
            // phase 0 = acquisition (includes warm-up): unjustified changes still count
            agg.unjust += p.unjustified_changes;
            agg.inter_runs += p.intermediate.len();
            agg.relapse_runs += p.relapses.len();
            for r in &p.intermediate {
                agg.inter_ns += r.dur_ns;
                agg.inter_max = agg.inter_max.max(r.dur_ns);
            }
            agg.relapse_ns += p.relapses.iter().map(|r| r.dur_ns).sum::<u64>();
            if p.index > 0 {
                agg.changes += 1;
                match p.delay_ns {
                    Some(_) if p.held => agg.held += 1,
                    Some(x) => agg.delays.push(x as f64 / 1e6),
                    None => agg.missed += 1,
                }
            }
            t.row(vec![
                d.file.clone(),
                d.tid.to_string(),
                p.index.to_string(),
                format!("{} -> {}", p.from.unwrap_or("start"), p.to),
                ms(p.t_ns.saturating_sub(task.truth.phases[0].0)),
                match p.delay_ns {
                    None => "MISSED".into(),
                    Some(x) if p.held => format!("{} (held)", ms(x)),
                    Some(x) => ms(x),
                },
                runs_str(&p.intermediate),
                runs_str(&p.relapses),
                p.unjustified_changes.to_string(),
            ]);
        }
        mixed_rows.push(to_value(d));
    }
    if !mix.is_empty() {
        println!(
            "\nMixed: per phase (# 0 = acquisition from the first phase start, includes warm-up; \
             t = phase start after the first one; delay = close of the first window with the \
             expected class - phase start; intermediate = off-target classes other than the \
             previous phase's before reaching it; held = the expected class was already in \
             force before the phase (previous phase missed), not a reaction; relapse = leaving it afterwards; durations = \
             time the decision was in force)"
        );
        print!("{}", t.render());
        println!(
            "\nMixed: summary per variant (true phase changes only, # >= 1; delay stats \
             exclude missed and held)"
        );
        let mut t = Table::new(&[
            "variant",
            "changes",
            "missed",
            "held",
            "delay.mean",
            "delay.p50",
            "delay.max",
            "unjust.chg",
            "interm.runs",
            "interm.ms.tot",
            "interm.ms.max",
            "relapses",
            "relapse.ms",
        ])
        .left_align(&[0]);
        for (name, m) in &mix {
            let mean = if m.delays.is_empty() {
                None
            } else {
                Some(m.delays.iter().sum::<f64>() / m.delays.len() as f64)
            };
            t.row(vec![
                name.clone(),
                m.changes.to_string(),
                m.missed.to_string(),
                m.held.to_string(),
                fmt_opt(mean, 0),
                fmt_opt(percentile(&m.delays, 0.5), 0),
                fmt_opt(m.delays.iter().copied().reduce(f64::max), 0),
                m.unjust.to_string(),
                m.inter_runs.to_string(),
                ms(m.inter_ns),
                ms(m.inter_max),
                m.relapse_runs.to_string(),
                ms(m.relapse_ns),
            ]);
        }
        print!("{}", t.render());
    }
    // one-line summary for parameter sweeps
    let all_delays: Vec<f64> = mix.values().flat_map(|m| m.delays.clone()).collect();
    let summary = json!({
        "accuracy": sc.accuracy, "accuracy_time": sc.accuracy_time,
        "unknown_share": sc.unknown_share, "steady_changes": steady_changes,
        "steady_rate": steady_rate,
        "mixed_changes": mix.values().map(|m| m.changes).sum::<usize>(),
        "mixed_missed": mix.values().map(|m| m.missed).sum::<usize>(),
        "mixed_held": mix.values().map(|m| m.held).sum::<usize>(),
        "mixed_delay_mean_ms": if all_delays.is_empty() { None } else { Some(all_delays.iter().sum::<f64>() / all_delays.len() as f64) },
        "mixed_delay_max_ms": all_delays.iter().copied().reduce(f64::max),
        "mixed_unjustified_changes": mix.values().map(|m| m.unjust).sum::<usize>(),
        "mixed_intermediate_runs": mix.values().map(|m| m.inter_runs).sum::<usize>(),
        "mixed_intermediate_ms": mix.values().map(|m| m.inter_ns).sum::<u64>() as f64 / 1e6,
        "mixed_relapses": mix.values().map(|m| m.relapse_runs).sum::<usize>(),
    });
    println!(
        "\nSUMMARY acc={}% acc.t={}% unk={}% steady.changes={} steady.rate={} mixed: \
         changes={} missed={} held={} delay.mean={} delay.max={} unjust={} interm={} ({} ms) relapses={}",
        pct(sc.accuracy),
        pct(sc.accuracy_time),
        pct(sc.unknown_share),
        steady_changes,
        fmt_opt(steady_rate, 4),
        summary["mixed_changes"],
        summary["mixed_missed"],
        summary["mixed_held"],
        fmt_opt(summary["mixed_delay_mean_ms"].as_f64(), 0),
        fmt_opt(summary["mixed_delay_max_ms"].as_f64(), 0),
        summary["mixed_unjustified_changes"],
        summary["mixed_intermediate_runs"],
        fmt_opt(summary["mixed_intermediate_ms"].as_f64(), 0),
        summary["mixed_relapses"],
    );
    let v = json!({
        "tool": "aegis-analyze",
        "version": env!("CARGO_PKG_VERSION"),
        "command": "classify-eval",
        "inputs": { "taskwin": a.taskwin, "synth": a.synth },
        "classes": source,
        "params_overrides": a.params,
        "warnings": warnings,
        "result": {
            "confusion": to_value(&all),
            "scores": to_value(&sc),
            "variants": var_json,
            "steady": { "changes": steady_changes, "decided_ns": steady_ns, "rate_per_task_s": steady_rate },
            "mixed_threads": mixed_rows,
            "summary": summary,
        },
    });
    write_json(a, &v)
}

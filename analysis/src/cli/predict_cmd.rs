//! `predict-eval` (ADR 0011 burst predictor, `docs/phase-05-predeval.md`).

use super::classify_cmd::{load_tw, run_name};
use super::{Args, CmdError, to_value, write_json};
use crate::input::Synth;
use crate::predeval::{
    ALPHAS_PM, NAMES, PredAgg, PredSummary, PredTask, SeriesPoint, Status, by_workload, series,
    tasks_from_file,
};
use crate::util::{Table, fmt_opt};
use serde_json::{Value, json};

/// Notes printed under the tables and copied into the JSON output.
pub const NOTES: [&str; 4] = [
    "errors use the prediction made BEFORE each burst was observed (no leakage); \
     the first burst of a task only initialises the predictors and is not scored",
    "MAE% = sum|err| / sum(burst): MAE relative to the mean burst (dominated by long bursts)",
    "MAPE: mean of per-burst |err|/burst, each capped at 1000 %; inflated by tiny bursts, \
     hence MAE reported alongside",
    "no class-mean baseline: the files carry per-window sums only, a predictor needing \
     per-burst values (e.g. mean burst of the task's class) cannot be scored offline",
];

const MAX_OTHER_ROWS: usize = 10;

fn us(v: Option<f64>) -> String {
    fmt_opt(v.map(|x| x / 1e3), 1)
}

fn score_header(first: &[&str]) -> Vec<String> {
    let mut h: Vec<String> = first.iter().map(|s| s.to_string()).collect();
    h.extend(["bursts".into(), "mean.us".into()]);
    for n in NAMES {
        h.push(format!("{n}.MAEus"));
        h.push("MAE%".into());
        h.push("MAPE%".into());
    }
    h.extend(["best.MAE".into(), "best.MAPE".into()]);
    h
}

fn score_cells(s: &PredSummary) -> Vec<String> {
    if s.status != Status::Ok {
        let mut c = vec![s.n.to_string(), s.status.text().into()];
        c.extend(std::iter::repeat_n("-".to_string(), 11));
        return c;
    }
    let mut c = vec![s.n.to_string(), us(s.mean_burst_ns)];
    for p in &s.predictors {
        c.push(us(p.mae_ns));
        c.push(fmt_opt(p.mae_pct_of_mean, 1));
        c.push(fmt_opt(p.mape_pct, 1));
    }
    c.push(s.best_mae.clone().unwrap_or_else(|| "-".into()));
    c.push(s.best_mape.clone().unwrap_or_else(|| "-".into()));
    c
}

fn table(first: &[&str]) -> Table {
    let h = score_header(first);
    let refs: Vec<&str> = h.iter().map(String::as_str).collect();
    let n = first.len();
    let mut left: Vec<usize> = (0..n).collect();
    left.extend([n + 11, n + 12]);
    Table::new(&refs).left_align(&left)
}

fn task_row(t: &PredTask) -> Vec<String> {
    let mut r = vec![
        t.file.clone(),
        t.pid.to_string(),
        t.comm.clone(),
        t.workload.clone(),
    ];
    r.extend(score_cells(&t.agg.summary()));
    r
}

fn task_json(t: &PredTask) -> Value {
    json!({
        "file": t.file, "pid": t.pid, "tgid": t.tgid, "start_time_ns": t.start_time_ns,
        "comm": t.comm, "workload": t.workload, "role": t.role, "labeled": t.labeled(),
        "sums": to_value(&t.agg), "summary": to_value(&t.agg.summary()),
    })
}

fn series_table(pts: &[SeriesPoint]) -> String {
    let mut t = Table::new(&[
        "file",
        "pid",
        "t.ms",
        "d.ms",
        "phase",
        "n",
        "obs.mean.us",
        "pred.before.us",
        "pred.after.us",
        "ewma250.MAEus",
        "ewma500.MAEus",
        "last.MAEus",
    ])
    .left_align(&[0, 4]);
    for p in pts {
        let opt_u = |v: Option<u64>| us(v.map(|x| x as f64));
        let mut r = vec![
            p.file.clone(),
            p.pid.to_string(),
            format!("{:.1}", p.t_ms),
            format!(
                "{:.1}",
                p.win_end_ns.saturating_sub(p.win_start_ns) as f64 / 1e6
            ),
            p.phase.clone().unwrap_or_else(|| "-".into()),
        ];
        if p.has_pred {
            r.extend([
                p.n.to_string(),
                us(p.observed_mean_ns),
                opt_u(p.pred_before_ns),
                opt_u(p.pred_after_ns),
            ]);
            r.extend(p.mae_ns.iter().map(|&m| us(m)));
        } else {
            r.push("no predictor data".into());
        }
        t.row(r);
    }
    t.render()
}

pub(super) fn cmd_predict_eval(a: &Args) -> Result<(), CmdError> {
    if a.taskwin.is_empty() {
        return Err(CmdError::Usage("--taskwin is required".into()));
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
    let mut tasks: Vec<PredTask> = Vec::new();
    let mut files = Vec::new();
    let mut pts: Vec<SeriesPoint> = Vec::new();
    let mut no_data_files = Vec::new();
    for path in &a.taskwin {
        let tw = load_tw(path, &mut warnings)?;
        let name = run_name(path);
        let mut w = Vec::new();
        let ft = tasks_from_file(&name, &tw, &synths, &mut w);
        let mut fa = PredAgg::default();
        for t in &ft {
            fa.merge(&t.agg);
        }
        let st = fa.summary().status;
        if st == Status::NoPredictorData {
            no_data_files.push(name.clone());
            w.push(format!(
                "{path}: no predictor data (no window has a pred object: file older than \
                 ADR 0011?)"
            ));
        }
        if let Some(tid) = a.series {
            pts.extend(series(&name, &tw, tid, &synths));
        }
        for x in &w {
            eprintln!("aegis-analyze: warning: {x}");
        }
        warnings.extend(w);
        files.push(json!({"file": name, "path": path, "windows": fa.windows,
                          "pred_windows": fa.pred_windows, "status": st}));
        tasks.extend(ft);
    }

    println!(
        "predict-eval: burst predictors of ADR 0011, scored per burst against the prediction \
         made before it"
    );
    println!(
        "predictors: {}",
        NAMES
            .iter()
            .zip(ALPHAS_PM)
            .map(|(n, a)| format!("{n} (alpha {a} permille)"))
            .collect::<Vec<_>>()
            .join(", ")
            + "; last = alpha 1000 = last value"
    );
    let labeled = tasks.iter().filter(|t| t.labeled()).count();
    let with_data = tasks
        .iter()
        .filter(|t| t.agg.summary().status == Status::Ok)
        .count();
    println!(
        "files: {}  synth: {}  tasks: {} (synth-labeled: {labeled}, with scored bursts: \
         {with_data})",
        a.taskwin.len(),
        synths.len(),
        tasks.len()
    );
    for f in &no_data_files {
        println!("{f}: no predictor data");
    }

    let (per_wl, all) = by_workload(&tasks);
    println!("\nPer workload (labels from --synth; threads absent from every synth file: other)");
    let mut t = table(&["workload", "tasks"]);
    for (wl, (n, agg)) in &per_wl {
        let mut r = vec![wl.clone(), n.to_string()];
        r.extend(score_cells(&agg.summary()));
        t.row(r);
    }
    let mut r = vec!["ALL".to_string(), tasks.len().to_string()];
    r.extend(score_cells(&all.summary()));
    t.row(r);
    print!("{}", t.render());

    let (lab, other): (Vec<&PredTask>, Vec<&PredTask>) = tasks.iter().partition(|t| t.labeled());
    if !lab.is_empty() {
        println!("\nPer synth-labeled task");
        let mut t = table(&["file", "tid", "comm", "workload"]);
        for x in &lab {
            t.row(task_row(x));
        }
        print!("{}", t.render());
    }
    let mut other: Vec<&PredTask> = other
        .into_iter()
        .filter(|t| t.agg.summary().status == Status::Ok)
        .collect();
    if !other.is_empty() {
        other.sort_by(|x, y| y.agg.n.cmp(&x.agg.n).then(x.pid.cmp(&y.pid)));
        println!(
            "\nOther tasks with scored bursts: {} (top {} by scored bursts; all in --json)",
            other.len(),
            other.len().min(MAX_OTHER_ROWS)
        );
        let mut t = table(&["file", "tid", "comm", "workload"]);
        for x in other.iter().take(MAX_OTHER_ROWS) {
            t.row(task_row(x));
        }
        print!("{}", t.render());
    }

    if let Some(tid) = a.series {
        println!(
            "\nSeries, tid {tid}: alpha-500 prediction at window start (pred.before) and end \
             (pred.after) vs observed mean of the bursts scored in the window"
        );
        if pts.is_empty() {
            let msg = format!("--series {tid}: no window for this tid in the taskwin file(s)");
            println!("{msg}");
            eprintln!("aegis-analyze: warning: {msg}");
            warnings.push(msg);
        } else {
            print!("{}", series_table(&pts));
        }
    }

    println!("\nNotes:");
    for n in NOTES {
        println!("  - {n}");
    }

    let wl_json: Vec<Value> = per_wl
        .iter()
        .map(|(wl, (n, agg))| {
            json!({"workload": wl, "tasks": n, "sums": to_value(agg),
                   "summary": to_value(&agg.summary())})
        })
        .collect();
    let result = json!({
        "predictors": NAMES.iter().zip(ALPHAS_PM)
            .map(|(n, a)| json!({"name": n, "alpha_pm": a})).collect::<Vec<_>>(),
        "files": files,
        "workloads": wl_json,
        "overall": {"tasks": tasks.len(), "sums": to_value(&all),
                    "summary": to_value(&all.summary())},
        "tasks": tasks.iter().map(task_json).collect::<Vec<_>>(),
        "series": a.series.map(|tid| json!({"tid": tid, "points": to_value(&pts)})),
        "notes": NOTES,
    });
    let v = json!({
        "tool": "aegis-analyze",
        "version": env!("CARGO_PKG_VERSION"),
        "command": "predict-eval",
        "inputs": {"taskwin": a.taskwin, "synth": a.synth},
        "warnings": warnings,
        "result": result,
    });
    write_json(a, &v)
}

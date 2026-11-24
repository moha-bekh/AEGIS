//! Tolerant readers for the three input formats:
//!
//! - `aegis.taskwin/v1` JSONL (BPF observer, `docs/schemas/taskwin-v1.md`);
//! - `aegis.synth/v1` JSON (synth-load ground truth, `docs/phase-02-workloads.md`);
//! - `aegis.procstat/v1` JSONL (procfs sampler).
//!
//! Unknown fields are ignored, missing optional fields default to zero, malformed
//! lines are skipped and counted. Every anomaly is pushed to `warnings` so that the
//! caller can print it (and copy it into the JSON output): nothing is hidden.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;

pub const TASKWIN_SCHEMA: &str = "aegis.taskwin/v1";
/// v2 = v1 + classifier decision trace (ADR 0009). v1 readers ignore the extra fields.
pub const TASKWIN_SCHEMA_V2: &str = "aegis.taskwin/v2";
pub const SYNTH_SCHEMA: &str = "aegis.synth/v1";
pub const PROCSTAT_SCHEMA: &str = "aegis.procstat/v1";

fn read(path: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))
}

// ---------------------------------------------------------------------------
// taskwin/v1
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct HistInfo {
    pub unit: String,
    pub buckets: usize,
    pub bucket_rule: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct TaskwinHeader {
    pub schema: String,
    pub window_ns: u64,
    pub hist: HistInfo,
    pub mode: String,
    pub watch_tgids: Vec<i64>,
    pub kernel: String,
    pub scheduler: String,
    pub started_ns: u64,
}

/// A log2 latency/duration histogram with count, sum and max (`max_ns`/`sum_ns`
/// are absent for `rq_wait`, hence optional).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct HistRec {
    pub n: u64,
    pub sum_ns: Option<u64>,
    pub max_ns: Option<u64>,
    pub hist: Vec<u64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Window {
    pub reason: String,
    pub pid: i64,
    pub tgid: i64,
    pub start_time_ns: u64,
    pub comm: String,
    pub policy: i64,
    pub win_start_ns: u64,
    pub win_end_ns: u64,
    pub cpu_ns: u64,
    pub rq_wait_ns: u64,
    pub blocked_s_ns: u64,
    pub blocked_d_ns: u64,
    pub wakeups: u64,
    pub switch_in: u64,
    pub preempt_vol: u64,
    pub preempt_invol: u64,
    pub migrations: u64,
    pub bursts: HistRec,
    pub wake_lat: HistRec,
    pub rq_wait: HistRec,
    pub last_cpu: i64,
    // ---- v2: classifier decision trace (ADR 0009); empty/0 in v1 files ----
    pub class: String,
    pub rule: String,
    pub confidence: u64,
    pub class_changes: u64,
    pub pending: u64,
    pub e_cpu: u64,
    pub e_wake: u64,
    pub e_lburst: u64,
    pub e_blk: u64,
    pub e_dfrac: u64,
    pub obs_ns: u64,
    pub open_burst_ns: u64,
    // ---- v2, Phase 05: burst predictor evaluation (ADR 0011); absent in older files ----
    pub pred: Option<PredRec>,
}

/// Per-window burst predictor scores (`pred` object, ADR 0011). Sums over the bursts
/// completed in the window, each scored against the prediction made *before* it was
/// observed. Index i of the arrays is the predictor with `alphas_pm[i]`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct PredRec {
    pub alphas_pm: Vec<u64>,
    /// Bursts scored in the window (the very first burst of a task only initialises).
    pub n: u64,
    /// Sum of the scored bursts.
    pub actual_ns: u64,
    /// Per predictor: sum of |actual - predicted|.
    pub abs_err_ns: Vec<u64>,
    /// Per predictor: sum of min(10000, 1000 * |err| / actual) (permille, capped at 10x).
    pub ape_pm: Vec<u64>,
    /// Alpha-500 prediction at the end of the window (for the next burst).
    pub burst_ns: u64,
}

impl Window {
    pub fn dur_ns(&self) -> u64 {
        self.win_end_ns.saturating_sub(self.win_start_ns)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct TaskwinEnd {
    pub records: u64,
    pub lost: u64,
    pub ringbuf_bytes: u64,
    pub duration_ns: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Taskwin {
    pub header: Option<TaskwinHeader>,
    pub windows: Vec<Window>,
    pub end: Option<TaskwinEnd>,
    pub warnings: Vec<String>,
}

impl Taskwin {
    pub fn load(path: &str) -> Result<Taskwin, String> {
        Ok(Self::parse(&read(path)?, path))
    }

    pub fn parse(text: &str, name: &str) -> Taskwin {
        let mut tw = Taskwin::default();
        let mut bad = 0usize;
        let mut unknown = 0usize;
        for (lineno, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let v: Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(e) => {
                    bad += 1;
                    if bad <= 3 {
                        tw.warnings.push(format!(
                            "{name}:{}: malformed JSON skipped: {e}",
                            lineno + 1
                        ));
                    }
                    continue;
                }
            };
            let ty = v.get("type").and_then(Value::as_str).unwrap_or("");
            match ty {
                "header" => match serde_json::from_value::<TaskwinHeader>(v) {
                    Ok(h) => {
                        if h.schema != TASKWIN_SCHEMA && h.schema != TASKWIN_SCHEMA_V2 {
                            tw.warnings.push(format!(
                                "{name}: header schema is {:?}, expected {TASKWIN_SCHEMA} or \
                                 {TASKWIN_SCHEMA_V2}",
                                h.schema
                            ));
                        }
                        if !tw.windows.is_empty() || tw.header.is_some() {
                            tw.warnings
                                .push(format!("{name}:{}: header not first line", lineno + 1));
                        }
                        tw.header = Some(h);
                    }
                    Err(e) => tw
                        .warnings
                        .push(format!("{name}:{}: bad header: {e}", lineno + 1)),
                },
                "win" => match serde_json::from_value::<Window>(v) {
                    Ok(w) => tw.windows.push(w),
                    Err(e) => {
                        bad += 1;
                        if bad <= 3 {
                            tw.warnings
                                .push(format!("{name}:{}: bad window: {e}", lineno + 1));
                        }
                    }
                },
                "end" => match serde_json::from_value::<TaskwinEnd>(v) {
                    Ok(e) => tw.end = Some(e),
                    Err(e) => tw
                        .warnings
                        .push(format!("{name}:{}: bad end line: {e}", lineno + 1)),
                },
                _ => unknown += 1,
            }
        }
        if bad > 0 {
            tw.warnings
                .push(format!("{name}: {bad} malformed line(s) skipped in total"));
        }
        if unknown > 0 {
            tw.warnings.push(format!(
                "{name}: {unknown} line(s) with unknown \"type\" ignored"
            ));
        }
        if tw.header.is_none() {
            tw.warnings.push(format!(
                "{name}: no header line (window_ns, kernel, scheduler unknown)"
            ));
        }
        match &tw.end {
            None => tw.warnings.push(format!(
                "{name}: no end line: file truncated or observer killed; record loss unknown"
            )),
            Some(e) => {
                if e.lost > 0 {
                    tw.warnings.push(format!(
                        "!!! {name}: LOST {} RECORD(S) (ring buffer full): per-task totals are \
                         UNDERESTIMATED; do not use this file for cross-checks without saying so",
                        e.lost
                    ));
                }
                if e.records != tw.windows.len() as u64 {
                    tw.warnings.push(format!(
                        "{name}: end line says {} records, {} window lines parsed",
                        e.records,
                        tw.windows.len()
                    ));
                }
            }
        }
        if let Some(h) = &tw.header
            && h.hist.buckets != 0
            && h.hist.buckets != crate::hist::BUCKETS
        {
            tw.warnings.push(format!(
                "{name}: header announces {} histogram buckets, analysis assumes {}",
                h.hist.buckets,
                crate::hist::BUCKETS
            ));
        }
        tw
    }

    pub fn lost(&self) -> u64 {
        self.end.as_ref().map_or(0, |e| e.lost)
    }
}

/// Task identity exported by the observer. `pid` is the kernel pid, i.e. the thread id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TaskId {
    pub pid: i64,
    pub tgid: i64,
    pub start_time_ns: u64,
}

/// Windows grouped by task identity, in file order (sorted by `win_start_ns`).
pub fn group_by_task(windows: &[Window]) -> BTreeMap<TaskId, Vec<&Window>> {
    let mut m: BTreeMap<TaskId, Vec<&Window>> = BTreeMap::new();
    for w in windows {
        m.entry(TaskId {
            pid: w.pid,
            tgid: w.tgid,
            start_time_ns: w.start_time_ns,
        })
        .or_default()
        .push(w);
    }
    for v in m.values_mut() {
        v.sort_by_key(|w| (w.win_start_ns, w.win_end_ns));
    }
    m
}

// ---------------------------------------------------------------------------
// synth/v1
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PhaseChange {
    pub t_ns: u64,
    pub phase: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct SynthThread {
    pub index: i64,
    pub role: String,
    pub tid: i64,
    pub start_ns: u64,
    pub end_ns: u64,
    pub cpu_ns: u64,
    pub bursts: u64,
    pub phase_changes: Vec<PhaseChange>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PlannedPhase {
    pub phase: String,
    pub start_ns: u64,
    pub end_ns: u64,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Synth {
    pub schema: String,
    pub kind: String,
    pub label: String,
    pub pid: i64,
    pub seed: u64,
    pub start_ns: u64,
    pub end_ns: u64,
    pub phase_plan: Option<Vec<PlannedPhase>>,
    pub threads: Vec<SynthThread>,
}

impl Synth {
    pub fn load(path: &str) -> Result<(Synth, Vec<String>), String> {
        let text = read(path)?;
        // synth-load prints one JSON object; tolerate leading/trailing noise lines.
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with('{'))
            .ok_or_else(|| format!("{path}: no JSON object found"))?;
        let s: Synth =
            serde_json::from_str(line).map_err(|e| format!("{path}: bad synth JSON: {e}"))?;
        let mut warnings = Vec::new();
        if s.schema != SYNTH_SCHEMA {
            warnings.push(format!(
                "{path}: schema {:?}, expected {SYNTH_SCHEMA}",
                s.schema
            ));
        }
        Ok((s, warnings))
    }
}

// ---------------------------------------------------------------------------
// procstat/v1
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProcTask {
    pub tid: i64,
    pub comm: String,
    pub state: String,
    pub cpu_ns: u64,
    pub rq_wait_ns: u64,
    pub timeslices: u64,
    pub vol_cs: u64,
    pub invol_cs: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ProcSample {
    pub t_ns: u64,
    pub tasks: Vec<ProcTask>,
}

#[derive(Debug, Clone, Default)]
pub struct Procstat {
    pub pid: Option<i64>,
    pub interval_ns: Option<u64>,
    pub samples: Vec<ProcSample>,
    pub end_reason: Option<String>,
    pub warnings: Vec<String>,
}

impl Procstat {
    pub fn load(path: &str) -> Result<Procstat, String> {
        Ok(Self::parse(&read(path)?, path))
    }

    pub fn parse(text: &str, name: &str) -> Procstat {
        let mut ps = Procstat::default();
        let mut header = false;
        let mut bad = 0usize;
        for (lineno, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let v: Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(e) => {
                    bad += 1;
                    if bad <= 3 {
                        ps.warnings.push(format!(
                            "{name}:{}: malformed JSON skipped: {e}",
                            lineno + 1
                        ));
                    }
                    continue;
                }
            };
            if let Some(schema) = v.get("schema").and_then(Value::as_str) {
                if schema != PROCSTAT_SCHEMA {
                    ps.warnings.push(format!(
                        "{name}: schema {schema:?}, expected {PROCSTAT_SCHEMA}"
                    ));
                }
                header = true;
                ps.pid = v.get("pid").and_then(Value::as_i64);
                ps.interval_ns = v.get("interval_ns").and_then(Value::as_u64);
            } else if v.get("event").and_then(Value::as_str) == Some("end") {
                ps.end_reason = v.get("reason").and_then(Value::as_str).map(String::from);
            } else if let (Some(t), Some(tasks)) = (
                v.get("t_ns").and_then(Value::as_u64),
                v.get("tasks").and_then(Value::as_array),
            ) {
                let mut s = ProcSample {
                    t_ns: t,
                    tasks: Vec::with_capacity(tasks.len()),
                };
                for tv in tasks {
                    match serde_json::from_value::<ProcTask>(tv.clone()) {
                        Ok(pt) => s.tasks.push(pt),
                        Err(_) => bad += 1,
                    }
                }
                ps.samples.push(s);
            } else {
                bad += 1;
            }
        }
        if bad > 0 {
            ps.warnings
                .push(format!("{name}: {bad} malformed line(s)/task(s) skipped"));
        }
        if !header {
            ps.warnings
                .push(format!("{name}: no procstat header line (pid unknown)"));
        }
        if ps.end_reason.is_none() {
            ps.warnings
                .push(format!("{name}: no end line (sampler killed or truncated)"));
        }
        ps.samples.sort_by_key(|s| s.t_ns);
        ps
    }

    /// Per-tid time series `(t_ns, counters)`.
    pub fn series(&self) -> BTreeMap<i64, Vec<(u64, ProcTask)>> {
        let mut m: BTreeMap<i64, Vec<(u64, ProcTask)>> = BTreeMap::new();
        for s in &self.samples {
            for t in &s.tasks {
                m.entry(t.tid).or_default().push((s.t_ns, t.clone()));
            }
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskwin_tolerates_unknown_fields_missing_header_and_garbage() {
        let text = concat!(
            "{\"type\":\"win\",\"pid\":5,\"tgid\":5,\"start_time_ns\":1,\"comm\":\"x\",",
            "\"win_start_ns\":0,\"win_end_ns\":100,\"cpu_ns\":50,\"future_field\":[1,2],",
            "\"bursts\":{\"n\":1,\"sum_ns\":50,\"max_ns\":50,\"hist\":[0,1]}}\n",
            "not json\n",
            "{\"type\":\"mystery\"}\n",
            "{\"type\":\"end\",\"records\":1,\"lost\":3}\n"
        );
        let tw = Taskwin::parse(text, "t");
        assert_eq!(tw.windows.len(), 1);
        assert_eq!(tw.windows[0].cpu_ns, 50);
        assert_eq!(tw.windows[0].rq_wait.sum_ns, None);
        assert_eq!(tw.lost(), 3);
        let all = tw.warnings.join("\n");
        assert!(all.contains("no header"), "{all}");
        assert!(all.contains("LOST 3"), "{all}");
        assert!(all.contains("malformed"), "{all}");
        assert!(all.contains("unknown \"type\""), "{all}");
    }

    #[test]
    fn procstat_parses_header_samples_end() {
        let text = concat!(
            "{\"schema\":\"aegis.procstat/v1\",\"pid\":9,\"interval_ns\":100,\"clock\":\"CLOCK_MONOTONIC\",\"start_ns\":1}\n",
            "{\"t_ns\":10,\"tasks\":[{\"tid\":9,\"comm\":\"a\",\"state\":\"S\",\"cpu_ns\":1,\"rq_wait_ns\":2,\"timeslices\":3,\"vol_cs\":4,\"invol_cs\":5}],\"appeared\":[9],\"gone\":[]}\n",
            "{\"event\":\"end\",\"t_ns\":20,\"reason\":\"pid_exited\",\"samples\":1}\n"
        );
        let ps = Procstat::parse(text, "p");
        assert!(ps.warnings.is_empty(), "{:?}", ps.warnings);
        assert_eq!(ps.pid, Some(9));
        assert_eq!(ps.series()[&9][0].1.invol_cs, 5);
    }
}

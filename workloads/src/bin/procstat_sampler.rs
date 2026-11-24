//! procstat-sampler: unprivileged, read-only sampler of per-thread scheduling
//! counters for one process, written as JSONL.
//!
//! Every `--interval` it lists /proc/<pid>/task and reads, for each thread,
//! `schedstat` (cpu ns, runqueue wait ns, timeslices) and `status`
//! (state, voluntary / nonvoluntary context switches). Threads may appear or
//! disappear at any time; each line reports which tids appeared / vanished
//! since the previous sample.
//!
//! Lines (schema "aegis.procstat/v1"):
//!   header : {"schema":..,"pid":..,"interval_ns":..,"clock":"CLOCK_MONOTONIC",..}
//!   sample : {"t_ns":..,"tasks":[{tid,comm,state,cpu_ns,rq_wait_ns,timeslices,vol_cs,invol_cs}],
//!             "appeared":[tid..],"gone":[tid..]}
//!   end    : {"event":"end","t_ns":..,"reason":"pid_exited"|"duration","samples":..}
//! At exit, a per-thread summary (last observed absolute counters and deltas
//! between first and last observation) is printed as one JSON object on stderr.
//!
//! Counters of a thread that exits between two samples are only known up to
//! its last sample.

use aegis_workloads::procstat::{TaskSample, list_tids, read_task};
use aegis_workloads::{json_str, mono_ns, parse_duration_arg, sleep_until_ns};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::Duration;

const USAGE: &str = "\
usage: procstat-sampler --pid PID [--interval 100ms] [--duration D] [--output FILE]
  --interval D   sampling period, 1ms..60s (bare number = milliseconds; default 100ms)
  --duration D   stop after D (default: when the process exits; max 24h)
  --output FILE  JSONL destination (default stdout)
Durations take ns/us/ms/s suffixes. Summary JSON goes to stderr at exit.";

struct Args {
    pid: i32,
    interval: Duration,
    duration: Option<Duration>,
    output: Option<String>,
}

fn parse_interval(s: &str) -> Result<Duration, String> {
    if s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse::<u64>()
            .map(Duration::from_millis)
            .map_err(|_| format!("invalid interval: {s}"))
    } else {
        parse_duration_arg(s)
    }
}

fn parse_args(argv: &[String]) -> Result<Option<Args>, String> {
    let mut a = Args {
        pid: 0,
        interval: Duration::from_millis(100),
        duration: None,
        output: None,
    };
    let mut it = argv.iter();
    while let Some(flag) = it.next() {
        if flag == "-h" || flag == "--help" {
            return Ok(None);
        }
        let val = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--pid" => a.pid = val.parse().map_err(|_| format!("bad --pid {val}"))?,
            "--interval" => a.interval = parse_interval(val)?,
            "--duration" => a.duration = Some(parse_duration_arg(val)?),
            "--output" => a.output = Some(val.clone()),
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    if a.pid <= 0 {
        return Err("--pid is required (> 0)".into());
    }
    if a.interval < Duration::from_millis(1) || a.interval > Duration::from_secs(60) {
        return Err("--interval must be in 1ms..=60s".into());
    }
    if let Some(d) = a.duration
        && (d.is_zero() || d > Duration::from_secs(86_400))
    {
        return Err("--duration must be in (0, 24h]".into());
    }
    Ok(Some(a))
}

/// First and last observation of one thread.
struct Track {
    first_t: u64,
    first: TaskSample,
    last_t: u64,
    last: TaskSample,
}

fn summary_json(pid: i32, tracks: &BTreeMap<i32, Track>) -> String {
    let rows: Vec<String> = tracks
        .values()
        .map(|t| {
            let dt = t.last_t - t.first_t;
            let dcpu = t.last.cpu_ns - t.first.cpu_ns;
            format!(
                "{{\"tid\":{},\"comm\":{},\"first_t_ns\":{},\"last_t_ns\":{},\"last\":{},\"delta\":{{\"cpu_ns\":{},\"rq_wait_ns\":{},\"timeslices\":{},\"vol_cs\":{},\"invol_cs\":{}}},\"cpu_share\":{}}}",
                t.last.tid,
                json_str(&t.last.comm),
                t.first_t,
                t.last_t,
                t.last.to_json(),
                dcpu,
                t.last.rq_wait_ns - t.first.rq_wait_ns,
                t.last.timeslices - t.first.timeslices,
                t.last.vol_cs - t.first.vol_cs,
                t.last.invol_cs - t.first.invol_cs,
                if dt > 0 {
                    format!("{:.4}", dcpu as f64 / dt as f64)
                } else {
                    "null".into()
                }
            )
        })
        .collect();
    format!(
        "{{\"schema\":\"aegis.procstat-summary/v1\",\"pid\":{pid},\"threads\":[{}]}}",
        rows.join(",")
    )
}

fn ids(v: &[i32]) -> String {
    let s: Vec<String> = v.iter().map(|t| t.to_string()).collect();
    format!("[{}]", s.join(","))
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let a = match parse_args(&argv) {
        Ok(Some(a)) => a,
        Ok(None) => {
            eprintln!("{USAGE}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("procstat-sampler: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    let sink: Box<dyn Write> = match &a.output {
        Some(path) => Box::new(File::create(path).unwrap_or_else(|e| {
            eprintln!("procstat-sampler: cannot create {path}: {e}");
            std::process::exit(1);
        })),
        None => Box::new(std::io::stdout()),
    };
    let mut out = BufWriter::new(sink);
    let interval_ns = a.interval.as_nanos() as u64;
    let start = mono_ns();
    let stop = a.duration.map(|d| start + d.as_nanos() as u64);

    let emit = |line: String, out: &mut BufWriter<Box<dyn Write>>| {
        // A closed stdout (e.g. `| head`) ends sampling quietly.
        if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
            std::process::exit(0);
        }
    };
    emit(
        format!(
            "{{\"schema\":\"aegis.procstat/v1\",\"pid\":{},\"interval_ns\":{interval_ns},\"clock\":\"CLOCK_MONOTONIC\",\"start_ns\":{start},\"fields\":\"schedstat(cpu_ns rq_wait_ns timeslices) + status(state vol_cs invol_cs)\"}}",
            a.pid
        ),
        &mut out,
    );

    let mut tracks: BTreeMap<i32, Track> = BTreeMap::new();
    let mut prev: Vec<i32> = Vec::new();
    let mut samples = 0u64;
    let mut deadline = start;
    let reason = loop {
        let t = mono_ns();
        if stop.is_some_and(|s| t >= s) {
            break "duration";
        }
        let Some(tids) = list_tids(a.pid) else {
            break "pid_exited";
        };
        let tasks: Vec<TaskSample> = tids
            .iter()
            .filter_map(|&tid| read_task(a.pid, tid))
            .collect();
        // Process gone, or only zombies left: nothing more to observe.
        if tasks.is_empty() || tasks.iter().all(|s| s.state == 'Z') {
            break "pid_exited";
        }
        let seen: Vec<i32> = tasks.iter().map(|s| s.tid).collect();
        let appeared: Vec<i32> = seen.iter().copied().filter(|t| !prev.contains(t)).collect();
        let gone: Vec<i32> = prev.iter().copied().filter(|t| !seen.contains(t)).collect();
        for s in &tasks {
            tracks
                .entry(s.tid)
                .and_modify(|tr| {
                    tr.last_t = t;
                    tr.last = s.clone();
                })
                .or_insert_with(|| Track {
                    first_t: t,
                    first: s.clone(),
                    last_t: t,
                    last: s.clone(),
                });
        }
        let body: Vec<String> = tasks.iter().map(TaskSample::to_json).collect();
        emit(
            format!(
                "{{\"t_ns\":{t},\"tasks\":[{}],\"appeared\":{},\"gone\":{}}}",
                body.join(","),
                ids(&appeared),
                ids(&gone)
            ),
            &mut out,
        );
        samples += 1;
        prev = seen;

        deadline += interval_ns;
        let now = mono_ns();
        if deadline <= now {
            // Fell behind (e.g. sampler starved): skip to the next future tick.
            deadline = now + interval_ns;
        }
        sleep_until_ns(deadline);
    };
    emit(
        format!(
            "{{\"event\":\"end\",\"t_ns\":{},\"reason\":\"{reason}\",\"samples\":{samples}}}",
            mono_ns()
        ),
        &mut out,
    );
    eprintln!("{}", summary_json(a.pid, &tracks));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn args_validation() {
        let a = parse_args(&v("--pid 12 --interval 50")).unwrap().unwrap();
        assert_eq!((a.pid, a.interval), (12, Duration::from_millis(50)));
        let b = parse_args(&v("--pid 1 --interval 2s --duration 3s"))
            .unwrap()
            .unwrap();
        assert_eq!(b.interval, Duration::from_secs(2));
        assert_eq!(b.duration, Some(Duration::from_secs(3)));
        assert!(parse_args(&v("--help")).unwrap().is_none());
        for bad in [
            "",
            "--pid 0",
            "--pid x",
            "--pid 1 --interval 0",
            "--pid 1 --interval 61s",
            "--pid 1 --duration 0",
            "--pid 1 --bogus 1",
            "--pid",
        ] {
            assert!(parse_args(&v(bad)).is_err(), "accepted: {bad:?}");
        }
    }
}

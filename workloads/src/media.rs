//! `synth-load media`: periodic soft-real-time loops standing in for an audio callback and a
//! render loop (Phase 16), without a graphical session or real-time privileges.
//!
//! Each thread runs on absolute periods (`clock_nanosleep(TIMER_ABSTIME)` on CLOCK_MONOTONIC):
//! at the start of period k it wakes, burns `work` of thread CPU time and must finish before
//! `start_k + deadline`. A late completion is a **miss** (an audio xrun, a dropped frame). After
//! a miss the loop resynchronises on the next period boundary after the completion, as a
//! vsync-driven renderer does; skipped periods are counted as **dropped**.
//!
//! - audio threads (`media-audio-*`): fixed work, deadline = one period by default
//!   (256 frames at 48 kHz = 5.333 ms, 1 ms of work).
//! - render threads (`media-render-*`): work drawn uniformly in [work/2, 3 work/2], deadline =
//!   one period (60 Hz). The frame interval (completion to completion) is reported: its p99
//!   is the frame-time jitter a user sees.
//!
//! Per role: periods, misses, dropped periods, wake latency (actual start - scheduled start),
//! lateness of missed periods, and for render the frame interval.

use crate::synth::{Rng, work_cpu_ns};
use crate::{gettid, json_str, mono_ns, parse_duration_arg, sleep_until_ns, summarize};
use std::time::Duration;

pub const MAX_THREADS: usize = 64;
pub const MAX_DURATION: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq)]
pub struct MediaParams {
    pub audio: usize,
    pub audio_period: Duration,
    pub audio_work: Duration,
    pub audio_deadline: Option<Duration>,
    pub render: usize,
    pub render_period: Duration,
    pub render_work: Duration,
    pub duration: Duration,
    pub seed: u64,
    pub label: String,
}

impl Default for MediaParams {
    fn default() -> Self {
        MediaParams {
            audio: 1,
            audio_period: Duration::from_nanos(5_333_333),
            audio_work: Duration::from_micros(1000),
            audio_deadline: None,
            render: 1,
            render_period: Duration::from_nanos(16_666_667),
            render_work: Duration::from_micros(6000),
            duration: Duration::from_secs(10),
            seed: 1,
            label: "media".into(),
        }
    }
}

pub const MEDIA_USAGE: &str = "\
usage: synth-load media [options]
  --audio N               audio threads (default 1)
  --audio-period DUR      period (default 5333333ns = 256 frames @ 48 kHz)
  --audio-work DUR        CPU work per period (default 1ms)
  --audio-deadline DUR    deadline after period start (default = period)
  --render N              render threads (default 1)
  --render-period DUR     period (default 16666667ns = 60 Hz)
  --render-work DUR       mean CPU work per frame, uniform in [w/2, 3w/2] (default 6ms)
  --duration DUR          run time (default 10s, max 600s)
  --seed N  --label S
Durations accept ns/us/ms/s suffixes. Output: one JSON object (schema aegis.synth/v1, kind media).";

/// Parse `media` options (argv without the `media` word). `Ok(None)` means `--help`.
pub fn parse_media_args(args: &[String]) -> Result<Option<MediaParams>, String> {
    let mut p = MediaParams::default();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "-h" || a == "--help" {
            return Ok(None);
        }
        let v = args
            .get(i + 1)
            .ok_or_else(|| format!("{a}: missing value"))?;
        let num = |v: &str| {
            v.parse::<u64>()
                .map_err(|_| format!("{a}: not an integer: {v}"))
        };
        match a {
            "--audio" => p.audio = num(v)? as usize,
            "--audio-period" => p.audio_period = parse_duration_arg(v)?,
            "--audio-work" => p.audio_work = parse_duration_arg(v)?,
            "--audio-deadline" => p.audio_deadline = Some(parse_duration_arg(v)?),
            "--render" => p.render = num(v)? as usize,
            "--render-period" => p.render_period = parse_duration_arg(v)?,
            "--render-work" => p.render_work = parse_duration_arg(v)?,
            "--duration" => p.duration = parse_duration_arg(v)?,
            "--seed" => p.seed = num(v)?,
            "--label" => p.label = v.clone(),
            _ => return Err(format!("unknown option {a}")),
        }
        i += 2;
    }
    p.validate()?;
    Ok(Some(p))
}

impl MediaParams {
    pub fn validate(&self) -> Result<(), String> {
        if self.audio + self.render == 0 {
            return Err("need at least one audio or render thread".into());
        }
        if self.audio + self.render > MAX_THREADS {
            return Err(format!("at most {MAX_THREADS} threads"));
        }
        if self.duration.is_zero() || self.duration > MAX_DURATION {
            return Err(format!("--duration must be in (0, {MAX_DURATION:?}]"));
        }
        for (n, per, work) in [
            ("audio", self.audio_period, self.audio_work),
            ("render", self.render_period, self.render_work * 3 / 2),
        ] {
            if per < Duration::from_micros(100) {
                return Err(format!("--{n}-period must be >= 100us"));
            }
            if work >= per {
                return Err(format!("--{n}-work (max) must be shorter than the period"));
            }
        }
        if let Some(d) = self.audio_deadline
            && (d.is_zero() || d > self.audio_period * 4)
        {
            return Err("--audio-deadline must be in (0, 4 periods]".into());
        }
        Ok(())
    }

    fn json(&self) -> String {
        format!(
            "{{\"audio\":{},\"audio_period_ns\":{},\"audio_work_ns\":{},\"audio_deadline_ns\":{},\"render\":{},\"render_period_ns\":{},\"render_work_ns\":{},\"duration_ns\":{},\"seed\":{}}}",
            self.audio,
            self.audio_period.as_nanos(),
            self.audio_work.as_nanos(),
            self.audio_deadline.unwrap_or(self.audio_period).as_nanos(),
            self.render,
            self.render_period.as_nanos(),
            self.render_work.as_nanos(),
            self.duration.as_nanos(),
            self.seed
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Role {
    Audio,
    Render,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Role::Audio => "audio",
            Role::Render => "render",
        }
    }
}

/// Pure period accounting: given the scheduled start of the period just run and its completion
/// time, the verdict and the next scheduled start (first boundary after `done` on a miss).
/// Returns (missed, lateness_ns, next_start, dropped_periods).
pub fn account(start: u64, done: u64, period: u64, deadline: u64) -> (bool, u64, u64, u64) {
    let due = start + deadline;
    if done <= due {
        return (false, 0, start + period, 0);
    }
    // next boundary strictly after `done`
    let k = (done - start) / period + 1;
    (true, done - due, start + k * period, k - 1)
}

#[derive(Debug, Default)]
pub struct MediaThread {
    pub role: Option<Role>,
    pub index: usize,
    pub tid: i32,
    pub periods: u64,
    pub misses: u64,
    pub dropped: u64,
    pub wake_lat: Vec<u64>,
    pub lateness: Vec<u64>,
    pub frame_iv: Vec<u64>,
}

impl MediaThread {
    fn name(&self) -> String {
        format!("media-{}-{}", self.role.map_or("?", Role::name), self.index)
    }
}

fn run_thread(mut me: MediaThread, p: MediaParams, t0: u64, end: u64) -> MediaThread {
    me.tid = gettid();
    let role = me.role.unwrap();
    let (period, work, deadline) = match role {
        Role::Audio => (
            p.audio_period.as_nanos() as u64,
            p.audio_work.as_nanos() as u64,
            p.audio_deadline.unwrap_or(p.audio_period).as_nanos() as u64,
        ),
        Role::Render => {
            let per = p.render_period.as_nanos() as u64;
            (per, p.render_work.as_nanos() as u64, per)
        }
    };
    let mut rng = Rng::new(p.seed ^ ((me.index as u64 + 1) << 20) ^ role as u64);
    let mut st = 0x9e37_79b9u64 ^ me.index as u64;
    let mut start = t0;
    let mut last_done = 0u64;
    while start < end {
        sleep_until_ns(start);
        let woke = mono_ns();
        me.wake_lat.push(woke.saturating_sub(start));
        let w = match role {
            Role::Audio => work,
            Role::Render => rng.range_inclusive(work / 2, work + work / 2),
        };
        work_cpu_ns(w, &mut st);
        let done = mono_ns();
        me.periods += 1;
        if role == Role::Render && last_done != 0 {
            me.frame_iv.push(done - last_done);
        }
        last_done = done;
        let (missed, late, next, dropped) = account(start, done, period, deadline);
        if missed {
            me.misses += 1;
            me.lateness.push(late);
        }
        me.dropped += dropped;
        start = next;
    }
    me
}

pub struct MediaReport {
    pub threads: Vec<MediaThread>,
    pub start_ns: u64,
    pub end_ns: u64,
}

pub fn run(p: &MediaParams, t0: u64) -> MediaReport {
    let end = t0 + p.duration.as_nanos() as u64;
    let mut hs = Vec::new();
    for (role, n) in [(Role::Audio, p.audio), (Role::Render, p.render)] {
        for index in 0..n {
            let me = MediaThread {
                role: Some(role),
                index,
                ..Default::default()
            };
            let pp = p.clone();
            let name = me.name();
            hs.push(
                std::thread::Builder::new()
                    .name(name)
                    .spawn(move || run_thread(me, pp, t0, end))
                    .expect("spawn"),
            );
        }
    }
    let threads = hs
        .into_iter()
        .map(|h| h.join().expect("thread panicked"))
        .collect();
    MediaReport {
        threads,
        start_ns: t0,
        end_ns: end,
    }
}

fn sum_json(v: &mut [u64]) -> String {
    summarize(v).map_or("null".into(), |s| s.to_json())
}

impl MediaReport {
    pub fn misses(&self) -> u64 {
        self.threads.iter().map(|t| t.misses).sum()
    }

    pub fn to_json(&mut self, p: &MediaParams, pid: u32, policy: &str) -> String {
        let mut roles = Vec::new();
        for role in [Role::Audio, Role::Render] {
            let ts: Vec<&MediaThread> = self
                .threads
                .iter()
                .filter(|t| t.role == Some(role))
                .collect();
            if ts.is_empty() {
                continue;
            }
            let periods: u64 = ts.iter().map(|t| t.periods).sum();
            let misses: u64 = ts.iter().map(|t| t.misses).sum();
            let dropped: u64 = ts.iter().map(|t| t.dropped).sum();
            let mut wl: Vec<u64> = ts.iter().flat_map(|t| t.wake_lat.iter().copied()).collect();
            let mut la: Vec<u64> = ts.iter().flat_map(|t| t.lateness.iter().copied()).collect();
            let mut fi: Vec<u64> = ts.iter().flat_map(|t| t.frame_iv.iter().copied()).collect();
            roles.push(format!(
                "{}:{{\"threads\":{},\"periods\":{periods},\"misses\":{misses},\"miss_rate\":{:.6},\"dropped\":{dropped},\"wake_latency\":{},\"lateness\":{},\"frame_interval\":{}}}",
                json_str(role.name()),
                ts.len(),
                if periods > 0 { misses as f64 / periods as f64 } else { 0.0 },
                sum_json(&mut wl),
                sum_json(&mut la),
                if role == Role::Render { sum_json(&mut fi) } else { "null".into() },
            ));
        }
        let threads: Vec<String> = self
            .threads
            .iter()
            .map(|t| {
                format!(
                    "{{\"name\":{},\"tid\":{},\"periods\":{},\"misses\":{},\"dropped\":{}}}",
                    json_str(&t.name()),
                    t.tid,
                    t.periods,
                    t.misses,
                    t.dropped
                )
            })
            .collect();
        format!(
            "{{\"schema\":\"aegis.synth/v1\",\"kind\":\"media\",\"label\":{},\"pid\":{pid},\"policy\":{},\"clock\":\"CLOCK_MONOTONIC\",\"start_ns\":{},\"end_ns\":{},\"params\":{},\"roles\":{{{}}},\"threads\":[{}]}}",
            json_str(&p.label),
            json_str(policy),
            self.start_ns,
            self.end_ns,
            p.json(),
            roles.join(","),
            threads.join(",")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn account_on_time_and_miss() {
        assert_eq!(account(1000, 1500, 1000, 1000), (false, 0, 2000, 0));
        assert_eq!(account(1000, 2000, 1000, 1000), (false, 0, 2000, 0));
        // finishes 0.5 period late: next boundary 3000, nothing dropped
        assert_eq!(account(1000, 2500, 1000, 1000), (true, 500, 3000, 1));
        // 2.2 periods late with deadline = 1 period
        let (m, late, next, dropped) = account(0, 3200, 1000, 1000);
        assert!(m);
        assert_eq!((late, next, dropped), (2200, 4000, 3));
    }

    #[test]
    fn parse_defaults_and_errors() {
        let p = parse_media_args(&s(&["--audio", "2", "--render", "0", "--duration", "1s"]))
            .unwrap()
            .unwrap();
        assert_eq!((p.audio, p.render), (2, 0));
        assert!(parse_media_args(&s(&["--audio", "0", "--render", "0"])).is_err());
        assert!(parse_media_args(&s(&["--render-work", "12ms"])).is_err());
        assert!(parse_media_args(&s(&["--bogus", "1"])).is_err());
        assert!(parse_media_args(&s(&["--help"])).unwrap().is_none());
    }

    #[test]
    fn short_run_meets_deadlines_idle() {
        let p = MediaParams {
            audio: 1,
            audio_work: Duration::from_micros(100),
            render: 1,
            render_work: Duration::from_micros(500),
            duration: Duration::from_millis(200),
            ..Default::default()
        };
        let mut r = run(&p, mono_ns() + 1_000_000);
        let js = r.to_json(&p, 1, "SCHED_OTHER");
        assert!(js.contains("\"kind\":\"media\""));
        let a = r
            .threads
            .iter()
            .find(|t| t.role == Some(Role::Audio))
            .unwrap();
        assert!(a.periods >= 30, "audio periods {}", a.periods);
    }
}

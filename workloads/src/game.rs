//! `synth-load game`: a game engine's frame pipeline, CPU side, without a graphical session.
//!
//! Per frame k (paced to `--fps`, 0 = uncapped):
//! 1. the main thread (`game-main`) reads the latest input event, runs the game logic
//!    (`--main-us`, ±20%), then fans `--jobs` jobs out to a pool of `--workers` threads
//!    (`game-work-*`, each job `--job-us`, ±50%) and waits until all are done (fork-join, the
//!    job systems of current engines);
//! 2. it hands the frame to the render thread (`game-render`, `--render-us`, ±20%), which runs
//!    while the main thread starts frame k+1 (one frame in flight: the main thread waits if the
//!    previous frame is still being rendered), and "presents" it.
//!
//! Besides: an input thread (`game-input`) samples at `--input-hz` and stamps the latest event;
//! an audio thread (`game-audio`, optional) runs a 256-frame 48 kHz callback with a deadline of
//! one period (an xrun when late).
//!
//! Reported: frame time (present to present), average and 1%-low FPS, stutters (frames longer
//! than 1.5 frame periods, or 1.5 median frame times when uncapped), input-to-present latency,
//! the fork-join wall time per frame, audio misses.
use crate::synth::{Rng, work_cpu_ns};
use crate::{json_str, mono_ns, parse_duration_arg, sleep_until_ns, summarize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub const MAX_WORKERS: usize = 64;
pub const MAX_DURATION: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq)]
pub struct GameParams {
    pub fps: u32,
    pub workers: usize,
    pub jobs: usize,
    pub job: Duration,
    pub main: Duration,
    pub render: Duration,
    pub audio: bool,
    pub input_hz: u32,
    pub duration: Duration,
    pub seed: u64,
    pub label: String,
}

impl Default for GameParams {
    fn default() -> Self {
        GameParams {
            fps: 144,
            workers: 6,
            jobs: 24,
            job: Duration::from_micros(250),
            main: Duration::from_micros(2000),
            render: Duration::from_micros(3000),
            audio: true,
            input_hz: 1000,
            duration: Duration::from_secs(10),
            seed: 1,
            label: "game".into(),
        }
    }
}

pub const GAME_USAGE: &str = "\
usage: synth-load game [options]
  --fps N          frame cap (default 144; 0 = uncapped)
  --workers N      job-system threads (default 6, max 64)
  --jobs N         jobs per frame (default 24)
  --job-us N       CPU per job, +-50% (default 250)
  --main-us N      game logic per frame on the main thread, +-20% (default 2000)
  --render-us N    render thread CPU per frame, +-20% (default 3000)
  --no-audio       no audio thread (default: 256 frames @ 48 kHz, 500 us per callback)
  --input-hz N     input sampling rate (default 1000)
  --duration D     run time, max 600s (default 10s)
  --seed N  --label S";

pub fn parse_game_args(argv: &[String]) -> Result<Option<GameParams>, String> {
    let mut p = GameParams::default();
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        if a == "-h" || a == "--help" {
            return Ok(None);
        }
        if a == "--no-audio" {
            p.audio = false;
            continue;
        }
        let v = it.next().ok_or_else(|| format!("{a} needs a value"))?;
        let num = |v: &str| {
            v.parse::<u64>()
                .map_err(|_| format!("{a}: not a number: {v}"))
        };
        match a.as_str() {
            "--fps" => p.fps = num(v)? as u32,
            "--workers" => p.workers = num(v)? as usize,
            "--jobs" => p.jobs = num(v)? as usize,
            "--job-us" => p.job = Duration::from_micros(num(v)?),
            "--main-us" => p.main = Duration::from_micros(num(v)?),
            "--render-us" => p.render = Duration::from_micros(num(v)?),
            "--input-hz" => p.input_hz = num(v)? as u32,
            "--duration" => p.duration = parse_duration_arg(v)?,
            "--seed" => p.seed = num(v)?,
            "--label" => p.label = v.clone(),
            _ => return Err(format!("unknown option {a}")),
        }
    }
    if p.workers == 0 || p.workers > MAX_WORKERS {
        return Err(format!("--workers must be in 1..={MAX_WORKERS}"));
    }
    if p.fps > 1000 || p.input_hz == 0 || p.input_hz > 10_000 {
        return Err("--fps must be <= 1000, --input-hz in 1..=10000".into());
    }
    if p.duration.is_zero() || p.duration > MAX_DURATION {
        return Err("--duration must be in (0, 600s]".into());
    }
    Ok(Some(p))
}

/// Value drawn uniformly in [base*(1-f), base*(1+f)], f in per mille.
fn jitter(rng: &mut Rng, base: u64, f_pm: u64) -> u64 {
    let d = base * f_pm / 1000;
    rng.range_inclusive(base - d, base + d)
}

#[derive(Default)]
struct Pool {
    next: usize,
    total: usize,
    done: usize,
    stop: bool,
}

#[derive(Default)]
struct Slot {
    frame: Option<(u64, u64)>, // (frame number, input stamp)
    stop: bool,
}

#[derive(Debug, Default)]
pub struct GameResult {
    pub frame_ns: Vec<u64>,
    pub input_ns: Vec<u64>,
    pub forkjoin_ns: Vec<u64>,
    pub frames: u64,
    pub elapsed_ns: u64,
    pub audio_periods: u64,
    pub audio_misses: u64,
    pub audio_late_ns: Vec<u64>,
}

impl GameResult {
    pub fn stutters(&self, p: &GameParams) -> u64 {
        let lim = if p.fps > 0 {
            1_500_000_000 / p.fps as u64
        } else {
            let mut v = self.frame_ns.clone();
            v.sort_unstable();
            v.get(v.len() / 2).copied().unwrap_or(0) * 3 / 2
        };
        self.frame_ns.iter().filter(|&&f| f > lim).count() as u64
    }

    /// FPS over the slowest 1% of frames (mean of their frame times).
    pub fn low1_fps(&self) -> f64 {
        let mut v = self.frame_ns.clone();
        v.sort_unstable_by(|a, b| b.cmp(a));
        let n = (v.len() / 100).max(1).min(v.len());
        if n == 0 {
            return 0.0;
        }
        let mean = v[..n].iter().sum::<u64>() as f64 / n as f64;
        if mean > 0.0 { 1e9 / mean } else { 0.0 }
    }

    pub fn to_json(&mut self, p: &GameParams, pid: u32, policy: &str) -> String {
        let s = |v: &mut Vec<u64>| summarize(v).map_or("null".into(), |x| x.to_json());
        let fps = if self.elapsed_ns > 0 {
            self.frames as f64 * 1e9 / self.elapsed_ns as f64
        } else {
            0.0
        };
        let stut = self.stutters(p);
        let low1 = self.low1_fps();
        format!(
            "{{\"schema\":\"aegis.synth/v1\",\"kind\":\"game\",\"label\":{},\"pid\":{pid},\"policy\":{},\
\"params\":{{\"fps\":{},\"workers\":{},\"jobs\":{},\"job_ns\":{},\"main_ns\":{},\"render_ns\":{},\"audio\":{},\"input_hz\":{},\"duration_ns\":{}}},\
\"frames\":{},\"fps_avg\":{fps:.2},\"fps_low1\":{low1:.2},\"stutters\":{stut},\"frame_time\":{},\"input_to_present\":{},\"forkjoin\":{},\
\"audio\":{{\"periods\":{},\"misses\":{},\"late\":{}}}}}",
            json_str(&p.label),
            json_str(policy),
            p.fps,
            p.workers,
            p.jobs,
            p.job.as_nanos(),
            p.main.as_nanos(),
            p.render.as_nanos(),
            p.audio,
            p.input_hz,
            p.duration.as_nanos(),
            self.frames,
            s(&mut self.frame_ns),
            s(&mut self.input_ns),
            s(&mut self.forkjoin_ns),
            self.audio_periods,
            self.audio_misses,
            s(&mut self.audio_late_ns),
        )
    }
}

fn spawn<T: Send + 'static>(
    name: String,
    f: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    std::thread::Builder::new()
        .name(name)
        .spawn(f)
        .expect("spawn thread")
}

/// Runs the pipeline from `start` (CLOCK_MONOTONIC ns) for `p.duration`.
pub fn run(p: &GameParams, start: u64) -> GameResult {
    let end = start + p.duration.as_nanos() as u64;
    let stop = Arc::new(AtomicBool::new(false));
    let last_input = Arc::new(AtomicU64::new(0));
    let pool = Arc::new((Mutex::new(Pool::default()), Condvar::new(), Condvar::new()));
    let slot = Arc::new((Mutex::new(Slot::default()), Condvar::new()));

    // input
    let (st, li, hz) = (stop.clone(), last_input.clone(), p.input_hz as u64);
    let input = spawn("game-input".into(), move || {
        let period = 1_000_000_000 / hz;
        let mut t = start;
        while !st.load(Ordering::Relaxed) {
            sleep_until_ns(t);
            li.store(mono_ns(), Ordering::Relaxed);
            t += period;
        }
    });

    // audio
    let audio = p.audio.then(|| {
        let st = stop.clone();
        spawn("game-audio".into(), move || {
            let (period, work) = (5_333_333u64, 500_000u64);
            let (mut n, mut miss, mut late, mut k, mut ws) = (0u64, 0u64, Vec::new(), 0u64, 0u64);
            while !st.load(Ordering::Relaxed) {
                let t = start + k * period;
                if t >= end {
                    break;
                }
                sleep_until_ns(t);
                work_cpu_ns(work, &mut ws);
                let done = mono_ns();
                n += 1;
                if done > t + period {
                    miss += 1;
                    late.push(done - t - period);
                    k = (done - start) / period + 1; // resynchronise on the next period
                } else {
                    k += 1;
                }
            }
            (n, miss, late)
        })
    });

    // workers
    let mut workers = Vec::new();
    for i in 0..p.workers {
        let (pl, job, seed) = (
            pool.clone(),
            p.job.as_nanos() as u64,
            p.seed + 100 + i as u64,
        );
        workers.push(spawn(format!("game-work-{i}"), move || {
            let (m, work_cv, done_cv) = &*pl;
            let mut rng = Rng::new(seed);
            let mut ws = 0u64;
            loop {
                {
                    let mut g = m.lock().unwrap();
                    while g.next >= g.total && !g.stop {
                        g = work_cv.wait(g).unwrap();
                    }
                    if g.stop {
                        return;
                    }
                    g.next += 1;
                }
                work_cpu_ns(jitter(&mut rng, job, 500), &mut ws);
                let mut g = m.lock().unwrap();
                g.done += 1;
                if g.done == g.total {
                    done_cv.notify_one();
                }
            }
        }));
    }

    // render
    let (sl, rwork, rseed) = (slot.clone(), p.render.as_nanos() as u64, p.seed + 7);
    let render = spawn("game-render".into(), move || {
        let (m, cv) = &*sl;
        let mut rng = Rng::new(rseed);
        let (mut ws, mut prev, mut frames, mut inputs, mut n) =
            (0u64, 0u64, Vec::new(), Vec::new(), 0u64);
        let mut first = 0u64;
        loop {
            let (_k, stamp) = {
                let mut g = m.lock().unwrap();
                while g.frame.is_none() && !g.stop {
                    g = cv.wait(g).unwrap();
                }
                match g.frame {
                    Some(f) => f,
                    None => break,
                }
            };
            work_cpu_ns(jitter(&mut rng, rwork, 200), &mut ws);
            let present = mono_ns();
            {
                let mut g = m.lock().unwrap();
                g.frame = None;
                cv.notify_all();
            }
            if prev != 0 {
                frames.push(present - prev);
            } else {
                first = present;
            }
            if stamp != 0 && present > stamp {
                inputs.push(present - stamp);
            }
            prev = present;
            n += 1;
        }
        (frames, inputs, n, prev.saturating_sub(first))
    });

    // main (this thread is named by the caller's thread; spawn for a stable comm)
    let (pl, sl, li, st2) = (pool.clone(), slot.clone(), last_input.clone(), stop.clone());
    let (fps, jobs, mwork, mseed) = (p.fps, p.jobs, p.main.as_nanos() as u64, p.seed);
    let main = spawn("game-main".into(), move || {
        let (pm, work_cv, done_cv) = &*pl;
        let (sm, scv) = &*sl;
        let mut rng = Rng::new(mseed);
        let (mut ws, mut fj, mut k) = (0u64, Vec::new(), 0u64);
        let period = if fps > 0 {
            1_000_000_000 / fps as u64
        } else {
            0
        };
        sleep_until_ns(start);
        while mono_ns() < end {
            if period > 0 {
                let t = start + k * period;
                if t > mono_ns() {
                    sleep_until_ns(t);
                } else if mono_ns() > t + period {
                    k = (mono_ns() - start) / period; // late: drop the missed slots
                }
            }
            let stamp = li.load(Ordering::Relaxed);
            work_cpu_ns(jitter(&mut rng, mwork, 200), &mut ws);
            let t0 = mono_ns();
            {
                let mut g = pm.lock().unwrap();
                g.next = 0;
                g.total = jobs;
                g.done = 0;
                work_cv.notify_all();
                while g.done < g.total {
                    g = done_cv.wait(g).unwrap();
                }
            }
            fj.push(mono_ns() - t0);
            {
                let mut g = sm.lock().unwrap();
                while g.frame.is_some() {
                    g = scv.wait(g).unwrap();
                }
                g.frame = Some((k, stamp));
                scv.notify_all();
            }
            k += 1;
        }
        st2.store(true, Ordering::Relaxed);
        fj
    });

    let forkjoin_ns = main.join().expect("main thread");
    {
        let (m, cv) = &*slot;
        let mut g = m.lock().unwrap();
        while g.frame.is_some() {
            g = cv.wait(g).unwrap();
        }
        g.stop = true;
        cv.notify_all();
    }
    let (frame_ns, input_ns, frames, elapsed_ns) = render.join().expect("render thread");
    {
        let (m, work_cv, _) = &*pool;
        m.lock().unwrap().stop = true;
        work_cv.notify_all();
    }
    for w in workers {
        w.join().expect("worker");
    }
    input.join().expect("input");
    let (audio_periods, audio_misses, audio_late_ns) =
        audio.map(|a| a.join().expect("audio")).unwrap_or_default();
    GameResult {
        frame_ns,
        input_ns,
        forkjoin_ns,
        frames,
        elapsed_ns,
        audio_periods,
        audio_misses,
        audio_late_ns,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn parses_and_validates() {
        let p = parse_game_args(&args("--fps 60 --workers 4 --no-audio"))
            .unwrap()
            .unwrap();
        assert_eq!((p.fps, p.workers, p.audio), (60, 4, false));
        assert!(parse_game_args(&args("--workers 0")).is_err());
        assert!(parse_game_args(&args("--bogus 1")).is_err());
        assert!(parse_game_args(&args("--help")).unwrap().is_none());
    }

    #[test]
    fn low1_and_stutters() {
        let mut frame_ns = vec![10_000_000; 99];
        frame_ns.push(40_000_000);
        let r = GameResult {
            frame_ns,
            ..Default::default()
        };
        let p = GameParams {
            fps: 100,
            ..Default::default()
        };
        assert_eq!(r.stutters(&p), 1); // > 15 ms
        assert!((r.low1_fps() - 25.0).abs() < 1e-6);
    }

    #[test]
    fn short_run_paces_frames() {
        let p = GameParams {
            fps: 100,
            workers: 2,
            jobs: 4,
            job: Duration::from_micros(50),
            main: Duration::from_micros(200),
            render: Duration::from_micros(200),
            audio: false,
            duration: Duration::from_millis(300),
            ..Default::default()
        };
        let r = run(&p, mono_ns() + 5_000_000);
        // ~30 frames at 100 Hz; allow a loaded test machine
        assert!(r.frames >= 15 && r.frames <= 35, "frames {}", r.frames);
        assert!(!r.forkjoin_ns.is_empty());
    }
}

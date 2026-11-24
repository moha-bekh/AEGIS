//! `synth-load rpc`: a small closed-loop client/server workload over Unix sockets (Phase 13).
//!
//! Topology (all threads of one process, connected by `AF_UNIX` stream socket pairs):
//!
//! ```text
//!   client i  --request-->  server (i % S)  [--forward--> backend (j % B)]
//!   client i  <--reply----  server (i % S)  [<--reply---- backend (j % B)]
//! ```
//!
//! A client sends a 24-byte request, blocks until the reply, records the round trip, then
//! optionally "thinks" (sleeps a random time in `[0, 2 * think]`) before the next request. A
//! server multiplexes its clients with `poll(2)`, burns `req_us` of thread CPU time per request
//! and, when backends exist, forwards the request synchronously to its backend (which burns
//! `backend_us`) before replying. This produces the wake-graph shapes the scheduler cares about:
//! many-to-one (clients -> server), one-to-many (server -> its clients) and request chains
//! (client -> server -> backend -> server -> client), with known ground truth (thread names
//! `rpc-cli-*`, `rpc-srv-*`, `rpc-be-*` and their tids in the JSON report).
//!
//! The pure parts (arguments, wire format, topology) are unit-tested; `run` is exercised by a
//! short in-process test.

use crate::synth::{Rng, work_cpu_ns};
use crate::{
    gettid, json_str, mono_ns, parse_duration_arg, sleep_until_ns, summarize, thread_cpu_ns,
};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub const MAX_CLIENTS: usize = 1024;
pub const MAX_SERVERS: usize = 256;
pub const MAX_DURATION: Duration = Duration::from_secs(600);
/// Bytes of one request or reply: client index, sequence number, send timestamp (ns).
pub const MSG_LEN: usize = 24;

#[derive(Debug, Clone, PartialEq)]
pub struct RpcParams {
    pub clients: usize,
    pub servers: usize,
    /// 0 = no backend tier.
    pub backends: usize,
    /// Server CPU time per request.
    pub req: Duration,
    /// Backend CPU time per forwarded request.
    pub backend: Duration,
    /// Mean client think time between requests (uniform in [0, 2 * think]); 0 = back to back.
    pub think: Duration,
    pub duration: Duration,
    pub seed: u64,
    pub label: String,
}

impl Default for RpcParams {
    fn default() -> Self {
        RpcParams {
            clients: 8,
            servers: 2,
            backends: 0,
            req: Duration::from_micros(20),
            backend: Duration::from_micros(20),
            think: Duration::ZERO,
            duration: Duration::from_secs(10),
            seed: 1,
            label: "rpc".into(),
        }
    }
}

pub const RPC_USAGE: &str = "\
usage: synth-load rpc [options]
  --clients C       closed-loop client threads (default 8, max 1024)
  --servers S       server threads; client i talks to server i % S (default 2, max 256)
  --backends B      backend tier: server j forwards each request to backend j % B and waits
                    (default 0 = no backend; max 256, at most S)
  --req-us X        server CPU time per request, us (default 20)
  --backend-us Y    backend CPU time per forwarded request, us (default 20)
  --think-us T      client think time, uniform in [0, 2T] us (default 0 = back to back)
  --duration D      run time, max 600s (default 10s)
  --seed S          PRNG seed for think times (default 1)
  --label NAME      free-form label copied into the JSON
Output: one JSON object (schema aegis.synth/v1, kind rpc) on stdout: request latency
percentiles (client send -> reply received), throughput, per-thread tids and roles.";

/// Parse `rpc` options (argv without the `rpc` word). `Ok(None)` means `--help`.
pub fn parse_rpc_args(args: &[String]) -> Result<Option<RpcParams>, String> {
    let mut p = RpcParams::default();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        if flag == "-h" || flag == "--help" {
            return Ok(None);
        }
        let val = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value"))?
            .as_str();
        let int = |name: &str| val.parse::<u64>().map_err(|_| format!("bad {name} {val}"));
        match flag.as_str() {
            "--clients" => p.clients = int("--clients")? as usize,
            "--servers" => p.servers = int("--servers")? as usize,
            "--backends" => p.backends = int("--backends")? as usize,
            "--req-us" => p.req = Duration::from_micros(int("--req-us")?),
            "--backend-us" => p.backend = Duration::from_micros(int("--backend-us")?),
            "--think-us" => p.think = Duration::from_micros(int("--think-us")?),
            "--duration" => p.duration = parse_duration_arg(val)?,
            "--seed" => p.seed = int("--seed")?,
            "--label" => p.label = val.to_string(),
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    p.validate()?;
    Ok(Some(p))
}

impl RpcParams {
    pub fn validate(&self) -> Result<(), String> {
        if self.clients == 0 || self.clients > MAX_CLIENTS {
            return Err(format!("--clients must be in 1..={MAX_CLIENTS}"));
        }
        if self.servers == 0 || self.servers > MAX_SERVERS || self.servers > self.clients {
            return Err(format!(
                "--servers must be in 1..={MAX_SERVERS} and <= --clients"
            ));
        }
        if self.backends > self.servers {
            return Err("--backends must be <= --servers".into());
        }
        for (name, d) in [
            ("--req-us", self.req),
            ("--backend-us", self.backend),
            ("--think-us", self.think),
        ] {
            if d > Duration::from_secs(1) {
                return Err(format!("{name} must be <= 1000000"));
            }
        }
        if self.duration.is_zero() || self.duration > MAX_DURATION {
            return Err(format!(
                "--duration must be in (0, {}s]",
                MAX_DURATION.as_secs()
            ));
        }
        Ok(())
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"clients\":{},\"servers\":{},\"backends\":{},\"req_ns\":{},\"backend_ns\":{},\"think_mean_ns\":{},\"duration_ns\":{},\"transport\":\"unix-stream\",\"msg_bytes\":{MSG_LEN}}}",
            self.clients,
            self.servers,
            self.backends,
            self.req.as_nanos(),
            self.backend.as_nanos(),
            self.think.as_nanos(),
            self.duration.as_nanos()
        )
    }
}

/// Server that client `i` talks to.
pub fn server_of(client: usize, servers: usize) -> usize {
    client % servers
}

/// Backend that server `j` forwards to (`None` without a backend tier).
pub fn backend_of(server: usize, backends: usize) -> Option<usize> {
    (backends > 0).then(|| server % backends)
}

/// Wire format: three little-endian u64 (client index, sequence, send timestamp).
pub fn encode(client: u64, seq: u64, sent_ns: u64) -> [u8; MSG_LEN] {
    let mut b = [0u8; MSG_LEN];
    b[0..8].copy_from_slice(&client.to_le_bytes());
    b[8..16].copy_from_slice(&seq.to_le_bytes());
    b[16..24].copy_from_slice(&sent_ns.to_le_bytes());
    b
}

pub fn decode(b: &[u8; MSG_LEN]) -> (u64, u64, u64) {
    let f = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    (f(0), f(8), f(16))
}

/// What one thread did.
#[derive(Debug, Default, Clone)]
pub struct RpcThread {
    pub role: &'static str,
    pub index: usize,
    pub tid: i32,
    pub peer: Option<usize>,
    pub cpu_ns: u64,
    /// client: completed round trips; server/backend: requests served.
    pub requests: u64,
    /// client only: round-trip latencies (ns).
    pub lat: Vec<u64>,
    /// client only: replies whose content did not match the request (must stay 0).
    pub mismatches: u64,
}

impl RpcThread {
    fn new(role: &'static str, index: usize, peer: Option<usize>) -> Self {
        RpcThread {
            role,
            index,
            tid: gettid(),
            peer,
            ..Default::default()
        }
    }

    fn json(&self) -> String {
        format!(
            "{{\"role\":\"{}\",\"index\":{},\"tid\":{},\"peer\":{},\"cpu_ns\":{},\"requests\":{},\"mismatches\":{}}}",
            self.role,
            self.index,
            self.tid,
            self.peer.map_or("null".into(), |p| p.to_string()),
            self.cpu_ns,
            self.requests,
            self.mismatches
        )
    }
}

#[derive(Debug)]
pub struct RpcReport {
    pub start_ns: u64,
    pub end_ns: u64,
    pub finished_ns: u64,
    pub threads: Vec<RpcThread>,
}

impl RpcReport {
    pub fn requests(&self) -> u64 {
        self.threads
            .iter()
            .filter(|t| t.role == "client")
            .map(|t| t.requests)
            .sum()
    }

    pub fn mismatches(&self) -> u64 {
        self.threads.iter().map(|t| t.mismatches).sum()
    }

    /// The `"kind":"rpc"` JSON document printed by `synth-load rpc`.
    pub fn to_json(&self, p: &RpcParams, pid: u32, policy: &str) -> String {
        let mut all: Vec<u64> = self
            .threads
            .iter()
            .flat_map(|t| t.lat.iter().copied())
            .collect();
        let lat = summarize(&mut all).map_or("null".to_string(), |s| s.to_json());
        let per_client: Vec<u64> = self
            .threads
            .iter()
            .filter(|t| t.role == "client")
            .map(|t| t.requests)
            .collect();
        let (cmin, cmax) = (
            per_client.iter().min().copied().unwrap_or(0),
            per_client.iter().max().copied().unwrap_or(0),
        );
        let secs = p.duration.as_secs_f64();
        let threads: Vec<String> = self.threads.iter().map(RpcThread::json).collect();
        format!(
            "{{\"schema\":\"aegis.synth/v1\",\"kind\":\"rpc\",\"label\":{},\"pid\":{pid},\"seed\":{},\"policy\":{},\"clock\":\"CLOCK_MONOTONIC\",\"start_ns\":{},\"end_ns\":{},\"finished_ns\":{},\"params\":{},\"threads\":[{}],\"latency\":{lat},\"totals\":{{\"requests\":{},\"requests_per_s\":{:.1},\"per_client_min\":{cmin},\"per_client_max\":{cmax},\"mismatches\":{}}}}}",
            json_str(&p.label),
            p.seed,
            json_str(policy),
            self.start_ns,
            self.end_ns,
            self.finished_ns,
            p.to_json(),
            threads.join(","),
            self.requests(),
            self.requests() as f64 / secs,
            self.mismatches()
        )
    }
}

fn die(msg: &str) -> ! {
    eprintln!("synth-load rpc: {msg}");
    std::process::exit(1);
}

/// Read exactly one message; `None` on EOF at a message boundary.
fn read_msg(s: &mut UnixStream) -> Option<[u8; MSG_LEN]> {
    let mut b = [0u8; MSG_LEN];
    let mut got = 0;
    while got < MSG_LEN {
        match s.read(&mut b[got..]) {
            Ok(0) if got == 0 => return None,
            Ok(0) => die("short message (peer closed mid-message)"),
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::ConnectionReset => return None,
            Err(e) => die(&format!("read: {e}")),
        }
    }
    Some(b)
}

/// Serve every connection in `conns` until all of them are closed. Each request costs `work`
/// of thread CPU; with `forward`, it is first sent to the backend and its reply awaited.
fn serve(
    mut me: RpcThread,
    mut conns: Vec<UnixStream>,
    work: Duration,
    mut forward: Option<UnixStream>,
) -> RpcThread {
    let mut st = me.index as u64 + 0x5e47;
    let work_ns = work.as_nanos() as u64;
    let mut pfds: Vec<libc::pollfd> = Vec::with_capacity(conns.len());
    while !conns.is_empty() {
        pfds.clear();
        pfds.extend(conns.iter().map(|c| libc::pollfd {
            fd: c.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }));
        // SAFETY: pfds is a valid array of pollfd for its length.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, -1) };
        if rc < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == ErrorKind::Interrupted {
                continue;
            }
            die(&format!("poll: {e}"));
        }
        let mut closed = Vec::new();
        for (k, pfd) in pfds.iter().enumerate() {
            if pfd.revents == 0 {
                continue;
            }
            let Some(req) = read_msg(&mut conns[k]) else {
                closed.push(k);
                continue;
            };
            work_cpu_ns(work_ns, &mut st);
            let reply = match forward.as_mut() {
                Some(be) => {
                    be.write_all(&req)
                        .unwrap_or_else(|e| die(&format!("forward: {e}")));
                    read_msg(be).unwrap_or_else(|| die("backend closed"))
                }
                None => req,
            };
            me.requests += 1;
            if conns[k].write_all(&reply).is_err() {
                closed.push(k);
            }
        }
        closed.sort_unstable();
        closed.dedup();
        for k in closed.into_iter().rev() {
            conns.swap_remove(k);
        }
    }
    drop(forward); // EOF to the backend
    me.cpu_ns = thread_cpu_ns();
    me
}

fn client(
    mut me: RpcThread,
    mut conn: UnixStream,
    p: &RpcParams,
    start: u64,
    end: u64,
) -> RpcThread {
    let mut rng = Rng::for_thread(p.seed, me.index);
    let think_max = 2 * p.think.as_nanos() as u64;
    let cap = (p.duration.as_secs_f64() * 200_000.0).min(4e6) as usize;
    me.lat.reserve(cap.max(1024));
    sleep_until_ns(start);
    let mut seq = 0u64;
    loop {
        let t0 = mono_ns();
        if t0 >= end {
            break;
        }
        conn.write_all(&encode(me.index as u64, seq, t0))
            .unwrap_or_else(|e| die(&format!("client write: {e}")));
        let reply = read_msg(&mut conn).unwrap_or_else(|| die("server closed"));
        let t1 = mono_ns();
        let (c, s, sent) = decode(&reply);
        if c != me.index as u64 || s != seq || sent != t0 {
            me.mismatches += 1;
        }
        me.lat.push(t1 - t0);
        me.requests += 1;
        seq += 1;
        if think_max > 0 {
            let t = rng.range_inclusive(0, think_max);
            sleep_until_ns(t1 + t);
        }
    }
    drop(conn); // EOF to the server
    me.cpu_ns = thread_cpu_ns();
    me
}

fn spawn<F>(name: String, f: F) -> std::thread::JoinHandle<RpcThread>
where
    F: FnOnce() -> RpcThread + Send + 'static,
{
    std::thread::Builder::new()
        .name(name)
        .spawn(f)
        .unwrap_or_else(|e| die(&format!("spawn: {e}")))
}

/// Run the workload. Clients start at `start_ns` and stop issuing requests at
/// `start_ns + duration`; servers and backends exit when all their peers have closed.
pub fn run(p: &RpcParams, start_ns: u64) -> RpcReport {
    let end_ns = start_ns + p.duration.as_nanos() as u64;
    let pair = || UnixStream::pair().unwrap_or_else(|e| die(&format!("socketpair: {e}")));

    // backend tier: one connection per server
    let mut be_conns: Vec<Vec<UnixStream>> = (0..p.backends).map(|_| Vec::new()).collect();
    let mut fwd: Vec<Option<UnixStream>> = (0..p.servers).map(|_| None).collect();
    for (j, f) in fwd.iter_mut().enumerate() {
        if let Some(b) = backend_of(j, p.backends) {
            let (a, z) = pair();
            *f = Some(a);
            be_conns[b].push(z);
        }
    }
    let mut srv_conns: Vec<Vec<UnixStream>> = (0..p.servers).map(|_| Vec::new()).collect();
    let mut cli_conns = Vec::with_capacity(p.clients);
    for i in 0..p.clients {
        let (a, z) = pair();
        cli_conns.push(a);
        srv_conns[server_of(i, p.servers)].push(z);
    }

    let mut handles = Vec::new();
    for (k, conns) in be_conns.into_iter().enumerate() {
        let w = p.backend;
        handles.push(spawn(format!("rpc-be-{k}"), move || {
            serve(RpcThread::new("backend", k, None), conns, w, None)
        }));
    }
    for (j, (conns, f)) in srv_conns.into_iter().zip(fwd).enumerate() {
        let w = p.req;
        let peer = backend_of(j, p.backends);
        handles.push(spawn(format!("rpc-srv-{j}"), move || {
            serve(RpcThread::new("server", j, peer), conns, w, f)
        }));
    }
    for (i, conn) in cli_conns.into_iter().enumerate() {
        let pc = p.clone();
        let peer = Some(server_of(i, p.servers));
        handles.push(spawn(format!("rpc-cli-{i}"), move || {
            client(
                RpcThread::new("client", i, peer),
                conn,
                &pc,
                start_ns,
                end_ns,
            )
        }));
    }
    let threads = handles
        .into_iter()
        .map(|h| h.join().unwrap_or_else(|_| die("thread panicked")))
        .collect();
    RpcReport {
        start_ns,
        end_ns,
        finished_ns: mono_ns(),
        threads,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn parse_defaults_and_overrides() {
        let p = parse_rpc_args(&[]).unwrap().unwrap();
        assert_eq!(p, RpcParams::default());
        let q = parse_rpc_args(&args(
            "--clients 16 --servers 4 --backends 2 --req-us 50 --backend-us 10 --think-us 100 --duration 2s --seed 3 --label x",
        ))
        .unwrap()
        .unwrap();
        assert_eq!((q.clients, q.servers, q.backends), (16, 4, 2));
        assert_eq!(q.req, Duration::from_micros(50));
        assert_eq!(q.backend, Duration::from_micros(10));
        assert_eq!(q.think, Duration::from_micros(100));
        assert_eq!(q.duration, Duration::from_secs(2));
        assert_eq!((q.seed, q.label.as_str()), (3, "x"));
        assert!(parse_rpc_args(&args("--help")).unwrap().is_none());
    }

    #[test]
    fn parse_rejects() {
        for bad in [
            "--clients 0",
            "--clients 2000",
            "--servers 0",
            "--clients 2 --servers 3",
            "--servers 2 --backends 3",
            "--req-us 2000000",
            "--duration 0",
            "--duration 601s",
            "--bogus 1",
            "--clients",
            "--clients x",
        ] {
            assert!(parse_rpc_args(&args(bad)).is_err(), "accepted: {bad:?}");
        }
    }

    #[test]
    fn wire_roundtrip() {
        let m = encode(7, 1 << 40, u64::MAX - 3);
        assert_eq!(decode(&m), (7, 1 << 40, u64::MAX - 3));
    }

    #[test]
    fn topology_mapping() {
        let s: Vec<usize> = (0..6).map(|i| server_of(i, 4)).collect();
        assert_eq!(s, vec![0, 1, 2, 3, 0, 1]);
        assert_eq!(backend_of(3, 0), None);
        assert_eq!(backend_of(3, 2), Some(1));
    }

    #[test]
    fn short_run_completes_requests() {
        let p = RpcParams {
            clients: 4,
            servers: 2,
            backends: 1,
            req: Duration::from_micros(5),
            backend: Duration::from_micros(5),
            think: Duration::from_micros(20),
            duration: Duration::from_millis(200),
            ..Default::default()
        };
        let r = run(&p, mono_ns() + 5_000_000);
        assert_eq!(r.threads.len(), 4 + 2 + 1);
        assert_eq!(r.mismatches(), 0);
        let reqs = r.requests();
        assert!(reqs > 100, "only {reqs} requests in 200 ms");
        // every request went through a server and the single backend
        let served: u64 = r
            .threads
            .iter()
            .filter(|t| t.role == "server")
            .map(|t| t.requests)
            .sum();
        let be: u64 = r
            .threads
            .iter()
            .filter(|t| t.role == "backend")
            .map(|t| t.requests)
            .sum();
        assert_eq!(served, reqs);
        assert_eq!(be, reqs);
        assert!(
            r.threads
                .iter()
                .all(|t| t.role != "client" || t.requests > 0)
        );
        let j = r.to_json(&p, 1, "SCHED_OTHER");
        assert!(j.contains("\"kind\":\"rpc\"") && j.contains("\"p99_ns\""));
        assert!(j.contains("\"mismatches\":0"));
    }
}

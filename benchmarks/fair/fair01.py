#!/usr/bin/env python3
"""FAIR-01: CPU-service baseline (docs/fair/benchmark-plan.md). Measurement only, no policy code.

    python3 benchmarks/fair/fair01.py [--scheds eevdf,aegis,aegis-cg] [--reps 3] [--dur 10]
                                      [--only F1a,F2b,...] [--dry-run]

Each scenario starts CPU-bound entities (bash busy loops, or stress-ng --cpu-load workers), with
a nice value, a CPU set and a place in a cgroup tree (systemd --user scopes and slices), samples
every task's /proc/PID/schedstat (CPU time, run-queue wait) every 100 ms for --dur s after a 2 s
warm-up, and writes the raw series. fair01-report.py derives the expected service (hierarchical
weighted water-filling, fair-class weights) and the errors.

Configs (partial mode; under sched_ext every entity runs SCHED_EXT via chrt -e 0, nice kept):
  eevdf     no scheduler loaded (fair class)
  aegis     aegis-sched start (defaults)
  aegis-cg  aegis-sched start --cgroup-weight --cgroup-max (Phase 28 options)
  aegis-x   aegis-sched start $AEGIS_X
  lavd      scx_lavd --partial (sched_ext reference)
Rounds rotate the config order. Scheduler state is checked back to disabled after each config.
"""
import argparse
import json
import os
import pathlib
import shlex
import signal
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[2]
AEGIS = ROOT / "target/release/aegis-sched"
PROBE = ROOT / "target/release/wakeup-probe"
NCPU = os.cpu_count()
HOG = ["bash", "-c", "while :; do :; done"]

# Scenario: list of entities. Entity: (count, nice, cpus, cgroup path tuple, kind)
#   cgroup path: () = the runner's own cgroup; ("fairA",) = slice fairA (weight from groups), one
#   scope per task inside it; ("fairP", "p1") = slice p1 inside slice fairP. All slices are
#   siblings under one fair01<run>.slice.
#   kind: "hog" (always runnable), "loadNN" (stress-ng --cpu-load NN: runs ~NN%, then sleeps) or
#   "churn" (a loop that starts a new 50 ms busy task after the previous one exits: the launched
#   pid is the loop, so churn tasks are not measured; they only load the machine)
ALL = f"0-{NCPU - 1}"
SCEN = {
    # F1 homogeneous, equal weights
    "F1a": dict(desc="4 hogs on CPU 5", ents=[(4, 0, "5", (), "hog")]),
    "F1b": dict(desc=f"{2 * NCPU} hogs, whole machine", ents=[(2 * NCPU, 0, ALL, (), "hog")]),
    # F2 weighted (nice), expected from the fair-class weight table
    "F2a": dict(desc="nice 0 vs 5 on CPU 5", ents=[(1, 0, "5", (), "hog"), (1, 5, "5", (), "hog")]),
    "F2b": dict(desc="nice 0 vs 19 on CPU 5", ents=[(1, 0, "5", (), "hog"), (1, 19, "5", (), "hog")]),
    "F2c": dict(desc="nice 0 / 5 / 19 on CPU 5",
                ents=[(1, 0, "5", (), "hog"), (1, 5, "5", (), "hog"), (1, 19, "5", (), "hog")]),
    "F2d": dict(desc=f"{NCPU} nice 0 + {NCPU} nice 5 + {NCPU} nice 19, whole machine",
                ents=[(NCPU, 0, ALL, (), "hog"), (NCPU, 5, ALL, (), "hog"), (NCPU, 19, ALL, (), "hog")]),
    # F3 heterogeneous: hogs + a 1 kHz wakeup probe (latency) on the whole machine
    "F3": dict(desc=f"{2 * NCPU} hogs + wakeup probe", ents=[(2 * NCPU, 0, ALL, (), "hog")], probe=True),
    # F4 adversarial: tasks that run 90% and sleep often (latency-class candidates) vs hogs
    "F4": dict(desc=f"{NCPU} hogs + {NCPU} cpu-load-90 tasks, whole machine",
               ents=[(NCPU, 0, ALL, (), "hog"), (NCPU, 0, ALL, (), "load90")]),
    "F4b": dict(desc=f"{NCPU} hogs + {NCPU} cpu-load-50 tasks, whole machine",
                ents=[(NCPU, 0, ALL, (), "hog"), (NCPU, 0, ALL, (), "load50")]),
    "F4c": dict(desc=f"{NCPU} hogs + {NCPU} cpu-load-95 tasks, whole machine",
                ents=[(NCPU, 0, ALL, (), "hog"), (NCPU, 0, ALL, (), "load95")]),
    # F6 affinity mix: pinned tasks share a few CPUs, the rest may use every CPU (max-min fair:
    # the pinned get 4/12 CPU each, the unpinned the other 20 CPUs)
    "F6": dict(desc=f"{NCPU // 2} hogs pinned to CPUs 0-3 + {NCPU} unpinned hogs",
               ents=[(NCPU // 2, 0, "0-3", (), "hog"), (NCPU, 0, ALL, (), "hog")]),
    # F7 task churn: long-running hogs beside a stream of new short tasks (new-task placement and
    # initial vtime): the hogs should keep half the machine
    "F7": dict(desc=f"{NCPU} hogs + {NCPU} slots of 50 ms tasks restarted continuously",
               ents=[(NCPU, 0, ALL, (), "hog"), (NCPU, 0, ALL, (), "churn")]),
    # F5 cgroups (weights, hierarchy, quota)
    "F5a": dict(desc="scopes cpu.weight 100 vs 300, 24 hogs each",
                ents=[(NCPU, 0, ALL, ("fairA",), "hog"), (NCPU, 0, ALL, ("fairB",), "hog")],
                groups={("fairA",): 100, ("fairB",): 300}),
    "F5b": dict(desc="slice P {p1: 12 hogs, p2: 36 hogs} vs slice Q {q: 12 hogs}, all weight 100",
                ents=[(NCPU // 2, 0, ALL, ("fairP", "p1"), "hog"), (3 * NCPU // 2, 0, ALL, ("fairP", "p2"), "hog"),
                      (NCPU // 2, 0, ALL, ("fairQ", "q"), "hog")],
                groups={("fairP",): 100, ("fairQ",): 100, ("fairP", "p1"): 100, ("fairP", "p2"): 100,
                        ("fairQ", "q"): 100}),
    "F5c": dict(desc="slice cpu.max 400% with 12 hogs vs slice with 12 hogs, weight 100 each",
                ents=[(NCPU // 2, 0, ALL, ("fairM",), "hog"), (NCPU // 2, 0, ALL, ("fairF",), "hog")],
                groups={("fairM",): 100, ("fairF",): 100}, quota={("fairM",): 4.0}),
}


def sh(cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, **kw)


def ext_state():
    return pathlib.Path("/sys/kernel/sched_ext/state").read_text().strip()


SWITCH_ALL = False


class Sched:
    def __init__(self, name, out):
        self.name, self.out, self.p = name, out, None

    def start(self, tag):
        if self.name == "eevdf":
            return
        if self.name == "lavd":
            cmd = ["sudo", "-n", str(ROOT / "third_party/scx/target/release/scx_lavd"), "--partial"]
        else:
            extra = {"aegis": [], "aegis-cg": ["--cgroup-weight", "--cgroup-max"],
                     "aegis-x": shlex.split(os.environ.get("AEGIS_X", ""))}[self.name]
            sw = ["--switch-all", "--attended-host"] if SWITCH_ALL else []
            cmd = ["sudo", "-n", str(AEGIS), "start", *sw, *extra, "--duration", "3600"]
        log = open(self.out / f"{tag}.loader.log", "w")
        self.p = subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT)
        for _ in range(100):
            if ext_state() == "enabled":
                time.sleep(2)
                return
            time.sleep(0.1)
        raise RuntimeError(f"{self.name} did not enable")

    def stop(self):
        if not self.p:
            return
        if self.name == "lavd":
            sh(["sudo", "-n", "pkill", "-INT", "-x", "scx_lavd"])
        else:
            sh(["sudo", "-n", str(AEGIS), "stop"])
        try:
            self.p.wait(10)
        except subprocess.TimeoutExpired:
            pass
        self.p = None
        for _ in range(50):
            if ext_state() == "disabled":
                return
            time.sleep(0.1)
        sh(["sudo", "-n", str(ROOT / "scripts/recover.sh"), "--apply"])


def unit_name(run, path):
    return f"fair01-{run}-" + "-".join(path)


def launch(run, sc, sched, ents):
    """Start every entity; returns [(pid, entity index, proc handle)]."""
    procs, slices = [], set()
    groups, quota = sc.get("groups", {}), sc.get("quota", {})
    ext = sched != "eevdf" and not SWITCH_ALL  # switch-all: every fair task is already on sched_ext
    for ei, (n, nice, cpus, path, kind) in enumerate(ents):
        for _ in range(n):
            if kind == "hog":
                body = HOG
            elif kind == "churn":
                body = ["bash", "-c", "while :; do timeout 0.05 bash -c 'while :; do :; done'; done"]
            else:
                body = ["stress-ng", "--cpu", "1", "--cpu-load", kind[4:],
                        "--cpu-method", "int64", "--timeout", "600s"]
            cmd = (["chrt", "-e", "0"] if ext else []) + ["nice", "-n", str(nice), "taskset", "-c", cpus, *body]
            if path:
                # one scope per task (equal weights) inside the group's slice
                pre = ["systemd-run", "--user", "--scope", "-q", "--collect",
                       f"--slice={slice_of(run, path)}", f"--unit={unit_name(run, path)}-{len(procs)}"]
                slices.add(path)
                cmd = pre + cmd
            p = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                 start_new_session=True)
            procs.append([p.pid, ei, p])
    # weights and quotas on the slices (the group a set of tasks shares)
    for path in sorted({q for pth in slices for q in prefixes(pth)}):
        props = [f"CPUWeight={groups.get(path, 100)}"]
        if path in quota:
            props.append(f"CPUQuota={int(quota[path] * 100)}%")
        sh(["systemctl", "--user", "set-property", "--runtime", slice_of(run, path), *props])
    time.sleep(0.5)
    # stress-ng: the worker is the child of the launched process
    for pr in procs:
        if ents[pr[1]][4].startswith("load"):
            kids = pathlib.Path(f"/proc/{pr[0]}/task/{pr[0]}/children")
            for _ in range(20):
                k = kids.read_text().split() if kids.exists() else []
                if k:
                    pr[0] = int(k[0])
                    break
                time.sleep(0.1)
    return procs


def prefixes(path):
    return [path[:i] for i in range(1, len(path) + 1)]


def slice_of(run, path):
    # systemd nests slices by dashes: fair01x-fairP-p1.slice is inside fair01x-fairP.slice
    return f"fair01{run}-" + "-".join(path) + ".slice"


def schedstat(pid):
    try:
        a = pathlib.Path(f"/proc/{pid}/schedstat").read_text().split()
        return int(a[0]), int(a[1])
    except (OSError, ValueError, IndexError):
        return None


def run_one(out, tag, sched, name, sc, dur, run_id):
    ents = sc["ents"]
    procs = launch(run_id, sc, sched, ents)
    probe = None
    try:
        time.sleep(2)  # warm-up
        if sc.get("probe"):
            pcmd = (["chrt", "-e", "0"] if sched != "eevdf" and not SWITCH_ALL else []) + [
                str(PROBE), "--period", "1ms", "--duration", f"{dur}s", "--jitter", "200us", "--label", tag]
            probe = subprocess.Popen(pcmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        samples, t_end = [], time.monotonic() + dur
        while True:
            t = time.monotonic()
            samples.append([t, [schedstat(pr[0]) for pr in procs]])
            if t >= t_end:
                break
            time.sleep(max(0.0, 0.1 - (time.monotonic() - t)))
        pj = probe.communicate(timeout=30)[0] if probe else None
    finally:
        for pr in procs:
            try:
                os.killpg(pr[2].pid, signal.SIGKILL)
            except OSError:
                pass
        for pr in procs:
            pr[2].wait()
        if probe and probe.poll() is None:
            probe.kill()
    rec = {"tag": tag, "sched": sched, "scenario": name, "ncpu": NCPU, "dur": dur,
           "entities": [{"count": n, "nice": ni, "cpus": c, "cgroup": list(pth), "kind": k}
                        for n, ni, c, pth, k in ents],
           "groups": {"/".join(k): v for k, v in sc.get("groups", {}).items()},
           "quota": {"/".join(k): v for k, v in sc.get("quota", {}).items()},
           "tasks": [pr[1] for pr in procs], "samples": samples}
    if pj:
        try:
            rec["probe"] = json.loads(pj)
        except json.JSONDecodeError:
            pass
    (out / "raw" / f"{tag}.json").write_text(json.dumps(rec))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--scheds", default="eevdf,aegis,aegis-cg")
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--dur", type=int, default=10)
    ap.add_argument("--only", default=",".join(SCEN))
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--switch-all", action="store_true",
                    help="Aegis --switch-all --attended-host (needs kernel.sysrq=1; lavd refused)")
    a = ap.parse_args()
    global SWITCH_ALL
    SWITCH_ALL = a.switch_all
    if SWITCH_ALL:
        v = int(open("/proc/sys/kernel/sysrq").read())
        if not (v == 1 or v & 0x100):
            sys.exit(f"--switch-all: kernel.sysrq={v} does not enable SysRq-S")
        if "lavd" in a.scheds.split(","):
            sys.exit("--switch-all: lavd is partial only here")
    scheds, only = a.scheds.split(","), a.only.split(",")
    for s in scheds:
        if s not in ("eevdf", "aegis", "aegis-cg", "aegis-x", "lavd"):
            sys.exit(f"unknown config {s}")
    for o in only:
        if o not in SCEN:
            sys.exit(f"unknown scenario {o}")
    if a.dry_run:
        for o in only:
            print(o, SCEN[o]["desc"], sum(e[0] for e in SCEN[o]["ents"]), "tasks")
        print(f"dry run OK: scheds={scheds} reps={a.reps} dur={a.dur}s")
        return
    if ext_state() != "disabled":
        sys.exit("sched_ext not disabled")
    out = ROOT / "benchmarks/results" / (time.strftime("%Y%m%dT%H%M%SZ", time.gmtime()) + "-fair01")
    (out / "raw").mkdir(parents=True)
    print("results ->", out, flush=True)
    sh([str(ROOT / "scripts/preflight.sh"), "--quiet", "--json", str(out / "machine.json")])
    (out / "campaign.json").write_text(json.dumps({
        "schema": "aegis.fair01/v1", "commit": sh(["git", "-C", str(ROOT), "rev-parse", "HEAD"]).stdout.strip(),
        "kernel": os.uname().release, "scheds": scheds, "scenarios": only, "reps": a.reps, "dur_s": a.dur,
        "aegis_x": os.environ.get("AEGIS_X", ""), "mode": "switch-all" if SWITCH_ALL else "partial",
        "order": "config order rotated by one position each round", "sample_period_s": 0.1}, indent=1))
    run_id = 0
    for r in range(1, a.reps + 1):
        k = (r - 1) % len(scheds)
        for s in scheds[k:] + scheds[:k]:
            sc_ = Sched(s, out / "raw")
            try:
                sc_.start(f"r{r}-{s}")
                for o in only:
                    run_id += 1
                    tag = f"r{r}-{s}-{o}"
                    print("==", tag, flush=True)
                    run_one(out, tag, s, o, SCEN[o], a.dur, run_id)
                if s.startswith("aegis"):
                    try:
                        (out / "raw" / f"r{r}-{s}.aegis-stats.json").write_bytes(
                            pathlib.Path("/run/aegis-sched/stats.json").read_bytes())
                    except OSError:
                        pass
            finally:
                sc_.stop()
            if ext_state() != "disabled":
                sys.exit(f"!! not disabled after {s}")
    subprocess.run([sys.executable, str(ROOT / "benchmarks/fair/fair01-report.py"), str(out)],
                   stdout=open(out / "report.md", "w"))
    print("done:", out)


if __name__ == "__main__":
    main()

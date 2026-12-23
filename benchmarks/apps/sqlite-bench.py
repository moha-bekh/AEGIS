#!/usr/bin/env python3
"""Small-transaction SQLite workload (fsync per commit, WAL): tx/s and per-tx latency percentiles.

Usage: sqlite-bench.py DB_PATH DURATION_S LABEL  -> one JSON object on stdout.
"""
import json, os, random, sqlite3, sys, time

db, dur, label = sys.argv[1], float(sys.argv[2]), sys.argv[3]
for suffix in ("", "-wal", "-shm"):
    try:
        os.unlink(db + suffix)
    except FileNotFoundError:
        pass
con = sqlite3.connect(db, isolation_level=None)
con.execute("PRAGMA journal_mode=WAL")
con.execute("PRAGMA synchronous=FULL")
con.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, k INTEGER, v TEXT)")
con.execute("CREATE INDEX tk ON t(k)")
rng = random.Random(1)
lat = []
end = time.monotonic() + dur
n = 0
while time.monotonic() < end:
    t0 = time.perf_counter_ns()
    con.execute("BEGIN")
    for _ in range(10):
        con.execute("INSERT INTO t(k, v) VALUES (?, ?)", (rng.randrange(1 << 20), "x" * 64))
    con.execute("SELECT count(*) FROM t WHERE k BETWEEN ? AND ?", (n, n + 1000)).fetchone()
    con.execute("COMMIT")
    lat.append(time.perf_counter_ns() - t0)
    n += 1
con.close()
lat.sort()
pct = lambda q: lat[min(len(lat) - 1, int(q * len(lat)))] / 1000.0
print(json.dumps({"label": label, "tx": n, "tx_per_s": n / dur, "lat_us": {
    "p50": pct(0.5), "p90": pct(0.9), "p99": pct(0.99), "p999": pct(0.999), "max": lat[-1] / 1000.0}}))

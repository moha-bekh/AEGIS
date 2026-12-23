#!/usr/bin/env python3
"""Build a scrubbed copy of the raw campaign data for public release (Zenodo).

    scripts/release-data.py --out DIR [--dry-run] [SRC ...]     (default SRC: benchmarks/results vm/results)

Every text file (no NUL byte in its first 8 KiB) and every .gz member is copied with private
details replaced: e-mail addresses, the home directory and user name, the hostname, LAN and
Tailscale addresses, tailnet names, MAC addresses, serial numbers and disk UUIDs. Other binary
files are copied as they are and listed in RELEASE-REPORT.md for a manual check. The report also
counts every replacement per rule; MANIFEST.sha256 lists the released files.
Run it outside campaigns (heavy I/O): DEVLOCK_AGENT=main scripts/devlock.sh build -- scripts/release-data.py ...
"""
import argparse, getpass, gzip, hashlib, os, re, shutil, socket, sys
from collections import Counter
from pathlib import Path

USER = getpass.getuser()
HOME = str(Path.home())
HOST = socket.gethostname()

RULES = [  # name, regex, replacement (order matters: specific before generic)
    # not a file name (scx-NAME@MODE-...json), a systemd unit (user@1000.service) or a code identifier (upper case)
    ("email", re.compile(rb"[A-Za-z0-9._%+-]+@(?>[a-z0-9-]+(?:\.[a-z0-9-]+)*\.[a-z]{2,24})(?![A-Za-z0-9-])(?<!\.json)(?<!\.jsonl)(?<!\.yaml)(?<!\.yml)(?<!\.txt)(?<!\.log)(?<!\.err)(?<!\.csv)(?<!\.tsv)(?<!\.md)(?<!\.gz)(?<!\.svg)(?<!\.png)(?<!\.html)(?<!\.service)(?<!\.socket)(?<!\.target)(?<!\.mount)(?<!\.timer)(?<!\.slice)(?<!\.device)(?<!\.scope)(?<!\.path)(?<!\.swap)"), b"<email>"),
    ("home", re.compile(re.escape(HOME.encode())), b"/home/user"),
    ("tailnet", re.compile(rb"[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*\.ts\.net"), b"<tailnet>"),
    ("tailscale-ip", re.compile(rb"\b100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.\d{1,3}\.\d{1,3}\b"), b"<ts-ip>"),
    ("tailscale-ip6", re.compile(rb"\bfd7a:115c:a1e0:[0-9a-fA-F:]+"), b"<ts-ip6>"),
    ("lan-ip", re.compile(rb"\b(192\.168|10\.\d{1,3}|172\.(1[6-9]|2[0-9]|3[01]))\.\d{1,3}\.\d{1,3}\b"), b"<lan-ip>"),
    ("mac", re.compile(rb"\b([0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}\b"), b"<mac>"),
    ("serial", re.compile(rb"(?i)(serial[ _-]?(number|no)?\s*[:=]\s*)[^\s,\"']+"), rb"\1<serial>"),
    ("disk-uuid", re.compile(rb"(?i)((?:root|resume|PART)?UUID=)[0-9a-fA-F-]{8,}"), rb"\1<uuid>"),
    ("hostname", re.compile(rb"\b" + re.escape(HOST.encode()) + rb"\b"), b"host"),
    ("user", re.compile(rb"\b" + re.escape(USER.encode()) + rb"(-bekh)?\b"), b"user"),
]


def scrub(data, counts):
    for name, rx, rep in RULES:
        data, n = rx.subn(rep, data)
        if n:
            counts[name] += n
    return data


def is_text(head):
    return b"\0" not in head


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("src", nargs="*", default=["benchmarks/results", "vm/results"])
    a = ap.parse_args()
    out = Path(a.out)
    if not a.dry_run:
        if out.exists() and any(out.iterdir()):
            sys.exit(f"{out} is not empty")
        out.mkdir(parents=True, exist_ok=True)
    counts, binaries, nfiles, nbytes = Counter(), [], 0, 0
    manifest = []
    for src in a.src:
        root = Path(src)
        for p in sorted(root.rglob("*")):
            if not p.is_file() or p.is_symlink():
                continue
            rel = Path(src) / p.relative_to(root)
            raw = p.read_bytes()
            nfiles += 1
            nbytes += len(raw)
            if p.suffix == ".gz":
                try:
                    data = gzip.compress(scrub(gzip.decompress(raw), counts), mtime=0)
                except (OSError, EOFError):
                    data = raw; binaries.append(str(rel))
            elif is_text(raw[:8192]):
                data = scrub(raw, counts)
            else:
                data = raw; binaries.append(str(rel))
            if not a.dry_run:
                dst = out / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                dst.write_bytes(data)
                manifest.append(f"{hashlib.sha256(data).hexdigest()}  {rel}")
    rep = [f"# Release report\n", f"{nfiles} files, {nbytes / 1e9:.2f} GB scanned from {', '.join(a.src)}.\n",
           "## Replacements per rule\n", "| rule | count |", "|---|---:|"]
    rep += [f"| {k} | {v} |" for k, v in sorted(counts.items())]
    rep += [f"\n## Binary files copied unscrubbed ({len(binaries)}): check by hand\n"] + [f"- `{b}`" for b in binaries]
    text = "\n".join(rep) + "\n"
    if a.dry_run:
        print(text[:4000])
    else:
        (out / "RELEASE-REPORT.md").write_text(text)
        (out / "MANIFEST.sha256").write_text("\n".join(manifest) + "\n")
        print(f"done: {out} ({nfiles} files); report {out / 'RELEASE-REPORT.md'}")
    # residual check: nothing private may survive
    if not a.dry_run:
        leaks = 0
        needles = [HOME.encode(), HOST.encode()]
        for p in out.rglob("*"):
            if p.is_file() and p.suffix != ".gz":
                b = p.read_bytes()
                if any(n in b for n in needles) or RULES[0][1].search(b):
                    leaks += 1; print(f"LEAK? {p}", file=sys.stderr)
        print(f"residual check: {leaks} suspicious files")
        sys.exit(1 if leaks else 0)


if __name__ == "__main__":
    main()

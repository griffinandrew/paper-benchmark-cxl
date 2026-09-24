#!/usr/bin/env python3
"""One read-through trace replay against paper-server, tracking REAL memory per NUMA node.

The cache's own accounting (used size, fast/slow bytes, the per-object metadata
reservation) is what it believes; this records beside it what the kernel says the
server process actually holds on each node, from /proc/<pid>/numa_maps, plus the
allocator's measured per-pool totals. Every sample goes to a CSV; a table prints as
it runs and a summary prints at the end.

Placement on mlsys-03: node 0 and node 1 are the two DRAM sockets, node 2 is the
CPU-less CXL expander that port-optane's NODE_SLOW binds the slow tier to. The server
runs with --cpunodebind=0 --membind=0 so everything that is not explicitly mbind'ed
(the object map, eviction stack, value headers, connection buffers) has one home; the
client runs on node 1 so the harness never lands in node 0's figures.

The client defaults to the real-key build, which reads both trace formats. The
Twitter traces are v2 and carry each request's real key, so they need a String-key
server (~/paper/bin/paper-server-*-realkeys); the u64 servers reject non-numeric
keys. A v1 trace's keys go out as their u64's decimal string, as they always did.

Usage: run_mem.py --label L --server BIN --policy P --trace T --records N
                  --fast BYTES --max BYTES [--port P] [--clients K] [--drain S]
                  [--client BIN]
"""
import argparse
import csv
import os
import re
import signal
import socket
import struct
import subprocess
import sys
import time

CLIENT = os.path.expanduser("~/paper/bin/paper-bench-client-realkeys")
GIB = 1 << 30
SELF_STATS = 200


def numa_pages(pid):
    """Bytes resident per node for one process, honouring each mapping's page size."""
    per = {}
    anon = {}
    try:
        for line in open("/proc/%d/numa_maps" % pid):
            m = re.search(r"kernelpagesize_kB=(\d+)", line)
            psz = int(m.group(1)) * 1024 if m else 4096
            is_anon = " anon=" in line
            for n, c in re.findall(r"\bN(\d+)=(\d+)", line):
                per[int(n)] = per.get(int(n), 0) + int(c) * psz
                if is_anon:
                    anon[int(n)] = anon.get(int(n), 0) + int(c) * psz
    except OSError:
        return None, None
    return per, anon


def node_free(n):
    try:
        for line in open("/sys/devices/system/node/node%d/meminfo" % n):
            if "MemFree" in line:
                return int(line.split()[-2]) * 1024
    except OSError:
        return None


class Stats:
    def __init__(self, port):
        self.s = socket.create_connection(("127.0.0.1", port), timeout=60)
        self.f = self.s.makefile("rb")
        hello = self.f.read(1)
        if hello != b"!":
            raise RuntimeError("unexpected greeting %r" % hello)

    def text(self):
        self.s.sendall(bytes([SELF_STATS]))
        ind = self.f.read(1)
        if ind != b"!":
            raise RuntimeError("self-stats refused: %r" % ind)
        (n,) = struct.unpack("<I", self.f.read(4))
        return self.f.read(n).decode("utf-8", "replace")


def parse(t):
    def g(pat, idx=1):
        m = re.search(pat, t, re.M)
        return int(m.group(idx).replace(",", "")) if m else None
    d = {
        "objects": g(r"^objects\s+(\d+)"),
        "used": g(r"^used size\s+(\d+)"),
        "max": g(r"^max size\s+(\d+)"),
        "fast_obj": g(r"^fast\s+(\d+) objects"),
        "fast_b": g(r"^fast\s+\d+ objects, (\d+) B"),
        "fast_meta_b": g(r"^\s+\+ (\d+) B reserved"),
        "slow_obj": g(r"^slow\s+(\d+) objects"),
        "slow_b": g(r"^slow\s+\d+ objects, (\d+) B"),
        "promo": g(r"^promotions\s+(\d+)"),
        "demo": g(r"^demotions\s+(\d+)"),
        "evict": g(r"^evictions\s+(\d+)"),
        "rss": g(r"^rss\s+(\d+) B"),
        "meas_dram": g(r"^dram\s+-?\d+\s+(\d+)"),
        "meas_slow": g(r"^slow\s+-?\d+\s+(\d+)\s+[-+]"),
    }
    return d


def gib(x):
    return "%7.2f" % (x / GIB) if x is not None else "      -"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--label", required=True)
    ap.add_argument("--server", required=True)
    ap.add_argument("--policy", default="lru-compact-hybrid")
    ap.add_argument("--trace", required=True)
    ap.add_argument("--records", type=int, required=True)
    ap.add_argument("--fast", type=int, default=5 * GIB)
    ap.add_argument("--max", type=int, default=15 * GIB)
    ap.add_argument("--port", type=int, default=3700)
    ap.add_argument("--clients", type=int, default=1, choices=[1])
    ap.add_argument("--drain", type=int, default=30)
    ap.add_argument("--every", type=float, default=2.0)
    ap.add_argument("--client", default=CLIENT)
    a = ap.parse_args()
    if not os.access(a.client, os.X_OK):
        sys.exit("no client at %s" % a.client)

    out = os.path.expanduser("~/paper/memrun/%s" % a.label)
    os.makedirs(out, exist_ok=True)
    slog = open(out + "/server.log", "w")
    server = subprocess.Popen(
        ["numactl", "--cpunodebind=0", "--membind=0", a.server, "--bind", "127.0.0.1:%d" % a.port,
         "--max-size", str(a.max), "--fast-tier-size", str(a.fast), "--policy", a.policy],
        stdout=slog, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, start_new_session=True)
    st = None
    for _ in range(240):
        time.sleep(0.25)
        try:
            st = Stats(a.port)
            break
        except OSError:
            if server.poll() is not None:
                sys.exit("server exited: " + open(out + "/server.log").read()[-2000:])
    if st is None:
        sys.exit("server never listened")

    # numactl execs, so the server's pid is the Popen pid.
    pid = server.pid
    print("label %s  server %s  client %s  policy %s  trace %s  records %d x %d clients" % (
        a.label, os.path.basename(a.server), os.path.basename(a.client), a.policy,
        os.path.basename(a.trace), a.records, a.clients))
    print("fast %.2f GiB  max %.2f GiB  (slow = %.2f GiB)  server pid %d" % (
        a.fast / GIB, a.max / GIB, (a.max - a.fast) / GIB, pid), flush=True)
    before, _ = numa_pages(pid)
    print("server resident before load: %s" % {k: round(v / GIB, 3) for k, v in sorted(before.items())}, flush=True)

    per_client = a.records // a.clients
    clients = []
    for i in range(a.clients):
        cmd = ["numactl", "--cpunodebind=1", "--membind=1", a.client, "--addr", "127.0.0.1:%d" % a.port,
               "--trace-path", a.trace, "--trace-limit", str(per_client), "--read-through"]
        clients.append(subprocess.Popen(cmd, stdout=open(out + "/client%d.log" % i, "w"),
                                        stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL))

    fields = ["t", "phase", "n0", "n1", "n2", "anon0", "anon1", "anon2", "free0", "free1", "free2"] + \
             list(parse("").keys())
    w = csv.DictWriter(open(out + "/samples.csv", "w", newline=""), fieldnames=fields)
    w.writeheader()
    print("\n%6s %-5s | %7s %7s %7s | %7s %7s %7s %7s | %7s %7s | %7s %7s | %9s %9s %9s" % (
        "t s", "phase", "N0", "N1", "N2", "used", "fast", "f+meta", "slow", "measDR", "measSL",
        "free0", "free2", "objects", "demo", "evict"))
    t0 = time.time()
    peak = {}
    done_at = None
    last_print = 0
    last = {}
    while True:
        now = time.time() - t0
        running = any(c.poll() is None for c in clients)
        if not running and done_at is None:
            done_at = now
        phase = "load" if running else "drain"
        per, anon = numa_pages(pid)
        if per is None:
            print("server died"); break
        d = parse(st.text())
        row = {"t": round(now, 1), "phase": phase,
               "n0": per.get(0, 0), "n1": per.get(1, 0), "n2": per.get(2, 0),
               "anon0": anon.get(0, 0), "anon1": anon.get(1, 0), "anon2": anon.get(2, 0),
               "free0": node_free(0), "free1": node_free(1), "free2": node_free(2), **d}
        w.writerow(row)
        for k in ("n0", "n1", "n2", "used", "rss", "meas_dram", "meas_slow", "fast_b", "slow_b"):
            if row.get(k) is not None:
                peak[k] = max(peak.get(k, 0), row[k])
        last = row
        if now - last_print >= 20 or (done_at is not None and now - done_at >= a.drain):
            last_print = now
            fm = (d["fast_b"] or 0) + (d["fast_meta_b"] or 0)
            print("%6.0f %-5s | %s %s %s | %s %s %s %s | %s %s | %s %s | %9s %9s %9s" % (
                now, phase, gib(row["n0"]), gib(row["n1"]), gib(row["n2"]), gib(d["used"]), gib(d["fast_b"]),
                gib(fm), gib(d["slow_b"]), gib(d["meas_dram"]), gib(d["meas_slow"]),
                gib(row["free0"]), gib(row["free2"]), d["objects"], d["demo"], d["evict"]), flush=True)
        if done_at is not None and now - done_at >= a.drain:
            break
        time.sleep(a.every)

    open(out + "/final_stats.txt", "w").write(st.text())
    os.killpg(server.pid, signal.SIGTERM)
    try:
        server.wait(timeout=30)
    except subprocess.TimeoutExpired:
        os.killpg(server.pid, signal.SIGKILL)

    d = last
    fm = (d["fast_b"] or 0) + (d["fast_meta_b"] or 0)
    print("\n=== %s summary (final sample, %.0f s load + %d s drain) ===" % (a.label, done_at or 0, a.drain))
    print("cache accounting: used %.3f / max %.3f GiB  (%.1f%%)   objects %s" % (
        d["used"] / GIB, d["max"] / GIB, 100.0 * d["used"] / d["max"], d["objects"]))
    print("  fast: %.3f GiB values + %.3f GiB metadata reservation = %.3f GiB of %.3f GiB fast tier  (%s objects)" % (
        (d["fast_b"] or 0) / GIB, (d["fast_meta_b"] or 0) / GIB, fm / GIB, a.fast / GIB, d["fast_obj"]))
    print("  slow: %.3f GiB of %.3f GiB  (%s objects)" % ((d["slow_b"] or 0) / GIB, (a.max - a.fast) / GIB, d["slow_obj"]))
    print("allocator measured: dram %.3f GiB (%.3fx fast charge), slow %.3f GiB (%.3fx slow charge)" % (
        (d["meas_dram"] or 0) / GIB, (d["meas_dram"] or 0) / max(fm, 1), (d["meas_slow"] or 0) / GIB,
        (d["meas_slow"] or 0) / max(d["slow_b"] or 1, 1)))
    print("kernel resident (server pid): N0 %.3f GiB (%.3fx fast tier)  N1 %.3f GiB  N2 %.3f GiB (%.3fx slow tier)" % (
        d["n0"] / GIB, d["n0"] / a.fast, d["n1"] / GIB, d["n2"] / GIB, d["n2"] / (a.max - a.fast)))
    print("peaks: N0 %.3f  N1 %.3f  N2 %.3f  used %.3f  measured dram %.3f  measured slow %.3f  (GiB)" % tuple(
        peak.get(k, 0) / GIB for k in ("n0", "n1", "n2", "used", "meas_dram", "meas_slow")))
    print("migrations: promotions %s  demotions %s  evictions %s" % (d["promo"], d["demo"], d["evict"]))
    for i in range(a.clients):
        tail = open(out + "/client%d.log" % i).read().strip().splitlines()[-3:]
        print("client%d: %s" % (i, " | ".join(tail)))
    print("samples: %s/samples.csv   final stats: %s/final_stats.txt" % (out, out))


if __name__ == "__main__":
    main()

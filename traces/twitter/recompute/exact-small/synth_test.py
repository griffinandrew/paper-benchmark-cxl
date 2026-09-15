#!/usr/bin/env python3
"""Build a small synthetic trace and brute-force the reference semantics in a
plain per-record loop, to check recompute.py's vectorized logic."""
import json, subprocess, sys, math
import numpy as np

DT = np.dtype([('ts', '<u8'), ('cmd', 'u1'), ('key', '<u8'), ('size', '<u4'), ('ttl', '<u4')], align=False)
assert DT.itemsize == 25
rng = np.random.default_rng(7)
n = 200_000
nk = 5000
keys = rng.integers(1, 2**64 - 1, size=nk, dtype=np.uint64)
ksize = rng.integers(1, 100_000, size=nk).astype(np.uint32)
kttl = rng.choice([0, 1, 5, 60, 3600, 86400], size=nk).astype(np.uint32)
pick = (rng.zipf(1.2, size=n) - 1) % nk
ts = np.sort(rng.integers(0, 7 * 86400 * 1000, size=n)).astype(np.uint64)
a = np.zeros(n, DT)
a['ts'] = ts; a['key'] = keys[pick]; a['size'] = ksize[pick]; a['ttl'] = kttl[pick]
path = sys.argv[1]
a.tofile(path)

# reference
seen = {}
fills = 0
events = []  # (sec, +/-bytes)
live = 0
exp_at = {}
peak = 0
cur = None
wheel = {}
sizes = {}
rs = 0
for r in a:
    s = int(r['ts']) // 1000
    k = int(r['key']); v = int(r['size']); T = int(r['ttl'])
    rs += v
    if cur is None:
        cur = s
    while cur < s:
        cur += 1
        live -= wheel.pop(cur, 0)
    E = seen.get(k)
    if E is None or (E != -1 and s >= E):
        fills += 1
        live += v
        if T:
            seen[k] = s + T
            wheel[s + T] = wheel.get(s + T, 0) + v
        else:
            seen[k] = -1
        peak = max(peak, live)
    sizes[k] = max(sizes.get(k, 0), v)
sv = sorted(sizes.values())
m = len(sv)
ref = dict(records=n, distinct=m, wss=sum(sv), req_sum=rs, fills=fills, peak=peak,
           p=[sv[math.floor(q * (m - 1))] for q in (0.25, 0.5, 0.75, 0.99)])
out = json.loads(subprocess.check_output([sys.executable, sys.argv[2], '0', path]))
got = dict(records=out['records'], distinct=out['distinct'], wss=out['wss_bytes'], req_sum=out['req_size_sum'],
           fills=out['fills_ttl'], peak=int(out['peak_live_bytes_ttl']),
           p=[out['p_floor'][q] for q in ('0.25', '0.50', '0.75', '0.99')])
print('ref', ref)
print('got', got)
print('MATCH' if ref == got else 'MISMATCH')

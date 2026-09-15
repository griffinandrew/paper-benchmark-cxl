#!/usr/bin/env python3
"""Independent full recomputation of read-through trace characteristics from a
25-byte record .bin. Does not read any binwss/wss_ttl outputs."""
import sys, json, time, math
from fractions import Fraction
import numpy as np

DT = np.dtype([('ts', '<u8'), ('cmd', 'u1'), ('key', '<u8'), ('size', '<u4'), ('ttl', '<u4')], align=False)
assert DT.itemsize == 25, DT.itemsize
GOLD = 0x9E3779B97F4A7C15
U64 = np.uint64
T0 = time.time()


def log(*a):
    print(f"[{time.time()-T0:8.1f}s]", *a, file=sys.stderr, flush=True)


def pct_floor(sv, qs):  # rank floor(q*(n-1)), q exact decimal
    n = len(sv)
    return int(sv[math.floor(Fraction(qs) * (n - 1))])


def pct_c(sv, q):  # binwss.c: smallest s with cum >= max(1, ceil(double(q)*n))
    n = len(sv)
    thr = math.ceil(Fraction(q) * n)
    thr = max(thr, 1)
    return int(sv[thr - 1])


def main(c):
    path = sys.argv[2] if len(sys.argv) > 2 else f"/home/heyrichg/traces/twitter/cluster{c}.bin"
    mm = np.memmap(path, dtype=DT, mode='r')
    n = len(mm)
    CH = 50_000_000
    key = np.empty(n, U64)
    size = np.empty(n, np.uint32)
    ttl = np.empty(n, np.uint32)
    s = np.empty(n, np.uint32)
    cmd_nonzero = 0
    nonmono = 0
    prev = None
    ts_min = None
    ts_max = None
    for i in range(0, n, CH):
        blk = mm[i:i + CH]
        cmd = np.asarray(blk['cmd'])
        cmd_nonzero += int(np.count_nonzero(cmd))
        ts = np.array(blk['ts'])
        nonmono += int(np.count_nonzero(ts[1:] < ts[:-1]))
        if prev is not None and ts[0] < prev:
            nonmono += 1
        prev = ts[-1]
        lo, hi = int(ts.min()), int(ts.max())
        ts_min = lo if ts_min is None else min(ts_min, lo)
        ts_max = hi if ts_max is None else max(ts_max, hi)
        sec = ts // 1000
        assert int(sec.max()) < 2**32
        m = len(blk)
        s[i:i + m] = sec
        key[i:i + m] = blk['key']
        size[i:i + m] = blk['size']
        ttl[i:i + m] = blk['ttl']
    log(c, "loaded", n)
    req_sum = int(size.sum(dtype=U64))
    max_size = int(size.max())
    max_ttl = int(ttl.max())
    n_ttl0_records = int(np.count_nonzero(ttl == 0))

    perm = np.argsort(key, kind='quicksort')
    sk = key[perm]
    del key
    log(c, "sorted")
    b = sk[1:] != sk[:-1]
    starts = np.flatnonzero(np.concatenate(([True], b)))
    distinct = int(len(starts))
    has_key0 = bool(sk[0] == 0)
    gi = np.searchsorted(sk, U64(GOLD))
    has_gold = bool(gi < n and sk[gi] == U64(GOLD))

    same = ~b
    del b
    ss = size[perm]
    del size
    mis = same & (ss[1:] != ss[:-1])
    multi_size_keys = int(len(np.unique(sk[1:][mis])))
    del mis
    obj_first = ss[starts]
    obj_max = np.maximum.reduceat(ss, starts)
    obj_min = np.minimum.reduceat(ss, starts)
    multi_size_keys2 = int(np.count_nonzero(obj_max != obj_min))
    del obj_min
    wss = int(obj_max.sum(dtype=U64))
    wss_first = int(obj_first.sum(dtype=U64))
    del ss, obj_first

    tt = ttl[perm]
    del ttl
    mis = same & (tt[1:] != tt[:-1])
    multi_ttl_keys = int(len(np.unique(sk[1:][mis])))
    del mis, same
    obj_ttl = np.maximum.reduceat(tt, starts)
    del tt, sk
    log(c, "per-key done")

    sv = np.sort(obj_max)
    qs = ['0.25', '0.50', '0.75', '0.99']
    pf = {q: pct_floor(sv, q) for q in qs}
    pc = {q: pct_c(sv, float(q)) for q in qs}
    del sv

    counts = np.diff(np.append(starts, n))
    ends = starts + counts
    g = np.repeat(np.arange(distinct, dtype=U64), counts)
    g <<= U64(32)
    comp = s[perm].astype(U64)
    del perm, s
    comp |= g
    del g
    comp.sort()
    log(c, "composite sorted")

    idx = starts.copy()
    kid = np.arange(distinct, dtype=np.int64)
    fs_list, kid_list = [], []
    rounds = 0
    total_fills = 0
    MASK = U64(0xFFFFFFFF)
    while len(idx):
        rounds += 1
        fs = comp[idx] & MASK
        total_fills += len(idx)
        fs_list.append(fs.astype(np.int64))
        kid_list.append(kid)
        T = obj_ttl[kid].astype(U64)
        keep = T > 0
        kid2 = kid[keep]
        tgt = np.minimum(fs[keep] + T[keep], MASK)
        tgt |= kid2.astype(U64) << U64(32)
        nidx = np.searchsorted(comp, tgt, side='left')
        v = nidx < ends[kid2]
        idx = nidx[v]
        kid = kid2[v]
    del comp
    log(c, "fills", total_fills, "rounds", rounds)
    fs_all = np.concatenate(fs_list)
    kid_all = np.concatenate(kid_list)
    del fs_list, kid_list
    L = int(fs_all.max()) + 2
    w = obj_max[kid_all].astype(np.float64)
    add = np.bincount(fs_all, weights=w, minlength=L)
    Tall = obj_ttl[kid_all].astype(np.int64)
    m = Tall > 0
    e = fs_all[m] + Tall[m]
    we = w[m]
    inside = e < L
    exp = np.bincount(e[inside], weights=we[inside], minlength=L)[:L]
    live = np.cumsum(add - exp)
    peak = float(live.max())
    peak_sec = int(live.argmax())
    # never-expiring bytes
    never_b = float(w[~m].sum())
    s_max_plus_ttl = int(ts_max // 1000) + max_ttl

    out = dict(
        cluster=c, records=n, distinct=distinct, wss_bytes=wss, wss_bytes_first=wss_first,
        wss_gib=wss / 2**30, mean_object=wss / distinct, mean_per_request=req_sum / n,
        req_size_sum=req_sum,
        p_floor=pf, p_c=pc,
        set_ratio_infinite=distinct / n,
        fills_ttl=total_fills, set_ratio_ttl=total_fills / n, ttl_rounds=rounds,
        peak_live_bytes_ttl=peak, peak_live_gib_ttl=peak / 2**30, peak_sec=peak_sec,
        never_expiring_gib=never_b / 2**30,
        multi_size_keys=multi_size_keys, multi_size_keys_minmax=multi_size_keys2,
        multi_ttl_keys=multi_ttl_keys,
        cmd_nonzero=cmd_nonzero, ts_nonmonotone=nonmono,
        ts_min_ms=ts_min, ts_max_ms=ts_max, span_days=(ts_max - ts_min) / 86400000,
        max_size=max_size, max_ttl=max_ttl, ttl0_records=n_ttl0_records,
        s_max_plus_ttl=s_max_plus_ttl, has_key0=has_key0, has_gold_key=has_gold,
        elapsed=time.time() - T0,
    )
    print(json.dumps(out))


if __name__ == '__main__':
    main(int(sys.argv[1]))

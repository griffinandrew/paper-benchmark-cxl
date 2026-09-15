#!/usr/bin/env python3
"""Independent recomputation of read-through stats from a 25-byte-record .bin trace.

One streaming pass computes exact whole-trace stream stats (records, sum of sizes,
cmd check, timestamp order, ttl/size maxima) and collects every record whose key
satisfies (key & mask) == v for each v in --values.  Each selected subset is then
analysed on its own: distinct objects, per-object sizes, size/ttl consistency per key,
TTL-honoured fills and the per-second live-bytes series.

mask=0xFF with one value -> a 1/256 hash sample of OBJECTS.
mask=0x0F with all 16 values across processes -> an exact partition of the key space.
"""
import argparse, json, os, sys, time
import numpy as np

DT = np.dtype([('ts', '<u8'), ('cmd', 'u1'), ('key', '<u8'), ('size', '<u4'), ('ttl', '<u4')], align=False)
assert DT.itemsize == 25
L = 1 << 21          # per-second axis length (C tool assumes the same bound; asserted below)
SHIFT = 22           # composite = run_id << 22 | second  (second < 2**21 asserted)

ap = argparse.ArgumentParser()
ap.add_argument('--cluster', type=int, required=True)
ap.add_argument('--mask', type=lambda x: int(x, 0), required=True)
ap.add_argument('--values', required=True)
ap.add_argument('--out', required=True)
ap.add_argument('--chunk', type=int, default=40_000_000)
ap.add_argument('--save-arrays', action='store_true')
a = ap.parse_args()
vals = [int(v, 0) for v in a.values.split(',')]
assert 0 < a.mask <= 0xFF
lut = np.zeros(256, dtype=bool)
for b in range(256):
    if (b & a.mask) in vals:
        lut[b] = True

path = os.path.expanduser(f'~/traces/twitter/cluster{a.cluster}.bin')
fsize = os.path.getsize(path)
assert fsize % 25 == 0, 'file size not a multiple of 25'

t0 = time.time()
records = 0; sum_size = 0; cmd_nonzero = 0; inversions = 0; prev_last = None
ts_min = None; ts_max = 0; ttl_max = 0; size_max = 0; size_min = None; ttl_pos_records = 0
zero_key_records = 0
parts = []
buf = bytearray(a.chunk * 25)
mv = memoryview(buf)
with open(path, 'rb', buffering=0) as f:
    while True:
        got = 0
        while got < len(buf):
            r = f.readinto(mv[got:])
            if not r:
                break
            got += r
        if got == 0:
            break
        assert got % 25 == 0
        n = got // 25
        arr = np.frombuffer(buf, dtype=DT, count=n)
        raw = np.frombuffer(buf, dtype=np.uint8, count=got).reshape(n, 25)
        ts = arr['ts']; sz = arr['size']; tl = arr['ttl']
        records += n
        sum_size += int(sz.sum(dtype=np.uint64))
        cmd_nonzero += int(np.count_nonzero(raw[:, 8]))
        inversions += int(np.count_nonzero(ts[1:] < ts[:-1]))
        if prev_last is not None and ts[0] < prev_last:
            inversions += 1
        prev_last = int(ts[-1])
        tmn = int(ts.min()); tmx = int(ts.max())
        ts_min = tmn if ts_min is None else min(ts_min, tmn); ts_max = max(ts_max, tmx)
        ttl_max = max(ttl_max, int(tl.max())); size_max = max(size_max, int(sz.max()))
        smn = int(sz.min()); size_min = smn if size_min is None else min(size_min, smn)
        ttl_pos_records += int(np.count_nonzero(tl))
        zero_key_records += int(np.count_nonzero(arr['key'] == 0))
        sel = lut[raw[:, 9]]          # byte 9 = least significant byte of the LE key
        if sel.any():
            parts.append(arr[sel].copy())
        if got < len(buf):
            break
assert records * 25 == fsize
t_stream = time.time() - t0
cat = np.concatenate(parts) if parts else np.zeros(0, dtype=DT)
del parts, buf, mv
assert ts_max // 1000 < L, 'timestamps beyond per-second axis'

stream = dict(cluster=a.cluster, records=records, sum_size=sum_size,
              mean_per_request=sum_size / records, cmd_nonzero=cmd_nonzero,
              ts_inversions=inversions, ts_min=ts_min, ts_max=ts_max,
              span_days=(ts_max - ts_min) / 1000 / 86400, ttl_max=ttl_max,
              size_min=size_min, size_max=size_max, ttl_pos_records=ttl_pos_records,
              zero_key_records=zero_key_records, selected_records=int(len(cat)),
              stream_seconds=t_stream)

def pct(sorted_sizes, k):
    n = len(sorted_sizes)
    mine = int(sorted_sizes[(k * (n - 1)) // 100])
    c = -(-(k * n) // 100); c = max(c, 1) - 1        # binwss.c: first s with cum >= ceil(q n)
    return mine, int(sorted_sizes[c])

def analyse(sub):
    key = sub['key']; s = (sub['ts'] // 1000).astype(np.int64)
    order = np.lexsort((s, key))                     # key primary, time secondary, stable
    key = key[order]; s = s[order]
    size = sub['size'][order].astype(np.int64); ttl = sub['ttl'][order].astype(np.int64)
    del order
    n = len(key)
    newrun = np.empty(n, dtype=bool); newrun[0] = True
    np.not_equal(key[1:], key[:-1], out=newrun[1:])
    starts = np.flatnonzero(newrun); del newrun
    nobj = len(starts)
    ends = np.r_[starts[1:], n]
    lens = ends - starts
    run_id = np.repeat(np.arange(nobj, dtype=np.int64), lens)
    osize = size[starts]; ottl = ttl[starts]
    size_viol = int(np.count_nonzero(size != osize[run_id]))
    ttl_viol = int(np.count_nonzero(ttl != ottl[run_id]))
    omax = np.maximum.reduceat(size, starts)
    maxfirst_diff = int(np.count_nonzero(omax != osize))
    sum_req_sel = int(size.sum())
    # TTL-honoured fills, all keys advanced in lock-step with searchsorted
    comp = (run_id << SHIFT) | s
    del run_id
    fs = [s[starts]]; fz = [osize]; ft = [ottl]
    act = np.flatnonzero(ottl > 0); pos = starts[act]
    iters = 0
    while act.size:
        target = comp[pos] + ottl[act]
        newpos = np.searchsorted(comp, target, side='left')
        ok = newpos < ends[act]
        act = act[ok]; pos = newpos[ok]
        if not act.size:
            break
        iters += 1
        fs.append(s[pos]); fz.append(osize[act]); ft.append(ottl[act])
    fs = np.concatenate(fs); fz = np.concatenate(fz); ft = np.concatenate(ft)
    fills = int(len(fs))
    e = fs + ft
    exp_mask = (ft > 0) & (e < L)
    db = np.bincount(fs, weights=fz, minlength=L)[:L] - np.bincount(e[exp_mask], weights=fz[exp_mask], minlength=L)[:L]
    do = np.bincount(fs, minlength=L)[:L].astype(np.int64) - np.bincount(e[exp_mask], minlength=L)[:L].astype(np.int64)
    db = np.rint(db).astype(np.int64)
    live_b = np.cumsum(db); live_o = np.cumsum(do)
    ss = np.sort(osize)
    res = dict(sel_records=n, distinct=nobj, sum_obj_size=int(osize.sum()),
               size_viol_records=size_viol, ttl_viol_records=ttl_viol, max_ne_first=maxfirst_diff,
               sum_req_size_sel=sum_req_sel, fills=fills, ttl_iters=iters,
               ttl_pos_objects=int(np.count_nonzero(ottl > 0)),
               peak_live_bytes=int(live_b.max()), peak_at_s=int(live_b.argmax()),
               peak_live_objects=int(live_o.max()),
               never_expiring_bytes=int(osize[ottl == 0].sum()))
    for k in (25, 50, 75, 99):
        m, c = pct(ss, k)
        res[f'p{k}'] = m; res[f'p{k}_c'] = c
    arrays = dict(sizes=ss.astype(np.uint32), db_idx=np.flatnonzero(db), db_val=db[db != 0],
                  do_idx=np.flatnonzero(do), do_val=do[do != 0])
    return res, arrays

tagv = cat['key'] & np.uint64(a.mask)
subsets = {}
for v in vals:
    sub = cat[tagv == np.uint64(v)]
    t1 = time.time()
    res, arrays = analyse(sub)
    res['analyse_seconds'] = time.time() - t1
    subsets[hex(v)] = res
    if a.save_arrays:
        np.savez(a.out + f'.{a.mask:#04x}_{v:#04x}.npz', **arrays)
    del sub, arrays
out = dict(stream=stream, mask=a.mask, subsets=subsets, total_seconds=time.time() - t0)
with open(a.out, 'w') as fo:
    json.dump(out, fo, indent=1)
print(json.dumps(out['stream']), flush=True)

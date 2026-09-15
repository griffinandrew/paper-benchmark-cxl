#!/usr/bin/env python3
# Independent numpy TTL-honoured infinite read-through replay (sort-based, no hash table).
# Sort records by key (stable => time order kept within a key). For each record i, nxt[i] is the
# first later record of the same key with s >= s_i + ttl (ttl 0 => none). Fills of a key are the
# chain head -> nxt -> nxt ... ; propagate a frontier from every key's first record.
import sys, time
import numpy as np
dt = np.dtype([('ts', '<u8'), ('cmd', 'u1'), ('key', '<u8'), ('size', '<u4'), ('ttl', '<u4')], align=False)
assert dt.itemsize == 25
c = sys.argv[1]
t0 = time.time()
def log(*a):
    print(f"[{time.time()-t0:7.1f}s]", *a, flush=True)
m = np.memmap(f'/home/heyrichg/traces/twitter/cluster{c}.bin', dtype=dt, mode='r')
N = len(m)
key = np.empty(N, np.uint64); s = np.empty(N, np.uint32); size = np.empty(N, np.uint32); ttl = np.empty(N, np.uint32)
CH = 50_000_000
sumreq = 0; badcmd = 0; nonmono = 0; prev = 0; subsec = 0
for a in range(0, N, CH):
    ch = np.array(m[a:a+CH])
    ts = ch['ts']
    badcmd += int(np.count_nonzero(ch['cmd']))
    subsec += int(np.count_nonzero(ts % 1000))
    nonmono += int(np.count_nonzero(ts[1:] < ts[:-1])) + int(ts[0] < prev)
    prev = int(ts[-1])
    key[a:a+len(ch)] = ch['key']; s[a:a+len(ch)] = ts // 1000
    size[a:a+len(ch)] = ch['size']; ttl[a:a+len(ch)] = ch['ttl']
    sumreq += int(ch['size'].sum(dtype=np.uint64))
    del ch, ts
log("loaded", N, "badcmd", badcmd, "nonmono", nonmono, "subsec", subsec)
maxs = int(s.max())
assert maxs < (1 << 21)
order = np.argsort(key, kind='stable')
log("argsorted")
ks = key[order]; del key
s = s[order]; size = size[order]; ttl = ttl[order]
del order
newg = np.empty(N, bool); newg[0] = True; np.not_equal(ks[1:], ks[:-1], out=newg[1:])
del ks
heads = np.flatnonzero(newg); D = len(heads)
cnt = np.diff(np.append(heads, N))
size_mis = int(np.count_nonzero(size != np.repeat(size[heads], cnt)))
ttl_mis = int(np.count_nonzero(ttl != np.repeat(ttl[heads], cnt)))
log("distinct", D, "size_mis", size_mis, "ttl_mis", ttl_mis)
gid = np.cumsum(newg, dtype=np.int64); gid -= 1
del newg
comp = gid << 21; comp += s
del gid
assert bool(np.all(comp[1:] >= comp[:-1]))
tgt = comp + ttl.astype(np.int64)
z = ttl == 0
tgt[z] = ((comp[z] >> 21) + 1) << 21   # ttl 0: no successor within the key
del z
nxt = np.searchsorted(comp, tgt, side='left')
del tgt
ok = nxt < N
same = np.zeros(N, bool)
same[ok] = (comp[nxt[ok]] >> 21) == (comp[ok] >> 21)
nxt[~same] = N
del ok, same, comp
log("nxt built")
isfill = np.zeros(N, bool)
fr = heads; it = 0
while fr.size:
    isfill[fr] = True
    fr = nxt[fr]; fr = fr[fr < N]; it += 1
del nxt
fi = np.flatnonzero(isfill); F = len(fi)
log("fills", F, "iterations(max fills per key)", it)
fs = s[fi].astype(np.int64); fv = size[fi].astype(np.float64); ft = ttl[fi].astype(np.int64)
M = maxs + 1
add = np.bincount(fs, weights=fv, minlength=M); addo = np.bincount(fs, minlength=M)
ex = fs + ft; msk = (ft > 0) & (ex <= maxs)
sub = np.bincount(ex[msk], weights=fv[msk], minlength=M); subo = np.bincount(ex[msk], minlength=M)
live = np.cumsum(add - sub); liveo = np.cumsum(addo - subo)
pk = int(np.argmax(live))
hs = np.sort(size[heads])
wss = int(hs.sum(dtype=np.uint64))
pct = {q: int(hs[int(q * (D - 1))]) for q in (0.25, 0.5, 0.75, 0.99)}
print(f"RESULT cluster{c} records={N} distinct={D} WSS_bytes={wss} WSS_GiB={wss/2**30:.4f} mean_object={wss/D:.2f} "
      f"mean_per_request={sumreq/N:.2f} pct_floor={pct} set_ratio_inf={D/N:.6f} fills_ttl={F} set_ratio_ttl={F/N:.6f} "
      f"peak_live_bytes={int(live[pk])} peak_live_GiB={live[pk]/2**30:.4f} peak_at_s={pk} objs_at_peak={int(liveo[pk])} "
      f"peak_objs={int(liveo.max())} size_mis={size_mis} ttl_mis={ttl_mis} maxs={maxs}", flush=True)

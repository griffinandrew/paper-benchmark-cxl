#!/usr/bin/env python3
"""Merge Task B outputs: per-tag sample estimates and exact nibble-partition results."""
import glob, json, os, sys
import numpy as np

GIB = 1 << 30
L = 1 << 21
DRAFT = {  # cluster: records, distinct, set_inf, set_ttl, mean_obj, mean_req, p25, p50, p75, p99, wss_gib, peak_gib
    19: (1404330398, 295517850, 0.2104, 0.3496, 99, 106, 89, 101, 114, 137, 27.27, 3.62),
    37: (1915084646, 583626220, 0.3048, 0.5245, 20358, 9780, 1276, 12687, 25611, 79076, 11065.43, 1.28),
    35: (1159604930, 40835282, 0.0352, 0.0352, 1893, 1961, 318, 985, 3584, 5388, 71.98, 0.02),
    3: (814633646, 6239718, 0.0077, 0.0077, 109, 126, 57, 65, 103, 748, 0.63, 0.62),
    7: (851370561, 4467941, 0.0052, 0.1138, 2065, 2407, 1937, 2094, 2194, 2653, 8.59, 2.77),
    23: (1995856345, 1360987963, 0.6819, 0.6908, 225, 177, 127, 129, 220, 1082, 285.34, 0.15),
}
FIELDS = ['records', 'distinct', 'set_inf', 'set_ttl', 'mean_obj', 'mean_req', 'p25', 'p50', 'p75', 'p99', 'wss_gib', 'peak_gib']

def est(stream, sub, scale):
    r = stream['records']
    return dict(records=r, distinct=scale * sub['distinct'], set_inf=scale * sub['distinct'] / r,
                set_ttl=scale * sub['fills'] / r, mean_obj=sub['sum_obj_size'] / sub['distinct'],
                mean_req=stream['mean_per_request'], p25=sub['p25'], p50=sub['p50'], p75=sub['p75'],
                p99=sub['p99'], wss_gib=scale * sub['sum_obj_size'] / GIB,
                peak_gib=scale * sub['peak_live_bytes'] / GIB,
                c_conv_maxdiff=max(abs(sub[f'p{k}'] - sub[f'p{k}_c']) for k in (25, 50, 75, 99)),
                viol=(sub['size_viol_records'], sub['ttl_viol_records'], sub['max_ne_first']))

out = {}
for c in DRAFT:
    rec = {}
    f = f'sample_c{c}.json'
    if os.path.exists(f):
        d = json.load(open(f))
        rec['stream'] = d['stream']
        rec['samples'] = {t: est(d['stream'], s, 256) for t, s in d['subsets'].items()}
    parts = sorted(glob.glob(f'exact_c{c}/part_*.json'))
    subs = {}; stream = None
    for p in parts:
        if os.path.getsize(p) > 0:
            d = json.load(open(p)); stream = d['stream']; subs.update(d['subsets'])
    if len(subs) == 16:
        sizes = []; db = np.zeros(L, np.int64); do = np.zeros(L, np.int64)
        for p in parts:
            for v in json.load(open(p))['subsets']:
                z = np.load(p + f'.0x0f_{int(v, 16):#04x}.npz')
                sizes.append(z['sizes']); np.add.at(db, z['db_idx'], z['db_val']); np.add.at(do, z['do_idx'], z['do_val'])
        ss = np.sort(np.concatenate(sizes)); n = len(ss)
        agg = dict(distinct=n, sum_obj_size=int(ss.sum(dtype=np.uint64)),
                   fills=sum(s['fills'] for s in subs.values()),
                   sel_records=sum(s['sel_records'] for s in subs.values()),
                   size_viol_records=sum(s['size_viol_records'] for s in subs.values()),
                   ttl_viol_records=sum(s['ttl_viol_records'] for s in subs.values()),
                   max_ne_first=sum(s['max_ne_first'] for s in subs.values()))
        lb = np.cumsum(db); lo = np.cumsum(do)
        agg['peak_live_bytes'] = int(lb.max()); agg['peak_at_s'] = int(lb.argmax()); agg['peak_live_objects'] = int(lo.max())
        agg['sum_req_size_sel'] = sum(s['sum_req_size_sel'] for s in subs.values())
        for k in (25, 50, 75, 99):
            agg[f'p{k}'] = int(ss[(k * (n - 1)) // 100])
            ci = max(-(-(k * n) // 100), 1) - 1
            agg[f'p{k}_c'] = int(ss[ci])
        e = est(stream, agg, 1)
        e['sel_records_total'] = agg['sel_records']; e['sum_req_check'] = agg['sum_req_size_sel'] == stream['sum_size']
        e['peak_at_s'] = agg['peak_at_s']; e['peak_live_objects'] = agg['peak_live_objects']
        rec['exact'] = e
    out[c] = rec

json.dump(out, open('merged.json', 'w'), indent=1, default=int)
for c, rec in out.items():
    print(f'=== cluster{c}')
    if 'stream' in rec:
        s = rec['stream']
        print('  stream:', {k: s[k] for k in ('records', 'mean_per_request', 'cmd_nonzero', 'ts_inversions', 'span_days', 'ttl_max', 'size_max', 'zero_key_records', 'selected_records', 'stream_seconds')})
    print('  ' + 'row'.ljust(8) + ''.join(f.rjust(13) for f in FIELDS))
    print('  ' + 'draft'.ljust(8) + ''.join(f'{v:13.4f}' if isinstance(v, float) else f'{v:13d}' for v in DRAFT[c]))
    for t, e in rec.get('samples', {}).items():
        print('  ' + t.ljust(8) + ''.join(f'{e[f]:13.4f}' if isinstance(e[f], float) else f'{e[f]:13d}' for f in FIELDS), 'cdiff', e['c_conv_maxdiff'], 'viol', e['viol'])
    if 'exact' in rec:
        e = rec['exact']
        print('  ' + 'EXACT'.ljust(8) + ''.join(f'{e[f]:13.4f}' if isinstance(e[f], float) else f'{e[f]:13d}' for f in FIELDS), 'cdiff', e['c_conv_maxdiff'], 'viol', e['viol'], 'selsum', e['sel_records_total'], e['sum_req_check'], 'peak_at', e['peak_at_s'])

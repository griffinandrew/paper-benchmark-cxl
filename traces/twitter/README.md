# Twitter cache traces for paper-benchmark

Source: Twitter twemcache traces, https://ftp.pdl.cmu.edu/pub/datasets/twemcacheWorkload/open_source/
(CC-BY, Yang et al., OSDI 2020). Downloaded 2026-09-14 (clusters 19, 37) and 2026-09-15 (the rest).

| File | GET records | Size | Source lines | Unique raw keys | Span | Downloaded |
|---|--:|--:|--:|--:|--:|---|
| cluster19.bin | 1,404,330,398 | 35.1 GB | 2,006,896,318 | 328,491,889 | 7.27 days | 2026-09-14 |
| cluster37.bin | 1,915,084,646 | 47.9 GB | 3,168,270,709 | 697,149,899 | 7.24 days | 2026-09-14 |
| cluster26.bin | 110,029,212 | 2.8 GB | 156,594,627 | 12,231,055 | 7.39 days | 2026-09-15 |
| cluster50.bin | 71,123,080 | 1.8 GB | 139,655,585 | 2,658,481 | 6.86 days | 2026-09-15 |
| cluster53.bin | 178,433,133 | 4.5 GB | 246,508,262 | 7,263,330 | 2.14 days | 2026-09-15 |
| cluster3.bin | 814,633,646 | 20.4 GB | 820,307,312 | 6,265,139 | 7.30 days | 2026-09-15 |
| cluster7.bin | 851,370,561 | 21.3 GB | 1,044,513,075 | 4,467,952 | 7.24 days | 2026-09-15 |
| cluster8.bin | 655,690,742 | 16.4 GB | 1,302,137,879 | 267,311 | 7.28 days | 2026-09-15 |
| cluster35.bin | 1,159,604,930 | 29.0 GB | 1,828,228,908 | 127,904,403 | 7.23 days | 2026-09-15 |
| cluster45.bin | 148,615,461 | 3.7 GB | 227,773,739 | 65,513,633 | 7.27 days | 2026-09-15 |
| cluster49.bin | 415,283,000 | 10.4 GB | 799,295,267 | 1,594,452 | 7.26 days | 2026-09-15 |
| cluster23.bin | 1,995,856,345 | 49.9 GB | 5,333,543,178 | 1,441,793,798 | 7.21 days | 2026-09-15 |

Raw downloads are in `raw/`. Converter summaries are in `logs/cluster<N>.summary.txt`.

## Format
paper-benchmark 25-byte little-endian records, no header (see paper-benchmark-cxl/src/access.rs):
`u64 timestamp_ms | u8 command (always 0 = GET) | u64 key | u32 value_size | u32 ttl_seconds (0 = none)`

## Conversion rules
- All sets are removed. Only get requests are emitted.
- Zero-size gets are kept. Every get carries its key's max value size and max TTL over the whole week.
- A get is dropped only if its key never has a nonzero value size anywhere in the trace.
- key = xxh3_64 (seed 0) of the raw anonymized key string, because the record key field is a u64.
- timestamp = trace seconds x 1000. TTL stays in seconds, which is what paper-cache uses.

## Running the benchmark
- Use `--client-type read-through` (in-process paper-benchmark) or `--read-through` (the socket client, `paper-bench-client`). These traces contain no sets, so lookaside mode never fills the cache.
- TTLs are only applied with `--native-time`, which replays at real speed (about 7.3 days). Without it the benchmark forces ttl = none.

## Regenerating or adding a cluster
Put `cluster<N>.sort.zst` in `raw/`, then run `./convert.sh <N>` (about 30 minutes per 3B source lines, one core, up to ~40 GB RAM).
`./fetch_convert.sh <N>...` downloads from the CMU mirror, checks `zstd -t`, and converts in parallel. `./eval_candidates.sh <N>...` also runs the three `wss/` tools.
The converter source is in `tools-twitter2paper/`.

## Read-through characteristics

Computed 2026-09-15 from the `.bin` files with `wss/binwss` and `wss/wss_ttl`, then recomputed independently from the records: exactly for 11 clusters, and for cluster19 from eight 1/256 key samples, all within ±0.3%. The recomputation found one wrong value in the first draft, cluster53's peak live, caused by a bug in `wss_ttl` that is now fixed (see the notes).

### Definitions

- **Read-through**: every record is sent as a GET. A GET that misses is followed by one SET of the record's size, so SETs = misses.
- **GET:SET, infinite cache**: an infinite cache misses each distinct object exactly once, so GET:SET = `records : distinct objects`, shown as `1 : distinct/records` with GETs per SET in brackets. `distinct/records` is the miss-ratio floor. A finite cache misses more, so real replays have more SETs. Written the way `paper-benchmark-cxl/results/*.md` writes it, hits:SETs = `(1 - m) : m` with the same `m`.
- **GET:SET, TTLs honoured**: the same, but an object is filled again when a GET arrives after it expired. An object filled at second `s` with TTL `T` is live for `[s, s+T)`: a GET at exactly `s+T` refills it, a hit never extends it, and TTL 0 never expires. Timestamps are whole seconds, so this boundary matters (cluster26 drops from `1 : 0.366` to `1 : 0.256` under `s > fill+T`). This column only describes a `--native-time` replay, and for such a replay it is the floor; the infinite-cache column is unreachable there.
- **Object size**: one sample per distinct object. The size is the one stamped in the `.bin`, which is the key's **maximum** value size over the whole week across all operations (see Conversion rules). That is exactly what a read-through replay of these files stores. It is not the first non-zero size that `paper-benchmark-cxl/results/twitter_trace_working_sets.md` uses for the raw traces, which can be much smaller (cluster8: 1.1 GiB there vs 3.35 GiB here).
- **Mean object** = WSS / distinct objects. **Mean per request** weights each object by how often it is read.
- **p25 / p50 / p75 / p99**: per object, taken as the smallest size whose cumulative count reaches `ceil(q * n)` (the `binwss.c` rule). Under `floor(q * (n-1))` only cluster8's p99 changes (86,905 -> 86,889 B).
- **WSS (read-through)**: sum of object size over distinct objects, i.e. the value bytes an infinite read-through cache holds with TTLs ignored. Per-object metadata is **not** included.
- **Peak live, TTLs honoured**: the largest value-byte total live in an infinite TTL-honouring cache at any second. It is a peak, not a steady state, and never exceeds the WSS.

### Table

| trace | GET records | distinct objects | GET:SET, infinite cache | GET:SET, TTLs honoured | mean object | mean per request | p25 | p50 | p75 | p99 | WSS (read-through) | peak live, TTLs honoured | max TTL | span |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| cluster19 | 1,404,330,398 | 295,517,850 | 1 : 0.210 (4.75) | 1 : 0.350 (2.86) | 99 B | 106 B | 89 B | 101 B | 114 B | 137 B | 27.27 GiB | 3.63 GiB | 28,800 s | 7.27 d |
| cluster37 | 1,915,084,646 | 583,626,220 | 1 : 0.305 (3.28) | 1 : 0.524 (1.91) | 20,358 B | 9,780 B | 1,276 B | 12,687 B | 25,611 B | 79,076 B | 11,065.43 GiB (10.8 TiB) | 1.28 GiB | 7,200 s | 7.24 d |
| cluster26 | 110,029,212 | 12,211,000 | 1 : 0.111 (9.01) | 1 : 0.366 (2.73) | 947 B | 1,356 B | 113 B | 220 B | 490 B | 12,403 B | 10.76 GiB | 66.7 MiB | 14,401 s | 7.39 d |
| cluster50 | 71,123,080 | 2,118,036 | 1 : 0.0298 (33.6) | 1 : 0.465 (2.15) | 66,088 B | 82,993 B | 37,046 B | 71,467 B | 109,298 B | 114,170 B | 130.36 GiB | 9.08 GiB | 1,201 s | 6.86 d |
| cluster53 | 178,433,133 | 2,825,288 | 1 : 0.0158 (63.2) | 1 : 0.0158 (63.2) | 5,338 B | 10,965 B | 8 B | 96 B | 5,049 B | 36,630 B | 14.05 GiB | 14.05 GiB | 2,592,001 s | 2.14 d |
| cluster3 | 814,633,646 | 6,239,718 | 1 : 0.00766 (131) | 1 : 0.00773 (129) | 109 B | 126 B | 57 B | 65 B | 103 B | 748 B | 649.5 MiB | 634.5 MiB | 604,801 s | 7.30 d |
| cluster7 | 851,370,561 | 4,467,941 | 1 : 0.00525 (191) | 1 : 0.114 (8.79) | 2,065 B | 2,407 B | 1,937 B | 2,094 B | 2,194 B | 2,653 B | 8.59 GiB | 2.77 GiB | 43,198 s | 7.24 d |
| cluster8 | 655,690,742 | 265,926 | 1 : 0.000406 (2,466) | 1 : 0.0801 (12.5) | 13,508 B | 37,879 B | 3,386 B | 8,010 B | 16,989 B | 86,905 B | 3.35 GiB | 2.84 GiB | 1,381 s | 7.28 d |
| cluster35 | 1,159,604,930 | 40,835,282 | 1 : 0.0352 (28.4) | 1 : 0.0352 (28.4) | 1,893 B | 1,961 B | 318 B | 985 B | 3,584 B | 5,388 B | 71.98 GiB | 21.2 MiB | 60 s | 7.23 d |
| cluster45 | 148,615,461 | 43,279,039 | 1 : 0.291 (3.43) | 1 : 0.291 (3.43) | 121 B | 117 B | 117 B | 122 B | 126 B | 208 B | 4.88 GiB | 4.88 GiB | 1,296,001 s | 7.27 d |
| cluster49 | 415,283,000 | 1,115,894 | 1 : 0.00269 (372) | 1 : 0.0142 (70.3) | 10,827 B | 36,210 B | 763 B | 3,475 B | 13,845 B | 59,148 B | 11.25 GiB | 10.64 GiB | 86,401 s | 7.26 d |
| cluster23 | 1,995,856,345 | 1,360,987,963 | 1 : 0.682 (1.47) | 1 : 0.691 (1.45) | 225 B | 177 B | 127 B | 129 B | 220 B | 1,082 B | 285.34 GiB | 156.1 MiB | 2,701 s | 7.21 d |

### Reading the table

- **Spans differ.** cluster53 covers only 2.14 days and cluster50 6.86 days; the rest cover 7.21-7.39 days. Distinct objects, WSS and GET:SET all grow with trace length, so rows are not directly comparable.
- **Why the two GET:SET columns match on some rows.** cluster53: its 21-30 day TTLs cannot expire in 2.14 days. cluster45: 15-day TTLs over 7.27 days. cluster35: almost all of its keys have a 60 s TTL, but no key is read 60 s or more after its fill, so nothing ever refills; a `--native-time` replay holds at most 21.2 MiB, while the TTL-ignored WSS is 71.98 GiB. cluster3: 7-day TTLs over 7.30 days, so the two differ only in the third significant figure.
- **Peaks can be warm-up transients.** cluster8 peaks at 2.84 GiB at second 1,379, the last second before its 1,380 s TTLs start expiring; its time-averaged live set is 2.51 GiB.
- **Metadata can outweigh the values.** WSS counts value bytes only. At paper-cache's charged 112 B per object (DashMap design; real use is higher), metadata alone would be cluster19 30.8 GiB against a 27.3 GiB WSS; cluster3 0.7 GiB against a 0.6 GiB WSS; cluster45 4.5 GiB against a 4.9 GiB WSS; cluster23 142.0 GiB against a 285.3 GiB WSS. Size a cache as roughly WSS + distinct objects x per-object overhead.
- **Removed operations.** Only get/gets are replayed. Per GET, the raw traces also had: cluster19 0.33; cluster37 0.54; cluster26 0.42; cluster50 0.92; cluster53 0.13; cluster3 0.01; cluster7 0.23; cluster8 0.99; cluster35 0.04; cluster45 0.17; cluster49 0.76; cluster23 1.67. Where this is near or above 1 (clusters 8, 23, 50), most of the original workload is gone.
- **Dropped GETs.** A GET is dropped only if its key never has a size anywhere in the trace. That removed cluster19 6.6%; cluster37 6.8%; cluster50 2.2%; cluster53 17.9%; cluster35 33.9%; cluster45 23.5%; cluster49 8.8% of GETs, and under 1% elsewhere.
- **Tool fix.** `wss/wss_ttl.c` had a 2^21-second expiry wheel guarded on the record second rather than the expiry second, so 30-day TTLs wrote past the end of its arrays. That corrupted cluster53's first output (peak 14.07 GiB, above its own WSS). The wheel is now 2^23 s with a bound check, and the tool also prints exact byte counts. All twelve clusters were re-run with it (`logs/wss_ttl_rerun/`); only cluster53's figures changed. The corrupt copy is kept as `wss/wss_ttl_cluster53.csv.corrupt-2^21-wheel`.
- WSS at trace prefixes (for `--trace-limit`) is in `wss/wss_curve_cluster<N>.csv`; for example cluster37 is 201 GiB and cluster19 1.0 GiB at 20M records.

## Record-level verification of the conversions

Every converted `.bin` was checked against its raw `.sort.zst`, with code written separately from `twitter2paper`.

- **Full check** (`pyverify.py <N>`, pure Python). It rebuilds the expected GET stream from the raw CSV and compares every record. The rules checked: a raw get/gets is emitted iff its key has a nonzero size somewhere in the trace; `ts = csv_seconds x 1000`; `cmd = 0`; size = the key's max size over all ops; ttl = the key's max TTL over all ops; one raw key maps to one u64 and no two keys share one; no records are left over.
- **Sampled check** (`tools-sampleverify <N>`, Rust). For traces whose key count is too large for the full check, it follows every key with `xxh3 & 0xFF == 0x5A` (1 in 256) through the whole raw trace and the whole `.bin`. Per key it checks the emitted count, size, TTL, and an order-sensitive fold of the timestamps. Over the whole `.bin` it checks that every command byte is 0 and that timestamps never decrease. It shares only the hash function with the converter.

| trace | check | records compared | zero-size GETs kept | GETs dropped (key never sized) | result |
|---|---|--:|--:|--:|---|
| cluster19 | sampled, 1/256 keys | 5,473,831 of 1,404,330,398 | - | 98,966,609 (converter count) | PASS |
| cluster37 | sampled, 1/256 keys | 6,969,183 of 1,915,084,646 | - | 139,538,316 (converter count) | PASS |
| cluster26 | full | 110,029,212 | 48,746,316 | 111,469 | PASS |
| cluster50 | full | 71,123,080 | 30,705,791 | 1,610,723 | PASS |
| cluster53 | full | 178,433,133 | 11,190,992 | 38,977,853 | PASS |
| cluster3 | full | 814,633,646 | 3,968,902 | 80 | PASS |
| cluster7 | full | 851,370,561 | 193,224,393 | 11 | PASS |
| cluster8 | full | 655,690,742 | 19,551,508 | 3,146 | PASS |
| cluster35 | full | 1,159,604,930 | 2,803,316 | 594,174,714 | PASS |
| cluster45 | full | 148,615,461 | 29,502,592 | 45,640,892 | PASS |
| cluster49 | full | 415,283,000 | 16,540,068 | 40,004,576 | PASS |
| cluster23 | sampled, 1/256 keys | 7,476,185 of 1,995,856,345 | - | 2,509,423 (converter count) | PASS |

Scripts: `pyverify.py`, `tools-sampleverify/`. Outputs: `logs/cluster<N>.pyverify.txt`, `logs/cluster<N>.sampleverify.txt`.

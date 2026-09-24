# Twitter cache traces for paper-benchmark

Source: Twitter twemcache traces, https://ftp.pdl.cmu.edu/pub/datasets/twemcacheWorkload/open_source/
(CC-BY, Yang et al., OSDI 2020). Downloaded 2026-09-14 (clusters 19, 37) and 2026-09-15 (the rest).

**Format v2 since 2026-09-23:** every record carries the request's real (anonymized) key bytes, and every size below counts key + value. The v1 files hashed each key to a u64 and dropped its size; they were regenerated in place, with the same conversion rules otherwise, and their conversion logs are kept in `logs/v1-2026-09-15/`.

| File | GET records | Size | Source lines | Unique raw keys | Span | Downloaded |
|---|--:|--:|--:|--:|--:|---|
| cluster19.bin | 1,404,330,398 | 85.4 GB | 2,006,896,318 | 328,491,889 | 7.27 days | 2026-09-14 |
| cluster37.bin | 1,915,084,646 | 173.7 GB | 3,168,270,709 | 697,149,899 | 7.24 days | 2026-09-14 |
| cluster26.bin | 110,029,212 | 14.7 GB | 156,594,627 | 12,231,055 | 7.39 days | 2026-09-15 |
| cluster50.bin | 71,123,080 | 2.6 GB | 139,655,585 | 2,658,481 | 6.86 days | 2026-09-15 |
| cluster53.bin | 178,433,133 | 9.6 GB | 246,508,262 | 7,263,330 | 2.14 days | 2026-09-15 |
| cluster3.bin | 814,633,646 | 30.1 GB | 820,307,312 | 6,265,139 | 7.30 days | 2026-09-15 |
| cluster7.bin | 851,370,561 | 29.4 GB | 1,044,513,075 | 4,467,952 | 7.24 days | 2026-09-15 |
| cluster8.bin | 655,690,742 | 26.9 GB | 1,302,137,879 | 267,311 | 7.28 days | 2026-09-15 |
| cluster35.bin | 1,159,604,930 | 42.9 GB | 1,828,228,908 | 127,904,403 | 7.23 days | 2026-09-15 |
| cluster45.bin | 148,615,461 | 4.2 GB | 227,773,739 | 65,513,633 | 7.27 days | 2026-09-15 |
| cluster49.bin | 415,283,000 | 25.7 GB | 799,295,267 | 1,594,452 | 7.26 days | 2026-09-15 |
| cluster23.bin | 1,995,856,345 | 109.7 GB | 5,333,543,178 | 1,441,793,798 | 7.21 days | 2026-09-15 |

The raw downloads were deleted on 2026-09-24, after every file was converted and verified; `fetch_convert.sh` downloads them into `raw/` again, which re-converting and the checks against the source need. Converter summaries are in `logs/cluster<N>.summary.txt`.

## Format
v2: a 64-byte header, then variable-length little-endian records (layout defined in `tools-twitter2paper`,
read by paper-benchmark-cxl's `src/access.rs` and `src/trace_source.rs`, which detect v1 or v2 from the first bytes):

| bytes | header field |
|---|---|
| 0-7 | magic `PBTRACE2` |
| 8 | `0xFF`: where a v1 record keeps its command byte, and not a valid command, so a v1-only reader stops at once instead of replaying garbage |
| 9 | format version (2) |
| 10-11 | header length (64) |
| 16-23 | record count |
| 24-31, 32-39 | first and last record's timestamp |
| 40-47 | key bytes over all records |
| 48-55 | body bytes (file size minus 64) |

Record: `u64 timestamp_ms | u8 command (always 0 = GET) | u8 key_len | u32 value_size | u32 ttl_seconds (0 = none) | key_len key bytes`.

Tools that read only 25-byte v1 records (`wss/`, `recompute/`, `review_ttl/`) take a v2 file through
`tools-twitter2paper/target/release/twitter2paper v1view cluster<N>.bin`, which streams it as v1 records with
key = xxh3_64 of the key bytes: byte-identical to what the v1 converter wrote (checked on a 200k-row cluster19
sample, and by the WSS replay under Record-level verification). `v1view --with-keys` puts key + value bytes in each
record's size field instead, which is how the key + value figures below were computed. `wss/relaunch_wss.sh` and
`eval_candidates.sh` use `v1view`; `tools/trace_fill` refuses v2 input.

## Conversion rules
- All sets are removed. Only get requests are emitted.
- Zero-size gets are kept. Every get carries its key's max value size and max TTL over the whole week.
- A get is dropped only if its key never has a nonzero value size anywhere in the trace.
- key = the raw anonymized key string's bytes, unchanged (v1 stored its xxh3_64 instead). The converter stops before writing anything if a key is longer than 255 bytes; the longest here is 250, memcached's limit.
- timestamp = trace seconds x 1000. TTL stays in seconds, which is what paper-cache uses.

## Keys

Twitter anonymized each key character by character, keeping its length and its namespace prefixes, and
recorded the original key size in its own `key_size` column. The converter compares that column with the key
string's byte length on every raw line: they agree on all 17,073,724,859 lines of these twelve traces except cluster26: 1 line, where the
string is one byte shorter than the column (an anonymization quirk; the record keeps the string as it is).

So the keys are real sizes, and they vary within most clusters. Mean key size per GET record of the v2 files,
beside the per-cluster mean Twitter publishes (`stat/2020Mar.md` of
[twitter/cache-trace](https://github.com/twitter/cache-trace)), and the key bytes an infinite cache holds (each
distinct object's key once) as a share of the key + value WSS:

| trace | key, mean per GET | min-max | Twitter's mean | key bytes, distinct objects | share of WSS |
|---|--:|--:|--:|--:|--:|
| cluster19 | 42.8 B | 19-53 B | 42 B | 11.62 GiB | 29.9% |
| cluster37 | 72.7 B | 68-82 B | 72 B | 38.91 GiB | 0.4% |
| cluster26 | 115.3 B | 23-250 B | 122 B | 1.45 GiB | 11.9% |
| cluster50 | 18.5 B | 7-23 B | 18 B | 37.3 MiB | 0.0% |
| cluster53 | 35.8 B | 10-64 B | 36 B | 80.8 MiB | 0.6% |
| cluster3 | 19.0 B | 8-19 B | 19 B | 112.5 MiB | 14.8% |
| cluster7 | 16.6 B | 6-250 B | 17 B | 74.8 MiB | 0.8% |
| cluster8 | 23.1 B | 17-26 B | 23 B | 5.9 MiB | 0.2% |
| cluster35 | 19.0 B | 19-19 B | 19 B | 739.9 MiB | 1.0% |
| cluster45 | 10.0 B | 10-10 B | 10 B | 412.7 MiB | 7.6% |
| cluster49 | 44.0 B | 44-44 B | 44 B | 46.8 MiB | 0.4% |
| cluster23 | 36.9 B | 24-96 B | 35 B | 43.56 GiB | 13.2% |

Replayed from these files, paper-benchmark and paper-server store every key at its real length
(`PaperCache<String, _>`), so each cached object is charged its key bytes; the v1 replays charged every key a
flat 8 bytes. Measured on a 138,814-GET cluster19 sample (lru-compact-hybrid, 64 MiB and 4 MiB fast tiers, same
paper-cache commit, only the key type changed): charged size went from 224.7 to 282.3 B per object (+57.6 B, the
24 B `String` plus the 41.5 B mean key, less the old 8), and measured DRAM beyond the value bytes from 144.0 to
210.4 B per object. Hit and miss counts were identical, as they must be: the mapping from key to record is the same.

## Running the benchmark
- Use `--client-type read-through` (in-process paper-benchmark) or `--read-through` (the socket client, `paper-bench-client`). These traces contain no sets, so lookaside mode never fills the cache.
- TTLs are only applied with `--native-time`, which replays at real speed (about 7.3 days). Without it the benchmark forces ttl = none.

## Regenerating or adding a cluster
Put `cluster<N>.sort.zst` in `raw/`, then run `./convert.sh <N>` (about 30 minutes per 3B source lines, one core, up to ~40 GB RAM).
`./fetch_convert.sh <N>...` downloads from the CMU mirror, checks `zstd -t`, and converts in parallel. `./eval_candidates.sh <N>...` also runs the three `wss/` tools.
The converter source is in `tools-twitter2paper/`.

## Read-through characteristics

Sizes count **key + value** bytes, as a cache stores an object (since 2026-09-23): computed from the v2 files with `wss/binwss` and `wss/wss_ttl` fed `twitter2paper v1view --with-keys` (outputs in `wss/kv/`). The values-only WSS keeps its own column. The values-only figures were computed 2026-09-15 from the v1 files and recomputed independently from the records (exactly for 11 clusters, and for cluster19 from eight 1/256 key samples, all within ±0.3%), and the v2 files reproduce them exactly (see Record-level verification). That recomputation found one wrong value in the first draft, cluster53's peak live, caused by a bug in `wss_ttl` that is now fixed (see the notes).

### Definitions

- **Read-through**: every record is sent as a GET. A GET that misses is followed by one SET of the record's size, so SETs = misses.
- **GET:SET, infinite cache**: an infinite cache misses each distinct object exactly once, so GET:SET = `records : distinct objects`, shown as `1 : distinct/records` with GETs per SET in brackets. `distinct/records` is the miss-ratio floor. A finite cache misses more, so real replays have more SETs. Written the way `paper-benchmark-cxl/results/*.md` writes it, hits:SETs = `(1 - m) : m` with the same `m`.
- **GET:SET, TTLs honoured**: the same, but an object is filled again when a GET arrives after it expired. An object filled at second `s` with TTL `T` is live for `[s, s+T)`: a GET at exactly `s+T` refills it, a hit never extends it, and TTL 0 never expires. Timestamps are whole seconds, so this boundary matters (cluster26 drops from `1 : 0.366` to `1 : 0.256` under `s > fill+T`). This column only describes a `--native-time` replay, and for such a replay it is the floor; the infinite-cache column is unreachable there.
- **Object size**: one sample per distinct object: its key's bytes plus the value size stamped in the `.bin`, which is the key's **maximum** value size over the whole week across all operations (see Conversion rules). That is exactly what a read-through replay of these files stores. The value part is not the first non-zero size that `paper-benchmark-cxl/results/twitter_trace_working_sets.md` uses for the raw traces, which can be much smaller (cluster8: 1.1 GiB of values there vs 3.35 GiB here).
- **Mean object** = WSS / distinct objects. **Mean per request** weights each object by how often it is read.
- **p25 / p50 / p75 / p99**: per object, taken as the smallest size whose cumulative count reaches `ceil(q * n)` (the `binwss.c` rule). Under `floor(q * (n-1))` only cluster8's p99 changes (86,905 -> 86,889 B).
- **WSS (read-through)**: sum of object size over distinct objects, i.e. the key and value bytes an infinite read-through cache holds with TTLs ignored. Per-object metadata is **not** included. **WSS, values only** leaves the keys out, which is what this column was before 2026-09-23.
- **Peak live, TTLs honoured**: the largest key + value byte total live in an infinite TTL-honouring cache at any second. It is a peak, not a steady state, and never exceeds the WSS.

### Table

| trace | GET records | distinct objects | GET:SET, infinite cache | GET:SET, TTLs honoured | mean object | mean per request | p25 | p50 | p75 | p99 | WSS (read-through) | WSS, values only | peak live, TTLs honoured | max TTL | span |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| cluster19 | 1,404,330,398 | 295,517,850 | 1 : 0.210 (4.75) | 1 : 0.350 (2.86) | 141 B | 149 B | 130 B | 143 B | 156 B | 183 B | 38.89 GiB | 27.27 GiB | 5.10 GiB | 28,800 s | 7.27 d |
| cluster37 | 1,915,084,646 | 583,626,220 | 1 : 0.305 (3.28) | 1 : 0.524 (1.91) | 20,430 B | 9,853 B | 1,349 B | 12,758 B | 25,681 B | 79,147 B | 11,104.34 GiB (10.8 TiB) | 11,065.43 GiB (10.8 TiB) | 1.32 GiB | 7,200 s | 7.24 d |
| cluster26 | 110,029,212 | 12,211,000 | 1 : 0.111 (9.01) | 1 : 0.366 (2.73) | 1,074 B | 1,471 B | 260 B | 340 B | 622 B | 12,560 B | 12.22 GiB | 10.76 GiB | 70.1 MiB | 14,401 s | 7.39 d |
| cluster50 | 71,123,080 | 2,118,036 | 1 : 0.0298 (33.6) | 1 : 0.465 (2.15) | 66,107 B | 83,012 B | 37,064 B | 71,484 B | 109,314 B | 114,192 B | 130.40 GiB | 130.36 GiB | 9.09 GiB | 1,201 s | 6.86 d |
| cluster53 | 178,433,133 | 2,825,288 | 1 : 0.0158 (63.2) | 1 : 0.0158 (63.2) | 5,368 B | 11,001 B | 29 B | 118 B | 5,101 B | 36,672 B | 14.12 GiB | 14.05 GiB | 14.12 GiB | 2,592,001 s | 2.14 d |
| cluster3 | 814,633,646 | 6,239,718 | 1 : 0.00766 (131) | 1 : 0.00773 (129) | 128 B | 145 B | 76 B | 84 B | 122 B | 767 B | 762.0 MiB | 649.5 MiB | 744.3 MiB | 604,801 s | 7.30 d |
| cluster7 | 851,370,561 | 4,467,941 | 1 : 0.00525 (191) | 1 : 0.114 (8.79) | 2,083 B | 2,424 B | 1,955 B | 2,111 B | 2,211 B | 2,666 B | 8.67 GiB | 8.59 GiB | 2.79 GiB | 43,198 s | 7.24 d |
| cluster8 | 655,690,742 | 265,926 | 1 : 0.000406 (2,466) | 1 : 0.0801 (12.5) | 13,531 B | 37,902 B | 3,410 B | 8,033 B | 17,013 B | 86,926 B | 3.35 GiB | 3.35 GiB | 2.85 GiB | 1,381 s | 7.28 d |
| cluster35 | 1,159,604,930 | 40,835,282 | 1 : 0.0352 (28.4) | 1 : 0.0352 (28.4) | 1,912 B | 1,980 B | 337 B | 1,004 B | 3,603 B | 5,407 B | 72.70 GiB | 71.98 GiB | 21.4 MiB | 60 s | 7.23 d |
| cluster45 | 148,615,461 | 43,279,039 | 1 : 0.291 (3.43) | 1 : 0.291 (3.43) | 131 B | 127 B | 127 B | 132 B | 136 B | 218 B | 5.28 GiB | 4.88 GiB | 5.28 GiB | 1,296,001 s | 7.27 d |
| cluster49 | 415,283,000 | 1,115,894 | 1 : 0.00269 (372) | 1 : 0.0142 (70.3) | 10,871 B | 36,254 B | 807 B | 3,519 B | 13,889 B | 59,192 B | 11.30 GiB | 11.25 GiB | 10.68 GiB | 86,401 s | 7.26 d |
| cluster23 | 1,995,856,345 | 1,360,987,963 | 1 : 0.682 (1.47) | 1 : 0.691 (1.45) | 259 B | 214 B | 161 B | 163 B | 253 B | 1,116 B | 328.90 GiB | 285.34 GiB | 188.1 MiB | 2,701 s | 7.21 d |

### Reading the table

- **Spans differ.** cluster53 covers only 2.14 days and cluster50 6.86 days; the rest cover 7.21-7.39 days. Distinct objects, WSS and GET:SET all grow with trace length, so rows are not directly comparable.
- **Why the two GET:SET columns match on some rows.** cluster53: its 21-30 day TTLs cannot expire in 2.14 days. cluster45: 15-day TTLs over 7.27 days. cluster35: almost all of its keys have a 60 s TTL, but no key is read 60 s or more after its fill, so nothing ever refills; a `--native-time` replay holds at most 21.4 MiB, while the TTL-ignored WSS is 72.70 GiB. cluster3: 7-day TTLs over 7.30 days, so the two differ only in the third significant figure.
- **Peaks can be warm-up transients.** cluster8 peaks at 2.85 GiB at second 1,379, the last second before its 1,380 s TTLs start expiring; its time-averaged live set is 2.51 GiB of values.
- **Metadata can outweigh the data.** WSS counts key and value bytes, not per-object metadata. At paper-cache's charged 112 B per object (DashMap design; real use is higher: 210 B measured with real keys on a cluster19 sample, see Keys), metadata alone would be cluster19 30.8 GiB against a 38.9 GiB WSS; cluster3 0.7 GiB against a 0.7 GiB WSS; cluster45 4.5 GiB against a 5.3 GiB WSS; cluster23 142.0 GiB against a 328.9 GiB WSS. Size a cache as roughly WSS + distinct objects x per-object overhead.
- **Removed operations.** Only get/gets are replayed. Per GET, the raw traces also had: cluster19 0.33; cluster37 0.54; cluster26 0.42; cluster50 0.92; cluster53 0.13; cluster3 0.01; cluster7 0.23; cluster8 0.99; cluster35 0.04; cluster45 0.17; cluster49 0.76; cluster23 1.67. Where this is near or above 1 (clusters 8, 23, 50), most of the original workload is gone.
- **Dropped GETs.** A GET is dropped only if its key never has a size anywhere in the trace. That removed cluster19 6.6%; cluster37 6.8%; cluster50 2.2%; cluster53 17.9%; cluster35 33.9%; cluster45 23.5%; cluster49 8.8% of GETs, and under 1% elsewhere.
- **Tool fix.** `wss/wss_ttl.c` had a 2^21-second expiry wheel guarded on the record second rather than the expiry second, so 30-day TTLs wrote past the end of its arrays. That corrupted cluster53's first output (peak 14.07 GiB, above its own WSS). The wheel is now 2^23 s with a bound check, and the tool also prints exact byte counts. All twelve clusters were re-run with it (`logs/wss_ttl_rerun/`); only cluster53's figures changed. The corrupt copy is kept as `wss/wss_ttl_cluster53.csv.corrupt-2^21-wheel`.
- WSS at trace prefixes (for `--trace-limit`) is in `wss/kv/wss_curve_cluster<N>.csv` (key + value; values only in `wss/wss_curve_cluster<N>.csv`); for example cluster37 is 202 GiB and cluster19 1.4 GiB at 20M records.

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

### Re-verification of the v2 files (2026-09-23)

Both checkers now also require every record's key bytes to equal the raw line's key exactly, and check the header's record count, timestamps and byte totals against the file. `verify` is the converter's own pass over the finished file. The WSS replay streams each v2 file through `v1view` into `wss/binwss`, `wss/wss_curve` and `wss/wss_ttl` and diffs their output against the v1 files' saved output (ignoring the elapsed-time columns): identical output means the v2 file replays exactly the v1 request stream.

| trace | converter `verify` | sampleverify (1/256 keys) | pyverify (full) | WSS replay vs v1 outputs |
|---|---|---|---|---|
| cluster19 | OK | PASS (5,473,831 records) | - | identical (3 of 3) |
| cluster37 | OK | PASS (6,969,183 records) | - | identical (3 of 3) |
| cluster26 | OK | PASS (428,804 records) | PASS (110,029,212 records) | identical (3 of 3) |
| cluster50 | OK | PASS (270,908 records) | PASS (71,123,080 records) | identical (3 of 3) |
| cluster53 | OK | PASS (633,800 records) | PASS (178,433,133 records) | identical (3 of 3) |
| cluster3 | OK | PASS (3,018,030 records) | - | identical (3 of 3) |
| cluster7 | OK | PASS (4,219,937 records) | - | identical (3 of 3) |
| cluster8 | OK | PASS (2,486,386 records) | - | identical (3 of 3) |
| cluster35 | OK | PASS (4,540,533 records) | - | identical (3 of 3) |
| cluster45 | OK | PASS (515,903 records) | PASS (148,615,461 records) | identical (3 of 3) |
| cluster49 | OK | PASS (1,604,392 records) | - | identical (3 of 3) |
| cluster23 | OK | PASS (7,476,185 records) | - | identical (3 of 3) |

Scripts: `realkeys_convert.sh`, `realkeys_verify.sh`, `realkeys_verify_job.sh`, `realkeys_kv_wss.sh`. Outputs: `logs/v2check/` (summary in `SUMMARY.txt`), `wss/v2check/`, `wss/kv/`, `logs/cluster<N>.verify.txt`.

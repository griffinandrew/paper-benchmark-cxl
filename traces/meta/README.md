# Meta CacheLib kvcache traces for paper-benchmark

Meta's two public CacheLib key-value cache traces, converted on mlsys-03 (cxl) into the paper-benchmark v2
format by the same rules as `traces/twitter/`: every record carries a key as long as the original key, and
every size below counts key + value. The converted files are on cxl's hard disk, `/scratch/heyrichg/traces/meta/`. The
original downloads were deleted after conversion and verification (2026-09-24); `raw/` keeps each one's
length and sha256, and `fetch_meta.sh` fetches them again. No trace data is in this repository.

| File | GET records | Size | Source rows | Distinct objects | Span |
|---|--:|--:|--:|--:|--:|
| kvcache_202206.bin | 1,598,146,187 | 124.2 GB | 1,014,592,019 | 47,601,288 | no timestamps |
| kvcache_202401.bin | 1,152,961,861 | 95.7 GB | 782,444,032 | 52,976,041 | 5.00 days |

## Source

Public bucket, no credentials: `https://cachelib-workload-sharing.s3.amazonaws.com/pub/kvcache/<dataset>/kvcache_traces_{1..5}.csv`, documented at
<https://cachelib.org/docs/Cache_Library_User_Guides/Cachebench_FB_HW_eval/>. Downloaded 2026-09-24 by
`fetch_meta.sh`, which checks each file's decompressed length against the bucket's Content-Length.

- **202206**: 5 consecutive days of one Meta key-value cache cluster (500 hosts, ~42 GB DRAM and 930 GB SSD
  each), merged across hosts, effective sampling ~1/100. Columns `key,op,size,op_count,key_size`.
- **202401**: 5 consecutive days of a cluster of 8,000 such hosts, effective sampling ~1/125. Columns
  `op_time,key,key_size,op,op_count,size,cache_hits,ttl,usecase,sub_usecase`.

| dataset | file | bytes | zstd | sha256 of the CSV |
|---|---|--:|--:|---|
| 202206 | kvcache_traces_1.csv | 4,892,102,575 | 1,369,829,158 | `cb05aa7f6332a773ead3fea3a9c560df4b65c1439ab9e8765c572c18076a2ff2` |
| 202206 | kvcache_traces_2.csv | 4,814,294,537 | 1,344,779,424 | `9071fd2ba87bc800fbe773097767e5db76d6342808dc9c59de19eca51158c1e5` |
| 202206 | kvcache_traces_3.csv | 4,678,364,393 | 1,301,173,217 | `037f60018d3401765b98986f57ecd0840635ca8456ba5bc1715c3867855296ba` |
| 202206 | kvcache_traces_4.csv | 4,734,675,702 | 1,316,226,015 | `719c58b6f56dbbdf3b643a99e2b0536526cc9cea52c4d4953821c1b67e04f874` |
| 202206 | kvcache_traces_5.csv | 4,810,857,756 | 1,344,666,898 | `affad8920e3aace494094f7cacd752167e7c2ecec1f7e14964f6e1d8850181fc` |
| 202401 | kvcache_traces_1.csv | 10,359,158,216 | 2,064,718,676 | `d776d097727bc0be942e5dabf30c817505db52a9d6cf01f3be3ad7ec9e09e7d3` |
| 202401 | kvcache_traces_2.csv | 10,463,713,471 | 2,084,343,257 | `442e8ea449670f50cae5cab4be77f431bdf2a433e4117b63ffd3367111340a83` |
| 202401 | kvcache_traces_3.csv | 10,478,859,245 | 2,087,181,514 | `7055ab99b492371b5fa35dd78e7acf96a8b37ddcc170c4dbb03919a4f6967195` |
| 202401 | kvcache_traces_4.csv | 10,577,065,996 | 2,106,053,330 | `c7b8571c809fb6a9fc81cc89f37ba61fee6cb9c341c0ed0d3bab2ec3a43f4739` |
| 202401 | kvcache_traces_5.csv | 10,534,232,737 | 2,097,530,572 | `c03efd1571bd33657d727f4f6c262369a9ff3259b54de53f49b76844e13ae281` |

## Format

The v2 format of `traces/twitter/README.md` (see Format there), read by paper-benchmark-cxl's `src/access.rs`
and `src/trace_source.rs`: a 64-byte header, then `u64 ts | u8 cmd | u8 key_len | u32 value_size | u32 ttl |
key bytes` per record. Written by `twitter2paper meta` (in `traces/twitter/tools-twitter2paper/`), which
shares the Twitter conversion's writer, `verify` and `v1view`.

## Conversion rules

The Twitter rules, applied to Meta's columns:

- **GETs only.** `GET` and `GET_LEASE` are replayed as GET, as CacheLib's replayer folds them. `SET`,
  `SET_LEASE` and `DELETE` are not replayed, but every op's size and ttl count toward its key's maxima.
- **Zero-size gets are kept.** Every get carries its key's **maximum** value size over the whole trace, and
  its key's maximum ttl. A get is dropped only if its key never has a nonzero size anywhere.
- **`op_count` is a repeat count**, so a row becomes `op_count` records: CacheLib replays a row that many
  times, and a row "represents a second worth of requests per key per operation" (CacheLib issue #306). A
  row with `op_count` 0 is dropped, as CacheLib drops it.
- **Keys.** `key` is a short anonymized ID and `key_size` the original key's length, so the key written is
  the ID **left-padded** with `0` to `key_size`: the cache is charged the real key size. A `key_size` shorter
  than the ID keeps the whole ID, as CacheLib does; one above 255 is capped at 255 (CacheLib caps at 256).
- **Timestamps.** 202401's `op_time` is in seconds from an arbitrary origin; each record's timestamp is
  `(op_time - the smallest op_time) x 1000` ms, so the trace starts at 0 like the Twitter ones. 202206 has no
  timestamps, so every record's is 0: it replays in file order, and `--native-time` does not apply.

| | 202206 | 202401 |
|---|--:|--:|
| source rows | 1,014,592,019 | 782,444,032 |
| GET rows / accesses | 833,881,687 / 1,650,420,470 | 417,748,995 / 865,894,319 |
| GET_LEASE rows / accesses | 0 / 0 | 188,121,695 / 327,509,619 |
| zero-size get accesses kept | 158,988,958 | 157,381,755 |
| get accesses dropped (key never sized) | 52,274,283 | 40,442,077 |
| rows with op_count 0 (dropped) | 0 | 0 |
| rows with op_count > 65535 | 0 | 0 |
| GET records written | 1,598,146,187 | 1,152,961,861 |
| timestamp origin (op_time) | 0 | 604038471 |
| rows out of time order (clamped) | 0 | 295,933 |

## Keys

A (ID, key_size) pair is one object. Padding on the left cannot give two pairs one key when the IDs never
start with `0` (202206: decimal numbers) or all have one width (202401: 16 hex digits); CacheLib's
right-padding makes an ID and the same ID followed by zeros one key. Both are counted over every row, not
assumed.

| | 202206 | 202401 |
|---|--:|--:|
| key per record: mean / min / max | 59.7 / 10 / 250 B | 65.0 / 16 / 244 B |
| ID width, characters | 10 (every ID) | 16 (every ID) |
| rows whose ID starts with 0 | 0 | 48,818,284 |
| distinct (ID, key_size) pairs | 55,988,111 | 63,448,027 |
| IDs seen with more than one key_size | 1 | 0 |
| pairs merged, left padding (written) | 0 | 0 |
| pairs merged, CacheLib's right padding | 0 | 0 |
| rows with key_size above 255 (capped) | 0 | 0 |
| rows with key_size below the ID's length | 7 | 220,852 |
| key bytes of the distinct objects | 2.98 GiB | 3.91 GiB |
| share of the working set | 7.1% | 10.0% |

## Read-through characteristics

Measured as for `traces/twitter/` (see Definitions there): `wss/binwss`, `wss/wss_ttl` and `wss/wss_curve`
fed `twitter2paper v1view --with-keys` (outputs in `wss/kv/`), and `binwss` fed `v1view` for values only.

| trace | GET records | distinct objects | GET:SET, infinite cache | GET:SET, TTLs honoured | mean object | mean per request | p25 | p50 | p75 | p99 | WSS (read-through) | WSS, values only | peak live, TTLs honoured | max TTL |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| kvcache_202206 | 1,598,146,187 | 47,601,288 | 1 : 0.0298 (33.6) | - (no TTLs) | 943 B | 735 B | 164 B | 205 B | 257 B | 7,642 B | 41.81 GiB | 38.84 GiB | - | 0 s |
| kvcache_202401 | 1,152,961,861 | 52,976,041 | 1 : 0.0459 (21.8) | 1 : 0.122 (8.21) | 791 B | 1,362 B | 81 B | 111 B | 148 B | 7,027 B | 39.03 GiB | 35.12 GiB | 3.36 GiB | 604,799 s |

WSS at trace prefixes (for `--trace-limit`) is in `wss/kv/wss_curve_kvcache_<ds>.csv`; at 100M records it is kvcache_202206 5.49 GiB and kvcache_202401 6.44 GiB.

Object sizes in bytes, key + value (**access** weights every request, **object** each distinct object once):

| trace | | p1 | p25 | p50 | p75 | p90 | p95 | p99 | p99.9 |
|---|---|--:|--:|--:|--:|--:|--:|--:|--:|
| kvcache_202206 | access | 86 | 151 | 196 | 269 | 654 | 1,697 | 8,647 | 60,837 |
|  | object | 108 | 164 | 205 | 257 | 506 | 849 | 7,642 | 174,239 |
| kvcache_202401 | access | 33 | 78 | 118 | 333 | 1,864 | 4,617 | 23,872 | 134,657 |
|  | object | 43 | 81 | 111 | 148 | 510 | 2,046 | 7,027 | 128,177 |

## Against `results/meta_trace_working_sets.md`

That study measured the raw traces under the first-size rule, values only: zero-size gets dropped, each
object sized by its first non-zero get. These files keep zero-size gets at the key's maximum size and
count keys, so they hold more objects and larger ones.

| trace | accesses: study / v2 | distinct objects: study / v2 | WSS: study (values, first size) / v2 values / v2 key + value |
|---|--:|--:|--:|
| kvcache_202206 | 1,439,157,229 / 1,598,146,187 | 17,990,451 / 47,601,288 | 24.90 GiB / 38.84 GiB / 41.81 GiB |
| kvcache_202401 | 995,580,106 / 1,152,961,861 | 14,757,964 / 52,976,041 | 18.92 GiB / 35.12 GiB / 39.03 GiB |

## Verification

- `twitter2paper verify`: the header's record count, byte totals and timestamps against the file, command
  bytes, timestamp order, empty keys.
- `meta_sampleverify.py`: an independent reimplementation of the rules (Python, crc32 sampling, no code shared
  with the converter). It follows every key whose written bytes have `crc32 & 0xFF == 0x5A` (1 in 256) through
  the raw CSVs and the `.bin`, and compares per key the record count, the size and ttl on every record, and
  every record's timestamp in order. A timestamp must equal its row's, or be later and equal the previous
  record's, which is exactly how the converter clamps a row out of time order. Tested to fail on a file
  converted from a truncated input, and to accept a clamped row in a synthetic trace. (202206 was checked by
  its first revision, which compared an order-sensitive fold of the timestamps instead; they are all 0.)

| trace | verify | sampled keys | sampled records: expected / found | clamped records | mismatches | result |
|---|---|--:|--:|--:|---|---|
| kvcache_202206 | OK | 219,375 (203,636 with a size) | 7,398,648 / 7,398,648 | - (no timestamps) | count 0, timestamps 0, size 0, ttl 0, command 0, stray 0 | PASS |
| kvcache_202401 | OK | 247,614 (215,674 with a size) | 4,754,962 / 4,754,962 | 3,650 | count 0, timestamps 0, size 0, ttl 0, command 0, stray 0, extra 0 | PASS |

## Reproducing

On cxl, from `/scratch/heyrichg/traces/meta` with this directory's scripts copied there, and `twitter2paper` built from
`traces/twitter/tools-twitter2paper`:

```
./fetch_meta.sh                 # download and check the ten CSVs into raw/
./run_meta.sh                   # convert, verify and measure both datasets
python3 meta_sampleverify.py kvcache_202206 kvcache_202206.bin raw/202206/kvcache_traces_{1..5}.csv.zst
python3 meta_sampleverify.py kvcache_202401 kvcache_202401.bin raw/202401/kvcache_traces_{1..5}.csv.zst
python3 traces/meta/make_readme.py /scratch/heyrichg/traces/meta > traces/meta/README.md   # from the repository root
```

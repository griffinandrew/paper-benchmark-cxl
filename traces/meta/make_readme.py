#!/usr/bin/env python3
"""Writes traces/meta/README.md from the conversion's own outputs.

Run on the machine that holds the converted traces, from the repository root:
    python3 traces/meta/make_readme.py /scratch/heyrichg/traces/meta > traces/meta/README.md

Reads <dir>/logs/kvcache_<ds>.{summary,verify,sampleverify}.txt, <dir>/wss/kv/ (key + value)
and <dir>/wss/ (values only), <dir>/raw/<ds>/*.ok|*.sha256, and, from this repository,
results/meta_trace_working_sets.md for the earlier values-only study.
"""
import csv
import glob
import os
import re
import sys

D = sys.argv[1] if len(sys.argv) > 1 else "/scratch/heyrichg/traces/meta"
DATASETS = ["202206", "202401"]
GIB = 1 << 30
BASE = "https://cachelib-workload-sharing.s3.amazonaws.com/pub/kvcache"


def fields(path):
    out = {}
    for line in open(path):
        m = re.match(r"^([\w>=/ ()+-]+?):\s+(.*)$", line.rstrip("\n"))
        if m:
            out[m.group(1).strip()] = m.group(2).strip()
    return out


def first_int(text):
    return int(re.match(r"-?\d+", text).group(0))


def binwss(path):
    text = open(path).read()
    assert text.rstrip().endswith("EXIT=0"), path
    rec, dist, macc, wss = map(int, re.search(
        r"records=(\d+)\s+distinct=(\d+)\s+mean/access=(\d+) B\s+WSS_BYTES=(\d+)", text).groups())
    pct = {}
    for which in ("ACCESS", "OBJECT"):
        pct[which] = dict((p, int(v)) for p, v in re.findall(r"(p[\d.]+)=(\d+)", re.search(r"per-%s.*" % which, text).group(0)))
    return {"records": rec, "distinct": dist, "mean_access": macc, "wss": wss, "pct": pct}


def last_row(path):
    rows = list(csv.DictReader(open(path)))
    return rows[-1]


def curve_at(path, records):
    for r in csv.DictReader(open(path)):
        if int(r["records"]) == records:
            return int(r["wss_bytes"])
    return None


def gib(b):
    return "%.2f GiB" % (b / GIB) if b >= GIB else "%.1f MiB" % (b / (1 << 20))


def num(n):
    return format(n, ",")


def ratio(distinct, records):
    m = distinct / records
    return "1 : %s (%s)" % (("%.3g" % m), ("%.3g" % (1 / m)) if m else "-")


def earlier():
    """kvcache rows of results/meta_trace_working_sets.md: first size, values only."""
    out = {}
    path = "results/meta_trace_working_sets.md"
    for line in open(path):
        m = re.match(r"\| `kvcache_(\d{6})` \| ([\d,]+) \| ([\d,]+) \| \*\*([\d.]+) GiB\*\* \|", line)
        if m and m.group(1) in DATASETS:
            out[m.group(1)] = {"accesses": int(m.group(2).replace(",", "")), "distinct": int(m.group(3).replace(",", "")),
                               "wss": float(m.group(4)) * GIB}
    return out


# Compressed sizes as downloaded: fetch_meta.sh logs them, so they survive deleting raw/*.zst.
ZST = {}
for line in open(os.path.join(D, "raw/download.log")):
    m = re.match(r"ok\s+(\d{6})/(kvcache_traces_\d\.csv)\s+\d+ B\s+\((\d+) B compressed\)", line)
    if m:
        ZST[(m.group(1), m.group(2))] = int(m.group(3))

d = {}
for ds in DATASETS:
    s = fields(os.path.join(D, "logs/kvcache_%s.summary.txt" % ds))
    v = fields(os.path.join(D, "logs/kvcache_%s.verify.txt" % ds))
    kv = binwss(os.path.join(D, "wss/kv/binwss_kvcache_%s.txt" % ds))
    vo = binwss(os.path.join(D, "wss/binwss_kvcache_%s.txt" % ds))
    ttl = last_row(os.path.join(D, "wss/kv/wss_ttl_kvcache_%s.csv" % ds))
    assert int(ttl["records"]) == kv["records"] == first_int(s["records_written"]), ds
    assert int(ttl["distinct"]) == kv["distinct"] == vo["distinct"], ds
    sv_path = os.path.join(D, "logs/kvcache_%s.sampleverify.txt" % ds)
    sv = fields(sv_path) if os.path.exists(sv_path) else {}
    sv_result = re.search(r"^RESULT \S+ (\w+)", open(sv_path).read(), re.M).group(1) if sv else "not run"
    files = []
    for i in range(1, 6):
        z = os.path.join(D, "raw/%s/kvcache_traces_%d.csv.zst" % (ds, i))
        name = "kvcache_traces_%d.csv" % i
        files.append({"name": name, "bytes": int(open(z + ".ok").read()),
                      "zst": ZST[(ds, name)], "sha256": open(z + ".sha256").read().strip()})
    keylen = re.search(r"min=(\d+) max=(\d+) mean=([\d.]+)", v["key_len"]).groups()
    d[ds] = {"s": s, "v": v, "kv": kv, "vo": vo, "ttl": ttl, "sv": sv, "sv_result": sv_result, "files": files,
             "keylen": (int(keylen[0]), int(keylen[1]), float(keylen[2])),
             "bin": os.path.getsize(os.path.join(D, "kvcache_%s.bin" % ds)),
             "curve_100m": curve_at(os.path.join(D, "wss/kv/wss_curve_kvcache_%s.csv" % ds), 100000000)}
old = earlier()

P = print
P("# Meta CacheLib kvcache traces for paper-benchmark\n")
P("Meta's two public CacheLib key-value cache traces, converted on mlsys-03 (cxl) into the paper-benchmark v2")
P("format by the same rules as `traces/twitter/`: every record carries a key as long as the original key, and")
P("every size below counts key + value. The converted files are on cxl's hard disk, `%s/`. The" % D)
P("original downloads were deleted after conversion and verification (2026-09-24); `raw/` keeps each one's")
P("length and sha256, and `fetch_meta.sh` fetches them again. No trace data is in this repository.\n")
P("| File | GET records | Size | Source rows | Distinct objects | Span |")
P("|---|--:|--:|--:|--:|--:|")
for ds in DATASETS:
    x = d[ds]
    span = x["s"]["trace_span"]
    days = float(re.search(r"\(([\d.]+) days", span).group(1))
    P("| kvcache_%s.bin | %s | %.1f GB | %s | %s | %s |" % (
        ds, num(x["kv"]["records"]), x["bin"] / 1e9, num(first_int(x["s"]["input_rows"])), num(x["kv"]["distinct"]),
        "%.2f days" % days if days else "no timestamps"))

P("\n## Source\n")
P("Public bucket, no credentials: `%s/<dataset>/kvcache_traces_{1..5}.csv`, documented at" % BASE)
P("<https://cachelib.org/docs/Cache_Library_User_Guides/Cachebench_FB_HW_eval/>. Downloaded 2026-09-24 by")
P("`fetch_meta.sh`, which checks each file's decompressed length against the bucket's Content-Length.\n")
P("- **202206**: 5 consecutive days of one Meta key-value cache cluster (500 hosts, ~42 GB DRAM and 930 GB SSD")
P("  each), merged across hosts, effective sampling ~1/100. Columns `key,op,size,op_count,key_size`.")
P("- **202401**: 5 consecutive days of a cluster of 8,000 such hosts, effective sampling ~1/125. Columns")
P("  `op_time,key,key_size,op,op_count,size,cache_hits,ttl,usecase,sub_usecase`.\n")
P("| dataset | file | bytes | zstd | sha256 of the CSV |")
P("|---|---|--:|--:|---|")
for ds in DATASETS:
    for f in d[ds]["files"]:
        P("| %s | %s | %s | %s | `%s` |" % (ds, f["name"], num(f["bytes"]), num(f["zst"]), f["sha256"]))

P("\n## Format\n")
P("The v2 format of `traces/twitter/README.md` (see Format there), read by paper-benchmark-cxl's `src/access.rs`")
P("and `src/trace_source.rs`: a 64-byte header, then `u64 ts | u8 cmd | u8 key_len | u32 value_size | u32 ttl |")
P("key bytes` per record. Written by `twitter2paper meta` (in `traces/twitter/tools-twitter2paper/`), which")
P("shares the Twitter conversion's writer, `verify` and `v1view`.\n")

P("## Conversion rules\n")
P("The Twitter rules, applied to Meta's columns:\n")
P("- **GETs only.** `GET` and `GET_LEASE` are replayed as GET, as CacheLib's replayer folds them. `SET`,")
P("  `SET_LEASE` and `DELETE` are not replayed, but every op's size and ttl count toward its key's maxima.")
P("- **Zero-size gets are kept.** Every get carries its key's **maximum** value size over the whole trace, and")
P("  its key's maximum ttl. A get is dropped only if its key never has a nonzero size anywhere.")
P("- **`op_count` is a repeat count**, so a row becomes `op_count` records: CacheLib replays a row that many")
P("  times, and a row \"represents a second worth of requests per key per operation\" (CacheLib issue #306). A")
P("  row with `op_count` 0 is dropped, as CacheLib drops it.")
P("- **Keys.** `key` is a short anonymized ID and `key_size` the original key's length, so the key written is")
P("  the ID **left-padded** with `0` to `key_size`: the cache is charged the real key size. A `key_size` shorter")
P("  than the ID keeps the whole ID, as CacheLib does; one above 255 is capped at 255 (CacheLib caps at 256).")
P("- **Timestamps.** 202401's `op_time` is in seconds from an arbitrary origin; each record's timestamp is")
P("  `(op_time - the smallest op_time) x 1000` ms, so the trace starts at 0 like the Twitter ones. 202206 has no")
P("  timestamps, so every record's is 0: it replays in file order, and `--native-time` does not apply.\n")
P("| | 202206 | 202401 |")
P("|---|--:|--:|")


def row(label, f):
    P("| %s | %s | %s |" % (label, f(d["202206"]), f(d["202401"])))


def ops(x, name):
    m = re.search(r"\b%s=(\d+)/(\d+)" % name, x["s"]["ops (rows/accesses)"])
    return (int(m.group(1)), int(m.group(2))) if m else (0, 0)


row("source rows", lambda x: num(first_int(x["s"]["input_rows"])))
row("GET rows / accesses", lambda x: "%s / %s" % (num(ops(x, "GET")[0]), num(ops(x, "GET")[1])))
row("GET_LEASE rows / accesses", lambda x: "%s / %s" % (num(ops(x, "GET_LEASE")[0]), num(ops(x, "GET_LEASE")[1])))
row("zero-size get accesses kept", lambda x: num(first_int(x["s"]["zero_size_gets_kept"])))
row("get accesses dropped (key never sized)", lambda x: num(first_int(x["s"]["dropped_zero_gets"])))
row("rows with op_count 0 (dropped)", lambda x: num(first_int(x["s"]["rows_op_count_0"])))
row("rows with op_count > 65535", lambda x: num(first_int(x["s"]["rows_op_count>65535"])))
row("GET records written", lambda x: num(first_int(x["s"]["records_written"])))
row("timestamp origin (op_time)", lambda x: x["s"]["ts_origin"].split()[0])
row("rows out of time order (clamped)", lambda x: num(first_int(x["s"]["ts_order_violations"])))

P("\n## Keys\n")
P("A (ID, key_size) pair is one object. Padding on the left cannot give two pairs one key when the IDs never")
P("start with `0` (202206: decimal numbers) or all have one width (202401: 16 hex digits); CacheLib's")
P("right-padding makes an ID and the same ID followed by zeros one key. Both are counted over every row, not")
P("assumed.\n")
P("| | 202206 | 202401 |")
P("|---|--:|--:|")
row("key per record: mean / min / max", lambda x: "%.1f / %d / %d B" % (x["keylen"][2], x["keylen"][0], x["keylen"][1]))
def id_width(x):
    lo, hi = re.search(r"min=(\d+) max=(\d+)", x["s"]["id_len"]).groups()
    return "%s (every ID)" % lo if lo == hi else "%s-%s" % (lo, hi)


row("ID width, characters", id_width)
row("rows whose ID starts with 0", lambda x: num(first_int(x["s"]["ids_leading_zero"])))
row("distinct (ID, key_size) pairs", lambda x: num(first_int(x["s"]["distinct_id_keysize"])))
row("IDs seen with more than one key_size", lambda x: num(first_int(re.search(r"\((\d+) IDs", x["s"]["distinct_id_keysize"]).group(1))))
row("pairs merged, left padding (written)", lambda x: num(first_int(x["s"]["merged_left_pad"])))
row("pairs merged, CacheLib's right padding", lambda x: num(first_int(x["s"]["merged_right_pad"])))
row("rows with key_size above 255 (capped)", lambda x: num(first_int(x["s"]["key_size_capped"])))
row("rows with key_size below the ID's length", lambda x: num(first_int(x["s"]["key_size_below_id"])))
row("key bytes of the distinct objects", lambda x: gib(x["kv"]["wss"] - x["vo"]["wss"]))
row("share of the working set", lambda x: "%.1f%%" % (100 * (x["kv"]["wss"] - x["vo"]["wss"]) / x["kv"]["wss"]))

P("\n## Read-through characteristics\n")
P("Measured as for `traces/twitter/` (see Definitions there): `wss/binwss`, `wss/wss_ttl` and `wss/wss_curve`")
P("fed `twitter2paper v1view --with-keys` (outputs in `wss/kv/`), and `binwss` fed `v1view` for values only.\n")
P("| trace | GET records | distinct objects | GET:SET, infinite cache | GET:SET, TTLs honoured | mean object "
  "| mean per request | p25 | p50 | p75 | p99 | WSS (read-through) | WSS, values only | peak live, TTLs honoured | max TTL |")
P("|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|")
for ds in DATASETS:
    x = d[ds]
    kv, t = x["kv"], x["ttl"]
    ttl_col = ratio(int(t["fills"]), kv["records"]) if ds == "202401" else "- (no TTLs)"
    peak = gib(int(t["peak_live_bytes"])) if ds == "202401" else "-"
    P("| kvcache_%s | %s | %s | %s | %s | %s B | %s B | %s B | %s B | %s B | %s B | %s | %s | %s | %s s |" % (
        ds, num(kv["records"]), num(kv["distinct"]), ratio(kv["distinct"], kv["records"]), ttl_col,
        num(round(kv["wss"] / kv["distinct"])), num(kv["mean_access"]),
        num(kv["pct"]["OBJECT"]["p25"]), num(kv["pct"]["OBJECT"]["p50"]), num(kv["pct"]["OBJECT"]["p75"]),
        num(kv["pct"]["OBJECT"]["p99"]), gib(kv["wss"]), gib(x["vo"]["wss"]), peak, num(first_int(x["s"]["max_ttl_seen"]))))
prefix = ["kvcache_%s %s" % (ds, gib(d[ds]["curve_100m"])) for ds in DATASETS if d[ds]["curve_100m"]]
if prefix:
    P("\nWSS at trace prefixes (for `--trace-limit`) is in `wss/kv/wss_curve_kvcache_<ds>.csv`; at 100M records it is "
      + " and ".join(prefix) + ".")
P("\nObject sizes in bytes, key + value (**access** weights every request, **object** each distinct object once):\n")
PCTS = ["p1", "p25", "p50", "p75", "p90", "p95", "p99", "p99.9"]
P("| trace | | " + " | ".join(PCTS) + " |")
P("|---|---|" + "--:|" * len(PCTS))
for ds in DATASETS:
    for i, which in enumerate(("ACCESS", "OBJECT")):
        P("| %s | %s | %s |" % ("kvcache_%s" % ds if i == 0 else "", which.lower(),
                                " | ".join(num(d[ds]["kv"]["pct"][which][p]) for p in PCTS)))

if old:
    P("\n## Against `results/meta_trace_working_sets.md`\n")
    P("That study measured the raw traces under the first-size rule, values only: zero-size gets dropped, each")
    P("object sized by its first non-zero get. These files keep zero-size gets at the key's maximum size and")
    P("count keys, so they hold more objects and larger ones.\n")
    P("| trace | accesses: study / v2 | distinct objects: study / v2 | WSS: study (values, first size) / v2 values / v2 key + value |")
    P("|---|--:|--:|--:|")
    for ds in DATASETS:
        if ds in old:
            o, x = old[ds], d[ds]
            P("| kvcache_%s | %s / %s | %s / %s | %s / %s / %s |" % (
                ds, num(o["accesses"]), num(x["kv"]["records"]), num(o["distinct"]), num(x["kv"]["distinct"]),
                gib(o["wss"]), gib(x["vo"]["wss"]), gib(x["kv"]["wss"])))

P("\n## Verification\n")
P("- `twitter2paper verify`: the header's record count, byte totals and timestamps against the file, command")
P("  bytes, timestamp order, empty keys.")
P("- `meta_sampleverify.py`: an independent reimplementation of the rules (Python, crc32 sampling, no code shared")
P("  with the converter). It follows every key whose written bytes have `crc32 & 0xFF == 0x5A` (1 in 256) through")
P("  the raw CSVs and the `.bin`, and compares per key the record count, the size and ttl on every record, and")
P("  every record's timestamp in order. A timestamp must equal its row's, or be later and equal the previous")
P("  record's, which is exactly how the converter clamps a row out of time order. Tested to fail on a file")
P("  converted from a truncated input, and to accept a clamped row in a synthetic trace. (202206 was checked by")
P("  its first revision, which compared an order-sensitive fold of the timestamps instead; they are all 0.)\n")
P("| trace | verify | sampled keys | sampled records: expected / found | clamped records | mismatches | result |")
P("|---|---|--:|--:|--:|---|---|")
for ds in DATASETS:
    x = d[ds]
    sv = x["sv"]
    commas = lambda t: re.sub(r"\d{4,}", lambda m: num(int(m.group(0))), t)
    clamped = sv.get("clamped_records", "0").split()[0] if ds != "202206" else "- (no timestamps)"
    P("| kvcache_%s | %s | %s | %s | %s | %s | %s |" % (
        ds, open(os.path.join(D, "logs/kvcache_%s.verify.txt" % ds)).read().strip().splitlines()[-1],
        commas(sv.get("sampled_keys", "-")),
        commas(sv.get("sampled_records", "-").replace(" expected, ", " / ").replace(" found", "")),
        commas(clamped), sv.get("mismatches", "-"), x["sv_result"]))

P("\n## Reproducing\n")
P("On cxl, from `%s` with this directory's scripts copied there, and `twitter2paper` built from" % D)
P("`traces/twitter/tools-twitter2paper`:\n")
P("```")
P("./fetch_meta.sh                 # download and check the ten CSVs into raw/")
P("./run_meta.sh                   # convert, verify and measure both datasets")
P("python3 meta_sampleverify.py kvcache_202206 kvcache_202206.bin raw/202206/kvcache_traces_{1..5}.csv.zst")
P("python3 meta_sampleverify.py kvcache_202401 kvcache_202401.bin raw/202401/kvcache_traces_{1..5}.csv.zst")
P("python3 traces/meta/make_readme.py %s > traces/meta/README.md   # from the repository root" % D)
P("```")

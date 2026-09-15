#!/usr/bin/env python3
"""Regenerate ~/traces/twitter/README.md from the analysis outputs.

Source of truth for each column:
  records, distinct, WSS, means, percentiles  wss/binwss_cluster<N>.txt
  TTL fills, exact peak live bytes            logs/wss_ttl_rerun/wss_ttl_cluster<N>.csv (fixed 2^23-s wheel)
  ops, dropped GETs, span, max TTL            logs/cluster<N>.summary.txt
  verification                                logs/readme_verification_draft.md
The intro, Format, Conversion rules, Running and Regenerating sections are taken from
README.md.bak-2026-09-15 so re-running this script never applies an edit twice.
"""
import os, re
os.chdir(os.path.expanduser("~/traces/twitter"))
G, M = 1 << 30, 1 << 20
order = [19, 37, 26, 50, 53, 3, 7, 8, 35, 45, 49, 23]
got = {19: "2026-09-14", 37: "2026-09-14"}

def sig(x):
    if x == 0: return "0"
    s = "%#.3g" % x
    return s if "e" not in s else ("%.6f" % x).rstrip("0")
def per(x):
    v = 1 / x
    return format(round(v), ",") if v >= 100 else sig(v)
def byt(x): return "%s B" % format(int(round(x)), ",")
def mem(b): return ("%.1f MiB" % (b / M)) if b < G else ("%s GiB" % format(round(b / G, 2), ",.2f"))

R = []
for c in order:
    s = open("logs/cluster%d.summary.txt" % c).read()
    line = lambda k: (re.search(r"^%s:\s+(.*)$" % re.escape(k), s, re.M) or [None, ""])[1]
    b = open("wss/binwss_cluster%d.txt" % c).read()
    rec, dist, mean_acc, wss = map(int, re.search(r"records=(\d+)\s+distinct=(\d+)\s+mean/access=(\d+) B\s+WSS_BYTES=(\d+)", b).groups())
    po = dict(re.findall(r"(p[\d.]+)=(\d+)", re.search(r"per-OBJECT.*", b).group(0)))
    t = open("logs/wss_ttl_rerun/wss_ttl_cluster%d.csv" % c).read().strip().splitlines()
    last = dict(zip(t[0].split(","), t[-1].split(",")))
    assert int(last["distinct"]) == dist and int(last["records"]) == rec, c
    assert int(last["peak_live_bytes"]) <= wss, ("peak above WSS", c)
    ops = dict(kv.split("=") for kv in line("ops").split())
    gets = int(ops.get("get", 0)) + int(ops.get("gets", 0))
    other = sum(int(v) for k, v in ops.items() if k not in ("get", "gets"))
    R.append(dict(c=c, rec=rec, dist=dist, wss=wss, mobj=wss / dist, macc=mean_acc,
                  p25=int(po["p25"]), p50=int(po["p50"]), p75=int(po["p75"]), p99=int(po["p99"]),
                  inf=dist / rec, ttl=int(last["fills"]) / rec, peak=int(last["peak_live_bytes"]),
                  maxttl=int(line("max_ttl_seen")), span=float(re.search(r"\(([\d.]+) days", line("trace_span")).group(1)),
                  lines=int(line("input_lines")), ukeys=int(line("unique_keys")), size=os.path.getsize("cluster%d.bin" % c),
                  dropped=int(line("dropped_zero_gets")), gets=gets, other=other))

src = open("README.md.bak-2026-09-15").read()
head = src.split("| File |")[0].replace("Downloaded 2026-09-14.", "Downloaded 2026-09-14 (clusters 19, 37) and 2026-09-15 (the rest).")
mid = src[src.index("Raw downloads are in"):src.index("## Working set sizes")]
mid = mid.replace("- Use `--client-type read-through`. These traces contain no sets, so lookaside mode never fills the cache.",
    "- Use `--client-type read-through` (in-process paper-benchmark) or `--read-through` (the socket client, `paper-bench-client`). These traces contain no sets, so lookaside mode never fills the cache.")
mid = mid.replace("Put `cluster<N>.sort.zst` in `raw/`, then run `./convert.sh <N>` (about 30 minutes, one core, up to ~40 GB RAM).",
    "Put `cluster<N>.sort.zst` in `raw/`, then run `./convert.sh <N>` (about 30 minutes per 3B source lines, one core, up to ~40 GB RAM).\n"
    "`./fetch_convert.sh <N>...` downloads from the CMU mirror, checks `zstd -t`, and converts in parallel. `./eval_candidates.sh <N>...` also runs the three `wss/` tools.")

files = ["| File | GET records | Size | Source lines | Unique raw keys | Span | Downloaded |", "|---|--:|--:|--:|--:|--:|---|"]
for r in R:
    files.append("| cluster%d.bin | %s | %.1f GB | %s | %s | %.2f days | %s |" % (
        r["c"], format(r["rec"], ","), r["size"] / 1e9, format(r["lines"], ","), format(r["ukeys"], ","), r["span"], got.get(r["c"], "2026-09-15")))

T = []
T.append("## Read-through characteristics\n")
T.append("Computed 2026-09-15 from the `.bin` files with `wss/binwss` and `wss/wss_ttl`, then recomputed independently from the records: exactly for 11 clusters, and for cluster19 from eight 1/256 key samples, all within ±0.3%. The recomputation found one wrong value in the first draft, cluster53's peak live, caused by a bug in `wss_ttl` that is now fixed (see the notes).\n")
T.append("### Definitions\n")
T.append("- **Read-through**: every record is sent as a GET. A GET that misses is followed by one SET of the record's size, so SETs = misses.")
T.append("- **GET:SET, infinite cache**: an infinite cache misses each distinct object exactly once, so GET:SET = `records : distinct objects`, shown as `1 : distinct/records` with GETs per SET in brackets. `distinct/records` is the miss-ratio floor. A finite cache misses more, so real replays have more SETs. Written the way `paper-benchmark-cxl/results/*.md` writes it, hits:SETs = `(1 - m) : m` with the same `m`.")
T.append("- **GET:SET, TTLs honoured**: the same, but an object is filled again when a GET arrives after it expired. An object filled at second `s` with TTL `T` is live for `[s, s+T)`: a GET at exactly `s+T` refills it, a hit never extends it, and TTL 0 never expires. Timestamps are whole seconds, so this boundary matters (cluster26 drops from `1 : 0.366` to `1 : 0.256` under `s > fill+T`). This column only describes a `--native-time` replay, and for such a replay it is the floor; the infinite-cache column is unreachable there.")
T.append("- **Object size**: one sample per distinct object. The size is the one stamped in the `.bin`, which is the key's **maximum** value size over the whole week across all operations (see Conversion rules). That is exactly what a read-through replay of these files stores. It is not the first non-zero size that `paper-benchmark-cxl/results/twitter_trace_working_sets.md` uses for the raw traces, which can be much smaller (cluster8: 1.1 GiB there vs 3.35 GiB here).")
T.append("- **Mean object** = WSS / distinct objects. **Mean per request** weights each object by how often it is read.")
T.append("- **p25 / p50 / p75 / p99**: per object, taken as the smallest size whose cumulative count reaches `ceil(q * n)` (the `binwss.c` rule). Under `floor(q * (n-1))` only cluster8's p99 changes (86,905 -> 86,889 B).")
T.append("- **WSS (read-through)**: sum of object size over distinct objects, i.e. the value bytes an infinite read-through cache holds with TTLs ignored. Per-object metadata is **not** included.")
T.append("- **Peak live, TTLs honoured**: the largest value-byte total live in an infinite TTL-honouring cache at any second. It is a peak, not a steady state, and never exceeds the WSS.\n")
T.append("### Table\n")
T.append("| trace | GET records | distinct objects | GET:SET, infinite cache | GET:SET, TTLs honoured | mean object | mean per request | p25 | p50 | p75 | p99 | WSS (read-through) | peak live, TTLs honoured | max TTL | span |")
T.append("|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|")
for r in R:
    T.append("| cluster%d | %s | %s | 1 : %s (%s) | 1 : %s (%s) | %s | %s | %s | %s | %s | %s | %s | %s | %s s | %.2f d |" % (
        r["c"], format(r["rec"], ","), format(r["dist"], ","), sig(r["inf"]), per(r["inf"]), sig(r["ttl"]), per(r["ttl"]),
        byt(r["mobj"]), byt(r["macc"]), byt(r["p25"]), byt(r["p50"]), byt(r["p75"]), byt(r["p99"]),
        mem(r["wss"]) + (" (%.1f TiB)" % (r["wss"] / (1 << 40)) if r["wss"] > 1024 * G else ""), mem(r["peak"]), format(r["maxttl"], ","), r["span"]))
T.append("")
c35 = next(r for r in R if r["c"] == 35)
T.append("### Reading the table\n")
T.append("- **Spans differ.** cluster53 covers only 2.14 days and cluster50 6.86 days; the rest cover 7.21-7.39 days. Distinct objects, WSS and GET:SET all grow with trace length, so rows are not directly comparable.")
T.append("- **Why the two GET:SET columns match on some rows.** cluster53: its 21-30 day TTLs cannot expire in 2.14 days. cluster45: 15-day TTLs over 7.27 days. cluster35: almost all of its keys have a 60 s TTL, but no key is read 60 s or more after its fill, so nothing ever refills; a `--native-time` replay holds at most %s, while the TTL-ignored WSS is %s. cluster3: 7-day TTLs over 7.30 days, so the two differ only in the third significant figure." % (mem(c35["peak"]), mem(c35["wss"])))
T.append("- **Peaks can be warm-up transients.** cluster8 peaks at 2.84 GiB at second 1,379, the last second before its 1,380 s TTLs start expiring; its time-averaged live set is 2.51 GiB.")
meta = [(r["c"], r["dist"] * 112 / G, r["wss"] / G) for r in R if r["c"] in (19, 45, 3, 23)]
T.append("- **Metadata can outweigh the values.** WSS counts value bytes only. At paper-cache's charged 112 B per object (DashMap design; real use is higher), metadata alone would be " +
         "; ".join("cluster%d %.1f GiB against a %.1f GiB WSS" % m for m in meta) + ". Size a cache as roughly WSS + distinct objects x per-object overhead.")
T.append("- **Removed operations.** Only get/gets are replayed. Per GET, the raw traces also had: " +
         "; ".join("cluster%d %.2f" % (r["c"], r["other"] / r["gets"]) for r in R) +
         ". Where this is near or above 1 (clusters 8, 23, 50), most of the original workload is gone.")
T.append("- **Dropped GETs.** A GET is dropped only if its key never has a size anywhere in the trace. That removed " +
         "; ".join("cluster%d %.1f%%" % (r["c"], 100 * r["dropped"] / r["gets"]) for r in R if r["dropped"] / r["gets"] >= 0.01) +
         " of GETs, and under 1% elsewhere.")
T.append("- **Tool fix.** `wss/wss_ttl.c` had a 2^21-second expiry wheel guarded on the record second rather than the expiry second, so 30-day TTLs wrote past the end of its arrays. That corrupted cluster53's first output (peak 14.07 GiB, above its own WSS). The wheel is now 2^23 s with a bound check, and the tool also prints exact byte counts. All twelve clusters were re-run with it (`logs/wss_ttl_rerun/`); only cluster53's figures changed. The corrupt copy is kept as `wss/wss_ttl_cluster53.csv.corrupt-2^21-wheel`.")
T.append("- WSS at trace prefixes (for `--trace-limit`) is in `wss/wss_curve_cluster<N>.csv`; for example cluster37 is 201 GiB and cluster19 1.0 GiB at 20M records.\n")

V = open("logs/readme_verification_draft.md").read().rstrip() + "\n"
V += "\nScripts: `pyverify.py`, `tools-sampleverify/`. Outputs: `logs/cluster<N>.pyverify.txt`, `logs/cluster<N>.sampleverify.txt`.\n"
open("README.md", "w").write(head + "\n".join(files) + "\n\n" + mid.rstrip() + "\n\n" + "\n".join(T) + "\n" + V)
print("README.md regenerated")

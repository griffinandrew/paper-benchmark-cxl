#!/usr/bin/env python3
"""Key + value tables for the 12 converted Twitter clusters (v2 traces), for
twitter_trace_working_sets.md and metadata_overhead_by_trace.md.

Run from the repository root, on the machine that holds the converted traces:

    python3 results/twitter_v2_key_value.py ~/traces/twitter

Reads, per cluster, the outputs traces/twitter/README.md was built from:
  <traces>/wss/kv/binwss_cluster<N>.txt   key + value (binwss fed `twitter2paper v1view --with-keys`)
  <traces>/wss/binwss_cluster<N>.txt      values only, same records
and, from this repository:
  results/twitter_trace_working_sets.md   the raw-trace rows (first size, values only)
  results/metadata_overhead_by_trace.md   the per-object metadata model and its per-cluster ratios
Prints the two sections, each under a `==== <file>` line.
"""
import os
import re
import sys

TRACES = os.path.expanduser(sys.argv[1] if len(sys.argv) > 1 else "~/traces/twitter")
CLUSTERS = ["3", "7", "8", "19", "23", "26", "35", "37", "45", "49", "50", "53"]
PCTS = ["p1", "p25", "p50", "p75", "p90", "p95", "p99", "p99.9"]
UNIT = {"B": 1, "KiB": 1024, "MiB": 1024**2, "GiB": 1024**3, "TiB": 1024**4}


def binwss(path):
    text = open(path).read()
    assert text.rstrip().endswith("EXIT=0"), path
    head = re.search(r"records=(\d+)\s+distinct=(\d+)\s+mean/access=(\d+) B\s+WSS_BYTES=(\d+)", text)
    out = dict(zip(("records", "distinct", "mean_access", "wss"), map(int, head.groups())))
    for which in ("ACCESS", "OBJECT"):
        line = re.search(r"per-%s.*" % which, text).group(0)
        out[which.lower()] = {p: int(v) for p, v in re.findall(r"(p[\d.]+)=(\d+)", line)}
    return out


def size_of(cell):
    m = re.match(r"\*{0,2}([\d,.]+)\s*(B|KiB|MiB|GiB|TiB)\*{0,2}$", cell.strip())
    return float(m.group(1).replace(",", "")) * UNIT[m.group(2)] if m else None


def human(b):
    for u in ("TiB", "GiB", "MiB", "KiB"):
        if b >= UNIT[u]:
            return "%.1f %s" % (b / UNIT[u], u)
    return "%.0f B" % b


def rows_of(path, first):
    """Table rows of a results document whose first cell starts with `first`."""
    for line in open(path):
        if line.startswith("| " + first):
            yield [c.strip() for c in line.strip().strip("|").split("|")]


# ---- inputs ----
kv = {c: binwss(os.path.join(TRACES, "wss/kv/binwss_cluster%s.txt" % c)) for c in CLUSTERS}
vo = {c: binwss(os.path.join(TRACES, "wss/binwss_cluster%s.txt" % c)) for c in CLUSTERS}
for c in CLUSTERS:
    assert (kv[c]["records"], kv[c]["distinct"]) == (vo[c]["records"], vo[c]["distinct"]), c

raw = {}  # the raw-trace table: first size, values only
for r in rows_of("results/twitter_trace_working_sets.md", "cluster"):
    if len(r) == 13 and r[0][7:] in CLUSTERS and size_of(r[1]) is not None:
        raw[r[0][7:]] = {"cell": r[1].replace("**", ""), "wss": size_of(r[1]),
                         "distinct": int(r[4].replace(",", "")), "records": int(r[5].replace(",", ""))}
assert sorted(raw) == sorted(CLUSTERS), sorted(raw)

model = {}  # per-object metadata by policy, as metadata_overhead_by_trace.md uses it
for r in rows_of("results/metadata_overhead_by_trace.md", ""):
    if len(r) == 5 and re.fullmatch(r"\*\*\d+ B\*\*", r[3]):
        model[r[0]] = int(r[3].strip("*B "))
FLOOR = 144
assert {"Lru", "LruCompact", "Lfu", "LfuCompact"} <= set(model), model

was = {}  # that document's LRU meta/WSS per cluster (values only, first size)
for r in rows_of("results/metadata_overhead_by_trace.md", "cluster"):
    if len(r) == 9 and r[0][7:] in CLUSTERS:
        was[r[0][7:]] = r[5].replace("*", "")
assert sorted(was) == sorted(CLUSTERS), sorted(was)

rows = []
for c in CLUSTERS:
    k, v = kv[c], vo[c]
    keys = k["wss"] - v["wss"]
    rows.append(dict(c="cluster" + c, kvw=k["wss"], vw=v["wss"], keys=keys, n=k["distinct"],
                     recs=k["records"], raw=raw[c], k=k, was=was[c]))
def totals(rs):
    t = {f: sum(r[f] for r in rs) for f in ("kvw", "vw", "keys", "n", "recs")}
    t["raw"] = sum(r["raw"]["wss"] for r in rs)
    t["raw_n"] = sum(r["raw"]["distinct"] for r in rs)
    return t


# cluster37's converted working set is 10.8 TiB of the twelve's 11.5 TiB, so every
# twelve-cluster total is mostly cluster37; each total is also given without it.
OUTLIER = "cluster37"
tot = totals(rows)
rest = totals([r for r in rows if r["c"] != OUTLIER])
tot_raw, tot_raw_n = tot["raw"], tot["raw_n"]

# ---- twitter_trace_working_sets.md ----
print("==== results/twitter_trace_working_sets.md")
print("| cluster | WSS, raw (first size, values) | v2, values | v2, **key + value** | keys | key share "
      "| distinct (v2) | replayed records (v2) | mean key | mean object | read-through get:set (inf) | compulsory miss |")
print("|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|")
for r in sorted(rows, key=lambda r: -r["kvw"]):
    m = r["n"] / r["recs"]
    print("| %s | %s | %s | **%s** | %s | %.1f%% | %s | %s | %.0f B | %s B | %.3f:%.3f | %.4f |" % (
        r["c"], r["raw"]["cell"], human(r["vw"]), human(r["kvw"]), human(r["keys"]), 100 * r["keys"] / r["kvw"],
        format(r["n"], ","), format(r["recs"], ","), r["keys"] / r["n"], format(round(r["kvw"] / r["n"]), ","),
        1 - m, m, m))
for label, t in (("**12 clusters**", tot), ("**without %s**" % OUTLIER, rest)):
    m = t["n"] / t["recs"]
    print("| %s | %s | %s | **%s** | %s | %.1f%% | %s | %s | %.0f B | %s B | %.3f:%.3f | %.4f |" % (
        label, human(t["raw"]), human(t["vw"]), human(t["kvw"]), human(t["keys"]), 100 * t["keys"] / t["kvw"],
        format(t["n"], ","), format(t["recs"], ","), t["keys"] / t["n"], format(round(t["kvw"] / t["n"]), ","),
        1 - m, m, m))

print()
print("| cluster | | " + " | ".join(PCTS) + " |")
print("|---|---|" + "---|" * len(PCTS))
for r in sorted(rows, key=lambda r: -r["kvw"]):
    print("| %s | access | %s |" % (r["c"], " | ".join(format(r["k"]["access"][p], ",") for p in PCTS)))
    print("|  | object | %s |" % " | ".join(format(r["k"]["object"][p], ",") for p in PCTS))

print()
print("facts: keys %s of %s (%.1f%%); raw first-size values over these 12: %s, distinct %s" % (
    human(tot["keys"]), human(tot["kvw"]), 100 * tot["keys"] / tot["kvw"], human(tot_raw), format(tot_raw_n, ",")))
for r in sorted(rows, key=lambda r: -r["vw"] / r["raw"]["wss"]):
    print("facts: %s  values v2/raw %.2fx  distinct v2/raw %.2fx (%s -> %s)  key share %.1f%%" % (
        r["c"], r["vw"] / r["raw"]["wss"], r["n"] / r["raw"]["distinct"], format(r["raw"]["distinct"], ","),
        format(r["n"], ","), 100 * r["keys"] / r["kvw"]))

# ---- metadata_overhead_by_trace.md ----
lru, cmp_ = model["Lru"], model["LruCompact"]
print()
print("==== results/metadata_overhead_by_trace.md")
print("| cluster | WSS, key + value | of which keys | distinct | mean object | LRU meta | meta/WSS "
      "| was (values, first size) | compact meta | meta/WSS | saved |")
print("|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|")
for r in sorted(rows, key=lambda r: -(lru * r["n"] / r["kvw"])):
    a, b = lru * r["n"], cmp_ * r["n"]
    print("| %s | %s | %s | %s | %s B | %s | **%.0f%%** | %s | %s | %.0f%% | %s |" % (
        r["c"], human(r["kvw"]), human(r["keys"]), format(r["n"], ","), format(round(r["kvw"] / r["n"]), ","),
        human(a), 100 * a / r["kvw"], r["was"], human(b), 100 * b / r["kvw"], human(a - b)))

print()
print("| | 12 clusters | without %s |" % OUTLIER)
print("|---|--:|--:|")


def line(label, f):
    print("| %s | %s | %s |" % (label, f(tot), f(rest)))


line("WSS, key + value", lambda t: human(t["kvw"]))
line("of which keys", lambda t: "%s (%.1f%%)" % (human(t["keys"]), 100 * t["keys"] / t["kvw"]))
line("Distinct objects", lambda t: format(t["n"], ","))
line("Mean object", lambda t: "%s B" % format(round(t["kvw"] / t["n"]), ","))
for label, p in (("LRU", "Lru"), ("LRU-compact", "LruCompact"), ("LFU", "Lfu"), ("LFU-compact", "LfuCompact")):
    line("Metadata, %s" % label, lambda t, p=p: "%s (%.0f%%)" % (human(model[p] * t["n"]), 100 * model[p] * t["n"] / t["kvw"]))
line("Floor (%d B/object)" % FLOOR, lambda t: "%s (%.0f%%)" % (human(FLOOR * t["n"]), 100 * FLOOR * t["n"] / t["kvw"]))
line("Saving, LRU -> compact", lambda t: human((lru - cmp_) * t["n"]))
line("Saving, LFU -> compact", lambda t: human((model["Lfu"] - model["LfuCompact"]) * t["n"]))
line("LRU meta/WSS, was (values, first size)", lambda t: "%.0f%% of %s" % (100 * lru * t["raw_n"] / t["raw"], human(t["raw"])))

ratios = [lru * r["n"] / r["kvw"] for r in rows]
old = [float(r["was"].rstrip("%")) / 100 for r in rows]
print()
for label, xs in (("v2 key + value", ratios), ("was, values first size", old)):
    print("regimes %s: >100%% %d, >50%% %d, <5%% %d" % (
        label, sum(x > 1 for x in xs), sum(x > 0.5 for x in xs), sum(x < 0.05 for x in xs)))
print("facts: raw first-size over these 12: WSS %s distinct %s -> LRU meta/WSS %.0f%%" % (
    human(tot_raw), format(tot_raw_n, ","), 100 * lru * tot_raw_n / tot_raw))

#!/usr/bin/env python3
"""Independent sampled check of a Meta kvcache conversion (`twitter2paper meta`).

Follows every key whose written bytes have crc32 & 0xFF == 0x5A (1 in 256) through the raw
CSVs and through the .bin, with the conversion rules reimplemented here from scratch:

  - a row whose op_count is 0 is not an access, and neither is a malformed row;
  - key = the ID left-padded with b'0' to max(key_size, len(ID)), at most 255 bytes;
  - a key's size and ttl are the maxima over all of its rows, whatever the op;
  - each GET / GET_LEASE row of a key whose size is nonzero becomes op_count records,
    every one carrying the key, its max size and its max ttl;
  - a timestamp is (op_time - the smallest op_time) * 1000, or 0 where there is no op_time.

Per sampled key it compares the record count, the size and ttl on every record, and every
record's timestamp, in order. A timestamp must equal its row's, or -- where the converter
clamped a row that came earlier in time than the one before it -- be later than its row's and
equal to the timestamp of the record just before it in the file. It shares no code with the
converter: crc32 rather than xxh3 picks the sample, and the CSVs and the .bin are parsed
independently.

usage: meta_sampleverify.py <label> <converted.bin> <day1.csv.zst> [<day2.csv.zst> ...]
"""
import os
import struct
import subprocess
import sys
import time
import zlib

PICK, MASK = 0x5A, 0xFF
U32 = (1 << 32) - 1
GETS = (b"GET", b"GET_LEASE")


def u32(field):
    """The converter's clamp: negative or junk is 0, overflow is u32::MAX."""
    if field[:1] == b"-" or not field.isdigit():
        return 0
    return min(int(field), U32)


def main():
    label, binp, csvs = sys.argv[1], sys.argv[2], sys.argv[3:]
    t0 = time.time()

    # ---- the raw CSVs ----
    want = {}  # key -> [max size, max ttl, [(op_count, op_time) per GET row, in order]]
    min_t, rows, bad = None, 0, 0
    header = None
    for path in csvs:
        z = subprocess.Popen(["zstd", "-dc", "-q", path], stdout=subprocess.PIPE, bufsize=1 << 24)
        head = z.stdout.readline().rstrip(b"\r\n").split(b",")
        if header is None:
            header = head
        elif head != header:
            sys.exit("%s: header differs from the first file's" % path)
        c = {name.decode(): i for i, name in enumerate(head)}
        ik, iop, isz, icnt, iks = c["key"], c["op"], c["size"], c["op_count"], c["key_size"]
        it, ittl, ncol = c.get("op_time"), c.get("ttl"), len(head)
        for line in z.stdout:
            x = line.rstrip(b"\r\n").split(b",")
            if (len(x) != ncol or not x[ik] or not x[iop] or not x[icnt].isdigit()
                    or (it is not None and not x[it].isdigit())):
                bad += 1
                continue
            cnt = int(x[icnt])
            if cnt == 0:
                continue
            rows += 1
            t = int(x[it]) if it is not None else 0
            if min_t is None or t < min_t:
                min_t = t
            idb = x[ik]
            if len(idb) > 255:
                sys.exit("an ID over 255 bytes: %r" % idb)
            n = min(max(u32(x[iks]), len(idb)), 255)
            key = b"0" * (n - len(idb)) + idb
            if zlib.crc32(key) & MASK != PICK:
                continue
            e = want.get(key)
            if e is None:
                e = want[key] = [0, 0, []]
            e[0] = max(e[0], u32(x[isz]))
            if ittl is not None:
                e[1] = max(e[1], u32(x[ittl]))
            if x[iop] in GETS:
                e[2].append((cnt, t))
        if z.wait() != 0:
            sys.exit("zstd failed on %s" % path)
        print("[csv] %s done, %d access rows so far, %d sampled keys, %.0fs" % (path, rows, len(want), time.time() - t0),
              file=sys.stderr, flush=True)
    min_t = min_t or 0

    expect = {}  # key -> (records, size, ttl, [[timestamp, records left], ...] in row order)
    for key, (size, ttl, gets) in want.items():
        if size == 0:
            expect[key] = (0, size, ttl, [])
            continue
        expect[key] = (sum(c for c, _ in gets), size, ttl, [[(t - min_t) * 1000, c] for c, t in gets])
    del want

    # ---- the converted .bin ----
    got = {}  # key -> [records, index of the current row]
    bad_size = bad_ttl = bad_cmd = stray = bad_ts = extra = clamped = 0
    prev_ts = 0
    examples = []
    rec = struct.Struct("<QBBII")
    records = 0
    with open(binp, "rb") as fh:
        head = fh.read(64)
        if head[:8] != b"PBTRACE2" or head[8] != 0xFF or head[9] != 2:
            sys.exit("%s is not a v2 trace" % binp)
        header_records = struct.unpack_from("<Q", head, 16)[0]
        tail = b""
        while True:
            chunk = fh.read(64 << 20)
            if not chunk:
                break
            # Drop what has been read from the page cache: the file is 100+ GB on a
            # shared machine, and caching it only evicts everyone else's pages.
            os.posix_fadvise(fh.fileno(), 0, fh.tell(), os.POSIX_FADV_DONTNEED)
            buf = tail + chunk
            off, end = 0, len(buf)
            while off + 18 <= end:
                ts, cmd, kl, vs, ttl = rec.unpack_from(buf, off)
                if off + 18 + kl > end:
                    break
                key = buf[off + 18:off + 18 + kl]
                off += 18 + kl
                records += 1
                before, prev_ts = prev_ts, ts
                if zlib.crc32(key) & MASK != PICK:
                    continue
                x = expect.get(key)
                if x is None:
                    stray += 1
                    if len(examples) < 5:
                        examples.append("record for a sampled key not in the CSVs: %r" % key)
                    continue
                if cmd != 0:
                    bad_cmd += 1
                if vs != x[1]:
                    bad_size += 1
                    if len(examples) < 5:
                        examples.append("key %r: size %d, expected %d" % (key, vs, x[1]))
                if ttl != x[2]:
                    bad_ttl += 1
                    if len(examples) < 5:
                        examples.append("key %r: ttl %d, expected %d" % (key, ttl, x[2]))
                g = got.get(key)
                if g is None:
                    g = got[key] = [0, 0]
                g[0] += 1
                runs = x[3]
                if g[1] >= len(runs):
                    extra += 1
                    continue
                run = runs[g[1]]
                if ts != run[0]:
                    if ts > run[0] and ts == before:
                        clamped += 1
                    else:
                        bad_ts += 1
                        if len(examples) < 5:
                            examples.append("key %r: timestamp %d, expected %d" % (key, ts, run[0]))
                run[1] -= 1
                if run[1] == 0:
                    g[1] += 1
            tail = buf[off:]
            if records % 200_000_000 < 1_000_000:
                print("[bin] %d records, %.0fs" % (records, time.time() - t0), file=sys.stderr, flush=True)
        if tail:
            sys.exit("%d trailing bytes after the last whole record" % len(tail))

    bad_count = 0
    exp_records = sum(x[0] for x in expect.values())
    got_records = sum(g[0] for g in got.values())
    for key, (n, size, ttl, runs) in expect.items():
        g = got.get(key, [0, 0])
        if g[0] != n:
            bad_count += 1
            if len(examples) < 10:
                examples.append("key %r: %d records, expected %d" % (key, g[0], n))

    ok = (records == header_records and not (bad_count or bad_ts or extra or bad_size or bad_ttl or bad_cmd or stray))
    print("label:              %s" % label)
    print("csv_access_rows:    %d (malformed rows skipped: %d)" % (rows, bad))
    print("ts_origin:          %d" % min_t)
    print("sampled_keys:       %d (%d with a size)" % (len(expect), sum(1 for x in expect.values() if x[1] > 0)))
    print("sampled_records:    %d expected, %d found" % (exp_records, got_records))
    print("bin_records:        %d (header says %d)" % (records, header_records))
    print("mismatches:         count %d, timestamps %d, size %d, ttl %d, command %d, stray %d, extra %d"
          % (bad_count, bad_ts, bad_size, bad_ttl, bad_cmd, stray, extra))
    print("clamped_records:    %d (timestamp raised to the previous record's, as the converter clamps rows out of time order)"
          % clamped)
    for line in examples:
        print("  " + line)
    print("elapsed_s:          %.0f" % (time.time() - t0))
    print("RESULT %s %s" % (label, "PASS" if ok else "FAIL"))


if __name__ == "__main__":
    main()

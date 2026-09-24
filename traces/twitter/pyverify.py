#!/usr/bin/env python3
"""Independent record-by-record check of a twitter2paper --zero-policy post-max conversion.

Rebuilds the expected GET stream from raw/cluster<N>.sort.zst in pure Python,
sharing no code with the Rust converter, and compares it against cluster<N>.bin
(v2: a 64-byte header, then `<Q ts><B cmd><B key_len><I vsize><I ttl>` + key bytes):

  * a raw get/gets is emitted iff its key has a nonzero value size somewhere in the
    trace (zero-size gets of such keys are KEPT);
  * ts == csv_seconds * 1000, clamped to be non-decreasing; cmd == 0;
  * the record's key bytes == the raw line's key bytes, exactly;
  * value_size == the key's max value size over ALL raw ops (set, get, prepend...);
  * ttl == the key's max TTL over all raw ops (0 = none);
  * the .bin has no records left over, and its header's record count, first/last
    timestamp, key-byte and body-byte totals match what was read.

Usage: pyverify.py <cluster-number>   (run from ~/traces/twitter)
"""
import os
import struct
import subprocess
import sys

U32 = 0xFFFFFFFF
HEADER = struct.Struct("<8sBBH4xQQQQQ8x")
FIXED = struct.Struct("<QBBII")
MAGIC = b"PBTRACE2"


def num(b):
    """The converter's atou32_clamp: negatives and junk -> 0, overflow clamps."""
    neg = b[:1] == b"-"
    d = b[1:] if neg else b
    if not d or not d.isdigit() or neg:
        return 0
    return min(int(d), U32)


def parse(ln):
    ln = ln.rstrip(b"\r\n")
    c1 = ln.find(b",")
    if c1 <= 0 or not ln[:c1].isdigit():
        return None
    parts = ln[c1 + 1:].rsplit(b",", 5)
    if len(parts) != 6 or not parts[0] or not parts[4]:
        return None
    key, _ksize, vsize, _client, op, ttl = parts
    return int(ln[:c1]), key, num(vsize), op, num(ttl)


def lines(path):
    p = subprocess.Popen(["zstd", "-dc", "-q", path], stdout=subprocess.PIPE, bufsize=1 << 24)
    yield from p.stdout
    if p.wait() != 0:
        raise SystemExit("zstd failed on %s" % path)


def main():
    c = sys.argv[1]
    raw, binf = "raw/cluster%s.sort.zst" % c, "cluster%s.bin" % c
    meta = {}
    n1 = bad1 = 0
    first_ts = last_ts = None
    for ln in lines(raw):
        n1 += 1
        r = parse(ln)
        if r is None:
            bad1 += 1
            continue
        ts, key, v, _op, t = r
        if first_ts is None:
            first_ts = ts
        last_ts = ts
        m = meta.get(key)
        if m is None:
            meta[key] = [v, t]
        else:
            if v > m[0]:
                m[0] = v
            if t > m[1]:
                m[1] = t
        if n1 % 25_000_000 == 0:
            print("[pass1] %d lines, %d keys" % (n1, len(meta)), flush=True)
    print("[pass1] done: %d lines, %d bad, %d keys, raw ts %s..%s (%.2f days)"
          % (n1, bad1, len(meta), first_ts, last_ts, (last_ts - first_ts) / 86400), flush=True)

    f = open(binf, "rb")
    magic, marker, version, header_len, h_records, h_first, h_last, h_keys, h_body = HEADER.unpack(f.read(HEADER.size))
    if magic != MAGIC or marker != 0xFF or version != 2 or header_len != HEADER.size:
        print("FAIL: %s is not a v2 trace (magic %r, marker %d, version %d, header %d)"
              % (binf, magic, marker, version, header_len))
        sys.exit(1)

    emitted = dropped = zero_kept = other_ops = key_bytes = body = 0
    out_first = None
    mism = {"ts": 0, "cmd": 0, "key": 0, "size": 0, "ttl": 0}
    examples = []
    prev = 0
    for ln in lines(raw):
        r = parse(ln)
        if r is None:
            continue
        ts, key, v, op, _t = r
        if op != b"get" and op != b"gets":
            other_ops += 1
            continue
        m = meta[key]
        if m[0] == 0:
            dropped += 1
            continue
        buf = f.read(FIXED.size)
        if len(buf) != FIXED.size:
            print("FAIL: .bin ended early after %d records" % emitted)
            sys.exit(1)
        bts, bcmd, bklen, bsize, bttl = FIXED.unpack(buf)
        bkey = f.read(bklen)
        if len(bkey) != bklen:
            print("FAIL: .bin ended inside record %d's key" % emitted)
            sys.exit(1)
        body += FIXED.size + bklen
        key_bytes += bklen
        ets = max(ts * 1000, prev)
        prev = ets
        if out_first is None:
            out_first = bts
        if v == 0:
            zero_kept += 1
        bad = []
        if bts != ets:
            bad.append("ts")
        if bcmd != 0:
            bad.append("cmd")
        if bkey != key:
            bad.append("key")
        if bsize != m[0]:
            bad.append("size")
        if bttl != m[1]:
            bad.append("ttl")
        for b in bad:
            mism[b] += 1
        if bad and len(examples) < 5:
            examples.append((emitted, key[:40], bkey[:40], bad, (bts, bcmd, bsize, bttl), (ets, m[0], m[1])))
        emitted += 1
        if emitted % 25_000_000 == 0:
            print("[pass2] %d records checked" % emitted, flush=True)
    leftover = len(f.read(1 << 20))
    size = os.path.getsize(binf)

    header_bad = []
    if h_records != emitted:
        header_bad.append("records %d != %d" % (h_records, emitted))
    if emitted and h_first != out_first:
        header_bad.append("first_ts %d != %d" % (h_first, out_first))
    if h_last != prev:
        header_bad.append("last_ts %d != %d" % (h_last, prev))
    if h_keys != key_bytes:
        header_bad.append("key_bytes %d != %d" % (h_keys, key_bytes))
    if h_body != body or size != HEADER.size + h_body:
        header_bad.append("body_bytes %d, read %d, file %d" % (h_body, body, size))

    ok = leftover == 0 and not header_bad and not any(mism.values())
    print("records_checked:     %d" % emitted)
    print("zero_size_gets_kept: %d" % zero_kept)
    print("gets_dropped:        %d (key never has a nonzero size)" % dropped)
    print("non_get_ops_skipped: %d" % other_ops)
    print("key_bytes:           %d (mean %.1f B per record)" % (key_bytes, key_bytes / emitted if emitted else 0))
    print("leftover_bytes:      %d" % leftover)
    print("header:              %s" % ("OK" if not header_bad else "; ".join(header_bad)))
    print("mismatches:          %s" % mism)
    for e in examples:
        print("  example:", e)
    print("RESULT cluster%s %s" % (c, "PASS" if ok else "FAIL"))


if __name__ == "__main__":
    main()

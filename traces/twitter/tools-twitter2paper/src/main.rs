//! twitter2paper: convert Twitter twemcache CSV traces (zstd) into the
//! paper-benchmark v2 binary access format, which carries every request's real
//! (anonymized) key bytes instead of a 64-bit hash of them.
//!
//! File layout (little endian): a 64-byte header, then variable-length records.
//!
//!   header  [0..8)   magic  b"PBTRACE2"
//!           [8]      0xFF   not a record: a 25-byte (v1) reader sees an invalid
//!                           command byte here and stops instead of replaying garbage
//!           [9]      format version (2)
//!           [10..12) header length (64)
//!           [12..16) reserved (0)
//!           [16..24) record count
//!           [24..32) first record's timestamp
//!           [32..40) last record's timestamp
//!           [40..48) key bytes over all records
//!           [48..56) body bytes (file size minus the header)
//!           [56..64) reserved (0)
//!   record  u64 timestamp | u8 command (0=get,1=set) | u8 key_len
//!           | u32 value_size | u32 ttl (0=None) | key_len key bytes
//!
//! The anonymized key keeps the original key's length (checked on every line: the
//! trace's key_size column must equal the key string's byte length), so key_len is
//! the real key size. memcached caps keys at 250 bytes, so a u8 length is enough;
//! a longer key stops the conversion before anything is written.
//!
//! Pass 1 streams the CSV and builds per-key {max value size, max ttl}.
//! Pass 2 streams it again and emits one GET record per kept get request, carrying
//! the request's own key bytes and the key's max value size and max ttl over the
//! whole trace (zero-size gets included).
//!
//! `v1view` streams a v2 file back out as the old 25-byte records, with
//! key = xxh3_64 of the key bytes -- byte-identical to what the v1 converter wrote --
//! so tools that only understand v1 (wss/, recompute/) keep working through a pipe.
//! `v1view --with-keys` puts key_len + value_size in each record's size field, so the
//! same tools measure objects as a cache stores them: key and value.
//!
//! `meta` converts Meta's CacheLib kvcache CSVs (202206, 202401) into the same v2 format,
//! under the same rules. What differs is the input:
//!   - several files (one per day), each with a header; columns are found by name;
//!   - GET and GET_LEASE are replayed as GET (as CacheLib's own replayer folds them);
//!     every op, SETs included, contributes to a key's max value size and max ttl;
//!   - `op_count` is a repeat count (CacheLib replays a row op_count times), so a row
//!     becomes op_count records; a row with op_count 0 is dropped, as CacheLib drops it;
//!   - `key` is a short anonymized ID and `key_size` the original key's length, so the key
//!     written is the ID left-padded with '0' to key_size. CacheLib pads on the right, which
//!     makes an ID and the same ID followed by zeros one key. Padding on the left cannot do
//!     that when the IDs either never start with '0' (202206: decimal numbers) or all have
//!     one width (202401: 16 hex digits, leading zeros kept). Neither is assumed: the
//!     conversion counts the pairs each scheme merges, and reports the ID widths.
//!     A key_size above 255 is capped there (CacheLib caps at 256), and counted;
//!   - timestamps: `op_time` (seconds) minus the dataset's smallest op_time, so a trace starts
//!     at 0 as the Twitter ones do (op_time is an arbitrary offset, ~6e8 s in 202401; the
//!     origin is printed in the summary); 202206 has no op_time, so every timestamp is 0.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    hash::{BuildHasherDefault, Hasher},
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    os::unix::io::AsRawFd,
    process::{Child, ChildStdout, Command, Stdio},
    time::Instant,
};

use xxhash_rust::xxh3::{xxh3_64, xxh3_64_with_seed};

const MAGIC: &[u8; 8] = b"PBTRACE2";
const NOT_A_RECORD: u8 = 0xFF;
const VERSION: u8 = 2;
const HEADER_LEN: usize = 64;
/// timestamp 8 | command 1 | key_len 1 | value_size 4 | ttl 4
const REC_FIXED: usize = 18;
const MAX_KEY_LEN: usize = u8::MAX as usize;
const V1_REC: usize = 25;
const PROGRESS_EVERY: u64 = 50_000_000;

/// Bytes written (or read) between flushing them to disk and dropping them from the page
/// cache. A conversion streams 100+ GB, and with no bound the kernel lets tens of GB of
/// dirty cache pile up in front of a slow disk, squeezing every process on the machine:
/// converting Meta 202206 onto cxl's hard disk left 54 GB dirty and node 0 with 0.5 GB free.
const DROP_BEHIND: u64 = 256 << 20;

/// Advisory, so a failure only means the pages stay cached. `len` 0 means to end of file.
fn drop_cached(file: &File, offset: u64, len: u64) {
    // SAFETY: posix_fadvise only reads its arguments; the descriptor is open for `file`'s life.
    unsafe {
        libc::posix_fadvise(file.as_raw_fd(), offset as libc::off_t, len as libc::off_t, libc::POSIX_FADV_DONTNEED);
    }
}

/// Writes to a file and, every DROP_BEHIND bytes, waits for them to reach the disk and drops
/// them from the page cache: at most one chunk of the output is ever cached.
struct DropBehindWriter { file: File, written: u64, dropped: u64 }

impl DropBehindWriter {
    fn new(file: File) -> Self { DropBehindWriter { file, written: 0, dropped: 0 } }

    fn drop_behind(&mut self) -> io::Result<()> {
        self.file.sync_data()?;
        drop_cached(&self.file, self.dropped, self.written - self.dropped);
        self.dropped = self.written;
        Ok(())
    }

    fn into_file(mut self) -> io::Result<File> {
        self.drop_behind()?;
        Ok(self.file)
    }
}

impl Write for DropBehindWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.file.write(buf)?;
        self.written += n as u64;
        if self.written - self.dropped >= DROP_BEHIND { self.drop_behind()? }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> { self.file.flush() }
}

/// Reads a file and drops what has been read from the page cache every DROP_BEHIND bytes.
struct DropBehindReader { file: File, read: u64, dropped: u64 }

impl Read for DropBehindReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.read += n as u64;
        if self.read - self.dropped >= DROP_BEHIND {
            drop_cached(&self.file, self.dropped, self.read - self.dropped);
            self.dropped = self.read;
        }
        Ok(n)
    }
}

/// Creates `path` for a trace, writing through a DropBehindWriter.
fn create_trace(path: &str) -> io::Result<BufWriter<DropBehindWriter>> {
    Ok(BufWriter::with_capacity(8 << 20, DropBehindWriter::new(File::create(path)?)))
}

/// Rewrites the header of a finished trace, syncs it, and drops the whole file from the cache.
fn finish_trace(out: BufWriter<DropBehindWriter>, header: &Header) -> io::Result<()> {
    let mut file = out.into_inner().map_err(|e| e.into_error())?.into_file()?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header.encode())?;
    file.sync_all()?;
    drop_cached(&file, 0, 0);
    Ok(())
}

/// Keys in the map are already xxh3 hashes, so hashing them again is wasted work.
#[derive(Default)]
struct IdHasher(u64);
impl Hasher for IdHasher {
    fn finish(&self) -> u64 { self.0 }
    fn write(&mut self, _b: &[u8]) { panic!("IdHasher only supports u64 keys") }
    fn write_u64(&mut self, n: u64) { self.0 = n; }
}
type Map = HashMap<u64, Entry, BuildHasherDefault<IdHasher>>;
type Set = HashSet<u64, BuildHasherDefault<IdHasher>>;

#[derive(Clone, Copy)]
struct Entry { max_vsize: u32, max_ttl: u32 }

#[derive(Clone, Copy, PartialEq, Debug)]
enum ZeroPolicy { Raw, PostMax }

struct Opts {
    input: String,
    output: String,
    zero_policy: ZeroPolicy,
    ts_scale: u64,
    keep_ops: Vec<Vec<u8>>,
    limit: u64,
}

/// The v2 file header. `encode`/`decode` are the only code that knows its layout.
struct Header { records: u64, first_ts: u64, last_ts: u64, key_bytes: u64, body_bytes: u64 }

impl Header {
    fn encode(&self) -> [u8; HEADER_LEN] {
        let mut h = [0u8; HEADER_LEN];
        h[0..8].copy_from_slice(MAGIC);
        h[8] = NOT_A_RECORD;
        h[9] = VERSION;
        h[10..12].copy_from_slice(&(HEADER_LEN as u16).to_le_bytes());
        h[16..24].copy_from_slice(&self.records.to_le_bytes());
        h[24..32].copy_from_slice(&self.first_ts.to_le_bytes());
        h[32..40].copy_from_slice(&self.last_ts.to_le_bytes());
        h[40..48].copy_from_slice(&self.key_bytes.to_le_bytes());
        h[48..56].copy_from_slice(&self.body_bytes.to_le_bytes());
        h
    }

    fn decode(h: &[u8; HEADER_LEN]) -> io::Result<Self> {
        let bad = |msg: String| io::Error::new(io::ErrorKind::InvalidData, msg);
        if &h[0..8] != MAGIC || h[8] != NOT_A_RECORD {
            return Err(bad("not a v2 trace: bad magic".into()));
        }
        if h[9] != VERSION {
            return Err(bad(format!("unsupported trace version {}", h[9])));
        }
        let header_len = u16::from_le_bytes([h[10], h[11]]) as usize;
        if header_len != HEADER_LEN {
            return Err(bad(format!("unexpected header length {header_len}")));
        }
        let u = |at: usize| u64::from_le_bytes(h[at..at + 8].try_into().unwrap());
        Ok(Header { records: u(16), first_ts: u(24), last_ts: u(32), key_bytes: u(40), body_bytes: u(48) })
    }
}

fn usage() -> ! {
    eprintln!(
"usage:
  twitter2paper convert --input <trace.zst> --output <trace.bin> [options]
      --zero-policy post-max|raw   'post-max' (default): keep zero-size gets, giving them the key's max size;
                                   only drop gets whose key never has a nonzero size anywhere.
                                   'raw': drop every get whose own value size is 0
      --ts-scale N                 multiply trace timestamps (seconds) by N (default 1000 -> ms)
      --keep-ops a,b               ops emitted as GET (default: get,gets)
      --limit N                    stop each pass after N input lines (testing)
  twitter2paper meta --output <trace.bin> [--ts-scale N] [--limit N] <day1.csv.zst> [<day2.csv.zst> ...]
                                   Meta CacheLib kvcache CSVs (zstd), converted in the order given
  twitter2paper verify <trace.bin>
  twitter2paper v1view [--with-keys] <trace.bin>
                                     stream the file as 25-byte v1 records on stdout; with
                                     --with-keys each record's size is key + value bytes");
    std::process::exit(2)
}

fn parse_opts(args: &[String]) -> Opts {
    let mut o = Opts {
        input: String::new(), output: String::new(),
        zero_policy: ZeroPolicy::PostMax,
        ts_scale: 1000, keep_ops: vec![b"get".to_vec(), b"gets".to_vec()], limit: 0,
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let val = |i: &mut usize| -> String { *i += 1; args.get(*i).cloned().unwrap_or_else(|| usage()) };
        match a {
            "--input" => o.input = val(&mut i),
            "--output" => o.output = val(&mut i),
            "--zero-policy" => o.zero_policy = match val(&mut i).as_str() {
                "raw" => ZeroPolicy::Raw, "post-max" => ZeroPolicy::PostMax, _ => usage() },
            "--ts-scale" => o.ts_scale = val(&mut i).parse().unwrap_or_else(|_| usage()),
            "--keep-ops" => o.keep_ops = val(&mut i).split(',').map(|s| s.as_bytes().to_vec()).collect(),
            "--limit" => o.limit = val(&mut i).parse().unwrap_or_else(|_| usage()),
            // The v1 converter's key encodings. v2 always writes the real key bytes.
            "--key-mode" => {
                eprintln!("--key-mode is gone: v2 traces carry the real key bytes");
                usage()
            },
            _ => usage(),
        }
        i += 1;
    }
    if o.input.is_empty() || o.output.is_empty() { usage() }
    o
}

fn atou(b: &[u8]) -> Option<u64> {
    if b.is_empty() { return None }
    let mut v: u64 = 0;
    for &c in b {
        if !c.is_ascii_digit() { return None }
        v = v.checked_mul(10)?.checked_add((c - b'0') as u64)?;
    }
    Some(v)
}

/// Parses an integer that may be negative; negatives and junk become 0, overflow clamps.
fn atou32_clamp(b: &[u8]) -> u32 {
    let (neg, digits) = match b.first() { Some(b'-') => (true, &b[1..]), _ => (false, b) };
    match atou(digits) { Some(v) if !neg => v.min(u32::MAX as u64) as u32, _ => 0 }
}

struct Rec<'a> { ts: u64, key: &'a [u8], ksize: u32, vsize: u32, op: &'a [u8], ttl: u32 }

fn rsplit_comma(b: &[u8]) -> Option<(&[u8], &[u8])> {
    let p = b.iter().rposition(|&c| c == b',')?;
    Some((&b[..p], &b[p + 1..]))
}

/// timestamp,key,key_size,value_size,client_id,op,ttl — the key is taken as everything
/// between the first comma and the last five fields, so keys containing commas survive.
fn parse_line(line: &[u8]) -> Option<Rec<'_>> {
    let mut l = line;
    while let Some((&last, rest)) = l.split_last() {
        if last == b'\n' || last == b'\r' { l = rest } else { break }
    }
    let c1 = l.iter().position(|&c| c == b',')?;
    let ts = atou(&l[..c1])?;
    let (rest, ttl) = rsplit_comma(&l[c1 + 1..])?;
    let (rest, op) = rsplit_comma(rest)?;
    let (rest, _client) = rsplit_comma(rest)?;
    let (rest, vsize) = rsplit_comma(rest)?;
    let (key, ksize) = rsplit_comma(rest)?;
    if key.is_empty() || op.is_empty() { return None }
    Some(Rec { ts, key, ksize: atou32_clamp(ksize), vsize: atou32_clamp(vsize), op, ttl: atou32_clamp(ttl) })
}

fn open_zstd(path: &str) -> io::Result<(Child, BufReader<ChildStdout>)> {
    let mut child = Command::new("zstd")
        .args(["-dc", "-q", path])
        .stdout(Stdio::piped())
        .spawn()?;
    let out = child.stdout.take().expect("zstd stdout");
    Ok((child, BufReader::with_capacity(16 << 20, out)))
}

/// Streams every line of the decompressed trace to `f`. Returns (lines, bad_lines).
fn for_each_line<F: FnMut(&Rec<'_>)>(path: &str, limit: u64, label: &str, mut f: F) -> io::Result<(u64, u64)> {
    let (mut child, mut reader) = open_zstd(path)?;
    let start = Instant::now();
    let mut buf = Vec::with_capacity(1024);
    let (mut lines, mut bad) = (0u64, 0u64);
    let mut hit_limit = false;
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 { break }
        if limit > 0 && lines >= limit { hit_limit = true; break }
        lines += 1;
        match parse_line(&buf) {
            Some(rec) => f(&rec),
            None => { bad += 1; if bad <= 5 { eprintln!("[{label}] bad line {lines}: {:?}", String::from_utf8_lossy(&buf)) } }
        }
        if lines % PROGRESS_EVERY == 0 {
            let s = start.elapsed().as_secs_f64();
            eprintln!("[{label}] {lines} lines, {:.1} M lines/s, {:.0}s elapsed", lines as f64 / s / 1e6, s);
        }
    }
    if hit_limit {
        let _ = child.kill();
        let _ = child.wait();
    } else {
        let status = child.wait()?;
        if !status.success() {
            return Err(io::Error::new(io::ErrorKind::Other, format!("zstd exited with {status}")));
        }
    }
    Ok((lines, bad))
}

fn convert(o: &Opts) -> io::Result<()> {
    let t0 = Instant::now();
    eprintln!("input={} output={} format=v2 zero_policy={:?} ts_scale={} keep_ops={:?} limit={}",
        o.input, o.output, o.zero_policy, o.ts_scale,
        o.keep_ops.iter().map(|v| String::from_utf8_lossy(v).into_owned()).collect::<Vec<_>>(), o.limit);

    // ---- pass 1: per-key max value size / max ttl, and the key-length checks ----
    let mut map: Map = Map::default();
    let mut ops: HashMap<Vec<u8>, u64> = HashMap::new();
    let mut max_vsize_seen = 0u32;
    let mut max_ttl_seen = 0u32;
    let mut max_key_len = 0usize;
    let mut ksize_mismatch = 0u64;
    let mut non_ascii_keys = 0u64;
    let (lines1, bad1) = for_each_line(&o.input, o.limit, "pass1", |r| {
        *ops.entry(r.op.to_vec()).or_insert(0) += 1;
        max_vsize_seen = max_vsize_seen.max(r.vsize);
        max_ttl_seen = max_ttl_seen.max(r.ttl);
        max_key_len = max_key_len.max(r.key.len());
        if r.ksize as usize != r.key.len() {
            ksize_mismatch += 1;
            if ksize_mismatch <= 5 {
                eprintln!("[pass1] key_size {} but key is {} bytes: {:?}", r.ksize, r.key.len(), String::from_utf8_lossy(r.key));
            }
        }
        if !r.key.iter().all(|&b| (0x20..=0x7e).contains(&b)) { non_ascii_keys += 1 }
        let e = map.entry(xxh3_64(r.key)).or_insert(Entry { max_vsize: 0, max_ttl: 0 });
        if r.vsize > e.max_vsize { e.max_vsize = r.vsize }
        if r.ttl > e.max_ttl { e.max_ttl = r.ttl }
    })?;
    let unique_keys = map.len() as u64;
    let keys_with_size = map.values().filter(|e| e.max_vsize > 0).count() as u64;
    let keys_with_ttl = map.values().filter(|e| e.max_ttl > 0).count() as u64;
    eprintln!("[pass1] done: {lines1} lines, {unique_keys} unique keys, longest key {max_key_len} B, {:.0}s",
        t0.elapsed().as_secs_f64());
    if max_key_len > MAX_KEY_LEN {
        return Err(io::Error::new(io::ErrorKind::InvalidData,
            format!("a key is {max_key_len} bytes; the v2 record's u8 key_len holds at most {MAX_KEY_LEN}")));
    }

    // ---- pass 2: emit gets ----
    let t1 = Instant::now();
    let mut out = create_trace(&o.output)?;
    // Placeholder: the counts are only known once pass 2 is done, then this is rewritten.
    out.write_all(&[0u8; HEADER_LEN])?;
    let mut written = 0u64;
    let mut key_bytes = 0u64;
    let mut dropped_zero = 0u64;
    let mut skipped_ops = 0u64;
    let mut ts_violations = 0u64;
    let mut prev_ts = 0u64;
    let mut first_ts: Option<u64> = None;
    let mut written_no_ttl = 0u64;
    let mut io_err: Option<io::Error> = None;
    let mut fixed = [0u8; REC_FIXED];
    let (lines2, bad2) = for_each_line(&o.input, o.limit, "pass2", |r| {
        if io_err.is_some() { return }
        if !o.keep_ops.iter().any(|k| k.as_slice() == r.op) { skipped_ops += 1; return }
        let e = match map.get(&xxh3_64(r.key)) { Some(e) => *e, None => return };
        let drop = match o.zero_policy { ZeroPolicy::Raw => r.vsize == 0, ZeroPolicy::PostMax => e.max_vsize == 0 };
        if drop { dropped_zero += 1; return }
        let mut ts = r.ts.saturating_mul(o.ts_scale);
        if first_ts.is_none() { first_ts = Some(ts) }
        if ts < prev_ts { ts_violations += 1; ts = prev_ts }
        prev_ts = ts;
        fixed[0..8].copy_from_slice(&ts.to_le_bytes());
        fixed[8] = 0; // GET
        fixed[9] = r.key.len() as u8; // pass 1 proved every key fits
        fixed[10..14].copy_from_slice(&e.max_vsize.to_le_bytes());
        fixed[14..18].copy_from_slice(&e.max_ttl.to_le_bytes());
        if e.max_ttl == 0 { written_no_ttl += 1 }
        if let Err(err) = out.write_all(&fixed).and_then(|()| out.write_all(r.key)) { io_err = Some(err); return }
        key_bytes += r.key.len() as u64;
        written += 1;
    })?;
    if let Some(err) = io_err { return Err(err) }
    if lines2 != lines1 {
        eprintln!("WARNING: pass1 read {lines1} lines but pass2 read {lines2}");
    }

    let body_bytes = written * REC_FIXED as u64 + key_bytes;
    let header = Header { records: written, first_ts: first_ts.unwrap_or(0), last_ts: prev_ts, key_bytes, body_bytes };
    finish_trace(out, &header)?;

    let mut op_list: Vec<_> = ops.iter().map(|(k, v)| (String::from_utf8_lossy(k).into_owned(), *v)).collect();
    op_list.sort_by(|a, b| b.1.cmp(&a.1));
    let span_ms = prev_ts.saturating_sub(first_ts.unwrap_or(0));
    println!("== twitter2paper summary ==");
    println!("input:               {}", o.input);
    println!("output:              {}", o.output);
    println!("format:              v2 (real key bytes)");
    println!("zero_policy:         {:?}", o.zero_policy);
    println!("ts_scale:            {}", o.ts_scale);
    println!("input_lines:         {lines1}");
    println!("bad_lines:           {} (pass1) / {} (pass2)", bad1, bad2);
    println!("ops:                 {}", op_list.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" "));
    println!("unique_keys:         {unique_keys}");
    println!("keys_with_size>0:    {keys_with_size}");
    println!("keys_with_ttl>0:     {keys_with_ttl}");
    println!("max_value_size_seen: {max_vsize_seen}");
    println!("max_ttl_seen:        {max_ttl_seen}");
    println!("max_key_len:         {max_key_len}");
    println!("key_size_mismatch:   {ksize_mismatch} (lines whose key_size column != key length)");
    println!("non_ascii_keys:      {non_ascii_keys} (lines whose key has a byte outside 0x20..0x7e)");
    println!("skipped_non_get_ops: {skipped_ops}");
    println!("dropped_zero_gets:   {dropped_zero}");
    println!("ts_order_violations: {ts_violations} (clamped to previous timestamp)");
    println!("records_written:     {written}");
    println!("records_ttl_none:    {written_no_ttl}");
    println!("key_bytes:           {key_bytes} (mean {:.1} B per record)", if written > 0 { key_bytes as f64 / written as f64 } else { 0.0 });
    println!("output_bytes:        {}", HEADER_LEN as u64 + body_bytes);
    println!("trace_span:          {} scaled units ({:.2} days if ms)", span_ms, span_ms as f64 / 86_400_000.0);
    println!("pass1_secs:          {:.0}", (t1 - t0).as_secs_f64());
    println!("pass2_secs:          {:.0}", t1.elapsed().as_secs_f64());
    Ok(())
}

// ---------------------------------------------------------------------------
// Meta CacheLib kvcache CSVs
// ---------------------------------------------------------------------------

struct MetaOpts { inputs: Vec<String>, output: String, ts_scale: u64, limit: u64 }

fn parse_meta_opts(args: &[String]) -> MetaOpts {
    let mut o = MetaOpts { inputs: Vec::new(), output: String::new(), ts_scale: 1000, limit: 0 };
    let mut i = 0;
    while i < args.len() {
        let val = |i: &mut usize| -> String { *i += 1; args.get(*i).cloned().unwrap_or_else(|| usage()) };
        match args[i].as_str() {
            "--output" => o.output = val(&mut i),
            "--ts-scale" => o.ts_scale = val(&mut i).parse().unwrap_or_else(|_| usage()),
            "--limit" => o.limit = val(&mut i).parse().unwrap_or_else(|_| usage()),
            a if a.starts_with("--") => usage(),
            a => o.inputs.push(a.to_string()),
        }
        i += 1;
    }
    if o.inputs.is_empty() || o.output.is_empty() { usage() }
    o
}

const MAX_META_COLS: usize = 16;
/// CacheLib's KVReplayGenerator never builds a key longer than this.
const CACHELIB_MAX_KEY: usize = 256;

fn trim_eol(mut l: &[u8]) -> &[u8] {
    while let Some((&last, rest)) = l.split_last() {
        if last == b'\n' || last == b'\r' { l = rest } else { break }
    }
    l
}

/// Splits `line` on commas into `out`; returns the field count, which may exceed `out`.
fn split_fields<'a>(line: &'a [u8], out: &mut [&'a [u8]; MAX_META_COLS]) -> usize {
    let (mut n, mut start) = (0, 0);
    for (i, &c) in line.iter().enumerate() {
        if c == b',' {
            if n < MAX_META_COLS { out[n] = &line[start..i] }
            n += 1;
            start = i + 1;
        }
    }
    if n < MAX_META_COLS { out[n] = &line[start..] }
    n + 1
}

/// Where a kvcache CSV keeps each field, read from its header: 202206 is
/// `key,op,size,op_count,key_size`; 202401 adds op_time, cache_hits, ttl, usecase and
/// sub_usecase. Found by name, as CacheLib's replayer finds them.
#[derive(Clone, Copy, PartialEq, Debug)]
struct MetaCols {
    n: usize, key: usize, op: usize, size: usize, op_count: usize, key_size: usize,
    op_time: Option<usize>, ttl: Option<usize>,
}

impl MetaCols {
    fn from_header(line: &[u8]) -> Option<Self> {
        let mut f = [b"".as_slice(); MAX_META_COLS];
        let n = split_fields(trim_eol(line), &mut f);
        if n > MAX_META_COLS { return None }
        let at = |name: &str| f[..n].iter().position(|x| *x == name.as_bytes());
        Some(MetaCols {
            n, key: at("key")?, op: at("op")?, size: at("size")?, op_count: at("op_count")?,
            key_size: at("key_size")?, op_time: at("op_time"), ttl: at("ttl"),
        })
    }
}

struct MetaRow<'a> { ts: u64, id: &'a [u8], key_size: u32, vsize: u32, op: &'a [u8], count: u64, ttl: u32 }

fn parse_meta_row<'a>(c: &MetaCols, line: &'a [u8]) -> Option<MetaRow<'a>> {
    let mut f = [b"".as_slice(); MAX_META_COLS];
    if split_fields(trim_eol(line), &mut f) != c.n { return None }
    let (id, op) = (f[c.key], f[c.op]);
    if id.is_empty() || op.is_empty() { return None }
    Some(MetaRow {
        ts: match c.op_time { Some(i) => atou(f[i])?, None => 0 },
        id,
        key_size: atou32_clamp(f[c.key_size]),
        vsize: atou32_clamp(f[c.size]),
        op,
        count: atou(f[c.op_count])?,
        ttl: c.ttl.map_or(0, |i| atou32_clamp(f[i])),
    })
}

/// The key a replay of this row uses: the ID left-padded with '0' to the original key's
/// length, never shorter than the ID and at most 255 bytes. `None` if the ID alone is too long.
fn meta_key<'b>(id: &[u8], key_size: u32, buf: &'b mut [u8; MAX_KEY_LEN]) -> Option<&'b [u8]> {
    if id.len() > MAX_KEY_LEN { return None }
    let len = (key_size as usize).clamp(id.len(), MAX_KEY_LEN);
    let pad = len - id.len();
    buf[..pad].fill(b'0');
    buf[pad..len].copy_from_slice(id);
    Some(&buf[..len])
}

/// The key CacheLib's KVReplayGenerator builds for the same row: the ID right-padded with
/// '0' to max(key_size, len(ID)), at most 256 bytes. Only used to count what it merges.
fn cachelib_key<'b>(id: &[u8], key_size: u32, buf: &'b mut [u8; CACHELIB_MAX_KEY]) -> &'b [u8] {
    let len = (key_size as usize).max(id.len()).min(CACHELIB_MAX_KEY);
    let n = id.len().min(len);
    buf[..n].copy_from_slice(&id[..n]);
    buf[n..len].fill(b'0');
    &buf[..len]
}

/// Streams every data row of the Meta CSVs, file by file in the order given, to `f`.
/// Each file must start with a header, and every header must match the first.
fn for_each_meta_row<F: FnMut(&MetaRow<'_>)>(paths: &[String], limit: u64, label: &str, mut f: F)
    -> io::Result<(u64, u64, MetaCols)>
{
    let bad_data = |msg: String| io::Error::new(io::ErrorKind::InvalidData, msg);
    let start = Instant::now();
    let (mut rows, mut bad) = (0u64, 0u64);
    let mut cols: Option<MetaCols> = None;
    let mut buf = Vec::with_capacity(512);
    for path in paths {
        let (mut child, mut reader) = open_zstd(path)?;
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 { return Err(bad_data(format!("{path} is empty"))) }
        let here = MetaCols::from_header(&buf).ok_or_else(|| bad_data(format!(
            "{path}: first line is not a kvcache header: {:?}", String::from_utf8_lossy(&buf))))?;
        if cols.is_some_and(|c| c != here) {
            return Err(bad_data(format!("{path}: header differs from the first file's")));
        }
        let c = *cols.get_or_insert(here);
        let mut hit_limit = false;
        loop {
            buf.clear();
            if reader.read_until(b'\n', &mut buf)? == 0 { break }
            if limit > 0 && rows >= limit { hit_limit = true; break }
            rows += 1;
            match parse_meta_row(&c, &buf) {
                Some(r) => f(&r),
                None => { bad += 1; if bad <= 5 { eprintln!("[{label}] bad row {rows}: {:?}", String::from_utf8_lossy(&buf)) } }
            }
            if rows % PROGRESS_EVERY == 0 {
                let s = start.elapsed().as_secs_f64();
                eprintln!("[{label}] {rows} rows, {:.1} M rows/s, {:.0}s elapsed", rows as f64 / s / 1e6, s);
            }
        }
        if hit_limit {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        let status = child.wait()?;
        if !status.success() {
            return Err(io::Error::new(io::ErrorKind::Other, format!("zstd exited with {status} on {path}")));
        }
    }
    Ok((rows, bad, cols.expect("at least one input")))
}

fn convert_meta(o: &MetaOpts) -> io::Result<()> {
    let t0 = Instant::now();
    eprintln!("meta: inputs={:?} output={} ts_scale={} limit={}", o.inputs, o.output, o.ts_scale, o.limit);
    let is_get = |op: &[u8]| op == b"GET" || op == b"GET_LEASE";
    let mut kbuf = [0u8; MAX_KEY_LEN];
    let mut cbuf = [0u8; CACHELIB_MAX_KEY];

    // ---- pass 1: per-key max value size / max ttl, and the key checks ----
    let mut map: Map = Map::default();
    let (mut ids, mut pairs, mut right) = (Set::default(), Set::default(), Set::default());
    let mut ops: HashMap<Vec<u8>, (u64, u64)> = HashMap::new();
    let (mut max_vsize_seen, mut max_ttl_seen, mut max_key_size_seen, mut max_id_len) = (0u32, 0u32, 0u32, 0usize);
    let (mut min_id_len, mut min_ts) = (usize::MAX, u64::MAX);
    let (mut count_zero, mut count_over_u16, mut ids_leading_zero) = (0u64, 0u64, 0u64);
    let (mut key_size_below_id, mut key_size_capped, mut id_too_long) = (0u64, 0u64, 0u64);
    let (rows1, bad1, cols) = for_each_meta_row(&o.inputs, o.limit, "pass1", |r| {
        match ops.get_mut(r.op) {
            Some(e) => { e.0 += 1; e.1 += r.count }
            None => { ops.insert(r.op.to_vec(), (1, r.count)); }
        }
        // CacheLib rejects a row whose op_count is 0; it is not an access.
        if r.count == 0 { count_zero += 1; return }
        if r.count > u16::MAX as u64 { count_over_u16 += 1 }
        min_ts = min_ts.min(r.ts);
        max_vsize_seen = max_vsize_seen.max(r.vsize);
        max_ttl_seen = max_ttl_seen.max(r.ttl);
        max_key_size_seen = max_key_size_seen.max(r.key_size);
        max_id_len = max_id_len.max(r.id.len());
        min_id_len = min_id_len.min(r.id.len());
        if r.id.len() > 1 && r.id[0] == b'0' { ids_leading_zero += 1 }
        if (r.key_size as usize) < r.id.len() { key_size_below_id += 1 }
        if r.key_size as usize > MAX_KEY_LEN { key_size_capped += 1 }
        let Some(key) = meta_key(r.id, r.key_size, &mut kbuf) else { id_too_long += 1; return };
        let e = map.entry(xxh3_64(key)).or_insert(Entry { max_vsize: 0, max_ttl: 0 });
        if r.vsize > e.max_vsize { e.max_vsize = r.vsize }
        if r.ttl > e.max_ttl { e.max_ttl = r.ttl }
        ids.insert(xxh3_64(r.id));
        pairs.insert(xxh3_64_with_seed(r.id, r.key_size as u64));
        right.insert(xxh3_64(cachelib_key(r.id, r.key_size, &mut cbuf)));
    })?;
    let unique_keys = map.len() as u64;
    let (distinct_ids, distinct_pairs, distinct_right) = (ids.len() as u64, pairs.len() as u64, right.len() as u64);
    drop((ids, pairs, right));
    let keys_with_size = map.values().filter(|e| e.max_vsize > 0).count() as u64;
    let keys_with_ttl = map.values().filter(|e| e.max_ttl > 0).count() as u64;
    let ts_origin = if min_ts == u64::MAX { 0 } else { min_ts };
    eprintln!("[pass1] done: {rows1} rows, {unique_keys} keys, {:.0}s", t0.elapsed().as_secs_f64());
    if id_too_long > 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData,
            format!("{id_too_long} rows have an ID over {MAX_KEY_LEN} bytes, which a v2 key cannot hold")));
    }

    // ---- pass 2: emit op_count GET records per kept get row ----
    let t1 = Instant::now();
    let mut out = create_trace(&o.output)?;
    out.write_all(&[0u8; HEADER_LEN])?; // rewritten once the counts are known
    let (mut written, mut key_bytes, mut written_no_ttl, mut zero_size_kept) = (0u64, 0u64, 0u64, 0u64);
    let (mut dropped_zero, mut skipped_accesses, mut ts_violations, mut prev_ts) = (0u64, 0u64, 0u64, 0u64);
    let mut first_ts: Option<u64> = None;
    let mut io_err: Option<io::Error> = None;
    let mut fixed = [0u8; REC_FIXED];
    let (rows2, bad2, _) = for_each_meta_row(&o.inputs, o.limit, "pass2", |r| {
        if io_err.is_some() || r.count == 0 { return }
        if !is_get(r.op) { skipped_accesses += r.count; return }
        let Some(key) = meta_key(r.id, r.key_size, &mut kbuf) else { return };
        let Some(&e) = map.get(&xxh3_64(key)) else { return };
        if e.max_vsize == 0 { dropped_zero += r.count; return }
        if r.vsize == 0 { zero_size_kept += r.count }
        let mut ts = r.ts.saturating_sub(ts_origin).saturating_mul(o.ts_scale);
        if first_ts.is_none() { first_ts = Some(ts) }
        if ts < prev_ts { ts_violations += 1; ts = prev_ts }
        prev_ts = ts;
        fixed[0..8].copy_from_slice(&ts.to_le_bytes());
        fixed[8] = 0; // GET
        fixed[9] = key.len() as u8; // meta_key never builds more than 255
        fixed[10..14].copy_from_slice(&e.max_vsize.to_le_bytes());
        fixed[14..18].copy_from_slice(&e.max_ttl.to_le_bytes());
        for _ in 0..r.count {
            if let Err(err) = out.write_all(&fixed).and_then(|()| out.write_all(key)) { io_err = Some(err); return }
        }
        written += r.count;
        key_bytes += r.count * key.len() as u64;
        if e.max_ttl == 0 { written_no_ttl += r.count }
    })?;
    if let Some(err) = io_err { return Err(err) }
    if rows2 != rows1 { eprintln!("WARNING: pass1 read {rows1} rows but pass2 read {rows2}") }

    let body_bytes = written * REC_FIXED as u64 + key_bytes;
    let header = Header { records: written, first_ts: first_ts.unwrap_or(0), last_ts: prev_ts, key_bytes, body_bytes };
    finish_trace(out, &header)?;

    let mut op_list: Vec<_> = ops.iter().map(|(k, v)| (String::from_utf8_lossy(k).into_owned(), *v)).collect();
    op_list.sort_by(|a, b| b.1 .1.cmp(&a.1 .1));
    let span_ms = prev_ts.saturating_sub(first_ts.unwrap_or(0));
    println!("== twitter2paper meta summary ==");
    println!("inputs:              {}", o.inputs.join(" "));
    println!("output:              {}", o.output);
    println!("format:              v2 (keys: ID left-padded with '0' to key_size)");
    println!("columns:             {cols:?}");
    println!("ts_scale:            {}", o.ts_scale);
    println!("ts_origin:           {ts_origin} (the smallest op_time; each timestamp is (op_time - this) x ts_scale)");
    println!("input_rows:          {rows1}");
    println!("bad_rows:            {bad1} (pass1) / {bad2} (pass2)");
    println!("ops (rows/accesses): {}", op_list.iter().map(|(k, (r, a))| format!("{k}={r}/{a}")).collect::<Vec<_>>().join(" "));
    println!("rows_op_count_0:     {count_zero} (dropped, as CacheLib drops them)");
    println!("rows_op_count>65535: {count_over_u16} (expanded in full; CacheLib's u16 count would wrap)");
    println!("unique_keys:         {unique_keys}");
    println!("keys_with_size>0:    {keys_with_size}");
    println!("keys_with_ttl>0:     {keys_with_ttl}");
    println!("distinct_ids:        {distinct_ids}");
    println!("distinct_id_keysize: {distinct_pairs} ({} IDs appear with more than one key_size)", distinct_pairs - distinct_ids.min(distinct_pairs));
    println!("merged_left_pad:     {} (distinct (ID, key_size) pairs that share a written key)", distinct_pairs - unique_keys.min(distinct_pairs));
    println!("merged_right_pad:    {} (the same, for CacheLib's right-padded keys)", distinct_pairs - distinct_right.min(distinct_pairs));
    println!("ids_leading_zero:    {ids_leading_zero} (rows whose ID starts with '0')");
    println!("id_len:              min={} max={max_id_len}", if min_id_len == usize::MAX { 0 } else { min_id_len });
    println!("max_key_size_seen:   {max_key_size_seen}");
    println!("key_size_below_id:   {key_size_below_id} (rows whose key_size is shorter than the ID; the ID is kept whole)");
    println!("key_size_capped:     {key_size_capped} (rows whose key_size exceeds {MAX_KEY_LEN}; written as {MAX_KEY_LEN})");
    println!("max_value_size_seen: {max_vsize_seen}");
    println!("max_ttl_seen:        {max_ttl_seen}");
    println!("skipped_non_get:     {skipped_accesses} accesses");
    println!("dropped_zero_gets:   {dropped_zero} accesses (key never has a size)");
    println!("zero_size_gets_kept: {zero_size_kept} accesses (given the key's max size)");
    println!("ts_order_violations: {ts_violations} rows (clamped to previous timestamp)");
    println!("records_written:     {written}");
    println!("records_ttl_none:    {written_no_ttl}");
    println!("key_bytes:           {key_bytes} (mean {:.1} B per record)", if written > 0 { key_bytes as f64 / written as f64 } else { 0.0 });
    println!("output_bytes:        {}", HEADER_LEN as u64 + body_bytes);
    println!("trace_span:          {} scaled units ({:.2} days if ms)", span_ms, span_ms as f64 / 86_400_000.0);
    println!("pass1_secs:          {:.0}", (t1 - t0).as_secs_f64());
    println!("pass2_secs:          {:.0}", t1.elapsed().as_secs_f64());
    Ok(())
}

/// Reads a v2 file record by record, handing each (fixed part, key) to `f`.
/// Returns the header and the number of body bytes consumed.
fn for_each_record<F: FnMut(&[u8; REC_FIXED], &[u8])>(path: &str, mut f: F) -> io::Result<(Header, u64)> {
    let mut r = BufReader::with_capacity(16 << 20, DropBehindReader { file: File::open(path)?, read: 0, dropped: 0 });
    let mut hb = [0u8; HEADER_LEN];
    r.read_exact(&mut hb)?;
    let header = Header::decode(&hb)?;
    let mut fixed = [0u8; REC_FIXED];
    let mut key = [0u8; MAX_KEY_LEN];
    let mut consumed = 0u64;
    loop {
        match r.read_exact(&mut fixed) {
            Ok(()) => {},
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        let klen = fixed[9] as usize;
        r.read_exact(&mut key[..klen])?;
        consumed += (REC_FIXED + klen) as u64;
        f(&fixed, &key[..klen]);
    }
    Ok((header, consumed))
}

fn verify(path: &str) -> io::Result<()> {
    let size = std::fs::metadata(path)?.len();
    let (mut n, mut gets, mut sets, mut badcmd, mut ts_bad, mut prev_ts) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut first_ts, mut min_v, mut max_v, mut sum_v, mut ttl0, mut max_ttl) = (None, u32::MAX, 0u32, 0u128, 0u64, 0u32);
    let (mut min_k, mut max_k, mut sum_k, mut empty_k, mut non_ascii_k) = (usize::MAX, 0usize, 0u64, 0u64, 0u64);
    let (header, consumed) = for_each_record(path, |fixed, key| {
        let ts = u64::from_le_bytes(fixed[0..8].try_into().unwrap());
        let cmd = fixed[8];
        let v = u32::from_le_bytes(fixed[10..14].try_into().unwrap());
        let ttl = u32::from_le_bytes(fixed[14..18].try_into().unwrap());
        if n < 5 { println!("rec[{n}]: ts={ts} cmd={cmd} key={:?} ({} B) vsize={v} ttl={ttl}", String::from_utf8_lossy(key), key.len()) }
        n += 1;
        match cmd { 0 => gets += 1, 1 => sets += 1, _ => badcmd += 1 }
        if first_ts.is_none() { first_ts = Some(ts) }
        if ts < prev_ts { ts_bad += 1 }
        prev_ts = ts;
        min_v = min_v.min(v); max_v = max_v.max(v); sum_v += v as u128;
        if ttl == 0 { ttl0 += 1 }
        max_ttl = max_ttl.max(ttl);
        min_k = min_k.min(key.len()); max_k = max_k.max(key.len()); sum_k += key.len() as u64;
        if key.is_empty() { empty_k += 1 }
        if !key.iter().all(|&b| (0x20..=0x7e).contains(&b)) { non_ascii_k += 1 }
    })?;
    let span = prev_ts.saturating_sub(first_ts.unwrap_or(0));
    let mean = |sum: f64| if n > 0 { sum / n as f64 } else { 0.0 };
    println!("file: {path}\nbytes: {size}\nformat: v2");
    println!("header: records={} first_ts={} last_ts={} key_bytes={} body_bytes={}",
        header.records, header.first_ts, header.last_ts, header.key_bytes, header.body_bytes);
    println!("records: {n}\ngets: {gets}\nsets: {sets}\nbad_cmd_bytes: {badcmd}\nts_order_violations: {ts_bad}");
    println!("first_ts: {}\nlast_ts: {prev_ts}\nspan: {span} ({:.2} days if ms)", first_ts.unwrap_or(0), span as f64 / 86_400_000.0);
    println!("value_size: min={} max={max_v} mean={:.1}", if n > 0 { min_v } else { 0 }, mean(sum_v as f64));
    println!("key_len: min={} max={max_k} mean={:.1} empty={empty_k} non_ascii={non_ascii_k}",
        if n > 0 { min_k } else { 0 }, mean(sum_k as f64));
    println!("ttl: zero(None)={ttl0} max={max_ttl}");
    let mut errors = 0;
    let mut check = |ok: bool, what: String| if !ok { errors += 1; println!("ERROR: {what}") };
    check(size == HEADER_LEN as u64 + header.body_bytes, format!("file is {size} bytes, header says {} + {}", HEADER_LEN, header.body_bytes));
    check(consumed == header.body_bytes, format!("read {consumed} body bytes, header says {} (truncated or trailing bytes)", header.body_bytes));
    check(n == header.records, format!("read {n} records, header says {}", header.records));
    check(sum_k == header.key_bytes, format!("read {sum_k} key bytes, header says {}", header.key_bytes));
    check(n == 0 || first_ts == Some(header.first_ts), format!("first ts {:?}, header says {}", first_ts, header.first_ts));
    check(prev_ts == header.last_ts, format!("last ts {prev_ts}, header says {}", header.last_ts));
    check(badcmd == 0 && ts_bad == 0 && empty_k == 0, "bad command bytes, out-of-order timestamps or empty keys".to_string());
    println!("{}", if errors == 0 { "OK" } else { "FAILED" });
    Ok(())
}

/// Streams a v2 file as v1 records (key = xxh3_64 of the key bytes) on stdout.
///
/// With `with_keys`, each record's size is key_len + value_size rather than the
/// value alone, so the v1 WSS tools (wss/) report what a cache holds per object --
/// its key and its value -- without knowing about keys at all.
fn v1view(path: &str, with_keys: bool) -> io::Result<()> {
    let mut out = BufWriter::with_capacity(8 << 20, io::stdout().lock());
    let mut rec = [0u8; V1_REC];
    let mut io_err: Option<io::Error> = None;
    let (header, consumed) = for_each_record(path, |fixed, key| {
        if io_err.is_some() { return }
        rec[0..9].copy_from_slice(&fixed[0..9]); // timestamp, command
        rec[9..17].copy_from_slice(&xxh3_64(key).to_le_bytes());
        let value_size = u32::from_le_bytes(fixed[10..14].try_into().unwrap());
        let size = if with_keys { value_size.saturating_add(key.len() as u32) } else { value_size };
        rec[17..21].copy_from_slice(&size.to_le_bytes());
        rec[21..25].copy_from_slice(&fixed[14..18]); // ttl
        if let Err(err) = out.write_all(&rec) { io_err = Some(err) }
    })?;
    if let Some(err) = io_err { return Err(err) }
    out.flush()?;
    if consumed != header.body_bytes {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof,
            format!("read {consumed} body bytes, header says {}", header.body_bytes)));
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(|s| s.as_str()) {
        Some("convert") => convert(&parse_opts(&args[1..])),
        Some("meta") => convert_meta(&parse_meta_opts(&args[1..])),
        Some("verify") if args.len() == 2 => verify(&args[1]),
        Some("v1view") => match &args[1..] {
            [path] => v1view(path, false),
            [flag, path] if flag == "--with-keys" => v1view(path, true),
            _ => usage(),
        },
        _ => usage(),
    };
    if let Err(e) = result {
        // A closed pipe is how `v1view | head` ends; not an error worth reporting.
        if e.kind() == io::ErrorKind::BrokenPipe { return }
        eprintln!("error: {e}");
        std::process::exit(1)
    }
}

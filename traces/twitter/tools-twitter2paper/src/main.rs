//! twitter2paper: convert Twitter twemcache CSV traces (zstd) into the
//! paper-benchmark 25-byte binary access format.
//!
//! Record layout (little endian, 25 bytes):
//!   u64 timestamp | u8 command (0=get,1=set) | u64 key | u32 value_size | u32 ttl (0=None)
//!
//! Pass 1 streams the CSV and builds per-key {id, max value size, max ttl}.
//! Pass 2 streams it again and emits one GET record per kept get request, carrying
//! the key's max value size and max ttl over the whole trace (zero-size gets included).

use std::{
    collections::HashMap,
    fs::File,
    hash::{BuildHasherDefault, Hasher},
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    process::{Child, ChildStdout, Command, Stdio},
    time::Instant,
};

use xxhash_rust::xxh3::xxh3_64;

const REC: usize = 25;
const PROGRESS_EVERY: u64 = 50_000_000;

/// Keys in the map are already xxh3 hashes, so hashing them again is wasted work.
#[derive(Default)]
struct IdHasher(u64);
impl Hasher for IdHasher {
    fn finish(&self) -> u64 { self.0 }
    fn write(&mut self, _b: &[u8]) { panic!("IdHasher only supports u64 keys") }
    fn write_u64(&mut self, n: u64) { self.0 = n; }
}
type Map = HashMap<u64, Entry, BuildHasherDefault<IdHasher>>;

#[derive(Clone, Copy)]
struct Entry { id: u64, max_vsize: u32, max_ttl: u32 }

#[derive(Clone, Copy, PartialEq, Debug)]
enum KeyMode { Sequential, Hash }
#[derive(Clone, Copy, PartialEq, Debug)]
enum ZeroPolicy { Raw, PostMax }

struct Opts {
    input: String,
    output: String,
    key_mode: KeyMode,
    zero_policy: ZeroPolicy,
    ts_scale: u64,
    keep_ops: Vec<Vec<u8>>,
    limit: u64,
}

fn usage() -> ! {
    eprintln!(
"usage:
  twitter2paper convert --input <trace.zst> --output <trace.bin> [options]
      --key-mode hash|sequential   u64 key = xxh3_64 hash of the raw trace key (default) or first-seen sequential id
      --zero-policy post-max|raw   'post-max' (default): keep zero-size gets, giving them the key's max size;
                                   only drop gets whose key never has a nonzero size anywhere.
                                   'raw': drop every get whose own value size is 0
      --ts-scale N                 multiply trace timestamps (seconds) by N (default 1000 -> ms)
      --keep-ops a,b               ops emitted as GET (default: get,gets)
      --limit N                    stop each pass after N input lines (testing)
  twitter2paper verify <trace.bin>");
    std::process::exit(2)
}

fn parse_opts(args: &[String]) -> Opts {
    let mut o = Opts {
        input: String::new(), output: String::new(),
        key_mode: KeyMode::Hash, zero_policy: ZeroPolicy::PostMax,
        ts_scale: 1000, keep_ops: vec![b"get".to_vec(), b"gets".to_vec()], limit: 0,
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let val = |i: &mut usize| -> String { *i += 1; args.get(*i).cloned().unwrap_or_else(|| usage()) };
        match a {
            "--input" => o.input = val(&mut i),
            "--output" => o.output = val(&mut i),
            "--key-mode" => o.key_mode = match val(&mut i).as_str() {
                "sequential" => KeyMode::Sequential, "hash" => KeyMode::Hash, _ => usage() },
            "--zero-policy" => o.zero_policy = match val(&mut i).as_str() {
                "raw" => ZeroPolicy::Raw, "post-max" => ZeroPolicy::PostMax, _ => usage() },
            "--ts-scale" => o.ts_scale = val(&mut i).parse().unwrap_or_else(|_| usage()),
            "--keep-ops" => o.keep_ops = val(&mut i).split(',').map(|s| s.as_bytes().to_vec()).collect(),
            "--limit" => o.limit = val(&mut i).parse().unwrap_or_else(|_| usage()),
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

struct Rec<'a> { ts: u64, key: &'a [u8], vsize: u32, op: &'a [u8], ttl: u32 }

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
    let (key, _ksize) = rsplit_comma(rest)?;
    if key.is_empty() || op.is_empty() { return None }
    Some(Rec { ts, key, vsize: atou32_clamp(vsize), op, ttl: atou32_clamp(ttl) })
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
    eprintln!("input={} output={} key_mode={:?} zero_policy={:?} ts_scale={} keep_ops={:?} limit={}",
        o.input, o.output, o.key_mode, o.zero_policy, o.ts_scale,
        o.keep_ops.iter().map(|v| String::from_utf8_lossy(v).into_owned()).collect::<Vec<_>>(), o.limit);

    // ---- pass 1: per-key max value size / max ttl, first-seen ids ----
    let mut map: Map = Map::default();
    let mut next_id: u64 = 1;
    let mut ops: HashMap<Vec<u8>, u64> = HashMap::new();
    let mut max_vsize_seen = 0u32;
    let mut max_ttl_seen = 0u32;
    let (lines1, bad1) = for_each_line(&o.input, o.limit, "pass1", |r| {
        *ops.entry(r.op.to_vec()).or_insert(0) += 1;
        max_vsize_seen = max_vsize_seen.max(r.vsize);
        max_ttl_seen = max_ttl_seen.max(r.ttl);
        let h = xxh3_64(r.key);
        let e = map.entry(h).or_insert_with(|| { let id = next_id; next_id += 1; Entry { id, max_vsize: 0, max_ttl: 0 } });
        if r.vsize > e.max_vsize { e.max_vsize = r.vsize }
        if r.ttl > e.max_ttl { e.max_ttl = r.ttl }
    })?;
    let unique_keys = map.len() as u64;
    let keys_with_size = map.values().filter(|e| e.max_vsize > 0).count() as u64;
    let keys_with_ttl = map.values().filter(|e| e.max_ttl > 0).count() as u64;
    eprintln!("[pass1] done: {lines1} lines, {unique_keys} unique keys, {:.0}s", t0.elapsed().as_secs_f64());

    // ---- pass 2: emit gets ----
    let t1 = Instant::now();
    let mut out = BufWriter::with_capacity(8 << 20, File::create(&o.output)?);
    let mut written = 0u64;
    let mut dropped_zero = 0u64;
    let mut skipped_ops = 0u64;
    let mut ts_violations = 0u64;
    let mut prev_ts = 0u64;
    let mut first_ts: Option<u64> = None;
    let mut written_no_ttl = 0u64;
    let mut io_err: Option<io::Error> = None;
    let mut rec = [0u8; REC];
    let (lines2, bad2) = for_each_line(&o.input, o.limit, "pass2", |r| {
        if io_err.is_some() { return }
        if !o.keep_ops.iter().any(|k| k.as_slice() == r.op) { skipped_ops += 1; return }
        let h = xxh3_64(r.key);
        let e = match map.get(&h) { Some(e) => *e, None => return };
        let drop = match o.zero_policy { ZeroPolicy::Raw => r.vsize == 0, ZeroPolicy::PostMax => e.max_vsize == 0 };
        if drop { dropped_zero += 1; return }
        let mut ts = r.ts.saturating_mul(o.ts_scale);
        if first_ts.is_none() { first_ts = Some(ts) }
        if ts < prev_ts { ts_violations += 1; ts = prev_ts }
        prev_ts = ts;
        let key = match o.key_mode { KeyMode::Sequential => e.id, KeyMode::Hash => h };
        rec[0..8].copy_from_slice(&ts.to_le_bytes());
        rec[8] = 0; // GET
        rec[9..17].copy_from_slice(&key.to_le_bytes());
        rec[17..21].copy_from_slice(&e.max_vsize.to_le_bytes());
        rec[21..25].copy_from_slice(&e.max_ttl.to_le_bytes());
        if e.max_ttl == 0 { written_no_ttl += 1 }
        if let Err(err) = out.write_all(&rec) { io_err = Some(err); return }
        written += 1;
    })?;
    if let Some(err) = io_err { return Err(err) }
    out.flush()?;
    if lines2 != lines1 {
        eprintln!("WARNING: pass1 read {lines1} lines but pass2 read {lines2}");
    }

    let mut op_list: Vec<_> = ops.iter().map(|(k, v)| (String::from_utf8_lossy(k).into_owned(), *v)).collect();
    op_list.sort_by(|a, b| b.1.cmp(&a.1));
    let span_ms = prev_ts.saturating_sub(first_ts.unwrap_or(0));
    println!("== twitter2paper summary ==");
    println!("input:               {}", o.input);
    println!("output:              {}", o.output);
    println!("key_mode:            {:?}", o.key_mode);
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
    println!("skipped_non_get_ops: {skipped_ops}");
    println!("dropped_zero_gets:   {dropped_zero}");
    println!("ts_order_violations: {ts_violations} (clamped to previous timestamp)");
    println!("records_written:     {written}");
    println!("records_ttl_none:    {written_no_ttl}");
    println!("output_bytes:        {}", written * REC as u64);
    println!("trace_span:          {} scaled units ({:.2} days if ms)", span_ms, span_ms as f64 / 86_400_000.0);
    println!("pass1_secs:          {:.0}", (t1 - t0).as_secs_f64());
    println!("pass2_secs:          {:.0}", t1.elapsed().as_secs_f64());
    Ok(())
}

fn verify(path: &str) -> io::Result<()> {
    let f = File::open(path)?;
    let size = f.metadata()?.len();
    let mut r = BufReader::with_capacity(16 << 20, f);
    println!("file: {path}\nbytes: {size}\nrecords: {} (remainder {} bytes)", size / REC as u64, size % REC as u64);
    if size % REC as u64 != 0 { println!("ERROR: size is not a multiple of {REC}") }
    let mut rec = [0u8; REC];
    let (mut n, mut gets, mut sets, mut badcmd, mut ts_bad, mut prev_ts) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut first_ts, mut min_v, mut max_v, mut sum_v, mut ttl0, mut max_ttl, mut max_key) = (None, u32::MAX, 0u32, 0u128, 0u64, 0u32, 0u64);
    loop {
        match r.read_exact(&mut rec) { Ok(()) => {}, Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break, Err(e) => return Err(e) }
        let ts = u64::from_le_bytes(rec[0..8].try_into().unwrap());
        let cmd = rec[8];
        let key = u64::from_le_bytes(rec[9..17].try_into().unwrap());
        let v = u32::from_le_bytes(rec[17..21].try_into().unwrap());
        let ttl = u32::from_le_bytes(rec[21..25].try_into().unwrap());
        if n < 5 { println!("rec[{n}]: ts={ts} cmd={cmd} key={key} vsize={v} ttl={ttl}") }
        n += 1;
        match cmd { 0 => gets += 1, 1 => sets += 1, _ => badcmd += 1 }
        if first_ts.is_none() { first_ts = Some(ts) }
        if ts < prev_ts { ts_bad += 1 }
        prev_ts = ts;
        min_v = min_v.min(v); max_v = max_v.max(v); sum_v += v as u128;
        if ttl == 0 { ttl0 += 1 }
        max_ttl = max_ttl.max(ttl); max_key = max_key.max(key);
    }
    let span = prev_ts.saturating_sub(first_ts.unwrap_or(0));
    println!("gets: {gets}\nsets: {sets}\nbad_cmd_bytes: {badcmd}\nts_order_violations: {ts_bad}");
    println!("first_ts: {}\nlast_ts: {prev_ts}\nspan: {span} ({:.2} days if ms)", first_ts.unwrap_or(0), span as f64 / 86_400_000.0);
    println!("value_size: min={} max={max_v} mean={:.1}", if n > 0 { min_v } else { 0 }, if n > 0 { sum_v as f64 / n as f64 } else { 0.0 });
    println!("ttl: zero(None)={ttl0} max={max_ttl}\nmax_key: {max_key}");
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(|s| s.as_str()) {
        Some("convert") => convert(&parse_opts(&args[1..])),
        Some("verify") if args.len() == 2 => verify(&args[1]),
        _ => usage(),
    };
    if let Err(e) = result { eprintln!("error: {e}"); std::process::exit(1) }
}

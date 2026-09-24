//! sampleverify: a sampled, independently written check of a twitter2paper
//! `--zero-policy post-max` conversion, for traces too large to check every key.
//!
//! Follows every key whose xxh3_64 has low byte 0x5A (1 in 256) through the
//! WHOLE raw trace and the WHOLE v2 .bin. For each sampled key it requires:
//!   * emitted records == raw get/gets count if the key ever has a nonzero size, else 0;
//!   * every emitted record's key bytes == the raw key bytes, exactly;
//!   * every emitted records size == the keys max size over ALL raw ops;
//!   * every emitted records ttl == the keys max ttl over all raw ops;
//!   * the ORDER-SENSITIVE fold of its emitted timestamps == the fold of its raw get
//!     timestamps x 1000 (so no record of that key was moved, lost, or duplicated).
//! For the whole .bin: every cmd byte is 0 (GET), timestamps never decrease, and the
//! header's record count, first/last timestamp, key-byte and body-byte totals match.
//!
//! Shares only the hash function with the converter (same crate); parsing, per-key
//! bookkeeping and the comparison are written separately.
use std::{collections::HashMap, fs::File, io::{self, BufRead, BufReader, Read}, process::{Command, Stdio}};
use xxhash_rust::xxh3::xxh3_64;

const TAG: u64 = 0x5A;
const FOLD0: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0000_0100_0000_01b3;
const HEADER_LEN: usize = 64;
const FIXED: usize = 18;

#[derive(Default)]
struct E { key: Vec<u8>, maxv: u32, maxt: u32, raw_gets: u64, fold_raw: u64, bin: u64, fold_bin: u64, bad_size: u64, bad_ttl: u64, bad_key: u64 }

fn fold(f: u64, ts: u64) -> u64 { (f ^ ts).wrapping_mul(PRIME) }

fn digits(b: &[u8]) -> Option<u64> {
    if b.is_empty() { return None }
    let mut v: u64 = 0;
    for &c in b { if !c.is_ascii_digit() { return None } v = v.checked_mul(10)?.checked_add((c - b'0') as u64)?; }
    Some(v)
}
fn clamp32(b: &[u8]) -> u32 { if b.first() == Some(&b'-') { return 0 } digits(b).map(|v| v.min(u32::MAX as u64) as u32).unwrap_or(0) }
fn le64(b: &[u8]) -> u64 { u64::from_le_bytes(b[..8].try_into().unwrap()) }
fn le32(b: &[u8]) -> u32 { u32::from_le_bytes(b[..4].try_into().unwrap()) }

fn main() -> io::Result<()> {
    let c = std::env::args().nth(1).expect("cluster number");
    let raw = format!("raw/cluster{c}.sort.zst");
    let binp = format!("cluster{c}.bin");
    let mut child = Command::new("zstd").args(["-dc", "-q", &raw]).stdout(Stdio::piped()).spawn()?;
    let mut rd = BufReader::with_capacity(32 << 20, child.stdout.take().unwrap());
    let mut m: HashMap<u64, E> = HashMap::new();
    let (mut lines, mut bad, mut gets_all, mut raw_collisions) = (0u64, 0u64, 0u64, 0u64);
    let mut buf = Vec::with_capacity(512);
    loop {
        buf.clear();
        if rd.read_until(b'\n', &mut buf)? == 0 { break }
        lines += 1;
        let mut l = &buf[..];
        while let Some((&x, r)) = l.split_last() { if x == b'\n' || x == b'\r' { l = r } else { break } }
        let Some(c1) = l.iter().position(|&x| x == b',') else { bad += 1; continue };
        let Some(ts) = digits(&l[..c1]) else { bad += 1; continue };
        let mut it = l[c1 + 1..].rsplitn(6, |&x| x == b',');
        let (Some(ttl), Some(op), Some(_cl), Some(vs), Some(_ks), Some(key)) = (it.next(), it.next(), it.next(), it.next(), it.next(), it.next()) else { bad += 1; continue };
        if key.is_empty() || op.is_empty() { bad += 1; continue }
        let is_get = op == b"get" || op == b"gets";
        if is_get { gets_all += 1 }
        let h = xxh3_64(key);
        if h & 0xFF != TAG { continue }
        let e = m.entry(h).or_insert_with(|| E { key: key.to_vec(), fold_raw: FOLD0, fold_bin: FOLD0, ..Default::default() });
        if e.key != key { raw_collisions += 1 }
        e.maxv = e.maxv.max(clamp32(vs));
        e.maxt = e.maxt.max(clamp32(ttl));
        if is_get { e.raw_gets += 1; e.fold_raw = fold(e.fold_raw, ts.saturating_mul(1000)); }
        if lines % 500_000_000 == 0 { eprintln!("[raw] {lines} lines, {} sampled keys", m.len()); }
    }
    if !child.wait()?.success() { eprintln!("zstd failed"); std::process::exit(2) }
    eprintln!("[raw] done: {lines} lines, {bad} unparsed, {gets_all} gets, {} sampled keys", m.len());

    let mut f = BufReader::with_capacity(64 << 20, File::open(&binp)?);
    let size = f.get_ref().metadata()?.len();
    let mut hdr = [0u8; HEADER_LEN];
    f.read_exact(&mut hdr)?;
    if &hdr[0..8] != b"PBTRACE2" || hdr[8] != 0xFF || hdr[9] != 2 || u16::from_le_bytes([hdr[10], hdr[11]]) as usize != HEADER_LEN {
        eprintln!("{binp} is not a v2 trace");
        std::process::exit(2)
    }
    let (h_records, h_first, h_last, h_keys, h_body) = (le64(&hdr[16..]), le64(&hdr[24..]), le64(&hdr[32..]), le64(&hdr[40..]), le64(&hdr[48..]));
    let mut fixed = [0u8; FIXED];
    let mut key = [0u8; 255];
    let (mut n, mut cmd_bad, mut ts_bad, mut prev, mut stray) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut first, mut key_bytes, mut body) = (None, 0u64, 0u64);
    loop {
        match f.read_exact(&mut fixed) { Ok(()) => {}, Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break, Err(e) => return Err(e) }
        let klen = fixed[9] as usize;
        f.read_exact(&mut key[..klen])?;
        n += 1;
        key_bytes += klen as u64;
        body += (FIXED + klen) as u64;
        let ts = le64(&fixed[0..]);
        if first.is_none() { first = Some(ts) }
        if fixed[8] != 0 { cmd_bad += 1 }
        if ts < prev { ts_bad += 1 }
        prev = ts;
        let h = xxh3_64(&key[..klen]);
        if h & 0xFF != TAG { continue }
        let v = le32(&fixed[10..]);
        let t = le32(&fixed[14..]);
        match m.get_mut(&h) {
            None => stray += 1,
            Some(e) => {
                e.bin += 1;
                e.fold_bin = fold(e.fold_bin, ts);
                if e.key.as_slice() != &key[..klen] { e.bad_key += 1 }
                if v != e.maxv { e.bad_size += 1 }
                if t != e.maxt { e.bad_ttl += 1 }
            }
        }
        if n % 500_000_000 == 0 { eprintln!("[bin] {n} records"); }
    }
    let header_ok = h_records == n && (n == 0 || first == Some(h_first)) && h_last == prev
        && h_keys == key_bytes && h_body == body && size == HEADER_LEN as u64 + h_body;
    let (mut keys_emitting, mut recs_checked, mut count_bad, mut order_bad, mut size_bad, mut ttl_bad, mut key_bad, mut zero_keys) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    for e in m.values() {
        let expect = if e.maxv > 0 { e.raw_gets } else { 0 };
        if e.maxv == 0 { zero_keys += 1 }
        if e.bin != expect { count_bad += 1 }
        if e.maxv > 0 && e.raw_gets > 0 { keys_emitting += 1; if e.fold_bin != e.fold_raw { order_bad += 1 } }
        recs_checked += e.bin;
        size_bad += e.bad_size; ttl_bad += e.bad_ttl; key_bad += e.bad_key;
    }
    println!("raw_lines:              {lines}");
    println!("raw_unparsed_lines:     {bad}");
    println!("raw_gets:               {gets_all}");
    println!("raw_hash_collisions:    {raw_collisions} (sampled raw keys sharing an xxh3 with another)");
    println!("bin_records:            {n}");
    println!("bin_header:             {}", if header_ok { "OK" } else { "MISMATCH" });
    println!("sampled_keys:           {} ({} never sized, {} emitting)", m.len(), zero_keys, keys_emitting);
    println!("sampled_records:        {recs_checked} ({:.3}% of the bin)", 100.0 * recs_checked as f64 / n.max(1) as f64);
    println!("keys_wrong_count:       {count_bad}");
    println!("keys_wrong_ts_sequence: {order_bad}");
    println!("records_wrong_key:      {key_bad}");
    println!("records_wrong_size:     {size_bad}");
    println!("records_wrong_ttl:      {ttl_bad}");
    println!("bin_keys_not_in_raw:    {stray}");
    println!("bin_cmd_not_get:        {cmd_bad}");
    println!("bin_ts_decreasing:      {ts_bad}");
    let ok = header_ok && raw_collisions == 0 && count_bad == 0 && order_bad == 0 && key_bad == 0
        && size_bad == 0 && ttl_bad == 0 && stray == 0 && cmd_bad == 0 && ts_bad == 0;
    println!("RESULT cluster{c} {}", if ok { "PASS" } else { "FAIL" });
    Ok(())
}

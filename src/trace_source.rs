/*
 * Copyright (c) Kia Shakiba
 *
 * This source code is licensed under the GNU AGPLv3 license found in the
 * LICENSE file in the root directory of this source tree.
 */

//! Where the benchmark's access stream comes from: a local file, stdin, or a
//! TCP socket.
//!
//! ## Why streaming a trace is cheap
//!
//! A trace record is **25 bytes** (`Access::chunk_size()`), and the object's
//! value bytes are *not* in the trace at all — `Access::from_chunk`
//! synthesizes them locally from the record's `value_size` field, by
//! borrowing one shared all-zero buffer (`access::zero_value`). So the
//! network carries only the record stream, never the ~16 KB objects, and
//! decoding a record allocates nothing for them either.
//!
//! At this benchmark's measured throughput (~120K accesses/sec against a
//! hybrid cache) that is **~3 MB/s, about 23 Mbit/s**. Even a 100 Mbit link
//! has 4x the headroom needed, and the run stays bound by the cache rather
//! than the wire: cluster12's 2.65B records take ~6 hours to replay
//! regardless of how fast they arrive.
//!
//! That is the whole reason this is worth doing — a 66 GB trace that will not
//! fit on local disk still only needs a few MB/s to replay from wherever it
//! does fit.
//!
//! ## Backpressure is already handled
//!
//! `main` feeds clients through a `bounded(clients)` channel, so the reader
//! blocks as soon as the clients fall behind. On a socket that block
//! propagates as TCP flow control and the sender simply stalls — there is no
//! unbounded buffer anywhere on the path, and a fast link cannot outrun the
//! cache into an OOM.
//!
//! ## What a stream cannot do
//!
//! A file reader can `seek`; a socket cannot. Two things depend on that and
//! are therefore unavailable when streaming:
//!
//! - **The record count.** `BinaryReader::size()` stats the file. A stream
//!   has no length, so `--trace-records` supplies it. This is not cosmetic:
//!   the count pre-sizes `Stats`' latency buffers, and undersizing them has
//!   already caused a real allocation-failure abort on a `-c 4` run (see
//!   `Stats::with_capacity`). Without the hint the run still works, but
//!   progress has no ETA and the buffers grow by doubling.
//! - **`--native-time`**, which reads the first and last records to compute
//!   the trace timespan. Rejected up front rather than half-working.

//!
//! ## Two record formats
//!
//! A v1 trace is bare 25-byte records whose key is a u64. A v2 trace (the
//! Twitter set's format since the real keys were restored) starts with a
//! 64-byte header and carries each request's real key bytes, so its records
//! are `18 + key_len` bytes. Every source detects which it has from the first
//! bytes -- a v2 header's byte 8 is 0xFF, never a valid v1 command byte -- and
//! decodes accordingly; nothing on the command line changes.
use std::fs::File;
use std::io::{self, Read, BufReader, Cursor, Seek, SeekFrom};
use std::net::{TcpStream, TcpListener};
use std::path::{Path, PathBuf};
use std::thread;

use crossbeam_channel::{bounded, Receiver};

use kwik::file::{
    FileReader,
    binary::{BinaryReader, SizedChunk, ReadChunk},
};

use crate::access::{Access, V2Header, V2_FIXED_LEN, V2_HEADER_LEN};

/// Read-ahead for a v2 file. The v1 file path gets the same from
/// `BinaryReader`; a page-cache read never stalls the way a socket does, so
/// neither needs the prefetch thread.
const FILE_BUFFER_BYTES: usize = 1 << 20;

/// Bytes buffered ahead of the decoder. Large enough that a socket read
/// amortizes over ~2600 records rather than costing a syscall each.
const STREAM_BUFFER_BYTES: usize = 256 * 1024;

/// Records held in flight between the network reader thread and the replay
/// loop. At the measured consumption rate (~58K records/sec on this box) this
/// is roughly 4 seconds of buffer, which is what absorbs a network stall
/// without the replay loop ever noticing.
///
/// Sized in records rather than bytes because that is the unit that matters:
/// what must not happen is the feed loop running dry. An `Access` is ~72 B
/// plus its key's heap bytes (~40 B for the Twitter set), so 256K records is
/// ~30 MB -- still small next to a multi-GB cache, but it is node-0 memory in
/// an in-process run, so it shows in per-node residency.
const PREFETCH_RECORDS: usize = 256 * 1024;

/// CRC-32 (IEEE, the zlib/gzip polynomial) over every trace byte received.
///
/// TCP's checksum is 16 bits. Over a 66 GB trace that is weak enough that an
/// undetected corruption is a real possibility rather than a theoretical one,
/// and a silently corrupted trace produces a plausible-looking miss ratio
/// with nothing to indicate it is wrong. This is an end-to-end check the
/// sender can reproduce with stock tooling:
///
/// ```text
/// python3 -c "import zlib,sys; c=0
/// f=open('/traces/cluster12.bin','rb')
/// while (b:=f.read(1<<20)): c=zlib.crc32(b,c)
/// print(f'{c:08x}')"
/// ```
///
/// rdx: slice-by-8 -- eight 256-entry tables, 8 bytes per step with independent
/// lookups. The original one-table, one-byte-per-step loop (a serial chain of
/// dependent lookups) was sized for ~120K records/sec; at the ~5M records/sec a
/// small-object replay now reaches it was half of the reader thread's time
/// (profiled on cluster7, 34.6 B records) and starved the clients. Same CRC.
struct Crc32 {
    tables: [[u32; 256]; 8],
    value: u32,
}

impl Crc32 {
    fn new() -> Self {
        let mut table = [0u32; 256];

        for (i, entry) in table.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *entry = c;
        }

        let mut tables = [[0u32; 256]; 8];
        tables[0] = table;

        for k in 1..8 {
            for i in 0..256 {
                let prev = tables[k - 1][i];
                tables[k][i] = (prev >> 8) ^ table[(prev & 0xFF) as usize];
            }
        }

        Crc32 { tables, value: 0xFFFF_FFFF }
    }

    fn update(&mut self, bytes: &[u8]) {
        let t = &self.tables;
        let mut c = self.value;
        let mut chunks = bytes.chunks_exact(8);

        for ch in &mut chunks {
            let lo = u32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]) ^ c;
            let hi = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]);

            c = t[7][(lo & 0xFF) as usize]
                ^ t[6][((lo >> 8) & 0xFF) as usize]
                ^ t[5][((lo >> 16) & 0xFF) as usize]
                ^ t[4][(lo >> 24) as usize]
                ^ t[3][(hi & 0xFF) as usize]
                ^ t[2][((hi >> 8) & 0xFF) as usize]
                ^ t[1][((hi >> 16) & 0xFF) as usize]
                ^ t[0][(hi >> 24) as usize];
        }

        for &b in chunks.remainder() {
            c = t[0][((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
        }

        self.value = c;
    }

    fn finish(&self) -> u32 {
        self.value ^ 0xFFFF_FFFF
    }
}

/// ioc: reset to the empty message (an I/O thread reuses one `Crc32`, tables and all, for every block).
impl Crc32 {
    fn reset(&mut self) {
        self.value = 0xFFFF_FFFF;
    }
}

/// ioc: zlib's crc32_combine for the IEEE CRC above: `crc32(A ++ B)` from `crc32(A)`, `crc32(B)` and `len(B)`.
/// `multmodp` multiplies two polynomials mod P (reflected); `X2N[k]` = x^(2^k) mod P.
const CRC_POLY: u32 = 0xEDB8_8320;

fn crc_multmodp(a: u32, mut b: u32) -> u32 {
    let mut m: u32 = 1 << 31;
    let mut p: u32 = 0;
    loop {
        if a & m != 0 {
            p ^= b;
            if a & (m - 1) == 0 {
                break;
            }
        }
        m >>= 1;
        b = if b & 1 != 0 { (b >> 1) ^ CRC_POLY } else { b >> 1 };
    }
    p
}

fn crc_x2n_table() -> [u32; 32] {
    let mut t = [0u32; 32];
    let mut p: u32 = 1 << 30; // x^1
    t[0] = p;
    for e in t.iter_mut().skip(1) {
        p = crc_multmodp(p, p);
        *e = p;
    }
    t
}

fn crc32_combine(x2n: &[u32; 32], crc1: u32, crc2: u32, len2: u64) -> u32 {
    // x^(8*len2) mod P
    let mut n = len2;
    let mut k: usize = 3;
    let mut p: u32 = 1 << 31; // x^0
    while n != 0 {
        if n & 1 != 0 {
            p = crc_multmodp(x2n[k & 31], p);
        }
        n >>= 1;
        k += 1;
    }
    crc_multmodp(p, crc1) ^ crc2
}

/// Where to read the access stream from.
pub enum TraceSource {
    /// A local trace file — the original behavior, still the default.
    Path(PathBuf),
    /// Standard input. Pairs with anything that can write the trace to a
    /// pipe, which is the recommended way to do this:
    ///
    /// ```text
    /// ssh host 'cat /traces/cluster12.bin' | paper-benchmark --trace-stdin ...
    /// ```
    ///
    /// ssh supplies transport, auth, and (via the pipe) backpressure, so
    /// nothing here has to. Add `-C`, or pipe through `zstd`, if the link is
    /// slower than ~25 Mbit/s.
    Stdin,
    /// Connect out to `host:port` and read the raw record stream, for a
    /// sender like `nc -l -p 9999 < trace.bin` or `socat`.
    Tcp(String),
    /// Bind `addr` and accept one inbound connection, so the machine holding
    /// the trace pushes to this one:
    ///
    /// ```text
    /// # here
    /// paper-benchmark --trace-listen 0.0.0.0:9999 --trace-records N ...
    /// # on the machine with the trace
    /// cat /traces/cluster12.bin | nc benchmark-host 9999
    /// ```
    ///
    /// Usually the easier direction: only this side needs an open port, and
    /// the trace never has to be reachable from here.
    Listen(String),
}

impl TraceSource {
    /// Opens the source and returns an iterator over its accesses.
    ///
    /// `records` is the caller's record-count hint (`--trace-records`), used
    /// only for the streaming variants; a file knows its own length.
    /// Returns the iterator plus the record count if it is known.
    pub fn open(
        &self,
        records: Option<u64>,
        limit: Option<u64>,
    ) -> io::Result<(Box<dyn Iterator<Item = Access>>, Option<u64>)> {
        let (iter, known): (Box<dyn Iterator<Item = Access>>, Option<u64>) = match self {
            TraceSource::Path(path) => {
                let info = trace_info(path)?;

                match info.format {
                    TraceFormat::V1 => {
                        let reader = BinaryReader::<Access>::from_path(path)?;
                        (Box::new(reader.into_iter()), Some(info.records))
                    },

                    TraceFormat::V2 => {
                        let mut reader = BufReader::with_capacity(FILE_BUFFER_BYTES, File::open(path)?);
                        let mut header = [0u8; V2_HEADER_LEN];
                        reader.read_exact(&mut header)?; // `trace_info` already checked it

                        (Box::new(V2Iter::new(reader, &header, Some(info.records))), Some(info.records))
                    },
                }
            },

            // Both streaming variants below hand their decoder to
            // `prefetch`, which moves the blocking socket/pipe read onto its
            // own thread. Without it the read sits on the same thread as the
            // replay loop, so every network stall -- a retransmit, a
            // scheduling delay on the sender, a momentary bandwidth dip --
            // propagates straight into the client feed and pauses the
            // benchmark. That is not a throughput problem (the wire needs
            // only ~1.4 MB/s) but a jitter one, and jitter demonstrably
            // moves the measured miss ratio on this crate: a co-located
            // producer competing for CPU shifted uniform_baseline from
            // ~0.558 to ~0.60-0.64 purely by changing how evenly accesses
            // arrived. A file source needs none of this -- page-cache reads
            // do not stall in the same way -- so it is left alone.
            TraceSource::Stdin => (
                // Unlocked `io::stdin()` rather than `.lock()`: `StdinLock`
                // is not `Send`, so it cannot move to the prefetch thread.
                // The per-read mutex it avoids was measured to make no
                // difference anyway (locking stdin left uniform_baseline at
                // 0.601-0.602, unchanged), and with the read now on its own
                // thread that cost is off the replay path entirely.
                prefetch(StreamDecoder::new(BufReader::with_capacity(
                    STREAM_BUFFER_BYTES,
                    io::stdin(),
                ))),
                records,
            ),

            TraceSource::Tcp(addr) => {
                let stream = TcpStream::connect(addr)?;
                // Nagle would batch our (nonexistent) writes; we only read,
                // but disabling it keeps the sender's small final flush from
                // stalling at the end of the trace.
                let _ = stream.set_nodelay(true);
                (
                    prefetch(StreamDecoder::new(BufReader::with_capacity(
                        STREAM_BUFFER_BYTES,
                        stream,
                    ))),
                    records,
                )
            },

            TraceSource::Listen(addr) => {
                let listener = TcpListener::bind(addr)?;
                println!("Waiting for a trace sender on {addr} ...");

                let (stream, peer) = listener.accept()?;
                let _ = stream.set_nodelay(true);
                println!("Trace sender connected from {peer}");

                (
                    prefetch(StreamDecoder::new(BufReader::with_capacity(
                        STREAM_BUFFER_BYTES,
                        stream,
                    ))),
                    records,
                )
            },
        };

        match limit {
            Some(n) => Ok((Box::new(iter.take(n as usize)), Some(known.map_or(n, |k| k.min(n))))),
            None => Ok((iter, known)),
        }
    }

    /// Whether this source supports the seeks `--native-time` needs.
    pub fn is_seekable(&self) -> bool {
        matches!(self, TraceSource::Path(_))
    }

    pub fn describe(&self) -> String {
        match self {
            TraceSource::Path(p) => format!("file {}", p.display()),
            TraceSource::Stdin => "stdin".to_string(),
            TraceSource::Tcp(addr) => format!("tcp {addr}"),
            TraceSource::Listen(addr) => format!("tcp listen {addr}"),
        }
    }
}

/// Decodes a byte stream into fixed-size `Access` records.
///
/// `read_exact` is what makes this correct over TCP: a socket read may return
/// fewer bytes than asked for at any time, so decoding whatever a single
/// `read` happened to deliver would tear records apart and desynchronize the
/// stream permanently. `read_exact` loops until the full 25 bytes arrive.
///
/// Ends cleanly at EOF. A *partial* record at EOF (`UnexpectedEof` after some
/// bytes) means the sender died mid-record or the trace is truncated: that is
/// reported and the iteration stops, rather than being silently treated as a
/// normal end of stream.
struct ChunkIter<R: Read> {
    reader: R,
    buf: [u8; 32],
    done: bool,
    decoded: u64,
    crc: Crc32,
}

impl<R: Read> ChunkIter<R> {
    fn new(reader: R) -> Self {
        assert!(Access::chunk_size() <= 32, "record larger than the decode buffer");

        ChunkIter {
            reader,
            buf: [0u8; 32],
            done: false,
            decoded: 0,
            crc: Crc32::new(),
        }
    }
}

impl<R: Read> Iterator for ChunkIter<R> {
    type Item = Access;

    fn next(&mut self) -> Option<Access> {
        if self.done {
            return None;
        }

        let size = Access::chunk_size();

        match self.reader.read_exact(&mut self.buf[..size]) {
            Ok(()) => {},

            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                // Clean EOF on a record boundary is the normal end of a
                // trace and needs no comment. `read_exact` cannot tell us
                // how many bytes it consumed, so a torn tail is
                // indistinguishable here -- the record count printed at the
                // end of the run is what surfaces a short stream.
                self.done = true;
                self.report_integrity();
                return None;
            },

            Err(err) => {
                eprintln!(
                    "\ntrace stream failed after {} records: {err}",
                    self.decoded,
                );
                self.done = true;
                self.report_integrity();
                return None;
            },
        }

        self.crc.update(&self.buf[..size]);

        match Access::from_chunk(&self.buf[..size]) {
            Ok(access) => {
                self.decoded += 1;
                Some(access)
            },

            // The command byte must be 0 or 1, so this fires on any
            // corruption or byte-misalignment that lands there -- a cheap,
            // always-on structural check that catches a desynchronized
            // stream immediately instead of letting it replay garbage keys.
            Err(err) => {
                eprintln!(
                    "\nCORRUPT trace record at index {}: {err} -- stopping. \
                     Raw bytes: {:02x?}",
                    self.decoded, &self.buf[..size],
                );
                self.done = true;
                self.report_integrity();
                None
            },
        }
    }
}

impl<R: Read> ChunkIter<R> {
    /// Printed once when the stream ends, for comparison against the same
    /// CRC computed over the source file -- see `Crc32`'s doc comment for
    /// the one-liner that produces it.
    fn report_integrity(&self) {
        println!(
            "\nTrace stream integrity: {} records, crc32={:08x}",
            self.decoded,
            self.crc.finish(),
        );
    }
}

/// Moves a blocking record decoder onto its own thread, handing records to
/// the caller through a bounded channel.
///
/// The channel bound is what makes this safe in both directions: the reader
/// thread blocks once `PREFETCH_RECORDS` are queued, so a fast link cannot
/// run ahead into unbounded memory (that backpressure reaches the sender as
/// TCP flow control), while the replay loop keeps draining a full queue
/// through any stall shorter than the buffer depth.
///
/// The thread is detached. When the replay loop stops early -- `--trace-limit`
/// -- the receiver drops, the channel disconnects, and the reader's next send
/// fails and ends the thread.
fn prefetch<I>(iter: I) -> Box<dyn Iterator<Item = Access>>
where
    I: Iterator<Item = Access> + Send + 'static,
{
    let (tx, rx): (_, Receiver<Access>) = bounded(PREFETCH_RECORDS);

    thread::spawn(move || {
        for access in iter {
            if tx.send(access).is_err() {
                // Replay loop went away (e.g. --trace-limit reached).
                break;
            }
        }
    });

    Box::new(rx.into_iter())
}

/// Which record format a trace holds. See the module doc.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TraceFormat {
    V1,
    V2,
}

/// What a trace file says about itself without being read through: its
/// format, record count, and first and last timestamps. A v2 file keeps these
/// in its header; a v1 file's count comes from its size, and its timestamps
/// from its first and last 25-byte records.
pub struct TraceInfo {
    pub format: TraceFormat,
    pub records: u64,
    pub first_ts: u64,
    pub last_ts: u64,
}

pub fn trace_info<P: AsRef<Path>>(path: P) -> io::Result<TraceInfo> {
    let mut file = File::open(path.as_ref())?;
    let size = file.metadata()?.len();

    let mut prefix = [0u8; V2_HEADER_LEN];
    let got = read_up_to(&mut file, &mut prefix)?;

    if V2Header::is_v2(&prefix[..got]) {
        if got < V2_HEADER_LEN {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "v2 trace is shorter than its header"));
        }

        let header = V2Header::decode(&prefix)?;
        let expected = V2_HEADER_LEN as u64 + header.body_bytes;

        // A header whose counts disagree with the file is a conversion that
        // died or is still running (the converter writes the header last).
        if size != expected {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!(
                "v2 trace is {size} bytes but its header describes {expected} -- truncated, or still being written?",
            )));
        }

        return Ok(TraceInfo {
            format: TraceFormat::V2,
            records: header.records,
            first_ts: header.first_ts,
            last_ts: header.last_ts,
        });
    }

    let record = Access::chunk_size() as u64;
    let records = size / record;

    let mut ts_at = |index: u64| -> io::Result<u64> {
        let mut ts = [0u8; 8];
        file.seek(SeekFrom::Start(index * record))?;
        file.read_exact(&mut ts)?;
        Ok(u64::from_le_bytes(ts))
    };

    let (first_ts, last_ts) = if records == 0 {
        (0, 0)
    } else {
        (ts_at(0)?, ts_at(records - 1)?)
    };

    Ok(TraceInfo { format: TraceFormat::V1, records, first_ts, last_ts })
}

/// Reads until `buf` is full or the stream ends, and returns how many bytes
/// arrived. Unlike `read_exact`, a short stream is not an error: that is how
/// an empty or tiny v1 trace looks before its first record is decoded.
fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;

    while got < buf.len() {
        match reader.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {},
            Err(err) => return Err(err),
        }
    }

    Ok(got)
}

/// Decodes a stream that may hold either format, deciding which from its first
/// bytes. The decision is made on the first `next()`, so the blocking read it
/// needs happens on the prefetch thread like every other read of the stream.
enum StreamDecoder<R: Read> {
    Undetected(Option<R>),
    V1(ChunkIter<io::Chain<Cursor<Vec<u8>>, R>>),
    V2(V2Iter<R>),
    Done,
}

impl<R: Read> StreamDecoder<R> {
    fn new(reader: R) -> Self {
        StreamDecoder::Undetected(Some(reader))
    }

    fn detect(mut reader: R) -> Self {
        let mut prefix = vec![0u8; V2_HEADER_LEN];

        // Nine bytes decide it: the magic and the byte a v1 record keeps its
        // command in. Any real v1 trace is longer than that.
        let got = match read_up_to(&mut reader, &mut prefix[..9]) {
            Ok(got) => got,
            Err(err) => {
                eprintln!("\ntrace stream failed before its first record: {err}");
                return StreamDecoder::Done;
            },
        };

        if !V2Header::is_v2(&prefix[..got]) {
            // v1: hand the bytes already read back to the decoder, in front
            // of the rest of the stream.
            prefix.truncate(got);
            return StreamDecoder::V1(ChunkIter::new(Cursor::new(prefix).chain(reader)));
        }

        if let Err(err) = reader.read_exact(&mut prefix[9..]) {
            eprintln!("\ntrace stream ended inside its v2 header: {err}");
            return StreamDecoder::Done;
        }

        let header: [u8; V2_HEADER_LEN] = prefix[..].try_into().unwrap();

        match V2Header::decode(&header) {
            Ok(decoded) => StreamDecoder::V2(V2Iter::new(reader, &header, Some(decoded.records))),
            Err(err) => {
                eprintln!("\ntrace stream has a bad v2 header: {err}");
                StreamDecoder::Done
            },
        }
    }
}

impl<R: Read> Iterator for StreamDecoder<R> {
    type Item = Access;

    fn next(&mut self) -> Option<Access> {
        loop {
            match self {
                StreamDecoder::Undetected(reader) => {
                    let reader = reader.take().expect("a stream is detected once");
                    *self = Self::detect(reader);
                },

                StreamDecoder::V1(iter) => return iter.next(),
                StreamDecoder::V2(iter) => return iter.next(),
                StreamDecoder::Done => return None,
            }
        }
    }
}

/// Decodes v2 records -- an 18-byte fixed part, then `key_len` key bytes --
/// from a reader positioned just past the header.
///
/// Each key is decoded into its own `String` here, off the timed path; see
/// `Access::key`. The CRC is seeded with the header so that it covers the
/// whole file, matching `Crc32`'s one-liner, and the record count is checked
/// against the header's when the stream ends.
/// raw (bp-promoload): the replay loop's whole job under PAPER_BENCH_RAW=1. Frames the v2 records of `path` (18
/// fixed bytes + the key, length in fixed byte 9) into raw batches of `batch` records, hands each to `send`, and keeps
/// the same CRC as `V2Iter` (header, then every record's bytes in file order) -- decoding is the clients' job.
/// Stops after `limit` records if given. Prints the same "Trace stream integrity" line. `Ok(None)` for a v1 file.
/// rah (bp-promoload): PAPER_BENCH_READAHEAD=<MiB> -- read-ahead configuration of the raw feed (see `ReadAhead`).
pub struct ReadAheadCfg {
    block: usize,
    depth: usize,
    threads: usize,
    cpus: Vec<usize>,
}

fn parse_cpus(s: &str) -> Vec<usize> {
    let mut v = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) {
                    v.extend(a..=b);
                }
            },
            None => {
                if let Ok(a) = part.parse::<usize>() {
                    v.push(a);
                }
            },
        }
    }
    v
}

/// rah: PAPER_BENCH_READAHEAD=<MiB> (block size), PAPER_BENCH_READAHEAD_DEPTH (blocks queued per I/O thread, default
/// 8), PAPER_BENCH_READAHEAD_THREADS (I/O threads, default 1), PAPER_BENCH_IO_CPUS (CPU list for the I/O threads).
/// `None` unless PAPER_BENCH_READAHEAD is a positive number.
pub fn readahead_config() -> Option<ReadAheadCfg> {
    let mib: usize = std::env::var("PAPER_BENCH_READAHEAD").ok()?.trim().parse().ok().filter(|m: &usize| *m > 0)?;
    let num = |k: &str, d: usize| -> usize {
        std::env::var(k).ok().and_then(|v| v.trim().parse().ok()).filter(|n: &usize| *n > 0).unwrap_or(d)
    };
    let cpus = std::env::var("PAPER_BENCH_IO_CPUS").map(|v| parse_cpus(&v)).unwrap_or_default();
    Some(ReadAheadCfg { block: mib << 20, depth: num("PAPER_BENCH_READAHEAD_DEPTH", 8), threads: num("PAPER_BENCH_READAHEAD_THREADS", 1), cpus })
}

/// rah: the trace read by `threads` threads of its own, `block` bytes at a time: thread k reads blocks k, k+threads,
/// ... at their offsets, up to `depth` ahead each, and drops each block's pages from the page cache once copied.
/// Reads hand out the blocks' bytes in file order (block j from thread j % threads).
/// ioc: with `crc_io` each I/O thread also CRCs its blocks, and the reader combines them in file order
/// (`crc_combined`); `avail` / `consume` let the framer work on the current block in place.
pub struct ReadAhead {
    rxs: Vec<std::sync::mpsc::Receiver<io::Result<(Vec<u8>, u32)>>>,
    next: usize,
    cur: Vec<u8>,
    pos: usize,
    done: bool,
    blocks: u64,
    bytes: u64,
    waited: std::time::Duration,
    io_ns: std::sync::Arc<std::sync::atomic::AtomicU64>,
    crc_io: bool,
    crc_ns: std::sync::Arc<std::sync::atomic::AtomicU64>,
    crc_comb: u32,
    x2n: [u32; 32],
}

impl ReadAhead {
    pub fn open(path: &Path, cfg: ReadAheadCfg) -> io::Result<Self> {
        Self::open_with(path, cfg, false)
    }

    pub fn open_with(path: &Path, cfg: ReadAheadCfg, crc_io: bool) -> io::Result<Self> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::FileExt;

        let file = std::sync::Arc::new(File::open(path)?);
        let io_ns = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let crc_ns = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        unsafe {
            libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_SEQUENTIAL);
        }

        eprintln!(
            "READAHEAD on: block={} MiB depth={} threads={} io_cpus={:?} drop_behind=yes",
            cfg.block >> 20,
            cfg.depth,
            cfg.threads,
            cfg.cpus
        );

        let mut rxs = Vec::with_capacity(cfg.threads);
        for k in 0..cfg.threads {
            let (tx, rx) = std::sync::mpsc::sync_channel::<io::Result<(Vec<u8>, u32)>>(cfg.depth);
            rxs.push(rx);
            let file = file.clone();
            let io_ns = io_ns.clone();
            let crc_ns = crc_ns.clone();
            let cpus = cfg.cpus.clone();
            let (block, stride) = (cfg.block, cfg.threads);
            thread::Builder::new().name(format!("trace-io{k}")).spawn(move || {
                if !cpus.is_empty() {
                    unsafe {
                        let mut set: libc::cpu_set_t = std::mem::zeroed();
                        for &c in &cpus {
                            libc::CPU_SET(c, &mut set);
                        }
                        if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
                            eprintln!("READAHEAD WARNING: could not pin I/O thread {k} to {:?}", cpus);
                        }
                    }
                }
                let fd = file.as_raw_fd();
                let mut crc = Crc32::new();
                let mut idx = k;
                loop {
                    let t0 = std::time::Instant::now();
                    let off = (idx * block) as u64;
                    let mut buf = vec![0u8; block];
                    let mut n = 0;
                    while n < block {
                        match file.read_at(&mut buf[n..], off + n as u64) {
                            Ok(0) => break,
                            Ok(m) => n += m,
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => {
                                let _ = tx.send(Err(e));
                                return;
                            },
                        }
                    }
                    if n > 0 {
                        unsafe {
                            libc::posix_fadvise(fd, off as libc::off_t, n as libc::off_t, libc::POSIX_FADV_DONTNEED);
                        }
                    }
                    let mut bcrc = 0u32;
                    if crc_io && n > 0 {
                        let t1 = std::time::Instant::now();
                        crc.reset();
                        crc.update(&buf[..n]);
                        bcrc = crc.finish();
                        crc_ns.fetch_add(t1.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
                    }
                    io_ns.fetch_add(t0.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
                    if n == 0 {
                        return;
                    }
                    buf.truncate(n);
                    let last = n < block;
                    if tx.send(Ok((buf, bcrc))).is_err() || last {
                        return;
                    }
                    idx += stride;
                }
            })?;
        }

        Ok(Self {
            rxs,
            next: 0,
            cur: Vec::new(),
            pos: 0,
            done: false,
            blocks: 0,
            bytes: 0,
            waited: Default::default(),
            io_ns,
            crc_io,
            crc_ns,
            crc_comb: 0,
            x2n: crc_x2n_table(),
        })
    }

    /// Makes the next block current. `Ok(false)` at the end of the file.
    fn next_block(&mut self) -> io::Result<bool> {
        if self.done {
            return Ok(false);
        }
        let t0 = std::time::Instant::now();
        let got = self.rxs[self.next % self.rxs.len()].recv();
        self.waited += t0.elapsed();
        match got {
            Ok(Ok((b, bcrc))) => {
                self.next += 1;
                self.blocks += 1;
                self.bytes += b.len() as u64;
                if self.crc_io {
                    self.crc_comb = crc32_combine(&self.x2n, self.crc_comb, bcrc, b.len() as u64);
                }
                let short = b.len() == 0;
                self.cur = b;
                self.pos = 0;
                if short {
                    self.done = true;
                }
                Ok(true)
            },
            Ok(Err(e)) => Err(e),
            // The thread holding block `next` has stopped without it: the file ended before it.
            Err(_) => {
                self.done = true;
                Ok(false)
            },
        }
    }

    /// ioc: the unread bytes of the current block (the next block once this one is used up); empty at the end.
    fn avail(&mut self) -> io::Result<&[u8]> {
        while self.pos >= self.cur.len() {
            if !self.next_block()? {
                return Ok(&[]);
            }
        }
        Ok(&self.cur[self.pos..])
    }

    /// ioc: marks `n` bytes of `avail` read.
    fn consume(&mut self, n: usize) {
        self.pos += n;
    }

    /// ioc: CRC32 of every byte the I/O threads have handed over so far, in file order.
    fn crc_combined(&self) -> u32 {
        self.crc_comb
    }
}

impl Read for ReadAhead {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pos >= self.cur.len() {
            if !self.next_block()? {
                return Ok(0);
            }
        }
        let n = out.len().min(self.cur.len() - self.pos);
        out[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl Drop for ReadAhead {
    fn drop(&mut self) {
        eprintln!(
            "READAHEAD stats: blocks={} bytes={} feed_waited_s={:.3} io_thread_s={:.3}",
            self.blocks,
            self.bytes,
            self.waited.as_secs_f64(),
            self.io_ns.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e9
        );
        if self.crc_io {
            eprintln!(
                "IOCRC stats: io_crc_s={:.3} (block checksums on the I/O threads)",
                self.crc_ns.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e9
            );
        }
    }
}

/// ioc: PAPER_BENCH_IO_CRC=1 -- `raw_v2_feed` with the checksum on the I/O threads and the records framed in place
/// (see patch_ioc.py). The whole trace only; same records, order, batches and printed CRC as `raw_v2_feed`.
fn raw_v2_feed_ioc(path: &Path, records: u64, cfg: ReadAheadCfg, batch: usize, verify: bool, send: &mut dyn FnMut(Vec<u8>, u32)) -> io::Result<Option<u64>> {
    let mut ra = ReadAhead::open_with(path, cfg, true)?;
    eprintln!("IOCRC on: block checksums on the I/O threads, combined in file order; records framed in place (verify={verify})");

    let mut header = [0u8; V2_HEADER_LEN];
    ra.read_exact(&mut header)?;

    let mut vcrc = if verify {
        let mut c = Crc32::new();
        c.update(&header);
        Some(c)
    } else {
        None
    };

    let cap = records;
    let mut decoded: u64 = 0;
    let mut n: u32 = 0;
    let mut fixed = [0u8; V2_FIXED_LEN];
    let mut buf: Vec<u8> = Vec::with_capacity(batch * 48);
    let mut error = None;
    let mut straddled: u64 = 0;

    while decoded < cap {
        let want = ((batch - n as usize) as u64).min(cap - decoded) as usize;

        // Whole records inside the current block: walk their lengths, then copy the run with one memcpy.
        let (off, mut k) = {
            let avail = match ra.avail() {
                Ok(a) => a,
                Err(err) => {
                    error = Some(err.to_string());
                    break;
                },
            };
            if avail.is_empty() {
                break;
            }
            let mut off = 0usize;
            let mut k = 0usize;
            while k < want && off + V2_FIXED_LEN <= avail.len() {
                let rl = V2_FIXED_LEN + avail[off + 9] as usize;
                if off + rl > avail.len() {
                    break;
                }
                off += rl;
                k += 1;
            }
            if k > 0 {
                buf.extend_from_slice(&avail[..off]);
            }
            (off, k)
        };

        if k > 0 {
            ra.consume(off);
        } else {
            // One record across two blocks: the old way.
            match ra.read_exact(&mut fixed) {
                Ok(()) => {},
                Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(err) => {
                    error = Some(err.to_string());
                    break;
                },
            }
            let at = buf.len();
            buf.extend_from_slice(&fixed);
            buf.resize(at + V2_FIXED_LEN + fixed[9] as usize, 0);
            if let Err(err) = ra.read_exact(&mut buf[at + V2_FIXED_LEN..]) {
                error = Some(format!("record {decoded} is cut off inside its key: {err}"));
                buf.truncate(at);
                break;
            }
            k = 1;
            straddled += 1;
        }

        decoded += k as u64;
        n += k as u32;

        if n as usize == batch {
            if let Some(c) = vcrc.as_mut() {
                c.update(&buf);
            }
            send(std::mem::replace(&mut buf, Vec::with_capacity(batch * 48)), n);
            n = 0;
        }
    }

    if n > 0 {
        if let Some(c) = vcrc.as_mut() {
            c.update(&buf);
        }
        send(buf, n);
    }

    // The bytes after the last record (none in a well-formed file) are in the I/O threads' CRC: count them.
    let mut extra: u64 = 0;
    let mut tmp = [0u8; 4096];
    loop {
        match ra.read(&mut tmp) {
            Ok(0) => break,
            Ok(m) => extra += m as u64,
            Err(err) => {
                error.get_or_insert(err.to_string());
                break;
            },
        }
    }
    if extra > 0 {
        eprintln!("IOCRC WARNING: {extra} bytes after the last record; the checksum covers them, the old feed's did not");
    }

    if let Some(error) = error {
        eprintln!("\ntrace stream failed after {decoded} records: {error}");
    }

    if decoded != cap {
        eprintln!("\ntrace ended after {decoded} records, but its header says {}", records);
    }

    let crc = ra.crc_combined();
    eprintln!("IOCRC done: records={decoded} straddled={straddled} extra_bytes={extra}");
    if let Some(c) = vcrc {
        let old = c.finish();
        eprintln!(
            "IOCRC verify: replay-thread crc32={:08x} io crc32={:08x} {}",
            old,
            crc,
            if old == crc { "match" } else { "MISMATCH" }
        );
    }

    println!("\nTrace stream integrity: {} records, crc32={:08x}", decoded, crc);

    Ok(Some(decoded))
}

pub fn raw_v2_feed(path: &Path, limit: Option<u64>, batch: usize, send: &mut dyn FnMut(Vec<u8>, u32)) -> io::Result<Option<u64>> {
    let info = trace_info(path)?;

    if !matches!(info.format, TraceFormat::V2) {
        return Ok(None);
    }

    // ioc: PAPER_BENCH_IO_CRC=1 -- checksum on the I/O threads, records framed in place (whole trace, read-ahead on).
    if std::env::var("PAPER_BENCH_IO_CRC").is_ok_and(|v| v.trim() == "1") {
        let verify = std::env::var("PAPER_BENCH_IO_CRC_VERIFY").is_ok_and(|v| v.trim() == "1");
        match readahead_config() {
            None => eprintln!("IOCRC WARNING: needs PAPER_BENCH_READAHEAD; the checksum stays on the replay thread"),
            Some(_) if limit.is_some_and(|l| l < info.records) => {
                eprintln!("IOCRC WARNING: --trace-limit cuts the trace; the checksum stays on the replay thread")
            },
            Some(cfg) => return raw_v2_feed_ioc(path, info.records, cfg, batch, verify, send),
        }
    }

    let mut reader: Box<dyn Read> = match readahead_config() {
        Some(cfg) => Box::new(ReadAhead::open(path, cfg)?),
        None => Box::new(BufReader::with_capacity(FILE_BUFFER_BYTES, File::open(path)?)),
    };
    let mut header = [0u8; V2_HEADER_LEN];
    reader.read_exact(&mut header)?;

    let mut crc = Crc32::new();
    crc.update(&header);

    let cap = limit.map_or(info.records, |l| l.min(info.records));
    let mut decoded: u64 = 0;
    let mut n: u32 = 0;
    let mut fixed = [0u8; V2_FIXED_LEN];
    let mut buf: Vec<u8> = Vec::with_capacity(batch * 48);
    let mut error = None;

    while decoded < cap {
        match reader.read_exact(&mut fixed) {
            Ok(()) => {},
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(err) => { error = Some(err.to_string()); break; },
        }

        let at = buf.len();
        buf.extend_from_slice(&fixed);
        buf.resize(at + V2_FIXED_LEN + fixed[9] as usize, 0);

        if let Err(err) = reader.read_exact(&mut buf[at + V2_FIXED_LEN..]) {
            error = Some(format!("record {decoded} is cut off inside its key: {err}"));
            buf.truncate(at);
            break;
        }

        crc.update(&buf[at..]);
        decoded += 1;
        n += 1;

        if n as usize == batch {
            send(std::mem::replace(&mut buf, Vec::with_capacity(batch * 48)), n);
            n = 0;
        }
    }

    if n > 0 {
        send(buf, n);
    }

    if let Some(error) = error {
        eprintln!("\ntrace stream failed after {decoded} records: {error}");
    }

    if decoded != cap {
        eprintln!("\ntrace ended after {decoded} records, but its header says {}", info.records);
    }

    println!("\nTrace stream integrity: {} records, crc32={:08x}", decoded, crc.finish());

    Ok(Some(decoded))
}

struct V2Iter<R: Read> {
    reader: R,
    fixed: [u8; V2_FIXED_LEN],
    expected: Option<u64>,
    done: bool,
    decoded: u64,
    crc: Crc32,
}

impl<R: Read> V2Iter<R> {
    fn new(reader: R, header: &[u8; V2_HEADER_LEN], expected: Option<u64>) -> Self {
        let mut crc = Crc32::new();
        crc.update(header);

        V2Iter {
            reader,
            fixed: [0u8; V2_FIXED_LEN],
            expected,
            done: false,
            decoded: 0,
            crc,
        }
    }

    /// Ends the iteration, reporting why if it was not a clean end.
    fn finish(&mut self, error: Option<String>) -> Option<Access> {
        self.done = true;

        if let Some(error) = error {
            eprintln!("\ntrace stream failed after {} records: {error}", self.decoded);
        }

        if let Some(expected) = self.expected {
            if expected != self.decoded {
                eprintln!(
                    "\ntrace ended after {} records, but its header says {expected}",
                    self.decoded,
                );
            }
        }

        println!(
            "\nTrace stream integrity: {} records, crc32={:08x}",
            self.decoded,
            self.crc.finish(),
        );

        None
    }
}

impl<R: Read> Iterator for V2Iter<R> {
    type Item = Access;

    fn next(&mut self) -> Option<Access> {
        if self.done {
            return None;
        }

        match self.reader.read_exact(&mut self.fixed) {
            Ok(()) => {},
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return self.finish(None),
            Err(err) => return self.finish(Some(err.to_string())),
        }

        let mut key = vec![0u8; self.fixed[9] as usize];

        if let Err(err) = self.reader.read_exact(&mut key) {
            let error = format!("record {} is cut off inside its key: {err}", self.decoded);
            return self.finish(Some(error));
        }

        self.crc.update(&self.fixed);
        self.crc.update(&key);

        match Access::from_v2(&self.fixed, key) {
            Ok(access) => {
                self.decoded += 1;
                Some(access)
            },

            // A bad command byte or a non-UTF-8 key means the stream is
            // corrupt or out of step, exactly as for `ChunkIter`.
            Err(err) => {
                let error = format!(
                    "CORRUPT trace record at index {}: {err} -- stopping. Fixed bytes: {:02x?}",
                    self.decoded, self.fixed,
                );
                self.finish(Some(error))
            },
        }
    }
}


#[cfg(test)]
mod rdx_crc_tests {
    use super::Crc32;

    /// The original one-byte-at-a-time loop, kept as the reference.
    fn reference(bytes: &[u8]) -> u32 {
        let crc = Crc32::new();
        let mut v = 0xFFFF_FFFFu32;
        for &b in bytes {
            v = crc.tables[0][((v ^ b as u32) & 0xFF) as usize] ^ (v >> 8);
        }
        v ^ 0xFFFF_FFFF
    }

    #[test]
    fn rdx_crc_matches_the_standard_check_value() {
        let mut crc = Crc32::new();
        crc.update(b"123456789");
        assert_eq!(crc.finish(), 0xCBF4_3926);
    }

    #[test]
    fn rdx_crc_matches_the_byte_at_a_time_loop_in_any_split() {
        let data: Vec<u8> = (0..4099u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        let want = reference(&data);

        for split in [1usize, 3, 7, 8, 9, 17, 18, 35, 64, 1000] {
            let mut crc = Crc32::new();
            for piece in data.chunks(split) {
                crc.update(piece);
            }
            assert_eq!(crc.finish(), want, "pieces of {split}");
        }

        // a record-shaped split: 18 fixed bytes then a key of varying length
        let mut crc = Crc32::new();
        let (mut at, mut k) = (0usize, 0usize);
        while at < data.len() {
            let end = (at + 18).min(data.len());
            crc.update(&data[at..end]);
            at = end;
            let end = (at + 5 + k % 29).min(data.len());
            crc.update(&data[at..end]);
            at = end;
            k += 1;
        }
        assert_eq!(crc.finish(), want, "record-shaped pieces");
    }
}

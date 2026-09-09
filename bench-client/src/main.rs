/*
 * Copyright (c) Kia Shakiba
 *
 * This source code is licensed under the GNU AGPLv3 license found in the
 * LICENSE file in the root directory of this source tree.
 */

//! Replays a trace against a `paper-server` over TCP.
//!
//! # Why this is a separate binary
//!
//! `paper-cache` installs `FastAlloc` as the process `#[global_allocator]`, and
//! `FastAlloc` routes every allocation through the NUMA-bound jemalloc arenas
//! and extent hooks the CACHE needs. A load generator that links the cache
//! therefore allocates its trace buffers and latency vectors out of the same
//! node-bound pools it is trying to measure -- which is the allocator confound
//! that has already had to be subtracted by hand from residency readings.
//!
//! This binary never references `paper_cache`, so rustc does not link it and
//! its allocator does not come with it. It declares `tikv_jemallocator::Jemalloc`
//! instead: still jemalloc, so the size-class behaviour is comparable, but a
//! stock one with no extent hooks and no node binding. Its manifest has no
//! `paper-cache` dependency at all, so this is structural rather than a
//! property of what the code happens to reference.
//!
//! It shares `access.rs` and `trace_source.rs` with the in-process benchmark by
//! `#[path]` rather than by copy: the trace record format is 25 bytes and a
//! second decoder that drifted would be worse than the coupling.
//!
//! # What it measures, and what it does not
//!
//! Client-side numbers here are ROUND TRIPS: two syscalls, the protocol frames,
//! a copy each way and the TCP stack, wrapped around the cache operation. That
//! is the honest cost of a deployed cache and it is NOT comparable with an
//! in-process figure.
//!
//! For the cache's own cost, the server times the call itself and reports it
//! separately; this binary asks for that report at the end (command byte 200)
//! and prints both, so the socket's share is the difference between them.

use std::{
	fmt::Write as _,
	io::{self, BufReader, BufWriter, Read, Write},
	net::TcpStream,
	path::PathBuf,
	process,
	time::{Duration, Instant},
};

use clap::Parser;

#[path = "../../src/access.rs"]
mod access;

#[path = "../../src/trace_source.rs"]
mod trace_source;

use access::{Access, Command};
use trace_source::TraceSource;

/// Stock jemalloc: no extent hooks, no NUMA binding. See the module doc.
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

// ---- protocol -----------------------------------------------------------

mod command {
	pub const PING: u8 = 0;
	pub const GET: u8 = 3;
	pub const SET: u8 = 4;
}

/// Outside the upstream 0..=13 range; `paper-server` answers it with its own
/// latency report as a text buffer.
const COMMAND_SELF_STATS: u8 = 200;

const TRUE_INDICATOR: u8 = 33;
const FALSE_INDICATOR: u8 = 63;

struct ServerClient {
	reader: BufReader<TcpStream>,
	writer: BufWriter<TcpStream>,
	scratch: Vec<u8>,
}

impl ServerClient {
	fn connect(addr: &str) -> io::Result<Self> {
		let stream = TcpStream::connect(addr)?;

		// Latency is the quantity being measured; Nagle would batch small
		// requests into stalls that have nothing to do with the cache.
		stream.set_nodelay(true)?;

		let mut client = ServerClient {
			reader: BufReader::new(stream.try_clone()?),
			writer: BufWriter::new(stream),
			scratch: Vec::with_capacity(64 * 1024),
		};

		// The server speaks first.
		match client.read_bool()? {
			true => Ok(client),
			false => Err(io::Error::new(io::ErrorKind::Other, "server refused the connection")),
		}
	}

	fn read_exact_n(&mut self, n: usize) -> io::Result<()> {
		self.scratch.clear();
		self.scratch.resize(n, 0);
		self.reader.read_exact(&mut self.scratch)
	}

	fn read_u8(&mut self) -> io::Result<u8> {
		let mut b = [0u8; 1];
		self.reader.read_exact(&mut b)?;
		Ok(b[0])
	}

	fn read_u32(&mut self) -> io::Result<u32> {
		let mut b = [0u8; 4];
		self.reader.read_exact(&mut b)?;
		Ok(u32::from_le_bytes(b))
	}

	fn read_bool(&mut self) -> io::Result<bool> {
		match self.read_u8()? {
			TRUE_INDICATOR => Ok(true),
			FALSE_INDICATOR => Ok(false),
			other => Err(io::Error::new(
				io::ErrorKind::InvalidData,
				format!("not a boolean indicator: {other}"),
			)),
		}
	}

	/// `Ok(true)` on success, `Ok(false)` on a cache error (a miss is one), and
	/// `Err` only for something that breaks the stream.
	fn read_ok(&mut self) -> io::Result<bool> {
		if self.read_bool()? {
			return Ok(true);
		}

		// A failure is [code: u8], and code 0 means a cache error code follows.
		if self.read_u8()? == 0 {
			let _cache_code = self.read_u8()?;
		}

		Ok(false)
	}

	fn write_buf(&mut self, buf: &[u8]) -> io::Result<()> {
		self.writer.write_all(&(buf.len() as u32).to_le_bytes())?;
		self.writer.write_all(buf)
	}

	fn ping(&mut self) -> io::Result<bool> {
		self.writer.write_all(&[command::PING])?;
		self.writer.flush()?;
		self.read_ok()
	}

	/// Returns whether the key was present. The value is read and discarded --
	/// read, not skipped, because a deployed client pays for that copy.
	fn get(&mut self, key: u64) -> io::Result<bool> {
		let mut buf = itoa_u64(key);

		self.writer.write_all(&[command::GET])?;
		self.write_buf(buf.as_bytes_mut())?;
		self.writer.flush()?;

		if !self.read_ok()? {
			return Ok(false);
		}

		let len = self.read_u32()? as usize;
		self.read_exact_n(len)?;

		Ok(true)
	}

	fn set(&mut self, key: u64, value: &[u8], ttl: Option<u32>) -> io::Result<bool> {
		let mut buf = itoa_u64(key);

		self.writer.write_all(&[command::SET])?;
		self.write_buf(buf.as_bytes_mut())?;
		self.write_buf(value)?;
		self.writer.write_all(&ttl.unwrap_or(0).to_le_bytes())?;
		self.writer.flush()?;

		self.read_ok()
	}

	fn self_stats(&mut self) -> io::Result<String> {
		self.writer.write_all(&[COMMAND_SELF_STATS])?;
		self.writer.flush()?;

		if !self.read_ok()? {
			return Err(io::Error::new(
				io::ErrorKind::Other,
				"server declined the self-stats request (is it a paper-server build with \
				 self-reporting?)",
			));
		}

		let len = self.read_u32()? as usize;
		self.read_exact_n(len)?;

		Ok(String::from_utf8_lossy(&self.scratch).into_owned())
	}
}

/// The wire carries keys as strings. Formatting one per request through
/// `format!` would allocate on the timed path and measure the allocator rather
/// than the cache, so this writes the digits into a fixed stack buffer.
struct KeyBuf {
	bytes: [u8; 20],
	len: usize,
}

impl KeyBuf {
	fn as_bytes_mut(&mut self) -> &[u8] {
		&self.bytes[20 - self.len..]
	}
}

fn itoa_u64(mut value: u64) -> KeyBuf {
	let mut bytes = [0u8; 20];
	let mut len = 0;

	loop {
		len += 1;
		bytes[20 - len] = b'0' + (value % 10) as u8;
		value /= 10;

		if value == 0 {
			break;
		}
	}

	KeyBuf { bytes, len }
}

// ---- latency ------------------------------------------------------------

/// Same shape as the server's own histogram so the two reports are read the
/// same way: exact below 16 ns, then four sub-buckets per octave.
struct Latency {
	count: u64,
	total_ns: u64,
	hist: Vec<u64>,
}

impl Latency {
	fn new() -> Self {
		Latency { count: 0, total_ns: 0, hist: vec![0; 256] }
	}

	fn record(&mut self, nanos: u64) {
		self.count += 1;
		self.total_ns += nanos;
		self.hist[bucket(nanos)] += 1;
	}

	fn mean_ns(&self) -> f64 {
		match self.count {
			0 => 0.0,
			n => self.total_ns as f64 / n as f64,
		}
	}

	fn quantile_ns(&self, q: f64) -> u64 {
		if self.count == 0 {
			return 0;
		}

		let target = (self.count as f64 * q).ceil() as u64;
		let mut seen = 0u64;

		for (b, n) in self.hist.iter().enumerate() {
			seen += n;

			if seen >= target {
				return bucket_low(b);
			}
		}

		bucket_low(255)
	}
}

fn bucket(ns: u64) -> usize {
	if ns < 16 {
		return ns as usize;
	}

	let e = 63 - ns.leading_zeros() as usize;
	let sub = ((ns >> (e - 2)) & 0b11) as usize;

	(16 + (e - 4) * 4 + sub).min(255)
}

fn bucket_low(b: usize) -> u64 {
	if b < 16 {
		return b as u64;
	}

	let e = (b - 16) / 4 + 4;
	let sub = ((b - 16) % 4) as u64;

	(1u64 << e) | (sub << (e - 2))
}

// ---- cli ----------------------------------------------------------------

#[derive(Parser)]
#[command(about = "Replay a trace against a paper-server over TCP")]
struct Args {
	/// Server address.
	#[arg(long, default_value = "127.0.0.1:3145")]
	addr: String,

	/// Trace file of 25-byte access records.
	#[arg(long)]
	trace_path: Option<PathBuf>,

	/// Read the trace from stdin instead of a file.
	#[arg(long, default_value_t = false)]
	trace_stdin: bool,

	/// Read the trace from a TCP sender.
	#[arg(long)]
	trace_tcp: Option<String>,

	/// Listen for a TCP trace sender.
	#[arg(long)]
	trace_listen: Option<String>,

	/// Record count for a stream, which cannot report its own length.
	#[arg(long)]
	trace_records: Option<u64>,

	/// Stop after this many records.
	#[arg(long)]
	trace_limit: Option<u64>,

	/// Treat a GET miss as a SET of the trace's value, like the in-process
	/// benchmark's `--client-type read-through`.
	#[arg(long, default_value_t = true)]
	read_through: bool,
}

fn main() {
	let args = Args::parse();

	let mut client = match ServerClient::connect(&args.addr) {
		Ok(client) => client,
		Err(err) => {
			eprintln!("could not connect to {}: {err}", args.addr);
			process::exit(1);
		},
	};

	match client.ping() {
		Ok(true) => println!("connected to {} (ping ok)", args.addr),
		Ok(false) => {
			eprintln!("server refused PING");
			process::exit(1);
		},
		Err(err) => {
			eprintln!("PING failed: {err}");
			process::exit(1);
		},
	}

	// Hits and misses are separate operations -- a miss does no copy and no
	// allocation -- and the in-process benchmark times only hits. Folding them
	// together would deflate the get figure by the miss ratio and make it
	// incomparable with every number measured in-process.
	let mut get_hits = Latency::new();
	let mut get_misses = Latency::new();
	let mut sets = Latency::new();
	let mut hits = 0u64;
	let mut misses = 0u64;
	let mut replayed = 0u64;

	let started = Instant::now();

	let mut replay = |access: Access, client: &mut ServerClient| -> io::Result<()> {
		match access.command {
			Command::Get => {
				let t0 = Instant::now();
				let hit = client.get(access.key)?;
				let nanos = t0.elapsed().as_nanos() as u64;

				match hit {
					true => {
						hits += 1;
						get_hits.record(nanos);
					},
					false => {
						misses += 1;
						get_misses.record(nanos);

						// Read-through: the miss is followed by the write the
						// application would have done. Timed as a SET.
						if args.read_through {
							let t1 = Instant::now();
							client.set(access.key, &access.value, access.ttl)?;
							sets.record(t1.elapsed().as_nanos() as u64);
						}
					},
				}
			},

			Command::Set => {
				let t0 = Instant::now();
				client.set(access.key, &access.value, access.ttl)?;
				sets.record(t0.elapsed().as_nanos() as u64);
			},
		}

		Ok(())
	};

	let source = match (&args.trace_path, args.trace_stdin, &args.trace_tcp, &args.trace_listen) {
		(_, true, _, _) => TraceSource::Stdin,
		(_, _, Some(addr), _) => TraceSource::Tcp(addr.clone()),
		(_, _, _, Some(addr)) => TraceSource::Listen(addr.clone()),
		(Some(path), ..) => TraceSource::Path(path.clone()),
		_ => {
			eprintln!("supply one of --trace-path, --trace-stdin, --trace-tcp, --trace-listen");
			process::exit(2);
		},
	};

	println!("trace          {}", source.describe());

	let (accesses, _known) = match source.open(args.trace_records, args.trace_limit) {
		Ok(opened) => opened,
		Err(err) => {
			eprintln!("could not open the trace: {err}");
			process::exit(1);
		},
	};

	for mut access in accesses {
		// The in-process benchmark drops TTLs unless replaying in native time;
		// match it, so a comparison is not confounded by expiry work.
		access.ttl = None;

		if let Err(err) = replay(access, &mut client) {
			eprintln!("replay ended early: {err}");
			break;
		}

		replayed += 1;
	}

	let elapsed = started.elapsed();

	report(&args, elapsed, replayed, hits, misses, &get_hits, &get_misses, &sets);

	match client.self_stats() {
		Ok(report) => {
			println!();
			println!("{report}");
		},
		Err(err) => eprintln!("\ncould not read the server's own stats: {err}"),
	}
}

fn report(
	args: &Args,
	elapsed: Duration,
	replayed: u64,
	hits: u64,
	misses: u64,
	get_hits: &Latency,
	get_misses: &Latency,
	sets: &Latency,
) {
	let mut out = String::new();

	let _ = writeln!(out, "\n*** CLIENT-SIDE ROUND TRIP (socket INCLUDED) ***\n");
	let _ = writeln!(out, "server         {}", args.addr);
	let _ = writeln!(out, "accesses       {replayed}");
	let _ = writeln!(out, "elapsed        {:.2}s", elapsed.as_secs_f64());
	let _ = writeln!(
		out,
		"throughput     {:.0} ops/sec",
		replayed as f64 / elapsed.as_secs_f64().max(f64::MIN_POSITIVE),
	);

	if hits + misses > 0 {
		let _ = writeln!(
			out,
			"miss ratio     {:.4}  ({hits} hits, {misses} misses)",
			misses as f64 / (hits + misses) as f64,
		);
	}

	let _ = writeln!(out, "\nop      count            mean       p50       p90       p99      p999");

	for (name, l) in [("get(hit)", get_hits), ("get(miss)", get_misses), ("set", sets)] {
		if l.count == 0 {
			continue;
		}

		let _ = writeln!(
			out,
			"{name:<6} {:>10} {:>13.1}ns {:>7}ns {:>7}ns {:>7}ns {:>7}ns",
			l.count,
			l.mean_ns(),
			l.quantile_ns(0.50),
			l.quantile_ns(0.90),
			l.quantile_ns(0.99),
			l.quantile_ns(0.999),
		);
	}

	let _ = writeln!(
		out,
		"\nThese include the socket. The server's own report below times the cache\n\
		 call alone; the difference between them is what the boundary costs.",
	);

	print!("{out}");
}

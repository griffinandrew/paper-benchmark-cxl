//! SCRATCH (bp-promoload, net): NETWORK MODE (user 2026-12-02: the fixed-vs-moving test with the cache as a TCP server).
//!
//! `--serve PORT` runs this binary as the SERVER: the cache is built exactly as the embedded runs build it
//! (`PaperCacheBackend::new`, so every `PAPER_*`, `FAST_TIER_GB`, `PAPER_POLICY`... knob and every stats line is the
//! embedded run's), behind paper-server's request loop (paper-server f85974b `server.rs`): one thread per connection,
//! the paper protocol (paper-utils 1.3.0: a command byte, little-endian u32-length-prefixed buffers; responses a bool
//! byte, then the payload or the error codes), each field read straight off the socket as paper-server's
//! `StreamReader` does (no read buffering), one `write_all` per response. Differences from paper-server: TCP_NODELAY on
//! both ends; three private commands -- REPORT (the cache report the embedded bench prints, built and printed on the
//! server), SHUTDOWN (the launcher's, after the client has exited), and none of auth/logging/config files.
//!
//! `--remote HOST:PORT` runs it as the CLIENT: `RemoteBackend` replaces the in-process cache; each client thread has
//! its own connection (opened when the thread starts), one request in flight (closed loop). The feed, the read-through
//! logic, the stats and summary.csv are the embedded bench's.

use std::{
	cell::RefCell,
	error::Error,
	io::{self, BufReader, Read, Write},
	net::{Shutdown, TcpListener, TcpStream},
	sync::{
		Arc,
		atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
	},
	time::{Duration, Instant},
};

use crate::cache_backend::{CacheBackend, CacheReport, HybridStatsSnapshot, PaperCacheBackend};

type BoxErr = Box<dyn Error + Send + Sync>;

// paper-utils' CommandByte (the ones this bench sends), and this mode's own.
const PING: u8 = 0;
const GET: u8 = 3;
const SET: u8 = 4;
const WIPE: u8 = 10;
const REPORT: u8 = 0xF1;
const SHUTDOWN: u8 = 0xF0;

// paper-server's error codes: get_error_code(CacheError) = 0, then get_cache_error_code; KeyNotFound = 1.
const ERR_CACHE: u8 = 0;
const ERR_INVALID_COMMAND: u8 = 2;
const CACHE_KEY_NOT_FOUND: u8 = 1;
const CACHE_OTHER: u8 = 0;

// ------------------------------------------------------------------------------------------------------------ server

fn read_u8(s: &mut TcpStream) -> io::Result<u8> {
	let mut b = [0u8; 1];
	s.read_exact(&mut b)?;
	Ok(b[0])
}

fn read_u32(s: &mut TcpStream) -> io::Result<u32> {
	let mut b = [0u8; 4];
	s.read_exact(&mut b)?;
	Ok(u32::from_le_bytes(b))
}

/// paper-utils' `read_buf`: the length, then exactly that many bytes, into a fresh box.
fn read_buf(s: &mut TcpStream) -> io::Result<Box<[u8]>> {
	let len = read_u32(s)? as usize;
	let mut buf = vec![0u8; len].into_boxed_slice();
	s.read_exact(&mut buf)?;
	Ok(buf)
}

fn put_buf(out: &mut Vec<u8>, b: &[u8]) {
	out.extend_from_slice(&(b.len() as u32).to_le_bytes());
	out.extend_from_slice(b);
}

#[derive(Default)]
struct ConnCounts {
	gets: u64,
	hits: u64,
	sets: u64,
	errors: u64,
}

static CONNECTIONS: AtomicU64 = AtomicU64::new(0);
static GETS: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static SETS: AtomicU64 = AtomicU64::new(0);
static ERRORS: AtomicU64 = AtomicU64::new(0);

/// One connection's loop: paper-server's `handle_connection`, over the embedded bench's backend.
fn handle_connection(mut s: TcpStream, backend: Arc<PaperCacheBackend>, stop: Arc<AtomicBool>, me: std::net::SocketAddr) {
	let _ = s.set_nodelay(true);
	let mut out: Vec<u8> = Vec::with_capacity(64 << 10);
	let mut n = ConnCounts::default();

	loop {
		let cmd = match read_u8(&mut s) {
			Ok(cmd) => cmd,
			Err(_) => break, // the client closed the connection
		};

		out.clear();

		let ok = match cmd {
			PING => {
				out.push(1);
				put_buf(&mut out, b"pong");
				Ok(())
			},

			GET => read_buf(&mut s).map(|key| {
				n.gets += 1;

				match backend.get(&key) {
					Ok(Some(value)) => {
						n.hits += 1;
						out.push(1);
						put_buf(&mut out, &value);
					},
					Ok(None) => out.extend_from_slice(&[0, ERR_CACHE, CACHE_KEY_NOT_FOUND]),
					Err(e) => {
						n.errors += 1;
						eprintln!("NETSERVER ERROR on GET: {e}");
						out.extend_from_slice(&[0, ERR_CACHE, CACHE_OTHER]);
					},
				}
			}),

			SET => (|| -> io::Result<()> {
				let key = read_buf(&mut s)?;
				let value = read_buf(&mut s)?;
				let ttl = match read_u32(&mut s)? {
					0 => None,
					t => Some(t),
				};

				n.sets += 1;

				match backend.set(&key, value, ttl) {
					Ok(()) => out.push(1),
					Err(e) => {
						n.errors += 1;
						eprintln!("NETSERVER ERROR on SET: {e}");
						out.extend_from_slice(&[0, ERR_CACHE, CACHE_OTHER]);
					},
				}

				Ok(())
			})(),

			WIPE => {
				match backend.wipe() {
					Ok(()) => out.push(1),
					Err(e) => {
						eprintln!("NETSERVER ERROR on WIPE: {e}");
						out.extend_from_slice(&[0, ERR_CACHE, CACHE_OTHER]);
					},
				}
				Ok(())
			},

			REPORT => {
				let report = backend.cache_report();
				out.push(1);
				put_buf(&mut out, &encode_report(report.as_ref()));
				Ok(())
			},

			SHUTDOWN => {
				stop.store(true, Relaxed);
				out.push(1);
				let _ = s.write_all(&out);
				let _ = TcpStream::connect(me); // wake the accept loop
				break;
			},

			_ => {
				eprintln!("NETSERVER bad command byte {cmd}: closing the connection");
				out.extend_from_slice(&[0, ERR_INVALID_COMMAND]);
				let _ = s.write_all(&out);
				break;
			},
		};

		if ok.is_err() || s.write_all(&out).is_err() {
			break;
		}
	}

	let _ = s.shutdown(Shutdown::Both);

	GETS.fetch_add(n.gets, Relaxed);
	HITS.fetch_add(n.hits, Relaxed);
	SETS.fetch_add(n.sets, Relaxed);
	ERRORS.fetch_add(n.errors, Relaxed);
}

/// The server: builds the cache as the embedded run does, serves until SHUTDOWN, then reports and drops the cache
/// (whose policy worker prints its shutdown lines, as at the end of an embedded run).
pub fn serve(port: u16, max_size: u64) {
	let t0 = Instant::now();
	let backend = Arc::new(PaperCacheBackend::new(max_size).expect("Could not create PaperCacheBackend"));
	let listener = TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| panic!("NETSERVER: cannot bind 127.0.0.1:{port}: {e}"));
	let me = listener.local_addr().expect("a bound address");
	let stop = Arc::new(AtomicBool::new(false));

	eprintln!(
		"NETSERVER ready: addr={me} pid={} max_size={max_size} (paper-server's request loop: one thread per connection, the paper protocol, fields read unbuffered off the socket, one write per response; TCP_NODELAY) built_in_ms={}",
		std::process::id(),
		t0.elapsed().as_millis(),
	);

	let mut threads = Vec::new();

	for stream in listener.incoming() {
		if stop.load(Relaxed) {
			break;
		}

		let Ok(stream) = stream else { continue };
		let id = CONNECTIONS.fetch_add(1, Relaxed);
		let backend = backend.clone();
		let stop = stop.clone();

		threads.push(
			std::thread::Builder::new()
				.name("paper-conn".into())
				.spawn(move || handle_connection(stream, backend, stop, me))
				.unwrap_or_else(|e| panic!("NETSERVER: cannot spawn connection thread {id}: {e}")),
		);
	}

	drop(listener);

	for t in threads {
		let _ = t.join();
	}

	eprintln!(
		"NETSERVER shutdown: connections={} gets={} hits={} sets={} errors={} served_s={:.1}",
		CONNECTIONS.load(Relaxed),
		GETS.load(Relaxed),
		HITS.load(Relaxed),
		SETS.load(Relaxed),
		ERRORS.load(Relaxed),
		t0.elapsed().as_secs_f64(),
	);

	if let Some(jemalloc_stats) = paper_cache::jemalloc_stats() {
		eprintln!("{jemalloc_stats}");
	}

	match Arc::try_unwrap(backend) {
		Ok(backend) => drop(backend),
		Err(_) => eprintln!("NETSERVER WARNING: the cache is still referenced at shutdown; it is not dropped"),
	}

	eprintln!("NETSERVER exit");
}

// ------------------------------------------------------------------------------------------------------------ report

fn encode_report(r: Option<&CacheReport>) -> Vec<u8> {
	let mut b = Vec::with_capacity(256);

	let Some(r) = r else {
		b.push(0);
		return b;
	};

	b.push(1);
	put_buf(&mut b, r.policy.as_bytes());

	for v in [r.max_size, r.used_size, r.num_objects, r.rss, r.hwm, r.total_gets, r.total_sets, r.miss_ratio.to_bits()] {
		b.extend_from_slice(&v.to_le_bytes());
	}

	match r.fast_tier_bytes {
		Some(v) => {
			b.push(1);
			b.extend_from_slice(&v.to_le_bytes());
		},
		None => b.push(0),
	}

	match &r.hybrid {
		Some(h) => {
			b.push(1);
			for v in [h.promotions, h.demotions, h.evictions, h.fast_bytes_used, h.fast_metadata_bytes, h.slow_bytes_used, h.fast_objects, h.slow_objects] {
				b.extend_from_slice(&v.to_le_bytes());
			}
		},
		None => b.push(0),
	}

	b
}

struct Cur<'a> {
	b: &'a [u8],
	at: usize,
}

impl<'a> Cur<'a> {
	fn take(&mut self, n: usize) -> Option<&'a [u8]> {
		let v = self.b.get(self.at..self.at + n)?;
		self.at += n;
		Some(v)
	}

	fn u8(&mut self) -> Option<u8> {
		Some(self.take(1)?[0])
	}

	fn u32(&mut self) -> Option<u32> {
		Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
	}

	fn u64(&mut self) -> Option<u64> {
		Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
	}
}

fn decode_report(b: &[u8]) -> Option<CacheReport> {
	let mut c = Cur { b, at: 0 };

	if c.u8()? == 0 {
		return None;
	}

	let plen = c.u32()? as usize;
	let policy = String::from_utf8_lossy(c.take(plen)?).into_owned();

	let mut r = CacheReport {
		policy,
		max_size: c.u64()?,
		used_size: c.u64()?,
		num_objects: c.u64()?,
		rss: c.u64()?,
		hwm: c.u64()?,
		total_gets: c.u64()?,
		total_sets: c.u64()?,
		miss_ratio: f64::from_bits(c.u64()?),
		..Default::default()
	};

	if c.u8()? == 1 {
		r.fast_tier_bytes = Some(c.u64()?);
	}

	if c.u8()? == 1 {
		r.hybrid = Some(HybridStatsSnapshot {
			promotions: c.u64()?,
			demotions: c.u64()?,
			evictions: c.u64()?,
			fast_bytes_used: c.u64()?,
			fast_metadata_bytes: c.u64()?,
			slow_bytes_used: c.u64()?,
			fast_objects: c.u64()?,
			slow_objects: c.u64()?,
		});
	}

	Some(r)
}

// ------------------------------------------------------------------------------------------------------------ client

struct Conn {
	w: TcpStream,
	r: BufReader<TcpStream>,
	req: Vec<u8>,
}

impl Conn {
	fn open(addr: &str) -> io::Result<Self> {
		let deadline = Instant::now() + Duration::from_secs(30);

		let s = loop {
			match TcpStream::connect(addr) {
				Ok(s) => break s,
				Err(e) if Instant::now() < deadline => {
					let _ = e;
					std::thread::sleep(Duration::from_millis(50));
				},
				Err(e) => return Err(e),
			}
		};

		s.set_nodelay(true)?;
		let r = BufReader::with_capacity(256 << 10, s.try_clone()?);

		Ok(Conn { w: s, r, req: Vec::with_capacity(64 << 10) })
	}

	fn read_u8(&mut self) -> io::Result<u8> {
		let mut b = [0u8; 1];
		self.r.read_exact(&mut b)?;
		Ok(b[0])
	}

	fn read_u32(&mut self) -> io::Result<u32> {
		let mut b = [0u8; 4];
		self.r.read_exact(&mut b)?;
		Ok(u32::from_le_bytes(b))
	}

	fn read_into(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
		let len = self.read_u32()? as usize;
		out.clear();
		out.resize(len, 0);
		self.r.read_exact(out)
	}

	/// After a false status byte: (error code, cache error code).
	fn read_err(&mut self) -> io::Result<(u8, u8)> {
		let code = self.read_u8()?;
		let cache = if code == ERR_CACHE { self.read_u8()? } else { 0 };
		Ok((code, cache))
	}

	fn send(&mut self) -> io::Result<()> {
		self.w.write_all(&self.req)
	}
}

thread_local! {
	static CONN: RefCell<Option<Conn>> = const { RefCell::new(None) };
}

/// The client's backend: the server at `addr`, one connection per thread.
pub struct RemoteBackend {
	addr: String,
}

impl RemoteBackend {
	pub fn new(addr: &str) -> Result<Self, BoxErr> {
		let backend = RemoteBackend { addr: addr.to_string() };
		backend.ping()?;
		eprintln!("NETCLIENT on: server={addr} (one connection per client thread, one request in flight; TCP_NODELAY; the paper protocol)");
		Ok(backend)
	}

	fn with<R>(&self, f: impl FnOnce(&mut Conn) -> io::Result<R>) -> Result<R, BoxErr> {
		CONN.with(|slot| {
			let mut slot = slot.borrow_mut();

			if slot.is_none() {
				*slot = Some(Conn::open(&self.addr).map_err(|e| format!("cannot connect to {}: {e}", self.addr))?);
			}

			f(slot.as_mut().expect("a connection")).map_err(|e| Box::new(e) as BoxErr)
		})
	}

	fn status_or_err(c: &mut Conn, what: &str) -> io::Result<Result<(), String>> {
		match c.read_u8()? {
			0 => {
				let (code, cache) = c.read_err()?;
				Ok(Err(format!("server error on {what}: code {code} cache error {cache}")))
			},
			_ => Ok(Ok(())),
		}
	}
}

impl CacheBackend for RemoteBackend {
	fn connect_hint(&self) {
		let _ = self.with(|_| Ok(()));
	}

	fn ping(&self) -> Result<(), BoxErr> {
		self.with(|c| {
			c.req.clear();
			c.req.push(PING);
			c.send()?;
			let ok = c.read_u8()?;
			let mut pong = Vec::new();
			if ok == 1 {
				c.read_into(&mut pong)?;
			}
			Ok(ok)
		})
		.and_then(|ok| if ok == 1 { Ok(()) } else { Err("server refused PING".into()) })
	}

	fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, BoxErr> {
		let r = self.with(|c| {
			c.req.clear();
			c.req.push(GET);
			put_buf(&mut c.req, key);
			c.send()?;

			match c.read_u8()? {
				1 => {
					let mut value = Vec::new();
					c.read_into(&mut value)?;
					Ok(Ok(Some(value)))
				},
				_ => match c.read_err()? {
					(ERR_CACHE, CACHE_KEY_NOT_FOUND) => Ok(Ok(None)),
					(code, cache) => Ok(Err(format!("server error on GET: code {code} cache error {cache}"))),
				},
			}
		})?;

		r.map_err(|e| e.into())
	}

	fn get_into(&self, key: &[u8], out: &mut Vec<u8>) -> Result<bool, BoxErr> {
		let r = self.with(|c| {
			c.req.clear();
			c.req.push(GET);
			put_buf(&mut c.req, key);
			c.send()?;

			match c.read_u8()? {
				1 => {
					c.read_into(out)?;
					Ok(Ok(true))
				},
				_ => match c.read_err()? {
					(ERR_CACHE, CACHE_KEY_NOT_FOUND) => Ok(Ok(false)),
					(code, cache) => Ok(Err(format!("server error on GET: code {code} cache error {cache}"))),
				},
			}
		})?;

		r.map_err(|e| e.into())
	}

	fn set(&self, key: &[u8], value: Box<[u8]>, ttl: Option<u32>) -> Result<(), BoxErr> {
		let r = self.with(|c| {
			c.req.clear();
			c.req.push(SET);
			put_buf(&mut c.req, key);
			put_buf(&mut c.req, &value);
			c.req.extend_from_slice(&ttl.unwrap_or(0).to_le_bytes());
			c.send()?;
			Self::status_or_err(c, "SET")
		})?;

		r.map_err(|e| e.into())
	}

	fn wipe(&self) -> Result<(), BoxErr> {
		let r = self.with(|c| {
			c.req.clear();
			c.req.push(WIPE);
			c.send()?;
			Self::status_or_err(c, "WIPE")
		})?;

		r.map_err(|e| e.into())
	}

	fn auth(&self, _token: &str) -> Result<(), BoxErr> {
		Ok(())
	}

	/// The server's cache report (the server prints HYBRIDSTATS/SPLITSTATS as it builds it).
	fn cache_report(&self) -> Option<CacheReport> {
		let r = self.with(|c| {
			c.req.clear();
			c.req.push(REPORT);
			c.send()?;
			let ok = c.read_u8()?;
			let mut payload = Vec::new();
			if ok == 1 {
				c.read_into(&mut payload)?;
			}
			Ok(payload)
		});

		match r {
			Ok(payload) => decode_report(&payload),
			Err(e) => {
				eprintln!("NETCLIENT ERROR: no cache report from the server: {e}");
				None
			},
		}
	}
}

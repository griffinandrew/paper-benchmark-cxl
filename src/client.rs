/*


/*
 * Copyright (c) Kia Shakiba
 *
 * This source code is licensed under the GNU AGPLv3 license found in the
 * LICENSE file in the root directory of this source tree.
 */

use std::{
	fmt::{self, Display},
	time::{Instant, Duration},
};

use clap::ValueEnum;
use crossbeam_channel::Receiver;
use paper_client::{PaperClient, PaperClientError};

use crate::{
	access::{Access, Command},
	stats::Stats,
};

pub type ClientReceiver = Receiver<ClientEvent>;

pub struct BenchmarkClient {
	client: PaperClient,
	events: ClientReceiver,
	stats: Stats,

	client_type: ClientType,
}

#[derive(Debug, Copy, Clone, ValueEnum)]
pub enum ClientType {
	Lookaside,
	ReadThrough,
}

pub enum ClientEvent {
	Ping,
	Access(Access),
}

impl BenchmarkClient {
	pub fn new(
		paper_addr: &str,
		auth: Option<String>,
		events: ClientReceiver,
	) -> Result<Self, PaperClientError> {
		let mut client = PaperClient::new(paper_addr)?;

		if let Some(token) = &auth {
			client.auth(token)?;
		}

		client.wipe()?;

		let benchmark_client = BenchmarkClient {
			client,
			events,
			stats: Stats::default(),

			client_type: ClientType::Lookaside,
		};

		Ok(benchmark_client)
	}

	pub fn with_client_type(mut self, client_type: ClientType) -> Self {
		self.client_type = client_type;
		self
	}

	pub fn run(&mut self) -> Result<Stats, PaperClientError> {
		let max_wait = Duration::from_secs(5);

		while let Ok(event) = self.events.recv_timeout(max_wait) {
			match event {
				ClientEvent::Ping => self.handle_ping()?,
				ClientEvent::Access(access) => self.handle_access(access)?,
			}
		}

		Ok(self.stats.clone())
	}

	fn handle_ping(&mut self) -> Result<(), PaperClientError> {
		let start_time = Instant::now();

		self.client.ping()?;
		self.stats.store_ping_time(start_time);

		Ok(())
	}

	fn handle_access(&mut self, access: Access) -> Result<(), PaperClientError> {
		match self.client_type {
			ClientType::Lookaside => self.handle_lookaside(access),
			ClientType::ReadThrough => self.handle_read_through(access),
		}
	}

	fn handle_lookaside(&mut self, access: Access) -> Result<(), PaperClientError> {
		match access.command {
			Command::Get => {
				let start_time = Instant::now();

				match self.client.get(&access.key) {
					Ok(value) => {
						self.stats.store_get_time(start_time);

						let value: &str = (&value)
							.try_into()
							.map_err(|_| PaperClientError::Internal)?;

						self.stats.store_get_size(value.len() as u64);
					},

					Err(err) if !matches!(err, PaperClientError::CacheError(_)) => {
						return Err(err);
					},

					Err(_) => {
						self.stats.store_get_time(start_time);
					},
				}
			},

			Command::Set => {
				let size = access.value.len() as u64;
				let start_time = Instant::now();

				self.client.set(access.key, access.value, access.ttl)?;

				self.stats.store_set_time(start_time);
				self.stats.store_set_size(size);
			},
		}

		Ok(())
	}

	fn handle_read_through(&mut self, access: Access) -> Result<(), PaperClientError> {
		if access.command != Command::Get {
			return Ok(());
		}

		let get_start_time = Instant::now();

		match self.client.get(&access.key) {
			Ok(value) => {
				self.stats.store_get_time(get_start_time);

				let value: &str = (&value)
					.try_into()
					.map_err(|_| PaperClientError::Internal)?;

				self.stats.store_get_size(value.len() as u64);
			},

			Err(err) if !matches!(err, PaperClientError::CacheError(_)) => {
				return Err(err);
			},

			Err(_) => {
				let size = access.value.len() as u64;
				let set_start_time = Instant::now();

				self.client.set(access.key, access.value, access.ttl)?;
				self.stats.store_set_time(set_start_time);
				self.stats.store_set_size(size);
			},
		}

		Ok(())
	}
}

impl Display for ClientType {
	fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
		let s = match self {
			ClientType::Lookaside => "lookaside",
			ClientType::ReadThrough => "read-through",
		};

		write!(f, "{s}")
	}
}



*/
//use std::sync::{Once};

//static INIT: Once = Once::new(); 


use std::{
    fmt::{self, Display},
    time::{Instant, Duration},
    error::Error,
    sync::Arc,
};

use clap::ValueEnum;
use crossbeam_channel::Receiver;

use crate::{
    access::{Access, Command},
    stats::Stats,
    cache_backend::CacheBackend,
};

pub type ClientReceiver = Receiver<ClientEvent>;

pub struct BenchmarkClient {
    // `Arc`, not `Box`: multiple `BenchmarkClient`s (one per `-c N` client
    // thread) now share one backend/cache instance, matching what `-c N`
    // is supposed to model (N concurrent clients against one cache) --
    // see `CacheBackend`'s own doc comment for why `&self` methods make
    // this safe.
    client: Arc<dyn CacheBackend>,
    events: ClientReceiver,
    stats: Stats,

    client_type: ClientType,
}

#[derive(Debug, Copy, Clone, ValueEnum)]
pub enum ClientType {
    Lookaside,
    ReadThrough,
}

pub enum ClientEvent {
    Ping,
    Access(Access),
    // SCRATCH (bp-promoload): PAPER_BENCH_BATCH > 1 hands records out in runs
    // of consecutive accesses, so a client takes one channel slot per run
    // instead of per record.
    Batch(Vec<Access>),
    // raw (bp-promoload): PAPER_BENCH_RAW=1 -- `n` raw v2 records (18 fixed bytes + key each), decoded here.
    Raw(Vec<u8>, u32),
}

impl BenchmarkClient {
    pub fn new(
        backend: Arc<dyn CacheBackend>,
        auth: Option<String>,
        events: ClientReceiver,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        Self::with_expected_accesses(backend, auth, events, 0)
    }

    /// Same as [`Self::new`], but pre-sizes this client's `Stats` latency
    /// buffers for `expected_accesses` up front -- see `Stats::with_capacity`
    /// for why this matters under a strictly NUMA-bound global allocator.
    /// `0` (what `Self::new` passes) falls back to `Stats::default()`'s
    /// ordinary grow-as-you-go Vecs.
    pub fn with_expected_accesses(
        backend: Arc<dyn CacheBackend>,
        auth: Option<String>,
        events: ClientReceiver,
        expected_accesses: usize,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        if let Some(token) = &auth {
            backend.auth(token)?;
        }

        backend.wipe()?;

        let stats = if expected_accesses > 0 {
            Stats::with_capacity(expected_accesses)
        } else {
            Stats::default()
        };

        Ok(BenchmarkClient {
            client: backend,
            events,
            stats,

            client_type: ClientType::Lookaside, //this should be diff i think.....
        })
    }

    pub fn with_client_type(mut self, client_type: ClientType) -> Self {
        self.client_type = client_type;
        self
    }

    /// Caps retained latency samples for this client's `Stats`. See
    /// `Stats::with_max_samples`; `0` keeps every sample.
    pub fn with_max_latency_samples(mut self, max_samples: usize) -> Self {
        self.stats = std::mem::take(&mut self.stats).with_max_samples(max_samples);
        self
    }


    
    pub fn run(&mut self) -> Result<Stats, Box<dyn Error + Send + Sync>> {
        // net: open this thread's connection to a --remote server now (a no-op for the in-process cache).
        self.client.connect_hint();

        let max_wait = Duration::from_secs(20);

        let mut accesses_handled: u64 = 0;
        // SCRATCH (bp-promoload): open-loop pacing, off unless PAPER_BENCH_CLIENT_RATE is set (see `Pacer`).
        let mut pacer = Pacer::from_env();

        while let Ok(event) = self.events.recv_timeout(max_wait) {
            match event {
                ClientEvent::Ping => self.handle_ping()?,
                ClientEvent::Access(access) => {
                    let due = pacer.wait();
                    // Say WHY the client stops: the error was otherwise dropped silently and
                    // main then panicked on the closed channel. No effect on a run that does not fail.
                    if let Err(e) = self.handle_access(access) {
                        eprintln!("CLIENT ERROR after {accesses_handled} accesses: {e} / {e:?}");
                        return Err(e);
                    }
                    pacer.done(due);
                    accesses_handled += 1;
                },
                ClientEvent::Raw(buf, n) => {
                    let mut at = 0usize;
                    for _ in 0..n {
                        const FIXED: usize = crate::access::V2_FIXED_LEN;
                        let fixed: &[u8; FIXED] = buf[at..at + FIXED].try_into().unwrap();
                        let klen = fixed[9] as usize;
                        let key = buf[at + FIXED..at + FIXED + klen].to_vec();
                        at += FIXED + klen;
                        let mut access = crate::access::Access::from_v2(fixed, key)?;
                        access.ttl = None; // as the replay loop does for every record without --native-time
                        let due = pacer.wait();
                        if let Err(e) = self.handle_access(access) {
                            eprintln!("CLIENT ERROR after {accesses_handled} accesses: {e} / {e:?}");
                            return Err(e);
                        }
                        pacer.done(due);
                        accesses_handled += 1;
                    }
                },
                ClientEvent::Batch(batch) => {
                    for access in batch {
                        let due = pacer.wait();
                        if let Err(e) = self.handle_access(access) {
                            eprintln!("CLIENT ERROR after {accesses_handled} accesses: {e} / {e:?}");
                            return Err(e);
                        }
                        pacer.done(due);
                        accesses_handled += 1;
                    }
                },
            }
        }

        pacer.finish();
        Ok(self.stats.clone())
    }



    /*
    pub fn run(&mut self) -> Result<Stats, Box<dyn Error + Send + Sync>> {
        let max_wait = Duration::from_secs(50);

        loop {
            match self.events.recv_timeout(max_wait) {
                Ok(ClientEvent::Ping) => {
                    if let Err(e) = self.handle_ping() {
                        eprintln!("[client] ping error: {e}");
                        return Err(e);
                    }
                }
                Ok(ClientEvent::Access(access)) => {
                    if let Err(e) = self.handle_access(access) {
                        eprintln!("[client] access error: {e}");
                        return Err(e);
                    }
                }
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    eprintln!("[client] recv timeout - exiting");
                    break;
                }
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                    break;  // normal termination
                }
            }
        }

        Ok(self.stats.clone())
    }
        */

    fn handle_ping(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        let start_time = Instant::now();

        self.client.ping()?;
        self.stats.store_ping_time(start_time);

        Ok(())
    }

    fn handle_access(&mut self, access: Access) -> Result<(), Box<dyn Error + Send + Sync>> {
        match self.client_type {
            ClientType::Lookaside => self.handle_lookaside(access),
            ClientType::ReadThrough => self.handle_read_through(access),
        }
    }

    fn handle_lookaside(&mut self, access: Access) -> Result<(), Box<dyn Error + Send + Sync>> {
        match access.command {
            Command::Get => {
                let start_time = Instant::now();

                match self.client.get(access.key.as_bytes()) {
                    Ok(Some(value)) => {
                        self.stats.store_get_time(start_time);

                        let value: Vec<u8> = value;
                            //.try_into()
                            //.map_err(|_| "Invalid value encoding")?;

                        self.stats.store_get_size(value.len() as u64);
                    },

                    // Ok(None) => cache miss; record time but no value
                    Ok(None) => {
                        self.stats.store_get_time(start_time);
                    },

                    Err(err) => {
                        return Err(err);
                    },
                }
            },

            Command::Set => {
                // `Access::value` now borrows one shared zero buffer (see
                // `access::zero_value`), while `CacheBackend::set` takes
                // ownership, so this is where the bytes get materialized.
                //
                // Deliberately BEFORE `Instant::now()`. The old code paid
                // this allocation in `from_chunk`, outside the timed region;
                // doing it after the clock started would fold an ~16 KB
                // malloc into the measured set latency and silently inflate
                // every set number in the sweep.
                let value = access.value.into_owned().into_boxed_slice();

                let size = value.len() as u64;
                let start_time = Instant::now();

                self.client.set(access.key.as_bytes(), value, access.ttl)?;

                self.stats.store_set_time(start_time);
                self.stats.store_set_size(size);
            },
        }

        Ok(())
    }

    fn handle_read_through(&mut self, access: Access) -> Result<(), Box<dyn Error + Send + Sync>> {
        if access.command != Command::Get {
            return Ok(());
        }

        // USE_GET_INTO=1 takes the per-GET allocation off the measured path by
        // copying into one reused buffer. Diagnostic only: it measures the
        // cache's read cost with the allocator's contribution removed, so the
        // difference between the two modes IS the allocation term.
        if use_get_into() {
            let get_start_time = Instant::now();
            let hit = GET_BUF.with(|b| self.client.get_into(access.key.as_bytes(), &mut b.borrow_mut()))?;

            if hit {
                self.stats.store_get_time(get_start_time);
                // Wrapper probe: the same bracketed span the benchmark medians,
                // sampled on the backend's cadence (its tick advanced this op).
                if crate::cache_backend::wp_enabled()
                    && crate::cache_backend::WP_TICK.with(|c| c.get() & 63 == 1)
                {
                    if let Ok(mut v) = crate::cache_backend::WP_TOTAL.lock() {
                        v.push(get_start_time.elapsed().as_nanos() as u64);
                    }
                }
                let len = GET_BUF.with(|b| b.borrow().len());
                self.stats.store_get_size(len as u64);
            } else {
                // Materialized before the clock starts -- see the note in
                // `handle_lookaside`. Only a miss reaches here, so a hit now
                // never touches the value bytes at all.
                let value = access.value.into_owned().into_boxed_slice();

                let size = value.len() as u64;
                let set_start_time = Instant::now();
                self.client.set(access.key.as_bytes(), value, access.ttl)?;
                self.stats.store_set_time(set_start_time);
                self.stats.store_set_size(size);
            }

            return Ok(());
        }

        let get_start_time = Instant::now();

        match self.client.get(access.key.as_bytes()) {
            Ok(Some(value)) => {
                let tl_ns = get_start_time.elapsed().as_nanos() as u64;
                self.stats.store_get_time(get_start_time);

                // pf3 (`PAPER_BENCH_GETHIST=1`): per-tier hit histogram from the cache's thread-local tier note.
                if crate::cache_backend::gethist_enabled() {
                    crate::cache_backend::gethist_record(crate::cache_backend::last_hit_kind(), tl_ns);
                }

                // DIAGNOSTIC (`PAPER_BENCH_DIAG=1`): tier probe AFTER the clock stopped.
                if crate::cache_backend::diag_enabled() {
                    let tier = self.client.tier_fast(access.key.as_bytes());
                    crate::cache_backend::tierlat_record(tier, value.len(), tl_ns);
                    // pf2: per-tier GET-hit latency histogram (quarter-octave buckets), unless GETHIST records it.
                    if !crate::cache_backend::gethist_enabled() {
                        crate::cache_backend::gethist_record(match tier { Some(true) => 0, Some(false) => 1, None => 2 }, tl_ns);
                    }
                }

                let value: Vec<u8> = value;
                    //.try_into()
                    //.map_err(|_| "Invalid value encoding")?;
                //println!("Read-through get hit for key: {}, value length: {}", access.key, value.len());
                //println!("Value content (first 100 bytes or full length if shorter): {:?}", &value[..std::cmp::min(100, value.len())]);

                self.stats.store_get_size(value.len() as u64);
            },

            Ok(None) => {
                // pf2 (`PAPER_BENCH_DIAG=1`): the missing GET's own latency (not in the GET stats, which time hits only).
                if crate::cache_backend::gethist_enabled() || crate::cache_backend::diag_enabled() {
                    crate::cache_backend::gethist_record(3, get_start_time.elapsed().as_nanos() as u64);
                    crate::cache_backend::clear_hit_kind();
                }

                // miss -> perform set to populate backend
                //
                // Materialized before the clock starts -- see the note in
                // `handle_lookaside`.
                let value = access.value.into_owned().into_boxed_slice();

                let size = value.len() as u64;
                let set_start_time = Instant::now();

                self.client.set(access.key.as_bytes(), value, access.ttl)?;

                let sl_ns = set_start_time.elapsed().as_nanos() as u64;
                self.stats.store_set_time(set_start_time);
                self.stats.store_set_size(size);

                // SCRATCH (bp-promoload): SET latency by the tier the value was built in, probed after the clock stopped.
                if crate::cache_backend::diag_enabled() {
                    crate::cache_backend::setlat_record(self.client.tier_fast(access.key.as_bytes()), size as usize, sl_ns);
                }
            },

            Err(err) => {
                return Err(err);
            },
        }

        Ok(())
    }
}

impl Display for ClientType {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let s = match self {
            ClientType::Lookaside => "lookaside",
            ClientType::ReadThrough => "read-through",
        };

        write!(f, "{s}")
    }
}









thread_local! {
    /// One reusable destination buffer per client thread for the `USE_GET_INTO`
    /// path. Grows to the largest value seen and then stops allocating, which
    /// is the entire point: it removes malloc from the measured region.
    static GET_BUF: std::cell::RefCell<Vec<u8>> =
        std::cell::RefCell::new(Vec::with_capacity(1 << 20));
}

/// Whether to measure through `get_into` instead of `get`. Read once.
fn use_get_into() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::var("USE_GET_INTO").map(|v| v == "1").unwrap_or(false))
}


// SCRATCH (bp-promoload): open-loop pacing. With PAPER_BENCH_CLIENT_RATE=<ops/s>, this client starts access i at
// t0 + i/rate (t0 = its first access) whatever the cache does: a slow access makes the following ones start late
// instead of lowering the offered load. Response time = completion - scheduled start, so time spent behind schedule
// counts (no coordinated omission). The GET/SET stats still time service only. Unset or 0: closed loop, as before.
// Client 0 prints OPENLOOP_T every 10 s; the last client to finish prints one OPENLOOP line for all clients.
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};

const OL_BUCKETS: usize = 200;
static OL_HIST: [AtomicU64; OL_BUCKETS] = [const { AtomicU64::new(0) }; OL_BUCKETS];
static OL_STARTED: AtomicUsize = AtomicUsize::new(0);
static OL_FINISHED: AtomicUsize = AtomicUsize::new(0);
static OL_RATE_SUM: AtomicU64 = AtomicU64::new(0);
static OL_OPS: AtomicU64 = AtomicU64::new(0);
static OL_RESP_SUM: AtomicU64 = AtomicU64::new(0);
static OL_LATE_OPS: AtomicU64 = AtomicU64::new(0);
static OL_LATE_SUM: AtomicU64 = AtomicU64::new(0);
static OL_LATE_MAX: AtomicU64 = AtomicU64::new(0);
static OL_SPAN_MAX: AtomicU64 = AtomicU64::new(0);

/// Quarter-octave bucket of `ns` (values 0-3 get their own buckets; 4-7 start at bucket 8).
fn ol_bucket(ns: u64) -> usize {
    if ns < 4 {
        return ns as usize;
    }
    let lz = 63 - ns.leading_zeros() as usize;
    ((lz << 2) | ((ns >> (lz - 2)) & 3) as usize).min(OL_BUCKETS - 1)
}

/// Midpoint of bucket `b` (error at most 1/9 of the value).
fn ol_bucket_mid(b: usize) -> u64 {
    if b < 8 {
        return b as u64;
    }
    let (lz, frac) = ((b >> 2) as u64, (b & 3) as u64);
    let lo = (4 + frac) << (lz - 2);
    let hi = (5 + frac) << (lz - 2);
    (lo + hi) / 2
}

struct Pacer {
    interval_ns: f64,
    t0: Option<Instant>,
    next: u64,
    id: usize,
    hist: Vec<u64>,
    ops: u64,
    resp_sum: u64,
    late_ops: u64,
    late_sum: u64,
    late_max: u64,
    last_late: u64,
    last_done: Option<Instant>,
    last_print: Option<Instant>,
}

impl Pacer {
    fn from_env() -> Self {
        let rate = std::env::var("PAPER_BENCH_CLIENT_RATE")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|r| *r > 0.0)
            .unwrap_or(0.0);
        let on = rate > 0.0;
        let id = if on { OL_STARTED.fetch_add(1, SeqCst) } else { usize::MAX };
        if on {
            OL_RATE_SUM.fetch_add(rate as u64, SeqCst);
            if id == 0 {
                eprintln!("OPENLOOPCONFIG client_rate={rate}");
            }
        }
        Pacer {
            interval_ns: if on { 1e9 / rate } else { 0.0 },
            t0: None,
            next: 0,
            id,
            hist: if on { vec![0; OL_BUCKETS] } else { Vec::new() },
            ops: 0,
            resp_sum: 0,
            late_ops: 0,
            late_sum: 0,
            late_max: 0,
            last_late: 0,
            last_done: None,
            last_print: None,
        }
    }

    /// Waits for this access's scheduled start and returns it; `None` when pacing is off.
    #[inline]
    fn wait(&mut self) -> Option<Instant> {
        if self.interval_ns == 0.0 {
            return None;
        }
        let t0 = *self.t0.get_or_insert_with(Instant::now);
        let due = t0 + Duration::from_nanos((self.next as f64 * self.interval_ns) as u64);
        self.next += 1;
        loop {
            let now = Instant::now();
            if now >= due {
                let late = (now - due).as_nanos() as u64;
                if late > 10_000 {
                    self.late_ops += 1;
                }
                self.late_sum += late;
                self.late_max = self.late_max.max(late);
                self.last_late = late;
                return Some(due);
            }
            let rem = due - now;
            if rem > Duration::from_micros(200) {
                std::thread::sleep(rem - Duration::from_micros(120));
            } else {
                std::hint::spin_loop();
            }
        }
    }

    #[inline]
    fn done(&mut self, due: Option<Instant>) {
        let Some(due) = due else { return };
        let now = Instant::now();
        let ns = (now - due).as_nanos() as u64;
        self.hist[ol_bucket(ns)] += 1;
        self.ops += 1;
        self.resp_sum += ns;
        self.last_done = Some(now);
        if self.id == 0 {
            let lp = *self.last_print.get_or_insert(now);
            if now - lp >= Duration::from_secs(10) {
                self.last_print = Some(now);
                eprintln!(
                    "OPENLOOP_T client=0 t_s={:.1} ops={} behind_ms={:.3} late_frac={:.4}",
                    (now - self.t0.unwrap_or(now)).as_secs_f64(),
                    self.ops,
                    self.last_late as f64 / 1e6,
                    self.late_ops as f64 / self.ops as f64
                );
            }
        }
    }

    fn finish(&mut self) {
        if self.interval_ns == 0.0 {
            return;
        }
        for (b, &c) in self.hist.iter().enumerate() {
            if c > 0 {
                OL_HIST[b].fetch_add(c, SeqCst);
            }
        }
        OL_OPS.fetch_add(self.ops, SeqCst);
        OL_RESP_SUM.fetch_add(self.resp_sum, SeqCst);
        OL_LATE_OPS.fetch_add(self.late_ops, SeqCst);
        OL_LATE_SUM.fetch_add(self.late_sum, SeqCst);
        OL_LATE_MAX.fetch_max(self.late_max, SeqCst);
        if let (Some(t0), Some(ld)) = (self.t0, self.last_done) {
            OL_SPAN_MAX.fetch_max((ld - t0).as_nanos() as u64, SeqCst);
        }
        if OL_FINISHED.fetch_add(1, SeqCst) + 1 != OL_STARTED.load(SeqCst) {
            return;
        }
        let ops = OL_OPS.load(SeqCst).max(1);
        let span = OL_SPAN_MAX.load(SeqCst).max(1) as f64 / 1e9;
        let hist: Vec<u64> = OL_HIST.iter().map(|a| a.load(SeqCst)).collect();
        let pct = |q: f64| {
            let want = (q * ops as f64).ceil() as u64;
            let mut cum = 0;
            for (b, &c) in hist.iter().enumerate() {
                cum += c;
                if cum >= want {
                    return ol_bucket_mid(b);
                }
            }
            ol_bucket_mid(OL_BUCKETS - 1)
        };
        eprintln!(
            "OPENLOOP clients={} offered_ops_s={} ops={} span_s={:.1} achieved_ops_s={:.0} late_frac={:.4} late_mean_us={:.1} late_max_ms={:.3} resp_mean_ns={:.0} resp_p50_ns={} resp_p90_ns={} resp_p99_ns={} resp_p999_ns={} resp_p9999_ns={}",
            OL_STARTED.load(SeqCst),
            OL_RATE_SUM.load(SeqCst),
            ops,
            span,
            ops as f64 / span,
            OL_LATE_OPS.load(SeqCst) as f64 / ops as f64,
            OL_LATE_SUM.load(SeqCst) as f64 / ops as f64 / 1e3,
            OL_LATE_MAX.load(SeqCst) as f64 / 1e6,
            OL_RESP_SUM.load(SeqCst) as f64 / ops as f64,
            pct(0.5),
            pct(0.9),
            pct(0.99),
            pct(0.999),
            pct(0.9999)
        );
    }
}

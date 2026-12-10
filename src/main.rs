
/* 

/* Copyright (c) Kia Shakiba
 *
 * This source code is licensed under the GNU AGPLv3 license found in the
 * LICENSE file in the root directory of this source tree.
 */

mod access;
mod client;
mod stats;

use std::{
	thread,
	sync::Arc,
	io::{self, Seek, SeekFrom},
	path::{Path, PathBuf},
	time::Duration,
};

use clap::Parser;
use crossbeam_channel::bounded;

use kwik::{
	fmt,
	file::{
		FileReader,
		binary::{BinaryReader, SizedChunk},
	},
	progress::{Progress, Tag},
};

use crate::{
	client::{BenchmarkClient, ClientType, ClientEvent},
	access::Access,
	stats::Stats,
};

const PING_TEST_COUNT: u64 = 1_000_000;

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Args {
	#[arg(long, default_value = "127.0.0.1")]
	host: String,

	#[arg(long, default_value_t = 3145)]
	port: u32,

	#[arg(short, long)]
	auth: Option<String>,

	#[arg(short, long)]
	trace_path: Option<PathBuf>,

	//try with 1 client
	#[arg(short, long, default_value_t = 1)] //try with only 1..... ??? 
	clients: u32,

	#[arg(short, long)]
	native_time: bool,

	#[arg(long, default_value_t = ClientType::Lookaside)]
	client_type: ClientType,

	#[arg(long)]
	output_csv: Option<PathBuf>,

	#[arg(long)]
	output_plot: Option<PathBuf>,
}

fn main() {
	let args = Args::parse();

	assert!(args.clients > 0);

	let paper_addr = format!("paper://{}:{}", args.host, args.port);
	let paper_addr = Arc::new(paper_addr);

	let (sender, receiver) = bounded::<ClientEvent>(args.clients as usize);

	println!("Client type: {}", args.client_type);
	println!("Initializing {} client(s)", args.clients);

	let clients = (0..args.clients)
		.map(|_| {
			let paper_addr = paper_addr.clone();
			let receiver = receiver.clone();

			BenchmarkClient::new(&paper_addr, args.auth.clone(), receiver)
				.expect("Could not create client.")
				.with_client_type(args.client_type)
		})
		.collect::<Vec<BenchmarkClient>>();

	let tasks = clients
		.into_iter()
		.map(|mut client| thread::spawn(move || client.run()))
		.collect::<Vec<_>>();

	if args.trace_path.is_none() {
		println!("\nPerforming {} pings", fmt::number(PING_TEST_COUNT));

		let mut progress = Progress::new(PING_TEST_COUNT)
			.with_tag(Tag::Tps)
			.with_tag(Tag::Eta)
			.with_tag(Tag::Time);

		for _ in 0..PING_TEST_COUNT {
			sender.send(ClientEvent::Ping)
				.expect("Could not send ping to client.");

			progress.tick(1);
		}
	}

	if let Some(trace_path) = &args.trace_path {
		if args.native_time {
			let timespan = get_trace_timespan(trace_path)
				.expect("Invalid trace path.");

			println!("\nUsing native access time.");
			println!("Total trace timestamp: {}", fmt::timespan(timespan));
		}

		let reader = BinaryReader::<Access>::from_path(trace_path)
			.expect("Invalid trace path.");

		println!("\nProcessing {} accesses", fmt::number(reader.size() / Access::chunk_size() as u64));

		let mut progress = Progress::new(reader.size())
			.with_tag(Tag::Tps)
			.with_tag(Tag::Eta)
			.with_tag(Tag::Time);

		let mut prev_access_timestamp: Option<u64> = None;

		for mut access in reader {
			if args.native_time {
				let prev_timestamp = prev_access_timestamp.unwrap_or(access.timestamp);

				if prev_timestamp > access.timestamp {
					panic!("Invalid timestamp order.");
				}

				let sleep_duration = Duration::from_millis(access.timestamp - prev_timestamp);
				spin_sleep::sleep(sleep_duration);

				prev_access_timestamp = Some(access.timestamp);
			} else {
				access.ttl = None;
			}

			sender.send(ClientEvent::Access(access))
				.expect("Could not send access to client.");

			progress.tick(Access::chunk_size());
		}
	}

	drop(sender);

	let mut stats = Stats::default();

	for task in tasks {
		stats += task
			.join()
			.expect("Could not terminate client")
			.expect("Error executing client requests");
	}

	stats.print_ping_stats();
	crate::cache_backend::wp_report();
	stats.print_get_stats();
	stats.print_set_stats();

	if args.output_csv.is_some() || args.output_plot.is_some() {
		println!();
	}

	if let Some(path) = &args.output_csv {
		stats.save_latency_percentiles(path)
			.expect("Could not save latency percentiles.");

		println!("Saved CSV to <{}>.", path.to_str().unwrap_or(""));
	}

	if let Some(path) = &args.output_plot {
		stats.save_latency_plot(path)
			.expect("Could not save latency plot.");

		println!("Saved plot to <{}>.", path.to_str().unwrap_or(""));
	}
}

fn get_trace_timespan<P>(path: P) -> io::Result<u64>
where
	P: AsRef<Path>,
{
	let mut reader = BinaryReader::<Access>::from_path(path)?;
	let first_access = reader.read_chunk()?;

	reader.seek(SeekFrom::End(-(Access::chunk_size() as i64)))?;
	let last_access = reader.read_chunk()?;

	if last_access.timestamp < first_access.timestamp {
		panic!("Invalid timestamp order.");
	}

	Ok(last_access.timestamp - first_access.timestamp)
}








mod access;
mod client;
mod stats;
mod cache_backend;

use std::{
    thread,
    sync::Arc,
    io::{self, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Duration,
};

use clap::Parser;
use crossbeam_channel::bounded;

use kwik::{
    fmt,
    file::{
        FileReader,
        binary::{BinaryReader, SizedChunk},
    },
    progress::{Progress, Tag},
};

use crate::{
    client::{BenchmarkClient, ClientType, ClientEvent},
    access::Access,
    stats::Stats,
    cache_backend::{PaperClientBackend, PaperCacheBackend, CacheBackend},
};

const PING_TEST_COUNT: u64 = 1_000_000;

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Args {
    #[arg(long, default_value = "127.0.0.1")]
    host: String,

    #[arg(long, default_value_t = 3145)]
    port: u32,

    #[arg(short, long)]
    auth: Option<String>,

    #[arg(short, long)]
    trace_path: Option<PathBuf>,

    #[arg(short, long, default_value_t = 4)]
    clients: u32,

    #[arg(short, long)]
    native_time: bool,

    #[arg(long, default_value_t = ClientType::Lookaside)]
    client_type: ClientType,

    #[arg(long)]
    output_csv: Option<PathBuf>,

    #[arg(long)]
    output_plot: Option<PathBuf>,

    /// Use the in-process paper_cache implementation rather than remote paper server
    #[arg(long)]
    use_cache: bool,

    /// Max cache size in bytes for in-process cache (only used when --use-cache is set)
    #[arg(long, default_value_t = 1_000_000_000u64)]
    cache_max_size: u64,
}

fn main() {
    let args = Args::parse();

    assert!(args.clients > 0);

    let paper_addr = format!("paper://{}:{}", args.host, args.port);
    let paper_addr = Arc::new(paper_addr);

    let (sender, receiver) = bounded::<ClientEvent>(args.clients as usize);

    println!("Client type: {}", args.client_type);
    println!("Initializing {} client(s)", args.clients);

    let clients = (0..args.clients)
        .map(|_| {
            let paper_addr = Arc::clone(&paper_addr);
            let receiver = receiver.clone();

            // Build and supply the backend object
            let backend: Box<dyn CacheBackend> = if args.use_cache {
                Box::new(
                    PaperCacheBackend::new(args.cache_max_size)
                        .expect("Could not create PaperCacheBackend"),
                )
            } else {
                Box::new(
                    PaperClientBackend::new(&paper_addr)
                        .expect("Could not create PaperClientBackend"),
                )
            };

            BenchmarkClient::new(backend, args.auth.clone(), receiver)
                .expect("Could not create client.")
                .with_client_type(args.client_type)
        })
        .collect::<Vec<BenchmarkClient>>();

    let tasks = clients
        .into_iter()
        .map(|mut client| thread::spawn(move || client.run()))
        .collect::<Vec<_>>();

    if args.trace_path.is_none() {
        println!("\nPerforming {} pings", fmt::number(PING_TEST_COUNT));

        let mut progress = Progress::new(PING_TEST_COUNT)
            .with_tag(Tag::Tps)
            .with_tag(Tag::Eta)
            .with_tag(Tag::Time);

        for _ in 0..PING_TEST_COUNT {
            sender.send(ClientEvent::Ping)
                .expect("Could not send ping to client.");

            progress.tick(1);
        }
    }

    if let Some(trace_path) = &args.trace_path {
        if args.native_time {
            let timespan = get_trace_timespan(trace_path)
                .expect("Invalid trace path.");

            println!("\nUsing native access time.");
            println!("Total trace timestamp: {}", fmt::timespan(timespan));
        }

        let reader = BinaryReader::<Access>::from_path(trace_path)
            .expect("Invalid trace path.");

        println!("\nProcessing {} accesses", fmt::number(reader.size() / Access::chunk_size() as u64));

        let mut progress = Progress::new(reader.size())
            .with_tag(Tag::Tps)
            .with_tag(Tag::Eta)
            .with_tag(Tag::Time);

        let mut prev_access_timestamp: Option<u64> = None;

        for mut access in reader {
            if args.native_time {
                let prev_timestamp = prev_access_timestamp.unwrap_or(access.timestamp);

                if prev_timestamp > access.timestamp {
                    panic!("Invalid timestamp order.");
                }

                let sleep_duration = Duration::from_millis(access.timestamp - prev_timestamp);
                spin_sleep::sleep(sleep_duration);

                prev_access_timestamp = Some(access.timestamp);
            } else {
                access.ttl = None;
            }

            sender.send(ClientEvent::Access(access))
                .expect("Could not send access to client.");

            progress.tick(Access::chunk_size());
        }
    }

    drop(sender);

    let mut stats = Stats::default();

    for task in tasks {
        stats += task
            .join()
            .expect("Could not terminate client")
            .expect("Error executing client requests");
    }

    stats.print_ping_stats();
crate::cache_backend::wp_report();
    crate::cache_backend::wp_report();
    stats.print_get_stats();
    stats.print_set_stats();

    if args.output_csv.is_some() || args.output_plot.is_some() {
        println!();
    }

    if let Some(path) = &args.output_csv {
        stats.save_latency_percentiles(path)
            .expect("Could not save latency percentiles.");

        println!("Saved CSV to <{}>.", path.to_str().unwrap_or(""));
    }

    if let Some(path) = &args.output_plot {
        stats.save_latency_plot(path)
            .expect("Could not save latency plot.");

        println!("Saved plot to <{}>.", path.to_str().unwrap_or(""));
    }
}

fn get_trace_timespan<P>(path: P) -> io::Result<u64>
where
    P: AsRef<Path>,
{
    // A v2 record has no fixed size to seek back by, so its header keeps the
    // first and last timestamps; `trace_info` reads a v1 file's from its first
    // and last records, as this used to.
    let info = trace_source::trace_info(path)?;

    if info.last_ts < info.first_ts {
        panic!("Invalid timestamp order.");
    }

    Ok(info.last_ts - info.first_ts)
}




*/


//#![cfg_attr(any(feature = "allocator_api", feature = value_dram, feature(allocator_api), feature(clone_from_ref)))]

#![cfg_attr(
    any(feature = "allocator_api", feature = "value_dram"), // 1. The Condition
    feature(allocator_api, clone_from_ref)      // 2. The Attribute to apply
)]
mod access;
mod client;
mod stats;
mod cache_backend;
mod summary;
mod trace_source;
// SCRATCH (bp-promoload, net): network mode: `--serve PORT` (the cache as a TCP server) and `--remote HOST:PORT`.
mod net;

//use paper_cache::allocator::HybridObjects;

//#[cfg(not(feature = "pmem_region_alloc"))]
//#[global_allocator]
//static GLOBAL: paper_cache::allocator::HybridObjects = paper_cache::allocator::HybridObjects;
//static GLOBAL: paper_cache::allocator::RegionHybrid = paper_cache::allocator::RegionHybrid;

//#[global_allocator]
//static GLOBAL: paper_cache::allocator::HybridObjects = paper_cache::allocator::HybridObjects;



use std::{
    thread,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    time::Duration,
    sync::Arc,
};


use clap::Parser;
use crossbeam_channel::bounded;

use kwik::{
    fmt,
    file::binary::SizedChunk,
    progress::{Progress, Tag},
};

use crate::{
    client::{BenchmarkClient, ClientType, ClientEvent},
    access::Access,
    stats::Stats,
    cache_backend::{PaperCacheBackend, CacheBackend},
    summary::RunSummary,
    trace_source::TraceSource,
};

const PING_TEST_COUNT: u64 = 1_000_000;

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Args {
    // kept for compatibility but they are not used when running in-process cache
    #[arg(long, default_value = "127.0.0.1")]
    host: String,

    #[arg(long, default_value_t = 3145)]
    port: u32,

    #[arg(short, long)]
    auth: Option<String>,

    #[arg(short, long)]
    trace_path: Option<PathBuf>,

    #[arg(short, long, default_value_t = 1)]
    clients: u32,

    #[arg(short, long)]
    native_time: bool,

    #[arg(long, default_value_t = ClientType::ReadThrough)]
    client_type: ClientType,

    #[arg(long)]
    output_csv: Option<PathBuf>,

    #[arg(long)]
    output_plot: Option<PathBuf>,

    /// Appends one row per run — policy, miss ratio, latency headlines, and
    /// the cache's aggregate promotion/demotion/eviction totals plus live
    /// tier occupancy — to this CSV, creating it with a header if needed.
    ///
    /// Distinct from `--output-csv`, which writes (and truncates) a
    /// 100-row latency *distribution* for a single run. Point every run of a
    /// sweep at the same `--summary-csv` to accumulate directly comparable
    /// rows in one file.
    #[arg(long)]
    summary_csv: Option<PathBuf>,

    /// Use the in-process paper_cache implementation (default: true)
    #[arg(long, default_value_t = true)]
    use_cache: bool,

    /// Max cache size in bytes for in-process cache (only used when --use-cache is set)
    //#[arg(long, default_value_t = 25_769_803_776u64)] //17_179_869_184 B      25_769_803_776  //over allocate to 25gb... 

    #[arg(long, default_value_t = 25_769_803_776u64)]
    //#[arg(long, default_value_t = 34_359_738_368u64)]
    cache_max_size: u64,

    /// Read the trace from stdin instead of a file, for traces too large to
    /// store locally. A record is 25 bytes and the object values are
    /// synthesized locally, so the stream is only ~3 MB/s at this
    /// benchmark's real throughput:
    ///
    ///   ssh host 'cat /traces/cluster12.bin' | paper-benchmark --trace-stdin ...
    ///
    /// Pass `--trace-records` alongside it; see that flag for why.
    #[arg(long, conflicts_with_all = ["trace_path", "trace_stream"])]
    trace_stdin: bool,

    /// Read the trace from a TCP sender at HOST:PORT, e.g. a remote
    /// `nc -l -p 9999 < trace.bin`. Prefer `--trace-stdin` over ssh unless
    /// you specifically want a raw socket: ssh gives you auth and transport
    /// for free.
    #[arg(long, value_name = "HOST:PORT", conflicts_with_all = ["trace_path", "trace_stdin"])]
    trace_stream: Option<String>,

    /// Bind ADDR:PORT and wait for the machine holding the trace to connect
    /// and push it. Usually easier than --trace-stream: only this side needs
    /// an open port.
    ///
    ///   here:   paper-benchmark --trace-listen 0.0.0.0:9999 --trace-records N ...
    ///   sender: cat /traces/cluster12.bin | nc benchmark-host 9999
    #[arg(long, value_name = "ADDR:PORT", conflicts_with_all = ["trace_path", "trace_stdin", "trace_stream"])]
    trace_listen: Option<String>,

    /// Optional: number of records in a streamed trace (file size / 25).
    ///
    /// Purely cosmetic plus a safety check — it gives the progress bar a
    /// total and an ETA, and lets the run warn if the stream ends early.
    /// Omit it and everything still works; you just get throughput and
    /// elapsed time without a percentage.
    ///
    /// It does NOT need to be exact, and it is not needed for correctness or
    /// performance: latency-buffer pre-sizing is capped internally, so a
    /// huge value cannot cause a huge allocation.
    #[arg(long, value_name = "N")]
    trace_records: Option<u64>,

    /// Stop after this many records. Useful for sampling the head of a huge
    /// streamed trace without replaying all of it — cluster12 is 2.65B
    /// records, roughly 6 hours at this benchmark's throughput.
    #[arg(long, value_name = "N")]
    trace_limit: Option<u64>,

    /// Cap retained latency samples per operation type. 0 (the default)
    /// keeps every sample, which is exact and is what you want unless you
    /// run out of memory.
    ///
    /// Each retained sample is 32 bytes, held once per client and again in
    /// the merged result, so a billion-record trace can want tens of GB just
    /// for latency data. Setting a cap switches to reservoir sampling: an
    /// unbiased sample of the WHOLE run, not just its start.
    ///
    /// Exact regardless of this setting: operation counts, byte totals, miss
    /// ratio, and every tier statistic. Sampled: mean and percentiles. Mean
    /// and p50-p99 stay accurate at any sane cap; the far tail (p9999,
    /// p99999, and especially p100/max) degrades, because those depend on
    /// rare samples the reservoir may not retain. Do not cap if the maximum
    /// latency is the number you care about.
    #[arg(long, value_name = "N", default_value_t = 0)]
    max_latency_samples: usize,

    /// SCRATCH (bp-promoload, net): run as the cache SERVER on 127.0.0.1:PORT: the cache built as the in-process
    /// run builds it, behind paper-server's request loop (`net.rs`); serves until the launcher's SHUTDOWN.
    #[arg(long, value_name = "PORT", conflicts_with = "remote")]
    serve: Option<u16>,

    /// SCRATCH (bp-promoload, net): run as the CLIENT of a `--serve` server at HOST:PORT instead of an in-process
    /// cache: one connection per client thread, one request in flight.
    #[arg(long, value_name = "HOST:PORT")]
    remote: Option<String>,
}


fn prewarm(bytes: usize) {
    let mut v: Vec<u8> = vec![0u8; bytes];  // vec! zeros, which touches every byte
    // Optional but cheap: explicit per-page touch to be sure even if a future
    // allocator quirk skips zeroing.
    let page = 4096usize;
    let mut i = 0;
    while i < bytes {
        unsafe { std::ptr::write_volatile(v.as_mut_ptr().add(i), 0u8); }
        i += page;
    }
    drop(v);  // returns to jemalloc's pool; decay-off keeps it resident
}


#[cfg(feature = "devdax_bump")]
fn init_storage() {
    compile_error!("devdax_bump needs a DAX-backed allocator; the UMF one was removed");
}



fn prefault_fast_tier(buf: &mut [u8]) {
    let ptr = buf.as_mut_ptr() as *mut libc::c_void;
    let len = buf.len();

    // Safety check: madvise requires page-aligned pointers.
    // Vector allocations from jemalloc over 4KB are automatically page-aligned,
    // but this guard ensures the kernel won't reject the call with EINVAL.
    if (ptr as usize) % 4096 != 0 {
        eprintln!("Warning: Buffer is not page-aligned. Falling back to safe manual touch.");
        for page in buf.chunks_mut(4096) {
            page[0] = 0;
        }
        return;
    }

    unsafe {
        // Modern Linux kernels (5.14+) - populates page tables entirely in kernel space
        let mut ret = libc::madvise(ptr, len, libc::MADV_POPULATE_WRITE);
        
        // Fallback for older kernels if MADV_POPULATE_WRITE isn't supported
        if ret != 0 {
            ret = libc::madvise(ptr, len, libc::MADV_WILLNEED);
        }

        if ret != 0 {
            panic!("madvise failed to prefault memory. Error code: {}", ret);
        }
    }
}


fn main() {



    // The slow tier used to be a UMF/TBB pool that had to be constructed and
    // prewarmed here. It is now node-1-bound jemalloc arenas, built lazily on
    // first use, so there is nothing to set up. Note this call fired even in
    // jemalloc builds, which were therefore also creating a 30 GB UMF pool
    // they never allocated from.



    //println!("warmup done (pid {}), attach perf then press enter... ", std::process::id());
    //io::stderr().flush().unwrap();
    //let mut line = String::new();
    //io::stdin().lock().read_line(&mut line).unwrap();
    
    #[cfg(feature = "devdax_bump")] { init_storage(); }

    //#[cfg(not(feature = "allocator_api"))] {
        // Pre-warm the allocator with a large allocation to ensure that the memory is resident and ready for use.
        // This can help reduce latency spikes during the benchmark caused by on-demand memory allocation.
        //prewarm(25_769_803_776); // Pre-warm with 25 GB
    //}

    //let tsc_hz = paper_cache::calibrate_tsc_hz();
    //println!("Starting benchmark...");

    // Prefault disabled: this unconditionally touched 25 GiB up front on every
    // all_dram-feature run regardless of the actual configured cache size,
    // which was skewing SET-latency comparisons (allocations were drawing
    // from an already-resident pool instead of paying real first-touch page
    // fault cost). No config should be prefaulting.
    /*
    #[cfg(feature = "all_dram")] {
        let mut buf = vec![0u8; 25 * 1024 * 1024 * 1024];
        prefault_fast_tier(&mut buf);
    }
    */



    let args = Args::parse();

    // net: the server mode builds the cache, serves it, and returns: nothing of the client below runs.
    if let Some(port) = args.serve {
        crate::net::serve(port, args.cache_max_size);
        return;
    }

    assert!(args.clients > 0);

    let (sender, receiver) = bounded::<ClientEvent>(args.clients as usize);

   // let (sender, receiver) = bounded::<ClientEvent>(2 as usize);

    println!("Client type: {}", args.client_type);
    println!("Initializing {} client(s)", args.clients);

    // One shared cache for every client -- `-c N` is meant to model N
    // concurrent clients against a single cache (matching real deployment
    // via paper-server), not N independent caches. Building a separate
    // `PaperCacheBackend` per client (the previous behavior) silently
    // multiplied the real memory ceiling by N: with `-c 8` and
    // `--cache-max-size 15G`, the true aggregate ceiling was up to 120G
    // (8 independent 15G-capable caches), not 15G, which is what caused
    // real OOM kills under `-c 8` that never happened under `-c 1`. Safe to
    // share now that `CacheBackend`'s methods take `&self` (PaperCache's
    // own methods already do, and are designed for concurrent shared use).
    // `--use-cache` has no real effect either way here (see the comment
    // below) -- both branches already built the same in-process cache.
    // net: the client of a --serve server: no in-process cache at all.
    let backend: Arc<dyn CacheBackend> = if let Some(addr) = args.remote.as_deref() {
        Arc::new(crate::net::RemoteBackend::new(addr).expect("Could not reach the --remote server"))
    } else if args.use_cache {
        Arc::new(
            PaperCacheBackend::new(args.cache_max_size)
                .expect("Could not create PaperCacheBackend"),
        )
    } else {
        // If someone explicitly disables --use-cache, we still create the in-process cache to avoid networking;
        // alternatively we could error here. For now: create the in-process cache anyway.
        Arc::new(
            PaperCacheBackend::new(args.cache_max_size)
                .expect("Could not create PaperCacheBackend"),
        )
    };

    // Exactly one of --trace-path / --trace-stdin / --trace-stream selects
    // where accesses come from; clap's `conflicts_with_all` rejects more
    // than one. `None` means the ping-only mode further below.
    let trace_source: Option<TraceSource> = if args.trace_stdin {
        Some(TraceSource::Stdin)
    } else if let Some(addr) = args.trace_stream.clone() {
        Some(TraceSource::Tcp(addr))
    } else if let Some(addr) = args.trace_listen.clone() {
        Some(TraceSource::Listen(addr))
    } else {
        args.trace_path.clone().map(TraceSource::Path)
    };

    // Rejected up front rather than failing partway in: computing the trace
    // timespan seeks to the last record, which a socket or pipe cannot do.
    if args.native_time {
        if let Some(src) = &trace_source {
            assert!(
                src.is_seekable(),
                "--native-time needs to seek to the trace's last record, which \
                 a streamed trace cannot do; use --trace-path, or drop \
                 --native-time to replay as fast as the cache allows",
            );
        }
    }

    // Pre-size each client's `Stats` latency buffers for roughly its share
    // of the trace, instead of letting them grow via `Vec::push`'s
    // amortized doubling across the whole run. `reader.size()` is already
    // read again below to print "Processing N accesses" before the run
    // starts -- reading it once more here (cheap: `BinaryReader` just
    // stats/opens the file to get its record count, doesn't read the
    // records themselves) lets that same number size these buffers up
    // front, while node 0 is still fresh, rather than paying dozens of
    // reallocations -- the last and largest of which lands at the worst
    // possible time, when node 0 is most fragmented -- spread across the
    // run. See `Stats::with_capacity`'s own doc comment for the full
    // reasoning and the real allocation-failure abort this fixes.
    // A file knows its own length; a stream does not, so `--trace-records`
    // stands in. Both are then capped by `--trace-limit`. Zero means "no
    // idea", and the buffers fall back to growth-by-doubling.
    let expected_total_accesses: usize = match &trace_source {
        // Either format: a v2 file's header carries the count, a v1 file's
        // size divides into 25-byte records.
        Some(TraceSource::Path(path)) => trace_source::trace_info(path)
            .map(|info| info.records)
            .unwrap_or(0) as usize,
        Some(_) => args.trace_records.unwrap_or(0) as usize,
        None => 0,
    };
    let expected_total_accesses = match args.trace_limit {
        Some(limit) if expected_total_accesses > 0 => {
            expected_total_accesses.min(limit as usize)
        },
        Some(limit) => limit as usize,
        None => expected_total_accesses,
    };

    // Capped, because pre-sizing is an optimization and must never become a
    // failure mode. `Stats::with_capacity` reserves the record count in
    // *both* `get_latencies` and `set_latencies`, and `(Instant, Duration)`
    // is 32 bytes -- so an honest count from a big trace asks for an absurd
    // allocation up front: cluster31 (1.34B records) wants 85.8 GB and
    // cluster12 (2.65B) wants 169.6 GB, per `Stats` instance, and there is
    // one of those per client plus the merged accumulator. That aborts
    // immediately rather than helping.
    //
    // The cap keeps the benefit where it exists -- the reallocation storm
    // this was added to avoid happens in the first few million pushes -- and
    // simply stops reserving beyond a point where reserving is absurd.
    // Past the cap the Vec still grows by doubling, which is what it did
    // before any of this existed.
    const MAX_PRESIZED_ACCESSES: usize = 8_000_000; // 256 MB per latency Vec
    let expected_total_accesses = expected_total_accesses.min(MAX_PRESIZED_ACCESSES);
    let expected_accesses_per_client: usize =
        expected_total_accesses / args.clients.max(1) as usize;

    // Same reasoning as the per-client buffers above, applied to the final
    // cross-client accumulator: the post-run merge loop below
    // (`stats += task.join()...`) used to rebuild `stats`'s Vecs from
    // scratch on every single client merge, so the *last* merge needed one
    // huge contiguous allocation sized for the complete combined dataset --
    // confirmed directly, this crashed a real `-c 4` run against the full
    // standard_web.bin trace with a single ~224 MB allocation failure right
    // after the trace itself had already processed cleanly to 100%.
    // Pre-sizing `stats` for the *whole* trace up front, before the run
    // even starts (i.e. before node 0 has had a chance to fragment at all),
    // means that allocation happens here instead, at the best possible
    // time -- see `Stats::with_capacity`/`AddAssign`'s own doc comments.
    let mut stats = Stats::with_capacity(expected_total_accesses)
        .with_max_samples(args.max_latency_samples);

    let clients = (0..args.clients)
        .map(|_| {
            let receiver = receiver.clone();

            BenchmarkClient::with_expected_accesses(
                Arc::clone(&backend),
                args.auth.clone(),
                receiver,
                expected_accesses_per_client,
            )
                .expect("Could not create client.")
                .with_client_type(args.client_type)
                .with_max_latency_samples(args.max_latency_samples)
        })
        .collect::<Vec<BenchmarkClient>>();

    drop(receiver); // drop the original receiver in the main thread since clients have their own clones

    let tasks = clients
        .into_iter()
        .map(|mut client| thread::spawn(move || client.run()))
        .collect::<Vec<_>>();

    // DIAGNOSTIC (`PAPER_BENCH_DIAG=1`): the per-arena sampler. Not started otherwise.
    let jem_t0 = std::time::Instant::now();
    let jem_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let jem_sampler = crate::cache_backend::diag_enabled().then(|| {
        let stop = jem_stop.clone();
        thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                jemarena::sample(jem_t0.elapsed().as_millis(), false);
                for _ in 0..100 {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        })
    });

    if trace_source.is_none() {
        println!("\nPerforming {} pings", fmt::number(PING_TEST_COUNT));

        let mut progress = Progress::new(PING_TEST_COUNT)
            .with_tag(Tag::Tps)
            .with_tag(Tag::Eta)
            .with_tag(Tag::Time);

        for _ in 0..PING_TEST_COUNT {
            sender.send(ClientEvent::Ping)
                .expect("Could not send ping to client.");

            progress.tick(1);
        }
    }

    if let Some(source) = &trace_source {
        if args.native_time {
            // Guarded above: only a file source reaches here.
            let trace_path = args.trace_path.as_ref()
                .expect("--native-time requires --trace-path");

            let timespan = get_trace_timespan(trace_path)
                .expect("Invalid trace path.");

            println!("\nUsing native access time.");
            println!("Total trace timestamp: {}", fmt::timespan(timespan));
        }

        let (accesses, known_records) = source
            .open(args.trace_records, args.trace_limit)
            .unwrap_or_else(|err| panic!("Could not open trace source ({}): {err}", source.describe()));

        match known_records {
            Some(count) => println!("\nProcessing {} accesses from {}",
                fmt::number(count), source.describe()),
            // Deliberately explicit rather than printing a made-up total: an
            // unknown length means no ETA, and saying so beats a progress bar
            // that silently never reaches 100%.
            None => println!("\nProcessing accesses from {} (length unknown -- pass \
                --trace-records for progress and ETA)", source.describe()),
        }

        // Progress is counted in bytes, matching the original file reader's
        // `tick(chunk_size())`, so the total is the record count scaled up.
        // With no count, 0 leaves throughput and elapsed time but no
        // percentage.
        // `Progress::new` asserts a non-zero total, so an unknown-length
        // stream cannot use it at all -- printing a periodic line instead of
        // inventing a fake total, which would show a percentage that is
        // simply wrong.
        let mut progress = known_records.map(|count| {
            Progress::new(count * Access::chunk_size() as u64)
                .with_tag(Tag::Tps)
                .with_tag(Tag::Eta)
                .with_tag(Tag::Time)
        });

        let started = std::time::Instant::now();
        const UNKNOWN_LENGTH_REPORT_EVERY: u64 = 1_000_000;
        // rdx: the bar's set() reads the clock; once per record that was ~12% of the reader thread.
        const PROGRESS_EVERY: u64 = 4096;

        let mut prev_access_timestamp: Option<u64> = None;
        let mut replayed: u64 = 0;

        // SCRATCH (bp-promoload): one channel hand-off per record capped small-object
        // replays near 0.95M records/s at 8 clients (futex/yield storm on a
        // `bounded(clients)` channel). Batching keeps the global record order;
        // only the interleaving across clients coarsens to runs of `batch_len`.
        let batch_len: usize = std::env::var("PAPER_BENCH_BATCH").ok()
            .and_then(|v| v.parse().ok()).filter(|&n: &usize| n > 1 && !args.native_time).unwrap_or(1);
        let mut batch: Vec<Access> = Vec::with_capacity(batch_len);

        // raw (bp-promoload): PAPER_BENCH_RAW=1 -- this thread only frames + checksums the records; the clients
        // decode them (`ClientEvent::Raw`). Same records, order, batches and CRC as the loop below.
        let raw_feed = matches!(source, TraceSource::Path(_))
            && std::env::var("PAPER_BENCH_RAW").is_ok_and(|v| v.trim() == "1")
            && !args.native_time
            && batch_len > 1;
        let accesses: Box<dyn Iterator<Item = Access>> = if raw_feed {
            let TraceSource::Path(path) = source else { unreachable!() };
            eprintln!("BENCHRAW on: batch={batch_len} (records framed + checksummed on the replay thread, decoded on the clients)");
            let fed = trace_source::raw_v2_feed(path, args.trace_limit, batch_len, &mut |buf, n| {
                // No progress ticks here: the loop's end-of-run remainder tick would then overrun the finished bar
                // (kwik panics "Progress bar has been stopped"); the bar just stays at 0 in this mode.
                sender.send(ClientEvent::Raw(buf, n)).expect("Could not send raw batch to client.");
            }).unwrap_or_else(|err| panic!("raw feed: {err}"));
            match fed {
                Some(count) => {
                    replayed = count;
                    Box::new(std::iter::empty())
                },
                None => panic!("PAPER_BENCH_RAW=1 needs a v2 trace file"),
            }
        } else {
            accesses
        };

        for mut access in accesses {
            if args.native_time {
                let prev_timestamp = prev_access_timestamp.unwrap_or(access.timestamp);

                if prev_timestamp > access.timestamp {
                    panic!("Invalid timestamp order.");
                }

                let sleep_duration = Duration::from_millis(access.timestamp - prev_timestamp);
                spin_sleep::sleep(sleep_duration);

                prev_access_timestamp = Some(access.timestamp);
            } else {
                access.ttl = None;
            }

            if batch_len > 1 {
                batch.push(access);
                if batch.len() == batch_len {
                    sender.send(ClientEvent::Batch(std::mem::replace(&mut batch, Vec::with_capacity(batch_len))))
                        .expect("Could not send access batch to client.");
                }
            } else {
                sender.send(ClientEvent::Access(access))
                    .expect("Could not send access to client.");
            }

            replayed += 1;

            match progress.as_mut() {
                Some(progress) => if replayed % PROGRESS_EVERY == 0 {
                    progress.tick(Access::chunk_size() * PROGRESS_EVERY as usize);
                },
                None => if replayed % UNKNOWN_LENGTH_REPORT_EVERY == 0 {
                    let secs = started.elapsed().as_secs_f64();
                    println!(
                        "  {} accesses in {:.0}s ({:.0}/sec)",
                        fmt::number(replayed), secs, replayed as f64 / secs,
                    );
                },
            }
        }

        // rdx: the records since the last tick
        if let Some(progress) = progress.as_mut() {
            progress.tick(Access::chunk_size() * (replayed % PROGRESS_EVERY) as usize);
        }

        if !batch.is_empty() {
            sender.send(ClientEvent::Batch(std::mem::take(&mut batch)))
                .expect("Could not send access batch to client.");
        }

        // A stream can end early -- sender killed, link dropped, trace
        // truncated -- and unlike a short file that is invisible otherwise,
        // since there is no length to check at open time. Report it rather
        // than letting a partial run read as a complete one.
        match known_records {
            Some(expected) if replayed < expected => eprintln!(
                "\nWARNING: trace ended early -- replayed {} of {} expected records ({:.1}%). \
                 Results below cover only that prefix.",
                fmt::number(replayed), fmt::number(expected),
                100.0 * replayed as f64 / expected as f64,
            ),
            _ => println!("\nReplayed {} accesses", fmt::number(replayed)),
        }
    }

    // hfx: clients now stop as soon as the queue is empty instead of idling 20 s,
    // so the counters below are read at replay end. The 20 s hold for the
    // harness's end-of-run snapshot moved to the end of main (PAPER_BENCH_TAIL_S).
    drop(sender);

    for task in tasks {
        stats += task
            .join()
            .expect("Could not terminate client")
            .expect("Error executing client requests");
    }

    // `AddAssign` no longer sorts on every merge (see its own doc comment)
    // -- restore chronological order once here, which is all
    // `save_latency_plot` below actually needs it for.
    stats.sort_by_time();
    let hfx_last_done = std::time::Instant::now();

    stats.print_ping_stats();
    crate::cache_backend::wp_report();
    stats.print_get_stats();
    stats.print_set_stats();

    // hfx: one wall-clock total. Counts every timed operation: GET hits + SETs
    // (read-through counts each miss once, as its SET). Span = first operation's
    // start to the moment the last client finished. Exact, not sampled.
    if let Some(t0) = stats.first_op() {
        let (g, s) = stats.op_counts();
        let span = hfx_last_done.duration_since(t0).as_secs_f64();
        if span > 0.0 {
            println!("\nTOTAL ops/sec (wall):\t{:.0}\t(gets {} + sets {} over {:.3} s)", (g + s) as f64 / span, g, s, span);
        }
    }

    // Read after every client has joined, so the counters cover the whole
    // run. The tier gauges (unlike the monotonic promotion/demotion/eviction
    // totals) are a point-in-time reading republished by paper-cache's
    // `PolicyWorker` once per event-loop pass, so they may lag the final
    // access by up to one polling interval and may still show a small
    // migration backlog as settling.
    let cache_report = backend.cache_report();

    // Sampled here, not at exit: this is peak: every client thread has joined
    // but `backend` is still alive, so the cache still holds its full working
    // set. jemalloc's own atexit `stats_print` runs after the drop, when
    // `allocated` has already fallen to a few MB and the ratios are
    // meaningless. `None` unless the build actually links jemalloc.
    // net: a client's allocator is not the cache's; the server prints its own.
    if let (None, Some(jemalloc_stats)) = (args.remote.as_ref(), paper_cache::jemalloc_stats()) {
        eprintln!("{jemalloc_stats}");
    }

    // pf3: GETHIST prints whenever anything was recorded (PAPER_BENCH_GETHIST=1 or PAPER_BENCH_DIAG=1), not only
    // with the DIAG sampler.
    crate::cache_backend::gethist_report();

    if let Some(jem_sampler) = jem_sampler {
        crate::cache_backend::tierlat_report();
        crate::cache_backend::setlat_report();
        jem_stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = jem_sampler.join();
        jemarena::sample(jem_t0.elapsed().as_millis(), true);
    }

    if let Some(cache_report) = cache_report {
        // With `--trace-stdin` there is no path to name the run from, which left
        // `trace` empty and every sweep row unidentifiable. `TRACE_NAME` lets the
        // caller label a piped run; a real `--trace-path` still wins.
        let trace_label = args.trace_path.as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .or_else(|| std::env::var("TRACE_NAME").ok())
            .unwrap_or_default();

        let run_summary = RunSummary {
            trace: &trace_label,
            clients: args.clients,
            get: stats.get_summary(),
            set: stats.set_summary(),
            cache: cache_report,
        };

        run_summary.print();

        if let Some(path) = &args.summary_csv {
            run_summary.append_csv(path)
                .expect("Could not append run summary CSV.");

            println!("\nAppended summary row to <{}>.", path.to_str().unwrap_or(""));
        }
    }

    if args.output_csv.is_some() || args.output_plot.is_some() {
        println!();
    }

    if let Some(path) = &args.output_csv {
        stats.save_latency_percentiles(path)
            .expect("Could not save latency percentiles.");

        println!("Saved CSV to <{}>.", path.to_str().unwrap_or(""));
    }

    if let Some(path) = &args.output_plot {
        stats.save_latency_plot(path)
            .expect("Could not save latency plot.");

        println!("Saved plot to <{}>.", path.to_str().unwrap_or(""));
    }

    //paper_cache::report_set(tsc_hz);
    //paper_cache::report_get(tsc_hz);

    // hfx: keep the process and cache alive as the old client tail did, so the
    // harness's end snapshot (numa_maps etc., taken 8 s after "Replayed") still
    // runs. Nothing is timed here. The counters printed above were read at replay end;
    // this line shows what the background threads did afterwards.
    let tail_s: u64 = match std::env::var("PAPER_BENCH_TAIL_S") {
        Ok(v) => v.trim().parse().unwrap_or_else(|_| panic!("PAPER_BENCH_TAIL_S={v:?}: want whole seconds")),
        Err(_) => 20,
    };
    if trace_source.is_some() && tail_s > 0 {
        println!("\nHOLD {tail_s} s for the end-of-run snapshot (nothing timed)");
        std::thread::sleep(std::time::Duration::from_secs(tail_s));
        if let Some(h) = backend.cache_report().and_then(|r| r.hybrid) {
            println!("AFTER_HOLD promotions={} demotions={} evictions={}", h.promotions, h.demotions, h.evictions);
        }
    }
}

fn get_trace_timespan<P>(path: P) -> io::Result<u64>
where
    P: AsRef<Path>,
{
    // A v2 record has no fixed size to seek back by, so its header keeps the
    // first and last timestamps; `trace_info` reads a v1 file's from its first
    // and last records, as this used to.
    let info = trace_source::trace_info(path)?;

    if info.last_ts < info.first_ts {
        panic!("Invalid timestamp order.");
    }

    Ok(info.last_ts - info.first_ts)
}

/// DIAGNOSTIC (`PAPER_BENCH_DIAG=1`): per-arena jemalloc counters, sampled every 10 s
/// during the replay (JEMARENA) and once at the end with per-size-class slab
/// utilisation (JEMBIN).
mod jemarena {
    use std::ffi::CString;

    unsafe extern "C" {
        #[link_name = "_rjem_mallctl"]
        fn mallctl(
            name: *const std::os::raw::c_char,
            oldp: *mut std::ffi::c_void,
            oldlenp: *mut usize,
            newp: *mut std::ffi::c_void,
            newlen: usize,
        ) -> std::os::raw::c_int;
    }

    fn read<T: Copy + Default>(name: &str) -> Option<T> {
        let c = CString::new(name).ok()?;
        let mut v = T::default();
        let mut len = std::mem::size_of::<T>();
        let rc = unsafe { mallctl(c.as_ptr(), (&raw mut v).cast(), &raw mut len, std::ptr::null_mut(), 0) };
        (rc == 0).then_some(v)
    }

    fn epoch() {
        let mut e: u64 = 1;
        let mut l = std::mem::size_of::<u64>();
        unsafe {
            mallctl(c"epoch".as_ptr(), (&raw mut e).cast(), &raw mut l, (&raw mut e).cast(), std::mem::size_of::<u64>());
        }
    }

    pub fn sample(t_ms: u128, bins: bool) {
        epoch();
        let page: usize = read("arenas.page").unwrap_or(4096);
        let n: u32 = read("arenas.narenas").unwrap_or(0);
        let nbins: u32 = read("arenas.nbins").unwrap_or(0);

        for i in 0..n {
            let small: usize = read(&format!("stats.arenas.{i}.small.allocated")).unwrap_or(0);
            let large: usize = read(&format!("stats.arenas.{i}.large.allocated")).unwrap_or(0);
            let pactive: usize = read(&format!("stats.arenas.{i}.pactive")).unwrap_or(0);

            if small + large + pactive == 0 {
                continue;
            }

            let pdirty: usize = read(&format!("stats.arenas.{i}.pdirty")).unwrap_or(0);
            let pmuzzy: usize = read(&format!("stats.arenas.{i}.pmuzzy")).unwrap_or(0);
            let resident: usize = read(&format!("stats.arenas.{i}.resident")).unwrap_or(0);
            let mapped: usize = read(&format!("stats.arenas.{i}.mapped")).unwrap_or(0);

            eprintln!(
                "JEMARENA t_ms={t_ms} arena={i} alloc={} small={small} large={large} active={} dirty={} muzzy={} resident={resident} mapped={mapped}",
                small + large,
                pactive * page,
                pdirty * page,
                pmuzzy * page,
            );

            if bins {
                for j in 0..nbins {
                    let curslabs: usize = read(&format!("stats.arenas.{i}.bins.{j}.curslabs")).unwrap_or(0);

                    if curslabs == 0 {
                        continue;
                    }

                    let curregs: usize = read(&format!("stats.arenas.{i}.bins.{j}.curregs")).unwrap_or(0);
                    let nregs: u32 = read(&format!("arenas.bin.{j}.nregs")).unwrap_or(1);
                    let size: usize = read(&format!("arenas.bin.{j}.size")).unwrap_or(0);

                    eprintln!(
                        "JEMBIN arena={i} size={size} curslabs={curslabs} curregs={curregs} nregs={nregs} util={:.4}",
                        curregs as f64 / (curslabs as f64 * nregs as f64),
                    );
                }
            }
        }
    }
}

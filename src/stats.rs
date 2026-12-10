/*
 * Copyright (c) Kia Shakiba
 *
 * This source code is licensed under the GNU AGPLv3 license found in the
 * LICENSE file in the root directory of this source tree.
 */

use std::{
	io,
	ops::AddAssign,
	path::Path,
	time::{Instant, Duration},
};

use statrs::statistics::{Data, OrderStatistics};

use kwik::{
	fmt,
	math,
	table::{
		Table,
		Row,
		Align,
		Style,
	},
	plot::{
		Plot,
		Figure,
		line_plot::{LinePlot, Line},
	},
	file::{
		FileWriter,
		csv::{CsvWriter, RowData, WriteRow},
	},
	tma::TimeMovingAverage,
};

type LatencyData = Data<Vec<f64>>;

/// Which latency series a sample belongs to. Exists only so the reservoir
/// helpers can address one of the three vectors without three near-identical
/// copies of the same logic.
#[derive(Clone, Copy)]
enum SampleTarget { Ping, Get, Set }

#[derive(Debug, Default, Clone)]
pub struct Stats {
	ping_latencies: Vec<(Instant, Duration)>,
	get_latencies: Vec<(Instant, Duration)>,
	set_latencies: Vec<(Instant, Duration)>,

	get_total_size: u64,
	set_total_size: u64,

	/// exm (2026-12-08): the exact sum of every operation's latency, in ns. The reported mean is this over the true
	/// count; the reservoirs above are only for the percentiles (a 100,000-sample mean moved 2-20% between runs).
	get_ns_sum: u128,
	set_ns_sum: u128,
	/// hfx: start of the earliest GET/SET on any client (exact, not sampled).
	first_op: Option<Instant>,
	ping_ns_sum: u128,

	/// Uniform reservoir of returned GET sizes (Algorithm R, same cap as the
	/// latency reservoirs). A mean size is misleading on skewed traces --
	/// cluster13 is p50 123 B against a mean 5,606 B -- so the percentiles are
	/// what make two configs' GET latencies comparable.
	get_size_samples: Vec<u64>,

	/// Cap on retained latency samples per operation type. `0` means
	/// unbounded, which is the historical behavior and stays the default so
	/// nothing changes for traces small enough not to care.
	///
	/// Retaining one sample per operation costs 32 bytes
	/// (`size_of::<(Instant, Duration)>()`), which is fine for a 14M-record
	/// trace and impossible for a billion-record one: cluster12's 534M GETs
	/// and ~378M SETs alone would be ~29 GB of samples, held per client
	/// *and* again in the merged accumulator. Capping trades exact retention
	/// for a bounded footprint; see `store_get_time` for how the sample stays
	/// representative of the whole run rather than just its beginning.
	max_samples: usize,

	/// True operation counts, tracked independently of how many samples are
	/// retained. Reported counts must stay exact even when sampling is on --
	/// `get_count`/`set_count` feed the results CSV, and quietly reporting a
	/// sample count there would corrupt every downstream comparison.
	get_seen: u64,
	set_seen: u64,
	ping_seen: u64,

	/// xorshift64* state for reservoir replacement. Deliberately a local
	/// PRNG rather than a new dependency: the only requirement is that
	/// replacement positions are uniform, and seeding it identically per run
	/// keeps sampling reproducible.
	rng: u64,
}

struct PercentileLatency {
	percentile: usize,

	ping_latency: Option<f64>,
	get_latency: Option<f64>,
	set_latency: Option<f64>,
}

impl Stats {
	/// Pre-sizes `get_latencies`/`set_latencies` instead of letting them
	/// grow via `Vec::push`'s amortized doubling. Over a full trace run
	/// (millions of pushes per client), that doubling means dozens of
	/// progressively larger reallocations spread across the *entire* run,
	/// each one leaving the previous (smaller) buffer's freed space behind
	/// -- on a strictly NUMA-bound allocator (see paper-cache's
	/// `DramMultiArenaObjects`), that accumulates real fragmentation, and
	/// the *final* reallocation (the single largest one, tens of MB) lands
	/// exactly when node 0 is most fragmented: at the very end of the run.
	/// Confirmed directly: this was the actual cause of a real
	/// `memory allocation of N bytes failed` abort under `-c 8` against
	/// the full standard_web.bin trace. Pre-sizing once, up front (when
	/// node 0 is fresh), replaces "many reallocations culminating in one
	/// large one at the worst possible time" with "one allocation at the
	/// best possible time." `expected_accesses` doesn't need to be exact
	/// (the real per-client split isn't perfectly even, and GETs/SETs
	/// aren't the same count) -- it only needs to be in the right order of
	/// magnitude to eliminate most of the incremental regrowth.
	pub fn with_capacity(expected_accesses: usize) -> Self {
		Stats {
			get_latencies: Vec::with_capacity(expected_accesses),
			set_latencies: Vec::with_capacity(expected_accesses),
			..Default::default()
		}
	}

	/// Sorts each latency series by timestamp. `AddAssign` no longer sorts
	/// on every `+=` (see its own doc comment) -- callers merging several
	/// `Stats` via a `for x in xs { total += x }` loop should call this
	/// once, after the loop, only if they actually need chronological order
	/// (currently just `save_latency_plot`'s `get_initial_instant`/
	/// `get_final_instant`, via `first()`/`last()`); `print_*_stats`/
	/// `save_latency_percentiles` compute percentiles from values and don't
	/// care about order.
	pub fn sort_by_time(&mut self) {
		self.ping_latencies.sort_unstable_by_key(|(instant, _)| *instant);
		self.get_latencies.sort_unstable_by_key(|(instant, _)| *instant);
		self.set_latencies.sort_unstable_by_key(|(instant, _)| *instant);
	}

	/// Sets the per-operation retained-sample cap. `0` disables capping.
	pub fn with_max_samples(mut self, max_samples: usize) -> Self {
		self.max_samples = max_samples;
		self
	}

	fn next_rand(&mut self) -> u64 {
		// xorshift64*
		let mut x = if self.rng == 0 { 0x9E37_79B9_7F4A_7C15 } else { self.rng };
		x ^= x >> 12;
		x ^= x << 25;
		x ^= x >> 27;
		self.rng = x;
		x.wrapping_mul(0x2545_F491_4F6C_DD1D)
	}

	/// Records one sample into a reservoir.
	///
	/// Algorithm R: keep everything until the cap, then admit the nth sample
	/// with probability `cap/n`, replacing a uniformly chosen resident. That
	/// is what keeps the retained set a uniform sample of the *entire* run
	/// rather than just its first `cap` operations -- which matters here,
	/// because a cache's early latencies are its cold-start behavior and are
	/// exactly the least representative part of a long trace.
	fn record(&mut self, sample: (Instant, Duration), seen: u64, target: SampleTarget) {
		let cap = self.max_samples;
		let vec = match target {
			SampleTarget::Ping => &mut self.ping_latencies,
			SampleTarget::Get => &mut self.get_latencies,
			SampleTarget::Set => &mut self.set_latencies,
		};

		if cap == 0 || vec.len() < cap {
			vec.push(sample);
			return;
		}

		let r = {
			// Borrow dance: `next_rand` needs `&mut self`, so the index is
			// drawn before re-borrowing the vector.
			let x = self.next_rand();
			x % seen
		};

		if (r as usize) < cap {
			let vec = match target {
				SampleTarget::Ping => &mut self.ping_latencies,
				SampleTarget::Get => &mut self.get_latencies,
				SampleTarget::Set => &mut self.set_latencies,
			};
			vec[r as usize] = sample;
		}
	}

	pub fn store_ping_time(&mut self, instant: Instant) {
		self.ping_seen += 1;
		let seen = self.ping_seen;
		let took = instant.elapsed();

		// exm: every operation counts toward the exact mean; the reservoir below is a sample for the percentiles.
		self.ping_ns_sum += took.as_nanos();
		self.record((instant, took), seen, SampleTarget::Ping);
	}

	pub fn store_get_time(&mut self, instant: Instant) {
		if self.first_op.is_none() { self.first_op = Some(instant); }
		self.get_seen += 1;
		let seen = self.get_seen;
		let took = instant.elapsed();

		// exm: every operation counts toward the exact mean; the reservoir below is a sample for the percentiles.
		self.get_ns_sum += took.as_nanos();
		self.record((instant, took), seen, SampleTarget::Get);
	}

	pub fn store_get_size(&mut self, size: u64) {
		self.get_total_size += size;

		// Same Algorithm R as `record`, over hit sizes.
		let cap = self.max_samples;
		if cap == 0 || self.get_size_samples.len() < cap {
			self.get_size_samples.push(size);
		} else {
			let seen = self.get_seen.max(1);
			let r = (self.next_rand() % seen) as usize;
			if r < cap {
				self.get_size_samples[r] = size;
			}
		}
	}

	/// Uniformly reduces one sample set to `cap` entries, by repeatedly
	/// swapping a randomly chosen survivor into the tail and truncating --
	/// a partial Fisher-Yates, so every retained sample had equal chance of
	/// selection.
	fn trim_to(&mut self, cap: usize, target: SampleTarget) {
		loop {
			let len = match target {
				SampleTarget::Ping => self.ping_latencies.len(),
				SampleTarget::Get => self.get_latencies.len(),
				SampleTarget::Set => self.set_latencies.len(),
			};

			if len <= cap {
				return;
			}

			let keep = (self.next_rand() % len as u64) as usize;

			let vec = match target {
				SampleTarget::Ping => &mut self.ping_latencies,
				SampleTarget::Get => &mut self.get_latencies,
				SampleTarget::Set => &mut self.set_latencies,
			};

			vec.swap(keep, len - 1);
			vec.truncate(len - 1);
		}
	}

	pub fn store_set_time(&mut self, instant: Instant) {
		if self.first_op.is_none() { self.first_op = Some(instant); }
		self.set_seen += 1;
		let seen = self.set_seen;
		let took = instant.elapsed();

		// exm: every operation counts toward the exact mean; the reservoir below is a sample for the percentiles.
		self.set_ns_sum += took.as_nanos();
		self.record((instant, took), seen, SampleTarget::Set);
	}

	pub fn store_set_size(&mut self, size: u64) {
		self.set_total_size += size;
	}

	pub fn print_ping_stats(&self) {
		print_stats("PING", &self.ping_latencies, self.ping_seen, self.ping_ns_sum);
	}

	pub fn print_get_stats(&self) {
		print_stats("GET", &self.get_latencies, self.get_seen, self.get_ns_sum);

		if self.get_latencies.is_empty() {
			return;
		}

		// Divided by the true operation count, not the retained-sample
		// count: `get_total_size` accumulates over every operation, so
		// pairing it with a sample count would inflate the average by
		// exactly the sampling ratio.
		let avg_size = (self.get_total_size as f64 / self.get_seen.max(1) as f64) as u64;

		// Size DISTRIBUTION of hits. Printed beside the mean because on a
		// skewed trace the two say very different things, and because a
		// latency percentile is only comparable across configs when the
		// corresponding size percentile is too.
		let size_line = {
			let mut s = self.get_size_samples.clone();
			if s.is_empty() {
				String::new()
			} else {
				s.sort_unstable();
				let q = |f: f64| -> u64 {
					let i = ((s.len() as f64 - 1.0) * f).round() as usize;
					s[i.min(s.len() - 1)]
				};
				format!(
					"GET size pcts:\tp1 {} | p25 {} | p50 {} | p75 {} | p90 {} | p99 {} B  (n={})\n",
					q(0.01), q(0.25), q(0.50), q(0.75), q(0.90), q(0.99), s.len()
				)
			}
		};

		println!(
			"{}Avg GET size:\t{} ({} B)",
			size_line,
			fmt::memory(avg_size, Some(2)),
			fmt::number(avg_size),
		);

		// Estimated from the sample's mean latency scaled to the true
		// operation count, rather than summing the retained samples
		// directly -- summing a 1-in-100 sample and dividing the *full*
		// byte total by it would report 100x the real bandwidth. With
		// sampling off these are identical.
		// exm: the exact total when it was kept.
		let total_time = match self.get_ns_sum > 0 {
			true => Duration::from_nanos(self.get_ns_sum as u64),
			false => estimated_total_time(&self.get_latencies, self.get_seen),
		};
		let bandwidth = self.get_total_size as f64 / total_time.as_secs_f64();

		println!(
			"Bandwidth:\t{}/s ({} B/s)",
			fmt::memory(bandwidth, Some(2)),
			fmt::number(bandwidth.round()),
		);
	}

	pub fn print_set_stats(&self) {
		print_stats("SET", &self.set_latencies, self.set_seen, self.set_ns_sum);

		if self.set_latencies.is_empty() {
			return;
		}

		let avg_size = (self.set_total_size as f64 / self.set_seen.max(1) as f64) as u64;

		println!(
			"Avg SET size:\t{} ({} B)",
			fmt::memory(avg_size, Some(2)),
			fmt::number(avg_size),
		);

		// exm: the exact total when it was kept.
		let total_time = match self.set_ns_sum > 0 {
			true => Duration::from_nanos(self.set_ns_sum as u64),
			false => estimated_total_time(&self.set_latencies, self.set_seen),
		};
		let bandwidth = self.set_total_size as f64 / total_time.as_secs_f64();

		println!(
			"Bandwidth:\t{}/s ({} B/s)",
			fmt::memory(bandwidth, Some(2)),
			fmt::number(bandwidth.round()),
		);
	}

	pub fn save_latency_percentiles<P>(&self, path: P) -> io::Result<()>
	where
		P: AsRef<Path>,
	{
		let mut headers: Vec<&str> = vec!["Percentile"];

		if !self.ping_latencies.is_empty() {
			headers.push("Ping");
		}

		if !self.get_latencies.is_empty() {
			headers.push("Get");
		}

		if !self.set_latencies.is_empty() {
			headers.push("Set");
		}

		let mut writer = CsvWriter::<PercentileLatency>::from_path(path)?
			.with_headers(&headers)?;

		let ping_latencies = self.ping_latencies
			.iter()
			.map(|(_, duration)| duration.as_nanos() as f64)
			.collect::<Vec<_>>();

		let get_latencies = self.get_latencies
			.iter()
			.map(|(_, duration)| duration.as_nanos() as f64)
			.collect::<Vec<_>>();

		let set_latencies = self.set_latencies
			.iter()
			.map(|(_, duration)| duration.as_nanos() as f64)
			.collect::<Vec<_>>();

		let mut ping_data = Data::new(ping_latencies);
		let mut get_data = Data::new(get_latencies);
		let mut set_data = Data::new(set_latencies);

		for percentile in 1..=100 {
			let ping_latency = if !self.ping_latencies.is_empty() {
				Some(ping_data.percentile(percentile))
			} else {
				None
			};

			let get_latency = if !self.get_latencies.is_empty() {
				Some(get_data.percentile(percentile))
			} else {
				None
			};

			let set_latency = if !self.set_latencies.is_empty() {
				Some(set_data.percentile(percentile))
			} else {
				None
			};

			let percentile_latency = PercentileLatency {
				percentile,

				ping_latency,
				get_latency,
				set_latency,
			};

			writer.write_row(&percentile_latency)?;
		}

		Ok(())
	}

	pub fn save_latency_plot<P>(&self, path: P) -> io::Result<()>
	where
		P: AsRef<Path>,
	{
		let mut plot = LinePlot::default()
			.with_title("Paper latency")
			.with_x_label("Time (s)")
			.with_y_label("Latency (us)")
			.with_x_min(0)
			.with_y_min(0);

		let mut ping_line = Line::default().with_label("Ping");
		let mut get_line = Line::default().with_label("Get");
		let mut set_line = Line::default().with_label("Set");

		if let Some((initial_instant, final_instant)) = self.get_initial_instant().zip(self.get_final_instant()) {
			plot.set_x_max(final_instant.duration_since(initial_instant).as_secs_f64());

			let mut ping_tma = TimeMovingAverage::default();
			let mut get_tma = TimeMovingAverage::default();
			let mut set_tma = TimeMovingAverage::default();

			for (instant, duration) in &self.ping_latencies {
				ping_tma.push(*instant, duration.as_nanos());
			}

			for (instant, duration) in &self.get_latencies {
				get_tma.push(*instant, duration.as_nanos());
			}

			for (instant, duration) in &self.set_latencies {
				set_tma.push(*instant, duration.as_nanos());
			}

			let window = final_instant.duration_since(initial_instant) / 50;

			for (instant, value) in ping_tma.window_iter(window) {
				ping_line.push(
					instant.duration_since(initial_instant).as_secs_f64(),
					value,
				);
			}

			for (instant, value) in get_tma.window_iter(window) {
				get_line.push(
					instant.duration_since(initial_instant).as_secs_f64(),
					value,
				);
			}

			for (instant, value) in set_tma.window_iter(window) {
				set_line.push(
					instant.duration_since(initial_instant).as_secs_f64(),
					value,
				);
			}
		}

		if !ping_line.is_empty() {
			plot.line(ping_line);
		}

		if !get_line.is_empty() {
			plot.line(get_line);
		}

		if !set_line.is_empty() {
			plot.line(set_line);
		}

		let mut figure = Figure::default();

		figure.add(plot);
		figure.save(path)
	}

	fn get_initial_instant(&self) -> Option<Instant> {
		let ping_initial_instant = self.ping_latencies.first().map(|(instant, _)| *instant);
		let get_initial_instant = self.get_latencies.first().map(|(instant, _)| *instant);
		let set_initial_instant = self.set_latencies.first().map(|(instant, _)| *instant);

		let instants = &[ping_initial_instant, get_initial_instant, set_initial_instant]
			.iter()
			.flatten()
			.copied()
			.collect::<Vec<_>>();

		math::min(instants).copied()
	}

	fn get_final_instant(&self) -> Option<Instant> {
		let ping_final_instant = self.ping_latencies.last().map(|(instant, _)| *instant);
		let get_final_instant = self.get_latencies.last().map(|(instant, _)| *instant);
		let set_final_instant = self.set_latencies.last().map(|(instant, _)| *instant);

		let instants = &[ping_final_instant, get_final_instant, set_final_instant]
			.iter()
			.flatten()
			.copied()
			.collect::<Vec<_>>();

		math::max(instants).copied()
	}
}

impl AddAssign for Stats {
	// Extends in place instead of the previous `merge_times` (rebuild a
	// brand-new Vec from empty, `extend_from_slice(self)` then
	// `extend_from_slice(rhs)`, re-sorting on every single call): merging N
	// clients' Stats via a `for task in tasks { stats += ... }` loop called
	// this once per client, and rebuilding from scratch each time meant the
	// *entire* running total got copied into a fresh allocation on every
	// call, not just the new client's data -- and the final call needed one
	// single contiguous allocation sized for the *complete* combined
	// dataset (confirmed directly: a real `-c 4` run against the full
	// standard_web.bin trace processed 100% of the trace cleanly, then
	// aborted with a single ~224 MB allocation failure right here, in the
	// post-run merge, on a strictly NUMA-bound allocator already fragmented
	// by a full run's worth of cache churn). Extending in place still needs
	// to reallocate when capacity runs out, but only copies what's already
	// there once per growth step rather than rebuilding from empty every
	// time -- and callers that pre-size the destination up front (see
	// `Stats::with_capacity`, used for the final accumulator in `main.rs`)
	// can avoid that growth entirely. Sorting is deliberately *not* done
	// here anymore either, for the same reason -- see `Stats::sort_by_time`.
	fn add_assign(&mut self, rhs: Self) {
		// True counts always add, independently of how many samples each
		// side retained.
		self.ping_seen += rhs.ping_seen;
		self.get_seen += rhs.get_seen;
		self.set_seen += rhs.set_seen;

		// exm: the exact latency totals add like the counts.
		self.ping_ns_sum += rhs.ping_ns_sum;
		self.get_ns_sum += rhs.get_ns_sum;
		self.set_ns_sum += rhs.set_ns_sum;
		self.first_op = match (self.first_op, rhs.first_op) { (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b) };

		if self.max_samples == 0 {
			self.max_samples = rhs.max_samples;
		}

		self.ping_latencies.reserve(rhs.ping_latencies.len());
		self.ping_latencies.extend(rhs.ping_latencies);

		self.get_latencies.reserve(rhs.get_latencies.len());
		self.get_latencies.extend(rhs.get_latencies);

		self.set_latencies.reserve(rhs.set_latencies.len());
		self.set_latencies.extend(rhs.set_latencies);

		self.get_total_size += rhs.get_total_size;
		self.get_size_samples.extend_from_slice(&rhs.get_size_samples);
		self.set_total_size += rhs.set_total_size;

		// Merging two reservoirs can overshoot the cap; trim uniformly at
		// random so the merged set stays a uniform sample rather than
		// favouring whichever client merged first.
		if self.max_samples > 0 {
			let cap = self.max_samples;
			self.trim_to(cap, SampleTarget::Ping);
			self.trim_to(cap, SampleTarget::Get);
			self.trim_to(cap, SampleTarget::Set);
		}
	}
}

/// Scalar per-operation numbers for one run, in the shape a summary CSV row
/// wants: one value per column rather than the distribution tables
/// `print_get_stats`/`print_set_stats` render to stdout.
#[derive(Debug, Default, Clone, Copy)]
pub struct OpSummary {
	pub count: u64,
	pub mean_ns: f64,
	pub p50_ns: f64,
	pub p99_ns: f64,
	pub p99999_ns: f64,
	/// The largest latency observed *in the sample*. With `--max-latency-samples`
	/// set this is a sampled maximum, not the run's true maximum.
	pub p100_ns: f64,
	pub total_bytes: u64,
	/// Operations per second over the wall-clock span the samples cover.
	pub ops_per_sec: f64,
	/// Mean bytes per operation, from the true count rather than the sample.
	pub avg_size: f64,
}

/// `true_count` is the real number of operations; `times` may be a bounded
/// sample of them. Latency statistics come from the sample, the reported
/// count never does -- see `Stats::max_samples`.
fn summarize(times: &[(Instant, Duration)], total_bytes: u64, true_count: u64, exact_ns: u128) -> OpSummary {
	if times.is_empty() {
		return OpSummary::default();
	}

	let latencies = times
		.iter()
		.map(|(_, duration)| duration.as_nanos() as f64)
		.collect::<Vec<_>>();

	let count = true_count;
	// exm: the exact mean over every operation when the total was kept; the sample's mean otherwise.
	let mean_ns = match exact_ns > 0 && true_count > 0 {
		true => exact_ns as f64 / true_count as f64,
		false => latencies.iter().sum::<f64>() / latencies.len() as f64,
	};
	let p100_ns = latencies.iter().copied().fold(0.0_f64, f64::max);

	// Wall span the samples cover. Reservoir sampling keeps a spread across the
	// whole run, so first-to-last approximates its duration even when sampled;
	// with sampling off it is exact.
	let span = times
		.iter()
		.map(|(at, _)| *at)
		.max()
		.zip(times.iter().map(|(at, _)| *at).min())
		.map(|(hi, lo)| hi.duration_since(lo).as_secs_f64())
		.unwrap_or(0.0);

	let ops_per_sec = if span > 0.0 { count as f64 / span } else { 0.0 };
	let avg_size = if count > 0 { total_bytes as f64 / count as f64 } else { 0.0 };

	// `Data::quantile` needs `&mut` (it sorts in place), hence the separate
	// binding rather than chaining off the collect above.
	let mut data = Data::new(latencies);
	let p50_ns = data.quantile(0.50);
	let p99_ns = data.quantile(0.99);
	let p99999_ns = data.quantile(0.99999);

	OpSummary {
		count,
		mean_ns,
		p50_ns,
		p99_ns,
		p99999_ns,
		p100_ns,
		total_bytes,
		ops_per_sec,
		avg_size,
	}
}

impl Stats {
	/// hfx: exact first-operation start and the true GET/SET counts.
	pub fn first_op(&self) -> Option<Instant> { self.first_op }
	pub fn op_counts(&self) -> (u64, u64) { (self.get_seen, self.set_seen) }

	/// Same GET numbers `print_get_stats` prints, as scalars.
	pub fn get_summary(&self) -> OpSummary {
		summarize(&self.get_latencies, self.get_total_size, self.get_seen, self.get_ns_sum)
	}

	/// Same SET numbers `print_set_stats` prints, as scalars.
	pub fn set_summary(&self) -> OpSummary {
		summarize(&self.set_latencies, self.set_total_size, self.set_seen, self.set_ns_sum)
	}
}

/// Total wall time across all operations, estimated from a possibly-sampled
/// latency set. Exact when sampling is off (the sample *is* every operation).
fn estimated_total_time(times: &[(Instant, Duration)], true_count: u64) -> Duration {
	let sum = times.iter().map(|(_, d)| d).sum::<Duration>();

	if times.is_empty() || true_count as usize == times.len() {
		return sum;
	}

	sum.mul_f64(true_count as f64 / times.len() as f64)
}

fn print_stats(label: &'static str, times: &[(Instant, Duration)], true_count: u64, exact_ns: u128) {
	let latencies = times
		.iter()
		.map(|(_, duration)| duration.as_nanos() as f64)
		.collect::<Vec<_>>();

	let mut data = Data::new(latencies);

	if data.is_empty() {
		return;
	}

	println!("\n*** {label} stats ***\n");

	println!("{label} count:\t{}", true_count);

	if (true_count as usize) != data.len() {
		println!(
			"{label} latency samples:\t{} (reservoir-sampled; counts and \
			 totals above are exact)",
			data.len(),
		);
	}

	print_dist(&mut data);
	print_simple_stats(label, &data, true_count, exact_ns);
}

fn print_dist(data: &mut LatencyData) {
	let mut table = Table::default();

	let quantiles: &[f64] = &[
		0.5,
		0.75,
		0.90,
		0.95,
		0.99,
		0.999,
		0.9999,
		0.99999,
		1.0,
	];

	let mut header = Row::default();
	let mut row = Row::default();

	for quantile in quantiles {
		let multiplier = match quantile {
			0.999 => 1000.0,
			0.9999 => 10000.0,
			0.99999 => 100000.0,
			_ => 100.0,
		};

		let label = format!("p{}", (quantile * multiplier).round());
		let value = format!("{:.0}ns", data.quantile(*quantile));

		header = header.push(label, Align::Center, Style::Bold);
		row = row.push(value, Align::Center, Style::Normal);
	}

	table.set_header(header);
	table.add_row(row);

	let mut stdout = io::stdout().lock();
	table.print(&mut stdout);
}

fn print_simple_stats(label: &'static str, data: &LatencyData, true_count: u64, exact_ns: u128) {
	let sample_time = data
		.iter()
		.sum::<f64>();
	let sample_mean = sample_time / data.len() as f64;

	// exm: the mean over EVERY operation when the exact total was kept; the retained sample's mean on its own line.
	let exact = exact_ns > 0 && true_count > 0;
	let (mean, total_time, n) = match exact {
		true => (exact_ns as f64 / true_count as f64, exact_ns as f64, true_count as f64),
		false => (sample_mean, sample_time, data.len() as f64),
	};

	println!(
		"\n{label} avg latency:\t{}ns",
		mean.round(),
	);

	if exact {
		println!(
			"{label} sample-mean latency ({} retained):\t{}ns (the avg above is exact: every operation)",
			data.len(),
			sample_mean.round(),
		);
	}


	// for ms
	//let rate = data.len() as f64 / (total_time / 1_000_000.0);

	// want as nanos
	let rate = n / (total_time / 1_000_000_000.0);

	println!(
		"{label}s/sec:\t{}",
		fmt::number(rate as u64),
	);
}



#[cfg(not(feature = "hot_fix"))] //this is wrong... but want to see if it will run ..... 
impl WriteRow for PercentileLatency {
	fn as_row(&self, row: &mut RowData) -> io::Result<()> {
		row.push(self.percentile);

		if let Some(latency) = self.ping_latency {
			row.push(latency);
		}

		if let Some(latency) = self.get_latency {
			row.push(latency);
		}

		if let Some(latency) = self.set_latency {
			row.push(latency);
		}

		Ok(())
	}
}



#[cfg(feature = "hot_fix")] //this is wrong... but want to see if it will run .....
impl WriteRow for PercentileLatency {
	fn as_row(&self, row: &mut RowData) -> () {
		row.push(self.percentile);

		if let Some(latency) = self.ping_latency {
			row.push(latency);
		}

		if let Some(latency) = self.get_latency {
			row.push(latency);
		}

		if let Some(latency) = self.set_latency {
			row.push(latency);
		}

		()
	}
}

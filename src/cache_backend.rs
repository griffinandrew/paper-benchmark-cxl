/*
// New cache backend abstraction + adapters for paper_client and paper_cache
use std::error::Error;

//use paper_client::{PaperClient, PaperClientError};
use paper_cache::{PaperCache, PaperPolicy, CacheError as PcError};

/// Trait that abstracts a cache backend for the benchmark.
/// - get returns Ok(Some(Vec<u8>)) for a cache hit,
///   Ok(None) for a cache miss,
///   Err(..) for fatal/backend errors.
pub trait CacheBackend: Send {
    fn ping(&mut self) -> Result<(), Box<dyn Error + Send + Sync>>;
    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Box<dyn Error + Send + Sync>>;
    fn set(&mut self, key: String, value: Vec<u8>, ttl: Option<u32>) -> Result<(), Box<dyn Error + Send + Sync>>;
    fn wipe(&mut self) -> Result<(), Box<dyn Error + Send + Sync>>;
    fn auth(&mut self, token: &str) -> Result<(), Box<dyn Error + Send + Sync>>;
}

/// Adapter around the existing paper_client to expose CacheBackend.
pub struct PaperClientBackend {
    //inner: PaperClient,
    inner: (should be like paper cache.....)
}

impl PaperClientBackend {
    pub fn new(addr: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        //let client = PaperClient::new(addr).map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?;


        Ok(PaperClientBackend { inner: client })

    }
}

impl CacheBackend for PaperClientBackend {
    fn ping(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        // Map any successful ping result to ()
        self.inner
            .ping()
            .map(|_| ())
            .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
    }

    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Box<dyn Error + Send + Sync>> {
        match self.inner.get(key) {
            Ok(v) => {
                // Try to convert returned value to bytes.
                // Most value types used by clients (Vec<u8>, bytes::Bytes, etc.) support as_ref() -> &[u8].
                // This clones the bytes into a Vec<u8>.
                let bytes = v;
                Ok(Some(bytes.to_vec()))
            }
            Err(err) => match err {
                PaperClientError::CacheError(_) => Ok(None),
                other => Err(Box::new(other) as Box<dyn Error + Send + Sync>),
            },
        }
    }

    fn set(&mut self, key: String, value: Vec<u8>, ttl: Option<u32>) -> Result<(), Box<dyn Error + Send + Sync>> {
        // paper_client::set accepts Box<[u8]> in the original benchmark; convert Vec to boxed slice.
        self.inner
            .set(key, value.into_boxed_slice(), ttl)
            .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
    }

    fn wipe(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.inner.wipe().map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
    }

    fn auth(&mut self, token: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.inner.auth(token).map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
    }
}

/// Adapter around your in-process paper_cache library.
/// Uses PaperCache<TraceKey, paper_cache::BufferDRAM> internally and converts to/from Vec<u8> for the trait.
pub struct PaperCacheBackend {
    inner: PaperCache<TraceKey, paper_cache::BufferDRAM>,
}

impl PaperCacheBackend {
    pub fn new(max_size: u64) -> Result<Self, Box<dyn Error + Send + Sync>> {
        // default to a single LFU policy; adjust if you want CLI policy selection
        let cache = PaperCache::<TraceKey, paper_cache::BufferDRAM>::new(max_size, &[PaperPolicy::Lfu], PaperPolicy::Lfu)
            .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?;
        Ok(PaperCacheBackend { inner: cache })
    }
}

impl CacheBackend for PaperCacheBackend {
    fn ping(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        // in-process cache: no-op
        Ok(())
    }

    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Box<dyn Error + Send + Sync>> {

        match self.inner.get(key) {
            Ok(boxed) => {
                // boxed is Box<[u8]>; convert to Vec<u8> and return
                Ok(Some(boxed))
            }
            Err(err) => match err {
                PcError::KeyNotFound => Ok(None),
                other => Err(Box::new(other) as Box<dyn Error + Send + Sync>),
            },
        }
    }

    fn set(&mut self, key: String, value: Vec<u8>, ttl: Option<u32>) -> Result<(), Box<dyn Error + Send + Sync>> {
        let boxed: Box<[u8]> = value.into_boxed_slice();
        self.inner.set(key, &boxed, ttl).map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
    }

    fn wipe(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.inner.wipe().map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
    }

    fn auth(&mut self, _token: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        // no auth for in-process cache
        Ok(())
    }
}




*/



use std::error::Error;

use paper_cache::{PaperCache, PaperPolicy, CacheError as PcError};


#[cfg(feature = "allocator_api")]
use paper_cache::BufferPMEM;


#[cfg(any(feature = "hybrid", feature = "hybrid_lfu", feature = "hybrid_2q", feature = "hybrid_2q_fast_admission", feature = "hybrid_2q_fast_admission_reprieve", feature = "hybrid_fifo", feature = "hybrid_lru_sized", feature = "hybrid_s3_fifo", feature = "hybrid_2q_ghost", feature = "hybrid_s3_fifo_ghost", feature = "hybrid_s3_fifo_ghost_lazy_demotion", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve", feature = "hybrid_lru_lfu"))]
use paper_cache::{TieredBuffer, CacheTierSize};


/// Trait that abstracts a cache backend for the benchmark.
/// - get returns Ok(Some(Vec<u8>)) for a cache hit,
///   Ok(None) for a cache miss,
///   Err(..) for fatal/backend errors.
// `&self`, not `&mut self`: `PaperCacheBackend` (the only real implementor)
// just delegates to `PaperCache`'s own methods, which are already `&self`
// and safe to call concurrently from multiple threads (DashMap-backed,
// `unsafe impl Send + Sync` in paper-cache itself). `&self` here is what
// lets multiple `BenchmarkClient`s share one backend via `Arc` instead of
// each getting its own private `PaperCacheBackend`/`PaperCache` instance
// (previously, `-c N` created N independent caches, each with its own
// worker threads and independently-enforced `cache_max_size` -- the
// aggregate memory ceiling was silently `N * cache_max_size`, not
// `cache_max_size`, which is not what `-c N` is supposed to model).
// `Sync` (not just `Send`) is required for the same reason: `Arc<dyn
// CacheBackend>` is only `Send`/`Sync` itself if the trait object is.
/// The key every backend stores: the request's key as the trace gives it.
/// A v2 trace carries the real (anonymized) key bytes, at their real length;
/// a v1 record's u64 is rendered in decimal (see `access::Access::key`).
///
/// `Box<[u8]>`, as the server's cache is keyed (bp-keys): the protocol's keys
/// are byte strings. The backend is handed each key as `&[u8]` and calls the
/// cache's `*_borrowed` methods (`PaperCache::get_borrowed`, `set_borrowed`), so
/// no key is built for a lookup, and under `thin_header` none for a set. Under
/// the default layout a set builds the one `Box<[u8]>` the header stores.
pub type TraceKey = Box<[u8]>;

pub trait CacheBackend: Send + Sync {
    /// SCRATCH (bp-promoload, net): open this thread's connection now, before the replay (the remote backend's;
    /// nothing for the in-process cache).
    fn connect_hint(&self) {}

    /// DIAGNOSTIC (`PAPER_BENCH_DIAG=1`): whether `key` is in the fast tier now
    /// (`None` when the backend cannot tell). Called OUTSIDE the timed region, and
    /// only when the diagnostics are on.
    fn tier_fast(&self, _key: &[u8]) -> Option<bool> {
        None
    }

    fn ping(&self) -> Result<(), Box<dyn Error + Send + Sync>>;
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Box<dyn Error + Send + Sync>>;

    /// Copies a hit into `out` and returns whether there was one, instead of
    /// allocating a fresh `Vec` per call. Diagnostic -- see
    /// `PaperCache::get_into`. The default implementation falls back to `get`
    /// so a backend that cannot avoid the allocation still compiles and runs.
    fn get_into(&self, key: &[u8], out: &mut Vec<u8>) -> Result<bool, Box<dyn Error + Send + Sync>> {
        match self.get(key)? {
            Some(value) => {
                out.clear();
                out.extend_from_slice(&value);
                Ok(true)
            },
            None => Ok(false),
        }
    }
    fn set(&self, key: &[u8], value: Box<[u8]>, ttl: Option<u32>) -> Result<(), Box<dyn Error + Send + Sync>>;
    fn wipe(&self) -> Result<(), Box<dyn Error + Send + Sync>>;
    fn auth(&self, token: &str) -> Result<(), Box<dyn Error + Send + Sync>>;

    /// End-of-run snapshot of the cache's own view of itself: policy, size
    /// accounting, miss ratio, and — on a hybrid build — the tier-movement
    /// totals and live tier gauges. `None` only if the cache could not
    /// produce a status snapshot at all.
    ///
    /// Deliberately returns benchmark-local structs rather than
    /// `paper_cache::HybridStats`: that type only exists under a hybrid
    /// feature, so naming it in the trait would force every caller
    /// (`main.rs`, `stats.rs`) to carry the same `#[cfg]` cascade. The
    /// 15-way cascade over per-design accessor names lives once, inside
    /// paper-cache (`AtomicStatus::hybrid_stats`), and this reads through
    /// it — so a design added there needs no change here.
    fn cache_report(&self) -> Option<CacheReport>;
}

/// What the cache reports about itself at the end of a run. One row's worth
/// of the summary CSV, minus the client-side latency numbers (which come
/// from `Stats`, not the cache).
#[derive(Debug, Default, Clone)]
pub struct CacheReport {
    /// The active eviction policy's string form (e.g. `lru-compact-hybrid`,
    /// `s3-fifo-lazy-demotion-reprieve-compact-hybrid-0.1`) — this is what
    /// identifies which design produced the row, read from the cache itself
    /// rather than reconstructed from a `#[cfg]` cascade here.
    pub policy: String,

    pub max_size: u64,
    pub used_size: u64,
    pub num_objects: u64,
    pub rss: u64,
    pub hwm: u64,
    pub total_gets: u64,
    pub total_sets: u64,
    pub miss_ratio: f64,

    /// Configured fast-tier byte budget; `None` on a non-hybrid build.
    pub fast_tier_bytes: Option<u64>,

    /// `None` on a non-hybrid (single-tier) build, where tier movement
    /// doesn't exist as a concept.
    pub hybrid: Option<HybridStatsSnapshot>,
}

/// Snapshot of `paper_cache::HybridStats`, decoupled from the hybrid
/// features so the `CacheBackend` trait signature stays unconditional.
#[derive(Debug, Default, Clone, Copy)]
pub struct HybridStatsSnapshot {
    pub promotions: u64,
    pub demotions: u64,
    pub evictions: u64,
    pub fast_bytes_used: u64,

    /// DRAM reserved for shared per-object metadata across both tiers. Kept
    /// apart from `fast_bytes_used`, which is object bytes only: the fast
    /// tier's real DRAM footprint is the two summed, and it is this term that
    /// caps how many objects fit regardless of their size.
    pub fast_metadata_bytes: u64,

    pub slow_bytes_used: u64,
    pub fast_objects: u64,
    pub slow_objects: u64,
}

/// Adapter around your in-process paper_cache library.
/// Uses PaperCache<TraceKey, paper_cache::BufferDRAM> internally and converts to/from Vec<u8> for the trait.

//this will be all_dram config..... need alternative for pmem//// 
//#[cfg(not(feature = "allocator_api",feature = "hybrid" ))]

#[cfg(not(any(feature = "allocator_api", feature = "hybrid", feature = "hybrid_lfu", feature = "hybrid_2q", feature = "hybrid_2q_fast_admission", feature = "hybrid_2q_fast_admission_reprieve", feature = "hybrid_fifo", feature = "hybrid_lru_sized", feature = "hybrid_s3_fifo", feature = "hybrid_2q_ghost", feature = "hybrid_s3_fifo_ghost", feature = "hybrid_s3_fifo_ghost_lazy_demotion", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve", feature = "hybrid_lru_lfu")))]
pub struct PaperCacheBackend {
    inner: PaperCache<TraceKey, paper_cache::BufferDRAM>,
}

#[cfg(feature = "allocator_api")]
pub struct PaperCacheBackend {
    inner: PaperCache<TraceKey, BufferPMEM>,
}

#[cfg(any(feature = "hybrid", feature = "hybrid_lfu", feature = "hybrid_2q", feature = "hybrid_2q_fast_admission", feature = "hybrid_2q_fast_admission_reprieve", feature = "hybrid_fifo", feature = "hybrid_lru_sized", feature = "hybrid_lru_lfu", feature = "hybrid_s3_fifo", feature = "hybrid_2q_ghost", feature = "hybrid_s3_fifo_ghost", feature = "hybrid_s3_fifo_ghost_lazy_demotion", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve"))]
pub struct PaperCacheBackend {
    inner: PaperCache<TraceKey, TieredBuffer>,
}

#[cfg(any(feature = "hybrid", feature = "hybrid_lfu", feature = "hybrid_2q", feature = "hybrid_2q_fast_admission", feature = "hybrid_2q_fast_admission_reprieve", feature = "hybrid_fifo", feature = "hybrid_lru_sized", feature = "hybrid_lru_lfu", feature = "hybrid_s3_fifo", feature = "hybrid_2q_ghost", feature = "hybrid_s3_fifo_ghost", feature = "hybrid_s3_fifo_ghost_lazy_demotion", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve"))]
fn two_q_k_in() -> f64 {
	std::env::var("TWO_Q_K_IN").ok().and_then(|v| v.parse().ok()).unwrap_or(0.1)
}

/// The policy this build's feature historically hard-wired, so existing
/// per-feature build commands run the same design with no environment set.
/// Every arm names the compact twin: paper-cache f1f5d88 removed the
/// non-compact designs, each proven behaviourally identical to its twin but
/// costing 112 B/object of eviction stack against the twin's 72.
#[cfg(any(feature = "hybrid", feature = "hybrid_lfu", feature = "hybrid_2q", feature = "hybrid_2q_fast_admission", feature = "hybrid_2q_fast_admission_reprieve", feature = "hybrid_fifo", feature = "hybrid_lru_sized", feature = "hybrid_lru_lfu", feature = "hybrid_s3_fifo", feature = "hybrid_2q_ghost", feature = "hybrid_s3_fifo_ghost", feature = "hybrid_s3_fifo_ghost_lazy_demotion", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve"))]
#[allow(unreachable_code)]
fn default_policy() -> PaperPolicy {
	#[cfg(feature = "hybrid")]
	{ return PaperPolicy::LruCompactHybrid; }
	#[cfg(feature = "hybrid_lfu")]
	{ return PaperPolicy::LfuCompactHybrid; }
	#[cfg(feature = "hybrid_2q")]
	{ return PaperPolicy::TwoQCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_2q_fast_admission")]
	{ return PaperPolicy::TwoQFastAdmissionCompactHybrid(two_q_k_in()); }
	#[cfg(feature = "hybrid_2q_fast_admission_reprieve")]
	{ return PaperPolicy::TwoQFastAdmissionReprieveCompactHybrid(two_q_k_in()); }
	#[cfg(feature = "hybrid_fifo")]
	{ return PaperPolicy::FifoCompactHybrid; }
	#[cfg(feature = "hybrid_lru_sized")]
	{ return PaperPolicy::LruSizedCompactHybrid; }
	#[cfg(feature = "hybrid_lru_lfu")]
	{ return PaperPolicy::LruLfuCompactHybrid(std::env::var("LRU_LFU_PROMOTE_K").ok().and_then(|v| v.parse().ok()).unwrap_or(3)); }
	#[cfg(feature = "hybrid_s3_fifo")]
	{ return PaperPolicy::S3FifoCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_2q_ghost")]
	{ return PaperPolicy::TwoQGhostCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_s3_fifo_ghost")]
	{ return PaperPolicy::S3FifoGhostCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_s3_fifo_ghost_lazy_demotion")]
	{ return PaperPolicy::S3FifoGhostLazyDemotionCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission")]
	{ return PaperPolicy::S3FifoGhostLazyDemotionFastAdmissionCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint")]
	{ return PaperPolicy::S3FifoGhostLazyDemotionFastAdmissionMidpointCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve")]
	{ return PaperPolicy::S3FifoLazyDemotionFastAdmissionMidpointReprieveCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve")]
	{ return PaperPolicy::S3FifoLazyDemotionFastAdmissionReprieveCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_s3_fifo_lazy_demotion_reprieve")]
	{ return PaperPolicy::S3FifoLazyDemotionReprieveCompactHybrid(0.1); }
	#[cfg(feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve")]
	{ return PaperPolicy::S3FifoLazyDemotionFastAdmissionSplitSlowReprieveCompactHybrid(0.1); }
}

#[cfg(any(feature = "hybrid", feature = "hybrid_lfu", feature = "hybrid_2q", feature = "hybrid_2q_fast_admission", feature = "hybrid_2q_fast_admission_reprieve", feature = "hybrid_fifo", feature = "hybrid_lru_sized", feature = "hybrid_lru_lfu", feature = "hybrid_s3_fifo", feature = "hybrid_2q_ghost", feature = "hybrid_s3_fifo_ghost", feature = "hybrid_s3_fifo_ghost_lazy_demotion", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve"))]
impl PaperCacheBackend {
    pub fn new(max_size: u64) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let fast_tier_gb: f64 = std::env::var("FAST_TIER_GB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(4.0);
        // Binary throughout: `CacheTierSize::Mib` is 2^20 bytes, so a
        // base-10 conversion here would size a nominal 4 GiB tier at
        // 4000 MiB = 4.19 GB. paper-cache went binary in "Make cache and
        // tier sizes binary"; this had not followed.
        let fast_tier_mib = (fast_tier_gb * 1024.0).round() as u64;

        // One binary, any design: PAPER_POLICY overrides the feature default
        // with a policy string ("lru-compact-hybrid", "2q-compact-hybrid-0.1",
        // "s3-fifo-ghost-lazy-demotion-compact-hybrid-0.1", ...).
        let policy = match std::env::var("PAPER_POLICY") {
            Ok(text) => text
                .parse::<PaperPolicy>()
                .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?,
            Err(_) => default_policy(),
        };

        let cache = match policy {
            // The size-split design takes three sizing scalars rather than
            // one, so it needs its own constructor: split the fast budget
            // evenly, threshold from SIZED_THRESHOLD (bytes).
            //
            // `PaperCache::new` rejects it outright, so a missing arm is not a
            // silently-wrong result but a hard `InvalidPolicy` at startup --
            // which is exactly what `lru-sized-compact-hybrid` did until this
            // arm learned about it. Its non-compact twin `LruSizedHybrid`, and
            // `PaperCache::new_sized` with it, went in paper-cache f1f5d88.
            PaperPolicy::LruSizedCompactHybrid => {
                let half_mib = fast_tier_mib / 2;
                let threshold: u64 = std::env::var("SIZED_THRESHOLD")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(16384);
                let small = CacheTierSize::Mib(half_mib);
                let large = CacheTierSize::Mib(half_mib);
                let cut = CacheTierSize::Bytes(threshold);

                PaperCache::<TraceKey, TieredBuffer>::new_sized_compact(max_size, small, large, cut)
            },

            policy => PaperCache::<TraceKey, TieredBuffer>::new(
                max_size,
                CacheTierSize::Mib(fast_tier_mib),
                policy,
            ),
        }
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?;

        Ok(PaperCacheBackend { inner: cache })
    }
}

/*
#[cfg(feature = "allocator_api")]
pub struct PaperCacheBackend {
    inner: PaperCache<TraceKey, paper_cache::BufferDRAM>,
}
*/

#[cfg(not(any(feature = "allocator_api", feature = "hybrid", feature = "hybrid_lfu", feature = "hybrid_2q", feature = "hybrid_2q_fast_admission", feature = "hybrid_2q_fast_admission_reprieve", feature = "hybrid_fifo", feature = "hybrid_lru_sized", feature = "hybrid_s3_fifo", feature = "hybrid_2q_ghost", feature = "hybrid_s3_fifo_ghost", feature = "hybrid_s3_fifo_ghost_lazy_demotion", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve", feature = "hybrid_lru_lfu")))]
impl PaperCacheBackend {
    pub fn new(max_size: u64) -> Result<Self, Box<dyn Error + Send + Sync>> {
        // Policy selectable via PAPER_POLICY so this non-hybrid baseline can be
        // matched to whichever hybrid it is compared against. Defaults to Lfu,
        // the previous hardcoded value.
        // s3-fifo and 2q added so the DRAM baseline can match the s3-fifo/2q
        // hybrids. Params follow the hybrid convention (small-queue ratio 0.1);
        // 2q also needs k_out (the A1out ghost queue), which no hybrid has --
        // 0.5 is the classic Johnson-Shasha value. Both overridable.
        let ratio: f64 = std::env::var("PAPER_POLICY_RATIO")
            .ok().and_then(|v| v.parse().ok()).unwrap_or(0.1);
        let k_out: f64 = std::env::var("PAPER_POLICY_K_OUT")
            .ok().and_then(|v| v.parse().ok()).unwrap_or(0.5);
        let policy = match std::env::var("PAPER_POLICY").ok().as_deref() {
            Some("lru-compact") => PaperPolicy::LruCompact,
            Some("lfu-compact") | None => PaperPolicy::LfuCompact,
            // Everything else is handed to the library's own parser, so any
            // policy `PaperPolicy` knows is runnable by its canonical string
            // ("fifo-compact", "2q-compact-0.25-0.5", "s3-fifo-compact-0.1",
            // ...) without needing an arm added here. The shorthand arms above
            // are kept because they take their ratios from
            // PAPER_POLICY_RATIO/PAPER_POLICY_K_OUT rather than from the name.
            //
            // This replaced a hand-maintained allowlist that four already-
            // landed flat policies were missing, so they could not be run at
            // all. It still panics on a name the parser also rejects: the
            // original `_ => PaperPolicy::Lfu` silently ran a DIFFERENT policy
            // than the one named, producing a full, plausible result
            // attributed to the wrong design.
            Some(other) => other.parse::<PaperPolicy>().unwrap_or_else(|_| {
                panic!("PAPER_POLICY={other} is unknown to this backend and not a policy string")
            }),
        };
        let cache = PaperCache::<TraceKey, paper_cache::BufferDRAM>::new(max_size, &[policy], policy)
            .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?;
        Ok(PaperCacheBackend { inner: cache })
    }
}



#[cfg(feature = "allocator_api")]
impl PaperCacheBackend {
    pub fn new(max_size: u64) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let cache = PaperCache::<TraceKey, BufferPMEM>::new(
            max_size,
            &[PaperPolicy::Lfu],
            PaperPolicy::Lfu,
        )
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?;
        Ok(PaperCacheBackend { inner: cache })
    }
}

impl CacheBackend for PaperCacheBackend {
    #[cfg(feature = "hybrid_lfu")]
    fn tier_fast(&self, key: &[u8]) -> Option<bool> {
        self.inner.tier_of_borrowed(key).map(|tier| matches!(tier, paper_cache::Tier::Fast))
    }

    fn ping(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        // in-process cache: nothing to ping
        Ok(())
    }

    fn get_into(&self, key: &[u8], out: &mut Vec<u8>) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let prof = wp_enabled()
            && WP_TICK.with(|c| {
                let t = c.get();
                c.set(t.wrapping_add(1));
                t & 63 == 0
            });
        let w0 = if prof { Some(std::time::Instant::now()) } else { None };

        let w1 = if prof { Some(std::time::Instant::now()) } else { None };

        let r = self.inner.get_into_borrowed(key, out);
        if let (Some(w0), Some(w1), true) = (w0, w1, r.is_ok()) {
            let w2 = std::time::Instant::now();
            if let Ok(mut v) = WP_PI.lock() {
                v.push([(w1 - w0).as_nanos() as u64, (w2 - w1).as_nanos() as u64]);
            }
        }

        match r {
            Ok(()) => Ok(true),
            Err(PcError::KeyNotFound) => Ok(false),
            Err(other) => Err(Box::new(other) as Box<dyn Error + Send + Sync>),
        }
    }

    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Box<dyn Error + Send + Sync>> {

        match self.inner.get_borrowed(key) {
            Ok(boxed) => {
                //println!("Retrieved object length: {}", boxed.len());
                //Ok(Some(boxed.to_vec()))
                Ok(Some(boxed))
            }
            Err(err) => match err {
                PcError::KeyNotFound => Ok(None),
                other => Err(Box::new(other) as Box<dyn Error + Send + Sync>),
            },
        }
    }

    fn set(&self, key: &[u8], value: Box<[u8]>, ttl: Option<u32>) -> Result<(), Box<dyn Error + Send + Sync>> {
        //let boxed: Box<[u8]> = value.into_boxed_slice();

        #[cfg(feature = "value_dram")] {
            let boxed: Box<[u8], ValueDRAM> = Box::clone_from_ref_in(&value, ValueDRAM);
            self.inner.set_borrowed(key, &boxed, ttl).map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)  
        }

        #[cfg(not(feature = "value_dram"))] {
            //let boxed: Box<[u8]> = value.into_boxed_slice();
            //self.inner.set(key, &boxed, ttl).map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
            self.inner.set_borrowed(key, &value, ttl).map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
        }

        //println!("Set key: {}", key_u64);
        //self.inner.set(key, &boxed, ttl).map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
        //self.inner.set(key, &value, ttl).map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)


    

    }

    fn wipe(&self) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.inner.wipe().map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)
    }

    fn auth(&self, _token: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        // in-process cache has no auth
        Ok(())
    }

    fn cache_report(&self) -> Option<CacheReport> {
        let status = self.inner.status().ok()?;

        // SCRATCH (bp-promoload): the GET path's sampled step timings (`get_stages`), outside every timed region.
        #[cfg(feature = "get_stages")]
        eprintln!("{}", paper_cache::get_stages::report());
        // SCRATCH (bp-promoload): a migration's sampled step timings (`mig_stages`), outside every timed region.
        #[cfg(feature = "mig_stages")]
        eprintln!("{}", paper_cache::mig_stages::report());
        // SCRATCH (bp-promoload): the bytes lane's wake-up timing (`gate_wake`).
        #[cfg(feature = "gate_wake")]
        eprintln!("{}", paper_cache::gate_wake::report());

        // One `#[cfg(any(..))]` over the hybrid features, not one arm per
        // design: `PaperCache::hybrid_stats()`/`fast_tier_size()` are single
        // methods on the shared generic `impl PaperCache<K, TieredBuffer, S>`
        // block regardless of which design is active (paper-cache resolves
        // that internally). Adding a new hybrid design to paper-cache only
        // requires adding its feature name to this list and to `Cargo.toml`.
        #[cfg(any(feature = "hybrid", feature = "hybrid_lfu", feature = "hybrid_2q", feature = "hybrid_2q_fast_admission", feature = "hybrid_2q_fast_admission_reprieve", feature = "hybrid_fifo", feature = "hybrid_lru_sized", feature = "hybrid_s3_fifo", feature = "hybrid_2q_ghost", feature = "hybrid_s3_fifo_ghost", feature = "hybrid_s3_fifo_ghost_lazy_demotion", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve", feature = "hybrid_lru_lfu"))]
        let (fast_tier_bytes, hybrid) = {
            let stats = self.inner.hybrid_stats();

            // Reporting only: runs once, after every client has joined and outside every timed
            // region. Dumps the whole HybridStats (PHYS peak, gate, migration and reconcile
            // counters, fast/slow hits), which the summary below does not print.
            eprintln!("HYBRIDSTATS {stats:?}");
            #[cfg(feature = "tiered_object_map")]
            eprintln!("SPLITSTATS {:?} map_bytes={:?}", self.inner.object_map_split_stats(), self.inner.object_map_bytes());

            // `hybrid_lru_sized` is the one design where `fast_tier_size()`
            // is NOT the whole DRAM budget: it means the SMALL size segment
            // specifically, with the LARGE segment carried separately (see
            // paper-cache's `lru_sized_compact_hybrid_cache` docs). This constructor
            // splits FAST_TIER_GB evenly across the two, so reporting only
            // `fast_tier_size()` here made `fast_bytes_used` (which *is* both
            // segments combined) look like ~195% of budget when it was
            // really ~97%. Summing the two is the honest total.
            #[cfg(feature = "hybrid_lru_sized")]
            let fast_tier_bytes = self.inner.fast_tier_size() + self.inner.large_fast_tier_size();

            #[cfg(not(feature = "hybrid_lru_sized"))]
            let fast_tier_bytes = self.inner.fast_tier_size();

            (
                Some(fast_tier_bytes),
                Some(HybridStatsSnapshot {
                    promotions: stats.promotions,
                    demotions: stats.demotions,
                    evictions: stats.evictions,
                    fast_bytes_used: stats.fast_bytes_used,
                    fast_metadata_bytes: stats.fast_metadata_bytes,
                    slow_bytes_used: stats.slow_bytes_used,
                    fast_objects: stats.fast_objects,
                    slow_objects: stats.slow_objects,
                }),
            )
        };

        #[cfg(not(any(feature = "hybrid", feature = "hybrid_lfu", feature = "hybrid_2q", feature = "hybrid_2q_fast_admission", feature = "hybrid_2q_fast_admission_reprieve", feature = "hybrid_fifo", feature = "hybrid_lru_sized", feature = "hybrid_s3_fifo", feature = "hybrid_2q_ghost", feature = "hybrid_s3_fifo_ghost", feature = "hybrid_s3_fifo_ghost_lazy_demotion", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission", feature = "hybrid_s3_fifo_ghost_lazy_demotion_fast_admission_midpoint", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_midpoint_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_reprieve", feature = "hybrid_s3_fifo_lazy_demotion_fast_admission_split_slow_reprieve", feature = "hybrid_lru_lfu")))]
        let (fast_tier_bytes, hybrid) = {
            // SCRATCH (bp-promoload): the flat byte gate's counters (`PAPER_FLAT_GATE`), outside every timed region.
            eprintln!("{}", self.inner.flat_gate_stats());
            (None, None)
        };

        Some(CacheReport {
            policy: status.policy().to_string(),
            max_size: status.max_size(),
            used_size: status.used_size(),
            num_objects: status.num_objects(),
            rss: status.rss(),
            hwm: status.hwm(),
            total_gets: status.total_gets(),
            total_sets: status.total_sets(),
            miss_ratio: status.miss_ratio(),
            fast_tier_bytes,
            hybrid,
        })
    }

}




// ---------------------------------------------------------------------------
// Wrapper-bisection probe (WRAPPER_PROFILE=1). The library measured its two
// builds IDENTICAL inside get_into while the benchmark medians differ ~200 ns;
// this locates the difference within the harness wrapper itself.
// ---------------------------------------------------------------------------

/// Sampled [parse_ns, inner_call_ns] per hit.
pub static WP_PI: std::sync::Mutex<Vec<[u64; 2]>> = std::sync::Mutex::new(Vec::new());
/// Sampled full bracketed hit time (benchmark timer to after store_get_time).
pub static WP_TOTAL: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

thread_local! {
    pub static WP_TICK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub fn wp_enabled() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::var("WRAPPER_PROFILE").map(|v| v == "1").unwrap_or(false))
}

/// Prints and drains the probe. Second call is a no-op.
pub fn wp_report() {
    if !wp_enabled() {
        return;
    }
    let pct = |xs: &mut Vec<u64>, f: f64| -> u64 {
        if xs.is_empty() {
            return 0;
        }
        xs.sort_unstable();
        xs[(((xs.len() - 1) as f64) * f).round() as usize]
    };
    let pi: Vec<[u64; 2]> = std::mem::take(&mut *WP_PI.lock().unwrap());
    let mut tot: Vec<u64> = std::mem::take(&mut *WP_TOTAL.lock().unwrap());
    if pi.is_empty() && tot.is_empty() {
        return;
    }
    let mut parse: Vec<u64> = pi.iter().map(|s| s[0]).collect();
    let mut inner: Vec<u64> = pi.iter().map(|s| s[1]).collect();
    eprintln!(
        "WPROF n={} parse[p25={} p50={} p75={} p90={}] inner[p25={} p50={} p75={} p90={}] bracket[p25={} p50={} p75={} p90={}]",
        pi.len(),
        pct(&mut parse, 0.25), pct(&mut parse, 0.50), pct(&mut parse, 0.75), pct(&mut parse, 0.90),
        pct(&mut inner, 0.25), pct(&mut inner, 0.50), pct(&mut inner, 0.75), pct(&mut inner, 0.90),
        pct(&mut tot, 0.25), pct(&mut tot, 0.50), pct(&mut tot, 0.75), pct(&mut tot, 0.90),
    );
}

/// Whether the opt-in diagnostics are on: `PAPER_BENCH_DIAG=1`. Read once. With it
/// unset there is no sampler thread, no per-GET tier probe and no extra output.
pub fn diag_enabled() -> bool {
    static DIAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    *DIAG.get_or_init(|| std::env::var("PAPER_BENCH_DIAG").is_ok_and(|v| v == "1"))
}

/// DIAGNOSTIC (`PAPER_BENCH_DIAG=1`): GET-hit latency by the tier the object was in and by
/// value size (power-of-two buckets). Index = tier * 32 + floor(log2(len)),
/// tier 0 = fast, 1 = slow, 2 = unknown.
static TL_SUM: [std::sync::atomic::AtomicU64; 96] = [const { std::sync::atomic::AtomicU64::new(0) }; 96];
static TL_N: [std::sync::atomic::AtomicU64; 96] = [const { std::sync::atomic::AtomicU64::new(0) }; 96];
static TL_SLOW1US: [std::sync::atomic::AtomicU64; 96] = [const { std::sync::atomic::AtomicU64::new(0) }; 96];

pub fn tierlat_record(fast: Option<bool>, len: usize, ns: u64) {
    use std::sync::atomic::Ordering::Relaxed;

    let tier = match fast {
        Some(true) => 0,
        Some(false) => 1,
        None => 2,
    };
    let bucket = (63 - (len.max(1) as u64).leading_zeros()) as usize;
    let i = tier * 32 + bucket.min(31);

    TL_SUM[i].fetch_add(ns, Relaxed);
    TL_N[i].fetch_add(1, Relaxed);

    if ns >= 1000 {
        TL_SLOW1US[i].fetch_add(1, Relaxed);
    }
}

/// SCRATCH (bp-promoload): SET latency by built tier and value size, like `tierlat_record`.
static SL_SUM: [std::sync::atomic::AtomicU64; 96] = [const { std::sync::atomic::AtomicU64::new(0) }; 96];
static SL_N: [std::sync::atomic::AtomicU64; 96] = [const { std::sync::atomic::AtomicU64::new(0) }; 96];

pub fn setlat_record(fast: Option<bool>, len: usize, ns: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let tier = match fast {
        Some(true) => 0,
        Some(false) => 1,
        None => 2,
    };
    let bucket = (63 - (len.max(1) as u64).leading_zeros()) as usize;
    let i = tier * 32 + bucket.min(31);
    SL_SUM[i].fetch_add(ns, Relaxed);
    SL_N[i].fetch_add(1, Relaxed);
}

pub fn setlat_report() {
    use std::sync::atomic::Ordering::Relaxed;
    for tier in 0..3 {
        let name = ["fast", "slow", "unknown"][tier];
        for bucket in 0..32 {
            let i = tier * 32 + bucket;
            let n = SL_N[i].load(Relaxed);
            if n == 0 {
                continue;
            }
            eprintln!("SETLAT tier={name} size_lo={} n={n} mean_ns={:.1}", 1u64 << bucket, SL_SUM[i].load(Relaxed) as f64 / n as f64);
        }
    }
}

/// pf2 (`PAPER_BENCH_DIAG=1`): GET latency histograms, quarter-octave buckets (index 4*floor(log2 ns) + the next
/// two bits), by outcome: 0 fast hit, 1 slow hit, 2 hit of unknown tier, 3 miss (the GET that returned None).
/// pf3: one histogram per recording thread (written by that thread only, plain load + store), summed at the report.
struct GhLocal {
    h: [[std::sync::atomic::AtomicU64; 256]; 4],
    sum: [std::sync::atomic::AtomicU64; 4],
}

static GH_REG: std::sync::Mutex<Vec<&'static GhLocal>> = std::sync::Mutex::new(Vec::new());

thread_local! {
    static GH_LOCAL: &'static GhLocal = {
        let l: &'static GhLocal = Box::leak(Box::new(GhLocal {
            h: [const { [const { std::sync::atomic::AtomicU64::new(0) }; 256] }; 4],
            sum: [const { std::sync::atomic::AtomicU64::new(0) }; 4],
        }));
        GH_REG.lock().unwrap().push(l);
        l
    };
}

/// pf3 (`PAPER_BENCH_GETHIST=1`): per-outcome GET histograms WITHOUT the DIAG tier probe. The hit's tier comes from
/// the cache's thread-local (`hit_tier_tls` build); without that feature every hit is "unknown".
pub fn gethist_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    *ON.get_or_init(|| std::env::var("PAPER_BENCH_GETHIST").is_ok_and(|v| v == "1"))
}

/// pf3: the outcome kind of the hit this thread just got (0 fast, 1 slow, 2 unknown), clearing the cache's note.
#[inline]
pub fn last_hit_kind() -> usize {
    // cache_wt has no hit_tier_tls note: every hit is unknown (GETHIST unused in wt runs).
    2
}

/// pf3: clears the cache's per-thread hit note (after a miss).
#[inline]
pub fn clear_hit_kind() {
    // cache_wt: no per-thread hit note to clear.
}

pub fn gethist_record(kind: usize, ns: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let ns = ns.max(1);
    let lg = 63 - ns.leading_zeros() as usize;
    let sub = if lg >= 2 { ((ns >> (lg - 2)) & 3) as usize } else { 0 };
    GH_LOCAL.with(|l| {
        let c = &l.h[kind][(lg * 4 + sub).min(255)];
        c.store(c.load(Relaxed) + 1, Relaxed);
        let s = &l.sum[kind];
        s.store(s.load(Relaxed) + ns, Relaxed);
    });
}

/// The lower bound of quarter-octave bucket `i`.
fn gethist_lo(i: usize) -> u64 {
    let (lg, sub) = (i / 4, (i % 4) as u64);
    if lg >= 2 { (1u64 << lg) + sub * (1u64 << (lg - 2)) } else { 1u64 << lg }
}

pub fn gethist_report() {
    use std::sync::atomic::Ordering::Relaxed;
    let reg = GH_REG.lock().unwrap();
    for kind in 0..4 {
        let h: Vec<u64> = (0..256).map(|i| reg.iter().map(|l| l.h[kind][i].load(Relaxed)).sum()).collect();
        let gsum: u64 = reg.iter().map(|l| l.sum[kind].load(Relaxed)).sum();
        let n: u64 = h.iter().sum();
        if n == 0 {
            continue;
        }
        let pct = |q: f64| {
            let want = ((n as f64) * q).ceil().max(1.0) as u64;
            let mut acc = 0;
            for (i, c) in h.iter().enumerate() {
                acc += c;
                if acc >= want {
                    return gethist_lo(i);
                }
            }
            0
        };
        eprintln!(
            "GETHIST kind={} n={n} mean_ns={:.1} p50_lo={} p90_lo={} p99_lo={} p999_lo={} p9999_lo={}",
            ["fast", "slow", "unknown", "miss"][kind],
            gsum as f64 / n as f64,
            pct(0.5), pct(0.9), pct(0.99), pct(0.999), pct(0.9999),
        );
    }
}

pub fn tierlat_report() {
    use std::sync::atomic::Ordering::Relaxed;

    for tier in 0..3 {
        let name = ["fast", "slow", "unknown"][tier];

        for bucket in 0..32 {
            let i = tier * 32 + bucket;
            let n = TL_N[i].load(Relaxed);

            if n == 0 {
                continue;
            }

            let sum = TL_SUM[i].load(Relaxed);
            let over = TL_SLOW1US[i].load(Relaxed);

            eprintln!(
                "GETLAT tier={name} size_lo={} n={n} mean_ns={:.1} over_1us={:.4}",
                1u64 << bucket,
                sum as f64 / n as f64,
                over as f64 / n as f64,
            );
        }
    }
}

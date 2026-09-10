# paper-benchmark

A CLI benchmark harness for [PaperCache](https://papercache.io) (`paper-cache-cxl`). It builds
the cache **in-process** — `Arc<dyn CacheBackend>` wrapping a real `PaperCache` — and replays an
access trace against it from one or more client threads sharing that one cache instance, then
reports latency, miss ratio and the cache's own tier/migration counters.

> This crate is a path dependency on `paper-cache-cxl` (`../paper-cache-cxl` by default — see
> `[dependencies.paper-cache]` in `Cargo.toml`) and tracks it closely. If you change a
> `PaperPolicy` name or a feature flag over there, this crate's `Cargo.toml` feature-forwarding
> list and `PAPER_POLICY` values need to follow.

## Requirements

Nightly Rust — `paper-cache-cxl` needs `allocator_api`, so build with `cargo +nightly`.

## Quick start

```bash
cargo +nightly build --release
./target/release/paper-benchmark --trace-path trace.bin --client-type read-through
```

With no trace source given at all, it runs a 1,000,000-operation ping-only latency test instead
of a trace replay.

## Selecting a policy

The cache always runs one `PaperPolicy`, chosen at **runtime**, not by a build feature:

```bash
PAPER_POLICY=lru-compact-hybrid ./target/release/paper-benchmark --trace-path trace.bin
PAPER_POLICY=2q-fast-admission-compact-hybrid-0.1 ./target/release/paper-benchmark --trace-path trace.bin
```

The string is parsed by `paper-cache`'s own `PaperPolicy: FromStr` — see `HYBRID_CACHES.md` and
`policy.rs` in `paper-cache-cxl` for the current design names and their string forms (a compact
hybrid design is always `<name>-compact-hybrid[-<param>...]`). Without `PAPER_POLICY` set, the
cache falls back to a feature-selected default in `cache_backend.rs`'s `default_policy()` — that
fallback still references pre-rename policy names for several designs and is **not currently
reliable**; set `PAPER_POLICY` explicitly rather than depending on it.

The `[dependencies.paper-cache]` features in `Cargo.toml` must include the design you ask for.
As of this writing that list covers all 24 current hybrid designs, so any `PAPER_POLICY` value
from `HYBRID_CACHES.md` should work without editing `Cargo.toml` — but a design left out of that
list will silently get no per-object DRAM-overhead accounting term even if it otherwise runs (see
`merged_object_store`'s note in `FEATURE_FLAGS.md` for why an incomplete feature list biases
measurements rather than failing loudly).

## Client types (`--client-type`)

| Type | Trace records replayed | Behavior |
|---|---|---|
| `lookaside` | GET and SET | Replays the trace verbatim: a SET writes through, a GET reads (hit or miss recorded, nothing filled on a miss) |
| `read-through` | GET only | SETs are dropped; a GET miss fills the cache using that GET record's own size/TTL (see `tools/trace_fill/README.md` for why those fields need pre-processing on the Twitter traces) |

## Trace sources

Exactly one of these (or none, for ping-only mode):

| Flag | Source |
|---|---|
| `-t, --trace-path <FILE>` | A local binary trace file (25-byte records, `src/access.rs`) |
| `--trace-stdin` | Read from stdin — for traces too large to store locally. Pair with `--trace-records` |
| `--trace-stream <HOST:PORT>` | Connect out to a TCP sender |
| `--trace-listen <ADDR:PORT>` | Bind and wait for a sender to connect and push |

`--trace-records N` gives a streamed source a record count for the progress bar (cosmetic only).
`--trace-limit N` stops after N records regardless of source. `--native-time` replays at the
trace's own inter-arrival timing instead of as fast as the cache allows, and needs a seekable
source (`--trace-path` only).

## Other flags

| Flag | Default | Effect |
|---|---|---|
| `-c, --clients` | `1` | Client threads sharing the one cache instance |
| `--cache-max-size` | 25,769,803,776 (24 GiB) | Cache capacity in bytes |
| `--use-cache` | `true` | Currently has no effect either way — an in-process cache is always built |
| `--max-latency-samples` | `0` (unlimited) | Cap retained per-op latency samples; `0` keeps every sample exactly, a nonzero cap switches to reservoir sampling (exact counts/miss-ratio either way; the far tail — p9999+ — degrades under a cap) |
| `--output-csv <FILE>` | — | A 100-row latency distribution for this run (truncates) |
| `--output-plot <FILE>` | — | Plot of the same distribution |
| `--summary-csv <FILE>` | — | Appends one row (policy, miss ratio, latency headlines, tier/migration totals) — point a whole sweep at the same file to accumulate comparable rows |

Run `paper-benchmark -h` for the full, current list.

## Preparing Twitter traces

Twitter cluster traces need pre-processing before a read-through replay is meaningful — see
[`tools/trace_fill/README.md`](tools/trace_fill/README.md) for why (roughly half of some
clusters' GET records carry a zero size/TTL) and how to run it.

## `bench-client/`

A separate binary (`bench-client/`) drives the cache over a real socket instead of linking it
in-process, for measuring the benchmark's own client-side overhead separately from the cache. See
`bench-client/src/main.rs`.

## License

AGPL-3.0. See `LICENSE`.

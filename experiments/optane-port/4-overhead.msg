Charge an object what it costs: re-measure the merged slot, gate the
value-header term, and round the item rather than the bytes

The fast-tier reservation is taken per LIVE object before the tier drains,
so it sets how many objects fit in DRAM. It was wrong in two directions at
once under `fused_value`, and the two errors largely offset -- which is why
the build measured plausibly while over-reserving and under-charging at the
same time.

MERGED_STORE_STRUCTURE_OVERHEAD 62 -> 46. 62 was fitted when the merged slot
was 56 bytes; the slot is 40 bytes now, pinned by two const asserts.
Re-measured with `measure_merged_store_point` as its doc directs -- jemalloc
stats.allocated, ONE PROCESS per point, MSTORE_VALUE=64, least squares over
2^20..2^23 -- and run twice, once fused and once split, because the slot is
40 bytes in both:

  merged + fused_value   141.2966 B/object  R^2 = 0.999999  less 96 = 45.2966
  merged + split value   141.2966 B/object  R^2 = 0.999999  less 96 = 45.2966

The 96 subtraction is not assumed: the DashMap control ran in the same
processes and fits 136.0008 / 136.0003 at R^2 = 1.000000, whose row is the
independently measured 40, so the value item is 136 - 40 = 96 from the other
side in both layouts. 46 rather than 45 follows the file's own convention --
the slope is approached from above and every point past 2^20 sits in
45.45..45.86, so rounding up keeps the charge conservative.

VALUE_ALLOCATION_OVERHEAD is now gated: 32 under the split layout, 0 under
`fused_value`. It names a SEPARATE allocation holding the value header, and
fusing has none -- the count, key, length and expiry are a prefix of the one
item that tiers. Its four uses become:

  OBJECT_MAP_ROW_OVERHEAD            40 + 32 - 12 = 60  ->  40 + 0 - 12 = 28
  get_policy_overhead (merged)       46 + 32 - 12 = 66  ->  46 + 0 - 12 = 34
  shared overhead (merged)           46 + 32      = 78  ->  46 + 0      = 46
  shared overhead (split designs)    40 + 32 + 40 = 112 ->  40 + 0 + 40 = 80

The opposite error, also under fusing: `base_size` and `Slot::migrating` each
rounded `nallocx(data_size())`, which is the value's LENGTH. The real
allocation is `bytes_offset::<K>() + len` -- 24 bytes more for a u64 key, and
a whole size class more whenever the value alone landed on a boundary
(`nallocx(4096)` is 4096; `nallocx(4120)` is 5120). Both now call one
accessor, `resident_object_bytes::<K>`, so a third caller cannot get it wrong
the way these two did.

Measured through the cache's own SIZE command, same trace, one commit apart,
the net charge per object is a reduction where the header rides free and a
large increase where it crosses a class:

  100 B     206 -> 174   (-32)
  1024 B   1118 -> 1326  (+208)
  4096 B   4190 -> 5166  (+976)
  16439 B 20574 -> 20526 (-48)

A new test, `the_charge_matches_the_allocator`, pins the whole identity to
jemalloc's own per-thread counters rather than to this module's arithmetic:
allocated per object == resident_object_bytes::<K>(len) +
VALUE_ALLOCATION_OVERHEAD, at six value sizes, and it passes in both layouts
-- which is what confirms both the accessor and the gating.

EFFECT, merged + fused_value, cluster53 read-through at 6 GiB / 1.5 GiB,
lru-compact-hybrid, 24M records, read at rest:

                        before        after
  objects               410,674       411,554     (+880)
  used size         6,442,448,260  6,442,443,468  (max 6,442,450,944)
  charged metadata      94.0 B/obj    46.0 B/obj
  fast-tier objects      96,798        97,932     (+1,134, +1.2%)
  fast reservation   38,603,356 B  18,931,484 B   (19.7 MB returned)

Both counts rise and the budget still holds at rest.

The DashMap split arm's 11.8 B/object gap is NOT a missing term, and nothing
was added for it. Its three charged terms are each measured right -- the row
at 40.0003 (R^2 = 1.000000), the compact hybrid stack at 39.9981 (R^2 =
1.000000), the 32-byte header exactly, by the new test. The residue is
resize phase: sweeping fill levels on a live server it runs 126.2 to 160.7
B/object, and between two adjacent samples it STEPS by 9.54 MB for 1,237
more objects -- 7,714 B per marginal object, which no per-object term
produces. The same eviction stack measured here fits 39.9981 at powers of
two and 46.14 (R^2 = 0.896) at 1/2/3/4M, reading 55.997 at n = 3,000,000
alone. `measure_one_point`'s doc already says this in prose; the gap is that
sawtooth sampled once.

Three merged-store fidelity fixtures and one FIFO integration budget were
sized in value bytes rather than in what an object costs, so they moved when
the charge was corrected. Both are fixed by making the object cost the round
number the budgets were written against, in BOTH layouts -- no assertion was
loosened and no capacity changed. Eviction behaviour is unchanged: the
LRU, FIFO and CLOCK differential tests still match their reference stacks
key for key.

Full suite green: 29 test binaries x 6 feature arms, 0 failures.

Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>

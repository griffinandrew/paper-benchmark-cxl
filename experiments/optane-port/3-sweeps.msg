Stop the merged store sweeping all 32 shards to drain and to gauge

Two all-shard lock sweeps, both on the policy worker's path.

DRAIN. `drain_migrations` checked one global `pending_migrations` flag and,
when it was set, took a WRITE lock on every one of the 32 shards -- and
`apply_tier_migrations` calls it once per worker EVENT, not once per batch.
It now keeps one bit per shard in a `u32` (`SHARD_BITS` is 5, so 32 shards fit
exactly; a const assert says so), set under the shard's own write lock by
`note_migrations` and cleared only by the drain. The drain locks only the
shards that actually migrated -- normally the single shard the settle loop just
demoted from -- and an event with nothing pending costs one relaxed load, not a
`swap`, so the common case does not write a line every API thread is reading.

Nothing is lost to the race with a concurrent push: a push that lands before
the drain reaches its shard is taken by that drain (the shard lock orders
them), and one that lands after leaves its bit set for the next call. A bit
outliving an already-drained shard costs one wasted lock.

GAUGES. `refresh_tier_gauges` reads three gauges once per pass; each was a
`sum_shards` over 32 read locks, and `slow_object_count` spent 32 of them
recomputing `len() - fast_object_count()` from a value taken one line earlier.
`slow_used` and `fast_count` are now mirrored into store-level atomics on the
same footing as the existing `fast_used`, and all three accessors are relaxed
loads.

The mirrors are maintained by WIDENING THE BRACKET THAT ALREADY EXISTED rather
than by adding update calls to each path. Every locked section that moves any
of the three counters was already wrapped in `let before = g.fast_used; ...
apply_fast_delta(before, g.fast_used)`; that pair becomes `g.totals()` and
`apply_totals_delta`, so the six proven brackets now cover all three counters
and no path can report one and forget another. The enumerated paths are insert
of a new key, overwrite-resize in the fast tier, overwrite-resize in the slow
tier (the only path that moves `slow_used` alone), promotion, demotion,
`remove_key`, `take` and `clear`.

DRIFT IS THE RISK, so it is tested as one. A test-only `verify_gauges()`
re-derives all three totals by sweeping the shards and asserts they match the
counters; `gauges_match_the_shards` calls it after every operation of a
workload covering all of the above, and asserts each path was actually reached.
That last part is not decoration: the first draft walked one key family with
`remove_key(i/11)` and `take(i/13)`, `remove_key` reached every key first, and
`take` returned `None` three thousand times -- deleting `take`'s reporting call
still passed. Four injected faults now fail: dropping `slow_used` or
`fast_count` from `apply_totals_delta`, dropping `take`'s report, and making
one shard skip its dirty bit.

`the_drain_leaves_no_shard_holding_migrations` is a separate test because
`migrations_agree_with_final_placement` cannot see a stranded shard -- a key
whose migrations are never drained simply never enters its comparison -- so
this one sweeps the shards directly and asserts none still holds records.

NOT DONE: hoisting the per-event `apply_tier_migrations` to once per pass.
`apply_migration_batches` partitions its batch into demotions and promotions
and applies all of the first before any of the second, so per-key emission
order does not survive a wider batch: a key promoted by one event and demoted
by a later one in the same pass arrives as demote-then-promote and ends up
physically in DRAM while the stack records it as slow. `MigrationQueue`'s doc
comment spells out why that does not self-heal, which is why that queue is
sharded by key. Draining per event bounds the batch to one event's decisions.
The cost that motivated the hoist is gone anyway: the call is now a relaxed
load when nothing is pending.

Slot stays 40 bytes; neither fix adds a slot field and both const asserts hold.

MEASURED, 6 GiB max / 1.5 GiB fast tier, 1.5M-record warm then disjoint
200K-record slices, ABBA over two repetitions against the pre-fix binary:

  clients   pre svc ns   post svc ns   post/pre
  1            10308.6        8987.9      0.872  (driven by one cold first run)
  4            13040.4       12784.6      0.980
  8            17888.8       17560.5      0.982
  16           24937.9       25952.1      1.041

The prediction under test -- service time at 16 clients falls -- is NOT
confirmed. At 1 and 4 clients the two arms do identical work (single-client
miss ratio is 0.40427 for both to five decimals, 57,348 vs 57,350 promotions,
138,403 vs 138,405 demotions) and the post-fix binary is equal to ~2% faster,
which is inside the ~1.7% binary-layout noise this box has been measured to
carry. At 8 and 16 clients the arms stop doing comparable work: recorded
migrations per level swing between 0 and 1,277,161 for the SAME binary across
runs, and the cache overshoots its 6 GiB max by up to 2x (up to 729,595
objects, 13.1 GB used size). Service time there is not a controlled comparison
and no win or loss is claimed from it. The overshoot is pre-existing and
independent of this change.

Lib suite 276 passed / 0 failed (2 new tests), merged_store:: 25 passed,
merged_stack:: differential 4 passed, lru_compact_hybrid integration 17 passed,
fifo_compact_hybrid integration 14 passed.

Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>

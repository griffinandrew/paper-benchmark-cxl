Give the merged object store a third eviction order: CLOCK

FIFO proved the seam works. CLOCK is what the seam was for.

Under LRU the policy worker takes a shard WRITE lock on every hit, because a
hit relinks -- and that is the measured cause of the merged store degrading to
1.24x the DashMap arm's service time at sixteen clients. CLOCK is the first
order here whose hit path does not take it. A hit is one relaxed
`AtomicU8::store` through a `&Slot` obtained under the shard's READ lock, and
the relink it skips is not skipped so much as MOVED: the eviction hand performs
it later, for the slots that actually reach the tail, under a write lock that
path was taking anyway. **The hit path now ends in
`MergedStore::mark_referenced`** -- one lock, one chain walk, one store, return.
No clock tick, no `last_access`, no tier change, no mirror republish, no settle.

WHAT THE FLAT STACK DOES, WHICH IS THE SPEC

Read out of `ClockCompactStack` (and, identically, the `HashList` original
`ClockStack`) rather than out of a textbook, because it is the differential
reference:

  insert, new key       push_front, bit CLEAR
  insert, existing key  forwarded to `update` -- the bit is SET, nothing moves
  hit                   the bit is SET, nothing moves
  evict                 pop_back; bit clear -> evict; bit set -> clear the bit
                        and PUSH IT TO THE FRONT, then look again

The last line is the one that matters. A second-chance entry is RELINKED TO THE
HEAD. That is CLOCK -- in the circular rendering the hand passes the entry and
cannot reach it again for a full revolution, which in list terms is the head.
Leaving the entry in place and advancing a separate cursor is SIEVE, a
different policy with a different order, and not what this tree implements. The
merged store relinks, and there is a test whose whole job is to say so.

The second line matters too and is easy to miss: an OVERWRITE is an access.
`MergedStore::insert` sets the bit on the existing-key path, and does nothing
else -- no relink, no restamp, no promotion, exactly FIFO's restraint plus one
byte.

NO HAND CURSOR, BECAUSE THE LIST ALREADY IS ONE

`tail_key`'s minimum over the 32 shard-tail mirrors already names the globally
oldest slot, which is where a circular hand would be pointing. A second chance
is `touch_slot` -- relink to this shard's head, restamp as the newest thing in
the store, promote -- which is where a circular hand would next reach it, one
revolution later. So the 32 lists still reconstruct one global CLOCK order out
of the stamps, for exactly the reason they reconstruct one global FIFO order:
the stamp IS the position, and a second chance is a re-insertion.

The promotion is not optional and not a policy choice. `fast_boundary` requires
each shard's fast set to be a contiguous PREFIX of its list; a second chance
moves the slot into that prefix, so leaving it slow would put a slow object in
front of fast ones and the cursor would stop meaning anything. CLOCK therefore
differs from LRU not in WHAT that operation does but in WHEN -- LRU runs it on
every hit, CLOCK only for the keys a hit saved from the hand.

`clock_victim` carries a `2 * len() + 8` budget. Sequentially it cannot fire:
each chance clears a bit and nothing in the loop sets one. It is there because
an API thread can set a bit the hand just cleared, and a hot enough shard could
otherwise spin the hand. A liveness guard for the server, not a policy -- it
cannot fire on the quiesced store the differential test replays.

ZERO BYTES, AGAIN

Bytes 37-39 of the slot were pure tail padding. `referenced: AtomicU8` went into
them. The slot measured 40 before and measures 40 now; both const asserts stand
unchanged, and `the_reference_bit_cost_no_bytes` says it in a way that fails
readably. The split reference stack is free too: its bit rides in the
`NodePayload::freq` field the shared arena node already carries for the S3-FIFO
family, so `CLOCK_COMPACT_HYBRID_EVICTION_STACK_DRAM_OVERHEAD` is FIFO's 40 and
not a byte more -- charging more would hand CLOCK a smaller effective fast tier
than the policy it is compared against.

THE POLICY HAD TO BE INVENTED

`PaperPolicy::ClockCompact` is flat and the server rejects non-hybrid policies,
so there was nothing to ask for. `ClockCompactHybrid` is wired exactly as
`FifoCompactHybrid` is: the variant, the string, `is_hybrid`, an overhead term
in both exhaustive tables, an `admission_tier` arm (FIFO's contract verbatim --
a re-set does not move the key, so a demoted key stays slow), both
`init_policy_stack` cfg branches, the dispatch table, and a
`clock_compact_hybrid_cache` feature. `ClockCompactHybridStack` is a real stack
and not a stub: it is what `init_policy_stack` must return in a non-merged
build, and it is the tiered half of the differential.

Three counters moved and are in the diff: `POLICY_VARIANT_COUNT` 42 -> 43,
`HYBRID_DESIGN_COUNT` 24 -> 25, and `every_hybrid_policy_is_actually_covered`'s
24 -> 25. All three are tripwires that fired on the first build, which is what
they are for.

WHAT THE DIFFERENTIAL TEST PROVES

`clock_order_fidelity::clock_matches_the_reference_stack_key_for_key` replays
one sequence into `MergedStackHandle` under CLOCK and into
`ClockCompactHybridStack`, and requires them to agree on the tier of every live
key after EVERY step, on all four tiering gauges, and on every nomination. It
then requires that shared order to be the FLAT `ClockCompactStack`'s order for
the same accesses -- the untiered stack is the arbiter of what CLOCK IS, since
tiering moves a cursor along the queue and is not allowed to reorder it.

The drain is compared step by step and not just at the end, because that is
where CLOCK's own tier behaviour lives: during the op sequence CLOCK places
tiers exactly as FIFO does (a hit moves nothing), and only the hand promotes.
The test counts those promotions and fails if there were none.

The sequence carries a key hit exactly once, a key hit repeatedly, a key never
hit, a key whose ONLY access is an overwrite, an overwrite growing a fast key
16x, an overwrite of a long-demoted key, an overwrite that changes no bytes,
and keys over three shards. Those properties are ASSERTED in `sequence()`
rather than read off the loop: an earlier revision believed `keys[8]` was never
hit and it was hit at step 33, because `keys[n / 4]` reaches every index --
any four consecutive integers contain a multiple of three.

It was checked failing, three times, which is the part that makes it evidence:

  * hit path records nothing -> different victims at position 1;
  * overwrite does not set the bit -> different victims at position 1;
  * second chance leaves the slot in place (SIEVE) -> different victims at
    position 0.

The second of those is why the sequence has an overwrite-only key at all. The
first version of the test did NOT catch it: all three overwrites landed on keys
the generic hit rule had already referenced, so deleting the bit from the
overwrite path changed nothing and the test still passed.

Beside it: `a_clock_hit_does_not_take_the_shard_write_lock` holds a `MergedRef`
-- the guard a concurrent GET holds -- while another thread performs the hit,
bounded by `recv_timeout` so a regression fails instead of hanging;
`a_clock_hit_does_not_relink_restamp_or_promote` pins every stamp, the store
clock and the tier across a hit and then watches the hand do all three; and
`clock_compact_hybrid_stack`'s own suite replays 40,000 skewed accesses against
the flat stack with the fast tier both slack and tight, and asserts the
second-chance key lands at the FRONT.

LRU AND FIFO DID NOT MOVE

All 24 merged-store tests, both `global_demotion_fidelity` LRU tests and
`fifo_order_fidelity`'s two pass unchanged. Full merged lib suite: 261 passed,
0 failed. The split-stack build (no `merged_object_store`), which is where the
overhead tables are checked against each other: 234 passed, 0 failed.

ON THE LIVE SERVER

Same binary, same 50k replay of low_alpha_cold.bin. At --max-size 2 GB nothing
evicts, so the hand never turns and CLOCK is byte-identical to FIFO -- which is
itself the right answer, and worth recording, because a CLOCK hit does nothing
a tier counter can see. At --max-size 300 MB / --fast-tier-size 100 MB, where
it does evict:

  clock-compact-hybrid   miss 0.8604   promotions 2304   evictions 26272
  fifo-compact-hybrid    miss 0.8730   promotions    0   evictions 26869
  lru-compact-hybrid     miss 0.8629   promotions 3189   evictions 26398

CLOCK's 2,304 promotions all come from the hand; not one comes from a hit. It
holds the best miss ratio of the three and needs 597 fewer evictions than FIFO
to do it, and `DIVERGE` reports zero on every arm.

Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>

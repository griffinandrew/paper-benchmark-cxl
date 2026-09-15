Give the merged object store a second eviction order: FIFO

The merged store is its own eviction stack, so "which policy" was never a
structure to swap -- it is a rule about what a HIT does to the map's own
list. Recency was hardwired into that rule at two call sites, and the
policy string reached `MergedStackHandle`, was stored, was compared by
`is_policy`, and was never dispatched on. A merged build asked for
`fifo-compact-hybrid` ran LRU and reported it under the FIFO name.

The seam is `MergedOrder`, a two-variant enum on the store, set once by
`MergedStackHandle::new` from the policy and read on every hit. A runtime
field and not a `cfg`: the server takes `--policy` at startup, so a cfg
would mean one binary per policy and every policy A/B would also be a
binary A/B -- which this tree has already measured at ~1.7% on layout
alone. The branch is on a value that never changes after startup, next to
a shard lock acquisition, and it is the only cost FIFO adds.

Zero new bytes. Not one per slot, not one per shard: `last_access` is
already stamped at insert, so under FIFO it simply IS the insertion stamp,
and `tail_key`'s minimum over the 32 shard-tail mirrors already yields the
exact global FIFO victim. `fast_boundary` is untouched too -- it needs the
fast set to be a contiguous PREFIX of its shard's list, which under FIFO
is the newest-inserted prefix rather than the MRU one. The slot is still
exactly 40 bytes and both const asserts stand.

Three sites, of which the third turned out to be no site at all:

  * a hit. `MergedStackHandle::update` does nothing under FIFO, which is
    the same nothing `FifoCompactHybridStack` gets from not overriding
    `PolicyStack::update`. `MergedStore::touch` refuses as well rather
    than relying on its one caller, because a hit that restamped
    `last_access` would make `tail_key` nominate the wrong victim
    silently, and the run would still report a plausible miss ratio.

  * an overwrite. The byte delta stays -- the bytes really did change and
    a tier has to be charged -- and the relink goes. No move to the front,
    no promotion out of the slow tier, and above all no new `last_access`,
    since under FIFO that stamp is the object's POSITION and the object
    has not been re-inserted. This is `FifoCompactHybridStack`'s "an
    existing key is resized in place and NOT moved", reached from the
    other side: there the API thread's write never touches the stack, here
    the map IS the stack, so the restraint has to be written down.

  * `fast_boundary` needed no change at all, for the prefix reason above.

Routing, and an honest warning. `PaperPolicy::FifoCompactHybrid` (and the
flat `Fifo`/`FifoCompact` spellings) select `MergedOrder::Fifo`; the three
LRU spellings select `Lru`; anything else falls back to LRU and now says
so on STDERR. The `log::warn!` that used to be there had never once
printed, because the server installs no logger -- so in the one binary
where the mislabelling can actually happen, the warning did not exist.

WHAT THE DIFFERENTIAL TEST PROVES

`fifo_order_fidelity::fifo_matches_the_reference_stack_key_for_key`
replays one sequence into `MergedStackHandle` under FIFO and into
`FifoCompactHybridStack`, and requires them to agree on the tier of every
live key after EVERY step, on all four tiering gauges at the end, and on
the entire eviction order -- which it then also checks IS insertion order,
so the test still means something if both structures were wrong the same
way. The sequence carries hits on fast keys and on demoted slow ones, an
overwrite of a fast key to 16x its size (charged to the fast tier, and
large enough that the settle after it demotes a run of older objects), an
overwrite of a long-demoted key (charged to the slow tier, and not
promoted by having been written), an overwrite that changes no bytes at
all (which the reference stack short-circuits and the merged store cannot),
and keys spread over three shards so `tail_key` has to reconstruct one
global order out of 32.

It was checked failing, twice, which is the part that makes it evidence:

  * with the overwrite relink restored, it fails at the slow-key
    overwrite -- merged `Some(Fast)`, reference `Some(Slow)`;
  * with both hit guards removed, it fails 200 steps earlier, on the first
    hit that promotes a demoted key.

`global_demotion_fidelity`'s two LRU tests and all 24 merged-store tests
pass unchanged, which is the claim that LRU did not move. Full lib suite:
252 passed, 0 failed.

Against the live server, same binary and same 50k replay of
low_alpha_cold.bin: `fifo-compact-hybrid` reports 0 promotions and 14,935
demotions, `lru-compact-hybrid` reports 488 promotions. The policy string
now reaches the order.

Co-Authored-By: Claude Opus 5 <noreply@anthropic.com>

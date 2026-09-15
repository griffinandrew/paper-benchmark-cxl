#!/usr/bin/env bash
# Test matrix for the Optane port. Runs the SAME arms on port-optane (~/paper/pc-port)
# and on the unported slow-tier-cxl-node2 (~/paper/paper-cache-cxl), so a failure can be
# attributed: present in both = pre-existing on the node-2 branch; port only = the port.
#
# Arms mirror the ones 0abf997 was validated with on claude-g (29 binaries, 294 passed,
# 0 failed per arm there), plus the full-feature lib suite and both server binaries.
# The baseline tree has no clock_compact_hybrid_cache feature, so its arms omit it.
set -u
source ~/.cargo/env
OUT=~/paper/port-optane/tests
echo "=== $(date -Is) matrix start"

run_tree() {  # $1 label, $2 tree, $3 extra policy feature ("" or ",clock_compact_hybrid_cache")
  local label=$1 tree=$2 clk=$3
  local T=~/paper/targets/$label
  local P="lru_compact_hybrid_cache,fifo_compact_hybrid_cache$clk"
  local CACHES
  CACHES=$(grep -oE "^[a-z0-9_]+_cache\b" "$tree/Cargo.toml" | sort -u | paste -sd, -)
  local FEATS="server,measured_accounting,numa_jemalloc,hybrid_cache_common,key_value_pmem,$CACHES"
  echo "=== $(date -Is) tree $label at $(git -C "$tree" log --oneline -1 | cut -c1-60); $(echo "$CACHES" | tr , "\n" | wc -l) _cache features"
  local arms=("$P" "fused_value,$P" "merged_object_store,fused_value,$P" "merged_object_store,$P" "all_dram" "all_dram,fused_value")
  local i=0
  for F in "${arms[@]}"; do
    i=$((i+1)); local log=$OUT/$label.arm$i.log
    ( cd "$tree" && CARGO_TARGET_DIR=$T timeout 5400 nice -n 5 cargo +nightly test --release --features "$F" --no-fail-fast ) > "$log" 2>&1
    local rc=$?
    local sum
    sum=$(grep -E "^test result" "$log" | awk "{b++; p+=\$4; f+=\$6; ig+=\$8} END {printf \"binaries=%d passed=%d failed=%d ignored=%d\", b, p, f, ig}")
    echo "$label arm$i rc=$rc $sum [$F]"
    grep -E "^test .* FAILED$|^error(\[|:)" "$log" | sort -u | head -20 | sed "s/^/    /"
  done
  for M in "" ",merged_object_store"; do
    local log=$OUT/$label.lib$M.log
    ( cd "$tree" && CARGO_TARGET_DIR=$T timeout 5400 nice -n 5 cargo +nightly test --release --lib --no-default-features --features "$FEATS$M" --no-fail-fast ) > "$log" 2>&1
    echo "$label lib-full$M rc=$? $(grep -E "^test result" "$log" | tail -1)"
    grep -E "^test .* FAILED$|^error(\[|:)" "$log" | sort -u | head -20 | sed "s/^/    /"
    local blog=$OUT/$label.server$M.log
    ( cd "$tree" && CARGO_TARGET_DIR=$T nice -n 5 cargo +nightly build --release --bin paper-server --no-default-features --features "$FEATS$M" ) > "$blog" 2>&1
    echo "$label paper-server$M build rc=$? $(grep -E "Finished|^error" "$blog" | tail -1)"
  done
}

run_tree port ~/paper/pc-port ",clock_compact_hybrid_cache"
run_tree base ~/paper/paper-cache-cxl ""
echo "=== $(date -Is) MATRIX_DONE"

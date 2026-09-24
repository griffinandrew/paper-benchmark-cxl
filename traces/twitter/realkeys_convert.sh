#!/usr/bin/env bash
# Regenerates every cluster<N>.bin in the v2 format (real key bytes), in two waves so
# each wave's .partial files fit on disk next to the files they replace. convert.sh
# only renames a .partial over its .bin when the conversion succeeds, and a rename
# leaves any reader of the old file on its old copy.
set -u
cd "$(dirname "$0")"
BIN=tools-twitter2paper/target/release/twitter2paper
wave() {
  echo "=== $(date -Is) wave: $*"
  for c in "$@"; do nice -n 10 ./convert.sh "$c" & done
  wait
  for c in "$@"; do
    echo "--- cluster$c: $(tail -1 logs/cluster$c.progress.log)"
    "$BIN" verify "cluster$c.bin" > "logs/cluster$c.verify.txt" 2>&1
    grep -E "^(records|key_len|OK|FAILED|ERROR)" "logs/cluster$c.verify.txt"
  done
  df -h . | tail -1
}
wave 26 50 45 53 3 7 8 35 49 19
avail=$(df --output=avail -B1G . | tail -1 | tr -d " ")
if [ "$avail" -lt 300 ]; then echo "=== $(date -Is) only ${avail}G free; not starting 23/37"; exit 1; fi
wave 23 37
echo "=== $(date -Is) ALL_DONE"

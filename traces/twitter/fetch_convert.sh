#!/usr/bin/env bash
# Usage: ./fetch_convert.sh <cluster> [<cluster> ...]
# Downloads cluster<N>.sort.zst from the CMU PDL mirror into raw/, checks that it
# decompresses cleanly, converts all of them in parallel with ./convert.sh
# (twitter2paper --zero-policy post-max: the same rules that built cluster19/37),
# then runs `twitter2paper verify` on each output.
set -uo pipefail
cd "$(dirname "$0")"
BASE=https://ftp.pdl.cmu.edu/pub/datasets/twemcacheWorkload/open_source
BIN=tools-twitter2paper/target/release/twitter2paper
exec >>logs/fetch_convert.log 2>&1
echo "=== $(date -Is) start: clusters $*"
for t in zstd curl; do command -v "$t" >/dev/null || { echo "missing $t"; exit 1; }; done
[ -x "$BIN" ] || { echo "missing $BIN"; exit 1; }
df -h . | tail -1

fetch() {
  local c=$1 f=raw/cluster$1.sort.zst
  rm -f "raw/cluster$c.ok"
  if [ -e "cluster$c.bin" ]; then echo "cluster$c.bin already exists, not refetching"; return 0; fi
  if ! curl -fsSL --retry 5 --retry-delay 10 -o "$f" "$BASE/cluster$c.sort.zst"; then
    echo "$(date -Is) cluster$c download FAILED"; return 1
  fi
  if ! zstd -tq "$f"; then echo "$(date -Is) cluster$c zstd integrity check FAILED"; return 1; fi
  echo "$(date -Is) cluster$c downloaded: $(stat -c %s "$f") bytes, zstd -t ok"
  touch "raw/cluster$c.ok"
}

for c in "$@"; do fetch "$c" & done
wait

for c in "$@"; do
  [ -e "raw/cluster$c.ok" ] || continue
  echo "$(date -Is) converting cluster$c"
  nice -n 10 ./convert.sh "$c" &
done
wait

for c in "$@"; do
  [ -e "cluster$c.bin" ] || { echo "cluster$c.bin missing after conversion"; continue; }
  echo "--- cluster$c: $(tail -1 "logs/cluster$c.progress.log")"
  "$BIN" verify "cluster$c.bin" > "logs/cluster$c.verify.txt" 2>&1
  grep -E "^(records|gets|sets|ts_order|value_size|ttl):" "logs/cluster$c.verify.txt"
done
df -h . | tail -1
echo "=== $(date -Is) ALL_DONE"

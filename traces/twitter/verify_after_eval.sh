#!/usr/bin/env bash
# Waits for eval_candidates.sh, then runs pyverify.py on every candidate .bin in parallel.
set -u
cd "$(dirname "$0")"
until grep -q EVAL_DONE logs/eval_candidates.log 2>/dev/null; do sleep 30; done
for c in "$@"; do
  [ -e "cluster$c.bin" ] && nice -n 10 python3 -u pyverify.py "$c" > "logs/cluster$c.pyverify.txt" 2>&1 &
done
wait
echo "=== $(date -Is) VERIFY_ALL_DONE"

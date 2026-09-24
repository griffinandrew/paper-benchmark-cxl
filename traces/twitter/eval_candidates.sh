#!/usr/bin/env bash
# Usage: ./eval_candidates.sh <cluster> [<cluster> ...]
# Fetches and converts candidate clusters with fetch_convert.sh (same post-max rules),
# then runs the three WSS tools in the foreground and prints one summary block per
# cluster, so candidates can be compared before deciding which to keep.
set -u
cd "$(dirname "$0")"
echo "=== $(date -Is) eval start: $*"
./fetch_convert.sh "$@"
cd wss
for c in "$@"; do
  [ -e "../cluster$c.bin" ] || { echo "cluster$c.bin missing"; continue; }
  ( ../tools-twitter2paper/target/release/twitter2paper v1view "../cluster$c.bin" | ./binwss "cluster$c" > "binwss_cluster$c.txt" 2>&1; echo "EXIT=$?" >> "binwss_cluster$c.txt" ) &
  ( ../tools-twitter2paper/target/release/twitter2paper v1view "../cluster$c.bin" | ./wss_curve "cluster$c" > "wss_curve_cluster$c.csv" 2> "wss_curve_cluster$c.err"; echo "EXIT=$?" >> "wss_curve_cluster$c.err" ) &
  ( ../tools-twitter2paper/target/release/twitter2paper v1view "../cluster$c.bin" | ./wss_ttl "cluster$c" > "wss_ttl_cluster$c.csv" 2> "wss_ttl_cluster$c.err"; echo "EXIT=$?" >> "wss_ttl_cluster$c.err" ) &
done
wait
cd ..
for c in "$@"; do
  echo "===== cluster$c"
  grep -E "^(input_lines|ops|unique_keys|keys_with_size>0|keys_with_ttl>0|max_value_size_seen|max_ttl_seen|dropped_zero_gets|records_written|max_key_len|key_size_mismatch|non_ascii_keys|key_bytes|records_ttl_none|output_bytes|trace_span):" "logs/cluster$c.summary.txt"
  cat "wss/binwss_cluster$c.txt"
  tail -n 1 "wss/wss_ttl_cluster$c.csv"
  cat "wss/wss_curve_cluster$c.err" "wss/wss_ttl_cluster$c.err" | tr "\n" " "; echo
done
df -h . | tail -1
echo "=== $(date -Is) EVAL_DONE"

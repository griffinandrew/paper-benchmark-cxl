#!/usr/bin/env bash
# Usage: ./convert.sh <cluster-number>
# Converts raw/cluster<N>.sort.zst into cluster<N>.bin (paper-benchmark 25-byte records).
set -uo pipefail
cd "$(dirname "$0")"
c="$1"
bin=tools-twitter2paper/target/release/twitter2paper
start=$(date +%s)
if "$bin" convert --key-mode hash --zero-policy post-max --input "raw/cluster${c}.sort.zst" --output "cluster${c}.bin.partial" \
     > "logs/cluster${c}.summary.txt" 2> "logs/cluster${c}.progress.log"; then
  if mv "cluster${c}.bin.partial" "cluster${c}.bin"; then
    echo "OK after $(( $(date +%s) - start ))s" >> "logs/cluster${c}.progress.log"
  else
    echo "FAILED (rename) after $(( $(date +%s) - start ))s" >> "logs/cluster${c}.progress.log"
  fi
else
  echo "FAILED (exit $?) after $(( $(date +%s) - start ))s" >> "logs/cluster${c}.progress.log"
fi

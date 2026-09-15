#!/usr/bin/env bash
# Usage: ./wss_after_convert.sh <cluster> [<cluster> ...]
# Waits for fetch_convert.sh to finish, then runs wss/relaunch_wss.sh (binwss,
# wss_curve, wss_ttl) for every cluster whose .bin was produced.
set -u
cd "$(dirname "$0")"
echo "=== $(date -Is) waiting for fetch_convert.sh ALL_DONE"
until grep -q ALL_DONE logs/fetch_convert.log 2>/dev/null; do sleep 30; done
for c in "$@"; do
  if [ -e "cluster$c.bin" ]; then
    echo "$(date -Is) starting WSS tools for cluster$c"
    wss/relaunch_wss.sh "$c"
  else
    echo "$(date -Is) cluster$c.bin missing, no WSS"
  fi
done
echo "=== $(date -Is) WSS jobs launched"

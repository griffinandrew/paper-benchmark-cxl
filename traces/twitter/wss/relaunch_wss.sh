#!/usr/bin/env bash
# Usage: relaunch_wss.sh <cluster-number>
# Stops any WSS job for that cluster, clears its outputs, and starts exactly one of each tool.
# Patterns live in this file, so they never appear on the invoking command line.
set -u
c="$1"; cd "$(dirname "$0")"
for pat in "sh -c ./binwss cluster$c" "sh -c ./wss_curve cluster$c" "sh -c ./wss_ttl cluster$c" \
           "^./binwss cluster$c" "^./wss_curve cluster$c" "^./wss_ttl cluster$c"; do
  pkill -f "$pat" 2>/dev/null
done
sleep 2
left=$(pgrep -f "^./(binwss|wss_curve|wss_ttl) cluster$c" | wc -l)
echo "left after kill: $left"
rm -f "binwss_cluster$c.txt" "wss_curve_cluster$c.csv" "wss_curve_cluster$c.err" "wss_ttl_cluster$c.csv" "wss_ttl_cluster$c.err"
nohup sh -c "./binwss cluster$c < ../cluster$c.bin > binwss_cluster$c.txt 2>&1; echo EXIT=\$? >> binwss_cluster$c.txt" > /dev/null 2>&1 < /dev/null &
nohup sh -c "./wss_curve cluster$c < ../cluster$c.bin > wss_curve_cluster$c.csv 2> wss_curve_cluster$c.err; echo EXIT=\$? >> wss_curve_cluster$c.err" > /dev/null 2>&1 < /dev/null &
nohup sh -c "./wss_ttl cluster$c < ../cluster$c.bin > wss_ttl_cluster$c.csv 2> wss_ttl_cluster$c.err; echo EXIT=\$? >> wss_ttl_cluster$c.err" > /dev/null 2>&1 < /dev/null &
sleep 3
echo "running now: $(pgrep -f "^./(binwss|wss_curve|wss_ttl) cluster$c" | wc -l) (expect 3)"

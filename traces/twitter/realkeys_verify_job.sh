#!/usr/bin/env bash
# One verification job for the v2 re-conversion. Usage: realkeys_verify_job.sh <kind> <cluster>
#   sv      tools-sampleverify against the raw trace
#   py      pyverify.py (full, pure Python) against the raw trace
#   binwss|wss_curve|wss_ttl  the v1 WSS tool, fed the v2 file through `twitter2paper v1view`
set -uo pipefail
cd "$(dirname "$0")"
kind=$1; c=$2
mkdir -p logs/v2check wss/v2check
case "$kind" in
  sv) nice -n 10 tools-sampleverify/target/release/sampleverify "$c" > "logs/v2check/cluster$c.sampleverify.txt" 2> "logs/v2check/cluster$c.sampleverify.err" ;;
  py) nice -n 10 python3 pyverify.py "$c" > "logs/v2check/cluster$c.pyverify.txt" 2>&1 ;;
  binwss)
    ( cd wss && nice -n 10 ../tools-twitter2paper/target/release/twitter2paper v1view "../cluster$c.bin" | nice -n 10 ./binwss "cluster$c" > "v2check/binwss_cluster$c.txt" 2>&1; echo "EXIT=$?" >> "v2check/binwss_cluster$c.txt" ) ;;
  wss_curve|wss_ttl)
    ( cd wss && nice -n 10 ../tools-twitter2paper/target/release/twitter2paper v1view "../cluster$c.bin" | nice -n 10 "./$kind" "cluster$c" > "v2check/${kind}_cluster$c.csv" 2> "v2check/${kind}_cluster$c.err"; echo "EXIT=$?" >> "v2check/${kind}_cluster$c.err" ) ;;
esac
echo "$(date -Is) done $kind cluster$c exit=$?"

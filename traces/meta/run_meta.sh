#!/usr/bin/env bash
# Converts Meta kvcache 202206 and 202401 into v2 traces as soon as each dataset's five
# downloads are verified, checks each file (`verify`), and measures it with the Twitter
# wss/ tools: one read through `v1view --with-keys` feeds binwss, wss_ttl and wss_curve
# (key + value, wss/kv/), one through `v1view` feeds binwss (values only, wss/).
# Everything runs at low CPU and idle I/O priority, and the converter and v1view keep at most
# 256 MB of a trace in the page cache: this is a shared machine and the disk is slow.
set -u
M=/scratch/heyrichg/traces/meta
T=${T:-$HOME/paper/realkeys-work/target-tools/release/twitter2paper}
WT=$HOME/traces/twitter/wss
LOW="nice -n 10 ionice -c3"
mkdir -p $M/logs $M/wss/kv

measure() {
  local ds=$1 bin=$2 kv=$M/wss/kv p1 p2 rc
  local f1=$M/wss/.fifo1.$$ f2=$M/wss/.fifo2.$$
  rm -f $f1 $f2 && mkfifo $f1 $f2
  $LOW $WT/binwss kvcache_$ds < $f1 > $kv/binwss_kvcache_$ds.txt 2>&1 & p1=$!
  $LOW $WT/wss_ttl kvcache_$ds < $f2 > $kv/wss_ttl_kvcache_$ds.csv 2> $kv/wss_ttl_kvcache_$ds.err & p2=$!
  ( set -o pipefail; $LOW $T v1view --with-keys $bin | tee $f1 $f2 | $LOW $WT/wss_curve kvcache_$ds \
      > $kv/wss_curve_kvcache_$ds.csv 2> $kv/wss_curve_kvcache_$ds.err ); rc=$?
  wait $p1; echo "EXIT=$?" >> $kv/binwss_kvcache_$ds.txt
  wait $p2; echo "EXIT=$?" >> $kv/wss_ttl_kvcache_$ds.err
  echo "EXIT=$rc" >> $kv/wss_curve_kvcache_$ds.err
  rm -f $f1 $f2
  ( set -o pipefail; $LOW $T v1view $bin | $LOW $WT/binwss kvcache_$ds > $M/wss/binwss_kvcache_$ds.txt 2>&1 ); \
    echo "EXIT=$?" >> $M/wss/binwss_kvcache_$ds.txt
}

for ds in 202206 202401; do
  echo "$(date -Is) $ds: waiting for its downloads"
  until [ "$(ls $M/raw/$ds/*.csv.zst.ok 2>/dev/null | wc -l)" = 5 ]; do
    if grep -q '^DONE' $M/raw/download.log; then echo "$(date -Is) $ds: downloads ended without all five files"; exit 1; fi
    sleep 30
  done
  bin=$M/kvcache_$ds.bin
  if [ -e $bin ]; then
    echo "$(date -Is) $ds: $bin exists, not converting again"
  else
  echo "$(date -Is) $ds: converting"
  if ! $LOW $T meta --output $bin.partial $M/raw/$ds/kvcache_traces_{1..5}.csv.zst \
       > $M/logs/kvcache_$ds.summary.txt 2> $M/logs/kvcache_$ds.err; then
    echo "$(date -Is) $ds: CONVERT FAILED (see logs/kvcache_$ds.err)"; continue
  fi
  mv $bin.partial $bin
  echo "$(date -Is) $ds: converted, $(grep records_written $M/logs/kvcache_$ds.summary.txt)"
  fi
  $LOW $T verify $bin > $M/logs/kvcache_$ds.verify.txt 2>&1
  echo "$(date -Is) $ds: verify $(tail -1 $M/logs/kvcache_$ds.verify.txt)"
  measure $ds $bin
  echo "$(date -Is) $ds: measured, $(grep -h -o 'WSS_GB=[0-9.]*' $M/wss/kv/binwss_kvcache_$ds.txt) key+value"
done
echo "$(date -Is) ALL_DONE"

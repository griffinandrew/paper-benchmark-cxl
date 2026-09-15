#!/usr/bin/env bash
# Re-run the fixed wss_ttl on every cluster into a side directory, then compare the first
# 11 columns (everything except elapsed_s and the new byte columns) with the published CSVs.
cd ~/traces/twitter/wss
R=../logs/wss_ttl_rerun
for c in 19 37 26 50 53 3 7 8 35 45 49 23; do
  ( nice -n 10 ./wss_ttl cluster$c < ../cluster$c.bin > $R/wss_ttl_cluster$c.csv 2> $R/wss_ttl_cluster$c.err; echo "EXIT=$?" >> $R/wss_ttl_cluster$c.err ) &
done
wait
for c in 19 37 26 50 53 3 7 8 35 45 49 23; do
  if cmp -s <(cut -d, -f1-11 wss_ttl_cluster$c.csv) <(cut -d, -f1-11 $R/wss_ttl_cluster$c.csv); then r=identical; else r=DIFFERENT; fi
  echo "cluster$c $r $(tail -n 1 $R/wss_ttl_cluster$c.err)"
done
echo RERUN_DONE

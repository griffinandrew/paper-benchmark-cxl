#!/bin/bash
# Task B driver: sampled passes for six clusters in parallel, exact nibble-partition passes for 3, 7, 35 in sequence.
cd ~/taskb_verify || exit 1
TAGS=0x3C,0xA7,0x11,0x5E,0x72,0x93,0xC8,0xF1
for c in 19 37 35 3 7 23; do
  nice -n 10 python3 twstat.py --cluster $c --mask 0xFF --values $TAGS --out sample_c$c.json > sample_c$c.log 2>&1 &
done
for c in 3 7 35; do
  mkdir -p exact_c$c
  pids=()
  for i in 0 2 4 6 8 10 12 14; do
    nice -n 10 python3 twstat.py --cluster $c --mask 0x0F --values $i,$((i+1)) --save-arrays \
      --out exact_c$c/part_$i.json > exact_c$c/part_$i.log 2>&1 &
    pids+=($!)
  done
  wait "${pids[@]}"
  echo "exact $c done $(date)" >> driver.log
done
wait
echo "all done $(date)" >> driver.log

#!/bin/bash
# Exact nibble-partition passes for 37 and 23 (peak-live check), 4 single-partition processes at a time.
cd ~/taskb_verify || exit 1
while ! grep -q "all done" driver.log; do sleep 15; done
for c in 37 23; do
  mkdir -p exact_c$c
  seq 0 15 | xargs -P 4 -I{} sh -c "nice -n 10 python3 twstat.py --cluster $c --mask 0x0F --values {} --save-arrays --out exact_c$c/part_{}.json > exact_c$c/part_{}.log 2>&1"
  echo "exact $c done $(date)" >> driver2.log
done
echo "all done $(date)" >> driver2.log

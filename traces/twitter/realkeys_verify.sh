#!/usr/bin/env bash
# Verifies the v2 re-conversion: sampleverify on every cluster, full pyverify on the small
# ones, and the three WSS tools re-run through v1view and diffed against their saved v1
# outputs (identical output means the v2 file replays exactly the v1 request stream).
set -u
cd "$(dirname "$0")"
jobs() { for c in "$@"; do echo "sv $c"; for t in binwss wss_curve wss_ttl; do echo "$t $c"; done; done; }
compare() {
  for c in "$@"; do
    b=$(cmp -s "wss/binwss_cluster$c.txt" "wss/v2check/binwss_cluster$c.txt" && echo same || echo DIFF)
    cu=$(cmp -s <(cut -d, -f1-7 "wss/wss_curve_cluster$c.csv") <(cut -d, -f1-7 "wss/v2check/wss_curve_cluster$c.csv") && echo same || echo DIFF)
    tt=$(cmp -s <(cut -d, -f1-11,13- "logs/wss_ttl_rerun/wss_ttl_cluster$c.csv") <(cut -d, -f1-11,13- "wss/v2check/wss_ttl_cluster$c.csv") && echo same || echo DIFF)
    sv=$(grep -h RESULT "logs/v2check/cluster$c.sampleverify.txt" 2>/dev/null)
    py=$(grep -h RESULT "logs/v2check/cluster$c.pyverify.txt" 2>/dev/null)
    echo "cluster$c  binwss=$b  wss_curve=$cu  wss_ttl=$tt  sampleverify: ${sv:-none}  pyverify: ${py:-not run}"
  done
}
W1="26 50 45 53 3 7 8 35 49 19"
echo "=== $(date -Is) wave-1 checks"
{ jobs $W1; for c in 26 50 53 45; do echo "py $c"; done; } | xargs -P 10 -n 2 ./realkeys_verify_job.sh
compare $W1 | tee logs/v2check/SUMMARY.txt
echo "=== $(date -Is) waiting for clusters 23 and 37"
until grep -q -E "ALL_DONE|not starting" logs/realkeys_convert.log; do sleep 60; done
tail -12 logs/realkeys_convert.log
jobs 23 37 | xargs -P 8 -n 2 ./realkeys_verify_job.sh
compare 23 37 | tee -a logs/v2check/SUMMARY.txt
echo "=== $(date -Is) VERIFY_DONE"

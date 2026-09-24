#!/usr/bin/env bash
# Working sets that count what a cache holds per object -- its key AND its value:
# the three wss/ tools, fed each v2 file through `twitter2paper v1view --with-keys`.
# Outputs in wss/kv/. The value-only outputs stay in wss/ (and wss/v2check/).
set -u
cd "$(dirname "$0")"
export CONV=${CONV:-$HOME/paper/realkeys-work/target-conv/release/twitter2paper}
mkdir -p wss/kv
job() {
  set -o pipefail
  kind=$1; c=$2
  cd "$HOME/traces/twitter/wss"
  if [ "$kind" = binwss ]; then
    nice -n 10 "$CONV" v1view --with-keys "../cluster$c.bin" | nice -n 10 ./binwss "cluster$c" > "kv/binwss_cluster$c.txt" 2>&1
    echo "EXIT=$?" >> "kv/binwss_cluster$c.txt"
  else
    nice -n 10 "$CONV" v1view --with-keys "../cluster$c.bin" | nice -n 10 "./$kind" "cluster$c" > "kv/${kind}_cluster$c.csv" 2> "kv/${kind}_cluster$c.err"
    echo "EXIT=$?" >> "kv/${kind}_cluster$c.err"
  fi
  echo "$(date -Is) done kv $kind cluster$c"
}
export -f job
jobs() { for c in "$@"; do for t in binwss wss_curve wss_ttl; do echo "$t $c"; done; done; }
echo "=== $(date -Is) kv: wave-1 clusters"
jobs 26 50 45 53 3 7 8 35 49 19 | xargs -P 6 -n 2 bash -c 'job "$0" "$1"'
echo "=== $(date -Is) kv: waiting for verification of 23 and 37 to finish"
until grep -q VERIFY_DONE logs/realkeys_verify.log; do sleep 60; done
jobs 23 37 | xargs -P 6 -n 2 bash -c 'job "$0" "$1"'
echo "=== $(date -Is) KV_DONE"

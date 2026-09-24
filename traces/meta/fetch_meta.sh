#!/usr/bin/env bash
# Downloads Meta's CacheLib kvcache traces 202206 and 202401 (public bucket, no credentials) into
# raw/<dataset>/, zstd-compressed. Each file is then checked: its decompressed byte count must
# equal the bucket's Content-Length. The sha256 of the decompressed CSV is recorded beside it.
BASE=https://cachelib-workload-sharing.s3.amazonaws.com/pub/kvcache
OUT=${OUT:-/scratch/heyrichg/traces/meta/raw}

fetch() {
  set -o pipefail
  local rel=$1 dst=$OUT/$1.zst want got
  if [ -e "$dst.ok" ]; then echo "have $rel"; return 0; fi
  want=$(curl -fsSI "$BASE/$rel" | tr -d '\r' | awk 'tolower($1) == "content-length:" { print $2 }')
  if [ -z "$want" ]; then echo "FAILED $rel: no Content-Length"; return 1; fi
  for attempt in 1 2 3; do
    rm -f "$dst" "$dst.ok" "$dst.sha256"
    if curl -fsS "$BASE/$rel" | zstd -q -T2 -3 -o "$dst"; then
      got=$(zstd -dc "$dst" | wc -c)
      if [ "$got" = "$want" ]; then
        zstd -dc "$dst" | sha256sum | cut -d' ' -f1 > "$dst.sha256"
        echo "$want" > "$dst.ok"
        echo "ok     $rel  $want B  ($(stat -c %s "$dst") B compressed)  $(date +%H:%M:%S)"
        return 0
      fi
      echo "SIZE MISMATCH $rel attempt $attempt: got $got, want $want"
    else
      echo "FAILED $rel attempt $attempt"
    fi
  done
  return 1
}
export -f fetch
export BASE OUT
echo "start $(date +%H:%M:%S)"
printf '%s\n' 202206/kvcache_traces_{1..5}.csv 202401/kvcache_traces_{1..5}.csv | xargs -P 4 -I{} bash -c 'fetch {}'
echo "DONE $(date +%H:%M:%S)"

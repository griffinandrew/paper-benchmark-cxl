## Read-through characteristics, all converted clusters

Computed from the `.bin` files by `wss/binwss`, `wss/wss_ttl` and the converter summaries. A read-through replay sends every record as a GET, and a GET that misses is followed by one SET of that record size. So the SET count is the miss count.

- **GET:SET (infinite cache)**: each distinct object misses exactly once, so SETs = distinct objects. Written as `1 : distinct/records`. This is a floor: a finite cache evicts and misses more.
- **GET:SET (TTL honoured)**: the same, but an expired object is filled again (`wss_ttl` fills). Only `--native-time` replays apply TTLs.
- **Object size**: one sample per distinct object at its size. Every record for a key carries the same size, so first-fill size and max size agree. The mean is WSS / distinct objects. The per-request mean weights each size by how often it is read.
- **WSS (read-through)**: sum over distinct objects of object size, i.e. what an infinite read-through cache holds with TTLs ignored. Per-object metadata is not included.

| trace | GET records | distinct objects | GET:SET, infinite cache | GET:SET, TTL honoured | mean object | mean per request | p25 | p50 | p75 | p99 | WSS (read-through) | peak live w/ TTL | span |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| cluster19 | 1,404,330,398 | 295,517,850 | 1 : 0.2104 | 1 : 0.3496 | 99 B | 106 B | 89 B | 101 B | 114 B | 137 B | 27.27 GiB | 3.62 GiB | 7.27 d |
| cluster37 | 1,915,084,646 | 583,626,220 | 1 : 0.3048 | 1 : 0.5245 | 20,358 B | 9,780 B | 1,276 B | 12,687 B | 25,611 B | 79,076 B | 11065.43 GiB | 1.28 GiB | 7.24 d |
| cluster26 | 110,029,212 | 12,211,000 | 1 : 0.1110 | 1 : 0.3664 | 947 B | 1,356 B | 113 B | 220 B | 490 B | 12,403 B | 10.76 GiB | 0.07 GiB | 7.39 d |
| cluster50 | 71,123,080 | 2,118,036 | 1 : 0.0298 | 1 : 0.4650 | 66,088 B | 82,993 B | 37,046 B | 71,467 B | 109,298 B | 114,170 B | 130.36 GiB | 9.08 GiB | 6.86 d |
| cluster53 | 178,433,133 | 2,825,288 | 1 : 0.0158 | 1 : 0.0158 | 5,338 B | 10,965 B | 8 B | 96 B | 5,049 B | 36,630 B | 14.05 GiB | 14.07 GiB | 2.14 d |
| cluster3 | 814,633,646 | 6,239,718 | 1 : 0.0077 | 1 : 0.0077 | 109 B | 126 B | 57 B | 65 B | 103 B | 748 B | 0.63 GiB | 0.62 GiB | 7.30 d |
| cluster7 | 851,370,561 | 4,467,941 | 1 : 0.0052 | 1 : 0.1138 | 2,065 B | 2,407 B | 1,937 B | 2,094 B | 2,194 B | 2,653 B | 8.59 GiB | 2.77 GiB | 7.24 d |
| cluster8 | 655,690,742 | 265,926 | 1 : 0.0004 | 1 : 0.0801 | 13,508 B | 37,879 B | 3,386 B | 8,010 B | 16,989 B | 86,905 B | 3.35 GiB | 2.84 GiB | 7.28 d |
| cluster35 | 1,159,604,930 | 40,835,282 | 1 : 0.0352 | 1 : 0.0352 | 1,893 B | 1,961 B | 318 B | 985 B | 3,584 B | 5,388 B | 71.98 GiB | 0.02 GiB | 7.23 d |
| cluster45 | 148,615,461 | 43,279,039 | 1 : 0.2912 | 1 : 0.2912 | 121 B | 117 B | 117 B | 122 B | 126 B | 208 B | 4.88 GiB | 4.88 GiB | 7.27 d |
| cluster49 | 415,283,000 | 1,115,894 | 1 : 0.0027 | 1 : 0.0142 | 10,827 B | 36,210 B | 763 B | 3,475 B | 13,845 B | 59,148 B | 11.25 GiB | 10.64 GiB | 7.26 d |
| cluster23 | 1,995,856,345 | 1,360,987,963 | 1 : 0.6819 | 1 : 0.6908 | 225 B | 177 B | 127 B | 129 B | 220 B | 1,082 B | 285.34 GiB | 0.15 GiB | 7.21 d |

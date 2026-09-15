## Record-level verification of the conversions

Every converted `.bin` was checked against its raw `.sort.zst`, with code written separately from `twitter2paper`.

- **Full check** (`pyverify.py <N>`, pure Python). It rebuilds the expected GET stream from the raw CSV and compares every record. The rules checked: a raw get/gets is emitted iff its key has a nonzero size somewhere in the trace; `ts = csv_seconds x 1000`; `cmd = 0`; size = the key's max size over all ops; ttl = the key's max TTL over all ops; one raw key maps to one u64 and no two keys share one; no records are left over.
- **Sampled check** (`tools-sampleverify <N>`, Rust). For traces whose key count is too large for the full check, it follows every key with `xxh3 & 0xFF == 0x5A` (1 in 256) through the whole raw trace and the whole `.bin`. Per key it checks the emitted count, size, TTL, and an order-sensitive fold of the timestamps. Over the whole `.bin` it checks that every command byte is 0 and that timestamps never decrease. It shares only the hash function with the converter.

| trace | check | records compared | zero-size GETs kept | GETs dropped (key never sized) | result |
|---|---|--:|--:|--:|---|
| cluster19 | sampled, 1/256 keys | 5,473,831 of 1,404,330,398 | - | 98,966,609 (converter count) | PASS |
| cluster37 | sampled, 1/256 keys | 6,969,183 of 1,915,084,646 | - | 139,538,316 (converter count) | PASS |
| cluster26 | full | 110,029,212 | 48,746,316 | 111,469 | PASS |
| cluster50 | full | 71,123,080 | 30,705,791 | 1,610,723 | PASS |
| cluster53 | full | 178,433,133 | 11,190,992 | 38,977,853 | PASS |
| cluster3 | full | 814,633,646 | 3,968,902 | 80 | PASS |
| cluster7 | full | 851,370,561 | 193,224,393 | 11 | PASS |
| cluster8 | full | 655,690,742 | 19,551,508 | 3,146 | PASS |
| cluster35 | full | 1,159,604,930 | 2,803,316 | 594,174,714 | PASS |
| cluster45 | full | 148,615,461 | 29,502,592 | 45,640,892 | PASS |
| cluster49 | full | 415,283,000 | 16,540,068 | 40,004,576 | PASS |
| cluster23 | sampled, 1/256 keys | 7,476,185 of 1,995,856,345 | - | 2,509,423 (converter count) | PASS |

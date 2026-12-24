# Historical SDK adapter results

SDK adapters, not Pipsqueak CLI performance. App snapshot
`471cc902165cf48b55148da7273a3bc20f841ce8`, Rust SDK `ebe2537611fb8b756941edcdc61f6e154f3cc821`, TS
Applesauce `6642bf3925e5cfdfd4e17174c094609c3f6d2517`. Native batching/coalescing/output remain
included.

Each case starts with 128 cached notes plus older prefill, then 383 foreground notes as 1,149
deliveries in 24 bursts 200 ms apart. Dense observes 383 eligible IDs; sparse 48. Four REQs.
External p95 spans first offer to parsed stdout containing each ID; omissions censor p95. Missed
cutoff, visibility>200 ms, offer slip>5 ms or crossing burst excludes release comparison. Paced rate
is not saturation throughput. One shared host limits inference.

Measurement cells show Rust / TS. The p95 ratio is TS/Rust; rate ratio is Rust/TS. Peak bytes are
pre-stop process VmHWM, including runtime, startup and prefill.

These exact tables are checked against retained samples. Diagnostic/confirmation runs instrument
verifier paths and cannot establish release speed. Preserve exclusions rather than combine
workloads.

## Release

| Retained | View | TS verifier | Visible p95 ms | Paced deliveries/s | Peak bytes | p95 / rate ratio or exclusion |
|---:|---|---|---:|---:|---:|---|
| 512 | dense | JS | 45.03 / 104.85 | 249.0 / 243.3 | 7,766,016 / 106,598,400 | 2.33× / 1.024× |
| 512 | dense | full-WASM | 7.10 / 40.82 | 243.8 / 247.7 | 7,794,688 / 114,171,904 | 5.75× / 0.984× |
| 512 | sparse | JS | 8.21 / 102.35 | 249.2 / 245.1 | 7,790,592 / 107,798,528 | Rust offer slip 5.159 ms, TS offer slip 5.266 ms |
| 512 | sparse | full-WASM | 17.95 / 46.75 | 248.6 / 247.5 | 7,880,704 / 110,669,824 | 2.60× / 1.005× |
| 8,192 | dense | JS | 18.72 / 28.13 | 248.2 / 247.0 | 18,206,720 / 188,248,064 | Rust offer slip 9.122 ms |
| 8,192 | dense | full-WASM | 3.61 / 36.12 | 249.2 / 249.3 | 18,194,432 / 139,321,344 | 10.02× / 1.000× |
| 8,192 | sparse | JS | 5.85 / 66.35 | 249.4 / 246.6 | 18,083,840 / 171,302,912 | Rust offer slip 24.283 ms |
| 8,192 | sparse | full-WASM | 0.78 / 28.20 | 249.4 / 249.0 | 18,030,592 / 131,948,544 | TS offer slip 6.203 ms |

## Diagnostic

| Retained | View | TS verifier | Visible p95 ms | Offer delay p95 ms | Foreground verified/s | Prefill verified/s | Peak bytes | REQs and checks each | Delivery and schedule gate |
|---:|---|---|---:|---:|---:|---:|---:|---|---|
| 512 | dense | JS | 9.19 / 206.92 | 6.29 / 150.75 | 248.3 / 241.8 | — / — | 7,630,848 / 107,565,056 | 4 / 1,278 | TS 3 cutoff misses, TS 32 late, 0 omitted |
| 512 | dense | full-WASM | 19.88 / 57.56 | 12.72 / 38.69 | 247.7 / 247.3 | — / — | 7,794,688 / 110,129,152 | 4 / 1,278 | Rust offer slip 5.255 ms |
| 512 | sparse | JS | 5.03 / 116.79 | 3.06 / 143.92 | 249.2 / 241.7 | — / — | 7,737,344 / 107,679,744 | 4 / 1,278 | passed |
| 512 | sparse | full-WASM | 4.63 / 39.25 | 2.78 / 28.69 | 249.1 / 248.5 | — / — | 7,909,376 / 114,884,608 | 4 / 1,278 | TS offer slip 5.727 ms |
| 8,192 | dense | JS | 10.23 / 87.58 | 7.88 / 122.99 | 249.1 / 241.3 | 2,609.0 / 435.2 | 18,214,912 / 194,269,184 | 4 / 24,318 | TS offer slip 6.519 ms |
| 8,192 | dense | full-WASM | 0.82 / 17.32 | 0.18 / 7.58 | 249.1 / 249.0 | 3,871.1 / 1,875.3 | 18,178,048 / 133,632,000 | 4 / 24,318 | passed |
| 8,192 | sparse | JS | 3.99 / 515.91 | 1.67 / 453.15 | 249.1 / 244.1 | 3,682.8 / 278.4 | 18,169,856 / 175,484,928 | 4 / 24,318 | TS 7 cutoff misses, TS 13 late, 0 omitted, TS offer slip 8.747 ms |
| 8,192 | sparse | full-WASM | 8.08 / 38.96 | 7.08 / 30.53 | 248.9 / 248.5 | 2,750.4 / 1,503.9 | 18,132,992 / 132,333,568 | 4 / 24,318 | TS 1 cutoff miss, TS offer slip 86.598 ms, TS 1 burst crossing |
| 65,536 | dense | JS | 0.66 / 39.31 | 0.13 / 46.78 | 249.3 / 247.7 | 4,330.8 / 556.4 | 95,834,112 / 277,245,952 | 4 / 196,350 | passed |
| 65,536 | dense | full-WASM | 0.68 / 17.18 | 0.15 / 5.41 | 249.3 / 249.2 | 4,955.1 / 2,792.6 | 95,842,304 / 273,702,912 | 4 / 196,350 | passed |
| 65,536 | sparse | JS | 4.77 / 37.63 | 0.31 / 46.45 | 249.4 / 247.5 | 3,824.1 / 815.1 | 95,555,584 / 274,350,080 | 4 / 196,350 | passed |
| 65,536 | sparse | full-WASM | 0.87 / 18.11 | 0.23 / 6.24 | 249.4 / 249.1 | 6,062.7 / 4,037.0 | 95,420,416 / 212,185,088 | 4 / 196,350 | passed |

## Confirmation

| Retained | View | TS verifier | Visible p95 ms | Offer delay p95 ms | Foreground verified/s | Prefill verified/s | Peak bytes | REQs and checks each | Delivery and schedule gate |
|---:|---|---|---:|---:|---:|---:|---:|---|---|
| 512 | dense | JS | 0.57 / 66.72 | 0.12 / 59.44 | 249.4 / 247.7 | — / — | 7,610,368 / 109,527,040 | 4 / 1,278 | passed |
| 512 | dense | full-WASM | 0.56 / 17.20 | 0.12 / 5.82 | 249.4 / 249.3 | — / — | 7,680,000 / 111,456,256 | 4 / 1,278 | passed |
| 512 | sparse | JS | 0.69 / 27.81 | 0.10 / 35.42 | 249.4 / 247.7 | — / — | 7,770,112 / 108,003,328 | 4 / 1,278 | passed |
| 512 | sparse | full-WASM | 0.74 / 17.59 | 0.11 / 5.62 | 249.4 / 249.2 | — / — | 7,806,976 / 111,071,232 | 4 / 1,278 | passed |
| 8,192 | dense | JS | 0.63 / 23.56 | 0.12 / 34.24 | 249.4 / 247.7 | 7,570.6 / 1,086.0 | 18,051,072 / 184,070,144 | 4 / 24,318 | passed |
| 8,192 | dense | full-WASM | 0.63 / 16.93 | 0.14 / 4.84 | 249.4 / 249.3 | 7,528.9 / 4,414.4 | 18,169,856 / 133,578,752 | 4 / 24,318 | passed |
| 8,192 | sparse | JS | 0.77 / 23.08 | 0.61 / 35.10 | 249.4 / 247.7 | 7,644.1 / 1,066.7 | 17,932,288 / 182,792,192 | 4 / 24,318 | passed |
| 8,192 | sparse | full-WASM | 0.79 / 17.99 | 0.11 / 4.90 | 249.4 / 249.2 | 7,559.0 / 4,314.9 | 18,268,160 / 132,767,744 | 4 / 24,318 | passed |

## Pressure

| Retained | View | Rust late / omitted | JS late / omitted | Full-WASM late / omitted |
|---:|---|---:|---:|---:|
| 512 | dense | 63 / 15 | 80 / 0 | 78 / 0 |
| 512 | sparse | 10 / 0 | 10 / 0 | 10 / 0 |
| 8,192 | dense | 58 / 15 | 80 / 0 | 80 / 0 |
| 8,192 | sparse | 8 / 0 | 10 / 0 | 10 / 0 |
| 65,536 | dense | 58 / 15 | earlier pin | earlier pin |

Initial diagnostic gates passed for 6/12 pairs. Confirmation gates passed for 8/8 pairs.
At least one pair passed for 12/12 workload keys.

## Reproduce arithmetic

```sh
python3 -B docs/live-cost-replay/check.py
python3 -O -B docs/live-cost-replay/check.py
```

[Samples](live-cost-replay/samples.json)  retain inputs/revision anchors. [Full method and original
exclusions](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/live-cost-replay.md).
[Other measurements](BENCHMARKS.md).

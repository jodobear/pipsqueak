# Live timeline costs at the delivered SDK pin

This replay uses Timeline `471cc902165cf48b55148da7273a3bc20f841ce8`'s SDK
pin `ebe2537611fb8b756941edcdc61f6e154f3cc821`. Rust 1.100.1 builds the
prefill-capable external SDK adapter in release mode, offline and locked. The
TS adapter uses Applesauce `6642bf3925e5cfdfd4e17174c094609c3f6d2517`, Node
26.15.0, nostr-tools 2.26.1 for JS or nostr-wasm 0.1.0 for full-WASM. It
preserves the default TS batching and Rust coalescing. These are SDK adapter
results. Earlier campaigns used an older Rust SDK pin. [512-event release](live-timeline-evidence.md) · [Larger releases](scale-timeline-evidence.md)

A separate [slow-reader adapter replay](live-cost-replay/pressure/pressure.md)
records bounded FIFO visibility, shutdown controls and timing exclusions.

## Matched work

Both adapters ingest 128 signed cache notes, then an older B-only prefill of
`N - 512` notes at retained N of 512, 8,192 or 65,536. Two live subscriptions
receive each note three times, twice on R1 and once on R2. One profile arrives
on R1 while the R2 profile request times out. Foreground sends 383 distinct
notes as 1,149 frames in 24 bursts, 200 ms apart. All cases issue four REQs.
Dense selects both authors. Sparse selects A, with 64 matching notes overall.
Both views display newest 50. The timed signed inputs have unique timestamps.

The independent raw audit compares exact final signed rows, both public source
maps, final ordered page and profile. It tracks each eligible ID's first
visibility and independently reconstructs all 24 cutoff projections. The
latency p95 spans the first offer to the first parsed stdout record containing
the ID, over all 383 dense or 48 sparse foreground IDs. An omitted ID censors
p95. A missed cutoff, first visibility after 200 ms, offer slip above 5 ms or
burst crossing excludes the pair from release ratios. Good final state alone
cannot satisfy this timing gate.

Each nominal comparison uses one adjacent pair per view and TS mode. JS order
is Rust then TS. Full-WASM reverses order. Clients use CPUs 0 and 2 at nice 19.
Controller uses CPU 6. Fresh processes run serially on one Linux host under
shared load. At 65,536 the outer process lifetime expands to 900 s to allow
prefill. The prefill progress checks and delivery deadlines stay in force.

The launcher binds the Rust executable, Node and TS bundle per case. The first
resolved TS package snapshot was taken during the 65,536 diagnostics. It checks
13 runtime package trees and the actual embedded WASM payload against the packaged
`.wasm`. Release and diagnostic package trees differ only in the two verifier
probe files. The lower-scale confirmation checks the same package snapshot
before and after collection.

## Uninstrumented release runs

All 16 cases at 512 and 8,192 passed final-state audit. Four of eight pairs
passed the timing gates. All four missed 100× for visible p95 and paced rate.
Largest eligible ratios were 10.02× for p95 and 1.024× for rate. Four pairs
exceeded the 5 ms offer-slip limit. The table includes all per-case values.

Rust / TS values appear in each measurement cell. Peak bytes are process
VmHWM before stop, including runtime, startup and prefill. The p95 ratio is
TS / Rust. Rate ratio is Rust / TS and counts 1,149 deliveries over first offer
through final live-counter observation. Fixed offer spacing limits that rate.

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

The 65,536-event uninstrumented release comparison remains at the older SDK
pin. All 12 eligible historical pairs missed 100×. [Historical results](scale-timeline-evidence.md)

## Verification and offer delay

Diagnostic copies timestamp entry and successful return on existing verifier
paths. Rust records `VerifiedEvent` success. JS and full-WASM require the
underlying successful hash and signature path on each delivered object. The
audit matches every check on event ID, source and occurrence, including
both R1 deliveries. Cache checks count separately from relay delivery.

Offer delay spans the controller's timestamp immediately before its WebSocket
write to verifier entry. Both clocks use Linux `CLOCK_MONOTONIC`. Delay includes
transport, scheduling and decode. Verified/s divides successful checks by the
interval from first offer to last verifier return in each named phase. Prefill
uses guarded chunks and cumulative acceptance barriers. Foreground uses the
fixed live offer schedule. Diagnostic timings include probe overhead.

All 24 initial diagnostic cases passed exact final-state and verifier-call
audit. All four 65,536 pairs passed delivery and schedule gates. Each process
records 128 cache checks, one profile check
and 1,149 foreground checks. Prefill adds three checks per older note. Live
accepted counts on R1 and R2 are 766 / 383, 16,126 / 8,063 and 130,814 / 65,407
by retained size. REQs and checks are per process. Other cells show Rust / TS.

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

An offer-slip-only exclusion can still have exact delivery at every cutoff.
Late visibility measures elapsed time after the actual offer. Omission records
an ID absent from all stdout snapshots during the run. Probe overhead and host
load contribute to observed timings. Gate status measures delivery and schedule
agreement for the diagnostic case. Release ratios use uninstrumented cases.

## Lower-scale confirmation

One predeclared second diagnostic matrix at 512 and 8,192 reverses Rust/TS order
within each pair. Same signed fixtures, native output and timing gates. Heavy
builds were coordinated around this window. Each matrix keeps its own gate
results.

All 16 confirmation processes passed the exact final-state and verifier-call
audits. Maximum offer slip was 1.719 ms across confirmation and 86.598 ms across
initial diagnostics. Case-end CPU PSI some avg10 ranged from 0.00% to 0.76%
during confirmation and 0.06% to 9.35% during initial diagnostics. I/O PSI some
avg10 was 82.19% to 92.18% and 40.50% to 74.78%, respectively. These endpoint
samples describe host conditions. The cause of each miss remains unmeasured.

Initial diagnostic gates passed for 6/12 pairs. Confirmation gates passed for 8/8 pairs.
At least one pair passed for 12/12 workload keys.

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

## Slow readers

Separate cases pause the actual stdout transport for one second at burst 9.
Foreground offers keep their original schedule. The controller confirms unread
pipe or buffer bytes and unchanged reader byte counts during the pause.

Each cell gives late then visible / never visible, with a 200 ms visibility
deadline. Each 512 and 8,192 case missed cutoffs 9 through 13 and recovered the
exact final signed rows, source sets and newest 50. All 15 foreground IDs
omitted in each dense Rust case were present with both sources in the final
store. This matters to callers that need every intermediate delivery.

| Retained | View | Rust late / omitted | JS late / omitted | Full-WASM late / omitted |
|---:|---|---:|---:|---:|
| 512 | dense | 63 / 15 | 80 / 0 | 78 / 0 |
| 512 | sparse | 10 / 0 | 10 / 0 | 10 / 0 |
| 8,192 | dense | 58 / 15 | 80 / 0 | 80 / 0 |
| 8,192 | sparse | 8 / 0 | 10 / 0 | 10 / 0 |
| 65,536 | dense | 58 / 15 | earlier pin | earlier pin |

The current 65,536 dense Rust case also missed cutoffs 9 through 13 and
recovered exact final state. Five of 12 lower-scale cases and this larger Rust
case sampled a `pipe_write` wait channel. Those samples identify a kernel pipe
wait channel only. All 13 cases independently proved actual reader transport
pause and clean shutdown. [Earlier full 65,536 pause matrix](timeline-recovery.md)

## Same-second controls

Two signed notes tie on timestamp. Each order inserts six copies, twice per
note with R1 provenance and once with R2 provenance. Rust's retained-store
projection displays the lower ID at
limit 1 in both orders. TS's immediate live model displays the last distinct
arrival in both verifier modes. Its warm query displays the lower ID. Both
orders retain both signed notes and both sources. The low-then-high arrival
therefore disagrees at the live cutoff. These six views are untimed controls.

## Reproduction

The compact rows preserve offer slips, missed cutoffs, visibility counts,
verification rates, memory and audit digests. The checker recalculates rates
and release ratios, validates membership and recomputes the timing gates.
Exact signed fixtures, controller and verifier scripts, raw ledgers and
package-tree snapshots stay with the private run evidence.
[Compact samples](live-cost-replay/samples.json)

```sh
python3 -B docs/live-cost-replay/check.py
python3 -B -O docs/live-cost-replay/check.py
```

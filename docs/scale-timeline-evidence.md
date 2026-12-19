# Larger SDK timeline comparisons

[Replay at the delivered SDK pin](live-cost-replay.md) includes current verifier work and offer-delay measurements.

At 8,192 and 65,536 retained events, all 12 measured pairs per size were eligible.
Zero pairs reached 100x for external p95 or paced rate at either size. Median
TS/Rust p95 ratios span 22.78x..40.68x at 8,192 and 21.85x..49.66x at 65,536.
Native output and batching costs remain included. One throttled host limits inference.

Both 32-process releases passed strict audit. Audited rows and summaries match
campaign originals byte-for-byte. Independent raw reviews confirmed both sizes.
This report reproduces extracted arithmetic and source anchors, rather than
repeating those raw-ledger audits.

These releases are separate from [conditional 512-event results and Rust-only warm
reads](live-timeline-evidence.md). Scale runs add prefill, prospective runtime
binding, priority and activation changes. No pooling across those scopes.

## Results and charts

Each chart shows paired TS/Rust p95 median with observed min/max over three pairs
per group, then absolute per-runtime p95 median and observed range in milliseconds.
Right-hand column lists median ratios separately from plotted values. Dashed
line marks 100x target. Axes start at zero. Whiskers are observed variation,
not confidence intervals. Absolute medians do not determine median paired ratios.

![8,192-event SDK comparison. All paired p95 ranges remain below 100x. Rust medians are below 1 ms and TS medians range from 17 to 30 ms.](scale-timeline-evidence/p95-8192.png)

Figure 1. 8,192-event external p95 ratios and absolute times. All 12 pairs miss
100x. Dense full-WASM includes Rust p95 of 2.508 ms, giving a 6.745x pair despite
28.367x group median. No removal of that eligible result.

![65,536-event SDK comparison. All paired p95 ranges remain below 100x. Rust medians are below 1 ms and TS medians range from 18 to 28 ms.](scale-timeline-evidence/p95-65536.png)

Figure 2. 65,536-event external p95 ratios and absolute times. All 12 pairs miss
100x. Sparse full-WASM includes Rust p95 of 1.536 ms, giving an 11.820x pair.

| Retained N | View / TS verifier | Paired p95 TS/Rust median [min, max] | Absolute p95 median ms, Rust / TS | Paced Rust/TS median |
|---:|---|---:|---:|---:|
| 8,192 | dense / JS | 38.5431 [23.6768, 52.7353] | 0.7258 / 28.5973 | 1.007226 |
| 8,192 | dense / full-WASM | 28.3674 [6.7449, 28.6301] | 0.6029 / 17.0160 | 1.000317 |
| 8,192 | sparse / JS | 40.6770 [26.0703, 46.0872] | 0.7922 / 29.8046 | 1.006957 |
| 8,192 | sparse / full-WASM | 22.7770 [22.1173, 23.7244] | 0.7795 / 17.7461 | 1.000692 |
| 65,536 | dense / JS | 49.6634 [44.0866, 50.9880] | 0.5938 / 28.3096 | 1.006995 |
| 65,536 | dense / full-WASM | 29.3312 [27.9062, 30.6685] | 0.5969 / 17.5083 | 1.000631 |
| 65,536 | sparse / JS | 33.9710 [33.0696, 38.3929] | 0.8312 / 28.2370 | 1.007123 |
| 65,536 | sparse / full-WASM | 21.8518 [11.8203, 23.0769] | 0.8174 / 17.9982 | 1.000538 |

[Compact run samples](scale-timeline-evidence/samples.json) retain all 64 runs,
including warmups, original order and process spans. Each run includes all eligible
foreground latency samples, p95, paced window/rate, offer slips, retained and
accepted counts, REQs, lifetime stdout bytes/records and pre-stop VmHWM bytes.
Latencies preserve audited values and eligible-ID order, with identities omitted.
Extraction checked each latency against first observation minus first send and
matched every paired ratio and absolute summary against anchored audited reports.

For each eligible ID, external latency is first stdout observation minus first
foreground send, both on controller clock. Nearest-rank p95 uses all 383 dense or 48 sparse eligible IDs,
rank 364 or 46. Missing eligible IDs censor p95 rather than permitting an
observed-only percentile. Pair ratio is TS p95 / Rust p95. A 100x hit requires
ratio >=100. Each size has 12 misses, zero hits and zero excluded pairs.

Paced rate uses exactly 1,149 foreground deliveries divided by seconds from first
actual foreground send to both required final live-counter observations. Pair
rate ratio is Rust rate / TS rate. Prefill frames and time are excluded. Each
size also has 12 paced-rate misses and zero hits. Offers every 200 ms dominate
rates near 249 deliveries/s. These results do not measure saturation throughput.

## Memory and requests

Each run sent four REQs. Pre-stop process VmHWM includes startup and prefill
lifetime, before later retained-state dump. It is not store-only memory or
foreground-only allocation. Lifetime stdout includes cache/prefill/status output.
Native JSONL formats, batching and coalescing differ, so output costs are not
normalized. Full sample values retain per-pair memory and output variation.

| Retained N | View / TS verifier | VmHWM median MiB, Rust / TS |
|---:|---|---:|
| 8,192 | dense / JS | 17.375 / 190.652 |
| 8,192 | dense / full-WASM | 17.297 / 129.609 |
| 8,192 | sparse / JS | 17.266 / 187.668 |
| 8,192 | sparse / full-WASM | 17.250 / 126.734 |
| 65,536 | dense / JS | 91.195 / 272.121 |
| 65,536 | dense / full-WASM | 91.199 / 266.922 |
| 65,536 | sparse / JS | 91.109 / 242.059 |
| 65,536 | sparse / full-WASM | 91.219 / 201.707 |

MiB = bytes / 1,048,576. Per-runtime median/min/max p95, VmHWM, paced rates and
requests print from local checker. No verifier-call counts inferred from accepted
frames, duplicates or memory. Separate diagnostics remain outside this report.

## Workload and collection contract

Scale uses same pinned SDK revisions and JS/full-WASM versions as 512 report.
Rust SDK is `abca682bb9deedab0e4b907c29dbcd75ecc7df1c`. TS applesauce is
`6642bf3925e5cfdfd4e17174c094609c3f6d2517`. Rust uses release builds with 1.100.1.
TS uses nostr-tools 2.26.1 or nostr-wasm 0.1.0. Prefill-capable external SDK
adapters differ from shipped CLI. Native TS default 16 ms batching and Rust
coalescing remain. Measurements include transport, scheduling, SDK work,
serialization and stdout observation, without isolating crypto or language speed.

Final retained count N comprises 128 source-free cache notes, N-512 older B-only
prefill notes, 383 foreground notes and one A profile. Prefill has repeated
R1/R1/R2 delivery, with guarded chunks and cumulative acceptance barriers.
Foreground signed bytes stay fixed. Sparse A selection stays 64, so note density
declines as 64/(N-1), rather than remaining constant. Both local views display
newest 50. Dense selects both authors, sparse selects A. Exact retained sets do
not test overflow or eviction. No transient capacity guarantee claimed.

Both accepted-prefill barriers and EOSE precede profile activation. Foreground
origin follows R1 profile result by 50 ms. Silent R2 profile timeout overlaps
foreground. All 24 foreground bursts use fixed cutoffs, with final burst of 15
notes after 23 bursts of 16. Each live ID has R1/R1/R2 deliveries. Raw audit
checks exact signed retained rows, source sets and ordered cutoff projections.
Accepted final counters are 16,126/8,063 at 8,192 and 130,814/65,407 at 65,536.

Each size has 32 fresh serial processes, eight warmups plus 24 measured processes
forming 12 pairs. Each dense/sparse and JS/full-WASM group starts with one warmup
pair then three measured pairs. JS order is Rust/TS, TS/Rust, Rust/TS. Full-WASM
reverses that order. Every prior teardown precedes next spawn. Fixed group order,
three pairs/group and host drift limit conclusions. No resampling or sample removal.

Controller used CPU6 with unchanged inherited nice0. Clients used CPUs0/2 and
nice19. Recorded topology has three distinct physical cores. Launch sidecars bind
priority and affinity to raw process PID, without continuously monitoring priority.
Prospective absolute Node 26.15.0 binding and actual executable hashes passed
strict audit, without 512 post hoc identity correction. Runtime/bundle
hashes and source anchors appear in [provenance](scale-timeline-evidence/provenance.json).
No source or input drift accepted by raw audits. This slice checks small anchored
reports and samples without rehashing multi-gigabyte event ledgers.

No release run has omitted or late eligible IDs, cutoff misses or burst crossings.
All 32 cases per size meet unchanged 5 ms offer-slip threshold. Maximum actual
slip is 4.748259 ms at 8,192 and 2.995078 ms at 65,536. Those values do not justify
retrospective exclusion. First-visibility deadline is 200 ms. Reported `prefillMs`
is startup-through-schedule readiness, not isolated prefill duration. Across all
32 cases it spans 2.983..31.779 s and 25.023..215.921 s, respectively.

## Host drift and separate correctness trials

Same Intel Core i7-1355U Linux host used powersave governor and performance energy
preference. Endpoint frequencies do not establish frequency throughout campaign.
At 8,192, host logs leave pressure blocks unlabeled. Third block has some avg10
89.97% before and 88.83% after, without evidence for resource attribution.
At 65,536, logs explicitly label CPU, memory and IO pressure. IO some avg10 is
94.96% before and 81.40% after. IO full avg10 is 90.43%/77.89%.

| Retained N | Core throttle deltas CPU0 / CPU2 / CPU6 | Package counter deltas CPU0 / CPU2 / CPU6 |
|---:|---:|---:|
| 8,192 | 3,229 / 6,273 / 0 | 9,495 / 9,506 / 9,490 |
| 65,536 | 49,954 / 40,282 / 3 | 90,298 / 90,254 / 90,085 |

Package counters observe same package and must not be summed. Before/after
snapshots establish counter changes, without attributing measured latency to
throttling, priority or another process. Host was not established quiet. No claim
that controller priority change caused improvement. Provenance retains raw counter
endpoints and pressure samples beside source hashes. Only 8,192 samples remain
unlabeled. At 65,536, provenance preserves explicit resource labels from logs.

Separate six-run correctness trials per size passed raw integrity. At 8,192,
four of six trials were timing-ineligible with 12 total missed cutoffs. At 65,536,
all six were timing-eligible. These trials provide no paired ratios and are not
pooled with either release. Provenance retains each trial's exclusions and missed
cutoffs. Correctness does not close 100x target, and these releases do not close
Phase E or establish backpressure, mobile, eviction or saturation behavior.

## Local arithmetic and figure reproduction

Run from repository root with Python standard library. Neither command starts
clients or requires original private evidence directories.

```sh
python3 -B docs/scale-timeline-evidence/figures.py
python3 -B docs/scale-timeline-evidence/test_figures.py
python3 -B -O docs/scale-timeline-evidence/test_figures.py
```

Explicit checks require both ordered sizes, exact 32-run plans, warmup placement,
both runtimes, chronological spans, eligible denominators and finite nonnegative
latencies. They reject missing, repeated, misordered or wrong-size records and
recompute p95, rates, paired spreads and hit/miss counts. Tests include valid
samples and those failure modes under normal and optimized Python.

To regenerate adjacent PNGs with existing matplotlib, without new project dependencies:

```sh
MPLCONFIGDIR="$HOME/.cache/tmp/applecider-evidence-mpl" \
  python3 -B docs/scale-timeline-evidence/figures.py --render
```

Committed extracts support arithmetic reproduction, not full campaign replication.
Source anchors pin original audited rows, summaries, policy and host logs. Full
signed fixtures, executables and raw ledgers remain outside this extract.

[Output-pause recovery, observed verifier work and historical first cached page](timeline-recovery.md)
use separate untimed and historical evidence, without changing these paired release results.

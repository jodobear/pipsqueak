# Output recovery, verifier work and first cached page

One-second stdout pause delayed snapshots in all 12 scale adapter cases. Dense
Rust also never displayed 17 eligible foreground IDs at 8,192 retained events and
15 at 65,536. All signed events remained retained with exact source maps. A stable
final page therefore does not prove every eligible ID appeared during recovery.

Separate instrumented runs observed actual hash/Schnorr paths, without measuring
release speed. Six early E1 Rust client samples supply narrow first cached-page
evidence. These three experiments address private issue #1 with different callers
and endpoints. They are separate from [paired release measurements](scale-timeline-evidence.md),
[conditional 512 retained-event adapters and Rust-only reads](live-timeline-evidence.md).

## What callers saw after output resumed

Each untimed scale matrix has exactly six dense/sparse Rust, TS JS and TS full-WASM
cases. Cache 128 and older B-only prefill precede foreground. A reader paused actual
stdout transport for 1,000 ms at burst 9, while 24 foreground offers remained
200 ms apart. Dense denominator is 383 eligible IDs, sparse 48. Source frames are
R1/R1/R2 duplicates. Final retained N includes profile, with newest 50 displayed.

![Late and never-visible foreground IDs after one-second output pause. Dense Rust has 56 late and 17 never-visible at 8,192, then 64 and 15 at 65,536. Other dense adapters have 80 late, sparse adapters 10 late. Complete retained totals shown separately.](timeline-recovery/output-pause.png)

Figure 1. Orange counts eligible IDs first seen more than 200 ms after first send.
Purple counts eligible IDs never seen in any captured snapshot. Categories are
disjoint according to raw-ID audits, with no invented latency for omissions.
Stored totals include all N signed events, not just selected or visible IDs. Counts are single cases, without
confidence intervals or relative-speed claims.

| Retained N | Case | Late, then visible | Never visible | Sampled pipe_write | Max offer slip ms |
|---:|---|---:|---:|---:|---:|
| 8,192 | dense-rust-native | 56 | 17 | 33 | 2.168 |
| 8,192 | dense-ts-js | 80 | 0 | 0 | 2.633 |
| 8,192 | dense-ts-wasm | 80 | 0 | 0 | 3.630 |
| 8,192 | sparse-rust-native | 10 | 0 | 0 | 12.021 |
| 8,192 | sparse-ts-js | 10 | 0 | 0 | 2.935 |
| 8,192 | sparse-ts-wasm | 10 | 0 | 0 | 4.578 |
| 65,536 | dense-rust-native | 64 | 15 | 33 | 2.378 |
| 65,536 | dense-ts-js | 80 | 0 | 0 | 1.758 |
| 65,536 | dense-ts-wasm | 80 | 0 | 0 | 2.327 |
| 65,536 | sparse-rust-native | 10 | 0 | 7 | 2.340 |
| 65,536 | sparse-ts-js | 10 | 0 | 0 | 2.048 |
| 65,536 | sparse-ts-wasm | 10 | 0 | 0 | 2.210 |

All 12 cases missed scheduled cutoff projections burst-09..13. All remain
ineligible for timing comparisons. Sparse Rust at 8,192 also exceeded unchanged
5 ms offer-slip threshold, at 12.021379 ms. Late and omitted IDs preserve separate
failures even after convergence. Dense Rust snapshot gaps remain missing from
observation, rather than missing from store.

Both collector and independent raw auditor exited 0 per size, including their time
logs. All six cases per size passed exact retained signed rows, current profile,
both public source maps and expected newest 50 checks. Omitted dense Rust IDs
remain retained, with live sources R1/R2. Live accepted counters reach
16,126/8,063 at 8,192 and 130,814/65,407 at 65,536. Each case sends four REQs.
Stable final page recovery completes within fixed post-foreground bound 8 s.
Stop produces stopped last, exit 0 within 3 s, both socket disconnects, closed
listeners and finished peer tasks. These observations support tested whole-client
cleanup, without proving arbitrary cancellation with surviving sibling sockets.

Every pause has unread pipe bytes and unchanged reader byte counter. Kernel
`pipe_write` samples occur only in cases shown above. Wait channel does not
identify blocked FD, so these samples cannot prove stdout was blocked. No TS
blocking proof exists. Transport-pause proof and sampled thread blocking remain
separate predicates. Sparse Rust at 65,536 also has seven such samples, despite
no snapshot omissions.

Earlier N520 smoke remains separate. Its six re-audits match saved evidence.
Dense Rust has 59 late and 13 never-visible IDs, all retained in exact 520-event
state. Other dense cases have 80 late, sparse cases 10, with no other omissions.
Do not pool this smoke, earlier 512 pressure tests, scale pauses or paired release.
No data here establishes bounded queues under arbitrary slow readers or throughput.

## Actual verifier work and scoped queues

Separate six-case instrumented matrices per size passed independent raw audits.
Scale cases use external shared-store SDK adapters, with pins in paired release
report. Diagnostic binaries/bundles add synchronous hooks around existing library
paths and remain separate from release and output-pause artifacts. Counts do not
establish work performed by ordinary CLI or uninstrumented release processes.
Each of six 8,192 cases observed 24,318 verification paths. Each of six 65,536 cases
observed 196,350. Every expected entry, ID-hash attempt/success and Schnorr
attempt/success occurred. Total = 128 cache + 3*(N-512) prefill + 1,149 foreground
frames + 1 profile. Duplicate deliveries count as work, not unique events. Unique
retained identities are N. These are observed diagnostic paths, not counts inferred
from accepted frames or transferred into uninstrumented pause/release runs.

Rust foreground statistics below concern actor command admission, queue-wait
bounds and service. Phase starts at first live kind 1 ingest and ends at last
observe service end. Candidate commands classify by service begin, not event ID.
All four actual Rust traces have post-final-admission scope available. Last
observe service begins after final live admission. This does not map commands
to returned snapshots, delivery of any ID, or a particular revision.

| N / Rust view | Foreground command samples | Admission p95 µs | Queue lower / upper p95 µs | Service p95 µs |
|---|---:|---:|---:|---:|
| 8,192 / dense | 737 | 0.633 | 30.412 / 30.659 | 20.447 |
| 8,192 / sparse | 732 | 0.617 | 48.535 / 49.486 | 10.629 |
| 65,536 / dense | 747 | 0.608 | 19.706 / 27.285 | 18.850 |
| 65,536 / sparse | 727 | 0.611 | 21.824 / 23.519 | 10.246 |

Queue lower/upper columns summarize bounds, not exact queue delays. Samples count
observed candidate services, not complete delivery coverage. Separate cache/prefill
phase counts remain in extracts. No returned revision or ID mapping exists in
hooks. Synchronous diagnostic I/O can alter scheduling. Neither these timings nor
cross-client queue comparisons estimate release performance or upstream queues.

TS measures scheduling-to-firing of a single outstanding batch timer, not Rust
actor queue wait. Each foreground interval has 24 paired firings. Foreground p95
values below include timer delay and scheduling, with no per-ID latency mapping.

| N / TS view | JS timer p95 ms | Full-WASM timer p95 ms |
|---|---:|---:|
| 8,192 / dense | 32.358 | 16.740 |
| 8,192 / sparse | 28.260 | 16.858 |
| 65,536 / dense | 27.918 | 16.671 |
| 65,536 / sparse | 27.140 | 16.751 |

Checker correction accepts a valid trailing no-op duplicate without demanding
another observe solely for unchanged revision. Such coalescing can make
post-final-admission scope unavailable, in which case foreground statistics must
be suppressed. Missing observe after changed revision rejects required measurement
evidence, without proving SDK failure. Actual four Rust traces above have available
scope. Complete crypto/admission checks remain mandatory in either case. No queue
or service sample here proves a particular event reached caller.

## First cached page in historical E1 client

This endpoint belongs to actual early headless Rust client, frozen E1 revision
`6df27be01b8b2968852c34362f163ca7fb9b6fae`, binary SHA256
`fc85953dedbda3b0edccbb11a4f90ad9ba339f13969075c635aefcd7703a05d3`.
SDK pin is `abca682bb9deedab0e4b907c29dbcd75ecc7df1c`. Six measured Rust
processes only are included, three from each collection block. Rust executable
is identical across blocks. Block labels do not select a different Rust verifier.
Warmups, TS processes and bad-cache controls are excluded.

| Collection block | Sample 1 ms | Sample 2 ms | Sample 3 ms |
|---|---:|---:|---:|
| js | 16.172620 | 15.640992 | 16.663873 |
| wasm | 16.004630 | 15.568643 | 15.677817 |

Cache has 128 signed notes. First snapshot displays newest 50. Dataset contains 512
kind 1 notes plus profile, distinct from later 512 total-retained adapter corpus.
Cache endpoint spans pre-spawn to controller-drained cache record, including time/
taskset wrappers, runtime startup, file read, parsing, verification, setup,
serialization, flushing and drain scheduling. It is neither SDK read time nor
isolated cache verification. Snapshot precedes observed wire REQs in all six
samples. Cross-reader observation order alone does not prove syscall ordering.
Controller uses CPU9, client allowance CPUs10/11 on shared host. No comparative
startup, single-core, cold-cache guarantee or broad startup-tail claim follows.

## Evidence and offline checks

[Samples](timeline-recovery/samples.json) retain ID-free count extracts, observed
verification counts, scoped foreground summaries, six cache samples and original
exclusions. [Provenance](timeline-recovery/provenance.json) pins four independent
audits, exit evidence, source reports and historical client review. Inputs remain
unchanged. This extract checks arithmetic and scope, without repeating raw audits
or approving broader input parity. Historical pilot review found broader parity
failures and weaker reusable gating, so cached-page evidence remains narrow.

Offline checker requires exact cases/sizes, integrity/pause evidence, exit 0,
retained totals, original schedule exclusions, actual crypto counts and queue-scope
availability. Count-only checks require combined late+omitted <= eligible. They
cannot establish disjointness, which raw-ID audits verified separately. Queue
summaries require lower <= upper for minima, p95 and maxima. Checker computes
cache summary and renders figure from same data. Deterministic tests preserve
positives and reject missing/repeated/wrong-size cases, nonzero exit, lost pause/exclusion, count overflow,
missing hash path, unavailable queue scope, inverted queue bounds and invalid
cache sample. Equal queue bounds remain valid controls. Run from repo:

```sh
export TMPDIR="$HOME/.cache/tmp" TMP="$HOME/.cache/tmp" TEMP="$HOME/.cache/tmp"
export PYTHONDONTWRITEBYTECODE=1
python3 -B docs/timeline-recovery/test_figures.py
python3 -B -O docs/timeline-recovery/test_figures.py
python3 -B docs/timeline-recovery/figures.py
MPLCONFIGDIR="$HOME/.cache/tmp/applecider-evidence-mpl" \
  python3 -B docs/timeline-recovery/figures.py --render
```

Checks use standard library. Rendering uses existing matplotlib, without project
dependency changes or client execution. Figure reports one run/case, not a measured
speedup, saturation, formal-verification result or universal lossless observation.

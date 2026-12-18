# Live timeline evidence

Conditional post hoc SDK comparison at 512 retained events: Rust external p95
lower than both TS adapters in all 12 pairs. All 12 miss 100x for p95 and paced
rate. Separate Rust-only warm-read pilot shows partial-page and full-page queries
behave differently. One pressured host; no language-speed or saturation claim.

## Provenance and original rejection

Original campaign failed frozen executable-identity policy. All 28 TS process
analyses retain `ValueError('actual executable identity')`. Collector launched
bare `node`; release binding named `/usr/bin/node`. Inherited PATH selected
preexisting nvm Node 26.15.0, relative installation path
`versions/node/v26.15.0/bin/node`. All 28 raw `/proc/<pid>/exe` records name that
same exact absolute installation path; current bytes match preexisting SHA256
`8d6c23efd53826dd23137d83c44b504c0909357067947bfc3245513ad42027c6`.
Legacy `/usr/bin/node` hash differs,
`ca0728526aa1cc4e3056decec848ecc6d2c5391cecdd4e21a0ebd221d665c84e`.
Private installation prefix omitted from this public extract.

Reviewed correction replaces only identity guard, accepts exact preexisting
nvm path/hash and campaign binding. Other guards, observations, thresholds,
samples and exclusions unchanged. All 22 Rust dictionaries match originals.
Original rejection remains; corrected result conditional on executable stability.
Historical per-process executable-byte hashes were unmeasured. Current matching
bytes plus `/proc` paths cannot exclude replacement/reversion or prove historical
loaded-library bytes. No resampling. No claim of original-policy success.

Independent offline review checked all 50 process cases, global serial chronology,
actual warmup-before-pair order, all indexed hashes and 10,211 pins. Review accepted
conditional correction. Collector/checker reuse remains unapproved: supplied
aggregation misses actual warmup chronology checks. Independent review verified
frozen chronology separately and demonstrated reuse gap with shifted warmups.
Future collection needs absolute runtime binding, launch-time byte hashes and
chronology checks before fresh measurements.

[Provenance data](live-timeline-evidence/provenance.json) records source digests,
policy and fixture pins. Reanalysis manifest SHA256
`253a3f5714c9c5f3d5b37ed9fbd64c8da0fec8baf4772028137fe8aadd7da303`.
Source names identify original frozen evidence, not downloadable links. Committed
extract supports arithmetic verification, not full independent run replication.
Original full ledgers, binaries, adapters and fixtures are outside this extract.

## SDK workload and measurement

Rust SDK `abca682bb9deedab0e4b907c29dbcd75ecc7df1c`; TS applesauce
`6642bf3925e5cfdfd4e17174c094609c3f6d2517`; nostr-tools 2.26.1 JS;
nostr-wasm 0.1.0 full-WASM. Rust 1.100.1, release, locked/offline builds,
empty rustflags. External SDK adapters use shared stores and two-author wire
scope. Shipped CLI single-author behavior cannot represent this workload.

Frozen signed corpus: 511 kind-1 notes plus A profile, two synthetic authors.
Cache 128 notes, A 16/B 112, source-free. Live 383 notes, A 48/B 335, in 24 bursts,
23 of 16 then 15, every 200 ms. Each live ID delivered R1/R1/R2; 1,149 live
EVENT frames. Profile R1 only, one additional frame. Wire selects both authors,
kind 1, no limit. Dense view selects both authors; sparse selects A. Local newest 50;
capacity 512 including profile, no eviction. Unique timestamps in comparison.
Same-second tie controls separate. Final sparse selected 64, displayed 50,
including 48 live A notes plus two cache notes.

Both live EOSE statuses and all three EOSE sends precede foreground; live
subscriptions remain active. R1 profile barrier precedes foreground; silent R2
profile timeout overlaps it. Exact retained signed content, source-free cache,
live sources R1/R2, profile R1, both public source APIs, intermediate counters,
fixed-cutoff ordered IDs, final convergence and terminal cleanup checked.
Later convergence never moves cutoff.

All 50 processes serial: 24 measured, eight warmups, 12 overhead controls,
six pressure cases. Three pairs per dense/sparse and JS/full-WASM group.
JS order Rust/TS, TS/Rust, Rust/TS; WASM reverses it. One warmup pair/group,
same starting order. Controller CPU6; clients CPUs0/2; three distinct physical
cores. No measured omission, late eligible ID or cutoff miss. Max offer slip
3.838691 ms measured; 4.490200 ms including warmups; threshold 5 ms.

External latency = first parent stdout observation minus first controller send.
Nearest-rank p95 includes all eligible IDs: dense 383, sparse 48. Rank 364/46,
respectively. Any omitted eligible ID makes p95 censored/unavailable, never
observed-only. First visibility deadline 200 ms. Post-foreground convergence
bound 8 s. Timer includes SDK work, transport, serialization, output and batching.
TS default 16 ms batching retained; Rust native coalescing retained; unchanged
JSONL promptly drained. Native output costs differ.

![SDK adapter p95 in milliseconds: Rust near 2 ms, TS JS near 42 ms, full-WASM near 18 ms; median and observed three-run range, conditional post hoc correction.](live-timeline-evidence/sdk-p95.png)

Figure 1. Absolute per-run p95 median and min/max, three pairs/group. Right labels
show median paired TS/Rust p95 ratios; ratio of medians can differ. No confidence
intervals. Conditional identity correction and native output/batching apply.

| View / TS verifier | p95 TS/Rust median [min, max] | Paced rate Rust/TS median [min, max] |
|---|---:|---:|
| Dense / JS | 21.8169 [19.0164, 22.0739] | 1.008415 [1.007951, 1.008846] |
| Dense / full-WASM | 8.8997 [8.7342, 9.0990] | 1.001763 [1.001608, 1.001884] |
| Sparse / JS | 20.0870 [17.9636, 20.6066] | 1.007936 [1.007816, 1.007974] |
| Sparse / full-WASM | 8.6082 [8.5429, 8.7977] | 1.001806 [1.001531, 1.002316] |

Paced rate = 1,149 live deliveries / seconds from first send to final required
live accepted-counter observation. Roughly 249.6 deliveries/s Rust, 247.5 JS,
249.2 full-WASM. Fixed offer pacing dominates; no saturation throughput measured.
For every pair, p95 ratio = TS p95 / Rust p95; rate ratio = Rust rate / TS rate.
100x hit requires ratio >=100. Zero of 12 hit each target; all misses retained.

[24 measured samples](live-timeline-evidence/sdk-pairs.json) retain exact per-pair
p95, window, rate, offer slips, requests, pre-stop VmHWM, output bytes/records.
[5,172 timestamp pairs](live-timeline-evidence/sdk-observations.json) allow p95
recalculation. Arrays preserve original eligible-ID order but omit identities;
each entry `[firstSendMs, firstObservedMs]`, monotonic parent clock.

Each measured run sends four REQs. Pre-stop VmHWM range 7,569,408..7,860,224 bytes
Rust; 105,951,232..118,190,080 bytes TS. Process high-water memory includes runtime;
not retained-store size or paired memory-speed claim. Measured Rust output
170,898..548,448 bytes, 350..698 records; TS dense 283,380 bytes, sparse 260,600,
each 1,183 records. Output formats and coalescing differ; no normalized-output claim.

## Diagnostics and pressure exclusions

[Controls data](live-timeline-evidence/sdk-controls.json) keeps all six separate
diagnostic counts, 12 matched control processes and six pressure results.
Each diagnostic records 1,278 successful hash/Schnorr verification paths:
128 standalone cache plus 1,150 network ingests, including duplicates/profile.
TS retains 512 new plus 766 duplicate admissions. Counts establish actual hooked
paths, not isolated crypto cost. Cache path and ingest phase order checked
separately. Rust child verification completes between parent ingest/admission.

Rust diagnostic actor commands 177 dense, 196 sparse; start commands four each,
remaining observe commands 173/192. Data retains every command's admission,
prepublication-to-service, queue-wait lower/upper bound and service nanoseconds.
Queue wait is bounded, not exact; prepublication includes publish scheduling.
TS records routing, batch schedule/timer and callback boundaries; no TS queue
measurement. Six sequential uninstrumented/diagnostic control pairs cannot
quantify instrumentation overhead. No correction applied; no diagnostic counts
or queue bounds transferred to uninstrumented results. Upstream queues unmeasured.

All six pressure tests pause stdout reader 1,000 ms at burst 9. Each misses scheduled
cutoffs burst-09..13, late eligible IDs 80 dense/10 sparse, omissions 0; eventual
exact convergence and clean shutdown. Only dense Rust has occupied pipe plus
`pipe_write` proof during pause. Other five unproved, including sparse Rust.
Dense Rust also exceeds offer-slip threshold, 5.173646 ms. All six excluded from
ratios; reader pause alone proves no backpressure parity or general queue bound.
Each case's proof flag and exclusions retained beside measurements.

Separate controls preserve counterexamples. Same-second two-note permutations:
Rust limit 1 chooses lower ID; pinned TS live chooses last distinct arrival,
while warm query chooses lower ID. Main corpus excludes ties; no output rewrite.
Four signed-field corruptions rejected by both JS/full-WASM; nine corpus oracle
mutations rejected. Correction checks denied 33 focused mutations, 16 retained raw
mutations and two full-aggregation pair removals/repetitions. Diagnostic mutations
reject phase reorder and missing verification/cache paths. These checks support
specified predicates, not arbitrary hostile-input equivalence or collector reuse.

## Rust-only sparse warm reads

Separate archived Rust SDK comparison, same pin; no TS measurement. Native author
path versus diagnostic global-time-index comparator, same store/filter/capacity 50
and materialized Timeline. Global comparator applies full filter before limit;
author range supplies membership. Both indexes maintained. No index-build,
import, memory, cold-read, verifier, relay, live-update or tail-latency claim.

N 512/8,192/65,536 includes profile. Added N-512 rows are older B-only prefill.
Fixed selected A count 64; declining density 64/(N-1), not constant density.
Prefill retains N-384, selected 16, displays partial page 16; global range exhausted.
Final retains N, selected 64, displays full page 50; global stops after 399 visits,
never reaches added older B. Author visits 16 prefill/50 final; global prefill
visits 128/7,808/65,152. Visit counter untimed; not CPU instruction counts.

One process/size, CPU5, nice19, Rust 1.100.1 release. 100 untimed alternating warmup
reads, 50/path; seven paired batches of 300 reads/path, alternating author/global
then global/author. Author-first four times, global-first three. Each timed read
materializes/drops Timeline through black_box. No signature checks, assertions,
visit counter, serialization or output inside timer. Batches within one process
are not seven independent host runs.

![Rust-only global divided by author warm-read time: partial-page median ratios 3.09x, 308.76x and 8764.09x on log axis; full-page ratios 4.10x, 4.03x and 3.77x on linear axis.](live-timeline-evidence/rust-warm-reads.png)

Figure 2. Rust-only paired read-time ratios with seven-batch min/max. Prefill uses
log scale; final uses zero-based linear scale. Categories are measured sizes,
no interpolation. Large partial-page ratio describes exhausted unmatched scan,
not SDK end-to-end delivery or TS performance.

| Final N | Prefill author/global median ns/read | Prefill global/author median | Final author/global median ns/read | Final global/author median |
|---:|---:|---:|---:|---:|
| 512 | 416.13 / 1,284.00 | 3.0880x | 1,144.35 / 4,710.27 | 4.1046x |
| 8,192 | 467.61 / 144,106.77 | 308.7570x | 1,199.83 / 4,831.15 | 4.0265x |
| 65,536 | 475.41 / 4,166,566.27 | 8,764.0922x | 1,263.21 / 4,750.93 | 3.7691x |

[42 raw paired batches](live-timeline-evidence/rust-read-batches.json) retain total
nanoseconds, rounds, order and checkpoint visit counts. ns/read = batch ns / 300;
paired ratio = global_ns / author_ns; median across seven ratios. Median of
ratios differs from ratio of medians. Source measure SHA256
`13a2412590bdec5e4457c307c25145d87dbfe5c1e78e679377df693d1af29acf`.
Production verifier checked 221,946 main deliveries over three sizes, 78 checkpoints.
Exact IDs/provenance/revision, both tie permutations and four corruptions/size
checked separately. Incorrect global-newest 50-then-filter returns 6 versus expected
16/50. Native author code unchanged; diagnostic comparator has no formal proof claim.

## Host limits and local arithmetic check

One Intel Core i7-1355U, Linux 6.12.107+deb13-amd64, x86_64, glibc 2.41. Powersave
governor, performance energy preference. Host never established quiet. SDK IO
pressure some avg10 94.67% before, 91.00% after; full 91.43%/88.00%. CPU0/2 core
throttle counters rose 131/733; package counters rose 864/864, CPU6 package 862.
Rust pilot CPU5 package throttle counter rose 68, core unchanged; preflight sample
averaged 43.88% iowait. [Host samples](live-timeline-evidence/host-samples.json) retain these counters.
Host observations limit repeatability and inference;
not corrections to samples. No larger-N SDK claim, mobile claim, transient-cap or
eviction guarantee, language-speed result, crypto-only result or Phase E closure.

From repo root, standard-library arithmetic verification requires no build,
network, fixture generation or client execution:

```sh
python3 -B docs/live-timeline-evidence/figures.py
```

Script recomputes p95 from timestamps, rates/windows, all 12 paired ratios and
100x misses, group medians/min/max, 42 read batches. Data intentionally contains
small extracts rather than complete raw execution ledgers. Checks verify sample
arithmetic; they cannot rerun historical provenance or whole campaign correctness.

Tracked opaque PNGs 1800x1160, blue/orange, relative paths ready for PR captions
above. To regenerate from adjacent committed JSON with existing matplotlib:

```sh
MPLCONFIGDIR="${TMPDIR:-/tmp}/applecider-evidence-mpl" \
  python3 -B docs/live-timeline-evidence/figures.py --render
```

No new project dependency. PNG rendering separate from standard-library check.

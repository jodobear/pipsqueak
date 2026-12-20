# Private adapter slow-reader replay

The historical external SDK adapter blocked in `pipe_write` inside its
`client.observe()` loop while relay and store owners kept committing. A dense
512-row replay moved from revision 416, foreground ordinal 144, to revision 546,
ordinals 160–209. The skipped 15 signed rows remained stored with both sources.
The SDK permits revision skips and returns bounded newest-50 snapshots.

This experiment changes that private adapter. Timeline's product CLI retains its
[latest-per-view coalescing policy](../../resilience.md); it does not adopt this FIFO.

## Method and bounds

The revised adapter reopens Linux stdout nonblocking. A separate future drains
complete JSONL records from a FIFO capped at 1,048,576 serialized bytes and 1,024
records, plus one construction record. Writes fit the 4,096-byte atomic limit.
First write or queue failure poisons output. During shutdown, each continuous
backlog has a 100 ms drain deadline. Stop cancels relay demand and joins SDK/pool while output
drains. The frozen three-second stop check includes teardown and retention export.
Export waits for pending output, then releases owned store and temporary JSON
before enqueueing the terminal record.

Both variants use frozen signed inputs, absolute burst schedule, one-second
reader pause at burst 9, projected IDs, requests and final-store oracle. Dense
acceptance places EAGAIN and multiple queued records inside that pause. The
adapter preserves its longest completed qualifying stall separately from the
global FIFO peak, which can occur after resume. Sparse acceptance checks actual
pause and final visibility. Every burst retains its original cutoff and late-ID
checks. These results establish fixture visibility, not general every-event
observation or release latency.

SDK pin `ebe2537611fb8b756941edcdc61f6e154f3cc821`.
[Samples](pressure-samples.json) and [evidence digests](pressure-evidence-digests.json)
record both binary identities, inputs, policy, adapter patch and raw receipts.

## Paired results

Each dense run has 383 eligible IDs; each sparse run has 48. All 18 final
processes passed raw audits, retained exact signed rows, source sets, current
profile and newest 50, made four requests, and disconnected both peers. FIFO exposed every eligible ID. Five dense baselines omitted 73 total.
Dense FIFO delivered 68–80 IDs after 200 ms. Every result missed cutoffs 9–13,
so all remain excluded from release timing/rate comparisons. No speed claim.

Observed FIFO peaks reached 250,706 bytes and 257 records. Pre-stop Linux VmHWM
measures whole-process high-water memory before final retention export; it does
not measure queue occupancy. Successful stop-to-observed-exit ranges were
4.34–519.68 ms baseline and 4.18–404.33 ms FIFO. Explicit live CLOSE counts varied
1–2 baseline and 0–2 FIFO. Both-peer disconnection does not imply two observed
CLOSE frames.

| Retained | View | Round | Baseline late / omitted | FIFO late / omitted | FIFO peak bytes / records | Live CLOSE baseline / FIFO | Pre-stop high-water MiB baseline / FIFO |
|---:|---|---:|---:|---:|---:|---:|---:|
| 512 | dense | 1 | 54 / 15 | 80 / 0 | 250,706 / 257 | 1 / 2 | 7.41 / 7.83 |
| 512 | dense | 2 | 57 / 15 | 68 / 0 | 250,030 / 253 | 2 / 1 | 7.22 / 7.92 |
| 512 | sparse | 1 | 10 / 0 | 10 / 0 | 3,577 / 16 | 2 / 0 | 7.44 / 7.48 |
| 512 | sparse | 2 | 10 / 0 | 10 / 0 | 5,812 / 18 | 1 / 2 | 7.47 / 7.34 |
| 8,192 | dense | 1 | 61 / 15 | 80 / 0 | 243,333 / 249 | 1 / 2 | 17.36 / 17.81 |
| 8,192 | dense | 2 | 58 / 13 | 80 / 0 | 242,795 / 246 | 2 / 2 | 17.29 / 17.75 |
| 8,192 | sparse | 1 | 10 / 0 | 10 / 0 | 15,790 / 45 | 2 / 1 | 17.35 / 17.83 |
| 8,192 | sparse | 2 | 10 / 0 | 10 / 0 | 13,532 / 48 | 1 / 1 | 17.24 / 17.89 |
| 65,536 | dense | 1 | 62 / 15 | 80 / 0 | 247,165 / 251 | 1 / 1 | 91.25 / 94.96 |

![Late and omitted foreground IDs across paired pressure runs](pressure-visibility.png)

## Controls and earlier failures

Prompt-reader control passed on the same FIFO binary. A no-drain stop control
left 58,176 bytes unread in a 65,536-byte pipe. Without rescue reads, exit 1
arrived after 104.46 ms with drain-timeout stderr, both peers disconnected,
two live CLOSEs, and no stopped record. Seven Rust controls cover order,
byte/record caps, oversize poisoning, broken pipe, full-pipe timeout, rejection
after deadline even when writable, and preserving a stall across a larger peak.

Rejected pilots remain excluded. Two dense 8,192 runs passed raw/visibility
checks but placed their global peak after resume. A 65,536 FIFO run failed clean
teardown when retention export overlapped pending output. Its first export-barrier
revision still retained large allocations through terminal enqueue and cleanup
on the drain task. That attempt also failed absolute-schedule reconstruction
with a 4.05 ms split-sample difference at burst 2. A sparse 8,192 attempt had a
reader-sample gap over 100 ms; the controller rejected and reaped it. A later
512 dense attempt passed raw/visibility checks but lost its EAGAIN reference
when the global peak changed. Final acceptance uses a fresh campaign, separate
stall evidence, and the in-pause backlog receipt. No raw campaign was rerun for
this documentation change.

## Post-resume visibility

A separate per-ID analysis of the same final campaign measures first eligible
ID visibility from relay offer to parsed adapter snapshot. No new campaign or
build. Across five dense FIFO trials, all 383 eligible IDs per run appeared.
The 80–81 pre-resume offers still unseen at resume completed visibility within
8.978–14.501 ms after resume. This is pending-ID recovery, not the final scheduled
foreground snapshot, which arrived 2,006.793–2,012.373 ms after resume as offers
continued.

| Dense pair | Baseline omitted | Baseline observed pending max ms | FIFO omitted | FIFO pending max ms |
|---|---:|---:|---:|---:|
| 512 / 1 | 15 | 3.164 | 0 | 12.248 |
| 512 / 2 | 15 | 2.525 | 0 | 14.501 |
| 8,192 / 1 | 15 | 4.057 | 0 | 8.989 |
| 8,192 / 2 | 13 | 2.394 | 0 | 9.012 |
| 65,536 / 1 | 15 | 2.311 | 0 | 8.978 |

Pending means offered before resume and unseen at resume. Debt is observed time
minus resume for those IDs. Baseline's shorter observed-only times exclude its
13–15 missing IDs per run and cannot establish complete recovery. All 73 omitted
IDs were offered during blackout. No snapshots were read during measured
1,000.135–1,000.857 ms blackouts. Dense FIFO still had 68–80 IDs later than 200 ms;
all original cutoff and timing exclusions remain. Earlier rejected pilots above
remain rejected. No release ratios or product CLI/physical-display claims.

Sparse trials had 48 eligible IDs, zero omissions and ten late IDs per run;
pending-ID maxima were 4.774–12.995 ms. One prompt-reader FIFO control exposed
all 383 IDs with zero late/omitted, p95 0.611 ms; one control cannot establish a
comparative latency promise. These clocks do not separate transport, verification,
store commit, SDK observation, enqueue, pipe write or parsing costs.

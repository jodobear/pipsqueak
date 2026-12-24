# Historical CLI output observations

These reports retain their original revisions, samples, exclusions and limits.
The current [output contract](resilience.md#bounded-pipe-output) owns queue,
record and shutdown bounds.

## Observed CLI reader pauses

Actual CLI baseline `d2b0b0eadd32123d35ede3ba7121b8c6f68c2209`, SDK
`ebe2537611fb8b756941edcdc61f6e154f3cc821`. This is the shipped pipe-output
path, separate from the external SDK adapter [cost report](live-cost-replay.md).
The native dev build used opt-level 0, debug 0, locked/offline Cargo and two
build jobs. No app change preceded collection. Three trials per condition used the same
600 signed, unique-timestamp kind-1 notes and author, offered at a nominal
3 ms interval. The 750 ms trials were collected later on the same shared host.
The reader paused actual pipe reads after cache output and both REQs; no
background StreamReader drained stdout. Unread bytes and unchanged reader byte
counts witnessed each pause. The pipe capacity was 65,536 bytes.

Ranges below are observed minima and maxima, not test expectations. EOSE/stopped
lists profile EOSE, live EOSE and final `stopped` record counts per trial.

| Reader | IDs ever visible | Final newest 50 | EOSE/stopped | Exit | Process VmHWM MiB | Stop to exit ms |
|---|---:|---|---|---:|---:|---:|
| Draining | 600/600 | exact | 1/1/1 | 0 | 12.64-12.74 | 2.07-2.38 |
| 250 ms pause | 600/600 | exact | 1/1/1 | 0 | 12.58-12.68 | 1.84-2.36 |
| 750 ms pause | 433-434/600 | exact | 1/1/1 | 0 | 12.54-12.77 | 2.22-2.92 |
| Stall through stop | 34/600 | unavailable | 1/0/0 | 1 | 12.69-12.92 | 102.78-102.98 |

![Actual CLI visibility, observed process memory and stop outcomes](cli-reader-pause.png)

[Per-trial samples and stdout digests](cli-reader-pause.csv). The figure shows
medians and observed min/max. Stop spans sending `stop` through observed child
exit. VmHWM includes runtime and retained SDK data; it does not measure queue
occupancy or establish a process-memory ceiling. The 1 MiB serialized queue,
one bounded record under construction, 4096-byte atomic rows and 100 ms drain
budget in the [output contract](resilience.md#bounded-pipe-output) remain the product bounds. No saturation-throughput or speed
comparison follows from these paced, shared-host trials.

At 250 ms, fewer snapshot records reached stdout while their ID union still
covered every offered note. At 750 ms, deliberate latest-state coalescing left
166-167 offered IDs absent from all snapshots, yet all 600 accepted events were
reported and the exact final newest 50 returned. Both EOSE markers and final
`stopped` survived each recovery. Snapshot output is not an event audit log.

A sustained pause through the offers and stop exposed only a valid prefix.
Its visible accepted counter reached 35; that does not establish how many events
were retained internally. The pipe stayed unread until after child exit and
socket retirement. Each trial reported the specific 100 ms shutdown-drain
error, exited 1 and emitted no `stopped`. All emitted records were complete,
ordered JSONL; the missing final page and terminal markers remain incomplete
output, not successful recovery.

Existing regression entrypoints cover the same contracts without asserting a
volatile visible-ID count:

```sh
cargo test --locked --lib output::tests::temporary_pressure_resumes_whole_records_with_exact_latest_ids -- --exact
cargo test --locked --lib output::tests::exact_pipe_limit_accepts_whole_record_and_queue_overload_fails_visibly -- --exact
cargo test --locked --test headless pipe_pressure_recovers_exact_latest_fifty_for_both_views -- --exact
cargo test --locked --test headless blocked_stdout_stop_and_eof_retire_active_socket_before_drain -- --exact
```

## Snapshot replacement lookup cost

The output owner previously located the same pending snapshot twice from the
front. Replacement moves to the queue tail, so one reverse lookup can supply
both its reclaimable byte count and its removal index. Bounded serialization
has no queue callback or await between those uses. FIFO status order, independent
view keys, atomic-record size, 1 MiB accounting and stop behavior stay unchanged.

A private release probe called the actual `Queued::emit`, including bounded
encoding and queue updates. It excluded input `Value` construction and harness
reset. Each snapshot contained 50 64-character IDs. Small synthetic status rows
created backlogs of 0, 64 and 1024. Missing-key and required-status cases removed
the newly appended row outside timing to hold the backlog constant. These are
caller probes, not full CLI throughput or a new public benchmark tool.

Rust 1.100.1, release opt3/debug0, locked/offline, two build jobs. Baseline output
source came from `d2b0b0eadd32123d35ede3ba7121b8c6f68c2209`. Candidate module blob
`1be3f1044fdf9088f826b8b487c7bb947b6ba486` is byte-identical to the integrated code at
`e624869d81a1b6b83da93abf0aff0436e516e156`; the measurement archive predates the
separate redirect-fixture prerequisite. Both executables and the common private
probe were hash-bound. Six adjacent pairs alternated execution order on CPU8 at
nice19, with 20,000 emits per condition per executable. Retained row order and
byte accounting matched in every run.

| Status rows | Caller | Baseline median us | Candidate median us | Paired candidate/baseline median, min-max |
|---:|---|---:|---:|---:|
| 0 | Alternating two views | 6.007 | 5.077 | 1.032 (0.665-1.388) |
| 0 | Missing snapshot key | 5.649 | 5.214 | 1.096 (0.714-1.360) |
| 0 | Primary snapshot | 6.038 | 5.845 | 1.002 (0.814-1.105) |
| 0 | Required-status control | 0.477 | 0.436 | 1.051 (0.817-1.216) |
| 64 | Alternating two views | 5.861 | 5.214 | 1.059 (0.770-1.245) |
| 64 | Missing snapshot key | 6.086 | 5.224 | 1.032 (0.763-1.118) |
| 64 | Primary snapshot | 5.692 | 5.169 | 1.068 (0.771-1.226) |
| 64 | Required-status control | 0.484 | 0.406 | 1.004 (0.679-1.060) |
| 1024 | Alternating two views | 8.229 | 5.362 | 0.741 (0.585-0.921) |
| 1024 | Missing snapshot key | 8.193 | 6.255 | 0.900 (0.646-1.190) |
| 1024 | Primary snapshot | 8.152 | 5.146 | 0.770 (0.535-0.911) |
| 1024 | Required-status control | 0.518 | 0.392 | 0.959 (0.669-1.109) |

![Release output caller cost by backlog and control](cli-queue-cost.png)

[Per-pair caller samples](cli-queue-cost.csv). Ratios are formed within each pair
before aggregation; they are not the quotient of the two median columns.
At 1024 statuses, primary and alternating-view replacement cost less in all six
pairs, with median relative costs 0.770 and 0.741. Small backlogs, missing-key
and required-status controls have mixed directions and wide ranges. No benefit
is claimed for those controls, and this does not establish whole-app latency,
throughput, allocation or process-memory improvement. The application pause
observations above describe the unchanged output contract, not an end-to-end
before/after performance comparison.

The focused `view_replacement_preserves_status_order_and_full_queue_budget`
unit regression checks two-view FIFO retention, exact full-budget replacement
and rejection of an absent view without reclaiming another view's bytes. It
complements the existing actual-process recovery and blocked-stop tests above.

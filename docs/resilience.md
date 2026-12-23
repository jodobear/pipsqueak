# Secondary view and live reconnect

E2c extends E1/E2a/E2b. Same cache-first output, one verified SDK store, ordered
newest-50 headless primary projection. Terminal retained pages do not change
the headless output contract. SDK pin is `5113dc914dfa5c5e1181ebd6e5bb910323332387`.

## CLI

```sh
cargo run --offline --locked -- \
  --cache notes.jsonl \
  --author a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243 \
  --secondary-author 0000000000000000000000000000000000000000000000000000000000000001 \
  --relay ws://127.0.0.1:8080 \
  --relay ws://127.0.0.1:8081 \
  --timeout-ms 2000 --reconnect-attempts 2
```

Example selectors only. Cache must exist; empty file allowed. Loopback relays
must be caller-provided. No public traffic or signing required.

`--secondary-author` accepts a canonical lowercase `npub` or exact lowercase
64-character hex author. Both read selectors normalize to hex. The same key
for primary and secondary is refused even when written in different encodings.
One kind-1 follow, limit 50, first configured relay only. No secondary profile,
history or reconnect. Cache verification includes every row; retain primary and
secondary matches in same store. Each view selects its own author. Shared store
capacity/eviction still applies; views are not separate authorization domains.

With `--tui`, the configured secondary stays cached until `a`. It uses the same
one first-relay follow and a separate local author projection. `b` or Escape first
leaves a full note, then its thread, then closes the secondary. Primary progress,
page selection and unresolved history remain available. The secondary title shows
primary arrivals. Late callbacks cannot update a closed or reopened generation.
Secondary metadata never borrows the primary profile name. After interruption,
close and reopen explicitly; no retry or repair is inferred from cached rows.

In headless mode, enter `close-secondary` plus newline. Runtime drops pending admission, live
lease and local observer before one `secondary-closed` acknowledgement. Repeated
close is inert. Without configured secondary view, close emits no acknowledgement
or secondary output. After acknowledgement, no secondary snapshots/status/errors follow. Committed rows stay in store.
Acknowledgement proves local cancellation, not remote receipt. SDK sends CLOSE
for admitted live demand; primary follow continues on same socket after EOSE.
`stop` or stdin EOF still stops whole runtime. Ready stop/EOF takes precedence
over pending close acknowledgement. CLI consumes one close signal; repeated lines
cannot queue notifications, including through regular-file stdin.

Loopback `--reconnect-attempts N` accepts 0..=3. [Public reads](../README.md#public-reads) require the default 0. Each configured primary-author
live source gets independent lifetime budget. EOSE never resets budget. Retry
backoff is 100, 200, then 400 ms. Stop/EOF cancels timers and pending admissions.
Other sources and local observations keep progressing during backoff.

Each retry uses same relay URL and identical original selector:

```json
{"authors":["a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243"],"kinds":[1],"limit":50}
```

No cursor inferred from another source. Replaying bounded original selector
admits unseen same-second ties and preserves ID uniqueness through SDK store.
Rows outside relay's latest-50 reply can remain missing. Coverage always unresolved.
No history repair follows automatically.

Retry only typed socket read/write/disconnect/connection-timeout interruptions.
WebSocket close codes 1000, 1001, 1006, 1011, 1012, 1013 qualify. Other close
codes, handshake failures, SDK admission/lag/driver failures stay terminal. SDK
handshake errors lack typed policy classification; conservatively no retry for
any handshake failure. Never retry Nostr CLOSED, prefixed or unprefixed, profile
refresh, history, secondary follow, or caller shutdown. Local admission failure
emits error and ends that attempt; no admission retry loop.

## JSONL contract

Public discriminator is `type`. [Schema](output.schema.json) covers E1/E2a/E2b
records. Additional fields allowed; consumers should ignore unknown fields.
Existing primary `snapshot`, `live`, `live-ended`, `profile`, `error`, history
records and final `stopped` remain. Debug `detail` strings are diagnostic only.

Secondary records:

```json
{"type":"secondary-snapshot","phase":"cache","ids":[]}
{"type":"secondary-snapshot","phase":"live","ids":["000006d8c378af1779d2feebc7603a125d99eca0ccf1085959b307f64e5dd358"],"revision":1}
{"type":"secondary-live","relay":"ws://127.0.0.1:8080","end":"eose","accepted":1,"dropped":0,"invalid":0,"unmatched":0,"future_dated":0,"undecodable":0,"detail":"Some(Eose)"}
{"type":"secondary-closed","scope":"secondary","local_cancelled":true}
```

IDs use descending timestamp, ascending ID within ties. Secondary snapshot
example describes record shape, not output for CLI selectors above.
`secondary-live` uses same report counts/end meanings as primary `live`.
`secondary-live-ended` carries relay. Admission failure emits `secondary-error`
with detail. Remote failure also emits existing `error` with operation
`secondary-live`; use operation to distinguish it from primary errors.

Primary transport interruption emits `live-ended`, then:

```json
{"type":"live-interrupted","relay":"ws://127.0.0.1:8080","scope":"primary-live","coverage":"unresolved"}
{"type":"live-retry","relay":"ws://127.0.0.1:8080","scope":"primary-live","attempt":1,"limit":2,"backoff_ms":100,"filter":{"authors":["a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243"],"kinds":[1],"limit":50},"coverage":"unresolved"}
{"type":"live-exhausted","relay":"ws://127.0.0.1:8080","scope":"primary-live","attempts":2,"limit":2,"coverage":"unresolved"}
```

Retry record precedes backoff/admission; proves intent, not wire delivery.
`attempt` counts replacements, excluding initial follow. `live-exhausted` follows
interruption without remaining budget, including attempts=0/limit=0 by default.
Terminal policy/CLOSED produces status/error/end records without retry records.
When available, `live-ended`, `secondary-live-ended` and `live-exhausted` include
the final relay or transport reason in `detail`. The terminal escapes peer text.
An empty feed makes no prediction about future arrivals.
Counters belong to each SDK lease, reset on replacement. Snapshot IDs remain
store-wide deduplicated; accepted counts can include replay duplicates.

## E2a record details

`history-gap` fields live under `work`, not record root:

```json
{"type":"history-gap","work":{"second":1700000000,"primary_relay":"ws://127.0.0.1:8080","repair_relay":null,"resolved":false,"pending":{"authors":["a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243"],"kinds":[1],"limit":50,"since":1700000000,"until":1700000000},"status":"unauthorized"}}
```

`work.pending` holds exact repair filter. Final `unresolved_repairs` entries
retain status/progress/pending work. Repair never changes `resolved:false` into
coverage proof. Dirty page produces `progress.kind:"interrupted"` and unchanged
pending bounds. Traversal ends `interrupted` even when dirty page used final
request budget, unless overall deadline has elapsed. A clean last page can end
`budget`. Budget exhaustion must not hide dirty-page interruption.

## Evidence and limits

Loopback tests exercise separate authors, shared-socket CLOSE after EOSE, stale
EVENT/CLOSED, verified replay duplicates plus unseen tie, sibling-source progress,
terminal CLOSED/policy close, lifetime cap, default-disabled retries, stop/EOF
in backoff and close before admission. No real relays, production keys, TUI,
persistence updates, performance or coverage claims.

SDK can coalesce intermediate reports and snapshots. Tests inject stale operation IDs over current socket; they do not
establish arbitrary OS scheduling behavior. No SDK change or workaround used.

Existing library `run` remains available. `run_with_commands` accepts
`tokio::sync::oneshot::Receiver<()>` for one close-secondary signal. Callers use
`tokio::sync::oneshot::channel()` and consume sender with `send(())`. Stop future
retains whole-client shutdown. Dropping sender alone does not close secondary or
stop runtime. Receiver disables polling after send or sender drop; absent view
never polls close signal.


## Bounded pipe output

Linux CLI pipe stdout uses a nonblocking output owner. Both cache records finish
before network setup. Pending live snapshots coalesce per view; replacement moves
to queue end, after earlier statuses. Statuses never silently drop. Queue holds
at most 1 MiB serialized records, plus one record under construction. Queue
exhaustion fails with stderr and exit 1. SDK/store bounds remain unchanged.

Stop/EOF cancels reads and retry timers, retires sockets, awaits SDK and pool
owners. Output gets 100 ms after stop/EOF to drain remaining required records.
A permanently full pipe exits nonzero without rescue drain. Broken pipe also
fails. Output errors identify stdout on stderr. Successful exit still flushes
complete JSONL records, with stopped last. Failure can leave a valid prefix and
must not be interpreted as normal stopped. No detached blocking output worker.

Each pipe record, including newline, fits Linux PIPE_BUF of 4096 bytes. Ordinary
records retain their existing JSONL representation. Only an oversized history-end
uses a lossless continuation group:

```json
{"type":"history-repair-part","group":1,"index":0,"work":{"second":100,"primary_relay":"ws://127.0.0.1:8080","repair_relay":null,"resolved":false,"pending":null,"status":"unauthorized"}}
{"type":"history-end-parts","group":1,"repair_count":1,"relay":"ws://127.0.0.1:8080","end":"budget","requests":2,"request_budget":2,"counters":{},"counters_complete":true,"primary_pending":null,"complete":false}
```

Example shows shape; an actual one-repair summary normally fits one record.
One history traversal per invocation, group always 1. Parts retain each original
repair object exactly, in array order, including pending filters, source, status
and outcome. Terminal retains every original final field except type and
unresolved_repairs; adds group and exact repair_count. It never emits history-end
with a false empty or partial array. Migrate consumers to buffer repair parts,
require indices 0 through repair_count minus one exactly once, then reconstruct
history-end by replacing terminal type, removing group/repair_count and assigning
ordered work objects to unresolved_repairs. Missing terminal, missing/duplicate
index, wrong group or count mismatch means incomplete output. stopped alone
cannot complete a group. Old consumers must treat absent history-end as unknown.

Continuation serialization shares the 1 MiB queue budget. Groups preflight before
queue admission. A single repair object or terminal's structural fields that
cannot fit 4096 bytes fail explicitly before any group record is queued. Other
oversized structural records also fail without partial writes. Reduce oversized
caller-supplied fields or use regular-file stdout / a draining library writer.
No structured outcome, pending filter or source gets silently truncated.

If a pipe record exceeds 4096 bytes, debug detail fields whose JSON string encoding
exceeds 1024 bytes become an empty detail string, with detail_omitted true and
detail_bytes equal to original detail string's UTF-8 byte length before JSON
escaping. Nested detail fields follow the same rule. Structured fields stay.
Normal-size records retain detail unchanged. Long relay CLOSED/error diagnostic
text alone cannot stop healthy siblings. Consumers needing full diagnostic text
can use non-pipe output; omission markers are explicit lossy debug metadata.
A full newest-50 snapshot fits one pipe record with existing ID format.

A pipe timeout alone prints stdout: shutdown drain timed out after 100 ms; required
output incomplete, preceded by the CLI's applecider-timeline prefix. A distinct
runtime error follows in the same diagnostic. The deadline is
measured from stop/EOF and stays fixed through cleanup. Before each pipe write,
including the final stopped record, the writer checks the clock. If the pipe
becomes writable at or after the cutoff, the pending record stays unwritten
and the process reports the timeout.

Pipe owner reopens /proc/self/fd/1 with O_NONBLOCK. It never changes flags on
inherited stdout's shared open file description; inherited blocking/nonblocking
flags remain unchanged. Other writers may interleave whole records; consumers
must reserve stdout for this process to obtain its JSONL stream. Atomic writes
protect this process's records, not data supplied by another writer. Linux and
procfs required for this path. No promise for arbitrary devices, network files,
or external writers' data.

Non-pipe CLI output retains synchronous output behavior, including shared file
offsets, append flags and terminals. Library run/run_with_commands signatures
and draining-writer behavior remain. Arbitrary user Write implementations cannot
be interrupted while their synchronous write/flush call blocks. New run_stdout
entry point owns the CLI pipe path; it adds no public SDK API or SDK pin change.


## Observable pipe coalescing

A live `snapshot` or `secondary-snapshot` whose pending predecessor was replaced
includes optional `output_gap` metadata. No new record type or required consumer
field. Cache snapshots, status records and synchronous non-pipe output retain
their existing shape. Existing readers may ignore unknown fields.

```json
{"type":"snapshot","phase":"live","ids":["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],"revision":12,"output_gap":{"replaced_snapshots":2,"recovery":"latest_view_only","coverage":"unresolved"}}
```

`replaced_snapshots` counts producer snapshots removed from that view's pending
output queue before this record. It carries the prior unwritten marker count
plus one for each replacement. Primary and secondary counters are independent.
The count is a positive unsigned 64-bit integer; overflow poisons output and
fails visibly rather than wrapping or silently saturating. The marker describes
one pending episode. After the marked row actually writes, a later row that
replaces no pending predecessor is unmarked.

This is not a count of lost IDs, skipped SDK revisions, duplicate inputs or relay
interruptions. The SDK can coalesce intermediate states before a producer
snapshot exists. Unmarked output does not establish complete observation, even
when the reader was draining. Latest-view delivery intentionally differs from
an every-event audit stream. A marker is evidence of known queue replacements,
not a promise to enumerate every source of missing intermediate visibility.

To recover a current bounded view:

1. Resume reading and parse complete JSONL records, retaining status order.
2. On a marked snapshot, acknowledge that intermediate producer snapshots were
   replaced. Replace the corresponding local view with its delivered ordered
   `ids`, at that record's revision. This is at most 50 retained IDs.
3. Continue processing later snapshots, including unmarked ones. Keep gap history
   separately if needed; an unmarked row does not undo earlier omissions or prove
   network/history coverage.

For every-event audit needs, consume ordered inserts with explicit lag handling
and separately authorized reconciliation. Even bounded history queries may never
recover every missing ID. This latest-view output does not supply that audit
evidence stream. No automatic repair, replay, route or contact is added. The same
relay-policy continuity limits still apply.

Marker bytes count against the 4,096-byte atomic record and 1 MiB serialized
queue limits. A first marker or a longer count can need more bytes than its
predecessor; insufficient budget fails visibly before removing that old row.
Metadata is never silently omitted. Equal-encoded-size replacements remain
admissible at a full queue. Status FIFO, whole-record writes and the 100 ms
shutdown drain deadline remain unchanged. A blocked reader can still prevent
required terminal output and cause nonzero exit.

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
budget above remain the product bounds. No saturation-throughput or speed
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

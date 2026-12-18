# Secondary view and live reconnect

E2c extends E1/E2a/E2b. Same cache-first output, one verified SDK store, ordered
newest-50 primary projection. SDK pin remains `abca682bb9deedab0e4b907c29dbcd75ecc7df1c`.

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

`--secondary-author` accepts distinct exact lowercase 64-character hex author.
One kind-1 follow, limit 50, first configured relay only. No secondary profile,
history or reconnect. Cache verification includes every row; retain primary and
secondary matches in same store. Each view selects its own author. Shared store
capacity/eviction still applies; views are not separate authorization domains.

Enter `close-secondary` plus newline. Runtime drops pending admission, live
lease and local observer before one `secondary-closed` acknowledgement. Repeated
close is inert. Without configured secondary view, close emits no acknowledgement
or secondary output. After acknowledgement, no secondary snapshots/status/errors follow. Committed rows stay in store.
Acknowledgement proves local cancellation, not remote receipt. SDK sends CLOSE
for admitted live demand; primary follow continues on same socket after EOSE.
`stop` or stdin EOF still stops whole runtime. Ready stop/EOF takes precedence
over pending close acknowledgement. CLI consumes one close signal; repeated lines
cannot queue notifications, including through regular-file stdin.

`--reconnect-attempts N` accepts 0..=3; default 0. Each configured primary-author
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

Timeout stderr is exactly stdout: shutdown drain timed out after 100 ms; required
output incomplete, preceded by the CLI's applecider-timeline prefix. Deadline is
measured from stop/EOF, not reset by progress or cleanup. No normal success on
required output failure.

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

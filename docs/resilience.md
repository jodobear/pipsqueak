# Secondary view, reconnect and pipe output

## CLI

Add `--secondary-author KEY` and optionally `--reconnect-attempts N` to [author reads](usage.md).
Primary/secondary canonical npub or lowercase hex normalize before duplicate rejection. No secondary
profile/history/retry; one kind 1/author/limit 50 follow on first source. Both projections share
bounded store/eviction, not separate authorization domains.

TUI `a` opens cached secondary; Back leaves full note, thread, secondary. Primary progresses;
reopened generations reject old callbacks. Headless starts secondary immediately.
`close-secondary\n` retires pending admission, lease and observer before one `secondary-closed`;
repeated close inert, absent secondary no ACK. No secondary snapshots/status/errors after ACK;
committed rows remain. ACK is local cancellation, not remote receipt. Ready stop/EOF takes
precedence; only one close signal consumed.

Loopback primary reconnect N=0..3 per-source lifetime, default 0; public requires 0. Backoffs
100/200/400 ms, EOSE never resets. Identical original selector, no cursor/history inference. Stop
cancels timers/admissions; siblings continue. Latest50 replay can miss older rows.

Retry typed socket read/write/disconnect/connection-timeout and close codes
1000/1001/1006/1011/1012/1013 only. No retry for handshake, admission/lag/driver failure, Nostr
CLOSED, profile/history/secondary or shutdown.

## JSONL contract

[Schema](output.schema.json) defines author records; discriminator `type`, unknown fields allowed.
Debug `detail` not stable API. IDs timestamp-descending/ID-ascending, unique in snapshots; accepted
counters may include duplicates and reset per lease.

| Record | Meaning |
|---|---|
| `secondary-snapshot` | Cache/live ID view, live revision |
| `secondary-live` / `secondary-live-ended` | Source report / ended stream |
| `secondary-error` | Admission failure; remote error also uses `error` operation `secondary-live` |
| `secondary-closed` | `scope:secondary`, `local_cancelled:true` |
| `live-interrupted` | Primary interruption, unresolved coverage |
| `live-retry` | Relay, primary-live scope, attempt/limit/backoff/filter; intent before wait/admission, not wire proof |
| `live-exhausted` | No remaining replacements, including 0/0; final detail when available |

Terminal policy/CLOSED has error/status/end without retry. Empty predicts nothing; EOSE, reconnect
and clean output never prove coverage. Host APIs:
[architecture](ARCHITECTURE.md#current-implementation).

## History records

`history-gap` fields are nested under `work`: second, primary/optional repair relay,
`resolved:false`, exact `pending` filter and status. `history-end.unresolved_repairs` retains
work/progress even after repair. Dirty page means interrupted progress/unchanged pending;
final-budget dirty page ends interrupted unless deadline elapsed. Clean last page may end budget.
[History options](cli.md#bounded-history).

## Bounded pipe output

Linux/procfs pipe adapter reopens `/proc/self/fd/1` nonblocking without changing inherited shared
flags. Each newline-inclusive row ≤4096 bytes, serialized queue ≤1 MiB plus one bounded row under
construction. Cache rows drain before network setup. Pending live snapshots coalesce per view,
replacement moves behind earlier statuses. Status FIFO never silently drops; overflow/error exits
nonzero.

Stop/EOF cancels reads/timers, joins owners; deadline stays 100 ms from stop through cleanup/drain.
Check clock before each write, including `stopped`; writable at/after cutoff stays unwritten.
Full/broken pipe fails with stdout diagnostic. Separate runtime/checkpoint error follows pipe error.
Failure may leave valid prefix without final `stopped`; inspect publication separately. No detached
blocking writer.

Regular files/devices and injected synchronous writers retain blocking contract/shared
offsets/append flags. Stop cannot interrupt arbitrary `Write`/flush. Other stdout writers may
interleave whole rows; reserve stream for this process. No arbitrary device/network-file guarantees.

### Oversized history summaries

Only oversized `history-end` becomes lossless continuation group 1:

1. `history-repair-part`: `group:1`, zero-based `index`, original repair object under `work`, in original order.
2. `history-end-parts`: every original summary field except type/unresolved array, plus group and exact `repair_count`.

Reconstruct only after exactly indices 0..count−1, matching group and terminal.
Missing/duplicate/wrong count is incomplete; `stopped` alone cannot finish group. Old consumers must
treat absent `history-end` as unknown.

Group preflights within queue budget; an indivisible structural field/work object >4096 fails before
any part. Never truncate structured outcomes/filters/sources; use shorter caller fields or
regular-file/draining writer.

Only when row exceeds 4096, debug detail with JSON encoding>1024 bytes becomes empty plus
`detail_omitted:true`, `detail_bytes` original UTF-8 length. Nested details same; structured fields
preserved, normal rows unchanged. Full diagnostics need non-pipe output.

## Observable pipe coalescing

Replaced pending live `snapshot`/`secondary-snapshot` carries:

```json
{"output_gap":{"replaced_snapshots":2,"recovery":"latest_view_only","coverage":"unresolved"}}
```

Count includes prior unwritten marker plus each replacement, independently per view/episode.
Positive u64 overflow fails, never wraps. Once written, later unreplaced row unmarked. Marker bytes
count toward limits; insufficient replacement budget fails before removing old row; equal-size
replacement allowed at full queue.

Resume by parsing complete rows in status order, replace local view with delivered ordered
IDs/revision, retain omission history separately. Marker is not
lost-ID/SDK-revision/duplicate/network-gap count. SDK can coalesce before production, so unmarked
rows prove no complete observation. Latest-view output is not every-event audit/reconciliation and
adds no repair/contact. [Historical measurements](BENCHMARKS.md) give no current latency guarantee.

# applecider-timeline

Headless Rust client, E1 + E2a + E2b + E2c. Linux native CLI; Ghostty TUI deferred.
SDK owns verification, storage, sorting, relay pool. Exact SDK rev pinned in
Cargo.toml; Cargo.lock committed. No SDK internals used.

## Run

Rust 1.100.1 via rust-toolchain.toml. Cache must exist; empty file allowed.
Each UTF-8 JSONL row must be signed kind-1 event. Entire cache verified before
network contact. Invalid row, invalid selector, invalid URL: stderr + exit 1.

```sh
cargo build --locked
cargo run --locked -- \
  --cache notes.jsonl \
  --author a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243 \
  --relay ws://127.0.0.1:8080 \
  --timeout-ms 2000
```

Explicit ws:// loopback IPs only: IPv4 127.0.0.0/8 or IPv6 ::1.
No DNS names, credentials, fragments, redirects or implicit relays.
Retries disabled by default. [Secondary view, reconnect and JSONL schema](docs/resilience.md).
Repeat --relay for up to eight distinct endpoints. Timeout 1..=3600000 ms.
Author must be exact lowercase 64-character hex. Duplicate options rejected,
except --relay. Canonically duplicate relays rejected.

Type `stop` then Enter, or close stdin. Other lines ignored; lines over 1024
bytes fail. Silent stdin does not block stop/shutdown. Runtime cancels active
reads, awaits SDK + pool drivers. Normal exit 0; final record `{"type":"stopped"}`.

## Output

Stdout: flushed JSONL. First record always cache snapshot, before networking:

```json
{"type":"snapshot","phase":"cache","ids":[]}
```

Changed feed IDs produce `snapshot` records with phase `live`. One selected
author, kind 1, newest 50 retained events; SDK orders descending timestamp,
ascending ID for ties. IDs unique. Without secondary view, cache events from other authors verified,
then excluded. No cache rewriting.

Each relay starts live kind-1 follow + finite kind-0 profile refresh concurrently.
Slow source does not hold up another source. Each finished refresh emits:

```json
{"type":"profile","relay":"ws://127.0.0.1:8080","end":"eose","accepted":0,"dropped":0}
```

Profile end: `eose`, `timeout`, `closed`, `failed`, `interrupted`.
Reports include invalid/unmatched/future-dated/undecodable counts + debug detail.
Accepted counts frames, including duplicates; does not promise retained rows.
`live` records report source state/counts; `pending` means no remote outcome yet.
Live EOSE leaves subscription active. `live-ended` marks ended report stream.
`error` records carry operation, relay, detail separately from snapshots/status.
CLI setup, stdin, output, driver errors use stderr + nonzero exit.
Remote source failure remains visible while client stays live until stop.
EOSE proves no coverage. Debug detail strings are diagnostic, not stable API.

## Bounded history

E1 invocation stays valid. Add all five history options to request selected
author's kind-1 notes over inclusive Unix-second bounds:

```sh
cargo run --locked -- \
  --cache notes.jsonl \
  --author a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243 \
  --relay ws://127.0.0.1:8080 \
  --relay ws://127.0.0.1:8081 \
  --timeout-ms 2000 \
  --history-since 1700000000 --history-until 1700003600 \
  --history-page-size 50 --history-requests 12 --history-deadline-ms 10000 \
  --repair-relay ws://127.0.0.1:8081
```

First configured relay is primary. Live admissions finish before history starts;
live/profile reads keep running while history waits. Same SDK store feeds newest
50 rows. History does not create separate view. No history without five options.
Require since <= until, page size and total requests 1..=1000, deadline
1..=3600000 ms. Each page also uses --timeout-ms. Total budget/deadline cover
primary and repair attempts together. Page size is wire hint; relay may ignore it.

`--repair-relay` authorizes only exact canonical match to distinct configured
non-primary relay. Omit it to disable repair, even with multiple configured
relays. Each primary Gap(t) records unresolved second. If authorized and budget
remains, attempt one SDK history page over exactly [t,t]. Continue primary below
that second after clean repair response. Keep repair pending filter unresolved;
do not retry it automatically. Interruption on either source ends traversal.
No scope broadening, reconnect, retry after timeout/stop, or completeness claim.

Additional flushed JSONL records:

| type | Contract |
|---|---|
| history-request | Attempt number, source primary/repair, relay, exact requested SDK filter. Attempt record does not prove wire delivery or admission. |
| history-page | Same identity and requested bounds, SDK counters/end, progress kind overlap/gap/empty/interrupted, optional second, exact pending filter. |
| history-gap | Nested `work`: primary gap second, authorized repair relay or null, exact `pending` repair filter, resolved false. |
| history-end | End traversal-ended/budget/deadline/interrupted, total requests/request_budget, aggregate counters, counters_complete, primary_pending, unresolved_repairs, complete false. |

SDK page reports preserve invalid/unmatched/future-dated/undecodable/dropped
counts. Admission errors remain interrupted records with detail. Overall deadline
can cancel page before SDK returns report. Such page has counters_known false,
no invented zero counts; summary counters_complete false means totals cover
reported pages only. Committed rows remain visible. Stop/EOF shuts down SDK,
drains available history reports, then emits stopped.

Null primary_pending means cursor stopped, not complete history. EOSE, empty
reply, or repair never proves coverage. unresolved_repairs keeps every primary
gap, including successful repair attempt, with resolved false and remaining
repair filter. History ends while live feed continues until stop/EOF.

## Limits and next slice

Cache bounded to 16 MiB, row to 256 KiB. One SDK store retains at most 65,536
events; SDK evicts by insertion age. Feed shows newest 50 retained matches,
not guaranteed complete history. Slow observation can skip intermediate revisions.
Linux pipe output has bounded buffering and interruptible shutdown. See
[output limits](docs/resilience.md#bounded-pipe-output). Non-pipe stdout and
injected synchronous writers still require promptly draining writes.

Reusable entry points: Config::parse, load_cache, run. Runtime accepts injected
stop future + writer. Next slice can attach TUI input/rendering here. Profile
reports expose refresh outcome; profile rendering remains deferred. Optional secondary view and bounded primary-live reconnect documented in
[resilience contract](docs/resilience.md). No persistence updates or perf claims.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
```

Native CI pins Rust + checkout action, grants contents read only. Tests use
loopback relays, process stdin/stdout, public signed fixture. Disposable signing keys generated by nostr test library. No real keys or public
relay contact. Tests cover cache-first flushing, duplicate IDs, tampered cache
and live events, exact selectors, concurrent source progress, refresh endings,
redirect refusal, stop with stdin still open, EOF during active connection. History tests cover changing relay caps, same-second
ties, missing note recovery with explicit repair, disabled repair without consent,
request budget, total deadline, timeout, malformed input, store refusal, concurrent
live/profile progress, stop/EOF with outstanding history, exact pending bounds,
CLI validation and connection retirement.

Fixture: published [NIP-13 mined note](https://github.com/nostr-protocol/nips/blob/master/13.md#example-mined-note).

See [development and SDK replay](AGENTS.md#sdk-replay).

## Measurement evidence

[Conditional 512-event SDK comparison and Rust-only warm-read pilot](docs/live-timeline-evidence.md).
Raw sample arithmetic, tracked charts and limits; external SDK adapters, separate from CLI behavior.

[Output-pause recovery and work evidence](docs/timeline-recovery.md) covers separate
SDK adapter diagnostics and narrow historical E1 cached-page observations.

# applecider-timeline

Headless Rust client, E1. Linux native CLI; Ghostty TUI deferred.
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
No DNS names, credentials, fragments, redirects, implicit relays, retries.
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
ascending ID for ties. IDs unique. Cache events from other authors verified,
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

## Limits and next slice

Cache bounded to 16 MiB, row to 256 KiB. One SDK store retains at most 65,536
events; SDK evicts by insertion age. Feed shows newest 50 retained matches,
not guaranteed complete history. Slow observation can skip intermediate revisions.
Output requires draining stdout; blocked output can delay stop.

Reusable entry points: Config::parse, load_cache, run. Runtime accepts injected
stop future + writer. Next slice can attach TUI input/rendering here. Profile
reports expose refresh outcome; profile rendering remains deferred. No history
repair, reconnect policy, secondary views, persistence updates, perf claims.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
```

Native CI pins Rust + checkout action, grants contents read only. Tests use
loopback relays, process stdin/stdout, public signed fixture. No keys or public
relay contact. Tests cover cache-first flushing, duplicate IDs, tampered cache
and live events, exact selectors, concurrent source progress, refresh endings,
redirect refusal, stop with stdin still open, EOF during active connection.

Fixture: published [NIP-13 mined note](https://github.com/nostr-protocol/nips/blob/master/13.md#example-mined-note).

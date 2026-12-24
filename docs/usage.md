# Read modes and sources

Run commands from the repository root. See the [quick start](../README.md)
for a public author feed. Choose a mode before granting relay access.

| Capability | Available now | Boundary | Contract |
|---|---|---|---|
| Public notes and conversations | Public read | One primary read key, optional explicitly configured secondary, explicit WSS sources; no public persistence or unsigned export | [Public reads](#public-reads) |
| Retained pages, profiles and bounded history | Partial | Local pages do not establish complete history; repair needs an explicit grant | [Terminal feed](terminal.md#terminal-feed), [history](cli.md#bounded-history) |
| Trusted cache and checkpoint restart | Loopback only | Opt-in private files; saved gaps remain unresolved | [Restart](restart.md) |
| Unsigned reply review/export | Loopback only | Never signs or publishes | [Draft review](terminal.md#export-an-unsigned-reply) |
| Verified follow-list preview | Public read | Finite, explicit sources; no followed-note demand | [Follow-list preview](follows.md) |
| Finite follows-based home page | Public read | Complete valid nonempty list before bounded note demand; no profiles or live updates | [Finite home](home.md) |
| Live follows-based home | Public read | Explicit terminal stop, no owner profiles or automatic list refresh | [Live home](home.md#live-terminal-home) |
| Offline session browser | Trusted local fixtures | One saved author, private immutable generation; no contact, save or refresh | [Offline reader](offline.md) |

For a live feed of one person's selected follows:

```sh
cargo run --release --locked -- --home "$READ_OWNER" --tui \
  --public-read "$RELAY_WSS" --timeout-ms 10000
```

Each chosen source learns your IP, owner and selected follow set. The list must
resolve completely before note interest. It changes only after an explicit `r` refresh succeeds.
No owner profiles, automatic list refresh or public persistence. Press `q` to stop.
`r` keeps the active feed on failure; a successful membership change replaces its note reads.
See [live home](home.md#live-terminal-home) for source outcomes and limits.

For a trusted single-author [offline fixture](offline.md), use
`pipsqueak --offline DIR --tui` without source options.

## Loopback reads

Rust 1.100.1 via rust-toolchain.toml. Use `--help` for source options and exit controls.
For loopback `--author` reads, supply an existing cache (empty allowed) or a trusted checkpoint.
`--follows-preview` and `--home` accept explicit `--relay` sources without a cache.
Each UTF-8 JSONL cache row must be a signed kind-1 event. Entire cache verified before
network contact. Invalid row, invalid selector, invalid URL: stderr + exit 1.

```sh
cargo build --locked
cargo run --locked -- \
  --cache notes.jsonl \
  --author a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243 \
  --relay ws://127.0.0.1:8080 \
  --timeout-ms 2000
```

`--relay` accepts explicit ws:// loopback IPs only, IPv4 127.0.0.0/8 or IPv6 ::1.
No credentials, fragments, redirects or implicit relays.
Retries disabled by default. [Secondary view, reconnect and JSONL schema](resilience.md).
Repeat --relay for up to eight distinct endpoints. Timeout 1..=3600000 ms.
Read selectors accept canonical lowercase `npub` or exact lowercase 64-character
hex. Both normalize to hex before duplicate and history checks. `--draft-author`
remains hex-only. With `--author`, npub selects that author's notes, not their
follows. `--follows-preview` and `--home` instead select the list owner. Duplicate
options are rejected except repeated source options. Canonically duplicate relays
are rejected.

## Stopping a session

In `--author` mode without `--tui`, type `stop` then Enter, or close stdin. With
`--author --tui`, `q` quits outside the editor; Ctrl-C exits even while editing.
`close-secondary` closes a [configured secondary view](resilience.md).
Other headless author input lines are ignored. Lines over 1024 bytes fail. Silent
stdin does not block author stop/shutdown. That runtime cancels active reads and
awaits SDK + pool drivers. Normal headless author exit is 0 with final record
`{"type":"stopped"}`.

Finite `--follows-preview` and `--home` without `--tui` ignore stdin, including EOF and `stop`.
Ctrl-C cancels pending work. Their final records are `follows-end` and `home-end`,
respectively. Missing required records or a missing terminal means incomplete.

## Public reads

Replace `--cache FILE --relay URL` with `--public-read wss://relay.example.org/`
using a relay you authorize. Keep `--author` and `--timeout-ms`. Add `--tui`
to browse the feed. Each selected relay learns your IP, author selector and
queries, including opened threads. Review relay policies before connecting.

Repeat `--public-read` for up to eight distinct lowercase DNS names. Use WSS
on port 443 with a trailing slash and no explicit port, credentials, query or
fragment. Every DNS answer must be public. The SDK connects to a checked
address and verifies TLS against the requested hostname. Message and frame
limits are 64 KiB each. The client sends only REQ and CLOSE. It never follows
relay hints, authenticates or automatically retries public reads.

Public mode rejects loopback sources, cache, checkpoint and draft options.
Every run starts with a fresh in-memory store, even when a library caller
supplies a populated one. In headless author mode, the initial cache snapshot is empty. The same
session serves feed, profile, thread and optional history reads. Repair
requires an explicitly configured second source. Stop the session to revoke
access. The live feed stays open beyond the finite request timeout.
The CLI waits up to 250 ms for outstanding resolver work after driver shutdown.

## Preview a follow list

Use `--follows-preview "$OWNER"` instead of `--author` with explicit source
options and `--timeout-ms`. It makes finite kind-3 requests only. It never
requests profiles or notes by the returned authors. Closed stdin does not
cancel a preview. Ctrl-C cancels. See [bounds, parts and incomplete results](follows.md).

See [terminal controls](terminal.md) or [JSONL records and history](cli.md).

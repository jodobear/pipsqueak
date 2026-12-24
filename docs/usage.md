# Read modes and sources

[Quick start](../README.md). Run examples from repository root, using pinned Rust toolchain.

| Mode | Selector / behavior |
|---|---|
| Author | `--author KEY`: live notes/profile, optional configured secondary; `--tui` for browsing |
| Preview | `--follows-preview KEY`: finite kind3 list only; [contract](follows.md) |
| Home | `--home KEY`: complete list then finite notes; `--tui` for live Home/explicit refresh; [contract](home.md) |
| Offline | `--offline DIR --tui`: private immutable single-author fixture, no sources/save/refresh; [contract](offline.md) |

```sh
cargo run --release --locked -- --home "$READ_OWNER" --tui \
  --public-read "$RELAY_WSS" --timeout-ms 10000
```

- Chosen sources learn IP, owner and queried follows. No owner profiles/public persistence.
- Explicit `r` changes list only on success; failure preserves feed. Local pages never authorize history.

## Loopback reads

```sh
cargo build --locked
cargo run --locked -- \
  --cache notes.jsonl \
  --author a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243 \
  --relay ws://127.0.0.1:8080 \
  --timeout-ms 2000
```

| Input | Rule |
|---|---|
| Author cache | Existing UTF-8 JSONL signed kind1 rows, empty allowed; or trusted checkpoint |
| Preview/Home | Explicit `--relay`, no cache required |
| Relay URL | ws:// loopback IP,127.0.0.0/8 or ::1; no credentials/fragments/redirects/implicit sources |
| Sources | ≤8 distinct canonical endpoints; duplicates refused |
| Timeout | 1..3600000ms |
| Read key | Canonical lowercase npub or64-character lowercase hex, normalized before duplicate/history checks |
| Draft key | Lowercase hex only |
| Duplicate flags | Refused except repeated source options |

- Entire cache verifies before contact; invalid row/key/URL: stderr, exit1.
- Author selects that key's notes; preview/Home selects list owner. No signing/publication.
- Retry default0; [secondary/reconnect](resilience.md), [restart](restart.md), [unsigned export](terminal.md#export-an-unsigned-reply).

## Stopping a session

| Mode | Stop / successful terminal |
|---|---|
| Headless author | `stop`+Enter or stdin EOF / `stopped`, exit0 |
| TUI | `q` outside editor; Ctrl-C even while editing |
| Finite preview/Home | Ignore stdin/EOF/stop; Ctrl-C cancels / `follows-end` or `home-end` |

- Missing required terminal means incomplete.
- `close-secondary` closes child only; other author input ignored; lines>1024bytes fail.
- Silent stdin never blocks shutdown; cancel reads, await SDK/pool drivers.

## Public reads

Replace cache/loopback flags with `--public-read wss://relay.example.org/`. Review source policy: each learns IP/key/queries, including threads.

| Boundary | Rule |
|---|---|
| URL | ≤8 distinct lowercase DNS names; WSS443,trailing slash; no explicit port/credentials/query/fragment |
| DNS/TLS | Every answer public; connect checked address, verify requested hostname |
| Transport | Message/frame≤64KiB; REQ/CLOSE only, no hints/authentication/redirects/automatic retry |
| Store | Fresh empty memory even with injected store; initial headless snapshot empty |
| Refused | Loopback sources, cache/checkpoint/draft; no public persistence |
| Session | Feed/profile/thread/authorized history share session; repair needs explicit second source |
| Stop | Revokes access; live feed continues beyond finite timeout; outstanding resolver wait≤250ms after drivers |

## Preview a follow list

- Substitute `--follows-preview "$OWNER"`; same source/timeout syntax.
- Kind3 only, no returned-author notes/profiles. EOF ignored, Ctrl-C cancels.
- [Preview bounds/parts](follows.md), [keys](terminal.md), [JSONL/history](cli.md).

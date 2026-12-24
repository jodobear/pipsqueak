# Pipsqueak

Read one author's verified notes in a Linux terminal. Supply their canonical lowercase npub or lowercase hex
public key and a WSS relay you authorize. No login or signing key required.

```sh
cargo run --release --locked -- --tui --author "$READ_AUTHOR" \
  --public-read "$RELAY_WSS" --timeout-ms 10000
```

Selected relays learn your IP, author selector and queries, including opened
threads. With `--author --tui`, press `q` outside the editor, or Ctrl-C while editing.
Without `--tui`, author sessions emit JSONL to stdout and stop on `stop` or stdin EOF.
Finite preview/home commands ignore stdin and have their own terminal records.
`--home --tui` instead stays live until `q` or Ctrl-C.
Public sessions start empty.
See [public source restrictions](#public-reads) before choosing a relay.

| Capability | Available now | Boundary | Contract |
|---|---|---|---|
| Public notes and conversations | Public read | One primary read key, optional explicitly configured secondary, explicit WSS sources; no public persistence or unsigned export | [Public reads](#public-reads) |
| Retained pages, profiles and bounded history | Partial | Local pages do not establish complete history; repair needs an explicit grant | [Terminal feed](#terminal-feed), [history](#bounded-history) |
| Trusted cache and checkpoint restart | Loopback only | Opt-in private files; saved gaps remain unresolved | [Restart](docs/restart.md) |
| Unsigned reply review/export | Loopback only | Never signs or publishes | [Draft review](#export-an-unsigned-reply) |
| Verified follow-list preview | Public read | Finite, explicit sources; no followed-note demand | [Follow-list preview](docs/follows.md) |
| Finite follows-based home page | Public read | Complete valid nonempty list before bounded note demand; no profiles or live updates | [Finite home](docs/home.md) |
| Live follows-based home | Public read | Explicit terminal stop, no owner profiles or automatic list refresh | [Live home](docs/home.md#live-terminal-home) |
| Offline session browser | Trusted local fixtures | One saved author, private immutable generation; no contact, save or refresh | [Offline reader](docs/offline.md) |

For a live feed of one person's selected follows:

```sh
cargo run --release --locked -- --home "$READ_OWNER" --tui \
  --public-read "$RELAY_WSS" --timeout-ms 10000
```

Each chosen source learns your IP, owner and selected follow set. The list must
resolve completely before note interest. It changes only after an explicit `r` refresh succeeds.
No owner profiles, automatic list refresh or public persistence. Press `q` to stop.
`r` keeps the active feed on failure; a successful membership change replaces its note reads.
See [live home](docs/home.md#live-terminal-home) for source outcomes and limits.

### Next

Home persistence and public exchange remain planned. Trusted single-author
fixtures can be browsed with `--offline DIR --tui`. `--author` selects one author;
`--follows-preview` only inspects a bounded list. `--home` reads one finite note
page after successful list resolution, or a live feed with `--tui`. See
[limits and next slice](#limits-and-next-slice). Default-branch support does not
imply a published release.

SDK owns verification, storage, sorting and the relay pool. Cargo.toml pins its
revision and Cargo.lock fixes dependency resolution. No SDK internals used.


[Product direction](docs/PRODUCT.md) defines intended workflows and platform goals.
[Architecture](docs/ARCHITECTURE.md) describes current implementation and shared-core ownership.
[Terminal design](docs/VISUAL_DESIGN.md) shows proposed screens and keyboard navigation.
Android, web and richer social workflows remain future work.

## Run

Rust 1.100.1 via rust-toolchain.toml. Use `--help` for source options and exit controls.
For loopback `--author` reads, supply an existing cache (empty allowed) or a trusted checkpoint.
`--follows-preview` and `--home` accept explicit `--relay` sources without a cache.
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

`--relay` accepts explicit ws:// loopback IPs only, IPv4 127.0.0.0/8 or IPv6 ::1.
No credentials, fragments, redirects or implicit relays.
Retries disabled by default. [Secondary view, reconnect and JSONL schema](docs/resilience.md).
Repeat --relay for up to eight distinct endpoints. Timeout 1..=3600000 ms.
Read selectors accept canonical lowercase `npub` or exact lowercase 64-character
hex. Both normalize to hex before duplicate and history checks. `--draft-author`
remains hex-only. With `--author`, npub selects that author's notes, not their
follows. `--follows-preview` and `--home` instead select the list owner. Duplicate
options are rejected except repeated source options. Canonically duplicate relays
are rejected.

In `--author` mode without `--tui`, type `stop` then Enter, or close stdin. With
`--author --tui`, `q` quits outside the editor; Ctrl-C exits even while editing.
Other headless author input lines are ignored. Lines over 1024 bytes fail. Silent
stdin does not block author stop/shutdown. That runtime cancels active reads and
awaits SDK + pool drivers. Normal author exit is 0 with final record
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
supplies a populated one. The initial cache snapshot is empty. The same
session serves feed, profile, thread and optional history reads. Repair
requires an explicitly configured second source. Stop the session to revoke
access. The live feed stays open beyond the finite request timeout.
The CLI waits up to 250 ms for outstanding resolver work after driver shutdown.

## Preview a follow list

Use `--follows-preview "$OWNER"` instead of `--author` with explicit source
options and `--timeout-ms`. It makes finite kind-3 requests only. It never
requests profiles or notes by the returned authors. Closed stdin does not
cancel a preview. Ctrl-C cancels. See [bounds, parts and incomplete results](docs/follows.md).

## Terminal feed

With `--author`, add `--tui` to either source mode. Requires terminal stdin/stdout. Both use
the same verified ingestion and canonical ordering.
Initially shows up to 50 newest retained notes.
Live home also accepts explicit `u` to view the selected note's author on a new
connection to the first configured source. That source learns the author. No
profile, history or reconnect request is added. See [home mode](docs/home.md#explicit-author-view).
For loopback `--author` reads, cache verification precedes terminal setup. Cached note text reaches terminal
before first network contact. Headless invocation and JSONL stay available
without `--tui`.

Raw alternate screen separates `by` author prefix and `unix` timestamp metadata
from note content. The summary identifies the selected event with a 12-character
ID preview; `Status:` labels the source-status footer. Arrival counts stay visible. Default terminal colors, bold title,
reverse-video selection. `j`/Down moves older; `k`/Up moves newer; `g` selects
newest feed and clears arrival count. Enter opens the selected root with direct replies.
The direct thread title retains the opened root ID preview and maximum depth 1. Root
metadata labels depth 0, direct replies depth 1 with indented content. Enter within
this direct-only view does not recursively open another level. Escape returns
to feed. `t`/`b` provide alternate open/close keys. Outside the editor, `q` quits.
Ctrl-C and Ctrl-D quit even while editing.

An unmodified left mouse press on visible note body text selects that verified
note. It does not open a thread, author, link or draft, and makes no request.
Metadata, blank cells and the sidebar do not select. Wheel, motion and release
reports are ignored. Keyboard selection stays available. Mouse reports inside
an active editor do not become draft text or confirmation.

Mouse input is bounded and tied to the completed frame where its first byte
arrived. A resize, view change or pending repaint invalidates a fragmented click.
An unfinished report consumes input until `M`/`m` or Escape, Ctrl-G, Ctrl-C/D or a
signal. If `q` is swallowed by a truncated report, press Escape then `q`.
A lone Escape keeps its 50 ms timer. The first following `[` waits at most one
more existing tick to distinguish a delayed mouse prefix from paging. After that
second boundary paging may already have happened, but a following mouse tail
still cannot activate a command. This does not guarantee arbitrary-delay input
recovery. Ordinary standalone bracket paging is unchanged.
SIGINT, SIGTERM and SIGHUP also request shutdown. Handlers register before raw
mode entry. Resize uses the existing 50 ms poll when output drains; full-note reflow adds
work proportional to the accepted note size. Small terminals
show `Small screen` unless a primary source ended or exhausted its retry
budget. The feed then shows `Source ended` or `Retry limit` where space permits.
Other sources can still make progress. The shortcut row shows whole key hints
that fit the current view. At 80 columns the feed uses `t` for replies.
In a direct or nested thread, press `b` or Escape to return before paging
or opening another thread. Author and manual history hints depend on the
configured reads. In the secondary feed, a compact warning keeps
`h next page` visible when the primary history state and gap count fit
alongside it. Source warnings take priority. While editing a reply, `h`
enters text and the paging hint disappears.
A narrow note row shortens the author prefix to keep the whole Unix time
or omits the time. If a secondary source stops, its warning takes priority
over the last primary source URL.
If only the status row fits, it includes `q quit` where space permits. Unresolved coverage keeps its full
warning where it fits. Below 20 columns, `! unresolved` contracts to a distinct
`!` warning marker, separate from selected `>`. A one-row terminal prioritizes
the warning. At least two columns are needed for that marker with the reserved
last-column margin; one-column terminals still accept quit.

Thread navigation repaints without waiting for relay activity.
Selection follows event ID during live updates, including older retained pages.
If store retention removes that ID, selection falls back to the remaining window. Arrival count tracks newly observed
IDs since startup or `g`; skipped intermediate revisions need not count.
Feed and thread summaries show two wrapped text lines. Press `v` for the full
selected note, then `J`/`K` to scroll one wrapped line. Offset stops at the first
or last line. `v`, `b` or Escape returns to summaries before closing a thread.
Identity changes reset the offset; live arrivals preserve it while that ID stays
retained. Resize rewraps content and clamps the visible offset. Warning, status
and selection markers retain their priority in narrow windows. Full text uses
the same control-character escaping as summaries; scrolling creates no relay
request. Full-note indentation shrinks to leave one content cell at two or more
columns when body rows are available. A wide glyph that cannot fit that cell
appears as `?`; warning and small-terminal priorities remain unchanged.
Primary-author metadata includes the current signed profile's `display_name`,
falling back to `name`, after the full public-key prefix and timestamp.
Compact rows omit the name.
Names are untrusted claims, escaped with the same terminal rules as note text;
they grant no routing authority. Stale or invalid profiles cannot replace the
current name. A signed current profile with unreadable JSON clears the old name
and shows `profile metadata unreadable`. This local watch uses the existing
finite profile refreshes; it creates no additional relay request or kind-0 follow.
Other authors still display their public-key prefix.
Bounded startup history uses the explicit history flags below. Thread shows selected root plus up to 49 marked direct replies, verified
through same SDK store. Narrow kind-1 `#e` refresh uses configured sources only,
with existing timeout. Signed relay hints grant no routing authority. Cross-author
replies stay outside author-only feed. Feed arrivals continue while thread open;
`Feed: N new` shows progress. Escape cancels unfinished reply refresh and retires
observer callbacks; accepted historical rows stay retained. EOSE ends finite reply
refresh, so later replies require reopening.

Use `n` on either feed to open nested replies instead. Both views accept a single
root or reply marker for a direct response. The nested view places each reply
after its verified parent and labels the depth. It uses the same finite 50-row
window and shows the root plus at most 49 replies. Missing parents hide their
descendants. Ambiguous and unmarked ancestry stays out of both views. No
additional lookups or permissions come from the thread.

When you open a top-level note, `Missing parent` means a marked reply names
a parent absent from these results. On a full page, `Bounded page` means
the parent may fall outside the window. A mention of a selected reply
alone cannot place a missing branch below it. `Bounded view` means the
50 displayed notes leave out at least one connected reply. Refreshing the
view updates these notices. Coverage can still be incomplete when no notice appears.

History and explicit repair options also work with `--tui`. Paging runs alongside
feed and reply views. Its persistent footer reports pending work, gaps and
the final outcome. Coverage remains unknown.

With `--secondary-author`, press `a` to open that author. Press `b` or Escape
to leave the full note, then the conversation, then the secondary view.
The secondary title shows primary feed progress. Closing the view preserves
the primary page and selection. No secondary profile is requested or borrowed
from the primary author. Reopen explicitly after interruption. Only primary
feeds reconnect automatically when configured.

For loopback `--author` reads, opt in to primary-feed reconnect with `--reconnect-attempts 1`, up to 3.
Default 0 disables reconnect. The same typed interruption policy and lifetime
budget as headless mode apply. Cached rows and selection remain local across
reconnect; replay does not prove gap coverage. A persistent continuity footer
shows unresolved coverage first, then used retries or exhaustion and the latest
reporting source, including in thread view. Each source retains its own budget. Thread refresh remains finite and does not retry automatically.

Untrusted controls, C0/C1, ESC, directional formatting and selected invisible
formatting characters render as literal Unicode escapes. Surrounding text stays
readable. Diagnostics use same escaping. UTF-8 text uses Unicode cell widths;
complex emoji/grapheme layout may differ by terminal. Ghostty visual acceptance
requires separate terminal trial.

Thread lifecycle commands use a 256-entry channel. Terminal reads wait for command
capacity. Author and manual-history commands use a separate bounded 256-entry
channel. Before the first cache frame completes, commands retire local views
and only the latest open view remains deferred. No relay contact occurs before
that frame completes. Afterward, every admitted Open/Close remains ordered. Signals, cache-frame output
and resize polling continue while ordinary input waits. Quit bytes behind waiting
ordinary input become visible as command consumption resumes. Thread callbacks
retain generation checks; updates keep their existing runtime scheduling.

One coalesced SDK snapshot, one pending frame; no render queue or blocking I/O
worker. SDK store limits below still apply. Rendering bounds: 240 columns,
80 rows, first 4096 characters per summary, 256 status characters. Full-note
view caches the accepted selected text and a sparse row index; it rebuilds on
selected ID or width changes. Initial formatting/reflow scales with note size.
Zero-width runs soft-wrap after a bounded scalar count per row, so frame bytes
depend on viewport size rather than note length. No accepted text is discarded. Larger
terminals use upper-left bounded area. Intermediate frames may be skipped;
a partially written frame finishes before replacement. Full output leaves feed
and input polling active. Shutdown cancels reads, awaits both original drivers,
then allows 200 ms for terminal restoration output. Successful restoration
runs once after both drivers settle; Drop handles cancellation or failed
restoration. Saved termios restores even if output fails. Closed/fully blocked
output can prevent restoration escapes from reaching terminal; failed
restoration exits nonzero. Pipe/device stderr writes remain nonblocking, so
saturated stderr may omit diagnostic. Regular-file stderr keeps inherited
append mode and shared offset. No cache writes.

## Retained pages

In either feed, `[` selects the next older retained window of up to 50 notes; `]`
selects a newer window. `g` returns to the newest primary notes. Row ranges count
local retained notes, including same-second ties. Incoming notes preserve a
retained selected ID and older page anchor. A selected ID removed by store
retention falls back to the remaining window. Paging makes no relay requests
and does not prove older history complete. Unresolved coverage stays visible.

The terminal observes up to 65,536 retained notes per selected author. A page key
copies at most 50 rows. Live snapshot updates still process the bounded retained
timeline, so large stores can add update work. JSONL keeps its newest-50 view.

## Export an unsigned reply

Add `--draft-author HEX --draft-out FILE` to the loopback `--tui` command. Use your
public key in lowercase hex and a fresh filename inside a trusted private
directory. Choose a different path for checkpoint output.

Select a top-level note on either feed or a reply in its conversation and press
`c`. Enter one line of up to 256 UTF-8 bytes. Blank text, unsafe terminal
characters and invalid UTF-8 prevent approval. Backspace removes the last character. Arrow and Delete keys are ignored in the editor.
Escape or Ctrl-G cancels. While editing, `q` inserts a letter. Use a terminal
with bracketed paste support. The editor ignores bracketed paste. Unmarked
input is indistinguishable from typing.

Press Enter to review the exact author, time, kind, original root, immediate
parent and text. The quoted escaped copy shows trailing spaces. Enlarge the
terminal if the review does not fit. A changed selection invalidates the draft.
After the entire review appears, press Ctrl-Y separately to save and exit.

After shutdown and successful terminal restoration, Pipsqueak writes a private
JSON line containing `pubkey`, `created_at`, `kind`, `tags` and `content`.
The file requires a filesystem that supports hard links. Existing files are
never replaced. A directory sync or staging cleanup error can leave a visible
draft. Inspect the path before trying again. This command neither signs nor
publishes. A separate host must verify the intent and obtain fresh approval.

## Output

Stdout: flushed JSONL. First record always cache snapshot, before networking:

```json
{"type":"snapshot","phase":"cache","ids":[]}
```

Changed feed IDs produce `snapshot` records with phase `live`. Pipe delivery
adds optional [output-gap metadata](docs/resilience.md#observable-pipe-coalescing)
when a pending producer snapshot was replaced. One selected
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
In author mode, remote source failure remains visible while the client stays live
until stop. Finite home reports partial note outcomes and exits nonzero.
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

For loopback recovery, pair `--history-gaps-out DIR` with `--checkpoint-out FILE`.
[Restore unresolved seconds](docs/restart.md#carry-unresolved-history-across-restarts)
with `--history-gaps-in DIR`, `--checkpoint-in FILE` and the original query.
Restore alone sends no history requests. To [request one missing second](docs/restart.md#request-one-missing-second),
add `--repair-gap SECOND`, `--repair-page-size SIZE`, a configured
`--repair-relay` and fresh request and deadline limits.

With `--tui`, add `--history-manual` to wait for `h` before each finite primary
page. The same complete five-option history grant is required. Busy `h` presses
do not queue later pages. The original total deadline starts after primary live
admission and includes idle time before and between keys. Expiry and request
exhaustion end traversal without another key. Explicit repair remains inside the
same request budget and deadline. Without this flag, startup traversal stays
automatic. Local `[`/`]` navigation never grants a history request. Headless
writers reject manual mode; library callers must use `run_tui` for that mode.
The public runtime entry point determines writer behavior. `run` and
`run_with_commands` keep newest-50 JSONL snapshots and immediate configured
secondary demand even if their parsed config includes the CLI's `--tui` flag.
`run_tui` keeps cached secondary rows and waits for `a`, with its profile watch
active, even when its config omits that routing flag. See `examples/library-tui.rs`.

First configured relay is primary. Live admissions finish before history starts;
live/profile reads keep running while history waits. The same SDK store feeds
retained terminal windows and the newest-50 JSONL view. History does not create a
separate view. No history without five options.
Require since <= until, page size and total requests 1..=1000, deadline
1..=3600000 ms. Each page also uses --timeout-ms. Total budget/deadline cover
primary and repair attempts together. Page size is wire hint; relay may ignore it.

`--repair-relay` authorizes only exact canonical match to distinct configured
non-primary relay. Both URL and SDK route identities must match.
Omit it to disable repair, even with multiple configured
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
| history-end | End traversal-ended/budget/deadline/interrupted/restored/attempted, total requests/request_budget, aggregate counters, counters_complete, primary_pending, unresolved_repairs, complete false. |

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
[output limits](docs/resilience.md#bounded-pipe-output). Headless non-pipe stdout and
injected synchronous writers still require promptly draining writes.

Reusable entry points: Config::parse, load_cache, run, run_tui. Runtime accepts
injected stop future + writer. TUI projects public SDK Timeline.events through
same runtime. Profile reports expose refresh outcome; TUI metadata watches the current primary-author profile locally. Optional secondary view and bounded primary-live reconnect documented in
[resilience contract](docs/resilience.md). Opt-in [restart checkpoints](docs/restart.md) preserve local state. No perf claims.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
cargo test --locked --doc
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps
```

Native terminal checks discover the pinned binary from Cargo JSON after the
final binary build. Custom target directories and explicit native targets work.
See [terminal commands](docs/terminal-checks.md).

Headless harness acquisition has a 15-second absolute deadline, 8192-record and
4 MiB byte budgets, a 256 KiB line cap and the existing three-second read deadline.
Finish has one three-second deadline for stop, terminal record, exit and EOF.
Failures kill and reap the owned child within a separate three-second cleanup
bound. These harness limits do not change product history deadlines.

Native CI pins Rust + checkout action, grants contents read only. Tests use
loopback relays, process stdin/stdout, public signed fixture. Disposable signing keys generated by nostr test library. No real keys or public
relay contact. Tests cover cache-first flushing, duplicate IDs, tampered cache
and live events, exact selectors, concurrent source progress, refresh endings,
redirect refusal, stop with stdin still open, EOF during active connection. History tests cover changing relay caps, same-second
ties, missing note recovery with explicit repair, disabled repair without consent,
request budget, total deadline, timeout, malformed input, store refusal, concurrent
live/profile progress, stop/EOF with outstanding history, exact pending bounds,
CLI validation and connection retirement.
Redirect checks identify the operation that received HTTP 302. A fresh finite
operation must fail specifically on 302 within its unchanged 1000 ms budget;
a different operation waiting in transport cooldown is not redirect proof.

Fixture: published [NIP-13 mined note](https://github.com/nostr-protocol/nips/blob/master/13.md#example-mined-note).

[Independent PTY checks, replay commands and Ghostty capture](docs/terminal-checks.md).

Terminal regressions cover cache-before-network gate, live text after EOSE while
profile pending, stable navigation/resize, signed hostile content sanitization,
slow output cancellation and CLI refusal. SDK replay retains headless suite and
runs terminal projection tests; external PTY/Ghostty trials remain separate.
First slice does not finish issue #10.

See [development and SDK replay](AGENTS.md#sdk-replay).

## Measurement evidence

[Live timeline costs at the delivered SDK pin](docs/live-cost-replay.md) covers release, verification and slow-reader observations.

[Conditional 512-event SDK comparison and Rust-only warm-read pilot](docs/live-timeline-evidence.md).
Raw sample arithmetic, tracked charts and limits; external SDK adapters, separate from CLI behavior.

[Output-pause recovery and work evidence](docs/timeline-recovery.md) covers separate
SDK adapter diagnostics and narrow historical E1 cached-page observations.

Release policy, candidate workflow and publication setup: [Releases](docs/RELEASING.md).

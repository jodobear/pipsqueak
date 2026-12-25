# Architecture and Rust hosts

## Current implementation

CLI and TUI share [`src/lib.rs`](../src/lib.rs). Terminal decisions, Unix files and signals remain
coupled to the library. This is not yet a portable core or Android API.

For author sessions, use `Config::parse`, `load_cache(&config)`, then the entry point with that
config/store. `load_cache` owns [checkpoint preflight](restart.md); independently injected
checkpoint stores are unsupported.

| Entry point | Host contract |
|---|---|
| `run` | Promptly draining synchronous JSONL writer plus stop future. Newest-50 snapshots and immediate configured secondary, even with parsed `--tui`. |
| `run_with_commands` | Same, plus one close-secondary receiver. `send(())` closes the child; dropping its sender neither closes nor stops. |
| `run_stdout` | Linux [bounded pipe adapter](resilience.md#bounded-pipe-output). |
| `run_tui` | Terminal stdin/stdout. Configured secondary waits for `a`, even without parsed `--tui`. Manual history requires this route. Finite Home without explicit `--tui` refuses before setup. |

A blocked synchronous `Write`/flush cannot be interrupted by stop. Closing a child preserves primary
progress; stopping retires the session. [Library TUI example](../examples/library-tui.rs).

## Intended ownership

| Owner | Responsibility |
|---|---|
| Applecider | Verification, protocol, ordering, store, relay pool and reusable coordination |
| Pipsqueak core | Grants, feed/view policy, requests, typed outcomes and cancellation |
| UI | Input, focus, viewport, layout and rendered strings |
| CLI/platform | Flags, JSONL/output pressure, runtime, transport, files and lifecycle |

Use public SDK APIs. Move shared coordination upstream when another caller needs it; add host
adapters for concrete dependencies.

## Incremental extraction

Extract only what the next [product outcome](PRODUCT.md#delivery-priorities) needs; keep CLI/TUI
working. A separate crate can wait.

1. Feed: typed inputs use the same pre-contact checks; ordered rows/arrivals are independent of rendering.
2. Explore: terminal-free open/close tests preserve IDs, primary progress and retirement. UI tests preserve selection and position.
3. Recover: return source outcomes/gaps as data; failed refresh keeps prior rows. Preserve [output/stop](resilience.md) and [paging](terminal.md#retained-pages).
4. Sign/write: test identity cancellation and durable draft revisions without a terminal before UI integration.

### Shared interface

Typed commands/results exclude key codes, colors, terminal dimensions and JSONL. Express grants as
session capabilities, never terminal presence. Keyboard and mouse share semantics only for
equivalent actions. Selection, focus and activation remain distinct.

### Lifetimes and state

Share compatible SDK demand and verified storage, not view selection. Reject old callbacks even
after A→B→A. Preserve retained ID/usable row; expose [eviction
fallback](home.md#explicit-author-view). Define capacity, lag, cancellation and joins for new
channels. Coalesced snapshots are not an audit log; empty and partial differ.

## Identities and external signers

Proposed. Feed owner, selected author and signing identity are independent. [Unsigned
export](terminal.md#export-an-unsigned-reply) grants no signer/delivery access.

Evaluate pinned `AccountSession` and `event::sign_with`; start with one external signer, preferably
[NIP-46](https://github.com/nostr-protocol/nips/blob/master/46.md). Approve signer destinations
separately. Match returned user key to the chosen identity, not the signer's transport key. Never
import private signing keys or store credentials in Library/logs.

| Signer transition | Required action |
|---|---|
| Request | Bind exact event/author/draft revision/session generation |
| Response | Verify signature, ID and every reviewed field; timeout/refusal never advances draft |
| Edit/switch/disconnect | Invalidate approval, including switch-back; switch retires identity work/clears private views |
| Unsaved draft on switch | Offer Stay/Discard until saving exists; then Save under original profile. Never move drafts implicitly. |
| Reconnect | New session; preserve unsigned text/read access |
| Publish | Separate approved destinations; cancellation cannot retract sent events |

## Drafts and scheduled publishing

Proposed. Core owns revisions/review; host owns [storage](STORAGE.md). Drafts need no signer, event
timestamp or relay. Preview is local; never sign rendered terminal text.

Schedule only after immediate publication works. Bind exact revision, identity, destinations and
time. Initially require a running app. Recheck grants at dispatch; pause after changes/access loss,
require fresh authorization after restart and never silently catch up missed sends. Uncertain
delivery requires review before retry. Reuse pinned SDK recovery/delivery support where it fits; one
owner per send.

## Later reader workflows

Library storage, recipes and media follow [storage rules](STORAGE.md) and
[design](VISUAL_DESIGN.md). Private messages require separate grants and established cryptographic
libraries. Dictation belongs to the host; cancel on close/suspension, reject late results, validate
as typed text, retain no audio in logs/Library/event storage.

## Deferred platforms

Android/web are unscheduled. First demonstrate a workflow builds without terminal dependencies.
Android trial: one native screen with provisional Rust binding, permitted cached fixture, controlled
arrival, replies/return, stop and suspension with late callbacks rejected. Web must choose browser
Rust versus hosted core, then validate transport, storage, workers and lifecycle. No support claim
without target-specific functional/responsiveness evidence.

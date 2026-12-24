# Pipsqueak architecture

## Current implementation

The original observation used app revision `29b2c0e0ed7b92c235803bc99751d33b1b4b8da7`. Current mode extensions are described below.

Native library and CLI share an internal [runtime](../src/lib.rs). [TUI](../src/tui.rs) projects verified SDK timelines through that runtime. Separate modules handle history, gaps, threads, composition and retained pages. The finite [follow-list preview](follows.md) uses a separate kind-3 request path and structured JSONL output. It shares source policy and SDK verification, but starts no followed-note demand. The [finite home page](home.md) reuses bounded list resolution before one finite kind-1 request per authorized source. Both phases share the original deadline. Machine home stays finite. Live home starts with that selection and reuses the existing runtime. Initial note transport stays inert until all local SDK leases are observed before the original deadline; after admission, live interest continues until explicit stop, source failure or accepted membership replacement.

Explicit live-home `r` uses [a staged replacement](../src/refresh.rs). It resolves a complete verified list, prepares note reads behind inert transport and commits only eligible membership. Old callbacks stop at membership commit. Old transport retirement can overlap the replacement; another refresh waits for its join. The list resolver joins before staging begins. An empty accepted list starts no note transport. Failed attempts preserve the current list, rows and scope; source and cleanup failures remain visible. Finite home and preview do not become live or refresh automatically.

Wide feeds separate navigation from reading without changing demand. Bounded mouse input maps a completed frame to a verified selected note; selection alone grants no activation or contact. The explicit live-home [author view](home.md#explicit-author-view) uses [its own session](../src/author.rs) and a bounded connection to the first configured source. Primary work continues. Returning retires author work and restores retained home context where possible; eviction has a visible fallback. This view does not change membership or add history or automatic reconnect.

The separate [offline loader](../src/offline.rs) accepts typed local options, validates an opened immutable fixture generation with the SDK path loader and rechecks file identity before presentation. It uses local paging and terminal projection without constructing a network Config, SDK owner, relay pool or persistence writer. The reader supports one saved author only; metadata cannot authorize a route or establish fresh coverage.

Applecider owns event verification, store ordering and network primitives. Runtime coordinates SDK/store and relay-pool lifetimes. Existing contracts cover cache-first output, interruption, unresolved history, cancellation and stale-view callbacks.

Reusable app interface remains incomplete. Config construction uses CLI arguments. Interactive command/update interfaces remain private. Terminal view mixes app state with layout/editor state. Native filesystem, socket and terminal dependencies remain coupled to library compilation. Native tests establish no Android or browser support.

## Intended ownership

| Module | Owns |
|---|---|
| Applecider library/SDK | Protocol rules, verification, canonical storage/order and reusable coordination |
| Pipsqueak core | Feed selection policy, view sessions, conversations, history intent, structured state/outcomes and demand lifetimes |
| Platform adapter | Runtime/transport and persistence integration, host lifecycle and future signer integration |
| UI | Focus, navigation, layout, scrolling, rendering, keyboard/mouse input, future touch adapters and presentation |

Use existing SDK interfaces directly where they suffice. Core should hide repeated client workflow complexity behind a small interface. A wrapper that merely renames SDK calls adds little value.

## Shared interface

Proposed capabilities, not frozen Rust signatures:

- Construct validated session options without CLI argument strings.
- Open/change an explicitly scoped feed or conversation.
- Request bounded history and observe structured outcomes.
- Observe current ordered rows and per-source progress.
- Release one view; stop whole session separately.
- Supply supported platform adapters where implementation genuinely differs.

No key codes, terminal dimensions, color names or terminal-formatted strings in shared commands/state. Keep JSONL serialization in its output adapter. Structured status must retain uncertainty; UI chooses wording.

Replace implicit terminal-presence decisions with explicit session capabilities when extracting affected behavior. Preserve existing headless/TUI differences until acceptance defines intentional changes.

## Lifetimes and state

One shared session should reuse SDK storage and compatible demand. Closing a view retires its own work and excludes late callbacks. Already accepted shared events can remain legitimate. Selection uses stable event IDs; each UI owns viewport position, focus and scroll offsets.

Share event data and workflow semantics; keep each window's navigation state separate. Shared core must not require every open UI to select the same event. Use per-view handles or equivalent ownership only when actual consumers need them.

Core reports retained data, gaps and source outcomes. It never equates EOSE, a bounded page or reconnect with complete history. Coalesced latest-state updates need explicit semantics; an event audit stream is a separate contract.

Define queue limits, cancellation, lag and shutdown behavior when adding any new command/update channel. Preserve existing slow-output and cleanup acceptance.

## Platform strategy

Feed definitions distinguish following, latest, configured relay/global and discovery. Treat ranking sources and refresh policy as explicit app decisions. Keep trend windows, provenance and partial results observable. Reusable ranking/list rules belong upstream only when concrete callers need them.

Composition is an app workflow; established SDK/library operations own event construction and signing integration. Hosts control account access and destination approval. Delivery outcomes must preserve accepted/rejected/unknown distinctions. DMs need reviewed protocol/library support, scoped access and separate acceptance before support claims. Do not design new cryptography.

Theme roles, hit testing, focus and mouse/keyboard mappings belong in UI. Mouse and keyboard invoke the same semantic actions. Terminal images/animation/playback require capability-specific adapters and text/link fallbacks. Media fetches have separate source policy and resource limits; no network request follows merely from rendering a URL. Do not create a generic media/plugin framework before implementing a concrete workflow.

Keep current repo initially. Isolate terminal dependencies before promoting core to a separate crate. Do not freeze a framework interface before another UI exercises it.

Android requires actual target builds and a small host integration trial. Browser design must choose browser-executed Rust or a server-hosted core, then establish transport, storage, runtime and network-policy limits. Shared source does not imply identical platform capabilities.

Host suspension differs from closing a view. Adapters must expose real lifecycle constraints. Platform support requires target-specific functional and responsiveness evidence.

## Incremental extraction

For each extraction, preserve the current accepted workflows:

1. Record final behavior baseline and unsupported cases.
2. Add typed config; keep CLI parsing as its adapter.
3. Extract app commands/state needed by actual workflows.
4. Isolate native terminal/file integration where required.
5. Validate another UI with cached feed, live update, thread open/close and stop.

Keep each step independently usable. Move callers and preserve their acceptance together. SDK changes and UI redesign remain separate review questions.

No generic plugin registry, universal navigation model, blanket trait layer or cross-platform support claim in this extraction.

See [product direction](PRODUCT.md) and [output/lifecycle contract](resilience.md). Detailed TUI UX remains separate design work.

# Pipsqueak architecture

Follow the [reader priorities](PRODUCT.md#delivery-priorities). Keep the
CLI and TUI running while moving workflow decisions out of terminal code.
Use each reader task to test one boundary. A separate core crate can wait.

## Intended ownership

| Owner | Responsibility |
|---|---|
| Applecider SDK | Verification, event storage and ordering, protocol rules, relay pool and reusable coordination |
| Pipsqueak core | Feed policy, active views, conversation and history requests, ordered results, failures and cancellation |
| TUI | Keys, mouse, focus, viewport, scroll offsets, layout and rendering |
| CLI | Parse flags, read stdin, write JSONL, handle output pressure, diagnostics and exit status |
| Platform | Runtime setup, files, network transport, signals and lifecycle |

Use SDK interfaces directly where they suffice. Move repeated SDK coordination
upstream when another caller needs it. Add an adapter when a concrete host
dependency calls for one.

## Current implementation

The CLI and [TUI](../src/tui.rs) share a [Rust runtime](../src/lib.rs).
`Config::parse` consumes arguments. `run` and `run_with_commands` require a
synchronous writer that drains promptly. The latter adds one close-secondary
signal. Interactive decisions still live in terminal state. Unix file and
terminal dependencies still compile into the library.

For an author session, call `Config::parse`, `load_cache(&config)`, then the
entry point with that config and store. `load_cache` owns checkpoint startup
validation; independently injected checkpoint stores are unsupported. See
[restart preflight and save failures](restart.md).

| Entry point | Host contract |
|---|---|
| `run` | Synchronous JSONL writer; newest-50 author snapshots and immediate configured secondary demand, even if parsed options include `--tui`. Supply a promptly draining writer and stop future. |
| `run_with_commands` | Same writer contract, plus one `oneshot::Receiver<()>` to close the secondary. `send(())` requests close; sender drop alone neither closes it nor stops the session. |
| `run_stdout` | Linux CLI output adapter with [bounded pipe behavior](resilience.md#bounded-pipe-output). |
| `run_tui` | Terminal stdin/stdout required. Cached configured secondary waits for `a`, with its profile watch active, even when config omits `--tui`. Manual history needs this entry point. |

Closing a secondary does not stop primary work. The stop future retires the
whole session. A blocking synchronous write cannot be interrupted by that future.
The [TUI integration example](../examples/library-tui.rs) demonstrates the
routing distinction; it is not a platform-independent core.

| Path | Contract to preserve |
|---|---|
| [Author](resilience.md) | Verified cache first where allowed. Preserve bounded output, interruption, unresolved gaps and [restart rules](restart.md). |
| [Follow-list preview](follows.md) | Finite kind-3 resolution. No requests for followed notes. |
| [Home](home.md) | Resolve membership before note demand. Machine output stays finite. Live home admits note work only after observing all local leases within the original deadline. |
| [Refresh](../src/refresh.rs) | Stage replacement with transport inactive. Reject old callbacks at commit. Preserve the active feed on failure. Wait for retirement before another refresh. |
| [Home author](home.md#explicit-author-view) | Explicit action opens a bounded [session](../src/author.rs) on the first configured source. Home keeps progressing. |
| [Offline](offline.md) | The [loader](../src/offline.rs) checks a trusted immutable generation and file identity. No network session or persistence writer. |

## Incremental extraction

Start now inside the [reader tasks](PRODUCT.md#delivery-priorities). Extract
the decision a feature needs before adding another caller for it. Keep a
working caller in each change. Leave unrelated code in place.

1. **Read a feed.** Separate ordered rows and arrival state from their
   rendering. When extracting session setup, start with one selected
   author. Accept typed inputs and route CLI flags through the same checks.
   Compare accepted and rejected selectors, sources and persistence options
   before contact.
2. **Explore and return.** Drive conversation open, close and stop from a
   Rust test without a terminal. On the same fixtures compare ordered IDs,
   primary progress and cleanup. Test selection and row restoration in the TUI.
3. **Recover.** Return per-source outcomes and gaps as data. Check that a
   failed refresh leaves prior rows usable. Let the TUI choose warning text
   and available actions. Preserve the CLI's per-mode records and shutdown.
4. **Sign.** Test the selected identity and cancellation with a test signer
   before wiring the connection check into the TUI. When adding signing,
   verify exact intent and reject late results after an identity switch.
5. **Write.** Exercise a draft through save, restart and reopen without a
   terminal, network or signer. Drive the same operations from the editor.
   Keep cursor movement, key handling and line wrapping in the TUI.

Move terminal setup, signals, Unix files and output behind their callers
as those dependencies get in the way. Keep the headless suite runnable
throughout. Verify [slow output](resilience.md#bounded-pipe-output),
the headless author feed's newest 50, [retained pages](terminal.md#retained-pages)
and [terminal checks](terminal-checks.md) after relevant changes.

## Shared interface

Pass typed requests and results across this boundary. Keep key codes, color,
terminal dimensions, formatted strings and JSONL outside it. Avoid freezing
public signatures while the workflows change. Express allowed actions as
session capabilities. Never infer permissions from the presence of a terminal.
Keyboard and mouse use the same action when they express the same intent.

For example, Enter in a feed requests direct replies for a verified event ID.
The core checks the session grant, opens a bounded conversation and returns
rows, missing context and source outcomes. The TUI chooses indentation and
how Back works. Closing the conversation retires only its demand. Stopping
the session retires all owned work. No new CLI command or permission follows.

## Lifetimes and state

Share compatible SDK demand and verified events. Each view keeps its own
selection by event ID. The TUI tracks the visible row separately. On return,
restore the retained selection and usable position. Report eviction and
apply the [defined fallback](home.md#explicit-author-view). Reject late
callbacks from closed views, including after reopening the same author.

Distinguish partial results from empty results. EOSE, a bounded page or a
reconnect cannot establish complete history. For any new update channel,
define capacity, cancellation, lag and shutdown. Coalesced snapshots can
skip intermediate revisions. They cannot provide an event audit log.

## Identities and external signers

Planned after the reader baseline. Keep the feed owner, the author of
the selected note and the active identity independent. Opening someone's
feed never changes who will sign. The current [unsigned export](terminal.md#export-an-unsigned-reply)
ends at a file. It grants no signer or relay access.

| Owner | Decision |
|---|---|
| TUI | Show the active identity, signer, reply target and exact text. Collect separate approval for signing and delivery. |
| Core | Own the active [local profile](STORAGE.md#local-profiles), expected author, draft revision, pending request and approved destinations. |
| Platform | Connect the chosen external signer. Keep its session credentials out of the Library, logs and UI. Never import the user's private signing key. |
| Applecider | Reuse public APIs for event construction, verification and delivery. Check signer transport support separately. |

At the [current pin](https://github.com/jodobear/rustic-applesauce/blob/5113dc914dfa5c5e1181ebd6e5bb910323332387/README.md#current-api),
evaluate `AccountSession` and `event::sign_with` before adding abstractions.
The first signer check needs only session state. Add persistent profiles
when a workflow needs local storage.

On switch, retire identity-specific work, clear private views and
invalidate pending approvals. Match callbacks to the original session and
request, even when switching from A to B and back to A. Never transfer
drafts or grants. Disconnecting a signer invalidates pending requests and
approvals for that connection. Keep the unsigned draft and read access.
Reconnecting the same signer starts a new session.

Evaluate [NIP-46](https://github.com/nostr-protocol/nips/blob/master/46.md)
first for remote signing. Approve signer relay contact separately from
feed reads. After connecting, compare the returned user public key with
the selected identity. The signer's transport key can differ. Start with
one supported integration and no signer traffic in Offline mode.

Bind approval to the exact unsigned event and author. Verify the returned
signature, event ID and all reviewed fields before offering publication.
Edits require fresh review. A timeout, refusal or mismatched response
cannot advance the draft. Publish only the verified event to explicitly
approved destinations. Track each outcome independently. Local cancellation
cannot retract an event already sent.

## Drafts and scheduled publishing

The core owns draft identity, revision, save state and review. The host
provides [local storage](STORAGE.md#drafts). A draft needs no event timestamp,
signer or relay. Keep writing independent of live feed sessions and the
immutable offline fixture reader. Markdown preview reads a revision locally.
Never sign rendered terminal text.

Add scheduling after immediate publishing works. Pipsqueak owns time,
destination, approval and missed-send policy. Reuse public SDK support for
durable work, recovery and delivery when available. Verify it at the pin
before choosing storage. Keep one owner for each pending send.

Start with a running app. Test with a controlled clock. At the due time, check the
approved revision, identity, destinations and live grants again. Pause on
change or loss of access. Require fresh authorization after restart. Never
silently catch up missed posts. Test cancellation before dispatch and
interruption after dispatch separately. An unknown outcome needs review
before another attempt.

## Later reader workflows

- **Library.** The core owns save intent and availability. Keep SQLite handles
  and media paths in the [storage adapter](STORAGE.md#database-choice).
  Local relays and Blossom speak their protocols independently of the app database.
- **Recipes.** Apply versioned filters to available rows in the current
  profile. Resolve relative times on open. Reject unsupported fields visibly.
  Store optional layout separately. Exclude executable commands, credentials
  and grants. Keep ranking sources and refresh policy explicit.
- **Private messages.** Require reviewed SDK support and separate permissions.
  Keep cryptography in established libraries.
- **Dictation.** The host owns microphone access, capture and transcription.
  Bind results to the original draft and target. Cancel on close or suspension.
  Ignore late results and validate text as typed input. Keep audio out of logs,
  the Library and event storage. Limit speech dependencies to enabled hosts.
- **Media.** Rendering a URL makes no request. Enforce separate source grants
  and resource limits. Keep text and link fallbacks in the UI.

## Deferred platforms

Revisit only after the [reader baseline](PRODUCT.md#delivery-priorities).
First verify that the selected workflow builds without terminal dependencies.
No mobile bindings, Android UI or browser runtime work is scheduled.

For a future Android trial, use one native screen and a small provisional
Rust binding. On a device or emulator, render a permitted cached fixture,
receive a controlled live arrival, open replies, return to the selected
note and stop. Test suspension separately from close. Reject late callbacks.

For web, compare browser-executed Rust with a server-hosted core. Validate
transport, storage and lifecycle constraints on the chosen host. Require
target-specific functional and responsiveness evidence before claiming support.

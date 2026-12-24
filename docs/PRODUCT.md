# Pipsqueak product direction

## Vision

Build an offline-first Nostr client around a terminal reader. Keep reading
when a relay stalls, explore a conversation and come back to the same
note. Show what arrived, what failed and what remains unknown.

Let people write private drafts offline and decide later whether to publish.
Keep the headless CLI useful for scripts.

Pipsqueak is the first consumer of the Applecider Rust library and SDK.
Use real workflows to improve the SDK and turn proven paths into runnable
examples.

## Delivery priorities

The [current reader](terminal.md#terminal-feed) supports live feeds, author
views, replies and explicit Home refresh. Start with the first missing
behavior below. Keep existing controls and mode limits until a change
explicitly replaces them.

[Decouple as we build](ARCHITECTURE.md#incremental-extraction). Ship each
reader improvement with the smallest useful Rust boundary. Keep the CLI
and TUI working throughout. No full core rewrite or Android work precedes
the next reader feature.

### Terminal reader

These rows are acceptance targets, including behavior already implemented.
Compare the existing checks with each row; deliver only missing behavior or
presentation improvements.

| Reader action | Visible result | Failure and cleanup to test |
|---|---|---|
| 1. Read an older Home note during arrivals | [Read](VISUAL_DESIGN.md#reader-baseline) shows new notes beside the feed name. The selected note stays in place until an explicit jump. | On eviction, explain the fallback. Quit during arrivals and restore the terminal. |
| 2. Open an author, read replies and return | Back restores the retained Home note and usable row after resize. | Show unavailable replies. Close only the child view, ignore late results and keep Home moving. |
| 3. Refresh Home while reading | Show the list refresh separately from arrivals. Offer retry once eligible. | Fail one refresh. Keep prior rows and source warnings. Retire the failed attempt before retry. |

These three tasks define the **reader baseline**. Check them together in a
real terminal at wide and narrow sizes, with keyboard and mouse selection.
Preserve [CLI behavior](cli.md#output). Use the [existing checks](terminal-checks.md)
and [Home cases](home.md) to find gaps before writing new code.

### 4. External signers and identities

Keep account-free reading. Add [identity controls](VISUAL_DESIGN.md#identities-and-signing)
only where needed. The existing [unsigned export](terminal.md#export-an-unsigned-reply)
stays separate. Exercise [signing](ARCHITECTURE.md#identities-and-external-signers)
with controlled fixtures before public use.

| Action | Visible result | Failure and cleanup to test |
|---|---|---|
| 4a. Connect an external signer for a chosen public key | Confirm the account and disconnect while continuing to read. | Refuse a mismatched key. Cancel or time out without leaving a pending connection. |
| 4b. Switch identities | Add another public key without a signer. Show which identity is active without changing the author being read. | Invalid input leaves the prior identity intact. Switching retires old approvals and makes no new request. |
| 4c. Sign one reviewed reply | Inspect the verified event, author and ID. Nothing is published. | Preserve the draft on denial. Ignore old approvals after disconnect or switch. |

### 5. Offline writer

The [writer](VISUAL_DESIGN.md#offline-writer) works from a fresh local
profile without an identity, signer or relay. Keep private drafts separate
from copies of other people's notes. Start with plain text.

| Action | Visible result | Failure and cleanup to test |
|---|---|---|
| 5a. Write and resume a draft | Compose multiline text, save locally, quit and reopen the same text after restart. | On a failed save keep edits in the buffer and the last saved revision on disk. Make zero network requests. |
| 5b. Manage drafts | Find several drafts by first line and edit time. Resume at the saved cursor, rename or discard one. | Cancel discard without losing text. Switching profiles never exposes another writer's drafts. |
| 5c. Recover interrupted work | Autosave locally and show the last successful save. Recover after a crash. | Interrupt a write. Reopen a complete revision. A late save cannot overwrite newer text or revive a discarded draft. |

### After the writer

Each action below can ship separately. Reading never grants permission to
save, sign or publish. Public reads still forbid persistence.

| Action | Visible result | Failure and cleanup to test |
|---|---|---|
| 6. Publish one reviewed post | Choose a draft, confirm the author, sign and separately approve one relay. Show accepted, rejected or unknown. | On timeout stop waiting, keep the draft and never resend automatically. |
| 7. [Keep a note offline](VISUAL_DESIGN.md#keep-and-revisit) | Reopen permitted text after restart with all services stopped. | Interrupted saves never show as ready. Removal needs no network. |
| 8. Bookmark a note | Find and remove the reference independently. | Show missing text without looking it up. Removing a bookmark leaves saved text intact. |
| 9. Highlight a passage | Reopen the excerpt in context after reflow. | Preserve it after eviction. Cancel a selection without saving it. |
| 10. [Write Markdown and preview](VISUAL_DESIGN.md#markdown-and-preview) | Toggle a local preview and return to the same edit position. | Preserve source on rendering failure. Fetch nothing. |
| 11. [Schedule a post](VISUAL_DESIGN.md#scheduled-posts) | Approve an exact post, time and destination. Inspect or cancel pending work. | Test restart, missed time and an uncertain relay result. Never send an unapproved revision or retry blindly. |

## How to deliver a change

Follow [incremental delivery](https://github.com/jodobear/rustic-applesauce/blob/master/docs/PRODUCT.md#incremental-delivery).
The rows above describe outcomes. Split any row further if a smaller change
would help a reader on its own.

1. Reproduce the current behavior. Define an independent executable check
   for the caller, visible result, failure and work that must stop.
2. Implement one path through the TUI. Use public SDK interfaces for
   protocol work. Keep local writing independent of network sessions. Extract
   only the [Rust boundary](ARCHITECTURE.md#incremental-extraction) it needs.
   A presentation change can use existing behavior directly.
3. Exercise the path alongside existing workflows. Check the actual terminal
   and run the affected [checks](checks.md#checks). Each merge must leave
   a usable path. Switch callers and retire replaced code together.
4. Update the current contract and [design reference](VISUAL_DESIGN.md).
   Document intentional differences and migration in the same change.
   Review optimization separately against a measured baseline.

## Later workflows

These candidates have no fixed order. After the reader baseline, use the
same delivery rules for [Details](VISUAL_DESIGN.md#reader-with-optional-detail),
Scan, key presets and theme settings. Improve the default UI in every step.

- **Find and organize.** Add local filters, search and [recipes](VISUAL_DESIGN.md#recipes)
  before shared queries. Following, Latest and global feeds use chosen sources.
  A 24-hour trending view needs ranking rules and visible gaps.
- **Choose sources.** Support [local relays and Blossom](STORAGE.md#sources)
  independently. Keep saved items usable with both stopped. Never silently
  fall back to public services.
- **Participate.** Consider reactions, emoji and DMs separately. Define account, moderation, audience, signing
  and privacy rules for each, including notifications. [Dictation](VISUAL_DESIGN.md#dictation)
  produces editable text. Audio attachments require a separate decision.
- **Browse media.** Start with images, alt text and links. Add GIFs and video
  where supported. Require explicit media access and separate download choices.

## Platforms and ownership

Keep one product and one repository for now. Applecider owns protocol rules
and reusable coordination. Pipsqueak owns reader workflows and presentation.
The CLI automates client tasks. Kili owns general Nostr command tooling.

**Android and web are deferred.** Define shared Rust boundaries through
CLI and TUI work now. Reconsider an [Android trial](ARCHITECTURE.md#deferred-platforms)
only after the reader baseline holds and a terminal-independent workflow
exists. Meeting those conditions does not schedule a port.

## SDK examples

Extract one proven workflow at a time. Use public SDK interfaces, declare
inputs and network scope, show partial results and stop owned work. Keep
synthetic fixtures separate from user data. Compile each example outside
Pipsqueak against its documented SDK revision and replay after relevant changes.

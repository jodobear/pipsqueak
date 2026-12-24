# Local drafts, offline Library and personal servers

Proposed storage design. No writable Library or draft database ships today.
The current offline reader opens prepared immutable fixtures only.

Follow the [roadmap](PRODUCT.md#delivery-priorities). The first signer
check needs no database. Start native storage with the offline writer.
Use one SQLite database per local profile. Add Library tables as saved
reading features ship. Keep downloaded media in private files.

Support an existing local Nostr relay and a Blossom server independently.
The reader must open saved notes with both services stopped.

Today [loopback reads](usage.md#loopback-reads) accept explicit local relay addresses.
[Checkpoints](restart.md) support limited restart. The [offline reader](offline.md)
opens a prepared, immutable single-author fixture. [Public reads](usage.md#public-reads)
start empty and prohibit persistence. A writable Library, public saves, LAN
connections and Blossom require new behavior and acceptance.

## Local profiles

Offer a device-local profile without login. Give it a stable ID on first
save. Keep [named identities](ARCHITECTURE.md#identities-and-external-signers)
separate. A display name or the author being read cannot select a database.
Switching never moves data. Disconnecting a signer preserves local work.

## Drafts

Store a stable draft ID, revision, source text and modified time. Add
optional titles and cursor positions as the [writer](VISUAL_DESIGN.md#offline-writer)
needs them. Keep Markdown source intact. Rebuild previews locally.

Commit each save atomically. Show Saved only after commit. Scope writes
to the original profile, draft and expected revision. Reject stale writes
after a newer save or discard. On failure retain the last committed revision
and leave the unsaved text available for retry.

Keep drafts private to their profile. Opening a draft grants no permission
to sign or send. [Scheduled work](ARCHITECTURE.md#drafts-and-scheduled-publishing)
references the exact approved revision. Never resolve it to the latest text.

## What goes where

| Owner | Contents | Lifetime |
|---|---|---|
| Writer | Draft source and editing state | Survive restart until explicit discard. |
| Pipsqueak Library | Bookmark IDs, excerpts and ranges, chosen note copies, save times, attachment references, transfer state and named recipes | Survive restart and cache eviction. Each action has its own removal. |
| Device files | Verified media bytes keyed by digest within a profile | Remove only after the last saved reference goes away. Distinguish disposable previews from saved files. |
| Applecider | Verified event ordering, replacement history, source observations and gaps | Keep current store semantics. A future durable backend belongs in the SDK. |
| Local relay | Events served by the user's relay | The relay controls retention. Read and publish targets are separate. |
| Blossom server | Media objects addressed by hash | A remote copy can disappear. Only checked local bytes count as available offline. |

Save a self-contained copy of the selected verified note with its event ID,
author, timestamp and save time. Do not require a live store row to reopen it.
A bookmark alone stores a reference. A highlight retains the selected text,
source ID and original range. Neither implies saving the whole note.
Keep these private by default. Optional [bookmark exchange](https://github.com/nostr-protocol/nips/blob/master/51.md)
and [published highlights](https://github.com/nostr-protocol/nips/blob/master/84.md)
need separate review and explicit actions.

Store [recipes](VISUAL_DESIGN.md#recipes) as named, versioned filter data
within a profile. Reopening one evaluates current rows. Keep layout hints
optional so a CLI can use the same rule. A recipe cannot grant access.

## Sources

Give **Library** and **Sources** distinct jobs. Library shows what is on this
device. Sources shows the named endpoints, their roles, last result and
what an action will disclose. Opening either screen makes no request.

| Choice | Allowed work | On failure |
|---|---|---|
| Offline | Read local data only. No DNS, loopback, LAN, background retries or media requests. | Show saved time, gaps and missing files. |
| Local only | Contact only explicitly chosen local services for their allowed roles. A relay can work without Blossom and vice versa. | Keep saved content readable. Offer a targeted retry. Never fall back to public hosts. |
| Selected sources | Show and approve the exact event and media destinations independently. | Report partial results per destination. Preserve the previous usable view. |

These choices govern the client's own traffic. A local server may contact
other systems. Distinguish this device, a LAN host and a remote service.
Never infer permission from a saved address, event hint or server list.
Changing to Offline retires active work and rejects late results.

**Relay.** Add a named endpoint, choose a read scope and explicitly test it.
Open its feed or include it in an approved source set. Distinguish unreachable,
refused, empty and incomplete. [NIP-11](https://github.com/nostr-protocol/nips/blob/master/11.md)
metadata is optional. [NIP-01](https://github.com/nostr-protocol/nips/blob/master/01.md)
EOSE ends one stored response, without proving complete history. A local relay
feed needs evidence from that relay. A shared cache hit alone cannot establish it.

**Blossom.** Try the verified device copy first. For a missing attachment,
offer a named server and size if known. Use [BUD-01](https://github.com/hzrd149/blossom/blob/master/buds/01.md)
retrieval when an expected SHA-256 digest is available. Bound the transfer,
check the digest and reject unapproved redirects. A URL alone cannot establish
content identity. Treat [server lists](https://github.com/hzrd149/blossom/blob/master/buds/03.md)
as suggestions. Later, separate [upload](https://github.com/hzrd149/blossom/blob/master/buds/02.md),
[server deletion](https://github.com/hzrd149/blossom/blob/master/buds/12.md)
and publishing a note. Removing a device copy never deletes server data.

## Database choice

| Candidate | Fit | Decision |
|---|---|---|
| [SQLite](https://www.sqlite.org/whentouse.html) | Transactional records, joins, indexes, optional [FTS5](https://www.sqlite.org/fts5.html) | Native default. Evaluate [rusqlite](https://docs.rs/rusqlite/) packaging separately. |
| [redb](https://github.com/cberner/redb) | Pure Rust transactional key-value store | Later Library benchmark. Include secondary indexes and search maintained by the app. |
| [nostrdb](https://github.com/damus-io/nostrdb) | Embedded Nostr event queries over LMDB | Later SDK event benchmark. Check semantics, native build, license and API stability. |

Use separate tables for separate lifetimes. One [SQLite writer](https://www.sqlite.org/lang_transaction.html)
at a time means short transactions off the UI thread. Keep search indexes
rebuildable. Never index private excerpts in a shared event cache.
Test the default journal first. Consider [WAL](https://sqlite.org/wal.html)
only for measured contention on a local filesystem with a patched build.

Split a future event cache when it needs independent purge, backup, account
isolation or write throughput. A Library save must succeed or fail on its own.
Do not depend on a transaction spanning databases or files. The SDK
[defers its database choice](https://github.com/jodobear/rustic-applesauce/blob/5113dc914dfa5c5e1181ebd6e5bb910323332387/docs/DECISIONS.md#L28).
An [insert stream](https://github.com/jodobear/rustic-applesauce/blob/5113dc914dfa5c5e1181ebd6e5bb910323332387/src/sdk.rs#L265-L287)
cannot reconstruct duplicate sightings, lost updates or
[replacement state](https://github.com/jodobear/rustic-applesauce/blob/5113dc914dfa5c5e1181ebd6e5bb910323332387/docs/NOSTR-FIELD-GUIDE.md#L419-L423).

## Delivery evidence

1. **Writer.** Save offline, interrupt a later save and reopen. Test full
   disk, restart, migration, discard and isolation between two profiles.
2. **Library.** Save permitted text, restart with no services, find a
   passage and remove each item independently. Remove a copy in one profile and
   verify the same note remains readable in another.
3. **Relay.** Stop a local relay mid-read. Preserve selection and saved
   notes. Test refusal, retry and switching offline with connection observers.
4. **Media.** Record pending work, stage bytes, verify and publish the file,
   then mark it ready. Reconcile interruptions, shared files and missing bytes
   at startup. Test wrong hashes, cancellation and "Text saved · Image missing".
5. **Before a second engine.** Replay the same saves during live ingest.
   Compare cold open, p95 save and query latency, UI stalls, disk growth,
   memory, build cost and recovery on intended targets.

## Deferred platforms

When [platform work starts](ARCHITECTURE.md#deferred-platforms), validate [Android storage](https://developer.android.com/training/data-storage/sqlite)
on device. Compare IndexedDB with [SQLite WASM on OPFS](https://sqlite.org/wasm/doc/trunk/persistence.md)
for browser deployments. Test workers, multiple tabs, [quota and eviction](https://developer.mozilla.org/en-US/docs/Web/API/Storage_API/Storage_quotas_and_eviction_criteria).

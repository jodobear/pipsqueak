# Proposed local storage

No writable Library/database ships. Current [checkpoints](restart.md) and [offline
fixtures](offline.md) are limited reader formats; public reads prohibit persistence. LAN services,
Blossom and public saves need new acceptance.

## Local profiles

Start native storage with the offline writer: one SQLite database per stable local profile ID,
private media files alongside it. No login required. Identities/display names/feed authors never
choose databases or transfer data. Signer disconnect preserves local work.

## Drafts

Store stable ID, revision, source and modification time; add title/cursor as needed. Atomic saves
report Saved only after commit. Scope completion to original profile/draft/expected revision; stale
completion cannot overwrite newer text or revive discarded work. Failure preserves buffer and last
committed revision. Saving grants no signing/delivery. Scheduled work references an exact revision,
never latest text.

## What goes where

| Data | Owner/lifetime |
|---|---|
| Draft source/edit state | Writer; until discard |
| Bookmarks, excerpts/ranges, chosen note copies, save times, attachment/transfer state, recipes | Profile Library; survive restart/cache eviction; independent removal |
| Verified media bytes by digest | Private profile files; delete after last saved reference; previews disposable |
| Verified events, replacement state, source sightings/gaps | SDK; future durable event backend belongs there |
| Relay events / Blossom objects | Server controls retention; remote copy is not offline availability |

Saved notes must reopen without a live store row or services. A bookmark is a reference, a highlight
retains source ID/range/excerpt, a saved copy retains verified note fields and save time. Keep
private by default. [Bookmark exchange](https://github.com/nostr-protocol/nips/blob/master/51.md)
and [published highlights](https://github.com/nostr-protocol/nips/blob/master/84.md) are separate
actions. Recipes are versioned filters, not commands, credentials or grants.

## Sources

Library answers what is on-device; Sources answers endpoints, roles, outcomes and disclosures.
Opening either requests nothing.

| Policy | Boundary |
|---|---|
| Offline | Zero DNS, local/LAN/public contact, retries or media loads. Show saved time, gaps/missing files. |
| Local only | Explicit local services/roles only. Relay and Blossom independent; failure preserves saved data, no public fallback. |
| Selected sources | Separate approved event/media destinations and per-destination partial outcomes. |

Saved addresses, event hints/server lists grant nothing. Local servers may contact elsewhere;
distinguish device, LAN and remote. Going offline retires work/rejects late results. Relay feeds
need relay-specific evidence, not shared cache hits. EOSE never proves history; NIP-11 metadata
optional.

For media, prefer verified device bytes. Offer named server/size before retrieval; bound transfer,
verify expected digest, reject unapproved redirects. URL alone proves no identity.
[Blossom](https://github.com/hzrd149/blossom/tree/master/buds) retrieval, upload, server deletion
and publishing are separate; deleting local bytes never deletes server data.

## Database choice

SQLite is native default; evaluate rusqlite packaging. Short transactions, one writer off UI thread;
rebuildable search indexes, no private excerpts in shared event cache. Test default journal before
measured local-filesystem WAL. Future redb Library or nostrdb event-store comparisons must include
indexes/search, recovery, build/license costs and intended targets.

Split event cache only for measured isolation/purge/backup/throughput needs. Library saves cannot
depend on cross-database/file transactions. An insert stream cannot reconstruct duplicate sightings,
lost updates or replacement state; preserve SDK semantics.

## Delivery evidence

Require offline save/reopen, interrupted/full-disk save, migration/discard and two-profile
isolation. Library/media need staged-byte verification, startup reconciliation and independent
removal. Test service failure and switching Offline with connection observers. Benchmark another
engine only against same saves/live ingest, cold open, p95 save/query, stalls, disk/memory/build and
recovery.

## Deferred platforms

Validate Android storage on-device when scheduled. Web needs IndexedDB versus SQLite/OPFS
evaluation, workers/multiple tabs and quota/eviction controls. Neither is current support.

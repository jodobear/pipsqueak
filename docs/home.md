# Finite home page

```sh
pipsqueak --home "$OWNER" --public-read "$RELAY_WSS" --timeout-ms 3000
```

Canonical npub/lowercase hex owner, explicit public or loopback sources. Each learns owner and
queried follow set. Resolve [verified list](follows.md), then one finite kind-1 page per source. No
profiles, discovery, ongoing follow, history, draft, secondary, reconnect or persistence. Empty list
sends no notes; incomplete/malformed/future winner never falls back. One absolute deadline covers
both phases; stdin EOF ignored, Ctrl-C cancels.

| Note phase | Contract |
|---|---|
| Filter | Exact ordered authors, kind 1, limit 50 |
| Input | Original frame/message ≤65,536 bytes; count correlated candidates before validation; candidate 51 makes source partial |
| Counts | Received includes duplicates/overflow; verified includes duplicate valid candidates, not unique rows |
| Retention | ≤400 across eight sources, merged sightings; rejection/lag/drop/failure remains partial |

Read list parts/terminal before `home-start`, which references authors and declares intent, not
admission. `home-source` uses argument-order indices and reports counts/outcome/activation at first
request poll, not construction or proven wire delivery. `home-note` carries retained
ID/key/time/source indices. Final stdout `home-end` contains retained count/newest 50 IDs, timestamp
descending then ID ascending. Missing records/terminal incomplete; bounded success never proves
history. Partial exits nonzero. `blocked-list` follows only a fully written incomplete-list
terminal; writer/transport errors propagate without appending to partial JSONL.

[Pipe limits](resilience.md#bounded-pipe-output) apply; regular-file writes synchronous.

## Live terminal home

Add `--tui`. Quit `q`, including list resolution. Incomplete list exits without feed; empty list
remains usable without notes. No profile reads/watches; heading owner/list never labels row authors.
Local pages, full notes and finite conversations available; conversation-only authors excluded from
Home.

Original startup deadline includes first frame, list and every local SDK lease. Queued calls are not
grants. All leases must be observed before releasing any initial note transport; withdrawal cannot
rearm. After admission live traffic/EOSE may arrive later and continues until explicit stop, failure
or accepted replacement. Pending/silent/ended sources stay scoped; healthy siblings continue.
Coverage unresolved even after EOSE.

## Explicit author view

Live-primary verified selection plus `u` opens a **new connection to first configured source**,
disclosing selected key. Exact filter `{"authors":[SELECTED_PUBLIC_KEY],"kinds":[1],"limit":50}`. No
profile/history/reconnect; selection/mouse/resize/hints grant nothing. Missing/stale ID refuses.

Child starts at chosen retained note, independent selection/pages. Primary progresses in shared
store. Departure ID, ordering key, anchor/usable screen slot and arrivals survive hidden updates and
resize. Back commits nearest older retained fallback, else nearest newer, else empty when departed
note is absent; disclose loss. Temporary disappearance/reappearance before Back preserves original
intent. After Back later arrivals/re-added authors cannot steal fallback; identity change resets
scroll.

Enter/`t` or `n` uses original first primary socket only:
`{"#e":[SELECTED_NOTE_ID],"kinds":[1],"limit":50}`. Replies may cross authors. Ended original
session refuses rather than reconnecting or using sibling. Back leaves thread then author; `g`
closes both, Home newest, clears arrivals. Old generations inert, including A→B→A.

Action timeout covers local admission. Accepted author lasts until close/failure; next open waits
old driver join. Scoped pending/EOSE/ended survives primary updates. Skipped count sums
dropped/invalid/unmatched/future/undecodable inputs, not missing notes.

Dedicated pool: 65,536-byte message/frame, 100 ms idle, 250 ms close; after cancel observe
demand-free state ≤500 ms then shutdown/join. KeepingAlive is not ACK; stalled transport may lose
CLOSE. Main mode limits unchanged.

## Explicit live-home refresh

`r` from ready primary resolves same sources again, disclosing owner. No automatic refresh. Complete
valid newer timestamp/lower-ID tie wins; older refused. Same membership preserves author order/no
new notes. Prior feed remains active on failure with `Refresh failed`; retry after settlement.

Unavailable in finite/preview/offline/ordinary-author modes, child/full note, replacement or
retirement. Quit always available.

Changed membership stages one kind 1/authors/limit 50 read per source only after resolver joins.
Absolute action deadline covers every local grant and release; failed/late/withdrawn staging opens
no note transport. Empty replacement stays inert and permits next explicit refresh.

First committed frame filters membership synchronously. Preserve eligible selected ID/usable offset
and pinned anchors. If selection fits newest 50, free primary stays free; otherwise window moves to
show selected/canonical fallback. Removal chooses nearest older eligible retained note, else newer,
else empty; fallback becomes new intent, so re-add cannot steal it. Empty notice clears on
repopulation.

Old callbacks stop at commit. Old transport retirement can overlap replacement; next refresh waits
join. Active+staged ≤16 leases/eight sources within 26 client bound; no third generation. Mode 60 s
idle unchanged. Retirement allows 100 ms local cleanup after last-demand KeepingAlive, races
terminal states and bounds peers together before explicit shutdown. Initial/coalesced Dormant or
KeepingAlive never proves CLOSE receipt. Cleanup errors remain errors.

| Narrow display | Meaning |
|---|---|
| `q quit r err` / `q quit r ...` | Failed / pending attempt, source status separate |
| `ended r err q quit` / `ended r ... q quit` | Two rows, 20 columns |
| `q quit E r!` / `q quit E r…` | Two rows, 13 columns; E source ended, r failed/pending |

Source/author outcomes keep scope. Tiny full-note attempts retain warning/quit priority. [Run Home
checks](terminal-checks.md#build-and-run).

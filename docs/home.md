# Finite home page

```sh
pipsqueak --home "$OWNER" --public-read "$RELAY_WSS" --timeout-ms 3000
```

This command resolves one bounded verified follow list, then requests
one finite kind-1 page per explicitly authorized source. The sources learn the
owner and the queried author set. No profile reads, discovery, ongoing follow,
history, export or persistence. Canonical npub and lowercase hex select the owner.

List resolution follows [preview policy](follows.md). Incomplete, invalid or future
lists create zero note interest. Empty replacements remain empty; they never
become an author-less request. An empty winner skips the note phase entirely.
The original monotonic deadline covers both phases.
Closing stdin does not cancel finite work. Ctrl-C cancels pending work.

Each note request uses the exact selected author vector and limit 50. Count every
correlated candidate before scope/signature validation. Candidate 51 ends that
source as partial. Duplicates consume received budget but merge retained sightings.
Original note message/frame payloads are capped at 65,536 bytes. A source failure,
lag, rejected row or dropped event leaves note results partial. Verified healthy
rows remain available. At most 400 notes are retained across eight sources.

Read the preceding follows parts and terminal before interpreting `home-start`.
The start record references those ordered authors rather than repeating an array
that could exceed the atomic pipe limit. It declares intended scope, not admission.
`home-source` reports received, verified, rejected and dropped counts plus local
activation at the first actual request poll. Request construction alone does
not count as activation. Received counts correlated candidates, including duplicates and the
overflow witness. Verified counts candidates that passed scope and signature
checks, including duplicates; it is not a unique retained count.
Source indices follow the order of source arguments. Activation does not prove
a request reached the relay. `home-note` reports each
verified retained ID, author, timestamp and current source indices. `home-end`
carries the newest 50 eligible IDs and retained count, ordered by descending
timestamp then ascending event ID. `home-end` is the final stdout row.
Complete means the bounded
operation finished, never complete history or global freshness. Missing terminal
or required records remains incomplete. Partial list data never starts note work.

Pipe output keeps the 4,096-byte record, 1 MiB queue and 100 ms final drain bounds.
A blocked or closed output can lose the terminal after network work occurred.
Regular files retain their synchronous writer contract. The machine slice remains finite;
the terminal slice is opt-in. Both refuse cache, checkpoint, draft, secondary,
reconnect and history options.

## Live terminal home

Add `--tui` to `--home`. The list stays unchanged unless an explicit `r` refresh succeeds. The original
startup deadline covers the first frame, list resolution and initial note
admissions. After admission, live note interest remains until explicit stop, source failure or accepted membership replacement.
Press q to stop, including during list resolution. An empty selected list stays
visible without note requests. Incomplete resolution exits without a note feed.

The heading identifies the list owner and selected list. Each row retains its
own author and timestamp; the owner supplies no borrowed profile label. No
profile requests or watches run. Use local retained pages, full-note viewing and
direct/nested conversations as in the ordinary terminal feed. A conversation-only
author stays outside the home feed. History, configured secondary, reconnect,
drafts and persistence remain unavailable in home mode.

The warning reports pending initial sources, including a silent source after the
startup deadline, and interrupted sources. EOSE does not establish complete
history. Coverage remains unresolved. Notes accepted from healthy sources remain
visible when another source fails. Existing store bounds, view cancellation,
selection, terminal sanitization and restoration contracts apply.

If resolution fails to write a complete list terminal, home propagates that error
without trying to append a replacement terminal to a partial JSONL row. A
`blocked-list` terminal follows only a successfully emitted incomplete-list
terminal. Transport failures that prevent that terminal also leave output
incomplete.

Initial home note transport stays inert until every local SDK lease has been
observed before the original startup deadline. A queued call alone is not that
observation. A late grant or canceled start does not release the transport.
Once admitted, wire activity and EOSE may occur after the startup deadline.

Run `python3 -B dev/test-home.py` and `python3 -O -B dev/test-home.py` for
independent altered-wire and frame controls. After building, run
`python3 -B dev/check-home --binary target/debug/pipsqueak --out NEW_DIRECTORY`,
then repeat with `-O` and another fresh directory. The signed two-peer cases
require all 65 retained IDs, nested replies, distinct reopen IDs, stale callback
exclusion, complete narrow fields, cancellation, refusal diagnostics and cleanup.

## Explicit author view

In live home only, select a verified note and press `u`. Pipsqueak opens a new
connection to the first configured source and asks for exactly
`{"authors":[SELECTED_PUBLIC_KEY],"kinds":[1],"limit":50}`. The source learns that
author. Names, hints, selection, mouse clicks and resize never grant this request.
There are no profile, history or automatic reconnect requests. A configured `a`
secondary in ordinary author mode keeps its existing rules.

The author starts at the chosen note when retained. Its selection and retained
pages are independent. Primary arrivals continue in the same store. Back preserves
the home selection, retained page anchor, usable selected-row offset and arrival
count. The selected ID and ordering key remain the departure basis while hidden,
including if that ID temporarily disappears and returns. Inserting a note between
the page anchor and selection adjusts the display start instead of moving the
selected row. A changed grid uses the nearest available row. New notes above a pinned
anchor stay reachable with `g`, which returns home newest and clears that count.
If the home selection or anchor is absent in the current retained snapshot,
the affected view discloses the loss and uses
the closest older retained note in timestamp-descending, ID-ascending order. It
uses the closest newer note only when no older note remains. Back commits that
chosen fallback, so a nearer note arriving afterward cannot steal it. A later
selection identity change resets full-note scrolling. An empty store has no
selected note. Local pages cannot establish complete history.

Within the author, Enter/`t` and `n` use the existing finite direct/nested window
on the original first-source connection only, with
`{"#e":[SELECTED_NOTE_ID],"kinds":[1],"limit":50}`. Replies may have other authors. If the original first session ends, an author
thread is refused rather than opening a replacement socket or using another
source. Ordinary `--author` reconnect rules are unchanged.
Back first leaves the thread, then closes the author. `g` closes both and returns
home newest. A stale or missing selection cannot authorize a request. Closed
views ignore callbacks, even after reopening the same author.

Each explicit `u` has the configured duration from that action through local SDK
admission. The dedicated transport stays inert until a timely grant is accepted.
Admission and withdrawal compete for one state. A withdrawn stage cannot rearm;
failed or withdrawn staging starts no socket. An accepted author remains active
until close or source failure. It never silently retries. Another author waits
for the old driver to join. Source outcomes remain scoped to the author. Pending, EOSE and ended state remain
visible through unrelated primary updates and local action refusals. The author
status counts skipped inputs as the sum of store drops, invalid, unmatched,
future-dated and undecodable inputs reported by its SDK read. This is not a count
of omitted notes or complete history. A live EOSE is not a closed subscription.

Dedicated author transport accepts at most 65,536 bytes per message and frame,
uses a 100 ms idle timeout and a 250 ms WebSocket close bound. After cancellation,
the caller watches latest lifecycle state without adding demand, waits at most
500 ms for natural retirement, then shuts down and joins the pool. KeepingAlive
is not an acknowledgment. A stalled transport can still lose a CLOSE; no remote
delivery acknowledgment is claimed. Main feed mode limits and deadlines stay intact.

Run `python3 -B dev/check-home --binary BINARY --out NEW_DIRECTORY` and repeat
with `-O`. The author case verifies source-scoped connections, exact filters,
signed note selection, nested reply and primary progress, anchored return,
explicit newest, retired-ID probes, a second author, cleanup and restoration.

## Explicit live-home refresh

Press `r` from the live primary home to resolve one current list from the same
chosen sources. Each source learns the owner again. A complete valid result is
required. A newer timestamp wins; a lower event ID wins a timestamp tie. An older
list is refused. A matching membership set retains its existing author order
and makes no new note request. No refresh runs automatically.

The existing home remains active while resolution or local admission is pending.
Failure leaves its list, rows and scope intact and shows `Refresh failed`. Press
`r` again after the attempt settles. Source failures and author status keep their
own scope. There is no refresh in ordinary author, finite home, preview or
offline mode, or while a child, full note, replacement or retirement is active.
Quit remains available.

A membership change stages at most one new note read per chosen source, with
`authors` set to the accepted list, `kinds:[1]` and `limit:50`. The independent
list resolver joins before staging starts. One absolute configured timeout
covers that action through all local grants and transport release. Failed,
withdrawn or late staging starts no new note transport. Accepted live interest
lasts until quit, explicit replacement or source failure. An empty accepted list
sends no note requests and remains available for a later explicit `r`.

Replacement uses the same bounded verified store. The first committed frame
contains only eligible authors. The selected ID survives when eligible. Existing pinned page/author anchors
and a usable selected-row offset survive. If the selection fits the newest 50,
a free primary stays free. Its newest window keeps ordinary arrival behavior. If the selected
note or its canonical fallback falls beyond the newest 50, the retained window
moves only as needed to keep that selection visible. If membership removes the selection, choose the nearest older eligible retained
note, otherwise the nearest newer, otherwise no selection. That fallback becomes
the new selection; re-adding a previous author cannot steal it. Missing selection
and anchor notices remain scoped to the affected view.

The active and staged note pools together use at most 16 local leases across
eight sources, within the existing 26-read client bound. A third generation is
not admitted. Old reads drop before their transport retires. Refresh remains
pending until that driver joins. Connection, message, frame, close and 60-second
mode idle limits are unchanged. Retirement alone permits a 100 ms local cleanup
window after last-demand KeepingAlive, races terminal states, and bounds all
peers together before explicit shutdown. Neither KeepingAlive nor initial or
coalesced Dormant proves remote CLOSE receipt. Cleanup errors remain errors. At very narrow widths the footer uses `q quit r err`
for a failed attempt or `q quit r ...` while pending, preserving the source outcome
on the status row.

With only two rows, the warning and quit take priority. At 20 columns an ended
source plus refresh attempt uses `ended r err q quit` or `ended r ... q quit`.
At 13 columns, `q quit E r!` means source ended and refresh failed;
`q quit E r…` means source ended and refresh pending. These compact hints also
apply while a full note is open during that attempt. Ordinary and offline
full-note controls are unchanged.

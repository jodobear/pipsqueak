# Finite home page

```sh
applecider-timeline --home "$OWNER" --public-read "$RELAY_WSS" --timeout-ms 3000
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

Add `--tui` to `--home`. The list remains frozen for that session. The original
startup deadline covers the first frame, list resolution and initial note
admissions. After admission, live note interest remains until explicit stop.
Press q to stop, including during list resolution. An empty selected list stays
visible without note requests. Incomplete resolution exits without a note feed.

The heading identifies the list owner and selected list. Each row retains its
own author and timestamp; the owner supplies no borrowed profile label. No
profile requests or watches run. Use local retained pages, full-note viewing and
direct/nested conversations as in the ordinary terminal feed. A conversation-only
author stays outside the home feed. History, secondary, reconnect, drafts and
persistence remain unavailable in home mode.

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
`python3 -B dev/check-home --binary target/debug/applecider-timeline --out NEW_DIRECTORY`,
then repeat with `-O` and another fresh directory. The signed two-peer cases
require all 65 retained IDs, nested replies, distinct reopen IDs, stale callback
exclusion, complete narrow fields, cancellation, refusal diagnostics and cleanup.

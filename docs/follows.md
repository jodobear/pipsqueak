# Finite follow-list preview

```sh
applecider-timeline --follows-preview "$OWNER" \
  --public-read "$RELAY_WSS" --timeout-ms 3000
```

Use canonical lowercase npub or lowercase hex for OWNER. Supply explicit
sources using the existing public WSS policy, or `--relay` for owned loopback
peers. Do not mix source modes. Preview rejects cache, checkpoint, draft,
secondary, reconnect, history and terminal options. It sends only one kind-3
request per selected relay, for the owner with limit 1. No profiles or notes
are requested. Relay hints, petnames and list content grant no permission.
The selected sources learn the owner and the query. Returned authors go to
stdout only. This command does not start a home feed.

Preview is finite. Closed stdin is ignored. Ctrl-C cancels active work. Each
request shares the same absolute timeout captured before contact. Original
WebSocket message and frame payloads are limited to 16,384 bytes before
JSON decoding. This includes the event envelope and whitespace, not just
its normalized event object. Each source may return one candidate. A second
candidate, including a repeated or mismatched event, leaves that source
incomplete. Decode failures, lag, invalid signatures, wrong scope, closed
requests and deadlines cannot count as successful EOSE. Malformed frames
outside a decodable correlated EVENT are not reported by the request API;
preview is not a raw-frame audit.

Among verified matching candidates, the newest timestamp wins. The lower
ID breaks a tie. Sources belong to that winning ID only. Unix time is
captured before contact; a winner later than that time plus 900 seconds
is refused. A malformed matching p tag refuses the selected list. Keys
must be canonical hex and valid public keys. Other tag types are ignored.
Valid keys deduplicate in first-seen order. Empty winners stay empty. No
fallback to an older list on future dates, malformed keys or emptiness.

There are independent limits of 128 unique authors and 9,216 encoded bytes
for a possible later kind-1 request with a 64-character subscription ID.
No such request is sent by preview. Neither limit is permission to read
those authors. A larger list is refused, not truncated. Retained candidate
count is bounded by the eight selected sources. A drop or eviction leaves
resolution incomplete.

## Read the records

Records follow [the JSONL schema](output.schema.json). Each encoded record,
including newline, fits the existing 4,096-byte atomic pipe limit.

- `follows-start` identifies the normalized owner, exact filter, source count,
  captured time and limits. This record alone proves no request admission.
- `follows-source` identifies a source by index and URL, received candidate
  count, terminal outcome and whether that source reached EOSE.
- `follows-part` carries the selected list ID and up to 32 ordered unique
  authors. This intentionally uses 32 keys rather than the proposed 50, leaving
  more room within the atomic row limit without dropping authors. Part numbers
  start at zero. A part alone grants no completeness.
- `follows-end` carries the exact part/author counts, selected ID/timestamp,
  winner source indices, status and `complete`. Missing terminal or parts
  means incomplete. Reconcile parts before using the result.

`complete` means the bounded preview finished successfully across the selected
sources. It cannot establish that a relay reported the latest global state.
A missing list, future winner, malformed list or incomplete source exits
nonzero. Known candidate authors may still appear in a partial preview. Such
results remain preview-only. A verified empty winner succeeds with zero
parts and authors. It does not select everyone.

Pipe output keeps the existing 1 MiB queue and 100 ms final drain bound.
A blocked or closed pipe can leave output incomplete even after source work
finished. Regular-file output keeps the existing synchronous contract. No
save, automatic retry, discovery or ongoing list replacement occurs.

# Follow-list preview

```sh
pipsqueak --follows-preview "$OWNER" --public-read "$RELAY_WSS" --timeout-ms 3000
```

## Request

- OWNER: canonical lowercase npub or lowercase hex.
- Sources: explicit public WSS or owned loopback `--relay`; never mixed.
- One kind-3 owner request, limit 1, per source. Sources learn owner/query.
- No profile/note requests, discovery, save, retry or ongoing replacement. Returned keys/hints/petnames grant nothing.
- Refuse cache, checkpoint, draft, secondary, reconnect, history and terminal options.
- Shared absolute deadline captured before contact. Ignore stdin/EOF; Ctrl-C cancels.

## Selection and bounds

| Input | Rule |
|---|---|
| Frame/message | ≤16,384 original bytes before decoding, including envelope/whitespace |
| Candidates | One per source; second/repeated/wrong-scope candidate makes source incomplete |
| Failures | Decode/signature/scope errors, lag/drop/eviction, CLOSED/deadline cannot count as successful EOSE |
| Winner | Latest verified matching timestamp, lower ID breaks tie; sightings only for winning ID |
| Future | Refuse winner beyond pre-contact Unix time +900s |
| Tags | Malformed matching `p` refuses list; valid canonical hex public keys deduplicate in first-seen order; other tags ignored |
| Authors | ≤128 unique and ≤9,216 encoded bytes for possible later kind-1 filter with 64-character subscription ID; refuse excess, never truncate |

- Never fall back from future/malformed/empty winner to older list.
- Empty winner succeeds with zero authors/parts; never means everyone.
- Request API cannot audit malformed frames outside decodable correlated EVENTs.

## Read the records

[Schema](output.schema.json); [pipe limits](resilience.md#bounded-pipe-output).

| Record | Fields/meaning |
|---|---|
| `follows-start` | Normalized owner, exact filter, source count, captured time/limits; intent only |
| `follows-source` | Index/URL, received count, terminal outcome/EOSE |
| `follows-part` | Selected list ID; ≤32 ordered keys; zero-based part index |
| `follows-end` | Exact part/author counts, selected ID/time, winner sources, status/complete |

- Reconcile every part with terminal before using result. Missing records mean incomplete.
- Missing/future/malformed/incomplete list exits nonzero. Partial keys remain preview-only.
- Complete means bounded resolution across selected sources, not latest global state.
- Blocked output can lose terminal after network work; regular files remain synchronous.

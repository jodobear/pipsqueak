# Trusted local fixture reader

```sh
pipsqueak --offline "$PRIVATE_GENERATION" --tui
```

## Preconditions

- Prepared, trusted, private, immutable single-author generation. Not backup exchange, Home save or writable Library.
- No creation, export, refresh, discovery or network grant. No dummy relay.
- Refuse selectors, sources, timeout, history, checkpoint, reconnect, draft/save options.
- Caller must keep generation immutable throughout session. Identity/digest checks detect observed changes, not authenticate metadata or defeat untrusted concurrent writers.

## Files and metadata

| Input | Required value/bound |
|---|---|
| Directory/files | Private directory and regular `state`/`metadata.json`; e.g.0700/0600; no group/other bits, owner-read-only allowed |
| State | Unchanged SDK v1 checkpoint; ≤16MiB,65,536 retained events |
| Metadata | ≤64KiB, `fixture_version:0`; exact objects, no unknown/duplicate fields, positional arrays or malformed types |
| `binding` | Exactly name/device/inode/sha256/revision; name=`state`, matches opened identity/bytes/revision; copies refuse, never rebound |
| `owner`, `authors` | Valid lowercase hex key, exactly `[owner]`; every retained kind-1 row inside scope |
| `saved_at`, `time_basis` | `saved_at`: positive integer; `time_basis`: string with non-whitespace positive-width content; neither proves freshness/sync |
| `stale`, `network_permission` | `true`, `false` |
| `coverage`, `gaps` | unknown with no gaps, or unresolved with ≤1,000 original v1 records |
| Gap queries | Same author/kind, original bounded interval, saved explicit loopback primary; duplicate canonical gaps refuse |

- Named/open file and directory identity, original bytes, SHA256/revision checked around SDK loader and before terminal setup; observed change refuses presentation.
- Saved profiles/sightings/primaries are descriptive, not current evidence or permission.

## Browse

- `j/k`, `[/]`, `g`, `v`, full-note `J/K`, `q`. Verified local rows only.
- No conversations, other authors, history or drafts.
- At13×8: `! unknown`/`! unresolved`, `stale gN` exact gap count. Wide status retains saved time/basis after movement.
- Omit fields whole when too narrow; resize before interpreting missing notices.

## Verify

```sh
python3 -B dev/test-offline.py
python3 -B dev/check-offline --binary BINARY --out NEW_DIRECTORY
```

- Repeat with `-O` and fresh output directory; [select Cargo binary](terminal-checks.md#build-and-run).
- Separate resolver/connect observer required for zero-contact proof; absent relay receipt alone is insufficient.

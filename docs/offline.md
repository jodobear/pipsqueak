# Trusted local fixture reader

```sh
applecider-timeline --offline "$PRIVATE_GENERATION" --tui
```

This first reader accepts an already prepared, trusted, private and immutable
single-author fixture generation. It is not a public backup exchange or a home
save command. It creates no file, source grant, refresh, discovery or export.
Do not combine it with author/home selectors, sources, timeout, history,
checkpoint, reconnect, draft or save options. No dummy relay is needed.

The directory contains `state`, an unchanged SDK version 1 checkpoint, and
`metadata.json`. Both must be private regular files in a private directory. For example, use
mode 0700 for the directory and 0600 for both files. No group or other permission
bits are allowed; owner-only read-only files also work.
Metadata is at most 64 KiB; state is at most 16 MiB and 65,536 retained events.
Named/open file and directory identities, original bytes, SHA256 and revision
are checked before and after the SDK path loader, then before terminal setup.
An observed change refuses presentation. These checks do not authenticate the
metadata or provide atomicity against an untrusted concurrent writer. The caller
must keep the generation trusted and immutable throughout the session.

Metadata `fixture_version` is 0. Required fields are `binding`, `owner`, `authors`,
`saved_at`, `time_basis`, `stale`, `network_permission`, `coverage` and `gaps`.
Binding contains exactly `name`, `device`, `inode`, `sha256` and `revision`.
The name is `state`. Its identity and digest must match the opened generation.
Copying the directory does not preserve that identity. This reader never rebinds
it. The owner is one valid lowercase hex public key; authors is exactly `[owner]`.
Every retained kind-1 row must stay inside that scope. Profiles and saved relay
sightings grant no current evidence or contact permission.

`saved_at` is a positive integer. `time_basis` states what that time represents;
it does not establish freshness or a completed network sync. `stale` is true and
`network_permission` is false. Coverage is `unknown` with no gap records, or
`unresolved` with up to 1,000 original version-1 records. Gap queries retain the
same author and kind, original bounded interval and explicit saved loopback primary.
The saved-time basis must include a non-whitespace character with positive
display width. Invisible-only labels are refused. Saved primaries are descriptive only. Unknown fields, policies, malformed scalar
types, positional arrays, duplicate fields and duplicate canonical gaps refuse.

Use `j`/`k`, `[`/`]`, `g`, `v`, full-note `J`/`K`, then `q`. Selection and local
pages use retained verified rows. Conversations, history, another author and
drafts remain unavailable. At 13×8, `! unknown` or `! unresolved` preserves the
coverage policy; `stale gN` gives the exact gap count. Saved time/basis remain on
the wide status row after local movement. Fields that do not fit are omitted
whole. Smaller grids may not fit every notice. Resize before interpreting them.

Run `python3 -B dev/test-offline.py` and `python3 -O -B dev/test-offline.py`
for altered observation controls. Run `python3 -B dev/check-offline --binary target/debug/applecider-timeline --out NEW_DIRECTORY`,
then repeat with `-O` and another directory. The check prepares only synthetic
private fixtures. It verifies exact retained IDs, paging, local-only actions,
full-note return, narrow resizing, refusals before alternate screen, unchanged
input bytes and terminal/process cleanup. Separate connection-observer checks
are required to establish zero DNS/connect attempts; absence of a relay receipt
alone cannot prove that boundary.

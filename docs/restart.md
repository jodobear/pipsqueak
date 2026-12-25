# Local restart checkpoints

## Save and reopen

```sh
pipsqueak --checkpoint-in state-1 --checkpoint-out state-2 \
  --author AUTHOR_HEX --relay ws://127.0.0.1:8080 --timeout-ms 2000
```

- Unix loopback only. Choose cache or checkpoint input; first save: `--cache notes.jsonl --checkpoint-out state-1`. Optional `--tui`.
- Fresh output names, trusted private parent e.g.0700; trust every ancestor/owner. Input immutable during load.
- Rust hosts: `Config::parse` → `load_cache(&config)` → run with same config/store. Injected checkpoint store unsupported; save rechecks parent.

| Boundary | Contract |
|---|---|
| Format | Trusted SDK checkpoint, not untrusted exchange; regular input, retained signatures reverified |
| Size | Input/output≤16MiB, retained rows≤65,536; restored capacity65,536 |
| Restored data | Revision, admission order, profiles, sightings, hidden cutoffs; oldest excess remembered cutoffs expire beyond65,536 |
| Permission | Current CLI scope only. Saved routes/hints grant nothing; no cursor/coverage proof. Scope change does not erase stored data. |
| Publication | Synchronized staging, fresh hard link, directory sync; no overwrite, automatic parent/rotation/migration/autosave |

## Stop and failures

1. Retire readers and settle owners. Pre-admission stop saves initial store.
2. TUI restores terminal; blocking worker saves recovered store.
3. Emit successful headless `stopped` only if save/output complete within pipe deadline.

- Save has no filesystem wall-clock bound; may delay exit but never extends100ms output deadline.
- Nonzero exit/missing `stopped` can coexist with published checkpoint. Inspect files and diagnostics separately.
- Published-but-finalization-failed: destination may exist. Keep prior generation; use fresh destination after inspection. Never blindly retry/overwrite.
- Pipe error precedes distinct checkpoint error. Owner failure before recovered state skips save; later output failure cannot undo publication.
- No durability promise after abrupt kill, sleep, grant suspension, power loss or arbitrary filesystem stall.

## Carry unresolved history across restarts

```sh
pipsqueak --cache notes.jsonl --checkpoint-out state-1 \
  --history-gaps-out gaps-1 --author "$AUTHOR_HEX" --relay ws://127.0.0.1:8080 \
  --timeout-ms 2000 --history-since 99 --history-until 101 --history-page-size 4 \
  --history-requests 6 --history-deadline-ms 4000

pipsqueak --checkpoint-in state-1 --history-gaps-in gaps-1 \
  --author "$AUTHOR_HEX" --relay ws://127.0.0.1:8080 --timeout-ms 2000 \
  --history-since 99 --history-until 101 --history-page-size 4
```

- Two fresh destinations, same canonical primary/author/original query/page size. Stop after summary.
- Read-only restore omits manual/traversal/repair/request/deadline options. Existing live/profile grants still apply.
- Output: restored gap filters; `history-end` restored, zero history requests, null primary cursor, complete:false. TUI shows count.
- Store alone contains no gaps. Reported tied seconds survive empty repair/event eviction; no unfinished-traversal recovery or coverage proof.

| Gap storage | Bound/identity |
|---|---|
| `SECOND.json` | ≤1,000 original SDK records,≤16KiB each |
| `index.json` | ≤64KiB; sorted seconds, canonical primary/exact query, checkpoint filename/device/inode/revision |
| Copy/mismatch | Refuse before display/contact; trusted-local consistency, not authentication |

- Save order: records → unchanged v1 checkpoint → index. Separate publications; partial output possible.
- Keep pair immutable/prior generation. No automatic rollback, cleanup or retry. Both fresh outputs needed to carry gaps forward.
- Large restored reports/long URLs can exceed1MiB queue even with reader; redirect stdout to regular file.

### Request one missing second

```sh
pipsqueak --checkpoint-in state-1 --history-gaps-in gaps-1 \
  --author "$AUTHOR_HEX" --relay ws://127.0.0.1:8080 --timeout-ms 2000 \
  --history-since 99 --history-until 101 --history-page-size 4 \
  --relay ws://127.0.0.1:8081 --repair-relay ws://127.0.0.1:8081 \
  --repair-gap 100 --repair-page-size 2 \
  --history-requests 1 --history-deadline-ms 4000
```

- All five repair/budget flags required; omit `--history-manual`. Works with TUI.
- Explicit configured non-primary relay, saved primary/query match. Relay flags still grant live/profile reads.
- One reported second/request only; no traversal, sibling repair or retry. Index grants nothing.
- Size1..1000; wire hint=min(current,original), relay may ignore. Existing request/per-page/total deadline bounds apply.
- Job pending→attempted after clean page; interrupted on stop/deadline/incomplete. Keep exact filter/unresolved even after EOSE/admission/empty cursor. Other gaps restored.
- Each later attempt needs fresh grant. Save again with both fresh outputs.

## Executable acceptance

```sh
cargo test --locked --test headless checkpoint_
python3 -B dev/check-restart --out NEW_PRIVATE_DIR -- BINARY
```

- Owned synthetic loopback; select [Cargo binary](terminal-checks.md#build-and-run), fresh output directory.
- Inspect failures before owned cleanup. Successful round trip does not prove abrupt-termination durability.

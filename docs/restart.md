# Local restart checkpoints

Unix loopback callers may restore a local SDK checkpoint instead of importing kind-1
JSONL cache. Default cache behavior remains unchanged. Choose exactly one input:

```sh
applecider-timeline --checkpoint-in state-1 --checkpoint-out state-2 \
  --author AUTHOR_HEX --relay ws://127.0.0.1:8080 --timeout-ms 2000
```

Public Rust call order is `Config::parse`, then `load_cache(&config)`, then
`run`, `run_with_commands`, `run_stdout` or `run_tui` with that config/store.
`load_cache` owns startup bounds and destination preflight. Checkpoint configs
with an independently injected store bypass that validation and are unsupported.
Save rechecks the private parent; SDK publication remains authoritative.

Use `--cache notes.jsonl --checkpoint-out state-1` for the first generation.
Add `--tui` for terminal use. Each output must be a fresh filename. Provision
its parent directory privately, mode 0700, and trust its owner and every path
ancestor. Keep input immutable during load. Checkpoints contain event bodies,
profiles, relay sightings and rank history. They are trusted local state, not
an exchange format for untrusted writers. The caller checks a private parent;
SDK validates a regular input file and re-verifies retained signed events.
Both input and serialized output are limited to 16 MiB. No automatic parent directories,
generation rotation, overwrite, migration or background autosave.

Startup restores revision, admission order, profile slots, sightings and hidden
retention cutoffs before contacting relays. More than 65,536 retained rows is
rejected. Caller capacity is always reset to 65,536, independent of the stored
capacity. The SDK retains its bounded cutoff policy: an import containing more
than 65,536 remembered cutoffs expires the oldest excess ranks. No claim of
unbounded historical rank preservation. Normal Timeline generations already use
this capacity. Invalid or oversized
input fails before contact. Only current command-line authors, relays and
options authorize demand. Restored sources and signed hints never add routes.
A checkpoint is not consent, network permission, a replay cursor or proof of
gap coverage. Changing launch scope does not erase retained trusted state;
current selectors still determine displayed rows and remote requests.

Graceful stop, EOF or handled terminal signal retires secondary/thread readers,
settles SDK and transport owners, then saves the recovered store before the
headless `stopped` record. Stop before network admission saves the initial store.
The TUI restores terminal state after owner teardown and before starting file work.
Checkpoint save uses the SDK's synchronized staging file, fresh hard-link
publication and directory sync. Save runs on a blocking worker so pipe draining
and terminal restoration can progress. Filesystem completion has no wall-clock
bound. Opt-in save can delay process completion; it does not extend the 100 ms
pipe output-drain deadline. A save finishing after that deadline cannot emit a
successful final pipe record. Output failure can race publication: a checkpoint
may be intact even when the app exits nonzero without `stopped`. Inspect state
and diagnostics separately. Opt-out runtime and output behavior remain unchanged.

Save failure exits nonzero and emits no successful `stopped`. A `checkpoint
published but finalization failed` error means the destination may already exist;
inspect it before choosing a new generation. Never blindly retry or overwrite.
If the pipe also fails, stderr reports the pipe failure followed by the
checkpoint error. The process still exits nonzero without `stopped`.
Owner/transport failure before recovered-state delivery skips save. Later output
failure does not undo a published generation. No promise of persistence after abrupt kill,
machine sleep, host-grant suspension, power loss before successful save, or
arbitrary filesystem stalls. Existing generation remains untouched.

## Carry unresolved history across restarts

For loopback history, add `--checkpoint-out state-1 --history-gaps-out gaps-1`
to a bounded traversal. Use two fresh names in a trusted private directory.
On restart, supply the same primary relay, author and original query, including
the original page size. Run these commands from a private directory and stop
each session after its history summary.

```sh
applecider-timeline --cache notes.jsonl --checkpoint-out state-1 \
  --history-gaps-out gaps-1 --author "$AUTHOR_HEX" --relay ws://127.0.0.1:8080 \
  --timeout-ms 2000 --history-since 99 --history-until 101 --history-page-size 4 \
  --history-requests 6 --history-deadline-ms 4000

applecider-timeline --checkpoint-in state-1 --history-gaps-in gaps-1 \
  --author "$AUTHOR_HEX" --relay ws://127.0.0.1:8080 --timeout-ms 2000 \
  --history-since 99 --history-until 101 --history-page-size 4
```

Restore without a repair grant reports each unresolved second as `history-gap` with status `restored`
and the original exact-second filter. The `history-end` record has end
`restored`, zero history requests, no primary cursor and `complete: false`.
The TUI shows the unresolved count. Only current live and profile grants
apply at startup. Omit manual traversal, repair, request and deadline options
for a read-only restore. To carry the seconds forward again, add both output options with
fresh names. A store checkpoint alone carries no gap records.

Each observed gap survives empty repair responses and event eviction.
This list covers reported tied seconds only. It cannot recover unfinished
traversal or establish complete coverage.

Keep each pair immutable. The private directory contains up to 1,000 SDK
`SECOND.json` files of at most 16 KiB each and a 64 KiB maximum `index.json`.
The index binds the canonical primary, exact query and sorted seconds to the
checkpoint filename, device, inode and revision. Copying the checkpoint
breaks the binding. These checks detect accidental mismatches in trusted
local storage. They do not authenticate files. Timeline validates the pair
before showing cached data or opening relays.

The blocking save worker writes gap records first, then the unchanged v1
checkpoint, then the index. These steps commit separately. A failure can
leave a partial directory or published checkpoint. Keep the prior pair,
inspect the error and files, and use fresh destinations for any later save.
No automatic retry, cleanup or rollback. The pipe deadline still applies.
Restore queues gap announcements and the summary together. With many gaps
and long relay URLs these may exceed the 1 MiB queue even with an active
reader. Use regular-file output for large reports.

### Request one missing second

After inspecting restored gaps, choose one reported second and a currently
approved non-primary relay. For example, if second 100 was unresolved, run

```sh
applecider-timeline --checkpoint-in state-1 --history-gaps-in gaps-1 \
  --author "$AUTHOR_HEX" --relay ws://127.0.0.1:8080 --timeout-ms 2000 \
  --history-since 99 --history-until 101 --history-page-size 4 \
  --relay ws://127.0.0.1:8081 --repair-relay ws://127.0.0.1:8081 \
  --repair-gap 100 --repair-page-size 2 \
  --history-requests 1 --history-deadline-ms 4000
```

Each `--relay` still grants live and profile reads. Only the explicit repair
target gets the finite request for the chosen author and second. The saved
primary and original query must match. No primary traversal, sibling repair
or automatic retry follows. The saved index grants no permission.

All five repair and budget flags in the last three lines are required.
The repair size must be 1 through 1,000. The smaller of the current and
original sizes is the wire hint. The relay may ignore it. Normal request
and deadline limits apply, including the per-page timeout. A larger request
budget still allows just one repair. This command works with `--tui`.
The command line grants that attempt. Omit `--history-manual`.

The chosen job starts `pending`. The summary reports `attempted` after a clean
page, or an `interrupted` job on stop, deadline or incomplete response.
The page's SDK cursor can be empty. The job keeps its exact pending filter
and remains unresolved even after EOSE or new admissions. Other seconds stay
`restored`. To save events and unresolved work again, add both fresh outputs.
Any future attempt needs a new grant.

## Executable acceptance

Headless `checkpoint_` tests exercise live save and second-process restore,
exact relay sightings, fresh current demand, invalid input before contact,
no-clobber failure without `stopped`, bounded load and hidden profile-rank
continuity. `python3 -B dev/check-restart --out NEW_PRIVATE_DIR -- BINARY`
independently exercises two actual TUI processes, signed post-EOSE arrival,
restored frame before relay handshake/event release, fresh requests, socket retirement and terminal
restoration. Native CI and committed SDK replay run it alongside existing
secondary/thread/reconnect, stalled-output and stop controls.

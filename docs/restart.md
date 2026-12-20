# Local restart checkpoints

Unix callers may restore a local SDK checkpoint instead of importing kind-1
JSONL cache. Default cache behavior remains unchanged. Choose exactly one input:

```sh
applecider-timeline --checkpoint-in state-1 --checkpoint-out state-2 \
  --author AUTHOR_HEX --relay ws://127.0.0.1:8080 --timeout-ms 2000
```

Use `--cache notes.jsonl --checkpoint-out state-1` for the first generation.
Add `--tui` for terminal use. Each output must be a fresh filename. Provision
its parent directory privately, mode 0700, and trust its owner and every path
ancestor. Keep input immutable during load. Checkpoints contain event bodies,
profiles, relay sightings and rank history. They are trusted local state, not
an exchange format for untrusted writers. The caller checks a private parent;
SDK validates a regular input file and re-verifies retained signed events.
Both input and serialized output are limited to 16 MiB. No automatic directories,
generation rotation, overwrite, migration or background autosave.

Startup restores capacity, revision, admission order, profile slots, sightings
and hidden retention cutoffs before contacting relays. Invalid or oversized
input fails before contact. Only current command-line authors, relays and
options authorize demand. Restored sources and signed hints never add routes.
A checkpoint is not consent, network permission, a replay cursor or proof of
gap coverage. Changing launch scope does not erase retained trusted state;
current selectors still determine displayed rows and remote requests.

Graceful stop, EOF or handled terminal signal retires secondary/thread readers,
settles SDK and transport owners, then saves the recovered store before the
headless `stopped` record. Stop before network admission saves the initial store.
The TUI restores terminal state after runtime completion, including save failure.
Checkpoint save uses the SDK's synchronized staging file, fresh hard-link
publication and directory sync. It may block on the trusted local filesystem;
existing network/output cleanup and restoration deadlines do not expand.

Save failure exits nonzero and emits no successful `stopped`. A `checkpoint
published but finalization failed` error means the destination may already exist;
inspect it before choosing a new generation. Never blindly retry or overwrite.
A failed runtime does not save. No promise of persistence after abrupt kill,
machine sleep, host-grant suspension, power loss before successful save, or
arbitrary filesystem stalls. Existing generation remains untouched.

## Executable acceptance

Headless `checkpoint_` tests exercise live save and second-process restore,
exact relay sightings, fresh current demand, invalid input before contact,
no-clobber failure without `stopped`, bounded load and hidden profile-rank
continuity. `python3 -B dev/check-restart --out NEW_PRIVATE_DIR -- BINARY`
independently exercises two actual TUI processes, signed post-EOSE arrival,
restored frame before relay handshake/event release, fresh requests, socket retirement and terminal
restoration. Native CI and committed SDK replay run it alongside existing
secondary/thread/reconnect, stalled-output and stop controls.

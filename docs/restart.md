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
Both input and serialized output are limited to 16 MiB. No automatic directories,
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

## Executable acceptance

Headless `checkpoint_` tests exercise live save and second-process restore,
exact relay sightings, fresh current demand, invalid input before contact,
no-clobber failure without `stopped`, bounded load and hidden profile-rank
continuity. `python3 -B dev/check-restart --out NEW_PRIVATE_DIR -- BINARY`
independently exercises two actual TUI processes, signed post-EOSE arrival,
restored frame before relay handshake/event release, fresh requests, socket retirement and terminal
restoration. Native CI and committed SDK replay run it alongside existing
secondary/thread/reconnect, stalled-output and stop controls.

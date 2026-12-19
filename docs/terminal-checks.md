# Terminal regression checks

Linux, Python 3.12 or 3.13, standard library only. Run from repository root.
Rust toolchain and SDK pin stay in Cargo files. Use owned ephemeral loopback;
no public relay or real keys needed. Fixtures contain signed synthetic events.

```sh
python3 -B dev/test-terminal.py
python3 -O -B dev/test-terminal.py
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked
work=$(mktemp -d "${TMPDIR:-/tmp}/timeline-terminal.XXXXXXXX")
python3 -B dev/check-terminal --out "$work/keys" -- "$CARGO_TARGET_DIR/debug/applecider-timeline"
python3 -B dev/check-terminal --out "$work/arrows" --arrows -- "$CARGO_TARGET_DIR/debug/applecider-timeline"
```

Each runner output directory must be new. Inspect `results.json`; command exits
nonzero on failure. Captured terminal bytes stay in `terminal.bin` files.
Never print those files to a terminal. Remove owned scratch directory after
review. CI uses separate ephemeral output directories and removes them on exit.

Self-tests exercise inert good/fault peers, VT parser, exact relay filters and
IDs, diagnostics, cleanup and queued shutdown callbacks. Both interpreter modes
must pass. Actual native acceptance covers three cached notes, visible selection,
resize/narrow quit, signed hostile content, invalid-cache refusal before contact,
and post-EOSE live delivery with profile unanswered. `--arrows` separately checks
Down/Up navigation. These checks retain first-slice scope; selected threads and
full history interaction remain deferred.

`dev/check-sdk SDK_CHECKOUT FULL_SDK_SHA` retains committed-snapshot, metadata,
lock, headless and TUI-unit guards. It builds archived app against candidate SDK
in its own target, then runs both PTY modes against that exact binary with fresh
scratch outputs. Replay candidate SDK revisions after independent review; normal
pushes and pull requests retain the app pin. See [SDK replay](../AGENTS.md#sdk-replay).

Suite derives from independent v5 acceptance and fault controls. Queued-shutdown
tests adapt to Python 3.12's connection count and Python 3.13's transport tracking.
Expected process completion uses a bounded loop with one poll per iteration,
followed by final PTY draining. Scripted exit-between-polls tests preserve final
BIDI rejection, status, termios, mode, deadline and relay checks. Live-result
waits still reject premature exit; quit requires a running child.

Fixture bytes are sealed in the checked-in
[fixture manifest](../dev/fixtures/manifest.json). Runner verifies declared SHA-256
hashes before starting cases. These seals detect byte changes; the actual app's
SDK ingestion path verifies signed cache and live events. Changed fixtures or
expectations require independent review; preserve failing inputs and logs before
edits.

## PTY process ownership

Driver API changed for downstream test authors. `Terminal` owns the child wait
and spawned process group. Use `poll_exit()` to observe completion and
`exit_status` for observed status. `wait_exit()` validates exit and terminal
restoration; it leaves the leader unreaped. `child.returncode` becomes available
after `close()`. The checker uses this non-reaping API for every exit observation.
Linux `waitid(WNOWAIT)` keeps the leader PID reserved until group cleanup.

Always use the context manager or call `close()`, including after observation or
assertion failure. Finish helpers retain bounded waits and final PTY draining.
Cleanup signals the owned group before reaping its leader with a two-second wait,
then closes descriptors. Repeated close after reap never signals the old PGID.
Partial constructor failures attempt all acquired-resource cleanup; teardown
errors remain failures.

Do not call `child.poll()`, `child.wait()` or `os.waitpid()` yourself. No other
thread or SIGCHLD handler may reap this child. Detected external reaping fails
with ownership loss and closes descriptors without signaling the numeric PGID.
Remaining descendants cannot be safely reclaimed by that old identifier. Future
thread tests must keep one wait owner; descendants must stay in the spawned
process group. Inert controls exercise external reap, repeated/error cleanup and
real same-group descendants, using pidfds to observe descendant death safely.

## Ghostty capture

![Cached synthetic notes in Ghostty](ghostty-cache.png)

Original capture at app commit
`bd2ff9fde3f4268ed1c52195f0ffb5c1b537a664`, Ghostty 1.3.1, private
KWin/Xwayland session. Loopback relay unavailable; cached notes remained visible.
Associated trial recorded app and Ghostty exit 0 after SIGINT to app. Image
shows cached rendering; trial exit records support signal shutdown. Ghostty
keyboard navigation, live delivery and native Wayland require separate evidence.
Automated PTY checks run without a GUI.

Original PNG SHA-256:
`216aa4ae15e49898491d178b64ddd97d5cb65d08e10b32aab0fee6456d7afb80`.

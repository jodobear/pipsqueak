# Terminal regression checks

Linux, Python 3.12 or 3.13, standard library only. Run from repository root.
Rust toolchain and SDK pin stay in Cargo files. Use owned ephemeral loopback;
no public relay or real keys needed. Fixtures contain signed synthetic events.

```sh
python3 -B dev/test-check-sdk.py
python3 -O -B dev/test-check-sdk.py
python3 -B dev/test-terminal.py
python3 -O -B dev/test-terminal.py
python3 -B dev/test-thread.py
python3 -O -B dev/test-thread.py
set -euo pipefail
app_id=$(python3 -B dev/sdk_replay.py native-id)
binary=$(cargo build --locked --bin applecider-timeline --message-format=json-render-diagnostics |
  python3 -B dev/sdk_replay.py executable "$app_id")
work=$(mktemp -d "${TMPDIR:-/tmp}/timeline-terminal.XXXXXXXX")
python3 -B dev/check-terminal --out "$work/keys" -- "$binary"
python3 -B dev/check-terminal --out "$work/arrows" --arrows -- "$binary"
python3 -B dev/check-thread --out "$work/thread" -- "$binary"
python3 -B dev/check-reconnect --out "$work/reconnect" -- "$binary"
```

Native checks use Cargo's reported executable after the final binary build.
The validator checks package, manifest, source, binary target, test profile,
executable permissions and containment in Cargo metadata's target directory.
Custom target directories and explicit native `CARGO_BUILD_TARGET` stay valid.
No executable path is inferred from the build profile or target triple.

Each runner output directory must be new. Inspect `results.json`; command exits
nonzero on failure. Captured terminal bytes stay in `terminal.bin` files.
Never print those files to a terminal. Remove owned scratch directory after
review. CI uses separate ephemeral output directories and removes them on exit.

Self-tests exercise inert good/fault peers, VT parser, exact relay filters and
IDs, diagnostics, cleanup and queued shutdown callbacks. Both interpreter modes
must pass. Actual native acceptance covers three cached notes, visible selection,
resize/narrow quit, signed hostile content, invalid-cache refusal before contact,
and post-EOSE live delivery with profile unanswered. `--arrows` separately checks
Down/Up navigation. I1 checks retain original cases. Additive I2 checks cover Enter/Escape, selected
roots, narrow filters, cross-author/hostile replies, feed progress during and after
thread, invalid/retired frames, source hints and shutdown. Full history remains
deferred.

Run `dev/check-sdk SDK_CHECKOUT FULL_SDK_SHA` after the pinned checks.
Replay uses committed snapshots and runs Cargo locked and offline. Populate
the native cache first. Cargo metadata checks the archived app and its SDK
path without fetching other targets. `cargo pkgid` must find one SDK.
`cargo tree` must show that exact path and version as a direct normal
dependency for the configured target.

After the headless, TUI and selected-thread tests, Cargo reports the default
binary in its build JSON. Both PTY modes and the selected-thread check use
that executable inside the private target directory. An explicit native
`CARGO_BUILD_TARGET` works too. The replay controls use tiny local crates to
check SDK selection and executable identity. See [SDK replay](../AGENTS.md#sdk-replay)
for review and manual runs.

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

## Selected-thread gates

`cargo test --locked --lib tui::thread_tests` runs actual caller handlers with
public SDK, managed transport and deterministic connector. CI/replay reject empty
selection. Gate pauses time, withholds all completion frames, witnesses pending
future before Escape, then checks demand retirement. Unseen signed old-ID frame
must leave exact store IDs/revision unchanged. Fresh primary control uses original
subscription. Captured SDK snapshot/status callbacks released after B/feed/stop
must remain inert; primary rows already committed remain legitimate.

Connector rejects unexpected URLs before contact. Factory records relay lookups;
exact configured source set must remain unchanged. Frozen cross-author and hostile
fixtures include unauthorized relay hints. Actual SDK verifies original fields.
Signed hints fix the PTY sentinel at `127.0.0.1:43973`. Each thread case waits
up to five seconds for exclusive use before launching its child. If the port
stays busy, free it and rerun the check. Only this hint is monitored.
Peer CLOSE receipt order proves order, not pending demand or cancellation
cause. Deterministic gate supplies separate evidence.
Cancellation-disabled and callback-generation-disabled mutants must
fail these scoped regressions.

I2 self-tests use standard temporary directories, independent of checkout layout.
No implicit `evidence/` directory required. Optional `I2_THREAD_EVIDENCE=/path`
writes normal/optimized JSON summaries into explicit destination. Frozen fixture
seals remain in `dev/fixtures/i2-thread-manifest.json`; I1 assets unchanged.
Logical checker controls do not replace actual SDK/PTY trials.

Limits: legacy/unmarked NIP-10, nested expansion, overflow/history, rapid A/B/A,
tiny thread layouts and Ghostty thread interaction need further evidence. Native
PTY checks preserve existing signal/output-error cases. GUI evidence separate.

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

## Opt-in reconnect acceptance

`dev/check-reconnect --out NEW_DIRECTORY -- BINARY` runs an explicit binary
under owned PTYs. Default and explicit-zero policies prohibit reconnection.
A retry while a thread is open must preserve the exact author/kind/limit filter, avoid
profile retries, retain cache and accept fresh feed content. A second disconnect
exhausts the lifetime budget. Nostr CLOSED stays terminal. Every case checks
stop, process exit, terminal restoration and socket retirement. The selected
thread case runs with reconnect enabled, retaining close/feed progress and stale
callback checks. The combined case closes the thread after reconnect and sends
stale subscription frames on the new transport before fresh feed progress.
A separate two-source case verifies the last reporting source and outcome,
persistent unresolved coverage and warning-first narrow rendering. Coverage
remains unresolved; no timing or speed claim.

An isolated KWin virtual-display Ghostty trial exercised Enter/Escape thread
open/close, feed arrival, one reconnect and `q`. App, Ghostty and compositor
exited zero; saved termios matched and relay sockets retired. Private HOME,
runtime directory, D-Bus session and display excluded the user's session.
Rootless Xwayland image capture failed with `X_GetImage BadMatch`, so this
trial establishes functional interaction and cleanup, not visual acceptance.

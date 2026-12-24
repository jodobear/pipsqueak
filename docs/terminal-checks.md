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
binary=$(cargo build --locked --bin pipsqueak --message-format=json-render-diagnostics |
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

`dev/check-hierarchy` also compares every visible row at 120×28 after explicit
profile and live EOSE barriers, including blank rows, typed status and selected
reverse style. Its 13×8 comparison fixes the signed root's wrapping, unresolved
warning and selection separately. These comparisons supplement the existing
thread, resize, stale-callback and cleanup assertions. They are not pixel tests.
The status or warning and complete final help row must appear in the same wait
before comparison. A partial PTY read is not a complete frame. The original
identity-arrival case keeps both remote requests pending; a separate process
checks the post-EOSE layout.
Run `python3 -B dev/test-layout.py` and `python3 -O -B dev/test-layout.py` for
checker controls covering stale rows, reordered content, missing selection style,
wrong dimensions with otherwise valid content, a lost narrow warning and splits
immediately after status/warning text or within the final row.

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

## Release display latency

Two 12-process campaigns used unchanged app `ab1f5202c32acd2d452238b1ca9bef5c697ab26a`
and its locked SDK pin. Only the corrected after-read campaign measures signed-note offer to completed
PTY-frame receipt. Initial timestamps precede the final read. Neither measures
physical display. [All 24 samples](tui-display/samples.csv) retain
individual delays, q-to-observed-cleanup times, idle CPU ticks and context switches.

| Campaign | Timestamp | Offer-to-observation min / median / max ms | q-to-observed-cleanup range ms |
|---|---|---:|---:|
| Initial | Just before final read | 0.776 / 3.778 / 29.786 | 5.292–14.018 |
| Reversed repeat | After final read, before parsing | 0.649 / 2.666 / 7.877 | 5.296–7.052 |

![Signed-note offer to complete PTY-frame receipt](tui-display/latency.png)

`Projection` already wakes `interact` through `Notify`. The 50 ms tick checks
resize and standalone Escape. These observations do not identify tick-bound
live-note latency or justify a scheduling change. First-campaign timestamps
were sampled just before the final read and do not timestamp completed receipt.
Keep their spread separately rather than combine distributions
or infer an improvement. Shared-host scheduling and observer overhead remain.
Neither campaign changes runtime, polling, output policy, limits or deadlines.

Reproduce with Rust 1.100.1, release optimization, debug 0, locked/offline Cargo,
two build jobs on CPUs 9–11, a distinct Cargo target, and the Cargo-reported
executable. Client uses CPU 8 with two Tokio workers. Executable SHA-256 was
`1ea1adfc62fd62feadbd9e2f5e1c56ce485591b9422917c28f89b539f450c476`.
Use the sealed `dev/fixtures/cache.jsonl` and `bundle.json` with the existing
independent `Case`, `Relay`, controlling `Terminal`, and VT observer. Terminal is
120 columns by 28 rows, continuously drained through readiness notifications.
Profile budget remains 15 seconds; no profile response is released.

After cache presentation, release relay admission, send live EOSE, and await its
presented status. Sample process CPU ticks and context switches across two quiet
seconds. Offer the signed `after` note after delays 0, 1, 24, 49, 51 and 75 ms,
twice in fresh processes; repeat in reverse order. Delays are relative to that
quiet interval, not internal tick phase. Timestamp immediately before EVENT send
and immediately after each PTY read, before VT parsing. Require the newest
clear-screen frame to finish through row 28's final reset and contain exact signed
content, timestamp and author prefix. Bind these to the fixture ID; TUI does not
render an event ID. Verify those fields in the captured frame itself, not text
concatenated from earlier frames. No note may be visible before offer. Missing
completion within two seconds fails. Then send q and require exit 0, socket
retirement, restored termios and terminal modes.

Each run recorded 40 voluntary context switches across two seconds, consistent
with existing 20 Hz resize checks. CPU used 0–1 ticks at 100 ticks/second;
involuntary switches ranged 22–80. These are leader-thread `/proc` counters,
not whole-process CPU/wakeup totals. Concurrent SDK builds on other CPUs
overlapped both campaigns; independent Python controls also ran on CPUs 9–11
during part of collection. These were shared-host measurements, not quiet-host
measurements. The q metric ends after observed process cleanup/finish, including
the driver's 5 ms exit polling, termios checks and socket-readiness checks; it
is not a kernel process-exit timestamp.

Withholding EVENT failed the observer deadline and reaped its child. All 24
positive frame hashes and raw signed metadata passed independent post-audit.
Release navigation, hostile-content, invalid-cache and post-EOSE PTY checks
passed; Python terminal controls passed 94 cases in both interpreter modes.
An earlier sandbox-only attempt could not create loopback sockets and is excluded.
Existing stalled-frame/stop/restoration controls remain unchanged. No stalled
reader timing or general user-latency promise follows from these draining cases.

## Hierarchy and narrow coverage

`python3 -B dev/check-hierarchy --out NEW_DIRECTORY -- BINARY` adds three real
PTY cases using the existing sealed signed fixtures. Selected ID preview stays
in the summary through live insertion and follows explicit newest navigation.
Author/time metadata immediately precedes signed content; source status stays
in the footer. Direct-thread title retains root identity and maximum depth 1; root metadata
labels depth 0 and indented replies depth 1. Enter on
a reply followed by close must not create broader demand. j/k and both arrow
directions must repaint thread selection without remote updates. Feed progress
continues after return. Existing thread/callback/sanitization checks remain.

After actual disconnect, widths 20, 13, 8 and 2 preserve unresolved coverage.
The full warning remains where it fits, compact `! unresolved` becomes `!` at
very small widths, and selected `>` remains distinct. A one-row case prioritizes
the unresolved warning. One-column display remains insufficient for the marker
under the reserved last-column margin; quit still works. Deterministic frame
checks also replace the feed while a thread is open, so its root breadcrumb
cannot accidentally follow the new feed selection. These checks run in native
CI and committed SDK replay alongside all previous cases.

## Combined startup history

`python3 -B dev/check-history --out NEW_DIRECTORY -- BINARY` runs the combined
cached-feed, two-source history, sibling live, direct-thread close and reconnect
path in one actual PTY. It also runs as `history-live-thread` within
`dev/check-hierarchy`. Repair EOSE stays withheld while a sibling live note and
reply render. Closing the thread must leave repair active, preserve selection,
reject an unseen old-subscription event and retain subsequent feed progress.
Both peers stay explicitly granted; no signed hint grants contact. Final quit
checks terminal restoration and owned socket/process cleanup. History footer
stays unresolved across later profile, thread and reconnect updates. This does
not establish complete history or provide automatic continuation after restart.
Ghostty evidence remains separate from PTY acceptance.

The same gate also opens six and eight explicitly granted sources. It holds every
feed and profile refresh plus one serial history page pending, then requires one
exact root-specific reply request on every source. Closing the thread must retire
all reply requests while history and primary reads remain active; a sibling feed
must still advance. Quit checks terminal restoration, zero hint contacts and all
source sockets retired before fixture cleanup. These cases protect availability
at the maximum read overlap, not throughput or complete reply coverage.

The combined case also delivers signed first/newer profiles through the existing
finite refreshes. It requires the new escaped name, rejects stale and invalid
metadata, clears unreadable current data and rejects a signed late profile on a
retired subscription. Author prefix and selected event ID stay independent of
name claims. Exact reply selection is observed before close. Post-reconnect
progress uses an event absent from earlier frames. Raw relay logs retain stale
injections, and both peers must retire before forced fixture cleanup. An active
fake sibling must fail the bounded retirement checker.

The combined history gate validates exact history ranges and one filter per
request after shutdown drain, checks the full capture for stale text, and verifies
final source/hint contact counts and retirement. Altered receipts must fail these
checks. Teardown fault controls inject close and evidence-write errors separately
and together, with and without a body failure; every peer close must be attempted
before any evidence write, and every failure must remain observable.

## Full selected note

`python3 -B dev/check-scroll --out NEW_DIRECTORY -- BINARY` checks the signed long
Unicode fixture through a real PTY. It requires text past the summary limit,
scroll bounds, stable ID/offset through feed progress, narrow unresolved warning,
resize, return and terminal/socket cleanup. Repeat with Python `-O`. The native
`full_note_scroll_is_bounded_unicode_safe_and_selection_stable` test checks tiny
widths, saturation, sanitization and content beyond 4096 characters.

Full-note acceptance also requires an independently reverse-styled selected row
and final 1/0 source/hint contacts after teardown, exactly one feed and one profile
filter, no late peer errors and zero remaining work. Eighteen altered final/style
controls run before launching the child. The native cache-bound test reconstructs
control-heavy and combining text at narrow widths and checks frame-byte bounds,
cache reuse, ordered scroll saturation, clamped selection and quit before layout.

The batch regression repeats `vJt` and separate `bJt` batches, requiring both
feed and child scroll work drained before standalone Escape. Empty hidden views
must not reflow. Tiny-frame tests inspect actual feed and reply output at 2–6
columns, including a visible `?` at width 2 for a wide glyph. Existing one-row
warning priority remains mandatory.

## Nested conversations

Run `python3 -B dev/check-nested --out NEW_DIRECTORY -- BINARY` and repeat
with `python3 -O -B` and a fresh directory. Signed fixtures cover replies
before parents, conflicting branches, the direct view, an old request after
EOSE and a new request on reopen. The terminal must show a depth-three chain
and fresh primary progress. The peer checks the exact five filters and CLOSEs.

## Unsigned replies

Run `python3 -B dev/check-compose --out NEW_DIRECTORY BINARY` and repeat
with `python3 -O -B` using another new directory. Check the review against
the exported fields, mode and wall clock. The suite covers direct, nested
and full-note selections, late file conflicts, interrupted input, narrow
review, timed Escape inside a paste opener, ignored editing keys and return
to normal typing.
It checks the entire terminal capture for pasted text, mode restoration,
request retirement and denied hint contacts.

## Retained page navigation

Run `python3 -B dev/check-pages --out NEW_DIRECTORY -- BINARY`, then repeat
with `-O`. The real PTY case visits three retained windows with timestamp ties,
checks bounds and a stable selected ID through a fresh arrival and resize,
requires the narrow unresolved marker, returns to newest and checks final exact
feed/profile scope, 1/0 contacts, zero remaining work and terminal cleanup.
The four native `pages::tests` cover every retained ID in canonical rank,
arrival anchoring, retained selection and empty/evicted bounds.

After a fresh arrival before an anchored window, newer navigation ends each
window at the previous start. The final newest window can contain fewer than
50 notes; `g` restores the full newest window. The permanent regression rejects
repeated boundary IDs, and PTY acceptance checks partial-window back navigation.

## Explicit author and manual history controls

Run `python3 -B dev/test-interactive.py` and repeat with `-O`. Five offline tests
reject altered request scopes and integer types, wrong author/time metadata,
missing content, wrong selection style, incomplete frames and false progress.

Build `cargo build --locked --example library-tui`. Run
`python3 -B dev/check-interactive --binary BINARY --library-tui-binary EXAMPLE_BINARY --out NEW_DIRECTORY`,
then repeat with `-O` and a fresh directory. This separate gate preserves the
existing four hierarchy case names. Its ten process cases cover:

- Unconfigured author/history keys create no extra demand.
- Explicit secondary open, signed primary profile isolation, independent live
  progress, close, primary reconnect, old-ID injection and fresh reopen.
- Shared disconnect with the secondary visible. Check both outcomes at 80
  columns, complete timestamps at 30 and 34, the 13-column warning and
  primary selection after returning.
- Rapid `aba` reopen while secondary data is withheld. Require the old CLOSE,
  a different new request ID and selection after a trailing `j` before releasing
  fresh secondary data. A native batch control also covers `aba` from the feed.
- The same signed-profile and secondary lifecycle through public `run_tui` with
  no TUI routing flag in its parsed config, using the library example.
- Six and eight sources admit every feed, profile and root read while the first
  source also holds an explicit secondary and one manual history request.
- Busy history keys cannot queue the next page. A second explicit key can expose
  a same-second gap and authorized repair while primary progress continues.
- Idle time expires the original history deadline without a key. An exhausted
  request budget stays terminal. Later keys cannot restart either traversal.
  They also cannot replace the terminal outcome with a claimed request status.

Each case uses complete final-row frame barriers, exact scoped requests and
owned process/socket cleanup. The pending-repair case also checks the narrow
unresolved warning and retained selection. Terminal restoration and all prior
stop/output-pressure tests retain their existing deadlines. No public contact
or implicit repair is permitted.

## Reply from another author’s page

Run `python3 -B dev/check-reply-pages --out NEW_DIRECTORY -- BINARY` and repeat
with `-O` in a fresh directory. Both cases open row 51 on a secondary feed
and receive a primary event while editing. One exports from the full note.
The other selects a nested reply. Require the reviewed author, root, parent,
timestamp and text to match the unsigned file. Check each subscription closes
and the hint receives no contact.

## Wide feed reading pane

At 120 columns and 12 rows or larger, the feed reserves 18 columns for existing
navigation hints and a two-column divider. Notes use the remaining width, with
three preview rows and a blank row between cards. The last card can show fewer
preview rows when its heading and at least one body row fit. A lone remaining row
does not start a card. The selected heading alone is
reversed. Header, coverage warning, status and shortcut rows keep the full width.
At smaller sizes, in threads, full notes and the active editor, the existing layout stays.
An idle `--draft-author`/`--draft-out` configuration keeps the feed pane; cancel
restores it without changing selection.

The sidebar does not add routes or keys. In the configured secondary feed,
`g` still closes the child and returns to the primary newest page. `b` returns
without changing the primary selection. Author labels still come from verified
keys; a primary profile name cannot label the secondary author.

Run `python3 -B dev/test-layout.py` and `python3 -O -B dev/test-layout.py`, then
`dev/check-hierarchy` with the built executable. The checker compares every row
at 120×28 and 80×24, including the reading pane's selected style and the unchanged
13×8 warning. Unit checks cover the 119/120-column and 11/12-row boundaries.

## Mouse selection and restoration

Run `python3 -B dev/check-mouse --out NEW_DIRECTORY -- BINARY` and repeat with
`python3 -O -B`. Run `python3 -B dev/test-mouse.py` and its `-O` variant for six independent
checker controls. Four actual PTY cases check keyboard/body-click ID and own-row
reverse-style equivalence, inert legacy and malformed reports, editor text and
cancel, SIGTERM, and a checkpoint conflict created after admission. Every case
checks reporting modes 1000/1006, restoration, final feed/profile-only wire
scope, peer retirement, zero hint contacts and child cleanup. Motion modes stay
off. The save-error case retains the occupied file and requires the checkpoint
diagnostic. No mouse action opens a remote request.

Run `cargo test --locked --lib mouse` for deterministic frame invalidation,
fragmentation across ticks, bounded malformed tails, legacy coordinates, paste
boundaries, command capacity and separate draft confirmation. Timed Escape and
its first following bracket have separate existing-tick boundaries. Tests keep
both sides of that boundary and document when local paging can already occur.

Home replacement has its own nonempty SDK suite, `SDK_SUITE refresh`, running
`cargo test --locked --offline --lib refresh::tests`. It follows `home-live`;
the headless, follows, home, offline, TUI and selected-thread suites remain.
Run `dev/check-home` in both Python modes for the signed two-source refresh
refusal, retained old-feed progress, explicit retry and replacement cleanup.

# Historical terminal observations

These reports describe the revisions named below. Current commands and acceptance
live in [terminal checks](terminal-checks.md); measurements do not establish
current platform support or general latency guarantees.

## Cached terminal capture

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

## Reconnect interaction trial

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

# Development checks and measurements

Run from the repository root at the pinned SDK revision.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
cargo test --locked --doc
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps
```

Native terminal checks discover the pinned binary from Cargo JSON after the
final binary build. Custom target directories and explicit native targets work.
See [terminal commands](terminal-checks.md).

### Headless harness

Headless harness acquisition has a 15-second absolute deadline, 8192-record and
4 MiB byte budgets, a 256 KiB line cap and the existing three-second read deadline.
Finish has one three-second deadline for stop, terminal record, exit and EOF.
Failures kill and reap the owned child within a separate three-second cleanup
bound. These harness limits do not change product history deadlines.

### Choose checks for a change

| Change | Focused checks before full CI |
|---|---|
| Feed, history, output or checkpoint behavior | Relevant Rust cases in `src` and `tests/headless.rs`; for terminal behavior also run the [actual-binary checks](terminal-checks.md). |
| Terminal layout or input | `dev/test-layout.py`, `dev/test-terminal.py`, `dev/test-thread.py`, `dev/test-home.py` or `dev/test-mouse.py`, as affected; repeat with `-O`, then use the corresponding actual-binary runner. |
| SDK selection or native result parsing | `python3 -B dev/test-check-sdk.py` and `python3 -O -B dev/test-check-sdk.py`. |
| CI selection or shared helpers | Offline pin and decision checks in [AGENTS](../AGENTS.md#ci-selection-and-shared-helpers); workflow/policy changes require full CI. |
| Release preparation | `python3 -B dev/test-release.py`; follow [release preparation](RELEASING.md) for actual artifacts. |
| SDK compatibility | Pinned native checks first, then [committed SDK replay](../AGENTS.md#sdk-replay). |

Use the existing cases to choose a focused run; this table does not replace
required CI. CI runs the full native/terminal route for code or ambiguous changes.
Only qualifying guidance changes use the [scoped route](../AGENTS.md#ci-selection-and-shared-helpers).

### Test fixtures and failure diagnosis

Use owned loopback relays and synthetic signed events. Tests need no real keys
or public relay contact. Disposable signing keys come from the test library;
one fixed fixture is the published [NIP-13 mined note](https://github.com/nostr-protocol/nips/blob/master/13.md#example-mined-note).

A redirect regression must identify the operation receiving HTTP 302. A fresh
finite operation must fail specifically on 302 within its existing 1000 ms
budget. A different operation waiting in transport cooldown is not redirect proof.
Keep original failures when investigating timing or cleanup. Harness limits above
are test bounds, not product deadlines. Actual terminal-emulator observations
remain separate from [automated PTY checks](terminal-checks.md).

## Measurement evidence

[Historical SDK adapter costs at the report's pinned revision](live-cost-replay.md) covers release, verification and slow-reader observations.

[Conditional 512-event SDK comparison and Rust-only warm-read pilot](live-timeline-evidence.md).
Raw sample arithmetic, tracked charts and limits; external SDK adapters, separate from CLI behavior.

[Output-pause recovery and work evidence](timeline-recovery.md) covers separate
SDK adapter diagnostics and narrow historical E1 cached-page observations.

[Larger SDK comparisons](scale-timeline-evidence.md),
[terminal observations](terminal-evidence.md) and
[CLI output observations](output-evidence.md) retain historical revisions and limits.

Release policy, candidate workflow and publication setup: [Releases](RELEASING.md).

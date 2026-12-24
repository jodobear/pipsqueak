# Terminal regression checks

Linux, Python 3.12/3.13, pinned Rust toolchain. Run from the repository root with owned loopback
peers and synthetic signed fixtures. No public traffic or real keys.

## Build and run

Select the executable from Cargo JSON, not a guessed target path. Custom native targets and target
directories work.

```sh
set -euo pipefail
app_id=$(python3 -B dev/sdk_replay.py native-id)
binary=$(cargo build --locked --bin pipsqueak --message-format=json-render-diagnostics |
  python3 -B dev/sdk_replay.py executable "$app_id")
work=$(mktemp -d "${TMPDIR:-/tmp}/pipsqueak-terminal.XXXXXXXX")
python3 -B dev/check-terminal --out "$work/keys" -- "$binary"
python3 -B dev/check-terminal --out "$work/arrows" --arrows -- "$binary"
python3 -B dev/check-thread --out "$work/thread" -- "$binary"
```

Use a new output directory for every invocation. Inspect result JSON and exit status. Captures
contain untrusted terminal bytes: never print `terminal.bin` directly. Remove only owned scratch
after review.

Repeat affected runners with `python3 -O -B` and different output directories. CI's [native
workflow](../.github/workflows/native.yml) is the complete command inventory; the table below
selects focused checks, not substitutes for CI.

| Runner after `python3 -B` | Arguments | Task |
|---|---|---|
| `dev/check-terminal` | `--out DIR [--arrows] -- BINARY` | Feed, hostile text, input and shutdown |
| `dev/check-thread` | `--out DIR -- BINARY` | Direct replies, stale callbacks and primary progress |
| `dev/check-reconnect` | `--out DIR -- BINARY` | Typed retry policy and independent source outcomes |
| `dev/check-hierarchy` | `--out DIR -- BINARY` | Exact wide/narrow frames and combined history |
| `dev/check-history` | `--out DIR -- BINARY` | History, repair and six/eight-source overlap |
| `dev/check-scroll` | `--out DIR -- BINARY` | Full-note scrolling, Unicode and retention |
| `dev/check-nested` | `--out DIR -- BINARY` | Verified parent chains and bounded replies |
| `dev/check-compose` | `--out DIR BINARY` | Exact unsigned review and safe file export |
| `dev/check-pages` | `--out DIR -- BINARY` | Retained windows, ties and arrival anchors |
| `dev/check-interactive` | `--binary BINARY --library-tui-binary EXAMPLE --out DIR` | Secondary author and manual history |
| `dev/check-reply-pages` | `--out DIR -- BINARY` | Reply export from secondary retained pages |
| `dev/check-mouse` | `--out DIR -- BINARY` | Selection-only clicks, parser and restoration |
| `dev/check-home` | `--binary BINARY --out DIR` | Live Home, author detours and refresh |
| `dev/check-offline` | `--binary BINARY --out DIR` | Immutable local reader and refusals |

Build `EXAMPLE` with `cargo build --locked --example library-tui`. For checker controls, run the
corresponding `dev/test-{layout,terminal,thread,interactive,home,mouse,offline}.py` in both Python
modes. Use existing assertions as the behavioral inventory.

## Selected-thread gates

Native CI verifies the three named `tui::thread_tests` from the library run once. Manual [SDK
replay](../AGENTS.md#sdk-replay) keeps its separate selected-thread suite. Empty, missing,
duplicate, ignored or incomplete selections fail.

These tests distinguish pending SDK demand from peer CLOSE receipt. Neither CLOSE ordering nor a GUI
capture alone proves cancellation. Keep fixture seals in `dev/fixtures/*manifest.json`; SDK
ingestion verifies signatures. Expectation or fixture changes need independent review and preserved
failing inputs.

The signed unauthorized hint uses `127.0.0.1:43973`. Each thread case waits up to five seconds for
exclusive use. Do not bypass that guard. Optional `I2_THREAD_EVIDENCE=/path` writes checker
summaries. Replay must bind exactly one archived SDK through Cargo metadata, `cargo pkgid` and its
direct normal dependency in `cargo tree`.

## PTY process ownership

`Terminal` owns child waiting and its process group. Use its context manager or always call
`close()`, including on failure.

- Observe with `poll_exit()`, `exit_status` and `wait_exit()`. The last validates restoration but leaves the leader unreaped. `child.returncode` becomes available after `close()`.
- Never use `child.poll()`, `child.wait()`, `os.waitpid()` or another reaper. Linux `waitid(WNOWAIT)` reserves the PID until owned group cleanup.
- Cleanup signals the group before reaping with a two-second bound, then closes descriptors. Repeated close must not signal the old PGID. External reaping loses ownership; the numeric PGID is then unsafe to use.
- Keep descendants in that group. Attempt all acquired-resource cleanup; teardown failures remain failures.

Require a complete frame, including final help/status row, before comparing cells and selection
style. Partial reads and peer CLOSE are not redraw barriers. PTY checks establish cell/input
behavior; separate real-terminal checks establish visual behavior. Historical captures and
performance limits live in [benchmarks](BENCHMARKS.md).

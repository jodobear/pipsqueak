# Terminal controls

Add `--tui` to [author reads](usage.md) or [Home](home.md). Requires terminal stdin/stdout. Loopback
author cache verifies and renders before contact. [Offline](offline.md) supports local browsing
only.

| Task | Keys |
|---|---|
| Move older/newer | `j`/`k`, Down/Up |
| Full selected note / scroll | `v`, then `J`/`K` |
| Direct / nested replies | Enter or `t` / `n` |
| Back one layer | `b` or Escape outside editor |
| Retained older/newer page | `[` / `]` |
| Primary newest, clear arrival count, close children | `g` |
| Configured secondary / authorized manual history | `a` / `h` |
| Live-Home author / list refresh | `u` / `r` |
| Unsigned reply, if configured | `c` |
| Quit | `q` outside editor; Ctrl-C/D even inside |

## Terminal feed

Summary labels author/time separately from text, selected ID by 12-character preview, source status
by `Status:`. Selection follows event ID; arrivals count newly observed IDs since startup/`g`, not
necessarily skipped revisions. Names are untrusted profile claims, never routes. Current unreadable
signed profile clears its old name; stale/invalid profiles cannot replace it. Existing finite
profile refreshes supply the local watch, no extra request.

At ≥120 columns and ≥12 rows, feed reserves 18 navigation cells plus two-cell divider. Cards show
metadata and up to three text rows; a partial last card requires metadata plus one body row. Only
selected heading reverses. Threads, full notes, active editor and smaller grids retain compact
layout. Idle draft configuration does not disable the pane.

### Mouse selection

Unmodified left press on visible body text selects its verified ID only. Metadata/sidebar/blanks,
wheel/motion/release are inert. No open, request or draft approval. Reports in the editor never
become text/confirmation.

Click eligibility binds to the completed frame at first byte. Resize, view change or pending repaint
invalidates fragments, even A→B→A. Bounded unfinished mouse tails remain inert until `M`/`m`, fresh
Escape, Ctrl-G/C/D or signal. If truncated input swallows `q`, press Escape then `q`.

Lone Escape retains its 50 ms tick. First following `[` waits at most another tick to distinguish
delayed mouse prefix; beyond that paging may already occur, but mouse tails cannot activate
commands. Arbitrary-delay recovery is not guaranteed.

### Signals and small terminals

SIGINT/TERM/HUP request shutdown; handlers precede raw mode. Whole hints fit by priority, never
clipped labels. Warning and quit outrank optional text. Source ended/retry exhaustion survive
sibling updates. Two-row layouts prioritize warning/quit; one row prioritizes warning. Under 20
columns unresolved coverage contracts to `!`, distinct from selected `>`; two columns required with
reserved margin. One-column quit still works.

Author/time fields are whole or omitted; names follow full headings only. Secondary interruption
outranks last primary URL. See [Home compact refresh labels](home.md#explicit-live-home-refresh).

### Full notes and selection

Summaries show two wrapped text lines in compact views. Full note scroll saturates; `v`, Back or
Escape returns to summaries before closing a thread. Retained ID preserves offset, identity change
resets it, resize rewraps/clamps. At ≥2 columns with body space indentation leaves one cell; an
unfit wide glyph becomes `?`. No request from scrolling. Missing retained selection falls back
visibly; Home uses [canonical return rules](home.md#explicit-author-view).

### Conversations

Configured-source finite kind-1 `#e` refresh, existing timeout, root plus ≤49 verified replies.
Direct view depth ≤1; Enter there does not recurse. `n` places nested replies after verified parents
within the same 50-row window. Unmarked/ambiguous ancestry stays out; missing parents hide
descendants. Signed relay hints grant no contact.

| Notice | Meaning |
|---|---|
| `Missing parent` | Marked reply's parent absent |
| `Bounded page` | Full results may exclude parent |
| `Bounded view` | Connected reply omitted by 50-display limit |

No notice proves coverage. Feed progresses behind thread. Back cancels pending refresh/retires
callbacks; accepted rows remain. EOSE ends refresh; reopen explicitly for later replies. In Home
author view use [first-session-only topology](home.md#explicit-author-view).

### Secondary author and reconnect

Configured secondary stays cached until `a`; Back leaves full note, thread, then secondary. Primary
selection/progress persists, secondary never borrows primary profile or retries. Loopback primary
reconnect is opt-in, ≤3 lifetime attempts per source. [Typed policy](resilience.md) preserves
unresolved coverage; neither replay nor retained pages repair gaps.

### Rendering and shutdown

Escape C0/C1, ESC, directional and selected invisible formatting controls in text/diagnostics.
Unicode cell widths apply; complex graphemes vary by terminal. Bounds: 240×80 cells, first 4096
summary characters, 256 status characters. Full text remains available via sparse row index; reflow
costs accepted note size, zero-width runs wrap after bounded scalars so frame bytes scale with
viewport.

One coalesced SDK snapshot and pending frame; partially written frame finishes before replacement.
Two bounded 256-command channels preserve lifecycle order; input waits for capacity while
signals/output/resize continue. Quit behind blocked ordinary input waits for consumption. No contact
before initial cache frame completes; only latest deferred open survives before it.

Shutdown cancels reads, joins owners, allows 200 ms restoration output. Termios restores even if
output fails; failed/blocked escape restoration exits nonzero. Drop attempts fallback. Pipe/device
stderr nonblocking, so saturation may omit diagnostics; regular-file append/shared offsets
preserved. No automatic cache write. [PTY versus real-terminal checks](terminal-checks.md).

## Retained pages

Local windows ≤50, up to 65,536 retained notes per author. Page key clones ≤50 rows; live updates
still process bounded timeline. Newer navigation ends at prior window start, so last window may be
partial; `g` restores full newest primary. Retained ID/older anchor survive arrivals; eviction falls
back. No network/history completeness from paging. JSONL remains newest 50.

## Export an unsigned reply

Loopback only: `--draft-author HEX --draft-out FILE`, lowercase hex, fresh filename in trusted
private directory, different from checkpoint output. Select root on either feed or reply in its
conversation, press `c`.

One line ≤256 UTF-8 bytes; blank, unsafe controls/invalid UTF-8 refuse approval. Backspace deletes
character; arrows/Delete ignored. Escape/Ctrl-G cancels; ordinary `q/h/n` type text. Bracketed paste
ignored; unmarked paste indistinguishable from typing.

Enter reviews exact author/time/kind/original root/immediate parent/text, including escaped trailing
spaces. Resize if incomplete; changed selection invalidates draft. **After complete review, separate
Ctrl-Y saves and exits.** Enter cannot approve.

After shutdown/restoration, private JSONL contains `pubkey`, `created_at`, `kind`, `tags`,
`content`. Hard-link filesystem required; existing files never replaced.
Directory-sync/staging-cleanup failure may leave visible file: inspect before retry. No
signing/publication; separate host must verify intent and obtain fresh approval.

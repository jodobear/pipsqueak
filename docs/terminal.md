# Terminal controls

Start with the [quick start](../README.md) and [mode restrictions](usage.md).
The table covers live feeds. [Offline fixtures](offline.md) support local
browsing only. The [design study](VISUAL_DESIGN.md) includes proposed interactions.

| Task | Keys |
|---|---|
| Move through notes | `j` / `k` or Down / Up |
| Read a [full note](#full-notes-and-selection) | `v`, then `J` / `K` to scroll |
| Read [replies](#conversations) | Enter or `t` for direct replies, `n` for nested |
| Go back one level | Esc or `b` outside the editor |
| Browse [retained pages](#retained-pages) | `[` older, `]` newer, `g` newest primary |
| Explore [live Home](home.md#live-terminal-home) | `u` opens the selected author, `r` refreshes the list from Home |
| Open a configured secondary author | `a` in author mode |
| [Export an unsigned reply](#export-an-unsigned-reply) | `c` with loopback draft options |
| Quit | `q` outside the editor, Ctrl-C even when editing |

## Terminal feed

With `--author`, add `--tui` to either source mode. Requires terminal stdin/stdout. Both use
the same verified ingestion and canonical ordering.
Initially shows up to 50 newest retained notes.
Live home also accepts explicit `u` to view the selected note's author on a new
connection to the first configured source. That source learns the author. No
profile, history or reconnect request is added. See [home mode](home.md#explicit-author-view).
For loopback `--author` reads, cache verification precedes terminal setup. Cached note text reaches terminal
before first network contact. Headless invocation and JSONL stay available
without `--tui`.

Raw alternate screen separates `by` author prefix and `unix` timestamp metadata
from note content. The summary identifies the selected event with a 12-character
ID preview; `Status:` labels the source-status footer. Arrival counts stay visible. Default terminal colors, bold title,
reverse-video selection. `j`/Down moves older; `k`/Up moves newer; `g` selects
newest feed and clears arrival count. Enter opens the selected root with direct replies.
The direct thread title retains the opened root ID preview and maximum depth 1. Root
metadata labels depth 0, direct replies depth 1 with indented content. Enter within
this direct-only view does not recursively open another level. Escape returns
to feed. `t`/`b` provide alternate open/close keys. Outside the editor, `q` quits.
Ctrl-C and Ctrl-D quit even while editing.

### Mouse selection

An unmodified left mouse press on visible note body text selects that verified
note. It does not open a thread, author, link or draft, and makes no request.
Metadata, blank cells and the sidebar do not select. Wheel, motion and release
reports are ignored. Keyboard selection stays available. Mouse reports inside
an active editor do not become draft text or confirmation.

Mouse input is bounded and tied to the completed frame where its first byte
arrived. A resize, view change or pending repaint invalidates a fragmented click.
An unfinished report consumes input until `M`/`m` or Escape, Ctrl-G, Ctrl-C/D or a
signal. If `q` is swallowed by a truncated report, press Escape then `q`.
A lone Escape keeps its 50 ms timer. The first following `[` waits at most one
more existing tick to distinguish a delayed mouse prefix from paging. After that
second boundary paging may already have happened, but a following mouse tail
still cannot activate a command. This does not guarantee arbitrary-delay input
recovery. Ordinary standalone bracket paging is unchanged.

### Signals and small terminals

SIGINT, SIGTERM and SIGHUP also request shutdown. Handlers register before raw
mode entry. Resize uses the existing 50 ms poll when output drains; full-note reflow adds
work proportional to the accepted note size. Small terminals
show `Small screen` unless a primary source ended or exhausted its retry
budget. The feed then shows `Source ended` or `Retry limit` where space permits.
Other sources can still make progress. The shortcut row shows whole key hints
that fit the current view. At 80 columns the feed uses `t` for replies.
In a direct or nested thread, press `b` or Escape to return before paging
or opening another thread. Author and manual history hints depend on the
configured reads. In the secondary feed, a compact warning keeps
`h next page` visible when the primary history state and gap count fit
alongside it. Source warnings take priority. While editing a reply, `h`
enters text and the paging hint disappears.
A narrow note row shortens the author prefix to keep the whole Unix time
or omits the time. If a secondary source stops, its warning takes priority
over the last primary source URL.
If only the status row fits, it includes `q quit` where space permits. Unresolved coverage keeps its full
warning where it fits. Below 20 columns, `! unresolved` contracts to a distinct
`!` warning marker, separate from selected `>`. A one-row terminal prioritizes
the warning. At least two columns are needed for that marker with the reserved
last-column margin; one-column terminals still accept quit.

### Full notes and selection

Thread navigation repaints without waiting for relay activity.
Selection follows event ID during live updates, including older retained pages.
If store retention removes that ID, selection falls back to the remaining window. Arrival count tracks newly observed
IDs since startup or `g`; skipped intermediate revisions need not count.
Feed and thread summaries show two wrapped text lines. Press `v` for the full
selected note, then `J`/`K` to scroll one wrapped line. Offset stops at the first
or last line. `v`, `b` or Escape returns to summaries before closing a thread.
Identity changes reset the offset; live arrivals preserve it while that ID stays
retained. Resize rewraps content and clamps the visible offset. Warning, status
and selection markers retain their priority in narrow windows. Full text uses
the same control-character escaping as summaries; scrolling creates no relay
request. Full-note indentation shrinks to leave one content cell at two or more
columns when body rows are available. A wide glyph that cannot fit that cell
appears as `?`; warning and small-terminal priorities remain unchanged.

### Profile names

Primary-author metadata includes the current signed profile's `display_name`,
falling back to `name`, after the full public-key prefix and timestamp.
Compact rows omit the name.
Names are untrusted claims, escaped with the same terminal rules as note text;
they grant no routing authority. Stale or invalid profiles cannot replace the
current name. A signed current profile with unreadable JSON clears the old name
and shows `profile metadata unreadable`. This local watch uses the existing
finite profile refreshes; it creates no additional relay request or kind-0 follow.
Other authors still display their public-key prefix.

### Conversations

The thread shows the selected root plus up to 49 marked direct replies, verified
through same SDK store. Narrow kind-1 `#e` refresh uses configured sources only,
with existing timeout. Signed relay hints grant no routing authority. Cross-author
replies stay outside author-only feed. Feed arrivals continue while thread open;
`Feed: N new` shows progress. Escape cancels unfinished reply refresh and retires
observer callbacks; accepted historical rows stay retained. EOSE ends finite reply
refresh, so later replies require reopening.

Use `n` on either feed to open nested replies instead. Both views accept a single
root or reply marker for a direct response. The nested view places each reply
after its verified parent and labels the depth. It uses the same finite 50-row
window and shows the root plus at most 49 replies. Missing parents hide their
descendants. Ambiguous and unmarked ancestry stays out of both views. No
additional lookups or permissions come from the thread.

When you open a top-level note, `Missing parent` means a marked reply names
a parent absent from these results. On a full page, `Bounded page` means
the parent may fall outside the window. A mention of a selected reply
alone cannot place a missing branch below it. `Bounded view` means the
50 displayed notes leave out at least one connected reply. Refreshing the
view updates these notices. Coverage can still be incomplete when no notice appears.

[History and explicit repair options](cli.md#bounded-history) also work with `--tui`. Paging runs alongside
feed and reply views. Its persistent footer reports pending work, gaps and
the final outcome. Coverage remains unknown.

### Secondary author and reconnect

With `--secondary-author`, press `a` to open that author. Press `b` or Escape
to leave the full note, then the conversation, then the secondary view.
The secondary title shows primary feed progress. Closing the view preserves
the primary page and selection. No secondary profile is requested or borrowed
from the primary author. Reopen explicitly after interruption. Only primary
feeds reconnect automatically when configured.

For loopback `--author` reads, opt in to primary-feed reconnect with `--reconnect-attempts 1`, up to 3.
Default 0 disables reconnect. The same typed interruption policy and lifetime
budget as headless mode apply. Cached rows and selection remain local across
reconnect; replay does not prove gap coverage. A persistent continuity footer
shows unresolved coverage first, then used retries or exhaustion and the latest
reporting source, including in thread view. Each source retains its own budget. Thread refresh remains finite and does not retry automatically.

### Rendering and shutdown

Untrusted controls, C0/C1, ESC, directional formatting and selected invisible
formatting characters render as literal Unicode escapes. Surrounding text stays
readable. Diagnostics use same escaping. UTF-8 text uses Unicode cell widths;
complex emoji/grapheme layout may differ by terminal. Ghostty visual acceptance
requires separate terminal trial.

Thread lifecycle commands use a 256-entry channel. Terminal reads wait for command
capacity. Author and manual-history commands use a separate bounded 256-entry
channel. Before the first cache frame completes, commands retire local views
and only the latest open view remains deferred. No relay contact occurs before
that frame completes. Afterward, every admitted Open/Close remains ordered. Signals, cache-frame output
and resize polling continue while ordinary input waits. Quit bytes behind waiting
ordinary input become visible as command consumption resumes. Thread callbacks
retain generation checks; updates keep their existing runtime scheduling.

One coalesced SDK snapshot, one pending frame; no render queue or blocking I/O
worker. [SDK store limits](cli.md#limits) still apply. Rendering bounds: 240 columns,
80 rows, first 4096 characters per summary, 256 status characters. Full-note
view caches the accepted selected text and a sparse row index; it rebuilds on
selected ID or width changes. Initial formatting/reflow scales with note size.
Zero-width runs soft-wrap after a bounded scalar count per row, so frame bytes
depend on viewport size rather than note length. No accepted text is discarded. Larger
terminals use upper-left bounded area. Intermediate frames may be skipped;
a partially written frame finishes before replacement. Full output leaves feed
and input polling active. Shutdown cancels reads, awaits both original drivers,
then allows 200 ms for terminal restoration output. Successful restoration
runs once after both drivers settle; Drop handles cancellation or failed
restoration. Saved termios restores even if output fails. Closed/fully blocked
output can prevent restoration escapes from reaching terminal; failed
restoration exits nonzero. Pipe/device stderr writes remain nonblocking, so
saturated stderr may omit diagnostic. Regular-file stderr keeps inherited
append mode and shared offset. No cache writes.

## Retained pages

In either feed, `[` selects the next older retained window of up to 50 notes; `]`
selects a newer window. `g` returns to the newest primary notes. Row ranges count
local retained notes, including same-second ties. Incoming notes preserve a
retained selected ID and older page anchor. A selected ID removed by store
retention falls back to the remaining window. Paging makes no relay requests
and does not prove older history complete. Unresolved coverage stays visible.

The terminal observes up to 65,536 retained notes per selected author. A page key
copies at most 50 rows. Live snapshot updates still process the bounded retained
timeline, so large stores can add update work. JSONL keeps its newest-50 view.

## Export an unsigned reply

Add `--draft-author HEX --draft-out FILE` to the loopback `--tui` command. Use your
public key in lowercase hex and a fresh filename inside a trusted private
directory. Choose a different path for checkpoint output.

Select a top-level note on either feed or a reply in its conversation and press
`c`. Enter one line of up to 256 UTF-8 bytes. Blank text, unsafe terminal
characters and invalid UTF-8 prevent approval. Backspace removes the last character. Arrow and Delete keys are ignored in the editor.
Escape or Ctrl-G cancels. While editing, `q` inserts a letter. Use a terminal
with bracketed paste support. The editor ignores bracketed paste. Unmarked
input is indistinguishable from typing.

Press Enter to review the exact author, time, kind, original root, immediate
parent and text. The quoted escaped copy shows trailing spaces. Enlarge the
terminal if the review does not fit. A changed selection invalidates the draft.
After the entire review appears, press Ctrl-Y separately to save and exit.

After shutdown and successful terminal restoration, Pipsqueak writes a private
JSON line containing `pubkey`, `created_at`, `kind`, `tags` and `content`.
The file requires a filesystem that supports hard links. Existing files are
never replaced. A directory sync or staging cleanup error can leave a visible
draft. Inspect the path before trying again. This command neither signs nor
publishes. A separate host must verify the intent and obtain fresh approval.

# Changelog

## [Unreleased]

- In live home, press `r` for one explicit follow-list refresh. Resolve and stage
  a bounded replacement before committing eligible membership. Keep the active
  feed on failure, report scoped refresh outcomes, and retire old work before
  admitting another generation. Finite home and preview remain finite.

- In live home, press `u` on a selected verified note to open its author on the
  first configured source. This creates one separate bounded connection. Back
  restores the home selection and visible position when retained and space permits.
  Eviction shows a visible fallback while the primary feed progresses.
  No follow-list change, history request or automatic reconnect.

- Select visible note bodies with a left mouse press. Selection grants no network
  request, thread opening or draft approval. Keyboard navigation stays available.
  Truncated reports can consume keys; use Escape then q to quit. After the timed
  Escape boundary, delayed input may already have paged.

- Give wide feeds a separate reading pane at 120 columns and 12 rows or larger.
  Keep existing selection, keyboard commands, source warnings and narrow layouts.
  A final partial card includes metadata and at least one body line.

- Add `--offline DIR --tui` for a trusted private immutable single-author fixture.
  Verify the opened checkpoint generation and strict metadata before presentation.
  Local pages, full notes and quit do not grant network or save permission.
  Preserve unknown versus unresolved coverage and exact saved gap counts.

- Add opt-in `--home --tui` for an initially verified follow list. Keep local pages,
  note authors, nested conversations and source interruption warnings. Initial
  note transport requires timely local leases. No owner profiles, automatic list
  refresh or home persistence.

- Add finite `--home` results from an explicitly scoped verified follow list.
  Keep the original shared deadline, exact author vector and partial source
  outcomes. Empty or incomplete lists start no note work. Machine mode stays finite.

- Add `--follows-preview` for a finite verified follow-list preview from explicit
  sources. Report bounded ordered parts and a final completeness record. Incomplete
  results stay preview-only. This command does not request followed notes.

## [0.1.0]

Use `pipsqueak` in place of `applecider-timeline` for the command and Cargo
package. Change Rust imports from `applecider_timeline` to `pipsqueak`.
Diagnostics now start with `pipsqueak:`. Flags, JSONL records and checkpoint
formats stay unchanged.
Terminal headings now start with `Pipsqueak /`. The repository moves to
`https://github.com/jodobear/pipsqueak`. Update Git remotes and Cargo URLs.

Add `--tui` for the interactive reader. Use either a signed JSONL cache or a
version 1 event store checkpoint. Restoring local data grants no relay access.

- In either feed, press `[` for older retained notes or `]` for newer ones.
  Pages contain up to 50 notes. Press `g` to return to the newest primary page.
  Paging uses local data. It cannot establish complete coverage.
- Set `--secondary-author` to configure a second author. In the terminal,
  press `a` to open that feed on the first configured relay. It has no separate
  profile refresh, history or automatic reconnect. Both feeds share storage.
- Add `--history-manual` to a complete terminal history request to start each
  primary page with `h`. Waiting for input counts toward the original deadline.
  Repair requests share the same budget. Automatic startup remains the default.
- Press `v` to read the full selected note. Scroll wrapped lines with `J` and
  `K`. Return with Escape. New arrivals preserve the selected ID when retained.
- Press Enter for direct replies or `n` for nested conversations. The verified
  window holds the selected note and up to 49 replies. Missing ancestors can
  hide replies. Reopen after the relay finishes its response to refresh.
- To export an unsigned reply, specify `--draft-author` and `--draft-out`.
  Press `c`, enter one line of up to 256 UTF-8 bytes, then press Enter to review.
  After the full review appears, press Ctrl-Y separately. Use a fresh filename
  in a trusted private directory on a filesystem that supports hard links.
  Pipsqueak never signs or publishes.

Build with Rust 1.100.1 on Linux x86-64 GNU. This version targets
`x86_64-unknown-linux-gnu` and uses the exact Applecider revision in Cargo.lock.
Use explicit loopback sources only. Coverage can remain incomplete after
reconnect or history repair.

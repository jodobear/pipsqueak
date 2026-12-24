# Pipsqueak terminal design

Open the [study](design-study.html) locally. On Following, select a note, switch layouts,
then press Space, `a`, Enter, Esc, Esc. Return to the same note and layout
with one more home arrival.

These are proposals with synthetic names and data. The study makes no requests
and saves nothing. See [current controls](../README.md#terminal-feed).

## One feed, three layouts

![Inspect explains the selected note beside the feed](tui/inspect.png)

| Layout | Use | Keep stable |
|---|---|---|
| [Read](tui/following.png) | Give text the most space. Show age, author and key prefix. | Select by event ID. A name never determines the read target. |
| [Scan](tui/scan.png) | Align age, author and one-line excerpt. Preview the selection below. | Long text never pushes the next row away. |
| [Inspect](tui/inspect.png) | Explain the match. Separate configured sources from observed relays. | Show unknowns. Never fetch on focus. Move details below on narrow screens. |

Give each feed its own layout. Try Narrow and Monochrome independently.
Reset study restores defaults. Keep appearance, named filters and source
permissions separate. A preset cannot grant access.

## Components

| Component | Behavior |
|---|---|
| Sidebar and [commands](tui/commands.png) | Show eligible actions and active keys. A top edge marks focus. A left edge and `›` mark selection. |
| [Author](tui/author.png) | Explain which source learns the key before opening. Keep home arrivals visible. Back restores the retained page, selection and usable row. [Report eviction](home.md#explicit-author-view). |
| [Thread](tui/thread.png) and [full note](tui/full-note.png) | Label depth when indentation shrinks. Mark missing parents. Expand text without side panes. Back leaves one layer. |
| [Compact footer](tui/compact.png) | Keep old rows on failed refresh. Preserve scoped warnings, quit and whole hints before optional counts. |
| [Offline](tui/offline.png) | Show saved date, staleness and gaps. Hide network actions. |
| [Unsigned review](tui/review.png) | Show target, author, time and escaped text. Keep [approval](../README.md#export-an-unsigned-reply) separate. The sample disables saving. |

## Keyboard proposal

| Keys | Study action |
|---|---|
| ← → / ↑ ↓ | Focus adjacent panes / move selection or scroll full text. |
| Space or `?` | Open commands. Tap the next key without holding Space. |
| Space then `1` / `2` / `3` | Focus visible actions, notes or details. |
| Space then `d` / `s` / `i` | Read (default), Scan or Inspect. |
| Space then `a` / `r` | Open the selected author / simulate failed list refresh on home. |
| Enter | Activate the focused action or open direct replies from a feed. |
| Space then `t` / `n` | Direct / nested replies. |
| `f` / Esc / `q` | Expand / dismiss or return / quit outside review. |

Today `u` opens a home author. `a` opens a configured secondary. Keep these
grants distinct. Preserve editor input and flag conflicting shortcuts.
Leave Super to the desktop.

A left press on summary text only selects. Sidebar and footer clicks are
proposals. Give every action a keyboard path. Ignore hover and stale clicks.

## Future social view

![A bounded image and observed activity under the note](tui/social.png)

Reserve image space. Keep alt text and a link available. Require a separate
media grant. Show observed replies, reposts and likes in that order. `?` means
unknown. Reading never sends a reaction.

| Later workflow | Design constraint |
|---|---|
| Saved feeds and search | Filter retained notes locally. Name the destination before a remote query. |
| Trending | Show ranking source, time window and missing inputs. |
| Messages | Distinguish locked from empty. Keep private previews off by default. |
| Publishing | Review audience and targets. Preserve failed drafts. Report acceptance per relay, never assume delivery. |

## Implementation checks

- Start near-black `#030404`, text `#EDF1EF`, metadata `#A0ACA7`, focus
  `#87EAC1`, warning `#F1BC75`. Keep warnings readable without color.
- Test [home](home.md), [offline](offline.md) and [terminal behavior](terminal-checks.md)
  during arrivals, resize and eviction. Check glyphs and cleanup in a real terminal.
- Try existing rendering and input first. Justify a new dependency with the
  unmet task, alternatives, maintenance, transitive dependencies and measured cost.
- Capture each scene at 1260 px browser width. Use Following for Scan and Inspect.
  Save `#terminal` at 1×. Compact sets its own width.

## References

[noStrudel](https://github.com/hzrd149/nostrudel/blob/c42f6567728b7d200f14316e7d76c0ff51dd47b0/src/components/debug-modal/index.tsx) informs event inspection.
[Grimoire](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/components/ReqViewer.tsx#L1092-L1150) separates arrivals from reading.
[Herdr](https://herdr.dev/tui/docs/configuration/) informs layout choices.
[Hyprland](https://github.com/hyprwm/Hyprland/blob/main/example/hyprland.lua) informs directional focus.
[Rex](https://www.superlogical.com/rex/docs/customize/key-sequences) illustrates prefix conflicts.

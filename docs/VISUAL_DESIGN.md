# Pipsqueak terminal design

Open the [study](design-study.html) locally. On Following, select a note, switch layouts,
then press Space, `a`, Enter, Esc, Esc. Return to the same note and layout
with one more home arrival.

These are proposals with synthetic names and data. The study makes no requests
and saves nothing. See [current controls](../README.md#terminal-feed).

## Reader with optional detail

**Next study.** Start in Read with a short action bar. Keep active filters,
arrivals, failures and gaps visible. Put occasional actions in Commands.

Try **Details** before adding a global Normal/Advanced switch. Open it for
one note (Esc closes) or pin it to follow selection in Read or Scan. Keep
layout and pin per feed for the session. On narrow screens, collapse the
pin to a button. Reopen below the note on demand. Restore it when space
returns. If focus loses its pane, return focus to the note.

Preserve selection, pending arrivals, keys and permissions. Changing
presentation never starts a request, marks notes read or adds a Back step.
Consider presets only if readers repeatedly change several settings together.

## Unified reading flow

Navigate to a feed, read, explore an author or conversation, then return to
the retained note and visible row. Following, selected sources, Latest,
Trending and saved feeds should share this flow as they become available.
Keep source scope beside the feed name. Recovery belongs beside the failure.

Keep author key and age legible in the default row. Offer Read and Scan per
feed. Keep the sidebar short; put named feeds and deeper tools behind an
explicit expansion. Details adds evidence without changing the feed.
Future compose, react and message actions use the same contextual commands,
with audience and targets explicit before submission.

## Current study

The [prototype](design-study.html) still treats Inspect as a third layout.
Use it to evaluate the contents of Details. Pinning is a proposal.

![Inspect explains the selected note beside the feed](tui/inspect.png)

| Layout | Use | Keep stable |
|---|---|---|
| [Read](tui/following.png) | Give text the most space. Show age, author and key prefix. | Select by event ID. A name never determines the read target. |
| [Scan](tui/scan.png) | Align age, author and one-line excerpt. Preview the selection below. | Long text never pushes the next row away. |
| [Inspect](tui/inspect.png) | Explain the match. Separate configured sources from observed relays. | Show unknowns. Never fetch on focus. Move details below on narrow screens. |

Try Narrow and Monochrome independently. Reset study restores defaults.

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

## What to try first

| Reader task | Adaptation |
|---|---|
| Catch up | Borrow [Grimoire’s held arrivals](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/components/ReqViewer.tsx#L1092-L1150). Show “4 new” until the reader jumps to newest. Keep list refresh separate. |
| Explain a note | Combine [noStrudel’s event inspector](https://github.com/hzrd149/nostrudel/blob/c42f6567728b7d200f14316e7d76c0ff51dd47b0/src/components/debug-modal/index.tsx) with [Grimoire’s relay status](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/components/ReqViewer.tsx#L1480-L1610). Show the match reason first, then source evidence and IDs. |
| Follow a conversation | Adapt [noStrudel’s folding](https://github.com/hzrd149/nostrudel/blob/c42f6567728b7d200f14316e7d76c0ff51dd47b0/src/views/thread/components/thread-post.tsx#L51-L161). Say “3 loaded replies hidden”. Keep missing parents visible. Expanding local rows requests nothing. |
| Reuse a filter | Pair [noStrudel’s feed filters](https://github.com/hzrd149/nostrudel/blob/c42f6567728b7d200f14316e7d76c0ff51dd47b0/src/views/home/index.tsx#L24-L100) with [Grimoire’s named queries](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/components/SpellsViewer.tsx#L229-L319). Try “Following · hide known replies” on retained notes. Show hidden count and Undo. Keep uncertain matches visible. |
| Find an action | Adapt [Grimoire’s launcher](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/components/CommandLauncher.tsx#L103-L179). Search eligible actions locally. Show actual keys. Choosing a suggestion previews it; execution stays explicit. Preserve input after errors. |

Test arrivals and Details first. Then folding and named filters. The
[core](ARCHITECTURE.md#intended-ownership) owns feed rules and evidence.
Each UI owns presentation. Filters and layouts grant no access.

## Theming

Start with one dark palette. Changing the accent must preserve warnings.

| Role | Starting color |
|---|---|
| Background / selected row / divider | `#030404` / `#0C1C16` / `#222A27` |
| Text / metadata | `#EDF1EF` / `#A0ACA7` |
| Focus / warning | `#87EAC1` / `#F1BC75` |

Next test terminal defaults, monochrome and an adjustable accent. Preview
against a selected note and a failed refresh. Offer Apply, Cancel and Reset.
Allow local role overrides later if presets prove limiting. Keep density,
sidebar, keys and media policy separate. Skip scripts and per-widget skins.

Allow bounded appearance choices for separators, indicators, icon fallback
and spacing after the palette works. Preserve cell alignment and text
markers without color. Test contrast in truecolor, reduced-color and
terminal-default palettes before claiming support. Font choice belongs to
the terminal host. Remappable keys need conflict detection and matching
help text. Store preferences only through explicit local settings.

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

- Compare a temporary peek with a pinned pane. In Scan, resize during
  arrivals, open an author and return. Check event ID, visible row, focus
  and new count. Repeat without color. Warnings and exit must stay legible.
- Test [home](home.md), [offline](offline.md) and [terminal behavior](terminal-checks.md)
  during arrivals, resize and eviction. Check glyphs and cleanup in a real terminal.
- Try existing rendering and input first. Justify a new dependency with the
  unmet task, alternatives, maintenance, transitive dependencies and measured cost.
- Capture each scene at 1260 px browser width. Use Following for Scan and Inspect.
  Save `#terminal` at 1×. Compact sets its own width.

## References

[Herdr](https://herdr.dev/tui/docs/configuration/) informs layout choices.
[Hyprland](https://github.com/hyprwm/Hyprland/blob/main/example/hyprland.lua) informs directional focus.
[Rex](https://www.superlogical.com/rex/docs/customize/key-sequences) illustrates prefix conflicts.

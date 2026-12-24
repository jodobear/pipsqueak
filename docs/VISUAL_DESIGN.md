# Pipsqueak terminal design

Open the [interactive study](design-study.html) locally in a browser. Pick **Following**,
press Space, then `a`, then Enter. Press Esc twice. The lake note stays selected
while the home count advances. Try the same trip after selecting another note.

These are design targets with synthetic data. The study makes no requests and
saves nothing. The [terminal guide](../README.md#terminal-feed) owns shipped
controls. No key change follows from this study.

## Reading layout

![Following with the lake note selected, actions on the left and event details on the right](tui/following.png)

Keep one reading column. The sidebar lists actions available here. The right
pane explains the selected event without repeating its text. Keep author and
age together. Give the text its own lines. A profile name is a label. Keep a
key prefix visible and use the verified event author for reads.

| Scene | What to check | Why |
|---|---|---|
| Following | Mint top edge identifies keyboard focus. A left edge and `›` identify the selected note. | Moving between panes must leave the note selected, even without color. |
| [Author](tui/author.png) | Show the source, home arrivals and a way back. Keep the author's page and selection independent. | Reading one person should never cost your place in Following. |
| [Thread](tui/thread.png) | Keep the root visible when space permits. Indent replies under their parent and print depth. | A narrow window can lose indentation. Missing parents must never become invented branches. |
| Full note | Remove both side panes. Scroll within the note. Return to its summary. | Long text needs width and a predictable way back. |
| [Compact](tui/compact.png) | Leave old rows visible after a failed refresh. Keep the warning above whole shortcut hints. | A failed list refresh doesn't mean the feed stopped. |
| Offline | Show saved time, staleness and unresolved gaps. Remove network actions. | A saved source grants no contact. |
| Review | Show the unsigned reply, author, root, parent, time and escaped text. The example disables saving. | No approval on a partial review, resize or pointer press. |
| [Commands](tui/commands.png) | Offer only visible panes and valid actions. Esc dismisses the menu. | A short footer can stay useful without listing every key. |

## Keyboard proposal

Borrow directional focus and numbered destinations from
[Hyprland's example](https://github.com/hyprwm/Hyprland/blob/main/example/hyprland.lua)
and a temporary command mode from its [submaps](https://wiki.hypr.land/configuring/core/binds/submaps/).
Leave Super with the desktop. Tap Space, release it, then press the next key.
The menu stays open without a timer. Its numbers only move focus.

| In the study | Action |
|---|---|
| ← / → | Focus the adjacent visible pane. Stop at the edge. |
| ↑ / ↓ | Move through actions or notes. In full view, scroll text. |
| Space or `?` | Open commands. Space then `1`, `2` or `3` focuses actions, notes or details. Details reveals the event ID. |
| Space then `a` | Open the selected author's feed. Show that the first configured source learns the key. |
| Enter | Activate the focused sidebar action or open direct replies from a feed. |
| Space then `t` / `n` | Open direct / nested replies from a feed. |
| Space then `r` | Simulate a failed home list refresh. Keep the previous list. |
| `f` | Expand the selected note. |
| Esc | Dismiss commands, return focus to notes, or leave one view. |
| `q` | End the preview outside review. Pick a scene to restart. |

**Compatibility check.** Today `u` opens a live-home author and `a` opens a
configured secondary in ordinary author mode. Keep those grants distinct.
Today `r` refreshes the home list, `v` expands, `J`/`K` scroll, and `g` returns
to primary newest and clears arrivals. The study leaves paging, history,
newest and editor bindings open. Test changes alongside existing controls
before replacing any. Never interpret typed spaces or letters as navigation
while editing. Keep [draft approval](../README.md#export-an-unsigned-reply)
separate from review.

**Pointer.** An unmodified left press on summary body text selects only.
Sidebar and footer clicks in the study demonstrate proposed actions. Keep
hover inert. Discard stale hits after repaint or resize. Never start a read
by moving focus. Provide keyboard access to every action.

## Size, contrast and status

- Drop details first, then the sidebar. The runtime uses a 20-column sidebar
  on feeds at least 120 columns wide and 12 rows high. The study uses browser
  widths for illustration. Measure real terminal cells before choosing thresholds.
- Start with near-black `#030404`, text `#EDF1EF`, metadata `#A0ACA7`, mint
  `#87EAC1` and warning `#F1BC75`. Use a visible focus label or edge, a selection
  marker and written warnings in monochrome. Allow text fallbacks for glyphs.
- Keep arrivals apart from selection. On Back, restore the retained ID,
  page and usable row. [Report eviction](home.md#explicit-author-view) when
  restoration fails. Keep source loss, refresh failure and gaps scoped.
  Live reads never prove complete history. Preserve warnings and quit before
  secondary hints. At tiny sizes follow the [terminal priorities](../README.md#terminal-feed).

## Social concept

![Future feed with a bounded lake illustration and observed reaction counts below the note](tui/social.png)

The same feed can gain profile labels, images and reactions later. Reserve
space for a bounded preview so loading cannot move the selected row. Keep alt
text and a link when absent, denied or unsupported. Require a separate media
grant. Never fetch on focus, scroll or resize. The study embeds original artwork.

Keep replies, reposts and likes in a stable order. Show observed counts only.
`?` means unknown. No reaction write follows from displaying counts.

## Before changing the runtime

Use the [terminal checks](terminal-checks.md), [home contract](home.md) and
[offline rules](offline.md). Add executable cases before changing behavior.
Check the round trip during arrivals, eviction and resize, failed refresh with
retained rows, stale clicks and editor input. Verify narrow warnings, wide
glyphs and terminal cleanup in a real terminal. Browser images cannot prove
cell alignment or input decoding.

When the study changes, select the named scenes at a 1260‑pixel browser width
and capture just `#terminal` at 1× for the linked PNGs. Compact sets its own width.

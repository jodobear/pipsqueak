# Pipsqueak terminal design

Follow [product priorities](PRODUCT.md#delivery-priorities) for delivery
order. The [terminal guide](terminal.md#terminal-feed) owns current keys
and commands. The screens and bindings below are proposals.

## Reader baseline

Start in Read with a near-black background, clear text and one accent.
Use the current controls while improving each interaction. Leave room
for warnings before adding details, shortcuts or other panes.

| Task | First visible improvement | Check in the terminal |
|---|---|---|
| Read | Separate identity, text and status. Keep new arrivals beside the feed name. | Select an older note. Receive a new one. Keep reading until an explicit jump. |
| Explore | Distinguish the selected note from keyboard focus. Show which view Back returns to. | From Home open an author, then replies. Resize and go back twice. Restore the retained note and nearest usable row. |
| Recover | Show a scoped failure beside the affected feed. Keep usable notes visible. | Fail a list refresh while another source delivers notes. Preserve the list and show which action can retry. |

For the first change, compare the same selected note before and after an
arrival. Check the event ID, visible row and new count. In Home, `g` jumps
to newest and clears the count. [List refresh](home.md#explicit-live-home-refresh)
uses `r` and stays separate.

Use wide, narrow and monochrome cases throughout. Keep keyboard navigation,
mouse selection and exit usable. Only show actions supported in the current
mode. Refine the layout as each behavior lands.

## Interactive study

Open the [reader proposal](reader-study.html) locally. Pick Feed. Try
`u`, Enter, Esc, Esc. Check the return position. Then try `i`, `p`, Down
to follow the selection in Details. Compare Read with Scan.

The study uses synthetic data and makes no requests. Library changes last
until Reset or reload. Signing, writing, recipes and scheduling are outside the study.

## Screen placement

![Read layout with author, time and note text](tui/following.png)

Use this earlier study for spacing and hierarchy. Follow the [keyboard
proposal](#keyboard-proposal) for new designs. Keep unimplemented actions
out of the running app.

| Area | Priority |
|---|---|
| Header | Feed and scope on the left. New arrivals on the right. Keep scope available in compact view. Jump only on request. |
| Note | Key prefix and age above text. Use a name only when available. Align text, images and observed activity. |
| Sidebar | Feeds and Library share space with optional Details. Keep active filters visible. |
| Footer | One row of useful keys where possible. Give persistent failures a separate line. Keep quit and warnings visible first. |

## Components

| Component | Behavior |
|---|---|
| Sidebar and [commands](tui/commands.png) | Show eligible actions and active keys. A top edge marks focus. A left edge and `›` mark selection. |
| [Author](tui/author.png) | Explain which source learns the key before opening. Keep home arrivals visible. Back restores the retained page, selection and usable row. [Report eviction](home.md#explicit-author-view). |
| [Thread](tui/thread.png) and [full note](tui/full-note.png) | Label depth when indentation shrinks. Mark missing parents. Expand text without side panes. Back leaves one layer. |
| [Compact footer](tui/compact.png) | Keep old rows on failed refresh. Preserve scoped warnings, quit and whole hints before optional counts. |
| [Offline](tui/offline.png) | Show saved date, staleness and gaps. Hide network actions. |
| [Unsigned review](tui/review.png) | Show target, author, time and escaped text. Keep [approval](terminal.md#export-an-unsigned-reply) separate. The sample disables saving. |

## Keyboard proposal

Test presets after the reader baseline. Keep existing bindings until the
new map, help and conflict checks ship together.

| Action | Standard | Vim |
|---|---|---|
| Move up / down | ↑ / ↓ | `k` / `j` |
| Focus Feeds / return to notes | ← / → | `h` / `l` |
| Open replies / back | Enter / Esc | Enter / `b` |

Keep arrows, `j`/`k`, Esc and `b` available in both. Use `i` for Details,
`p` to pin or unpin, `s` for Scan or Read, `u` for a home author, `g` for
newest in Following, `?` or Space for Commands and `q` to quit. Show only
the preferred binding in hints. Changing presets preserves the view.

Today `h` can request history. In these proposed presets it only moves
focus in Vim and does nothing in Standard. Show this change before switching.
Put authorized history in Commands with an explicit destination. The sample
has no history action. Preserve editor input, stop controls and separate
draft approval. Reject conflicting bindings before applying them.

The earlier study uses Space then a letter. Open its [command sheet](tui/commands.png)
for those bindings. In the app, `u` opens a home author and `a` opens a
configured secondary. Keep these grants distinct. Leave Super to the desktop.

A left press on summary text only selects. Sidebar and footer clicks are
proposals. Give every action a keyboard path. Ignore hover and stale clicks.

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

## Reader with optional detail

Add Scan and Details after the reader baseline. Use one sidebar.
**Details replaces Feeds** in the same
space. Keep the note's wrapping and position stable. Show the feed match
when known, observed relays and author key. A matching filter explains
inclusion. A relay sighting only tells where the event was seen. Keep
both off ordinary rows. Leave raw fields for a separate action.

Esc closes temporary Details. Pin it per feed for this session. On narrow
screens, collapse the pin to a hint. Reopen below the list on demand.
Restore the pane when space returns. Return focus to the note if its pane closes.

Preserve selection, pending arrivals, keys and permissions. Changing
presentation never starts a request, marks notes read or adds a Back step.
Consider presets only if readers repeatedly change several settings together.

## Identities and signing

After the reader baseline, put **Switch identity** in Commands.
Add a read-only identity with a public key and local label.
Show the active label and key prefix in the switcher and composer. Keep the
feed owner in the feed header. Choosing a public key proves no ownership.

| Action | What the reader sees |
|---|---|
| Switch identity | Local reader and named identities with key prefixes. Confirm the destination. Switch without a relay request. Keep the current feed owner. |
| Connect signer | Show the expected account and signer destinations before contact. Show the confirmed account or explain a mismatch. Disconnect returns to read-only use. |
| Review reply | Show **Signing as**, the full public key, signer, target and exact event fields. Require a complete review even on narrow screens. |
| Request signature | Show pending, cancel, refused or timed out. Preserve the draft under its original identity. On success show **Signed, unpublished** and the event ID. |
| Publish | After the writer ships, review the signed post and chosen relay. Confirm separately. Show the relay result, including uncertain delivery. |

Before draft storage exists, offer Stay or Discard for unsaved text. Once
the writer supports saving, offer Save and switch in the original profile.
Never move text implicitly. Keep [unsigned export](terminal.md#export-an-unsigned-reply)
available under its existing restrictions. Its save key cannot sign or send.

## Offline writer

Open **New draft** or **Drafts** without a feed or account. Give text the
full reading width. Show the local profile and title above it. Reserve the
footer for save state and relevant actions. Hide feed shortcuts while editing.

- **Write.** Start with multiline plain text. Enter inserts a newline.
  Preserve paragraphs, emoji and pasted text. Support undo and redo.
  Rewrap on resize without changing the source or losing the cursor.
- **Save.** Start with explicit local save. Show Unsaved, Saving, Saved
  with time, or Save failed with Retry. On close, offer Save, Discard
  changes or Stay. A failed save keeps the editor open.
- **Resume.** List drafts by last edit. Use the first nonblank line when
  untitled. Reopen at the saved cursor. Back returns to the same list row.
  Confirm deletion separately from closing. Add autosave after recovery tests.
- **Publish later.** Keep review separate from saving. For an account-free
  draft, explicitly choose the author before review. Preserve the original
  local draft. Show the exact text that will leave the device.

The writer is independent of [offline fixture browsing](offline.md) and
the [single-line unsigned export](terminal.md#export-an-unsigned-reply).

## Keep and revisit

Offer these actions on the selected note in both keymaps. Open Library
with `L` or from the sidebar. Esc returns to the same reading position.

| Action | Keeps | Reopen |
|---|---|---|
| `m` Bookmark | A reference to the note. Toggle to remove. | Open retained text or say it's unavailable. Ask before looking it up. |
| `x` Highlight | Selected passage, source ID and range in the original text. | Show the passage in context when available. Keep the excerpt if the source leaves the cache. |
| `d` Keep offline | The note text. Offer media separately with host and size when known. | Show saved time, missing files and retry. Never refresh on open. |

For a highlight, use arrows, Space to set the start, then arrows and Enter.
Two clicks can set the endpoints. Esc cancels. Anchor to text across reflow.
The sample selects words. Test graphemes and repeated phrases in real notes.

Keep records private on device by default. No automatic sync or publishing.
Removing a copy preserves bookmarks and highlights. Save only the chosen
scope. Show partial success, such as "Text saved · Image missing".
Today's [offline reader](offline.md) opens a prepared single-author fixture.

## Markdown and preview

Add after plain text works. Toggle between source and a read-only preview
in the same space. Preserve cursor and scroll position. Start with headings,
lists, quotes, emphasis, code and links. Wrap prose to the available width.
Render locally, escape terminal controls and never load remote content.
When preview fails, return to intact source with a reason. Before signing,
show the actual outgoing text and format. Preview styling can vary by client.

## Scheduled posts

After immediate publishing works, offer **Schedule** from review. Show the
exact revision, author, destinations, local date, time and time zone.
For the first version, say the app must be running and online at send
time. Show any approval still needed before the post can leave the device.

List pending items by due time. Offer Review, Reschedule and Cancel. Edits
or a changed destination require fresh approval. Show Missed if the app
was closed or offline at the due time. Offer manual review instead of a
silent late send. Separate uncertain delivery from work still waiting.

## Sources and offline status

Put [Sources](STORAGE.md#sources) beside Library in navigation. Show the
current scope in the header. Open Sources for relay and Blossom settings,
per-service status and explicit connection tests. Keep diagnostics out of
the feed. In Offline, show what's available on device. In Local only, name
the affected service on failure, such as "Home relay unavailable · 12 saved
notes" or "Photo missing · Retry from Studio". Keep retry out of Offline.

## Recipes

Choose **Save view** in Commands. Name the filter, preview the scope and
match count, then save locally. Find it by name in Commands or pin it in
Feeds. Edit, duplicate or remove it without changing the original notes.

| Recipe | Rule | Optional layout |
|---|---|---|
| Morning catch-up | Retained Following notes from the last 24 hours, excluding known replies | Scan |
| Train reading | Bookmarks with a readable offline copy | Read |

Recompute on open. Label partial coverage. Show active filters and offer
Back to the previous selection. Opening a recipe never starts a request or
download. Defer [shared queries](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/NIP-xx.md)
and [multi-view layouts](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/lib/spellbook-manager.ts#L68-L125).

## Dictation

Show **Dictate** in the composer. Use a remappable start/stop toggle in
both keymaps. Offer hold-to-talk only on hosts with reliable key release.
Show the microphone host, transcription destination and elapsed time.

Stop returns editable text. Preserve concurrent typing. Esc during capture
or transcription discards only the recording and pending result. Keep
typing available if recognition fails. Never interpret speech as commands,
approve a draft or submit automatically.

Start on device. Offline requires an installed local recognizer. Never
switch hosts silently. Discard audio after use. For the [unsigned reply editor](terminal.md#export-an-unsigned-reply),
keep the single-line limit of 256 UTF-8 bytes and separate approval.
Flag overflow before insertion.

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

- Test [Home](home.md) during arrivals, resize and eviction. Check glyphs
  and [terminal cleanup](terminal-checks.md) in a real terminal.
- For [offline fixtures](offline.md), test paging, resize and zero requests.
- Switch A to B and back while a signer request is pending. Deliver A's old
  approval. Check that neither identity publishes or inherits a signed draft.
- Disconnect during signing. Reconnect the same signer, then deliver the old
  response. The draft stays unchanged and unsigned. No relay receives the reply.
- Try existing rendering and input first. Justify a new dependency with the
  unmet task, alternatives, maintenance, transitive dependencies and measured cost.
- Save a multiline draft with emoji offline. Resize, quit, reopen and compare
  source and cursor. Fail a save, then retry. Verify zero network requests.
- Preview Markdown with links and terminal control characters. Return to the
  same edit position. Check no fetch, source change or approval.
- Cancel before a scheduled send, then advance the clock past due. Confirm
  no delivery. Restart after an uncertain attempt and check for no replay.
- Compare a temporary peek with a pinned pane. In Scan, resize during
  arrivals, open an author and return. Check event ID, visible row, focus
  and new count. Repeat without color. Warnings and exit must stay legible.
- Reopen a recipe offline. Check relative dates, partial coverage and zero
  new requests. Unsupported filters must never silently widen results.
- Cancel dictation during transcription, then open another draft. Deliver
  the late result. Both drafts must retain only their typed text.

## Earlier layout study

The [original study](design-study.html) explores Inspect as a third layout.
The reader proposal keeps Details available in both Read and Scan.

![Inspect explains the selected note beside the feed](tui/inspect.png)

| Layout | Use | Keep stable |
|---|---|---|
| [Read](tui/following.png) | Give text the most space. Show age, author and key prefix. | Select by event ID. A name never determines the read target. |
| [Scan](tui/scan.png) | Align age, author and one-line excerpt. Preview the selection below. | Long text never pushes the next row away. |
| [Inspect](tui/inspect.png) | Explain the match. Separate configured sources from observed relays. | Show unknowns. Never fetch on focus. Move details below on narrow screens. |

Try Narrow and Monochrome independently. Reset study restores defaults.
For reference captures, use a 1260 px browser width and save `#terminal`
at 1×. Use Following for Scan and Inspect. Compact sets its own width.

## Client references

| Reader task | Adaptation |
|---|---|
| Catch up | Borrow [Grimoire’s held arrivals](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/components/ReqViewer.tsx#L1092-L1150). Show “4 new” until the reader jumps to newest. Keep list refresh separate. |
| Explain a note | Combine [noStrudel’s event inspector](https://github.com/hzrd149/nostrudel/blob/c42f6567728b7d200f14316e7d76c0ff51dd47b0/src/components/debug-modal/index.tsx) with [Grimoire’s relay status](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/components/ReqViewer.tsx#L1480-L1610). Show the match reason first, then source evidence and IDs. |
| Follow a conversation | Adapt [noStrudel’s folding](https://github.com/hzrd149/nostrudel/blob/c42f6567728b7d200f14316e7d76c0ff51dd47b0/src/views/thread/components/thread-post.tsx#L51-L161). Say “3 loaded replies hidden”. Keep missing parents visible. Expanding local rows requests nothing. |
| Reuse a filter | Pair [noStrudel’s feed filters](https://github.com/hzrd149/nostrudel/blob/c42f6567728b7d200f14316e7d76c0ff51dd47b0/src/views/home/index.tsx#L24-L100) with [Grimoire’s named queries](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/components/SpellsViewer.tsx#L229-L319). Try “Following · hide known replies” on retained notes. Show hidden count and Undo. Keep uncertain matches visible. |
| Find an action | Adapt [Grimoire’s launcher](https://github.com/purrgrammer/grimoire/blob/55481f35bfd69c87aac5e652d98f7d6f45d5c732/src/components/CommandLauncher.tsx#L103-L179). Search eligible actions locally. Show actual keys. Choosing a suggestion previews it; execution stays explicit. Preserve input after errors. |

The [core](ARCHITECTURE.md#intended-ownership) owns feed rules and evidence.
Each UI owns presentation. Filters and layouts grant no access.

## References

[Herdr](https://herdr.dev/tui/docs/configuration/) informs layout choices.
[Hyprland](https://github.com/hyprwm/Hyprland/blob/main/example/hyprland.lua) informs directional focus.
[Rex](https://www.superlogical.com/rex/docs/customize/key-sequences) illustrates prefix conflicts.

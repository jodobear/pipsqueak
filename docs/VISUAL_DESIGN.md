# Terminal design

Current behavior: [terminal controls](terminal.md), [Home](home.md), [offline reader](offline.md).
Everything else below is a proposal, not an enabled key or permission.

## Reader baseline

Content first. Near-black, restrained accent; author key/time above text. Preserve selected event
ID, usable row and arrivals through updates, resize and author/thread return. Eviction gets a
visible fallback. Healthy status stays quiet; scoped failures/gaps survive unrelated updates. Focus,
selection and activation differ.

Wide navigation collapses before reading width. Footer shows eligible whole hints, prioritizing
warnings/quit. No dead routes, borrowed primary names or names as routing keys. Following, latest
and chosen-source/global scopes must be distinct; global never means all relays.

## Interactive study

[Reader study](reader-study.html) uses synthetic data and makes no requests. Feed: `u`, Enter, Esc,
Esc tests return; `i`, `p`, Down explores Details. Library changes reset on reload/Reset.
Signing/writing/scheduling absent. [Earlier study](design-study.html) and [reference
images](tui/following.png) explore spacing, not implemented APIs.

## Screen placement

| Area | Contract |
|---|---|
| Header | Feed/scope, arrivals; jump only explicitly |
| Note | Verified key/time, optional untrusted name, text before evidence |
| Sidebar | Supported routes; optional Details replaces Feeds without moving note wrapping |
| Footer | Contextual actions; editor controls distinct; complete warning/quit before optional counts |

## Components

Author/thread Back restores retained context where space permits. Missing parents/depth remain
explicit. Offline shows saved basis/staleness/gaps, hides network actions. Unsigned review preserves
separate [approval](terminal.md#export-an-unsigned-reply). No preview/example grants traffic.

## Keyboard proposal

Keep existing bindings until a complete map/help/conflict change ships. Current `h` requests
authorized history, `n` nested replies, `c` unsigned editor, `a` configured secondary, `u` live-Home
author and `r` Home refresh. Never silently repurpose them.

Proposed Standard arrows and Vim `h/j/k/l` distinguish pane focus from selection; Enter/Esc/back and
quit remain accessible. Proposed Details `i`, pin `p`, Scan `s`, help `?`/Space need conflict
checks, including editor text/approval. Preset changes preserve view. Left body press currently only
selects. Sidebar/footer clicks require equivalent keyboard actions. Hover/wheel/resize never make
demand; wheel must not steal keyboard focus.

## Theming

Starting palette: background `#030404`, selected `#0C1C16`, divider `#222A27`, text `#EDF1EF`,
metadata `#A0ACA7`, focus `#87EAC1`, warning `#F1BC75`. Proposed only. Test
monochrome/default/reduced colors and contrast; preserve text markers. Apply/Cancel/Reset before
role overrides. Keep density, keys, media policy separate; no scripts/widget skins. Font belongs to
host.

## Unified reading flow

Feed→author/replies→Back preserves context. Read favors text; Scan keeps fixed-height excerpts with
preview. Arrival indicator differs from list refresh. Later feeds/search/trending must name
scope/ranking source/window and missing inputs.

## Reader with optional detail

Details explains match, observed relays and key; sighting is not inclusion reason. Raw fields
separate. Temporary peek closes with Esc; session pin collapses on narrow layouts and restores when
space returns. Closing returns focus to note. No request/read-mark/extra Back step from presentation
changes.

## Identities and signing

See [signer lifecycle](ARCHITECTURE.md#identities-and-external-signers). Show active identity
separately from feed owner; public key proves no ownership. Before contact show expected signer
account/destinations. Review exact author, target/event and signer. Report pending/refused/timeout
or Signed, unpublished. Publication separate. Switching offers Stay/Discard until saving exists,
then save under original profile; never move drafts implicitly.

## Offline writer

Proposed New draft/Drafts without feed/account. Multiline plain text, undo/redo, paste, resize-safe
source/cursor. Explicit save first, visible save state and retry; failed save stays open. Draft list
by first nonblank line/edit time; confirm discard. Add autosave only with crash/revision recovery.
This differs from fixture browsing and current 256-byte single-line export.

## Keep and revisit

Proposed Library: bookmark retains reference, highlight retains selected excerpt/source/range across
reflow, Keep offline retains chosen text with media separate. Missing text asks before lookup.
Private on-device by default; independent removal, explicit partial save such as text saved/image
missing. No refresh on open. [Storage](STORAGE.md) owns persistence details.

## Markdown and preview

Local source/read-only preview in same space; preserve cursor/scroll, escape controls, fetch
nothing. On failure retain source. Sign actual outgoing text, not styled rendering.

## Scheduled posts

After immediate publication: show exact revision, author, destinations, date/time/zone. Initially
app must run online. Review/reschedule/cancel; edits need fresh approval. Missed time offers manual
review, no silent late send; uncertain delivery differs from waiting.

## Sources and offline status

Sources names endpoints/roles and explicit tests; Library names on-device availability. Failure
names affected service, keeps saved content usable. Offline has no retry. See [source
policy](STORAGE.md#sources).

## Recipes

Save view stores named/versioned filter data, optional layout. Recompute relative dates on open,
label partial coverage and unsupported fields, preserve Back context. Never execute commands or
acquire grants. Defer shared queries/multi-view orchestration.

## Dictation

Explicit start/stop with host/transcription destination/time visible. Local recognizer required
Offline; no silent host switch. Result editable, concurrent typing preserved; late results bound to
original draft. Cancel recording/result only, discard audio, never interpret speech as
commands/approval. Existing unsigned editor limit remains 256 UTF-8 bytes.

## Future social view

Bounded aspect-preserving images with alt/link, explicit load, denied/error/loading fallback and
separate source/resource limits. No selection/hover/resize fetch. Stable replies/reposts/likes row
reports observed counts; unknown is `?`, never zero/global total. Reading never reacts. Private
messages distinguish locked/empty and suppress private previews by default.

## Implementation checks

Use [existing executable checks](terminal-checks.md), then actual terminal evidence for
glyphs/contrast. Future acceptance must include stale callbacks, cancellation, narrow/editor
behavior and failed saves/delivery, not only happy-path images. Justify dependencies by unmet task,
maintenance and measured cost.

## Client references

[Grimoire](https://github.com/purrgrammer/grimoire/tree/55481f35bfd69c87aac5e652d98f7d6f45d5c732)
informs held arrivals, named filters and command lookup.
[noStrudel](https://github.com/hzrd149/nostrudel/tree/c42f6567728b7d200f14316e7d76c0ff51dd47b0)
informs event evidence and folding. Adapt behavior within Pipsqueak grants, not routes or
permissions. Earlier references: [Herdr](https://herdr.dev/tui/docs/configuration/),
[Hyprland](https://github.com/hyprwm/Hyprland/blob/main/example/hyprland.lua),
[Rex](https://www.superlogical.com/rex/docs/customize/key-sequences).

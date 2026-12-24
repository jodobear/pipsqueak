# Product direction

Offline-first Nostr reader: keep usable notes through source failures, explore and return without
losing context, expose unknown coverage. Keep CLI automation useful. Later, write private drafts
offline and publish only after review.

Pipsqueak owns client workflows/presentation; Applecider owns protocol and reusable coordination;
Kili owns general Nostr command tooling. Keep one product/repository. Android/web wait for a
terminal-independent workflow.

## Delivery priorities

Shipped: [author feed](usage.md), finite preview/Home, live Home with explicit author/refresh,
[offline fixture reader](offline.md), replies, local pages and [unsigned
export](terminal.md#export-an-unsigned-reply). No writable Library, signing or publishing.

| Next outcome | Acceptance | Exclusions/dependency |
|---|---|---|
| Reader polish | Preserve selected ID/usable row through arrivals, author→replies→Back, resize and eviction. Failed refresh preserves usable rows/scoped warnings. Verify keyboard/mouse and narrow terminal. | Improve demonstrated gaps only; preserve CLI contracts. |
| Connect external signer | Confirm chosen public key; disconnect while reading. Mismatch, timeout and late switch-back response leave draft unsigned. | After reader baseline; signer traffic separately approved. |
| Switch identity | Public-key-only identities; invalid input preserves prior identity; switching retires approvals without new requests. | Feed owner remains independent. No implicit draft transfer. |
| Sign reviewed reply | Verify exact returned event; retain draft on denial. | No publication. Separate from unsigned export. |
| Plain-text writer | Multiline local save/reopen, cursor, rename/discard; failed save preserves buffer and last revision. Crash/late-save controls. | Account/signer/network unnecessary. [Storage](STORAGE.md) starts here. |
| Publish once | Review exact signed event/destination; show accepted, rejected or unknown per relay. | After writer/signing; no automatic resend. |

Extract [Rust boundaries](ARCHITECTURE.md#incremental-extraction) within these slices, not a core
rewrite first.

## Later workflows

Ship independently after prerequisites:

- Library: saved text survives restart/eviction; bookmarks remain references; highlights preserve excerpts. Removal independent; missing content never triggers lookup.
- Markdown: local preview preserves source/cursor, escapes controls, fetches nothing.
- Scheduling: exact revision/time/destination, explicit missed/unknown outcomes, cancellation/restart controls. No silent catch-up.
- Search, named recipes, Scan/Details, key presets/themes: retained-data filtering, explicit scope, stable selection and honest partial coverage.
- Media/reactions: explicit resource grants; observed counts separate from unknown. No fetch on selection/hover/resize.
- Messages: separate privacy/grant design. Dictation: explicit capture/transcription destination, editable text, no speech-triggered commands.

[Design](VISUAL_DESIGN.md) describes proposals; current [keys](terminal.md) and [mode
restrictions](usage.md) remain authoritative.

## How to deliver a change

Follow [incremental
delivery](https://github.com/jodobear/rustic-applesauce/blob/master/docs/PRODUCT.md#incremental-delivery):
reproduce, define independent executable outcome/failure/cleanup, implement one usable path, switch
callers and retire replaced code together. Review optimization against a measured baseline. Update
current contracts and affected checks.

## SDK examples

Extract proven workflows using public APIs. State inputs/network scope, partial results and stop
behavior. Keep synthetic fixtures separate. Compile examples outside Pipsqueak at the documented SDK
revision and replay after relevant changes.

# Pipsqueak product direction

## Vision

Pipsqueak is a useful Nostr client with a reusable Rust application core. TUI is its first interface. Android and web are intended consumers; other interfaces can follow demonstrated demand.

Pipsqueak is also an early Applecider library/SDK consumer. Real reading workflows expose missing SDK behavior. Working client paths supply small, independently runnable SDK examples.

## Mission

Make reading and navigating Nostr dependable while data arrives, relays fail, history stays incomplete, or views close. Keep cached results useful. Make partial results and remaining uncertainty visible. Preserve user control over network access and retained data.

Client usefulness guides feature priority. SDK trials exercise actual client needs. Successful internal tests alone do not establish good UX or platform support.

## Product scope

The original baseline observed at app revision `29b2c0e0ed7b92c235803bc99751d33b1b4b8da7` includes native TUI/headless reads, selected-author feeds, profiles, bounded conversations, retained pages, history, explicit recovery, loopback checkpoints and unsigned reply export. These capabilities have mode-specific restrictions. Public reading starts empty and rejects cache/checkpoint/draft options at this baseline. Primary-author profile labels do not imply metadata resolution for every author. README, resilience and restart contracts own exact support.

Read selectors now accept canonical lowercase npub input and normalize it to hex before duplicate and history checks. Draft authors remain hex-only; an npub selects one author, not their follows. A finite verified follow-list preview now reads kind-3 lists from explicit sources and emits bounded parts with source outcomes. It does not request followed notes. Machine home reads one finite note page; `--home --tui` instead keeps a selected-list feed live until explicit stop or accepted explicit replacement. Both require complete valid follow-list resolution before note demand. Empty or incomplete lists start no note work. Neither refreshes the list automatically or requests owner profiles. Offline browsing now accepts a trusted private immutable single-author version-1 checkpoint generation and strict fixture metadata. It creates no source permission, refresh or save. Live home supports an explicit `r` list refresh with staged membership replacement; finite home remains finite. Public persistence and home save require their own delivered behavior and support documentation. Keep local proof, reviewed change, adopted dependency and shipped support distinct. Pending work stays pending.

Wide feeds separate navigation from note reading at 120 columns and 12 rows or larger. An unmodified left mouse press selects visible note body text without activation or contact. In live home, explicit `u` opens the selected verified note author on a separate bounded connection to the first configured source. Back retires that author work and restores the retained home selection and visible position where space permits, with a visible fallback after eviction. This action does not change the follow list.

Intended direction:

- Shared feed, conversation and recovery behavior across interfaces.
- TUI reading UX with documented interaction rules.
- Android and web feasibility trials before support claims.
- Standalone SDK examples extracted from working client behavior.

Broader end-to-end workflows include composing and publishing posts; persistent following, configured-relay/global and latest feeds; further refresh controls; DMs; reactions and emoji; and image browsing. These extend the bounded reader modes above. They remain future work, not current support claims or a requirement to implement them together. A global feed means data from chosen sources, never complete visibility of Nostr.

Trending over the last 24 hours is a discovery candidate. Define source, time window, ranking and incomplete-data behavior before delivery. Third-party ranking services remain explicit dependencies rather than implicit protocol behavior.

Richer media, animated GIFs and video are later capability-dependent work. Keep text, alt text, links and external playback fallbacks useful. Intended TUI styling starts near-black with restrained accents and clear typography; configurable theming comes later. Basic mouse selection works alongside keyboard navigation. Broader pointer actions remain future work. See the [terminal design study](VISUAL_DESIGN.md) for proposed layouts and controls.

The intended reader starts simple, with optional details and contextual commands.
Advanced information uses the same navigation and permissions. Evaluate presets
after individual controls. Theme colors, layout preferences and feed rules remain
independent. See [UX direction](VISUAL_DESIGN.md#reader-with-optional-detail).

Account/signing integration, DM privacy, media sources, moderation, search and notifications need scoped implementation decisions and acceptance. Public composing/publishing is an intended workflow, not permission for live sends or expanded grants. Reading permission never implies signing, delivery or persistence permission.

## Product ownership

Applecider owns reusable protocol rules and SDK coordination. Pipsqueak owns client policy, app workflows and presentation choices. Move repeated coordination upstream when another caller needs it; avoid duplicating SDK behavior inside Pipsqueak.

Kili owns general Nostr command tooling. Pipsqueak retains headless operation for client workflows, automation, diagnostics and acceptance. This creates no command-parity commitment.

One product can have separate platform shells. Shared code does not require identical layouts or one repository forever. Keep current repo while it supports development; split delivery projects when ownership or release needs justify it.

## Success criteria

- Cached notes remain usable during refresh and interruption.
- New arrivals preserve reading context while selected events remain retained.
- Closing one view releases its demand without stopping sibling work.
- Users can distinguish empty results, failed sources and incomplete coverage.
- Another UI can drive shared workflows without terminal dependencies.
- SDK examples compile through public interfaces, with explicit cleanup and partial-result handling.

Measure responsiveness, memory, network work and battery where relevant on each supported platform. Set workload and acceptance before optimization. No universal performance or best-client claim follows from one benchmark.

## Delivery policy

SDK examples must run independently of Pipsqueak's private modules, use public SDK interfaces, declare input and network scope, expose partial/failure outcomes and stop their owned work. Extract one focused workflow per example. Keep synthetic fixtures separate from real user data. Compile examples against the documented SDK revision and replay them after relevant SDK changes.

Deliver one useful workflow at a time. Preserve independent behavior acceptance through extraction. Add abstraction only where concrete callers or platform dependencies require it. Generic plugins, universal UI frameworks and simultaneous platform launches are outside current scope.

See [architecture](ARCHITECTURE.md), [runtime/output contract](resilience.md) and [restart contract](restart.md).

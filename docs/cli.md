# JSONL output and bounded history

- Choose a [read mode](usage.md) and check its [stop conditions](usage.md#stopping-a-session).
- Run examples from the repository root.
- See [resilience](resilience.md) for secondary views, reconnect and output under pressure.

## Output

| Mode | First / final record |
|---|---|
| Author | Cache snapshot before contact / `stopped` |
| Preview | `follows-start` / `follows-end` |
| Finite Home | `follows-start` / `home-end` |

- Flushed JSONL. Missing required terminal means incomplete.
- Author snapshots: IDs only, kind1/newest50, unique, timestamp descending then ID ascending. Unrelated cache rows verified then excluded; no rewriting.
- Changed IDs emit live snapshots; [pipe replacements](resilience.md#observable-pipe-coalescing) may add `output_gap`.

| Author record | Meaning |
|---|---|
| `profile` | Finite kind0 refresh; eose/timeout/closed/failed/interrupted |
| `live` | Kind1 follow state/counters; pending has no remote outcome; EOSE keeps follow active |
| `live-ended` | Report stream ended |
| `error` | Operation, relay, diagnostic detail |

- Feed/profile start concurrently per relay; siblings progress independently.
- Counters: accepted/dropped/invalid/unmatched/future-dated/undecodable. Accepted includes duplicate frames, not retained-row count.
- Source failure stays visible until author stop; partial finite Home exits nonzero.
- Setup/stdin/output/driver errors: stderr, nonzero exit. EOSE never proves coverage; debug detail is unstable API.

## Bounded history

- Add all five history options to request one author's kind-1 notes over inclusive Unix-second bounds.

```sh
cargo run --locked -- \
  --cache notes.jsonl \
  --author a48380f4cfcc1ad5378294fcac36439770f9c878dd880ffa94bb74ea54a6f243 \
  --relay ws://127.0.0.1:8080 \
  --relay ws://127.0.0.1:8081 \
  --timeout-ms 2000 \
  --history-since 1700000000 --history-until 1700003600 \
  --history-page-size 50 --history-requests 12 --history-deadline-ms 10000 \
  --repair-relay ws://127.0.0.1:8081
```

- For loopback recovery, pair `--history-gaps-out DIR` with `--checkpoint-out FILE`. [Restore unresolved seconds](restart.md#carry-unresolved-history-across-restarts) with `--history-gaps-in DIR`, `--checkpoint-in FILE` and the original query.
- Restore alone sends no history requests.
- To [request one missing second](restart.md#request-one-missing-second), add `--repair-gap SECOND`, `--repair-page-size SIZE`, a configured `--repair-relay` and fresh request and deadline limits.

- With `--tui`, add `--history-manual` to wait for `h` before each finite primary page.
- The same complete five-option history grant is required.
- Busy `h` presses do not queue later pages.
- The original total deadline starts after primary live admission and includes idle time before and between keys.
- Expiry and request exhaustion end traversal without another key.
- Explicit repair remains inside the same request budget and deadline.
- Without this flag, startup traversal stays automatic.
- Local `[`/`]` navigation never grants a history request.
- Headless writers reject manual mode; library callers must use `run_tui` for that mode.
- Rust hosts select output behavior through the [library entry point](ARCHITECTURE.md#current-implementation), not the CLI routing flag.

- First configured relay is primary.
- Live admissions finish before history starts; live/profile reads keep running while history waits.
- The same SDK store feeds retained terminal windows and the newest-50 JSONL view.
- History does not create a separate view.
- No history without five options.
- Require since <= until, page size and total requests 1..=1000, deadline 1..=3600000 ms.
- Each page also uses --timeout-ms.
- Total budget/deadline cover primary and repair attempts together.
- Page size is wire hint; relay may ignore it.

- `--repair-relay` authorizes only exact canonical match to distinct configured non-primary relay.
- Both URL and SDK route identities must match.
- Omit it to disable repair, even with multiple configured relays.
- Each primary Gap(t) records unresolved second.
- If authorized and budget remains, attempt one SDK history page over exactly [t,t].
- Continue primary below that second after clean repair response.
- Keep repair pending filter unresolved; do not retry it automatically.
- Interruption on either source ends traversal.
- No scope broadening, reconnect, retry after timeout/stop, or completeness claim.

### History records

| type | Contract |
|---|---|
| history-request | Attempt number, source primary/repair, relay, exact requested SDK filter. Attempt record does not prove wire delivery or admission. |
| history-page | Same identity and requested bounds, SDK counters/end, progress kind overlap/gap/empty/interrupted, optional second, exact pending filter. |
| history-gap | Nested `work`: primary gap second, authorized repair relay or null, exact `pending` repair filter, resolved false. |
| history-end | End traversal-ended/budget/deadline/interrupted/restored/attempted, total requests/request_budget, aggregate counters, counters_complete, primary_pending, unresolved_repairs, complete false. |

- SDK page reports preserve invalid/unmatched/future-dated/undecodable/dropped counts.
- Admission errors remain interrupted records with detail.
- Overall deadline can cancel page before SDK returns report.
- Such page has counters_known false, no invented zero counts; summary counters_complete false means totals cover reported pages only.
- Committed rows remain visible.
- Stop/EOF shuts down SDK, drains available history reports, then emits stopped.

- Null primary_pending means cursor stopped, not complete history.
- EOSE, empty reply, or repair never proves coverage. unresolved_repairs keeps every primary gap, including successful repair attempt, with resolved false and remaining repair filter.
- History ends while live feed continues until stop/EOF.

## Limits

- Cache bounded to 16 MiB, row to 256 KiB.
- One SDK store retains at most 65,536 events; SDK evicts by insertion age.
- Feed shows newest 50 retained matches, not guaranteed complete history.
- Slow observation can skip intermediate revisions.
- Linux pipe output has bounded buffering and interruptible shutdown.
- See [output limits](resilience.md#bounded-pipe-output).
- Headless non-pipe stdout and injected synchronous writers still require promptly draining writes.

- Reusable entry points: Config::parse, load_cache, run, run_tui.
- Runtime accepts injected stop future + writer.
- TUI projects public SDK Timeline.events through same runtime.
- Profile reports expose refresh outcome; TUI metadata watches the current primary-author profile locally.
- Optional secondary view and bounded primary-live reconnect documented in [resilience contract](resilience.md).
- Opt-in [restart checkpoints](restart.md) preserve local state.
- No perf claims.

- The SDK owns verification, event storage, sorting and the relay pool.
- Cargo.toml pins its revision and Cargo.lock fixes dependency resolution.
- Use public SDK interfaces.
- See [delivery priorities](PRODUCT.md#delivery-priorities) for the next reader task.

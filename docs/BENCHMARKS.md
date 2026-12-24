# Benchmarks and historical evidence

Measurements apply only to named revisions/workloads, not current performance or platform
guarantees. Tests own executable acceptance; Git retains full trial reports. Kept raw samples,
provenance, charts and arithmetic scripts remain available for checking claims.

| Study | Result and limit | Full report |
|---|---|---|
| 512-event adapters and warm reads | All 12 external p95/rate pairs missed 100×. Post-hoc runtime binding remains conditional; Rust-only partial-page gains do not generalize to full pages. | [Pinned history](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/live-timeline-evidence.md) |
| 8,192/65,536-event adapters | All 12 eligible pairs per size missed 100× p95/rate. Median p95 ratios 22.78–40.68× / 21.85–49.66×; paced offers limit rate. Native output costs included. | [Pinned history](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/scale-timeline-evidence.md) |
| SDK output recovery | One-second pause omitted 17/15 foreground IDs from dense Rust visible snapshots at 8,192/65,536, despite complete retained rows/source maps. Separate verifier probes and historical E1 cached-page trials are not release timings. | [Pinned history](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/timeline-recovery.md) |
| CLI pipe pauses and queue lookup | Actual CLI at d2b0b0e/SDK ebe2537. Reader recovery can omit intermediate IDs; sustained stop-time pause fails 100 ms drain without stopped. Lookup microbenchmark is not whole-app latency. | [Pinned history](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/output-evidence.md) |
| Terminal captures and display latency | At ab1f5202, corrected 12-process offer→completed PTY-read median 2.666 ms, range 0.649–7.877 ms. Shared-host observation, not pixels/tick causality/current guarantee. Earlier campaign timestamps before read, excluded from this distribution. | [Pinned history](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/terminal-evidence.md) |
| Experimental adapter FIFO | Experimental adapter only, not adopted CLI policy. Bounded FIFO visibility/shutdown results and exclusions stay separate from newest-view coalescing. | [Pinned history](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/live-cost-replay/pressure/pressure.md) |

The [later adapter replay](live-cost-replay.md) keeps checked tables: four of eight 512/8,192
release pairs eligible, all missed 100×; largest eligible p95/rate ratios 10.02×/1.024×. Do not pool
older pins, instrumented diagnostics, SDK adapters and actual CLI output.

## Reproduction

Arithmetic checks use Python standard library, offline:

```sh
python3 -B docs/live-cost-replay/check.py
python3 -B docs/live-timeline-evidence/figures.py
python3 -B docs/live-timeline-evidence/test_figures.py
python3 -B docs/scale-timeline-evidence/figures.py
python3 -B docs/scale-timeline-evidence/test_figures.py
python3 -B docs/timeline-recovery/figures.py
python3 -B docs/timeline-recovery/test_figures.py
```

Repeat checks with `-O`. Figure `--render` needs Matplotlib; retained PNGs need no renderer.
Sources: [512/warm samples](live-timeline-evidence/provenance.json), [scale
samples](scale-timeline-evidence/samples.json), [recovery samples](timeline-recovery/samples.json),
[CLI pause data](cli-reader-pause.csv), [display data](tui-display/samples.csv). Full reports
specify original collection/build/runtime binding and excluded attempts; arithmetic replay alone
does not reproduce host timing or audit raw signed inputs.

Current contracts: [output pressure](resilience.md#bounded-pipe-output), [terminal
checks](terminal-checks.md). Cached screenshot `ghostty-cache.png` at bd2ff9f proves rendering only;
signal trial supports shutdown, not GUI keyboard/live/Wayland support. Reconnect trial capture
failed and has no visual credit.

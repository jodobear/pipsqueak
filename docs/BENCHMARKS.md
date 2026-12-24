# Historical measurements

No current performance guarantee. Historical SDK-adapter results do not measure current CLI behavior. Full reports, samples, charts and reproduction scripts remain at these immutable revisions.

- [SDK adapter costs](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/live-cost-replay.md)
- [512-event comparison and warm reads](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/live-timeline-evidence.md)
- [Larger retained stores](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/scale-timeline-evidence.md)
- [SDK output recovery](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/timeline-recovery.md)
- [CLI pipe pressure and queue lookup](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/output-evidence.md)
- [Terminal captures and display latency](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/terminal-evidence.md)
- [Experimental adapter FIFO, never adopted CLI policy](https://github.com/jodobear/pipsqueak/blob/b1d75b95176f5d937ef5f7190cd5253497e48872/docs/live-cost-replay/pressure/pressure.md)

Use each report’s exact revision, workload, exclusions and runtime binding. Do not combine diagnostic and release timings or infer saturation throughput from paced inputs. Current bounds: [output](resilience.md), [terminal acceptance](terminal-checks.md).

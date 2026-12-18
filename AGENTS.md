# Working on applecider-timeline

Follow Applecider's [incremental delivery](https://github.com/jodobear/rustic-applesauce/blob/master/docs/PRODUCT.md#incremental-delivery) and [review rules](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#review). Ship one usable caller behavior per step. Name expected results and cleanup before editing. Preserve behavior during replacements. Review redesign and performance changes separately.

- Keep one writer per checkout and separate Cargo targets. Stagger heavy checks if measurements show contention. Integrate only released commits and rerun affected cases after rebasing.
- Apply the [semantic and lifecycle checks](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#behavior-across-implementations) to relevant changes. Record upstream omissions and intentional differences in the [shared inventory](https://github.com/jodobear/rustic-applesauce/blob/master/docs/NOSTR-FIELD-GUIDE.md#applesauce-capabilities).
- Save deterministic regressions and passing controls. When a failure class recurs, give one owner a preventive test or check. Add a scoped rule only when automation cannot observe it.
- Keep caller expectations independent. Show before and after evidence for removed coverage, changed snapshots, weaker assertions or benchmark baselines. Require independent review for those changes or any check exception.

## Timeline review

Keep the headless suite runnable before adding UI. Exercise cache-first rendering, partial refresh, history gaps and stop under slow output. Closing a secondary view must preserve primary progress and exclude stale callbacks. Check the [output contract](docs/resilience.md) when changing records or lifecycle.

## SDK replay

Use reviewed commits only. The runner executes SDK code with access to this checkout. Run normal [native checks](README.md#checks) at the app pin first. Then run `dev/check-sdk /path/to/sdk FULL_SDK_SHA` from this repo. Both trees come from committed snapshots. Uncommitted changes are excluded. Requires Bash, Git, tar, Python 3 and the pinned Rust toolchain. Set `CARGO_NET_OFFLINE=true` with a populated Cargo cache.

Alternatively run **Native checks** manually on the reviewed app branch with the full SDK commit. Normal pushes and PRs keep the app pin. Manual runs also replay the headless suite against the candidate. Cargo metadata must select the archived SDK, the remaining dependency lock must hold and at least one headless test must pass. If dependencies change, review the lock update separately before claiming compatibility. Record the two commits and test counts privately.

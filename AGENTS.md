# Working on Pipsqueak

Use shared [contribution, API and review rules](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#review), [checks](https://github.com/jodobear/rustic-applesauce/blob/master/CONTRIBUTING.md#checks) and [incremental delivery](https://github.com/jodobear/rustic-applesauce/blob/master/docs/PRODUCT.md#incremental-delivery). Keep local caller priorities below.

Apply shared [parallel-work safety](https://github.com/jodobear/rustic-applesauce/blob/master/AGENTS.md#parallel-development): one writer per checkout, separate Cargo targets, integrate only released commits, rerun affected checks after integration. Apply shared [recurring-failure prevention](https://github.com/jodobear/rustic-applesauce/blob/master/AGENTS.md#while-working): assign one prevention owner per recurring failure. These links import only these safety rules; use this repo's commands and local trust guidance.

## Cross-project coordination

Follow [shared cross-project coordination](https://github.com/jodobear/applecider/blob/master/CONTRIBUTING.md#cross-project-coordination).
Authorized work includes necessary issue reports, technical comments, cross-links
and scoped PRs across Applecider, Kili, Pipsqueak and Komori without repeated
permission for each write. Coordinate through the existing project owner. Keep
any needed issue where the fix belongs, with linked issues only for distinct actions.
Record reproductions, revisions, fixing PRs and verification; skip routine mirrors.
For an authorized merge, require independent review and green required CI on the
actual head, then verify the merged tree. Keep private evidence and setup private.
Tags, releases, public relay trials, permission changes and third-party
repositories retain separate approval. Honor tool approval decisions.

## Executable acceptance

Before features, define permanent independent [executable acceptance](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#executable-behavior). Use local cases below. Keep unsupported behavior visible; preserve app priorities and architecture choices within observable acceptance.

## Pipsqueak review

Keep the headless suite runnable before adding UI. Exercise cache-first rendering, partial refresh, history gaps and stop under slow output. Closing a secondary view must preserve primary progress and exclude stale callbacks. Check the [output contract](docs/resilience.md) when changing records or lifecycle.

## SDK replay

Each Rust suite emits `SDK_SUITE NAME` before its test output. Keep names unique and stable across SDK revisions. Preserve the full log, including ignored tests. Applecider's paired replay compares test names and outcomes within each suite. Record retries and any manual correction separately from the final passing attempt. For measured tasks, use the [shared closeout procedure](https://github.com/jodobear/rustic-applesauce/blob/master/docs/TESTING.md#tool-checks-and-task-measurements) with project `timeline`. Keep records private.

Use reviewed commits only. The runner executes SDK code with access to this checkout. Run normal [native checks](README.md#checks) at the app pin first. Then run `dev/check-sdk /path/to/sdk FULL_SDK_SHA` from this repo. Both trees come from committed snapshots. Uncommitted changes are excluded. Requires Bash, Git, tar, Python 3 and the pinned Rust toolchain. Populate the native Cargo cache first. Replay runs Cargo locked and offline.

Alternatively run **Native checks** manually on the reviewed app branch with the full SDK commit. Run focused checks at the app pin and record the revisions and results in the PR for independent review. [CI](.github/workflows/ci.yml) selects guidance or full native checks as described [below](#ci-selection-and-shared-helpers). Full native checks use the app pin. Require them to pass on the PR head before merging. Master repeats them unless its files match a PR head that already passed. Manual runs also replay the headless, TUI and selected-thread checks against the candidate. Cargo metadata must select the archived SDK, the remaining dependency lock must hold and at least one headless test must pass. If dependencies change, review the lock update separately before claiming compatibility. Record the two commits and test counts privately.

## CI selection and shared helpers

Only reviewed plain changes to root `AGENTS.md` may use guidance checks. Changed
commands, code blocks, package inputs, schemas, mixed changes or ambiguity run
full native checks. `docs/output.schema.json` remains a Rust build input. Both
isolated Python modes, real CLI build, terminal acceptance and manual SDK replay
remain required on the full route. CI checks complete named job results before
reusing a merged PR result; a failed lookup runs full checks.

`dev/shared/REVISION` pins CI helpers independently of the application SDK.
Regenerate with `dev/export-shared FULL_COMMIT CONSUMER` from a matching reviewed
Applecider checkout, then repeat with `--check`. Never edit generated files.
Run `python3 -IB dev/shared/pin.py`, `python3 -B dev/test-passed-pr.py` and
`python3 -O -B dev/test-passed-pr.py` offline before adopting a new tool revision.
Keep project job names and policy expectations local. Workflow or policy edits
always run full checks, including the first adoption.

Native CI verifies the three named `tui::thread_tests` from the existing library
test section once. Missing, duplicate, ignored, renamed or incomplete results
fail verification; the Cargo pipeline also propagates failures. Manual SDK
replay retains its separate selected-thread suite.

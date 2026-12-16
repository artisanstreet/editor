# Developing Artisan

`master` holds released code. `development` collects changes for the next release. Both branches are permanent. Use [Development](docs/development.md) for local builds and tests.

## Make a change

1. Fetch origin and start a short-lived branch from `origin/development`. Preserve other threads’ work in the shared checkout. Use `CARGO_TARGET_DIR=target/integration`.
2. Keep each PR focused on one change. Reproduce bugs and add a regression test. Format, lint and test the affected code locally.
3. For UI changes, embed matching before and after captures in the PR and final reply. Use video for motion. Verify both comparisons are viewable. Avoid permanent branches for review media.
4. Open the PR against `development`. Link the draft release PR if one exists. Record results and blockers, then finish the thread. Never start or retry hosted CI for an individual change.
5. After merge, GitHub deletes the temporary branch. Leave unmerged work intact.

## Track the release

After the first change lands on `development`, open one draft PR from `development` to `master` titled `Release X.Y.Z`. Update its list of included PRs and outstanding issues as changes land. Resolve conflicts during integration. Keep the current version until the user approves a release.

## Ship and repeat

1. On approval, pause merges into `development`. Confirm scope and dependencies. Land version and release fixes through PRs into `development`.
2. Only the open `Release X.Y.Z` PR from this repository’s `development` to `master` is eligible for CI. Use the [local release check](docs/development.md#release-checks) from a clean checkout of its exact head. Formatting, linting, Clippy and tests must all pass locally before any hosted run. Stop on failure. Never dispatch a workflow or retry it from Actions.
3. Record the verified commit and run on the PR. Any change to the candidate or base invalidates verification. Repeat the local checks before a new run.
4. Merge the verified release PR with a merge commit to preserve shared history. Verify publication of the tested artifacts. Do not rerun CI on master.
5. Fast-forward `development` to the release merge commit. If it has advanced, reconcile through a PR without rewriting history. Resume feature merges and start the next cycle.

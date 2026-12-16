# Developing Artisan

See [Development](docs/development.md) for local builds and tests. Use `CARGO_TARGET_DIR=target/integration` in the shared checkout. Keep other threads’ changes out of your commits.

## Individual changes

Open one PR per logical change against the branch of the current draft release PR. Link the release PR and record the local checks, results and any blockers. For a bug fix, reproduce the failure and run a focused regression test.

For UI changes, embed matching before and after captures in the PR and final reply. Use video for motion. Verify both comparisons are viewable.

Finish the thread after reporting the PR and verification results. Leave full CI to the release thread unless the user explicitly requests a run. A one-time audit does not authorize a new CI requirement.

## Releases

Wait for the user’s go-ahead. Reconcile the included PRs and dependencies, resolve conflicts, bump the version and run the release workflow in dry-run mode on the candidate. It includes full CI. Fix failures and verify the final revision before merging to master. The version bump triggers publication. Check the published artifacts and open the next draft release PR.

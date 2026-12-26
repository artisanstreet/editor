# Development

See [AGENTS.md](../AGENTS.md) for the PR and release workflow.

Use the [agent tooling evaluation](agent-evaluation.md) to replay a failure or compare a prompt, skill or MCP change on isolated Forges.

## Prerequisites

- Windows 11 with WSL 2. Forge and `ae` build and run inside WSL; the Aqua Editor is a native Windows executable cross-compiled from WSL.
- Or a Mac with Apple Silicon. Forge, `ae` and the Aqua Editor build natively in the `cargo-macos` shell.
- Nix with flakes enabled (`experimental-features = nix-command flakes`). The flake provides the pinned Rust toolchain (`rust-toolchain.toml`), the MinGW cross toolchain and every other build tool.
- `cargo-nextest` for the test suites.
- Forge-only work also builds on plain Linux (`--linux`).

## The dev loop

Run everything from the checkout root. `nix run .#dev` takes a command and options:

| Command | Builds | Installs |
| --- | --- | --- |
| `run` (default) | Forge, `ae`, the Editor | Forge and the Editor |
| `forge` | Forge and `ae` | Forge only |
| `editor` | `ae` and the Editor | the Editor only |
| `build` | Forge, `ae`, the Editor | nothing |
| `--client-only` | the Editor | nothing; opens a new client |

From WSL the Editor is the Windows executable; on a Mac it is the macOS build.

Other options: `--linux` builds Forge-only on Linux, `--dhat` enables Forge heap profiling (Forge-only). `nix run .#release` is the same loop with Cargo's release profile; `nix run .#devfast` builds the Linux side with Blaze. Build output goes to `target/dev`.

## What a dev install touches

There is one Artisan install per system. `run`, `forge` and `editor` stage the build into a fresh `target/dev/stage-*` directory and run `ae services install --from <stage> --yes`, the same path a release update takes. The data folders (`%LOCALAPPDATA%\Artisan Street\<App>\data` on Windows, `$XDG_DATA_HOME/artisan-street/<app>/data` on Linux, `~/Library/Application Support/Artisan Street/<App>/data` on macOS) are kept. On macOS the Editor gets `~/Applications/Artisan Editor.app`, a signed copy of the installed binary that every update replaces, because macOS only lets a signed app show notifications. It is registered for `artisan://` links, and Forge gets a launch agent, `~/Library/LaunchAgents/com.artisanstreet.forge.plist`, that starts it at login. On systemd a Forge install runs as its own transient unit. With the same database schema and executable path, the current Forge keeps serving until the replacement is ready. The first update that relocates Forge to its XDG layout requires a restart.

Each invocation stages into its own directory and deletes it when the installer finishes, also when it fails, so concurrent dev installs never read each other's files.

To try a change without replacing anything, use `build` or `--client-only`. A client-only launch copies the Editor to `%TEMP%\artisan-editor-dev-*` (on macOS, `$TMPDIR/artisan-editor-dev-*`) so the build output stays writable while it runs, and connects to the installed Forge. Each launch deletes the copies left by clients that have since closed; a running client's copy is locked by Windows and kept.

Never point a dev install at a machine whose install you are not allowed to replace. For installer work, test against the stubs in `tests/nix/dev.py` and the `ae` tests instead.

## Building and testing

```sh
CARGO_TARGET_DIR=target/integration cargo clippy -p <crate> --all-targets -- -D warnings
CARGO_TARGET_DIR=target/integration cargo nextest run -p <crate>
rustfmt --edition 2024 --config-path rustfmt.toml <changed .rs files>
```

Crates with `cfg(windows)` code also need the Windows target:

```sh
nix develop .#cargo-windows --command cargo clippy -p <crate> --target x86_64-pc-windows-gnu --all-targets -- -D warnings
```

Forge's end-to-end tests (`crates/forge-http/tests/replay`) replay engine transcripts through a real Forge: the `replay_engine` example stands in for Claude, ChatGPT or OpenCode, plays the steps in `crates/forge-engines/transcripts/replay/<engine>/<case>.jsonl` and fails the run, naming both frames, when Forge sends something the transcript did not expect. A transcript is JSON lines: a `transcript` header saying whether it was `recorded` or written by hand (`synthetic`), then one `launch` per engine process, each holding `out` frames the engine writes, `in` frames it waits for, `closed` where Forge closed its input, `exit` where the engine dies with a code and, for OpenCode, `request` lines with the HTTP reply. To turn a bug report into a fixture, record it from its engine traces (`traces/<engine>-<thread>-<ms>.jsonl` in the Forge data folder, one file per launch, given in launch order): `cargo run -p test-support --features transcript --bin record -- <fixture.jsonl> <trace.jsonl>... [--scrub <text>=<replacement>]...`. The recorder replaces your home folder with `/home/user` and refuses traces that dropped or cut frames; read the fixture before committing it and scrub any other names, paths, tokens or message text that are personal, since streamed deltas can split them where no scrub reaches. OpenCode traces hold only the server's console, not its HTTP traffic, so OpenCode fixtures are written by hand.

`crates/forge-http/tests/simulation.rs` drives the same replaying engine through seeded faults: a seed picks a session of messages, drafts, Forge restarts and kills, engines that die mid-turn, lost or cut requests, dropped event streams, failing disk commits and clock steps, then checks what a user would notice (no run left running, every acknowledged message delivered once, gap-free seq, the last draft kept, failures typed). CI runs a few fixed seeds; `SIMULATION_SWEEP=<count>` sweeps that many random ones. A failing seed prints its actions and `SIMULATION_SEED=<seed> cargo nextest run -p forge-http --test simulation --example replay_engine` to replay it. The disk faults and clock steps come from the `test-support` features of `forge-store` and `artisan-api`, which no shipped build enables.

`crates/forge-http/tests/contract.rs` installs the newest Claude Code, ChatGPT and OpenCode the way Forge does and checks Forge reads their status probes; with an API key in the environment it also runs one prompt and fails on frame shapes no recorded transcript has. It needs the network, so CI skips it; run it with `cargo nextest run -p forge-http --test contract`.

Released data stays readable: `crates/forge-store/tests/fixtures/released/` holds a database written by the last released Forge (schema 26), which today's Forge must open, migrate, back up and roll back, and `crates/editor-core/tests/core/released_forge/` holds that Forge's answers, which today's Editor must read. Make new ones with the released source, never with today's code.

Outside the workspace:

```sh
python3 tests/nix/dev.py
python3 tests/release.py
python3 vendor/highlighting/verify.py
python3 vendor/mermaid-rs-renderer/verify.py
cargo nextest run --manifest-path vendor/highlighting/validation/Cargo.toml --locked --cargo-profile release
cargo run --manifest-path vendor/highlighting/validation/Cargo.toml --locked --release --bin check_patterns
```

## iPhone and iPad

The Editor also builds as a native iOS app. It connects to Forges through the account and never runs one, so everything that needs a local computer is left out.

On a Mac with Xcode, rustup and CMake, boot a simulator and run:

```sh
scripts/ios.sh simulator
```

This builds, installs and opens the app. `scripts/ios.sh device --release` builds and signs it for a real device and needs `IOS_SIGNING_IDENTITY`, `IOS_TEAM_ID` and `IOS_PROVISIONING_PROFILE`.

`AST_CORE_BASE_URL` and `AST_RELAY_URL` point the app at another Core and Relay. Pass them to the simulator with a `SIMCTL_CHILD_` prefix.

Passkeys are bound to a domain. The app's entitlements name `artisan.st`, and that site must list the app under `webcredentials` in `/.well-known/apple-app-site-association`. To try passkeys against a local Core:

1. Serve that file over HTTPS on port 443 of a host the simulator trusts, listing `ARTISANDEV.com.artisanstreet.editor`.
2. Copy `crates/editor-aqua/ios/Editor.entitlements`, change the domain to `webcredentials:<host>?mode=developer`, and point `EDITOR_IOS_ENTITLEMENTS` at the copy.
3. Set `CORE_PASSKEY_RP_ID` and `CORE_PASSKEY_ORIGINS` in Core to the same host.
4. Enrol Face ID in the simulator under Features.

iOS suspends the app soon after it leaves the screen, so a notification only arrives for work that finishes within that time.

## Release checks

After the user approves a release, land the version bump on development and keep the release PR in draft. From a clean Linux checkout at its head, run `python3 src/preflight.py PR_NUMBER`. This requires GitHub CLI access to manage the repository variable RELEASE_PREFLIGHT. The command checks the version and PR, runs formatting, repository rules, dependency checks, Clippy, workspace tests and tooling tests, checks both revisions again, records the PR number, head, base and title, and marks the PR ready. The Rust suite excludes live provider contracts and performance budgets. Only this transition with matching verification starts CI.

A failed check or a changed revision requires another local pass. Return the PR to draft before repeating the command. Never use Actions reruns. Confirm the release run built the current commit successfully before merging with a merge commit within seven days. Publication checks the merge parents and tree, then signs and publishes the stored artifacts. If artifacts expire, refresh the candidate before merging.

## Terms in user-facing copy

Every user-visible string, the README and the docs use one word per concept. Internal identifiers keep their names.

| Term | Means | Not |
| --- | --- | --- |
| Forge | The server that runs engines and serves the Editor; settings that live there are "on this Forge". | host |
| machine | The computer a Forge runs on; "Pair this machine" adds its Forge to the account. | host, device |
| device | The computer the Editor runs on, for Editor-only settings. | machine |
| Artisan account | The account you sign in to; it lists your Forges. | AST account |
| engine | Claude Code, ChatGPT or OpenCode. | harness |
| Try again | The label of every recovery button. | Retry |

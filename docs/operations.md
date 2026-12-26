# Operations

Runbooks for an installed Artisan: Forge, the Editor and `ae`.

## Where things live

### Linux and WSL

| What | Path |
| --- | --- |
| Executables and release metadata | `~/.local/lib/artisan-street/<app>/`, with `ae` at `~/.local/bin/ae` |
| Durable data | `$XDG_DATA_HOME/artisan-street/<app>/data/` (default `~/.local/share`) |
| Config | `$XDG_CONFIG_HOME/artisan-street/<app>/` (default `~/.config`) |
| Logs, traces, and crash reports | `$XDG_STATE_HOME/artisan-street/<app>/` (default `~/.local/state`) |
| Regenerable Forge images | `$XDG_CACHE_HOME/artisan-street/forge/` (default `~/.cache`), in `run-images/` and `variants/` |
| Live Forge registry and PID | `$XDG_RUNTIME_DIR/artisan-street/forge/`, with a separate namespace for custom data paths |

`ae services install --location` sets the executable and durable data prefix. The setting is recorded in `$XDG_CONFIG_HOME/artisan-street/location`. Upgrading a default install relocates its executables and imports settings and diagnostics while retaining legacy copies for rollback. Upgrading a custom install keeps its existing executable and durable data paths.

Forge’s durable data directory contains `forge.sqlite3`, its SQLite sidecars and schema backups, original attachments, engine homes, and scratch work. Forge logs to `journalctl --user -u artisan-forge.service` under systemd. A detached Forge logs to `forge.log` in its state directory and keeps four rotated 16 MiB files. The Editor writes `logs/editor.log` in its state directory and keeps six rotated 8 MiB files.

### Windows and macOS

On Windows the root is `%LOCALAPPDATA%\Artisan Street`. On macOS it is `~/Library/Application Support/Artisan Street`. Each app keeps its binaries and version in `<root>/<app>/` and its data and state in `<root>/<app>/data/`. A custom root is recorded in the default root’s `location` file.

`ae services` shows what is installed. `ae forge status` shows whether Forge runs and answers its health check, its account, where its log is, and every problem it found. Add `--json` to either for scripts.

## Permission modes

Forge doesn't confine engines itself; in Auto each engine's own harness does, except claude.ai, whose tools run inside Forge. In Auto, claude.ai asks before anything only a project's own settings would allow: allow rules and `acceptEdits` in a project's `.claude/settings.json` or `.claude/settings.local.json` never skip approval, while the engine's own Claude settings still can, and a project's ask and deny rules still apply. Claude runs in its auto permission mode, ChatGPT runs in its `workspace-write` sandbox with its reviewer deciding what else may run, and OpenCode asks before every shell command and before it reads or writes outside its worktree, except in the folders Forge hands it. Full access runs every engine without limits.

Artisan’s own tools leave asking to the engine. In Auto they ask themselves only before a call that would leave the engine’s sandbox (adding or turning on an MCP server, using the apps on a computer) or delete something for good (a skill found in a harness, threads through a retention limit). In Full access they never ask. Handoffs still wait for the user in both, because there the user does the work.

Where Forge runs in a delegated cgroup, every Auto launch gets its own cgroup, and Forge kills everything in it, including processes detached with `setsid`, when that launch ends, which is normally the end of the run. A ChatGPT Auto app-server is shared by the runs that use it and outlives them: its cgroup is killed when the server exits, which is once it has no runs and every thread on it has been idle for 30 minutes. Processes a Full-access run detaches, such as a dev server, outlive the run. Agents, new threads and messages started through Artisan's tools never get more access than the stricter of the thread's mode and the mode its running engine was launched in.

## Forge is unhealthy

`ae forge status` asks the running Forge gateway's `/health` endpoint (on Linux and WSL), which checks that the serving backend speaks the gateway's protocol and database schema. An unhealthy Forge is reported as `Forge isn't healthy: <cause>; see <log>`, naming the step that failed: no gateway record, no answer, a refused token, the backend's own reason, or an unexpected status.

1. Read the cause and the log `ae forge status` points at.
2. `ae forge restart`.
3. If it stays unhealthy after a restart, treat it as a failed update or a damaged database below.

## Automatic updates

The installed Editor and Forge check the signed release feed at startup and once an hour. Normal use of the installed `ae` can also start a check in the background. They share a schedule and a lock on each operating system. A Windows install and each WSL distribution check their own programs. A failed check retries after a minute, doubling the delay up to an hour. The `release-check` file in the state directory for `ae` records the last outcome and the step that failed.

Only installed programs on the same feed move forward. Local builds and explicitly pinned releases stay put. The Editor keeps its current window and uses the replacement on the next launch. A running Forge can hand off to a compatible release on Unix. When a restart is necessary, it waits for active runs to finish and keeps incoming messages queued. A stopped Forge stays stopped.

## A failed update

The installer verifies the manifest signature and the digest of each downloaded file. It stages each program in `.incoming-*`, records the replacement in `.install-journal`, moves existing files aside and installs the new files. Each program settles independently. The next check picks up any remaining programs.

A failed download leaves the installed programs in place. A failed swap restores the previous files. If a restarted Forge cannot start, the installer attempts to restore its previous files and database and start it again. An interrupted install is recovered under the install lock. Keep the journal and `.old-*` files until recovery finishes.

## Rolling back a release

```sh
ae services install --version <older version>
```

This pins the selected release across background checks. An explicit `ae services update` can move it forward to a newer release and resume tracking. A local build must first be replaced by a release install.

If the newer release migrated the database, Forge wrote `forge.sqlite3.schema-<old schema>` before migrating (one backup is kept; older ones are deleted). When the older Forge starts and finds a database newer than it supports, it:

1. copies the newer database aside as `forge.sqlite3.rolled-back-from-<newer schema>-<n>`,
2. renames the backup over `forge.sqlite3`,
3. logs `rolled the database back to the schema this Forge supports; newer data was set aside`.

Threads and settings changed after the upgrade stay in the set-aside copy; they are not merged back. If there is no backup, Forge refuses to start and says where it looked. If it reports the database is still open in another process, stop every Forge (`ae forge stop`) and start again.

## A damaged database

Forge does not check the database's integrity itself; corruption shows up as errors opening or reading `forge.sqlite3` in the Forge log or `ae forge status`.

1. `ae forge stop`, and confirm with `ae forge status` that Forge is stopped.
2. Copy the whole `<root>/forge/data` folder somewhere safe before touching anything.
3. Check it: `sqlite3 forge.sqlite3 'PRAGMA integrity_check;'` (with the `-wal` file next to it, so committed transactions are included).
4. If it reports problems, recover what SQLite can read: `sqlite3 forge.sqlite3 '.recover' | sqlite3 recovered.sqlite3`, check `recovered.sqlite3` the same way, then move the damaged files (`forge.sqlite3`, `-wal`, `-shm`) aside and rename `recovered.sqlite3` to `forge.sqlite3`.
5. If recovery fails and a `forge.sqlite3.schema-<n>` backup exists for the current schema, renaming it over `forge.sqlite3` restores the state from before the last upgrade.
6. As a last resort, move the database files aside and start Forge with an empty database: threads, projects and paired devices are lost, and Editors have to pair again.
7. `ae forge start`, then `ae forge status`.

## Crash reports and telemetry

When the Editor, Forge or `ae` hits a broken invariant, it writes a crash report before aborting. The report includes the message, source location, span trace, backtrace and the last 200 log lines. The report's path is printed to stderr. Reports are plain local files in `crashes/` under the app’s state directory. Nothing collects or uploads them, and Artisan sends no telemetry. To report a crash, attach the file by hand.

Forge writes one trace per engine process to `traces/<engine>-<thread>-<unix ms>.jsonl` under its state directory. The trace includes raw frames Forge sent (`in`) and the engine wrote (`out`), stderr, notes such as why Forge closed the engine's input, `dropped` and `truncated_from` markers where a trace hit its 64 MiB or 256 KiB-per-record limit, and an `end` record once the process is gone. Traces are private files. Launch credentials (MCP URLs, headers and environment secrets, the Artisan gateway token) are replaced with `[redacted]`. Prompts, replies and tool output are kept as the engine saw them. Forge keeps the newest traces up to 256 MiB in total and deletes traces older than 7 days at startup and when a trace begins. Attach the traces for the affected thread to a bug report by hand.

Release builds keep split debug symbols (`.dwp`, `.dSYM`, `.pdb`). They are uploaded as `symbols-<os>-<arch>` artifacts of the release workflow run and kept for 90 days, which bounds how long a release's backtraces can be symbolized.

## CI artifacts and caches

- Release workflow artifacts: the per-platform `release-*` builds and `release-complete-unsigned` are kept for 7 days, since the published release holds the final assets; `symbols-*` are kept for 90 days.
- Blacksmith caches Cargo downloads and build outputs within a release PR. The restore key includes the target, compiler, Cargo and Cargo configuration. macOS also includes Xcode and the SDK. A changed lockfile can reuse the matching toolchain cache. The release check saves its cache even when a check fails, under a key that ends in the run ID, so the next attempt starts from compiled dependencies.
- The Linux, macOS, Windows and browser builds use the Rust nightly from release 0.0.2. Update the date in `.github/actions/release-cache/action.yml` when upgrading the release compiler. Local development uses the workspace toolchain.
- The Windows programs are built on Linux in the `release-windows` Nix shell, with clang-cl, lld-link and the Microsoft SDK pinned by nixpkgs. The `check-windows` job then runs `ae`, starts Forge until it answers a request, and opens the Editor on Windows before the release is assembled.
- The shared R2 bucket `artisan-sccache` stores individual compiler results under `rust/release/<target>/<toolchain hash>`. Keep the bucket lifecycle rule on the `rust/` prefix. A version bump leaves unchanged dependencies eligible for reuse across release PRs. Inspect each build’s sccache statistics for hits, misses and errors. Linking, packaging and signing still run for each new release.
- The release run reuses the built video decoder until `src/release.py`, the release workflow or the runner changes.

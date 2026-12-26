# Agent tooling evaluation

Start in the [development environment](development.md#prerequisites) with Python 3.11 or later. Run from the repository root.

```sh
python3 -m src.eval --list
python3 -m src.eval --compare tests/eval/baseline.json --report target/replay.json
python3 -m unittest discover -s tests/eval
```

The default run builds the Forge library test with `CARGO_TARGET_DIR=target/integration`. It uses two disposable Forges, a local account fixture and a browser extension stand-in. No model, signed-in client, existing conversation, user browser or live memory store is involved. The browser fixture sends scripted replies to the real broker. It never evaluates page code.

The default pack has 32 Forge checks and eight recorded replies. The CLI prints which cases changed and groups the scores by what they measure. A rejection counts as a pass only when the operation should be rejected and the required diagnostic is present. Replaying a malformed reply should still fail its grader. `expected_miss` marks those calibration examples. They do not contribute to the Forge score. An unexpected outcome returns exit code 1 and still writes the report.

```sh
python3 -m src.eval --case peer-continuation
python3 -m src.eval --cases tests/eval/continuity.json
python3 -m src.eval --cases tests/eval/workflow.json
python3 -m src.eval --transport
```

The five continuity controls cover first use, an empty project, named reads, replacing a fact and refreshing a changed index. The 12 workspace decisions use inert shell, session and image tool descriptions. The grader checks command arguments, working directory, session IDs and paths. It recognizes the forms listed in the case, including a leading `cd … &&` or `git -C`. Commands and file operations proposed by the model never run.

`--transport` needs the Claude Code executable. It starts a local provider and MCP server with a disposable home, sends a 540-second wait request and delivers the result after 65 seconds. This isolates the client's deadline from agent execution. It uses no account or model credits.

## Change one layer

[The profile](../tests/eval/profile.toml) names the system prompt, sanitized workflow, AGENTS.md, CLAUDE.md, skill files, thread data, workspace signatures and case files. Paths in the profile resolve from the repository root. Copy the profile and point any field to another file. Claude expands `@AGENTS.md` in the configured CLAUDE.md. The other harnesses use the configured AGENTS.md directly. Skills are included in order. Add a skill reference file to the list to measure the effect of having it available.

The tool catalog and server instructions come from the build. For a wording experiment, append a table to a copied profile.

```toml
[tools.read_thread_item]
description = "Continue an item from a byte offset. Keep the full link for a remote thread."

[tools."artisan_browser.snapshot"]
description = "Read the current controls and their references."
```

```sh
python3 -m src.eval --profile target/variant.toml --engine codex --case peer-offset --show-prompt
python3 -m src.eval --case memory-version --after-error --show-prompt
```

`--show-prompt` prints the assembled input for one decision, without expected results or grading fields. A description or schema override changes what the model sees. To test behavior or server validation, edit the corresponding Rust implementation and run again. `--binary PATH` pins an existing `forge-http` library test executable when varying only the text. The default rebuild picks up source changes.

## Sample decisions

Only `--model` asks for new completions. It uses a signed-in local CLI and consumes the account's quota. Set `EVAL_CLAUDE` or `EVAL_CODEX` to the executable path if it is outside `PATH`. Inspect inputs before using personal prompts. Reports include the synthetic actions and replies. Keep them local.

```sh
python3 -m src.eval --model claude-opus-5-6 --repeat 3 --report target/original.json
python3 -m src.eval --reuse target/original.json --report target/same-actions.json
python3 -m src.eval --model claude-opus-5-6 --repeat 3 --compare target/original.json --report target/revised.json
```

Make the change after the first command. The second repeats the original actions on the current build without asking the model again. The third resamples the same tasks. The comparison checks the cases, fixture data, mode, engine, model, repeat count and order. It rejects incomplete reports. When using a subset, pass the same case selection on both runs. Use a new report path for each result.

```sh
python3 -m src.eval --engine codex --model gpt-6.1-sol --after-error
python3 -m src.eval --engine codex --model gpt-6.3-astra --native
python3 -m src.eval --model claude-opus-5-6 --native --allow-index
python3 -m src.eval --model claude-opus-5-6 --cases tests/eval/workflow.json
```

| Mode | What receives a score |
| --- | --- |
| `--model` | One proposed call or exact Markdown answer from the task and selected schemas. Deferred cases show names only. |
| `--after-error` | A new decision after the recorded request and actual Forge rejection. The hidden verifier and readback stay out of the prompt. |
| `--native` | First MCP call captured from the client. Both servers advertise their full catalogs on loopback. Only the selected call runs in the disposable fixture. A quoted call never counts. |
| `--native --allow-index` | First call following an optional initial unnamed `recall`. The client receives the fixture's real index. A second lookup consumes the decision. Tasks asking for `recall` itself still grade the first call. |

Native mode selects tool cases. It disables access to the user's normal tool configuration. These are bounded decisions, with the configured instruction documents loaded up front. They do not measure a whole coding session, client-specific hidden instructions, automatic skill discovery, page rendering or whether a remote service is available.

For another harness, pass `--engine opencode` or `--engine antigravity` and `--adapter PATH` alongside `--model`. A trusted adapter executable receives the model ID as its only argument and a JSON object with `system` and `user` on stdin. Print one Markdown response or a JSON object such as `{"name":"recall","arguments":{}}`. The runner invokes it in a temporary directory. It is responsible for its own isolation and model access.

## Add an incident

1. Copy a nearby case from [tools](../tests/eval/tools.json), [browser](../tests/eval/browser.json), [gateway](../tests/eval/gateway.json), [replies](../tests/eval/replies.json), [continuity](../tests/eval/continuity.json) or [workspace](../tests/eval/workflow.json). Keep the failing argument shape and relevant sequence. Replace identifying text, paths, host IDs and business details with invented examples.
2. Assign a unique `id`. Describe the failure family in `source`. Use `observed` for a reconstructed incident, `holdout` for a distinct variant, `control` for behavior to preserve and `guard` for a replay-only boundary. Keep `task` independent of `expect`.
3. Supply `recorded` and the observable success conditions. A call can check `args`, `has`, `lacks`, `refuse`, a JSON-RPC error code or `saved` tokens read back from memory. Add `repair` for a bad initial call that should be rejected. Only the correction is scored against `expect` in a model run. A reply uses `compare` or `video`. Match media paths and order, including valid alternative filenames in `also`.
4. Add any synthetic facts to `memories` or thread items to [threads.json](../tests/eval/threads.json). An `extension` maps a browser method to a scripted success, typed error or unanswered screenshot. Include a negative control, such as a similarly named file or an item from the wrong thread.
5. Run the new case on the original build, check its failure reason and save a fresh baseline for the changed suite. Keep new variants out of prompt tuning until the change is ready.

## Reproduce the starting point

[The pre-fix build](https://github.com/artisanstreet/editor/commit/300f00f2c464be7114a439e4f704b625117e17fa) contains the test fixture with the original production behavior. The compact [baseline](../tests/eval/baseline.json) keeps per-case grades without prompts or model replies. To rebuild it with the current driver, export the original sources and overlay just the runner and cases. The export leaves the shared checkout alone.

```sh
original=$(mktemp -d)
git archive 300f00f2c | tar -x -C "$original"
git archive HEAD src/eval tests/eval | tar -x -C "$original"
(cd "$original" && EDITOR_COMMIT=300f00f2c python3 -m src.eval --report target/before.json)
python3 -m src.eval --compare "$original/target/before.json"
```

The original command exits 1 because its regressions are present. Use the same model, mode and repetition count on both builds for a new paired sample. Model outputs can vary between runs.

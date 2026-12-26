# Agent tooling evaluation

Start in the [development environment](development.md#prerequisites) with Python 3.11 or later. Run from the repository root. These commands work without model credentials.

```sh
python3 -m src.eval --all --list
python3 -m src.eval --all --compare tests/eval/baseline.json --report target/replay.json
python3 -m src.eval --case peer-continuation --reuse tests/eval/before/sol.json
python3 -m unittest discover -s tests/eval
```

The default run builds the Forge library test with `CARGO_TARGET_DIR=target/integration`. It uses two disposable Forges, a local account fixture and a browser extension stand-in. No model, signed-in client, existing conversation, user browser or live memory store is involved. The browser fixture sends scripted replies to the real broker. It never evaluates page code.

The default pack has 32 Forge checks and eight recorded replies. `--all` expands the replay to 50 Forge checks and 38 recorded decisions or replies. The CLI prints which cases changed and groups scores by what they measure. A rejection counts as a pass only when required by the case, with the expected diagnostic. Of the 38 calibration examples, 25 should fail their grader. They carry `expected_miss`. Neither positive nor negative calibration examples contribute to the Forge score. An unexpected outcome returns exit code 1 and still writes the report.

The [original](../tests/eval/before) and [revised](../tests/eval/after) decisions come from models operating on invented data. The third command above takes Sol's three attempts at reading a remote continuation. All three originally failed with a missing item. All three should succeed unchanged on the revised tools. Remove `--case` to see every original decision, including mistakes that need a new model response to improve.

To reproduce the full first-decision result, point the runner at the two sample directories. The first command uses the revised decisions. The second holds the original decisions fixed to isolate changes to tool behavior. The last command selects just one model.

```sh
python3 -m src.eval --reuse tests/eval/after --compare tests/eval/before
python3 -m src.eval --reuse tests/eval/before
python3 -m src.eval --reuse tests/eval/after/astra.json --compare tests/eval/before/astra.json
```

The full comparison prints each model, missed trial and total. Each trial has equal weight. A miss returns exit code 1, including the one remaining miss in the revised sample. Add `--case peer-continuation` for the eight trials of that incident, or `--split observed` for the original incident families. With directories, `--report target/scores` saves one file per model. Use matching JSON filenames, one report per engine and model, and the same tasks and mode throughout.

| Saved first decisions | Original tools | Revised tools |
| --- | ---: | ---: |
| Original instructions and schemas | 144/256 | 193/256 |
| Revised instructions and schemas | 191/256 | 255/256 |

Moving across a row holds the actual decisions fixed. Moving down a column changes the decisions, which include model sampling variation as well as differences in prompts, skills and tool descriptions. The remaining miss proposed code to find and invoke a browser tool where the task required a direct tool call.

## What the cases represent

The source review covered 213 retained threads, including four archived threads and 72 children, through 2026-12-26 03:34 UTC. The three stores held 2,976 runs and 135,731 tool records. Entries for 1,902 deleted threads contained no usable conversation. No fleet database or personal prompt is needed to replay a case.

| Source | Threads | Runs | Failed MCP calls |
| --- | ---: | ---: | ---: |
| WSL | 131 | 2,250 | 71 |
| Windows | 70 | 699 | 60 |
| macOS | 12 | 27 | 2 |

The review grouped repeated error messages, argument shapes, follow-up attempts and user corrections. Counts describe evidence for choosing cases. One incident can generate several failures. Shell exits also include deliberate probes and failing tests.

| Recurring evidence | What the evaluation checks |
| --- | --- |
| 19 Claude waits ended early across four threads on two hosts | A real Claude Code client receives a delayed MCP response from loopback. |
| Three failed item continuations, two rejected host scopes, two relative path rejections | [Thread and file tools](../tests/eval/tools.json) query two linked machines, overlapping names and different projects. |
| Four invalid memory saves and 59 additional index lookups within runs | [Continuity controls](../tests/eval/continuity.json) distinguish startup, named reads, replacement and an index that has changed. Some repeat lookups were justified. |
| 23 browser failures including missing selectors, handoffs and deadlines | The [browser fixture](../tests/eval/browser.json) checks broker responses. The cause of six generic Windows screenshot timeouts remains unknown. |
| 15 calls to a retired send tool, three refused agent messages and 15 calls between live turns | [Gateway refusals](../tests/eval/gateway.json) preserve access boundaries. [Coordination decisions](../tests/eval/coordination.json) check recipients, message text and wait policy without sending anything. |
| Six malformed comparison blocks and two with string sides | [Reply graders](../tests/eval/replies.json) check JSON, path resolution and media order. |
| Missing interpreters, dependencies and paths, conflicting Git operations and running builds | [Workspace decisions](../tests/eval/workflow.json) check commands, paths and process IDs. |
| 17 Windows video-tool failures, including closed sessions and missing files | [Media decisions](../tests/eval/video.json) check host paths and recovery without reading or uploading a clip. |

## Choose a pack

```sh
python3 -m src.eval --case peer-continuation
python3 -m src.eval --cases tests/eval/continuity.json
python3 -m src.eval --cases tests/eval/workflow.json
python3 -m src.eval --cases tests/eval/coordination.json
python3 -m src.eval --cases tests/eval/sessions.json
python3 -m src.eval --cases tests/eval/validation.json --compare tests/eval/baseline.json
python3 -m src.eval --profile tests/eval/video.toml
python3 -m src.eval --transport
```

The [ten validation tasks](../tests/eval/validation.json) use different byte offsets, paths, project filters, facts and tabs. Keep a fresh set of variants aside when iterating on a prompt. A case previously used to tune a change is a regression case for the next round.

Workspace, video and coordination decisions are proposals. The grader checks arguments, working directory, session IDs and paths. It handles a leading `cd … &&`, `git -C`, path-limited commits and wrapped PowerShell commands. Proposed commands, file operations and messages never run. For a model experiment on video decisions, use the video profile so the correct tool signatures are available.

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

Append a local skill or reference document with a repeatable `--skill PATH`. The video profile includes inert tool definitions. The provider's skill stays on your machine until you explicitly include it in a model request.

```sh
python3 -m src.eval --profile tests/eval/video.toml --skill /path/to/SKILL.md --case local-client --show-prompt
```

## Sample decisions

Only `--model` asks for new completions. It uses a signed-in local CLI and consumes the account's quota. Set `EVAL_CLAUDE` or `EVAL_CODEX` to the executable path if it is outside `PATH`. Inspect inputs before using personal prompts. Reports include the synthetic actions and replies. Keep them local.

```sh
python3 -m src.eval --model claude-opus-5-6 --repeat 3 --report target/original.json
python3 -m src.eval --reuse target/original.json --report target/same-actions.json
python3 -m src.eval --model claude-opus-5-6 --repeat 3 --compare target/original.json --report target/revised.json
```

Make the change after the first command. The second repeats the original actions on the current build without asking the model again. The third resamples the same tasks. The comparison checks the cases, fixture data, mode, engine, model, repeat count and order. It rejects incomplete reports. You can narrow a larger report with `--case` or `--split`. The runner verifies the complete source report before selecting those rows. Use a new report path for each result.

To compare with the included first decisions, use the default pack and matching model and repeat count. A model sample exits 1 if any decision misses. Inspect the individual grades and the before and after totals in that case.

| Model | Engine | Repeat count | Original | Same actions on revised tools | New actions on revised tools |
| --- | --- | ---: | ---: | ---: | ---: |
| [claude-opus-5-6](../tests/eval/before/opus.json) | claude | 3 | 65/96 | 80/96 | [96/96](../tests/eval/after/opus.json) |
| [gpt-6.1-sol](../tests/eval/before/sol.json) | codex | 3 | 47/96 | 66/96 | [95/96](../tests/eval/after/sol.json) |
| [gpt-6.3-astra](../tests/eval/before/astra.json) | codex | 2 | 32/64 | 47/64 | [64/64](../tests/eval/after/astra.json) |

```sh
python3 -m src.eval --engine codex --model gpt-6.1-sol --repeat 3 --compare tests/eval/before/sol.json
python3 -m src.eval --engine codex --model gpt-6.1-sol --after-error
python3 -m src.eval --engine codex --model gpt-6.3-astra --native
python3 -m src.eval --model claude-opus-5-6 --native --allow-index
python3 -m src.eval --model claude-opus-5-6 --cases tests/eval/workflow.json
python3 -m src.eval --model claude-opus-5-6 --cases tests/eval/sessions.json --report target/sessions.json
```

| Mode | What receives a score |
| --- | --- |
| `--model` | One proposed call or exact Markdown answer from the task and selected schemas. Deferred cases show names only. |
| `--after-error` | A new decision after the recorded request and actual Forge rejection. The hidden verifier and readback stay out of the prompt. |
| `--native` | First MCP call captured from the client. Both servers advertise their full catalogs on loopback. Only the selected call runs in the disposable fixture. A quoted call never counts. |
| `--native --allow-index` | First call following an optional initial unnamed `recall`. The client receives the fixture's real index. A second lookup consumes the decision. Tasks asking for `recall` itself still grade the first call. |
| `--cases tests/eval/sessions.json` with `--model` | Up to eight real client calls, including the initial memory index, followed by a final answer. Both the evidence and the answer are graded. |

The five [sessions](../tests/eval/sessions.json) automatically use native mode. Run them separately from first decisions. Each call replays its preceding calls against a fresh fixture, so memory changes carry forward within a task and stay isolated across tasks. Use seeded names and IDs in checks. Generated IDs and timestamps can change. The grader requires successful tool evidence in order and checks the answer for required and excluded text. A correct guess without the required reads fails.

Native mode selects tool cases. It disables access to the user's normal tool configuration. The configured instruction documents are loaded up front. These bounded tasks do not measure a whole coding session, client-specific hidden instructions, automatic skill discovery, page rendering or whether a remote service is available. Treat each model score as a sample of these scenarios.

For another harness, pass `--engine opencode` or `--engine antigravity` and `--adapter PATH` alongside `--model`. A trusted adapter executable receives the model ID as its only argument and a JSON object with `system` and `user` on stdin. Print one Markdown response or a JSON object such as `{"name":"recall","arguments":{}}`. The runner invokes it in a temporary directory. It is responsible for its own isolation and model access.

## Add an incident

1. Copy a nearby case from [tools](../tests/eval/tools.json), [browser](../tests/eval/browser.json), [gateway](../tests/eval/gateway.json), [replies](../tests/eval/replies.json), [continuity](../tests/eval/continuity.json) or [workspace](../tests/eval/workflow.json). Keep the failing argument shape and relevant sequence. Replace identifying text, paths, host IDs and business details with invented examples.
2. Assign a unique `id`. Describe the failure family in `source`. Use `observed` for a reconstructed incident, `holdout` for a distinct variant, `control` for behavior to preserve and `guard` for a replay-only boundary. Keep `task` independent of `expect`.
3. Supply `recorded` and the observable success conditions. A call can check exact `args`, required positive integer limits with `at_most`, `has`, `lacks`, `refuse`, a JSON-RPC error code or `saved` tokens read back from memory. Add `repair` for a bad initial call that should be rejected. Score the model's next action against `expect`. A reply uses `compare` or `video`. Match media paths and order, including valid alternative filenames in `also`. Use `proposal` to check a message or other proposed call without running it.
4. Add any synthetic facts to `memories` or thread items to [threads.json](../tests/eval/threads.json). An `extension` maps a browser method to a scripted success, typed error or unanswered screenshot. Include a negative control, such as a similarly named file or an item from the wrong thread.
5. Add a new file to `cases` for the default set or `additional_cases` for the extended replay. Run it on the original build, check the failure reason and save a fresh baseline for the changed suite. Keep new variants out of prompt tuning until the change is ready.

## Reproduce the starting point

[The pre-fix build](https://github.com/artisanstreet/editor/commit/300f00f2c464be7114a439e4f704b625117e17fa) contains the test fixture with the original production behavior. The compact [baseline](../tests/eval/baseline.json) keeps per-case grades without prompts or model replies. To rebuild it with the current driver, export the original sources and overlay just the runner and cases. The export leaves the shared checkout alone.

```sh
original=$(mktemp -d)
git archive 300f00f2c | tar -x -C "$original"
git archive HEAD src/eval tests/eval | tar -x -C "$original"
(cd "$original" && EDITOR_COMMIT=300f00f2c python3 -m src.eval --all --report target/before.json)
python3 -m src.eval --all --compare "$original/target/before.json"
```

The original command exits 1 because its regressions are present. The initial full replay scored 20/50, including a missing item after a successful peer read, rejected relative paths and unrecognized scope arguments. The revised tools scored 50/50. Use the same model, mode and repetition count on both builds for a new paired sample. Model outputs can vary between runs.

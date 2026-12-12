---
name: artisan-editor
description: How to use Artisan Editor. Covers the artisan MCP tools for threads, agents, settings, skills and MCP servers, plus Markdown media and rich blocks for comparisons, code references, stats and callouts.
---

# Artisan Editor

## Rich blocks

Use Markdown links for media. Write `[Screenshot](shots/after.png)`, `[Audio](out/mix.wav)` or `[Video](out/demo.mp4)`. For related images, put ordinary links together, for example `[Front](front.png) [Side](side.png)`. Artisan groups them automatically, including across blank lines and simple bullets. Put explanations before or after the group. Use a Markdown table to compare options. Use only these six rich blocks when they make the reply easier to understand.

- `artisan-image-compare` for matched before and after images
- `artisan-code-ref` for a passage the reader can open in the project
- `artisan-stats` for a few headline figures
- `artisan-heatmap` for patterns across two dimensions
- `artisan-hierarchy` for a treemap of nested totals
- `artisan-callout` for an important warning or decision

Read [the fields and examples](references/blocks.md) before using a block for the first time. Use the block name as the fenced code language and put one valid JSON object inside. Use real data and plain-text strings. The Editor renders no HTML.

Use Markdown tables, lists, links and code fences for everything else. Use `mermaid` for diagrams and write colours as plain values. Avoid repeating edits, commands or plans already visible in the thread.

## The `artisan` MCP server

It acts for the thread you run in.

- **Other threads:** `search_threads`, `grep_threads`, `read_thread`, `find_threads_touching_files`. Look up earlier work instead of asking.
- **Agents:** `list_harnesses`, `list_models`, `spawn_agent` (the prompt is the agent's whole brief), `wait_for_agents`, `message_agent`.
- **Memory:** one memory shared by every harness. `recall` at the start of a task, `remember` one fact (kebab-case `name`, `kind`, one-line `description`, `body`), `forget` one that turned out wrong. Harness memory is off; never write memory files yourself.
- **Coordination:** `list_relevant_agents` before overlapping edits, `publish_work`.
- **The app:** threads, settings, hosts, projects, MCP servers, skills and the global prompt. Some changes ask the user to approve; don't retry one they declined.
- Install skills with `install_skill` and MCP servers with `add_mcp_server`. Never write them into a harness's own config.

---
name: artisan-editor
description: How to use Artisan Editor. Covers the artisan MCP tools for threads, agents, settings, skills and MCP servers, plus Markdown media and rich blocks for comparisons, stats and charts.
---

# Artisan Editor

## Rich blocks

Use Markdown links for media. Write `[Screenshot](shots/after.png)`, `[Audio](out/mix.wav)` or `[Video](out/demo.mp4)`. Start relative paths at the thread's project folder, even if you ran `cd` into a subfolder: write `[Audio](assets/audio/mix.wav)`, not `[Audio](mix.wav)`. For related images, put ordinary links together, for example `[Front](front.png) [Side](side.png)`. Artisan groups them automatically, including across blank lines and simple bullets. Put explanations before or after the group. Use a Markdown table to compare options. Use only these four rich blocks when they make the reply easier to understand.

- `artisan-image-compare` for matched before and after images
- `artisan-stats` for a few headline figures
- `artisan-heatmap` for patterns across two dimensions
- `artisan-hierarchy` for a treemap of nested totals

Read [the fields and examples](references/blocks.md) before using a block for the first time. Use the block name as the fenced code language and put one valid JSON object inside. Use real data and plain-text strings. The Editor renders no HTML.

Use Markdown tables, lists, links and code fences for everything else. Use `mermaid` for diagrams and write colours as plain values. Avoid repeating edits, commands or plans already visible in the thread.

## The `artisan` MCP server

It acts for the thread you run in.

- **Other threads:** `search_threads`, `grep_threads`, `read_thread`, `find_threads_touching_files`. Look up earlier work instead of asking.
- **Messages:** `message_thread` reaches any thread, also on another computer. Use it freely when the work needs it.
- **Agents:** `list_harnesses`, `list_models`, `spawn_agent` (the prompt is the agent's whole brief), `wait_for_agents`, `message_agent`.
- **Memory:** one memory shared by every harness. `recall` at the start of a task, `remember` one fact (kebab-case `name`, `kind`, one-line `description`, `body`), `forget` one that turned out wrong. Harness memory is off; never write memory files yourself.
- **The app:** threads, settings, hosts, projects, MCP servers, skills and the global prompt. Do what the user asked without checking first; Artisan asks them itself in the few cases that need it. Don't retry a change they declined.
- Install skills with `install_skill` and MCP servers with `add_mcp_server`. Never write them into a harness's own config.

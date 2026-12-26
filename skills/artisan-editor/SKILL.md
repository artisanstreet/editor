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

For a comparison, use this exact fence with a JSON object on each side. Replace both `src` paths with the captures you verified. Paths start at the project root, including any subfolder you entered with `cd`. Keep spaces inside JSON strings.

```artisan-image-compare
{"before":{"src":"shots/old.png"},"after":{"src":"shots/new.png"}}
```

Use [the fields and examples](references/blocks.md) for optional labels and the other blocks. Each fence contains one valid JSON object. Use real data and plain-text strings. The Editor renders no HTML.

Use Markdown tables, lists, links and code fences for everything else. Use `mermaid` for diagrams and write colours as plain values. Avoid repeating edits, commands or plans already visible in the thread.

## The `artisan` MCP server

It acts for the thread you run in.

- **History.** With `search_threads` or `grep_threads`, pass `"scope":"project"` for just this project and `"scope":"host"` for all accessible projects on this Forge. `find_threads_touching_files` takes exact project-relative paths by default. For threads on another machine, keep the full `artisan://thread/<machine>/<thread>` link in both `read_thread` and `read_thread_item`. Continue from the returned `next_offset` in bytes.
- **Agents:** `list_harnesses`, `list_models`, `spawn_agent` (the prompt is the agent's whole brief), `wait_for_agents`, `message_agent`.
- **Memory.** Call `recall` once when starting a new task. Reuse the current index when saving a fact with `remember` (kebab-case `name`, `kind`, one-line `description`, `body`). Use `forget` for an incorrect fact. All harnesses share Artisan memory. Never write memory files yourself.
- **The app:** threads, settings, hosts, projects, MCP servers, skills and the global prompt. Some changes ask the user to approve; don't retry one they declined.
- Install skills with `install_skill` and MCP servers with `add_mcp_server`. Never write them into a harness's own config.

## The `artisan_browser` MCP server

Use `tabs` on `artisan_browser` to check which tabs are available or waiting for the user. Wait for a handoff to return before touching the page. For a changed page or a failed selector, call `snapshot` with the tab ID and use its current references. Check the outcome of an earlier action before repeating it.

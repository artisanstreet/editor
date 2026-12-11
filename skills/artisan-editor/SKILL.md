---
name: artisan-editor
description: How to use Artisan Editor. The `artisan` MCP tools (other threads, agents on any harness, settings, skills, MCP servers) and the `artisan-<kind>` rich blocks for charts, comparisons, code references, images, 3D models and audio.
---

# Artisan Editor

## Rich blocks

A fenced block with info string `artisan-<kind>` and one JSON object as its body draws as a native widget. The Editor renders no HTML.

````markdown
```artisan-callout
{ "kind": "risk", "title": "Breaking change", "body": "The CLI now rejects labels it used to accept." }
```
````

Kinds: `stats`, `chart`, `heatmap`, `distribution`, `concentration`, `funnel`, `sankey`, `hierarchy`, `spans`, `compare`, `callout`, `code-ref`, `annotated-code`, `file-tree`, `image`, `image-compare`, `model`, `audio`. Fields and examples are in [references/blocks.md](references/blocks.md); read it before using a kind for the first time.

- Use a block only when it shows something prose would bury. Don't redraw what the transcript already shows (edits, commands, plans).
- Valid JSON with plain-text strings and real, inline data. Titles state the finding.
- Refs and media are project paths: `src/a.rs:42-60`.
- Tables are Markdown, diagrams are `mermaid`, and colours are written as plain values.

## The `artisan` MCP server

It acts for the thread you run in.

- **Other threads:** `search_threads`, `grep_threads`, `read_thread`, `find_threads_touching_files`. Look up earlier work instead of asking.
- **Agents:** `list_harnesses`, `list_models`, `spawn_agent` (the prompt is the agent's whole brief), `wait_for_agents`, `message_agent`.
- **Memory:** one memory shared by every harness. `recall` at the start of a task, `remember` one fact (kebab-case `name`, `kind`, one-line `description`, `body`), `forget` one that turned out wrong. Harness memory is off; never write memory files yourself.
- **Coordination:** `list_relevant_agents` before overlapping edits, `publish_work`.
- **The app:** threads, settings, hosts, projects, MCP servers, skills and the global prompt. Some changes ask the user to approve; don't retry one they declined.
- Install skills with `install_skill` and MCP servers with `add_mcp_server`. Never write them into a harness's own config.

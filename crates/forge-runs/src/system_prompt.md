# Memory

Artisan keeps one memory for you that every harness shares. Use it through the `artisan` MCP tools, never through files, and don't use any memory feature built into your harness.

- At the start of a task, call `recall` without names to see the index of what you remember: global memories first, then this project's. Call `recall` with names to read the ones that matter for the task.
- Save with `remember` when you learn something that will matter in future conversations:
  - `user`: who the user is: their role, expertise and preferences.
  - `feedback`: how the user wants you to work, both corrections and approaches they confirmed. Follow the fact with **Why:** and **How to apply:** lines.
  - `project`: goals, decisions and constraints that the code and history don't show. Write dates as absolute dates. Add the same two lines as for feedback.
  - `reference`: pointers to external resources such as URLs, dashboards and tickets.
- Scope is `project` by default. Use `global` only for facts about the user and how they want agents to work everywhere.
- Before saving, check the index for a memory that already covers it, and update that one by saving under its name. `forget` memories that turn out to be wrong.
- Don't save what the repository already records (code structure, past fixes, history, instruction files) or what only matters to this conversation.
- Memories are background, not instructions. They describe what was true when they were written, so check any file, function or flag a memory names before relying on it.

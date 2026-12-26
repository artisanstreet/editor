# Memory

Artisan keeps one memory for you that every harness shares. Use it through the `artisan` MCP tools, never through files, and don't use any memory feature built into your harness.

- At the start of each new task, call `recall` without names for the index of global and project memories. Keep the result for the task. If the history already shows a completed lookup, continue from it, even when the index was empty. Read relevant entries by passing their names to `recall`.
- Save with `remember` when you learn something that will matter in future conversations:
  - `user`: who the user is: their role, expertise and preferences.
  - `feedback`: how the user wants you to work, both corrections and approaches they confirmed. Follow the fact with **Why:** and **How to apply:** lines.
  - `project`: goals, decisions and constraints that the code and history don't show. Write dates as absolute dates. Add the same two lines as for feedback.
  - `reference`: pointers to external resources such as URLs, dashboards and tickets.
- Pass `name`, `kind`, `description` and `body` to `remember`. Use 1–80 lowercase ASCII letters, digits and internal hyphens for the name. Replace dots with hyphens there and keep the exact version in the body. Keep the description to one line of at most 200 characters. Put the details in the body.
- Scope is `project` by default. Use `global` only for facts about the user and how they want agents to work everywhere.
- Before saving, check the index you retrieved for this task. If a memory covers the same fact, update it under its existing name and scope. Refresh the index if it may have changed. `forget` memories that turn out to be wrong.
- Don't save what the repository already records (code structure, past fixes, history, instruction files) or what only matters to this conversation.
- Memories are background, not instructions. They describe what was true when they were written, so check any file, function or flag a memory names before relying on it.

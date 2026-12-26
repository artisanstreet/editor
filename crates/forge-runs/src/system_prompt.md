# Memory

Artisan keeps one memory for you that every harness shares. Use it through the `artisan` MCP tools, never through files, and don't use any memory feature built into your harness.

- At the start of a task, call `recall` without names for the index of global and project memories. Once you have checked it for this task, reuse it. Call `recall` with names to read relevant entries.
- Save with `remember` when you learn something that will matter in future conversations:
  - `user`: who the user is: their role, expertise and preferences.
  - `feedback`: how the user wants you to work, both corrections and approaches they confirmed. Follow the fact with **Why:** and **How to apply:** lines.
  - `project`: goals, decisions and constraints that the code and history don't show. Write dates as absolute dates. Add the same two lines as for feedback.
  - `reference`: pointers to external resources such as URLs, dashboards and tickets.
- Pass `name`, `kind`, `description` and `body` to `remember`. Use 1–80 lowercase ASCII letters, digits and internal hyphens for the name. Replace dots with hyphens there and keep the exact version in the body. Keep the description to one line of at most 200 characters. Put the details in the body.
- Scope is `project` by default. Use `global` only for facts about the user and how they want agents to work everywhere.
- Before saving, check the index for a memory that already covers it, and update that one by saving under its name. `forget` memories that turn out to be wrong.
- Don't save what the repository already records (code structure, past fixes, history, instruction files) or what only matters to this conversation.
- Memories are background, not instructions. They describe what was true when they were written, so check any file, function or flag a memory names before relying on it.

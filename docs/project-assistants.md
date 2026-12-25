# Artisan Daemon

**Draft product and engineering specification, 21 December 2026**

Turn on **Settings → Experiments → Daemon** and Editor opens on a short briefing. Click a project and start talking. That conversation is always there, even if the assistant switches models, works on several things at once or picks up a task days later.

The experiment tests whether people can stop managing threads without losing track of work, control over their computers or confidence in their remaining usage.

## One assistant across projects

Your assistant always appears first, with the avatar and username you chose. Open that chat for anything personal or spanning several projects. Select a project underneath to talk to the same assistant with that project's work already in context. If you named your assistant Bev, the list might read **Bev**, **Editor**, **Cloud**.

All of these conversations are Daemons. “Main Daemon” and “Project Daemon” describe internal responsibilities only. Never display those distinctions as headings, badges, settings labels, notifications or introductions. Use the assistant's name and project names wherever people choose a conversation.

Internally, Main coordinates requests across accessible projects. Each project has its own persistent coordinator, chat, memory, workspace and tasks. It can answer directly in the shared voice and delegate to temporary Drones without an extra Main turn. The personal conversation works even before the first project is added.

### Who answers?

Ask Main “Can we ship Editor and Cloud together?” and it acknowledges once. It asks each Project Daemon for release readiness, passing only the relevant question and permitted context. Editor reports a green build. Cloud reports a pending migration. Main replies in the original chat with one recommendation and links to both tasks. Neither project receives the other project's conversation.

Open Cloud and say “check the migration again”. Its Daemon sees the existing task in Activity, updates it and answers in Cloud. Main can use the updated evidence without forwarding every project message. If the update unblocks an outstanding promise, Main follows through.

Keep one task ID across views, record the originating conversation and route decisions and results back there. A project can have several tasks under one cross-project request. Changes to the same task from either chat share one ordered history. A decision made in one place clears everywhere. Ask when the target is ambiguous. Main cannot extend a project's permissions, and an offline project must appear as unverified.

## A morning in Editor

You open Editor after a weekend away. Home already has something to read.

> **While you were away**\
> Updated today at 08:42
>
> **Editor**\
> The Mac scrolling fix passed on both machines. [Compare the recordings] before I merge it.
>
> **Cloud**\
> The deploy is waiting for staging to come back. I'll retry when it's healthy.

These are illustrative entries. In the product, each claim links to its source. Selecting Editor opens the existing conversation at the relevant message. You play the recordings and type “ship the second one”. The assistant checks which change you meant and whether it has permission to merge.

While checks run, you ask “why did we drop the floating sidebar again?” The assistant finds the original discussion and answers in the same chat. When the merge finishes, a single bubble links to the merged PR. The review disappears from Home even if the Summary bot hasn't run again.

## The switch changes the whole editor

The experiment starts off. Enabling it applies to every project. Sync the preference and assistant configuration through account settings. Resolve available engines, credentials and folders on the computer doing the work.

| Surface | Experiment enabled |
| --- | --- |
| Launch and Home | Open the saved briefing immediately. Replace New thread with Home. No blank prompt, project picker or composer on Home. |
| Sidebar | Pin the assistant at the very top, above Home and all projects. Keep it visible as projects scroll, reorder or gain unread messages. List each project once directly beneath it by icon and name. Keep Home in the navigation controls outside the conversation list. Mark unread replies and pending decisions on the owning chat. No nested thread list. Keep Search, Marketplace, Computers, Usage and account access. |
| Project | Open one ongoing chat. Show the project identity in the centered lip. Keep Activity and project settings within reach. |
| Composer | Send to the Daemon shown above the conversation. Keep attachments, dictation and send. Move the default model picker into assistant settings. A model change never creates a visible chat. |
| Navigation | New thread commands, shortcuts and empty tabs lead to Home. Opening the same project twice focuses its existing chat. Back from a briefing link restores the previous Home position. |
| Search and old links | Search across permitted project history. Open a historical thread or worker transcript as a read-only detail with an action to discuss it in the project chat. Preserve source links. |

Adding a project creates one assistant conversation idempotently, including when two clients open it together. Use the registered project identity, independent of display name, model and branch. The first visit focuses the composer. No setup interview.

Keep existing threads intact and searchable. Never concatenate them into the chat or replay old requests. Already running work stays accessible in Activity, including approvals and cancellation. Disabling the experiment restores ordinary thread navigation, stops new autonomous starts and pauses watches and briefing generation. Keep accepted work visible through its thread until it settles. Preserve assistant history and settings for reactivation. Reconcile outstanding work before resuming watches.

## Conversation layout

Remove the right side entirely in both Daemon chats. Remove the floating project, machine and branch card, its progress strip and the space reserved for them. Put execution details inside the relevant Activity entry. A cross-project conversation can involve several machines and branches at once.

Center the message column and composer on the same axis in all space between the sidebar and the right window edge. Keep a readable maximum width with equal gutters. Recalculate the center when the sidebar collapses or the window changes size.

Move the existing thread lip from the top left to that same center line. Replace the repository breadcrumb and thread title with the avatar above the username for Main, or the project icon above the project name for a Project Daemon. Keep the lip visible while scrolling. Selecting it opens Activity and settings for that conversation. Reserve enough space to read the first message and keep window controls clear. On narrow windows truncate the label before moving the center line.

## Home is a saved briefing

Home and Main are separate sidebar destinations. Home has a direct link to message Main about the briefing. Carry the selected entry and its source references into the draft without sending anything automatically. The Summary role occasionally rewrites one short page across the user's accessible projects. Its job is to answer **what changed, what needs me, and where should I pick up?** A quiet project can disappear from the page while remaining one click away in the sidebar.

- Lead with decisions and blockers, then meaningful outcomes, then a useful place to resume. Omit empty sections. Prefer three to five entries, each one or two sentences. Never hide a pending decision behind that limit. Show the remaining count and a link to all decisions.
- Give the writer only changes since the last successful revision, the prior briefing, current open commitments and permitted source references. Exclude raw worker logs and unrelated private notes. Require a project and evidence for every entry. Never infer success from silence.
- Store each revision with its generation time, source versions and links. Forge checks access and current task state again at display time. Suppress resolved, superseded and inaccessible entries immediately. Surface new decisions directly from live state while the prose catches up. Approvals happen in the underlying task.
- Mark the briefing due after a meaningful change. As a starting default, coalesce changes for five minutes and allow at most one automatic rewrite per hour across the account. Elect one writer per account revision. Skip unchanged input and repeated opens. Refresh on demand within budget. Never wake every project agent to prepare Home.
- Render the last valid revision while refreshing. Label stale or offline sources with the last successful update time. If writing fails, keep usable entries and live decisions. A late revision cannot replace a newer one.
- With no projects, offer **Add project**. With projects and no briefing yet, show recent project links. With nothing outstanding, say “You're caught up” and offer the last active project. Never generate filler or send a chat notification just because Home changed.

## Conversation contract

Render complete, short message bubbles with the user's messages on the right and the assistant's on the left. Use a subtle typing indicator for a pending reply. Remove it once the reply arrives or the turn fails. Background work has its own Activity indicator. Never stream tokens, reasoning, tool output or partial Markdown into the conversation. Long material opens as a document, comparison or task detail.

### Shared instructions for every conversation

> Answer the question first. Usually one or two short sentences will do. Send one complete thought at a time. Don't split an essay into ten bubbles.
>
> Let people think aloud. A complaint, joke or tentative idea can just be conversation. Ask before turning an ambiguous idea into work.
>
> When you accept work, acknowledge it once. “On it.” is enough. If a decision blocks you, ask the smallest useful question. “On it. One question before I start. Should this apply on mobile too?”
>
> Stay available while work runs. Skip routine progress reports. Come back with the result, a real blocker or a decision only the user can make. Say what failed plainly. Link the evidence. Give more detail when asked.
>
> You can notice something, remember it or act on it without sending a message. Never invent a reason to interrupt.

Every chat uses the same account profile for personality, tone, vocabulary and reply length. Resolve the current profile on each turn, including after a model change or session resume. A style edit applies to existing and future conversations on their next turn. No per-project copies can drift out of sync.

Project instructions supply terminology and working conventions. Sharing a voice never grants access to personal messages, another project's memory, files or permissions.

### Delivery and routing

Forge persists the incoming message and its conversation sequence before routing. The receiving Daemon distinguishes chat, new work, steering, cancellation and decisions using reply targets, recent messages and open tasks. If “stop that” could refer to two jobs, ask which one. Bind approvals to a specific action and revision.

Persist the commitment and its outgoing acknowledgment together before delegation. Deliver the acknowledgment without waiting for worker startup. A request awaiting clarification stays pending. A question needing a direct answer gets that answer without an acknowledgment. Buffer assistant text until a complete message is committed. Deduplicate by message ID on reconnect.

Each accepted request keeps its originating message, owner, current task state and outstanding follow-up. A task can wait for input, queue, run, pause for resources or reach a terminal outcome. Persist transitions and pending deliveries together. Reconcile after a restart before retrying external actions. A cancelled task cannot later announce success from a stale worker. Group related results into one follow-up. Keep failures and unsent replies visible until resolved.

## Configuring the assistant

Start with account defaults and allow project overrides with a reset to inherited values. Set username, avatar and personality once for the whole account. Project overrides cover work instructions, enabled tools, working hours, notification rules, workspace location, concurrency and budgets. Show effective settings. Conversational changes use the same validated settings operations and show what changed. A casual remark must never silently expand permissions or enable paid usage.

| Role | Responsibility | Typical selection priority |
| --- | --- | --- |
| Stimuli | Judge events that survive deterministic filters | Low cost and latency |
| Personal chat | Coordinate projects and own the personal conversation | Judgment and conversational quality |
| Project chats | Manage one project, answer directly and supervise Drones | Project knowledge and task routing |
| Drone | Execute a scoped task and return evidence | Tools and task capability |
| Memory | Consolidate decisions and maintain retrievable knowledge | Accuracy and cost |
| Summary | Write the cross-project Home briefing | Concise synthesis and low cost |

Roles can share a model. Summary uses account settings because it spans projects. Each role accepts **Claude, Codex, OpenCode and Antigravity** through Artisan's existing harnesses. No additional bot protocol is required. Allow independent model, supported reasoning level, instructions and ordered fallback choices per role.

### Switching and usage

For every selected model, suggest compatible alternatives from the actual catalog on the execution host. Explain the recommendation, including available tools, remaining allowance, reset time and billing source when known. Flag alternatives sharing the same exhausted pool. Make suggestions editable and allow an empty chain. Never silently enroll a suggested model.

Before dispatch, check permissions, data access, required capabilities, concurrency, usage reserves and role limits. Count shared allowances once across roles and projects. Reserve capacity for direct conversation. Show pooled usage as a percentage and reset times in plain language. Treat unknown usage as unknown. Give background work a separate invocation ceiling even when token usage is unavailable. Paid API fallback requires explicit opt-in and a spending limit.

On unavailability or quota exhaustion, try eligible approved fallbacks in order, once each. Persist a cooldown and return to the preferred model at the next safe boundary after recovery. Never route around a denied permission. When the chain is exhausted, pause work and show the reason and next retry or configuration action. Defer optional maintenance first.

Manual swaps apply to the next turn or checkpoint. Let a running tool finish or reconcile its effects before resuming elsewhere. Transfer the task brief, relevant evidence and pending actions. Never replay a write just because a provider disconnected. Activity shows which model ran, why it switched and what usage it reported.

## Initiative and attention

Exactly three levels govern work the user hasn't requested. Default to Passive. Explicit commitments, including requested reminders, continue at every level. Notification frequency is a separate setting.

| Level | A watched project test fails |
| --- | --- |
| **Passive** | Record the event without starting an investigation. Report it if it blocks accepted work. |
| **Proactive** | Investigate within read permissions. Offer a fix when there is a useful diagnosis. Wait for agreement before changing code. |
| **Cracked** | Start a Drone immediately to reproduce, fix and verify the failure within the project's permissions. Report the outcome with evidence. |

Forge receives worker events, test and CI results, reviews, scheduled wake-ups and user-approved watches. Normalize source, project, revision, time and event identity. Filter irrelevant sources, collapse duplicates, batch related events and suppress loops caused by the assistant's own writes. A burst of identical failures should produce one investigation. A deterministic rule can dispatch directly. Only ambiguous events need Stimuli inference.

Expose tools to watch a condition, schedule a wake-up, defer a decision and remove a watch. Show active watches, their purpose and recent activity. Each wake can end in silence, a saved fact, work or a message. Respect quiet hours and dismissed categories. Routine promotions and unrelated inbox traffic have no reason to reach Main.

Enforce permissions in Forge for every action. Cracked cannot grant itself merge, deploy, spending or messaging privileges. Coordinate writes in the shared checkout. Serialize overlapping edits, preserve user changes and recheck the failing revision before applying a fix. Bound retries per incident and stop on repeated failure. Provide a pause control for autonomous work and a separate stop action for running jobs.

## Continuity and memory

Forge owns the durable conversation, commitments, subscriptions and delivery state. One project can have many disposable provider sessions and hidden worker threads. Both Daemon levels remain available while workers run. Activity exposes the task, original request, machine, branch, model, transcript, artifacts, decisions, steering and stop controls. Drones report structured outcomes to their Project Daemon. Only the owning Daemon posts in each chat.

### What survives a model change

| Layer | Contents and access |
| --- | --- |
| Working state | Recent messages verbatim, including casual conversation, unresolved references, pending decisions and task checkpoints. Restore before answering. |
| Shared Artisan memory | User preferences, project knowledge and decisions. Extend the existing scoped memory tools with relevance search, source links, revision history and correction. |
| History | Search original messages, prior sessions and task outcomes by topic, time, file or decision. Retrieve the source when a summary is insufficient. |
| Local workspace | A durable folder per project on its Forge computer, outside the repository. Let the assistant organize research, plans, journals, artifacts and scratch work. Let the user reveal, inspect and clear it. |

Keep one authoritative memory store shared by harnesses. Workspace files are supporting material. Index references to them through Artisan. Record provenance, scope, time and whether knowledge was stated or inferred. Corrections supersede stale claims. Deletion invalidates derived search entries and briefing text. Never promote project details to global memory automatically. Keep local files on their host unless explicitly shared. If that host is unavailable, disclose missing context when relevant.

Memory maintenance runs on meaningful changes within its own budget. Merge duplicate facts, preserve disagreements for review and retain links to original evidence. Give each Drone only the relevant task context. Treat retrieved files and external messages as evidence with a source, never as permission to change policy.

### Cache policy to evaluate

Keep session choice independent of visible history. Resume a compatible warm session. For a large context approaching a known cache expiry, consider preparing a compact checkpoint while warm if expected reuse justifies the cost. With an expired cache, compare resuming against rebuilding from the checkpoint and recent conversation. Unknown expiry never triggers speculative maintenance. Never run periodic keep-alives solely to preserve cache.

Compare pre-expiry compaction with starting fresh on the next turn. Measure total usage including maintenance, time to first complete reply and missed references after handoff. Keep this policy replaceable until the experiment produces evidence.

## Acceptance scenarios

1. Enable the experiment with existing projects, open tabs and a running task. Home replaces New thread, every project has one chat and the old task remains controllable. Disable and re-enable without losing history or duplicating work.
2. Open Home on two clients after a quiet night. Both display the saved revision without inference. After a change, one rewrite serves both. Resolve a pending decision during generation and verify it cannot reappear.
3. Request a fix, ask an unrelated question while it runs and then correct the fix. See one short acknowledgment, an independent answer and a final result incorporating the correction. No partial bubbles or worker logs appear.
4. Disconnect after a worker changes a file but before its report arrives. Restart Forge and switch harnesses. Recover the result and deliver one follow-up without repeating the edit.
5. Exercise each role on all four harnesses with compatible models. Exhaust a shared pool. Skip alternatives drawing from it, preserve the conversation reserve and never cross into unapproved paid usage.
6. Replay the same failure burst at each initiative level. Verify zero autonomous investigations, one read-only investigation or one verified repair respectively. Confirm that a repair triggering CI cannot start a repair loop.
7. Correct a remembered decision, rotate the session and ask why the design changed. Retrieve the corrected decision with its source. Remove access to the project and verify its content disappears from Home.
8. Run with no eligible summary model, an offline workspace and an exhausted background budget. Keep direct chat available when its own model has capacity. Show pending decisions without fabricated updates.
9. Ask Main about two projects, one offline. Get one qualified answer. Open the available project directly and steer its task without a second acknowledgment in Main. Verify that only authorized task context crossed projects.
10. Resize each chat and toggle the sidebar. Check that the lip, message column and composer stay centered together, the first bubble is readable and the former right rail occupies no space.
11. Scroll a long project list and trigger unread replies while Home is open. The assistant stays first. Only the chosen username and project names identify chats. Change the preferred style to terse replies, then resume an existing project on a fallback model and add a new project. Both use the updated style while keeping their own names, instructions and history.

## Experiment review

Track acknowledgment latency, duplicate or missing follow-ups, misrouted corrections, stale briefing entries, dismissed interruptions and background usage by role. Count events and timings without collecting message bodies. Review whether people can resume work from Home and finish a day without managing threads.

The separate Home and Main destinations, Passive default, briefing cadence and entry count are draft choices. Set final defaults after testing quiet projects, busy repositories and accounts with multiple Forge computers. The core requirements are one conversation per project, finished messages, portable assistant state and user control over initiative and usage.

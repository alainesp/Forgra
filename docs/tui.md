# TUI

Forgra's TUI is a restorable terminal workspace over the task runner, queue, repository views, Backlog, live harness sessions, and local processes. This page records persistence, scheduling, and interaction contracts rather than every control.

## Startup and restoration

Launch from the intended target checkout. Startup discovers the nearest git root; launching inside a retained task worktree creates a separate workspace namespace and therefore different `.forgra/` state.

Startup tries to acquire the workspace lock at `.forgra/tui-owner.lock`. The owner recovers interrupted tasks, interactive sessions and queue state, reconciles pending deliveries and restores queued `tui-launch.json` manifests as their records arrive. It automatically starts eligible tasks and drains runnable queue items, which can commit or push without further input. Dashboard opens while task, queue, repository, connector, Backlog and audit data load in the background.

If another TUI holds the lock or acquisition fails, the new window shows a warning and opens **passively**. Use it to inspect saved state. It leaves running tasks and sessions alone and cannot launch work, drain or edit the queue, apply onboarding, refresh the model catalog, prune worktrees, change settings or publish Backlog items. Return to the owner to act, or close the owner cleanly and relaunch from the same checkout. See [first run](cli.md#first-run).

| Restored from `.forgra/tui-state.json` | Deliberately transient |
| --- | --- |
| Selected side panel, width, and compatible focus | Side-panel visibility overrides and active-task output tabs |
| Explorer expansion/selection and Git status/history selection/scroll | Live Codex app-server, Antigravity ACP, and OpenCode ACP tabs |
| Backlog selection/scroll and Charts filters | Local `/terminal` process tabs |
| Prompt history | Preview/render caches and collapsed paste markers |
| Core tabs; read-only file, Backlog detail, Git diff, and task detail tabs | In-memory app-server and ACP thread/session state |
| A pane tree pruned to durable tabs, including Markdown source/preview mode | Agent-worktree diff tabs |

Invalid or non-durable saved tabs are pruned. Unreferenced valid tabs attach to the first pane, and Dashboard is injected if missing. A Backlog detail tab restores only while its item still exists.

### Responsive side panel

The three-column activity rail stays visible. At startup and on resize, Forgra shows Explorer, Git, or Backlog when fewer than five panes are open and 80 columns remain for the workspace after the rail, saved panel width, and one-column divider. The default 32-column panel appears at 116 columns and hides below 116. A 42-column panel needs 126 columns.

Ctrl+B toggles the panel. Ctrl+E, Ctrl+G, activity rail clicks, and opening Backlog also override automatic visibility until the terminal crosses the cutoff in either direction or Forgra restarts. Below 39 columns, a reveal waits until the panel fits. Dragging the divider saves a width of 20 to 56 columns and keeps the panel open even if the workspace shrinks below 80 columns. The new width sets the next cutoff.

Creating a fifth or subsequent pane hides even a manually opened panel. Returning to four panes restores an automatically hidden panel if there is room. A manual hide still applies. Hiding a focused panel moves focus to the workspace. Automatic reveals leave workspace or composer focus in place.

### In-memory projections

The Dashboard and composer use prepared task data. Some render helpers still bypass these snapshots. See [confirmed violations](#confirmed-violations). A task refresh reads persisted questions, checkpoint bodies, failure logs and conflict reviews on a worker. Live questions retain priority. Submission checks the saved request again, so replacing a question while a dialog is open can require another review. The workflow skill menu uses the project snapshot for both display and navigation.

Step-start events carry the attempt transcript path. Live events continue to update the view while a refresh is pending. A finished worker releases its scheduler slot immediately. The next successful, current task snapshot supplies completion results and extractor artifacts. A failed or superseded refresh leaves those follow-ups pending. The scheduler uses projected manifest and dependency information for discovery and rechecks eligibility at launch.

Workspace capture uses the selected output key or the projected entries for that tab. The owner sends layout changes to one ordered writer. A newer pending layout replaces an older pending one. Save errors appear in the TUI and shutdown drains pending writes before the owner lock is released. An abrupt crash can lose a pending layout change. Workflow records, answers and execution histories keep their separate persistence rules.

The same writer coalesces pending usage-limit snapshots separately from layout changes. It takes the pending batch before writing to disk. The event loop polls acknowledgments without waiting.

Task/dashboard, queue, connector-config, and repository-index domains publish immutable snapshots with runtime-only monotonic generations. Only a result for the current generation can publish. An invalidation that arrives during a load is coalesced into one follow-up refresh; overlapping workers are not started. A failed refresh keeps the last good snapshot and exposes a non-blocking warning. A later successful publication clears that warning. Before a domain's first publication, its surface shows a loading or empty-state presentation rather than falling back to synchronous disk reads.

Active task and queue projections reconcile external changes every 500 ms. Idle task, connector, project, and repository domains reconcile every 5 seconds. In-process writes invalidate immediately after persistence. These intervals are freshness bounds, not render timers: a redraw never performs reconciliation itself.

Each task projection is keyed by task-metadata and harness-audit signatures and the current pricing period. Every execution audit is loaded at most once for a matching generation, and total cost, per-step cost, and context-window compactions are derived in that pass. Dashboard cards and grid layouts are cached by projection generations, current in-memory runtime state, width, and icon mode. Elapsed and idle displays derive from timestamps already in memory. A Dashboard card shows `idle` only while a workflow task is running an in-progress non-tests step with no pending approval, question, checkpoint, or permission prompt. Between steps, after a step completes, and while waiting for the user or dependencies, no idle label appears. Answering a pending live prompt restarts the idle countdown for the resumed work. Dashboard animation ticks are scheduled only while a Dashboard pane is visible.

Codex, Antigravity, and OpenCode chats, Ask follow-ups, live workflows and saved transcripts mark confirmed compactions with a full-width accent divider. The bold `Context compacted` label stays centered as the pane resizes. The lines use `─` or ASCII `-` and disappear before the label wraps. Copying selected chat text includes the divider. Whole-artifact exports keep the plain label.

Antigravity and OpenCode workflows, chats and Ask follow-ups show the divider when the ACP provider reports a completed compaction. Forgra counts each compaction ID once per saved session, including across restarts. Completions received while opening or configuring a session are remembered silently. Workflow cards show `Compactions N` and usage summaries include the count. Chats save the count with the turn and omit it from their Dashboard cards. Providers that send no completion notifications show no notices. Changes in token usage, context occupancy or assistant text never trigger a notice.

When Codex automatically retries HTTP 429 during a workflow step, the card replaces its idle label with a warning-colored `↻ Rate limited · 0s`. The timer advances once per second from the first retry, even across further 429s, heartbeats, diagnostics, and usage updates. Reasoning, assistant or plan output, tool activity, a question, or the end of the turn, step, or task clears the warning. The running status, step animation, and border keep their usual appearance.

Narrow cards drop the compaction count, cost, and total elapsed time in that order, shorten the label to `↻ 429 · 1m04s`, then hide the task ID as needed. The retry icon follows the selected icon mode. Grouped cards show only the displayed child's wait. The indicator stays live when you close the output tab and exists only in the TUI running the workflow. Saved tasks, external runs, interactive chats, other providers, unrelated reconnects, and terminal errors never start the timer.

The repository projection owns one file index for the project for the TUI lifetime. Explorer expansion filters that index in memory, including a successfully completed empty index. Project/git mutations invalidate the index, and branch-switch file/diff follow-up reads publish as generation-tagged background deltas.

Persisted task-detail tabs build their Artifacts tree from recorded execution directories. Fileless executions are omitted; each remaining execution appears once in sequence order with canonical user-facing prompt, transcript, output, patch, and explicit diagnostic files. Raw logs, harness audits, questions, answers, and control records remain hidden, and separate step-metadata folders are not rendered.

On Dashboard and Archived Tasks, click **Difficulty: High**, **Medium** or **Low** on the bottom border to read the displayed task’s Plan assessment. Scroll the explanation and press Escape or click Close to return. The badge follows the displayed child in a group and disappears during revisions. A failed assessment shows a neutral, clickable **Difficulty unavailable** badge. The explanation includes the saved Plan forecast when available. Narrow cards shorten the badge and omit progress readings that would overlap it. Difficulty is independent of editable labels.

The Dashboard shows **Queued**, **Active**, **Favorite**, and **Done** in that order and hides empty sections. Press `f` or click the star on a card in the Dashboard or Archived Tasks. A star applies to the parent of a folded group. Starred tasks stay in Queued or Active until they qualify for Done, including while delivery is pending or an Ask reply is running.

Finished favorites appear only in Favorite, newest started first. They stay on the Dashboard across restarts and leave all 24 regular recent-card slots available. Starring an archived task brings it back immediately. Removing the star reapplies `tasks.dashboard_max_age_hours` using the original activity time. Expired tasks return to Archived Tasks. Recent tasks return to Done, subject to the regular limit. With automatic archiving disabled, the same limit applies regardless of age.

The workflow transcript header shows reported usage immediately before Copy, with Ask’s Continue action to its left. Input includes cached tokens. Narrow panes drop cached tokens first, then combine input and output into a total, then show cost alone when available. Usage disappears when space is tight or no usage is known. Prices use the same estimates and partial totals as Dashboard. Temporary text-length estimates stay out of the header. Copy exports transcript content with the current tool expansion and omits the header.

Opening a running task selects its live transcript. Saved tasks select the latest existing execution's primary output, while Dashboard and Archived Tasks transcript actions open the latest existing execution transcript. There is no task-wide merged transcript replay.

Click **Why** or press `w` on a failed or blocked task in **Dashboard**, **Archived Tasks** or the step-failure dialog. In **Queue**, select a failed, blocked, conflicted or interrupted task delivery or automatic push. Grouped cards use the displayed child for workflow failures and the parent for delivery failures. Stopped tasks, pending confirmations, ordinary waits, successful retries and diagnostic Asks have no Why action.

The workspace owner queues a separate read-only Ask immediately. The status bar shows its ID. Your selection and draft stay in place, and a successful submission closes the failure dialog. Repeating the action for the same failure returns the pending Ask, even after restart. You can ask again after it finishes, fails, blocks or stops, or when a new failure occurs. Read the saved answer in the usual Ask dialog and choose **Continue** for follow-up questions. Edit `tui.task.why` under **Settings → Prompts** and keep `{{source_prompt}}` for the evidence.

Click a completed workflow step on **Dashboard** or **Archived Tasks** to preview its result without leaving the card, even while later steps run. On a grouped card the preview belongs to the displayed child. Ask and Plan show rendered Markdown. Implement shows the summary, validation, changed files and line counts. Tests shows the overall result and each command's outcome. Review shows the verdict and findings in severity order, with no rework controls. Git shows the commit subject and body. Other steps show Markdown or formatted JSON.

Press Enter on **View Artifacts** to open or reuse the artifact browser at the execution shown, even if the step has since retried. If the result is unavailable, the dialog explains why and the browser can still open other available files. Scroll with the mouse wheel, Up, Down, Page Up, Page Down, Home or End. Drag to select text or press Ctrl+A, then Ctrl+C to copy. Use Left and Right to switch buttons. **Close** or Esc returns to the card and restores a composer draft. Opening a preview consumes a matching pending Ask notification and leaves other notifications queued.

Live and reopened assistant messages show Markdown references inline in Codex, Antigravity, and OpenCode chats, Ask continuations and workflows. A muted suffix shows the filename and available line number, as in `Benchmark accounting notes (README.md:319)`, or the hostname for web links, as in `Release notes (github.com)`. A filename label can take just the line number, as in `bench.py:717`. Selection copies the displayed text. Stored transcripts and whole-artifact copies retain the original Markdown destinations. Rendering reads no linked files and makes no network requests.

In chats, Ask continuations, live workflows, saved transcripts and semantic replay, each uninterrupted run of tools appears on one activity line. A `└` (`\` in ASCII mode) connects it to the assistant comment immediately above it. Prompts, answers, questions, approvals, warnings and notices break the connection. Accumulated counts appear in dark gray or white in high contrast. A custom `muted` color overrides both. Failure counts appear in bold in the error color.

The line counts each recorded operation once, including streamed commands and repeated ACP updates. The spinner, running label and executable names appear in bold theme accent until the last call finishes. The summary shows up to three names in recorded order, giving concurrent calls priority over extra commands in a chain. Commas separate calls and arrows separate chained commands, as in `git → cargo, search`. An ellipsis marks omitted names. ASCII mode uses `->` and `...`. When a command is unclear, the summary uses its category. Narrow panes shorten or hide names before shortening counts. Failed attempts stay in the count after a retry. Narrow panes shorten labels, show a total or drop the connector to make room for the count and status.

With transcript content focused, click an activity line to see its calls. Click a call to see its recorded command, parameters and output. **Left** and **Right** highlight the previous or next expandable row. **Enter** or **Space** toggles the highlighted row or the first visible one. **Up** and **Down** scroll. Opening details pauses following. **↓ New output** indicates updates below the viewport. Click **↓ New output**, scroll to the bottom or press **End** to follow again. Clicking the label clears transcript selection and keeps activity details open. It preserves prompt focus and the draft in the active chat. Clicking another pane’s label activates that transcript.

Saved chat tabs load history in the background. You can draft while loading. Submission and selection become available after validation. For indexed v3 history, Forgra scans headers and seeks over folded bodies. Open views share an in-memory index and a 16 MiB cache of 64 KiB detail chunks. Scrolling through a large expanded result requests successive sections. The call header stays visible above the details. Select it to collapse the call. A warning appears if the combined expanded details exceed the preview budget.

Indexed transcripts page by complete messages and tool calls. A section holds up to 256 items and 128 KiB of message text. Streamed fragments of an answer count as one message, even across folded updates to an earlier call. If the answer fits only in a fresh section, it moves there intact. **Continue** opens at the bottom. Scroll up to read the start of the answer. Ask shows up to 16 logs together when their indexed totals fit both limits. Otherwise, scrolling past a section edge moves through the individual logs and their sections.

An answer over 128 KiB gets its own 64 KiB parts. Forgra prefers a nearby newline and otherwise splits at a UTF-8 character boundary. A table or other Markdown block can span parts. The bottom border shows **Answer part 3 of 3** or **3/3** in narrow panes. This label stays outside selections and copied text. Answers available only in `output.md` keep their existing fallback display.

Each open tab remembers expansion separately for each artifact. Reopening starts compact. Copy on a structured workflow transcript uses the open groups and calls, including those outside the viewport. A background worker prepares the text before updating the clipboard. The copy limit is 16 MiB, subject to lower clipboard limits. Selecting text in a chat copies the displayed text. Plain terminal streams keep their usual presentation.

`.forgra/tui-owner.json` identifies the active workspace owner. If the owner lock is acquired while a prior owner file remains, startup writes a best-effort synthetic `tui_owner_lost` crash report before replacing it. Clean shutdown removes the owner file. Failure to write the synthetic report does not block startup.

Crash reports are redacted Markdown under `.forgra/crashes/`; process logs are under `.forgra/logs/`. Reports from the last seven days produce a non-blocking startup warning and appear in Doctor with explicit deletion actions. Ordinary startup, task cleanup, and owner replacement do not hide or delete them.

### Disk-free repainting and typing

TUI repainting and ordinary typing must never perform synchronous filesystem or disk I/O on the UI thread. Render exclusively from in-memory state. Both paths may enqueue nonblocking background work and must never wait for disk-backed results.

This covers every view, dialog and pane, including hidden tabs whose titles affect layout. Include frame preparation, layout calculations, animation, resize and recovery repaints. Trace ordinary edits through completion, filtering, validation, autosave and the resulting frame. Even on a cache hit, no helper may read or write files, query metadata or existence, enumerate directories, canonicalize paths, persist state or invoke disk-dependent Git operations.

Show the latest snapshot or a loading state. Request missing data without blocking, discard stale replies and request a repaint when results arrive. Explicit actions such as opening a file or confirming a save and independent workers may access disk outside these paths. Keep atomic writes, failure reporting and recovery ordering. A queued save alone cannot authorize dependent work. Require [focused no-I/O tests](profiling.md#checking-for-ui-thread-io) for changes to either path. OS tracing is optional.

#### Confirmed violations

These paths still need fixes. They have no exemption from the rule.

| Surface | Disk access during repaint |
| --- | --- |
| Settings > Prompts | [render_prompt_settings](../src/tui/shell/settings/prompts.rs) polls override metadata and can reload the catalog or autosave a draft. |
| Task output browser | [Entry caching](../src/tui/tasks/output_entries.rs) computes file signatures and probes artifact availability. [Live output](../src/tui/tasks.rs) also checks for a file before displaying it. |
| Open Artifacts Folder | When the output list renders with a resolvable selection, [task_output_folder_target_for_tab](../src/tui/tasks.rs) calls `target.is_dir()` to enable the button. This synchronous metadata check bypasses `guarded_fs` even when the entries are cached. |
| Artifact preview and transcript replay | [Preview and replay caches](../src/tui/tasks.rs) check metadata and can [read content](../src/tui/tasks/transcript_reader.rs) on misses. [Saved transcript file tabs](../src/tui/shell/render.rs) use the same preview path. |
| Artifact Copy | [task_artifact_file_copy_available](../src/tui/tasks.rs) can read the selected file just to enable the button. |
| Ask Continue | [output_ask_execution](../src/tui/tasks.rs) checks for `output.md` when rendering an earlier execution. |
| Command palette searches | [Task title helpers](../src/tui/task_labels.rs) can read Plan Markdown and Git commit JSON for [search results](../src/tui/shell/palette.rs) as the query changes. Dashboard cards and task tabs use projected artifact titles. |

### Windows redraw recovery

On Windows, if a redraw fails with error 1450 (insufficient system resources), Forgra retries after 50 ms and doubles the delay up to one second. Running workflows, onboarding tests, interactive sessions, and terminal processes continue. An active delivery can finish, but the queue waits for a successful full repaint before starting the next item. New workflows also wait for that repaint.

Forgra keeps track of terminal focus while discarding keyboard, mouse, and paste input entered against the stale screen. If a bracketed paste crosses the repaint, Forgra discards the rest of the paste through its end marker. Wait for the display to recover before entering commands.

If redraws keep failing for at least five seconds and no workers or live sessions remain, Forgra restores the terminal and reports the failure. Queued tasks and tasks whose workers exited while waiting for an answer remain resumable. Other redraw errors propagate immediately. The process log records the failed operation, retry timing, live worker count, and available Windows memory and handle statistics.

## Configuration boundaries

Keep the four configuration/state files separate:

| File | Authority |
| --- | --- |
| `.forgra/config.json` | Harness profiles, models/efforts, Codex service tier, approval and Codex sandbox policy, queue tests, worktree reuse, automation, and project environment setup. |
| `.forgra/prompts.json` | Project-scoped prompt overrides, versioned independently and written with the same crash-safe atomic persistence used by task artifacts. |
| `.forgra/tui.json` | User-facing TUI preferences, workflow overrides/delivery snapshots, scheduler settings, connectors, labels, Git behavior, and onboarding. |
| `.forgra/tui-state.json` | Runtime workspace restoration listed above. |

Contract-defining TUI defaults:

| Setting | Default and bounds |
| --- | --- |
| `tasks.max_active` | The scheduler and tracker auto-starts use `max(1, available_parallelism / 2)` rounded down when omitted, with fallback `1`. Explicit values must be `1..=available_parallelism`. |
| `tasks.dashboard_max_age_hours` | `1`; valid `0..=168`; `0` disables automatic archiving. |
| `panes.max_auto_open` | `6`; valid `1..=12`. |
| `git.remote_push_after_task_delivery` | Omitted defaults to `true`. Set to `false` to keep current-branch deliveries local. An explicit `null` for this preference or the `git` section keeps push off. Malformed or unreadable Git settings also disable automatic push. |
| `labels` | Built-ins `bug=red`, `feature=green`, `refactor=blue`, `docs=cyan`, `tests=yellow`, `chore=gray`, `research=magenta`, `review=light_yellow`; explicit `[]` clears definitions. |

Actions validate the entire settings document they depend on. Missing files use defaults. Invalid files block affected actions and settings writes. Unrelated views remain available.

In a fresh workspace, the workflow Git menu shows `Commit to: current branch`, `Push: on`, and `PR: off`. The queue pushes after successful delivery. Saved workflow choices override workspace defaults, and each workflow launch records its choices in the task.

Settings → General lists `git`, `git_conflict_resolution`, `ask` and `plan`. Under **Plan difficulty**, Implement and Review each have High, Medium and Low rows with independent harness, model, effort, Speed and approval controls. The table scrolls with the selection. [Onboarding](#onboarding-and-validation) applies the primary harness and approval policy to all role profiles; when OpenCode is primary it also resets every role profile's model to `opencode-go/deepseek-v4.1-flash` and applies the [onboarding role effort mapping](#onboarding-and-validation).

Forgra expands legacy `roles.implement` and `roles.review` mappings in memory. Each copy retains explicit fields and uses [difficulty defaults](workflows.md#plan-difficulty) for missing values. Explicit difficulty mappings win. Saving a role or applying onboarding writes the expanded mappings. Changed dangerous Codex or OpenCode Full Access mappings require renewed repository trust. OpenCode Full Access profiles show `Full Access (ignored)` until explicitly reselected and trusted; selecting a model or effort edit never grants trust, and changing away from Full Access revokes that profile's trust.

Codex profiles offer **Standard**, **Fast**, and **UltraFast** in that order. Standard is the default even when Codex has a different global setting. All three options stay visible. Unsupported speeds are disabled with an explanation. Speeds with unknown support remain selectable. Editing Ask persists `roles.ask` and its profile through the same trust synchronization used by the other roles. An untrusted Codex Full Access selection is shown as ignored until explicitly reselected and trusted.

Codex prefers `gpt-6.3-astra` for general workflow steps and new interactive chats. Default chat uses Implement Medium and Review chat uses Review High. Their default efforts are `medium` and `high` respectively. Conflict resolution, Ask, Plan and the Plan chat preset use `xhigh`.

The Git role prefers `gpt-6.2-sol` with `high` effort for workflow Git steps, queue-generated commit messages, and the Git panel. When Codex reports a different effort or the model catalog omits the selected effort, the Git panel displays a warning in the status line and keeps the generated commit command editable. [Onboarding](#onboarding-and-validation) setup calls use the primary harness's Ask and conflict-resolution defaults instead of saved role profiles.

The workflow composer uses the selected target’s Git root for its profile and model catalog. An unset model takes the role’s preferred model when the catalog lists it or is empty. If a populated catalog omits it, Forgra uses the advertised default, then the first model if none is marked. With an empty catalog, the Git, Implement and Review model pickers in Settings and the workflow composer offer both Sol and Astra.

Model and effort selections take precedence independently. For an unset Codex effort, Forgra prefers the role effort if supported, then the model’s advertised default, then `medium`. For example, pinning Astra for Git still gives it `high` effort when supported. Changing Git Speed or Approval, or confirming the current workflow harness, preserves inherited model and effort selections. Model-specific reasoning options, image input, and Speed availability follow catalog capabilities, including Astra’s `max` and `ultra` efforts when advertised.

The composer, Settings, workflow nodes, task details, and Charts show compact model names. OpenCode display names omit one leading `opencode-go/` while preserving the rest of the model name verbatim, for example `opencode-go/gpt-6-luna` displays as `gpt-6-luna`; other provider prefixes remain visible. Selecting **Astra 6.3** uses `gpt-6.3-astra` for configuration, execution, pricing, and saved filters. Typing `Astra 6.3` in the model editor sets that literal value. Model pickers search both full and shortened names. Configuration, execution, ACP communication, saved sessions, pricing, filters and CLI output keep the original identifier, and expanded Model details and copied Markdown show full identifiers. If two identifiers share a display name in a picker, a Charts filter, or a comparison of requested and actual models, Forgra shows the original identifiers for just those entries.

Selecting Antigravity (`agy`) in the interactive composer, workflow editor, or role settings previews **Neon / High**. The built-in picker offers **Gemini Neon**, **Gemini Helium** and **Gemini Hydrogen** with Low, Medium, High and XHigh; **Gemini Carbon** and **Gemini Argon** with Low, Medium and High; and Claude Opus 5.5 and Claude Sonnet 5.5 with Low, Medium and High. **Gemini Neon** is the preferred default and keeps High as its preferred effort. Helium and Hydrogen are distinct models and never substitute for each other. The provider manages effort for Orchestrator (Neon) and Orchestrator (Carbon). Live and cached model lists take precedence; provider discovery uses the current names when offered and accepts legacy Gemini 4 aliases during rollout without rewriting saved values. Cached labels remain compact, for example `Gemini Neon` displays as `Neon` and `Gemini Helium (High)` as `Helium (High)`. Orchestrator (Argon) remains available when discovered or saved. Choose **Automatic** to clear a model or effort override. The picker keeps Automatic selected while the header shows the inherited choice. If High is unavailable, a new session uses Neon's own effort. If Neon is unavailable, agy keeps its session default. Reopening a chat restores its saved model and effort. Changing models in an open chat uses the new model's effort unless you select one.

Selecting OpenCode in the interactive composer, workflow editor, Settings, or a chat offers provider-qualified `provider/model` choices discovered by `opencode models --standalone` and learned from ACP session config options. Displayed choices omit one leading `opencode-go/`; searches match both full and shortened names. Choices are searchable and retain their exact provider-qualified identifier when saved in configuration, composer targets, role profiles, or workflow overrides. Omitted effort uses OpenCode's provider default (`Default`); variants come from the active ACP model options or learned catalog. OpenCode hides Codex Speed and Sandbox controls. A model or variant selected explicitly but unavailable at submission stops before the prompt, preserves the task or draft, and identifies the missing selection. When OpenCode is primary, onboarding uses `opencode-go/deepseek-v4.1-flash` for every role profile and resets the OpenCode composer target to it; it resets role profiles each time, splits roles that shared a profile, and assigns `git`→`low`, `git_conflict_resolution`/`ask`/`plan`→`max`, Implement and Review High→`max`, Medium→`high`, and Low→`low`. It also records repository trust (plus separate Full Access profile trust when Full Access is selected). Enabling OpenCode without making it primary does not change role profiles.

The supported project environment recipe is `project_environment.setup.kind = "visual_studio_dev_shell"` on Windows, with installation/host/target architecture fields. It is resolved through Visual Studio tooling and injected into project-facing tests, harnesses, Codex app-server workers, and local terminals. Resolution failure warns and continues without injection. Internal git plumbing and queued `/git` commands do not receive it.

Connectors are canonical in [Connectors](connectors.md); worktree reuse and delivery are canonical in [Worktrees](worktrees.md); automation settings are canonical in [Automation](automation.md).

## Git & GitHub settings

Settings opens on **General**. Click **General [g]**, **Git & GitHub [h]**, or **Prompts [p]** in the navigation strip, or use the shortcut letters. Each page remembers its selection during the session. On Prompts, use the shortcuts from the list. Editors and search accept the letters as text. Leaving Prompts still checks for pending drafts. General keeps Git model roles, full-width Preferences, and Files & Status.

**Preferences** has three always-expanded groups. **Tasks** sets Max active tasks and Dashboard task age. **Review** sets Minimum review impact and Review rework effort. **Workspace** lets you rerun First-use onboarding and edit Label definitions.

Up/Down moves between model roles and preferences, skipping headings. Short panes scroll to keep the selection visible. The mouse wheel over Preferences moves one control per notch without changing values or pane focus. From a model role, either direction selects the first preference. The wheel stops at the first and last controls and has no effect while a picker is open. Click anywhere on a Tasks row to select it, then use Left/Right to adjust or Enter or Space to reset. Clicking a Review or Workspace row opens its control.

On **Git & GitHub**, use Up/Down or the mouse wheel to move between controls, skipping section headings. Home/End jump to the first or last control. Click a label to read its help or click its value to activate it. Enter or Space also activates the selected control. In a picker, use Up/Down and Enter or click an option to save. Enter saves text edits. Esc cancels either kind of edit. Short panes scroll with the selection. The help area shows the selected value when the row truncates it. Use Page Up and Page Down to scroll help when the value or description is too long to fit.

- **Delivery defaults** contains Destination (Current branch or Pull request), Push current branch and PR base branch. Saved workflow delivery settings take precedence. Both branch preferences stay editable for either destination. Pull requests always push their own branch. A blank base uses the repository default.
- **GitHub issues** contains Repository, GitHub integration and Sync all trackers now. The sync action runs in the background for every enabled tracker, including Linear and Jira. It displays `[Sync now]`, `Syncing…` or `No trackers enabled`.
- **Issue automation** contains Auto-start label, Default workflow and Labels for new issues. Use a trusted label or leave it blank to disable automatic starts. The picker lists public composer workflows and preserves an unlisted saved ID until you choose a replacement. You can edit these fields and the repository with integration off. See [Connectors](connectors.md) for details.

## Prompt catalog settings

On Prompts the navigation strip also includes List, Editor and Inspector region tabs. Labels adapt from full names to abbreviations and then single letters without wrapping or clipping. The page tabs remain available when the prompt catalog cannot load. Prompts searches and categorizes registered workflow-step prompts plus task lifecycle, queue, context, transport, automation, and TUI utility prompts. The catalog is an always-expanded grouped list ordered for the user workflow: Workflows, Shared, Task lifecycle, Context, Transport, Queue, TUI, Automation, any unknown categories alphabetically, then Orphaned. Known prompts within those groups follow runtime phase order; other prompts follow title and stable ID. Each non-empty group has a non-selectable `Category (N)` header, while each prompt row retains its stable ID and call-site count without repeating the category. Compatible built-ins appear once as shared editable families under `Shared`; search still matches every member's stable ID, original title and category, description, and call site. Search omits groups without matches and header counts describe only the matching prompts. Badges distinguish Default, Modified, Drifted, Invalid/Fallback, Configured automation, Orphaned, risk-sensitive entries, and a separate Mixed state when family members currently use different effective templates. Wide terminals show the catalog, multiline editor, and inspector together; narrow terminals use `Tab` and `Shift+Tab` to focus one region. The inspector has its own Members, Variables, Preview, Default, and Info tab row and exposes family membership, supported variables, a member-specific deterministic preview, a default comparison, description, risk, and call sites.

Left-clicking a page or region tab navigates or focuses it; leaving Prompts still uses the dirty-draft guard. Clicking the search title starts search editing. A prompt row selects through the same guard as keyboard navigation, and double-clicking it also focuses the editor. Category headers are not selectable or collapsible; clicking one only focuses the list, and Up/Down navigation crosses group boundaries without stopping on headers. Clicking the editor places the caret at the nearest visible character, including on soft-wrapped or wide-Unicode text. Clicking an inspector tab switches mode. In Members, Up/Down or a member-row click selects the actual call site used for Preview; in a Mixed family it also loads that preserved member variant as the proposed shared draft after the abandonment guard. A variable row selects on one click and inserts its token into the editor on a double-click. Clicking a pane body focuses that region and, in a split workspace, activates that pane's Settings tab. Drag selection, hover, and right-click actions are not supported.

The wheel scrolls the region under the pointer without changing focus, prompt or variable selection, or the editor caret. The prompt list moves one logical prompt per notch while accounting for the one-line group headers and two-line prompt rows; the editor and inspector move three visual rows. Each inspector mode remembers its own offset until the selected prompt or catalog changes. Keyboard movement reveals an off-screen list or variable selection and editor caret after mouse scrolling. Keyboard shortcuts, autosave, validation, and keyboard-driven save/reset, conflict, and confirmation actions remain authoritative.

Templates use `{{name}}` for raw substitution, `{{#if name}}...{{/if}}` for nested conditional sections, and `\{{` for a literal opening delimiter. Values substituted into a template remain literal and are never evaluated again. Unknown variables, malformed or unmatched sections, loops, includes, expressions, environment expansion, and recursive evaluation are rejected. Call-site value bounds are applied before rendering and retain an explicit truncation marker.

Valid warning-free edits autosave after a short debounce; invalid syntax remains an unsaved draft. Autosave is disabled while a family is Mixed. `Ctrl+S` explicitly confirms promotion of the selected member variant to every family member even if the variant was not edited; warning acknowledgment and unification share one confirmation. Until the family is unified, reset, or explicitly abandoned, the same guard protects member changes, prompt changes, search, and leaving Settings. Missing recommended variables, an empty sample rendering, and security/protocol-sensitive edits require explicit Apply Anyway confirmation. Acknowledgment is tied to hashes of the template and warnings, so later content changes require acknowledgment again. Reset Current resets the whole selected family, Reset Category resets only families displayed in that category (so `Alt+R` on `Shared` resets the four shared families), and Reset All resets every non-configured family. External `prompts.json` changes to any active member require an explicit reload or overwrite decision; unrelated-family changes merge without discarding the local draft.

Overrides take precedence over compiled defaults. Invalid externally edited entries fall back independently while valid entries remain active, and unknown IDs remain visible as orphaned overrides. A stored `base_hash` that no longer matches the compiled default marks an active current-contract override Drifted until comparison or reset. Configured `automation.<rule_id>.action` entries have no compiled reset target and require canonical `{{name}}` syntax when loaded, edited, and saved in `.forgra/config.json`.

`.forgra/prompts.json` requires version 3. Unsupported or malformed documents activate compiled defaults with a warning and block saves and resets. Forgra leaves the file untouched.

Shared-family edits are stored under each production prompt ID, and stable IDs are used by runtime rendering, task metadata, and prompt snapshots. Differing member overrides are preserved as Mixed until explicit unification or reset. Overrides stay active when their compiled default changes and are marked Drifted. Orphan entries remain visible and inactive. Prompt Contract and task/queue prompt snapshots remain at version 2, so existing frozen snapshots keep their original prompts regardless of the override-file reset. Critical templates remain editable only after warning acknowledgment, and an override cannot remove definition-marked structural variables such as the semantic prompt, schema, or response markers.

## Scheduler

Composer, resume, Backlog, `/for-each`, audit, tracker auto-start, and restored launches prepare durable task records before execution. The task directory receives `tui-launch.json`; queued work can survive TUI restart.

Workflow tasks with durable status `Blocked` appear in **Queued**. The worker releases its scheduler slot on exit. Clearing a failed dependency or restarting the workspace leaves the task blocked until you choose Resume, Retry, or a checkpoint action. Task details show the editable recovery folder for a saved worktree.

`tasks.max_active` caps concurrently running workflow launches and the default in-memory launch window. Extra prepared tasks remain durable `Queued` records and hydrate in creation-time FIFO order as window space opens. `WaitingForDependencies` and other ineligible work do not bypass an older eligible launch.

Serial tasks are exclusive: a serial task starts only when no other task is active, and later tasks wait while it runs. `/for-each` items are non-serial by default; `--serial` makes the batch ordered/exclusive.

Before starting or resuming a workflow, the TUI checks each provider's five-hour and weekly allowances independently. It warns when the high estimates for active work plus the candidate equal or exceed the adjusted remaining allowance, using unrounded dollars. Other queued tasks reserve nothing. If several windows qualify, the warning shows the one with the largest projected shortfall.

The task stays queued and the warning stays unchanged while you decide. **Continue** accepts the risk for this launch. **Cancel** stops the queued task. CLI launches skip this check.

Closing an active-task tab detaches the view only. Stopping queued/running work remains explicit. Restored launches start only when dependency, serial, limit, and capacity gates allow.

Dashboard automatic archiving uses the later of `TaskMetadata.updated_at` and the latest Ask activity. Only unstarred, completed tasks with no running Ask reply can age out. They must have a recorded Git commit or publication, or have no patch requiring delivery.

### Task usage warnings

Implement no longer requests ETA forecasts or displays a countdown. Legacy `implement_eta` settings have no effect. Checklist progress and context occupancy come from live events. Usage forecasts still estimate whether work will fit within provider allowances.

For each provider, Forgra matches the unfinished steps to successful runs of the same workflow, accounting for provider overrides. For each comparable run, it subtracts recorded progress from the corresponding step cost, floors each result at zero, then adds the results. The high estimate is the mean of those run totals plus one sample standard deviation. Zero totals count. For example, if five runs each cost $10, the initial estimate stays $10 even when costs vary between steps.

Running steps and continuing user questions get credit for the current attempt. If a step consistently costs $10 and has already used $8, Forgra reserves $2. A fresh retry or rework reserves the full $10. Completed and skipped steps need no further reservation. Even if continuing progress covers every sample, active work alone can still trigger a warning.

Each estimate requires at least five samples. Forgra tries the last 90 days first, then all available history. If too few runs cover all relevant steps, it uses whole runs of the same workflow, then whole runs across the provider. It deducts completed work and continuing progress once from each whole-run sample. Without enough history or a usable [provider allowance](#provider-quotas), Forgra cannot warn for that provider.

### Provider readiness

Choose **Refresh providers** in the owning window's command palette to refresh Doctor, account checks and model lists asynchronously. Doctor shows account status and model sources. Onboarding prefers a ready provider, then an available provider with unknown readiness, then one needing attention. Codex wins ties. Refreshing leaves existing routing and manual choices in place.

Discovery runs independently for each provider. Chat, workflow and role model pickers show the provider status and catalog source. A custom preset absent from the provider's list is marked **saved**. When discovery fails, the picker retains cached choices or uses built-in models when there is no cache. For sign-in and workspace trust failures, review Doctor and follow the CLI instructions in the launch directory.

If Forgra finds `agy` but cannot verify its version or ACP support, Doctor shows **ACP unverified** alongside the independent account check. A successful account check alone leaves readiness unknown. In a reopened Antigravity chat, saved ACP model choices stay labeled **cached** until the session supplies live choices. Refreshing the global catalog does not refresh the session.

OpenCode discovery runs `opencode models --standalone` with project configuration disabled until the repository is trusted, then probes an ephemeral, deleted ACP session to learn each model's effort variants for the cached catalog. Empty or failed cold-start discoveries retry and then preserve the previous cached catalog; ACP session config options remain authoritative for validation and newly learned variants. OpenCode model pickers keep the status and catalog source while showing provider-qualified IDs, omitting one leading `opencode-go/` from displayed names while retaining the full identifier for selection. OpenCode becomes ready after the command probe and ACP v1 handshake succeed; an authentication-required handshake shows attention and an unverified handshake stays unknown. OpenCode has no bundled speculative price table; only provider-reported USD appears in cost displays (see [API-equivalent cost estimates](#api-equivalent-cost-estimates)). Limits reported by OpenCode itself appear in the [Harness Limits](#provider-quotas) footer and dialogs.

### Agent Progress

Running Dashboard cards, including chats, show checklist progress and context usage on the bottom-right border, for example `List 2/5 · ctx 16%`. A grouped card follows the displayed child. The border stays outside copied card text. When space permits, the workflow status row keeps the completed compaction count (`Compactions 2` or `Cmp 2` on narrow cards).

Narrow cards reserve space for context first, then the checklist. The card skips any reading that is missing or too wide. If neither reading fits, the border stays plain. Readings never truncate or resize the card.

Chat tabs and transcript borders show the provider name and tabs retain their status icons. Drafts and Ask chats keep their own titles. The embedded composer starts with the provider, read-only status when applicable, model, effort and any speed control. OpenCode hides Codex speed and sandbox controls and shows `Default` for omitted effort. The right side shows context and the purple Plan or Review label, for example `Ctx 11% · Plan`. Default and Ask show context alone. Context hides when the composer is absent or space is needed for controls, notices or the mode label. The Dashboard keeps its Interactive picker.

In chats, the top progress line appears for a checklist, tracked subagents or active compaction. `Running: …` and `Task: …` tabs show context on the progress line. Click the chat context reading or the progress line, or choose **Agent Progress** in the command palette. The line shows completed items out of the total, the first active item and `+N` for other active items. The read-only dialog shows exact token counts and the ordered checklist. Use the arrow keys, Page Up, Page Down, Home, End or the mouse wheel to scroll. Escape closes it.

When a provider reports child agents, **Subagents** lists their names, roles and latest status. Codex entries follow child threads. Antigravity can report a whole batch under one tool call. The count shows tracked entries, including batches. A successful launch alone does not confirm completion. The count disappears first on narrow lines. Forgra saves no separate agent history.

Context uses the provider’s last reported window usage. The warning color starts at 80% and the critical color at 95%. Neither threshold triggers an action. Without a positive capacity, the line shows a token count such as `Ctx 42k`. Missing readings stay hidden. Some versions of Antigravity may never send a structured checklist.

While a workflow waits for an answer, permission or checkpoint approval, the Dashboard shows only the last available `ctx` reading on the progress border. Dismissing or reopening the question keeps that reading. When an answer starts another turn in the same step, the checklist and agent counts reset. Context stays visible until the provider reports fresh usage or the reading becomes invalid. Requeuing after checkpoint approval clears progress.

Readings belong to the running task or chat and survive detaching its view. A new step, retry or chat turn clears progress. A confirmed compaction or model change clears context until another reading arrives. For OpenCode, the last reported context is retained with the active session and provider-qualified model identity, restored after progress resets and restarts only for a matching session and model, and cleared for new or forked sessions, model changes, completed compactions, and incompatible state; a provider-reported capacity change replaces the snapshot. Finished cards do not show historical context. An open chat keeps its final snapshot until the next turn or until the tab closes.

`Artifacts: …` tabs use the full content area for the artifact browser, even during execution. They have no progress line or **Agent Progress** command. When a live tab switches to Artifacts, the next redraw closes any progress dialog for that tab. Reopening saved output or restarting Forgra does not reconstruct it.

## Interaction safety

- Handle keyboard actions only for key-press events, never release or repeat events.
- On Windows, Forgra decodes Kitty CSI u reports for regular Enter, Escape, and keypad keys even when split across console reads. In the ordinary composer, Shift+Enter and Alt+Enter insert a newline, and plain Enter submits the prompt. Digits and arithmetic keys type into the prompt, keypad Enter accepts the highlighted question option, and navigation keys retain their modifiers. Caps Lock and Num Lock state bits do not change shortcuts. Reports inside bracketed paste stay text.
- File, diff, Backlog-detail, and task-detail views are read-only. Settings persists configuration, while Queue exposes confirm, retry, and cancel actions. Markdown opens in preview, persists source/preview mode per durable tab, and rebuilds width-aware preview caches transiently.
- Antigravity and OpenCode chats open in the native composer. Stop asks for confirmation and clears queued follow-ups. Closing the tab detaches the view.
- In interactive Codex chats, Full Access automatically accepts command approval requests. The activity list shows one command per item ID. Its status stays unknown until execution updates arrive. Expand the command to see its output. Approval parameters remain in the Markdown and JSONL logs. Reopened chats and read-only previews keep the approval visible unless its thread and turn identify a single saved Full Access turn.
- Full Access starts Antigravity chats and resumed turns with `agy acp --dangerously-skip-permissions`, including Plan. Review always runs read-only with Full Access disabled. Forgra answers tool permission requests without opening a dialog. It prefers Allow once, falls back to a provider-managed Always allow grant, and declines once or cancels when neither is offered. Forms and model questions still open in the TUI. [ACP permission options](https://agentclientprotocol.com/protocol/v1/tool-calls#permission-options)
- Writable OpenCode chats require repository trust via `forgra trust opencode` before project configuration and plugins are loaded. OpenCode uses its configured primary agent and local permissions; the transcript warning notes that locally allowed actions can bypass Forgra dialogs. Full Access additionally requires separate explicit profile trust. Read-only Workflow, Plan, Review, and Ask chats use the validated `forgra-readonly` agent and require its confirmed ACP mode before submission. On Full Access read-only OpenCode turns, Forgra answers shell permission requests automatically with a one-time grant without command or directory checks, so those commands can change the workspace; direct edit tools remain configured as denied by the managed read-only agent. When a session later resumes a writable turn, Forgra restores its saved writable primary agent.
- Open a Dashboard chat card in the owning TUI to return to a live conversation or reopen a saved Codex thread, Antigravity ACP session, or OpenCode ACP session. Opening a card sends nothing. Submission resumes the provider session. Codex checks the thread ID and directory; ACP sessions are bound to their provider and workspace. Forgra saves explicit mode, model, effort and speed changes even between turns. Automatic selections use current defaults. Older Codex records without a thread ID and passive windows open transcripts read-only. Ask continuations fall back to saved context if the ACP session is missing or belongs to another provider.
- If a provider cannot resume before sending your message, your text and images stay in the composer. Use `/fresh <prompt>` to send a replacement in a linked session or `/clear` for a separate draft.
- In a standalone Codex, Antigravity, or OpenCode chat, `/clear` resets the current tab to an empty draft. It keeps the pane, directory, provider, mode, model, effort, speed and shared prompt history. It discards unsent text and attachments. Reopen the original chat from the Dashboard. Replies, questions and queued messages continue there. If startup fails after clearing, reopen the original card during this TUI session to recover the message and images without resending. The draft starts an independent session on submission.
- In these chats and drafts, Enter runs the highlighted built-in even from a prefix. Exact matches come first, followed by built-ins before partial skills and provider commands. Use arrow keys to change the selection, Tab to complete or Escape to dismiss. Clicking `/clear`, `/model`, `/effort`, a mode or a provider selector applies it immediately. Clicking other commands only completes the text. Enter completes partial provider commands. A partial skill after a mode, such as `/plan /ins`, stays literal on submission.
- In an idle chat, `/fresh` starts a linked session and immediately replays the last user turn that started, including its skill and images. It skips corrections, maintenance and unsent messages. Use `/fresh <prompt>` to replace the message and include only new attachments. If an older record cannot distinguish a sent message from a failed launch or correction, Forgra leaves the draft editable and asks for a replacement prompt.
- Use `/compact` to request native compaction. Antigravity and OpenCode must advertise this command again when the session resumes. If the command is unavailable, Forgra stops the queue before sending it. During a reply the request joins the queue. During compaction, new messages queue for later. A successful operation without a provider confirmation leaves **Compaction unconfirmed** in the transcript. An explicit ACP failure or cancellation stops the queue even if the prompt ends normally. Failed or interrupted turns stop the queue. These commands are unavailable in Ask continuations and workflow prompts.
- Queued Codex follow-ups start in submission order after the preceding turn succeeds and its completion is durably saved. A failed save blocks the next turn. Failure or stop clears pending follow-ups.
- Closing a live Codex session requires interruption confirmation. Closing a local process requires kill confirmation. Shell focus/navigation shortcuts remain TUI-owned while ordinary main-focus keys go to the PTY.
- `/git` creates queue work; `/terminal` creates a user-controlled local process rooted at the current target and can mutate it directly. They do not share lifecycle or mutation semantics.
- Bracketed and clipboard pastes never submit automatically. Three or more physical lines render as one transient marker while preserving full prompt text; prompt history stores the expanded text.
- Visible live buffers are bounded while local terminal bytes and Codex/Antigravity/OpenCode session logs and metadata remain durable under `.forgra/terminal/`, `.forgra/interactive/`, and `.forgra/codex-sessions/`.

### Steering and recovering chat messages

In a running Codex, Antigravity, or OpenCode chat, press **Enter** to correct the current turn. This works in Plan, Review and read-only Ask continuation chats. Idle chats submit normally. Workflow steps keep their existing behavior. When advertised, OpenCode corrections use the ACP `_session/steering` extension; Forgra records injected, queued, declined, and uncertain outcomes without automatically resending uncertain input. Without steering support, corrections queue after durable completion. Review corrections remain available for manual recovery.

| Shortcut | While a reply is running |
| --- | --- |
| Enter | Send a correction, including supported images or an image alone |
| Ctrl+Enter | Explicitly queue a separate follow-up. This action is keyboard-only. Stop sits at the right edge of the prompt. |
| Shift+Enter | Insert a newline |
| Alt+Enter | Steer a standalone Antigravity or OpenCode chat or use the usual newline shortcut elsewhere |
| Ctrl+R | Pick an unconfirmed or unsent message to restore |

Corrections wait for open questions and permissions. Forgra sends them in submission order and can send several before the provider acknowledges the first. Corrections can reach the model ahead of queued work. An accepted correction stays in the original turn with its model, effort, speed and usage. Plan and Review receive the correction directly. Composer edits remain available for later turns.

When the provider accepts a correction, the transcript replaces `> Steering - ` with `↪ ` (`-> ` in ASCII mode). The arrow appears on each line you entered and stays visible when you copy the text or reopen the chat. Image counts follow the correction, as in `↪ Fix this [2 image(s)]`.

Skills, provider commands and changes to preset or permissions use separate turns. Local commands keep their usual behavior. During Review, rejected or late clarifications remain available through Ctrl+R and never queue automatically. For other modes, if the provider definitively rejects steering or the turn ends before dispatch, Forgra changes **Steering** to **Queued** and uses the settings saved at submission. Follow-ups use normal image validation and the saved preset template. They start in submission order after the preceding turn succeeds and its completion is saved.

If delivery is uncertain, including a provider acknowledgement timeout, the message becomes **Unconfirmed**. Forgra never retries it automatically. Other queued work can still start. Stopping or losing the session before dispatch leaves the correction **Not sent**.

Press **Ctrl+R** in the chat, use Up or Down to select a message (newest first), then Enter to restore it without sending. Esc cancels. Empty the composer first. If an attachment is unavailable, Forgra reports it and leaves the draft untouched. Check whether the model already acted on an unconfirmed correction before resubmitting. In a closed standalone Codex transcript, the workspace owner can restore into a new draft with the original working directory and preset. The new chat has no previous conversation context. Passive views stay read-only.

### Provider quotas

Forgra reads Codex limits through the [app-server account API](https://developers.openai.com/codex/app-server/) every five minutes for configured roles. Charts shows `Limits  Codex 5h collecting data wk collecting data` while both windows are learning. Each window starts with its own reported percentage (including zero), observation and reset times, and known workspace spending. Charts filters have no effect on these measurements. Launch warnings skip windows still collecting data.

Once usage has increased by at least two percentage points and spending has increased, Forgra estimates the full [API-equivalent allowance](#api-equivalent-cost-estimates) as `(current spend − baseline spend) × 100 / (current percentage − baseline percentage)`. It uses the entire interval from the baseline. For example, a workspace with $41.13 recorded when the account reports 80% usage has no estimate yet. Another $10 while usage stays at 80% still leaves the window collecting data. At 82%, that $10 over two points implies a $500 allowance and $90 remaining.

While the percentage stays at 82%, another $4 leaves Charts at $500 and reduces the launch warning's remaining amount to $86. Forgra subtracts spending since the last percentage change once and floors the result at zero. When the percentage advances, the new reading accounts for that pending spending. If usage rises without additional recorded spending, Forgra keeps the last allowance and starts measuring again. A drop in available spending history also restarts measurement without restoring previously deducted dollars. Scheduled price changes use the same rates for both ends of each comparison.

Forgra counts known workflow and interactive spending by provider, including retries, auxiliary calls and explanations. A failed attempt before a five-hour reset can still count toward the weekly allowance. Missing invocation records, unpriced usage and account activity outside this workspace can distort estimates, particularly when outside and local spending coincide.

Forgra saves each window's progress in version 5 of `.forgra/usage-limit-estimates.json`. Older caches are ignored with a warning. A failed refresh or omitted window preserves unexpired progress and any usable warning, with the time of the cached reading. A changed reset time, lower reported usage or confirmed reset clears the affected estimate. Each window expires at its reported reset or, if unavailable, one window duration after its first observation.

Quota groups are reported by the harness. A group name does not establish [direct API availability or pricing](model-pricing.md#google-gemini-developer-api). OpenCode limits are optional and come only from OpenCode's native usage-limits response; Forgra does not infer quotas from model names, read upstream provider credentials, or apply speculative allowance estimates. OpenCode usage still contributes only provider-reported USD where available.

The **Harness Limits** footer shows each relevant quota group once. `Codex` covers any Codex model. Antigravity uses `Agy` for Gemini, Neon, Carbon, Hydrogen, their Gemini orchestrators and legacy Argon selections. Claude and GPT share `Agy 3P`. Codex appears first, followed by Antigravity groups in selection order, then one OpenCode block. On narrow terminals `Agy +N` counts only hidden relevant groups; an OpenCode block preserves its most urgent Go window or budget and collapses the remainder into `OpenCode +N`, never truncating through a number or unit. A group disappears as soon as its last source goes away. With no relevant groups the entire field disappears.

Click a choice or press Enter in the workflow diagram or a new chat draft to see limits before submitting anything. Highlighting a choice or pressing Esc leaves the footer unchanged. Automatic follows the preview, so Neon shows Gemini limits without saving a model override.

- The selected workflow contributes every harness step, including harness-backed Git steps, using the target repository's profiles and workflow overrides.
- Running tasks and chat turns retain their preview across tab switches. A reported model replaces only the preview for its step or turn. Closing a task tab preserves its quota entries. Recorded automatic calls such as conflict resolution also count until the task finishes. Queued, paused, blocked, completed and historical tasks contribute nothing.
- The selected standalone chat and all running chat turns count. An ACP follow-up inherits the session model unless it selects another. Idle background chats contribute nothing.

Configured Codex roles keep refreshing every five minutes for Charts even while hidden. When Codex becomes relevant, the workspace owner requests a read if needed and shares any pending read. Provider errors remain available in the limits dialog. The footer shows Codex errors only while Codex is relevant.

For example, `Agy 5h 82% wk 64%` shows the remaining allowance in each reported window. Claude and GPT share a footer entry such as `Agy 3P 5h 30% wk 68%` and appear under `3rdParty` in both limits dialogs. Click any `Agy` entry, including `Agy +N`, to see every reported group and its reset times. The **Antigravity Harness Limits** palette command opens the same dialog even when the footer is hidden. Use the arrow keys, Page Up, Page Down, Home, or End to scroll and Esc to dismiss.

OpenCode limits use its native usage-limits response through the supported `opencode api` CLI surface against `GET /api/experimental/usage/limits`, using the current Forgra workspace as the location. Forgra lets OpenCode authenticate and resolve its own service; it does not read credential or service-registration files, supply upstream keys, manage a server, or assume an installed version. The read disables auto-update and, until the repository is trusted, disables project configuration and plugins, with a bounded timeout and process-tree cleanup. Raw responses, workspace identities, account metadata, and diagnostic payloads are never logged.

OpenCode reports used percentages for Go `rolling` (the 5-hour window), `weekly`, and `monthly` allowances. Forgra displays remaining percentages as `5h`, `wk`, and `mo` (`weekly` and `monthly` in the dialog), clamping to 0–100%. A meter marked limited is reached and shows `0%` left even when its percentage is lower. Five-hour and weekly windows use the same pace-aware colors as Codex with their five-hour and seven-day durations and reported reset times; the monthly window uses static 70% warning and 90% error thresholds because its billing-cycle length varies. Limited status is always an error.

Console budgets preserve exact USD cents. The primary display shows remaining dollars: `$X left` in the footer and `$X left of $Y` in the dialog. A zero-limit budget is reached; remaining is floored at zero, and budgets become errors when reached. Budgets use static consumed-percentage thresholds (70% warning, 90% error). Go and budget reset times appear as relative times in dialogs. Failed refreshes retain the last good values and their colors, marked `stale` in the footer and dialog. Source order is Codex then Antigravity then OpenCode.

The dialog lists every Console budget with its coverage and reset time. Coverage is `All spend` when the budget covers all spending, or the returned model and vendor identifiers; Forgra never invents member, group, or workspace names. The footer's single budget is the tightest eligible budget: all-spend budgets always qualify, and model budgets qualify when they match a currently relevant full `provider/model` identifier or cover that model's provider through a returned vendor identifier. When no model is active yet, only all-spend budgets qualify. Tightness is the highest spent-to-limit ratio; reached and zero-limit budgets come first. Ties break by broader coverage, then earliest reset, then the opaque stable budget identifier, which is used only for ordering. If no budget qualifies, the footer shows only Go windows. Selecting another active model updates eligibility without refetching.

OpenCode limits are relevant when a configured role uses OpenCode, the composer selects it, or an active task, step, or chat uses it; opening the OpenCode view or the overview dialog also fetches them. Relevance starts a read immediately and refresh runs every five minutes while relevant. A completed OpenCode turn or task step requests a coalesced background refresh at most once per minute without delaying the turn. Opening the limits dialog refreshes when the snapshot is older than 60 seconds or the last read failed. Only one read is in flight; generation tags discard invalidated or superseded results, and shutdown cancels pending reads. These read-only queries do not require workspace ownership. Ordinary failures retain the last good snapshot as stale; with no prior snapshot the footer stays absent and the dialog shows the limits unavailable state.

The snapshot and capability cache discard rather than show stale data when the workspace, harness configuration, OpenCode trust state, or provider/account selection changes, or when the user runs **Refresh providers**. Unsupported or unrecognized OpenCode responses are cached as unavailable until one of those changes, so a failing version probe does not retry every five minutes. The footer adds an OpenCode block only after a response contains at least one real Go allowance or Console budget; loading, empty, `no limits reported`, signed-out, BYOK-only, unsupported, and initially unavailable states leave the footer unchanged and remain visible only in the Harness Limits dialog. Reported limits never block submissions, cancel runs, retry, switch models, or change rate-limit preflight.

At normal width the footer shows one clickable OpenCode block with all available Go windows and the tightest eligible budget, for example `OpenCode Go 5h 85% wk 70% mo 60% · budget $12.40 left`; Go-only and budget-only cases omit the absent part. The footer remains a compact single line with the existing collapse behavior. Clicking the block opens **OpenCode Harness Limits**, also available from the command palette, which shows refresh age, stale or error warnings, the Go subsection, and every Console budget. The overview **Harness Limits** dialog includes an OpenCode section. Banked reset credits and their button are strictly Codex-only; an OpenCode section never shows Codex reset controls and OpenCode has no reset-consumption action.

Inside the dialog, including the overview's OpenCode section, the `Go` and `Console budgets` rows align into whitespace-separated columns with the existing two-space row indent and two-space column gaps, without column headers, borders, pipes, or dividers. Go rows align the window label, remaining percentage, and reset text, followed by a trailing `limited` marker only on limited rows; remaining percentages are right-aligned. Console budget rows align the remaining/limit phrase, coverage label, and reset text, followed by a trailing `reached` marker only on reached rows; all budget cells are left-aligned. Widths are computed dynamically from the rows currently present in each section, measured by terminal display width so wide Unicode coverage labels stay aligned. Reset cells pad before a trailing status so status markers share a column, while rows without a status emit no trailing whitespace. Deeper values, reset-unavailable rows, and long coverage labels are never truncated: the existing dialog sizing and soft wrapping handle narrow terminals and long text, and muted `not reported` and `none reported` rows stay unchanged. The `limited` and `reached` markers remain error-styled while the existing pace/tone colors stay on Go remaining values and budget phrases.

Each Agy percentage uses the same pace colors as Codex. For each five-hour or weekly window, Forgra compares the percentage used with the percentage of time elapsed. The color stays muted until usage reaches 10% at 1.25 times normal pace (warning) or 20% at 1.5 times normal pace (error). Without a usable reset time or known duration, warning starts at 70% used and error at 90%. An exhausted `0%` always shows an error for that window alone. A positive `<1%` follows the pace rules. Colors stay fixed through failed reads until a successful refresh or the window switches to muted `reset`. Labels, raw amounts, status text including `stale`, and `Agy +N` stay muted.

Only the TUI that owns the workspace reads Antigravity quotas. It runs [`agy usage --json`](https://antigravity.google/docs/cli/reference/) in the directory where you launched Forgra on every refresh. Changing the workflow target changes which repository supplies the model settings. Provider quota commands keep using the launch directory as the OpenCode location, even when it is a subdirectory of a Git repository. OpenCode limit queries are read-only and also run in passive windows.

Antigravity quota discovery requires `agy usage --json`. Failed discovery leaves the cache intact.

The first active selection or run triggers a read. Active groups share one refresh every five minutes, and closing the owning TUI cancels any pending read. A successful refresh replaces all previous groups. If the read fails, times out, or returns invalid data or no buckets, the footer marks retained balances `stale`. The dialog shows the reason and the age of the last good sample. Opening the dialog retries stale data.

If the preview still shows Auto, Forgra waits for a provider-reported model. Unknown models and unresolved Auto contribute no footer section. Loading and unavailable indicators name the affected group, such as `Codex loading` or `Agy 3P unavailable`. For a recognized model whose group is missing, the footer shows `Agy unavailable` for Gemini or `Agy 3P unavailable` for Claude and GPT. Other selected groups stay visible. The dialog explains missing models and groups and lists every reported group. A window shows `<1%` for a positive balance that rounds to zero and `reset` once its recorded reset time passes.

Click the Codex footer entry to open **Codex Harness Limits**, or open **Harness Limits** from the command palette for the overview. When Codex confirms a zero balance, both dialogs show **No Reset Credits** and hide the reset button and expiry dates, regardless of weekly usage. If the balance is unknown, both dialogs show **Reset Credits** with **Use banked reset** disabled.

In the owning TUI, when the OpenAI weekly allowance has 5% or less remaining, **Use banked reset** becomes available if Forgra can identify the first eligible credit to expire. A credit without an expiry comes last. Click the button or press Enter to review the weekly allowance and expiry. Click **Confirm**, or press Tab from **Cancel** and then Enter, to spend one credit. Esc cancels. Forgra rechecks the selection before spending and shows the provider’s outcome while refreshing the balance.

## Composer workflows

Open the **Implement** or **Review** title and toggle **Role selection** between **By difficulty** (default) and **Manual**. These controls are independent of checkpoint automation. The diagram compares provider, model and effort separately across each step’s three profiles. It shows **Multiple** only for fields that differ. Click a field to open its usual picker. Committing a choice switches that step to Manual. Cancelling keeps the previous mode.

Manual starts from Implement Medium or Review High. Switching back to By difficulty remembers your choices. Approval and compatible Speed overrides apply in both modes. Each mode is saved as `role_selection` (`by_difficulty` or `manual`) in the step’s `workflow_overrides` entry in `.forgra/tui.json` for composer launches. Older overrides with a harness, model or effort imply Manual. Other overrides keep automatic routing.

The Dashboard always starts in Workflow mode and keeps its selected workflow and overrides. Click **Interactive** in the mode picker or select it with the arrow keys and Enter to open a focused chat tab. You can also use `/codex`, `/agy`, `/antigravity`, or `/opencode`, optionally followed by `-plan` or `-review`. Tab completes the command. Enter on `/agy-plan inspect routing` opens a Plan draft containing `inspect routing`. Press Enter again to send it.

The tab takes the current text, collapsed pastes and attachments. Its target directory stays fixed when you change the Explorer target. An empty unsent tab with the same provider, preset and directory is reused with its own settings. Each chat keeps its input and settings across tab switches. The latest interactive choices become defaults for new chats. Prompt history is shared, with separate entries for the selector and the successfully submitted message.

In a standalone Codex, Antigravity, or OpenCode chat, including an unsent draft, enter `/plan` or `/default` to switch modes. Tab completes a selection and Enter applies it. A mode command alone keeps attached images and leaves the prompt focused. New chats inherit the latest mode selection. Read-only Ask continuations disable these commands.

Enter `/review` to choose a target for a single read-only turn, even with Full Access enabled. Use arrow keys and Enter or click a row. Browsing targets keeps the current chat open. Esc goes back one level, then clears the command and keeps your attachments and previous mode.

- **Review current changes** starts immediately and covers staged, unstaged and untracked files.
- **Review against a base branch** searches local and cached remote branches without fetching or switching. It includes commits since the merge base and local changes.
- **Review a specific commit** searches the latest 50 subjects and hashes. You can also enter a full or unique abbreviated hash to inspect only that commit.
- **Custom review instructions** prepares `/review ` for text, skills and images. Send `/review inspect routing` directly, even outside Git.

Selecting a Git target or sending custom instructions starts a fresh chat in the same pane and directory. An empty draft is reused. The review keeps your provider, model, explicit effort, speed, instructions, skills and attached images. Codex starts a separate app-server process for the review chat so it can run alongside the original turn. If an ACP chat (Antigravity or OpenCode) is still starting, Automatic settings are negotiated independently for the review. Reopen the original chat from the Dashboard. Its running and queued work continues, so files may change during the review.

The shortcuts `/codex-review`, `/agy-review`, `/antigravity-review`, and `/opencode-review` open the picker. Trailing text prepares an editable review draft. Press Enter to send. Menu selections record `/review` in history. Inline submissions keep the whole command. Bare `/fresh` replays a saved review target read-only. With automatic Codex effort, `/review`, `/codex-review` and review replays request `high`. The **Review** label identifies the running turn. The editable effort control shows the next reply’s effort, which defaults to `medium` in Default mode. If you clear that replay or start another review before the replay fails to send, reopen its Dashboard card to recover `/review` and choose the Git target again. Custom review instructions return with their `/review` prefix.

An empty comparison shows **No changes to review**, skips the model and leaves an empty draft. If startup fails before sending, choose a target again from the restored `/review` command or edit the restored custom instructions. While **Review** appears, Enter clarifies the current review and Ctrl+Enter queues a separate reply. Recover unsent follow-ups and late or rejected clarifications with Ctrl+R. After the review ends, fails or stops, the chat uses Default unless you selected another mode. You can send “Fix findings 1 and 2” in the same chat. Other tabs and new-chat preferences stay unchanged.

Use `/effort` in any standalone Codex, Antigravity, or OpenCode chat mode, including unsent drafts. The shortcut is unavailable on the Dashboard, in workflow composers and in read-only Ask chats. Type `/e` to highlight `/effort` or `/ex` for `/exit`. Exact matches still come first. The built-in `/effort` takes precedence over skills and provider commands with the same name. Press Enter or click the command to open Effort, Tab to complete the command or Escape to dismiss completion.

Effort highlights the current choice and opens even when Automatic is the only option. Confirm to save the selection or press Escape to cancel. Both `/effort high` and `/effort explain this code` open the dialog and leave the trailing text unsent. The word `high` stays in the prompt without changing the effort. Attachments and collapsed pastes stay intact. The command stays out of prompt history and leaves running and queued turns unchanged.

Use `/model` in any standalone chat mode or draft to open Model with the current selection highlighted. Press Enter or click a model to save it immediately for this chat and future chats with the same provider. Effort opens even if you choose the same model, unless Automatic is the only choice. If the saved Codex effort is unsupported, Forgra highlights the model’s default or its first supported effort. Confirm to save the highlighted effort. Esc in Model cancels the change. Esc in Effort keeps the confirmed model and its automatic adjustments.

`/model explain this code` leaves `explain this code` in the prompt with attachments and collapsed pastes intact. The command stays out of prompt history and leaves running and queued turns unchanged. The separate Model and Effort controls still open independently.

Start a message with an exact lowercase mode command to switch and send in one step. For example, `/plan inspect routing` sends or queues `inspect routing`. Type `/` after the mode to complete a discovered skill, as in `/review /my-skill inspect routing`. Only an exact skill in that position is invoked. Other trailing text, including slash commands, is sent literally. History keeps the entire successful submission together. Changing mode leaves running and previously queued turns alone.

### Reviewing an interactive plan

After a standalone Plan turn is saved, Forgra offers **Implement this plan?** when you return to the chat. Codex must supply a native plan item or plan stream. Forgra asks Antigravity and OpenCode to wrap their final proposal in `<proposed_plan>...</proposed_plan>` after applying your prompt overrides. Questions, checklists and unmarked replies stay in chat.

The proposal stays in the transcript. Forgra hides ACP proposal tags when displaying or copying text. When you’re following the latest output, the composer is empty and no other dialog is active, four rows of approval controls replace the composer. Scrolling up keeps your reading position.

Each time the dialog opens, Forgra selects **Implement in this session** below 40% context usage and **Implement in a clear session** at 40% or higher. Both choices remain available. The first option shows usage such as `(Ctx 37%)`. If only a token count is available, it shows `(Ctx 42k)`. With no reading, it shows no suffix. Both fallback cases select the current session. Narrow panes shorten the labels to **This session** and **Clear session**.

Use Up and Down to select an action and Enter to confirm immediately, or click an action. **Add additional details** focuses the Plan composer without sending anything. If you reopen the dialog with a draft, attachment or collapsed paste, Forgra selects this action and disables both implementation choices until you clear the input.

Page Up, Page Down, Home, End and the mouse wheel scroll the transcript. Scrolling and resizing preserve your selection. Drag to select text and press Ctrl+C to copy. Esc dismisses the controls. Click **Plan ready** or choose **Review Proposed Plan** in the command palette to jump to the end and reopen them. Starting another turn, switching modes or closing the tab clears the proposal. Queued turns prevent approval.

Interactive Codex chats open a dialog for each structured question. When Codex asks asynchronously, Forgra interrupts the current provider turn, waits for it to end and collects the answers one at a time. It sends them together on the same thread and keeps the exchange in one chat turn. Plain-text questions stay in chat.

In the transcript, each submitted answer follows its question with a **>** prefix. Secret replies appear as `[REDACTED]`. Older transcripts show the questions but can only show answers recorded at the time. Dashboard cards label each saved Plan or Review turn by mode. Default turns use the provider name first and the turn number thereafter.

With a draft, collapsed paste or attachment, **Plan ready** appears in the composer. You can review the plan, but must empty the composer before implementing. Both implementation actions immediately submit in Default mode with the displayed model and applicable speed. Codex keeps an explicit effort selection. Automatic effort switches from Plan’s `xhigh` to Implement’s `medium` and stays automatic for later mode changes. The current session receives `Implement the plan you just proposed.` A clear session uses `/clear` in the same directory with the same provider and sends `Implement the following plan` followed by the complete proposal. The planning session remains on the Dashboard.

A failed startup before sending leaves the implementation prompt editable in Default mode. If you already started another draft, empty the composer and use Ctrl+R to recover the prompt. Check the transcript before retrying uncertain submissions. Forgra never resends them automatically.

Standalone Codex chats save explicit effort choices and leave automatic effort unset so each mode can apply its own default. Custom workflow effort profiles do not change preset defaults. Each queued reply retains its selection. Plan activates native Plan mode, while Default and Review explicitly leave Plan mode, including on resume. New Ask continuations use the original requested effort or the Ask role default when absent. Existing chats keep their saved settings.

Codex turn records and terminal recovery checkpoints can include `requested_effort` and `effective_effort`. Older records remain readable. A missing or conflicting turn report leaves the effective effort unknown without a warning. A selection outside a known model's advertised list produces a warning and is sent unchanged. A confirmed mismatch produces a warning and keeps the successful response. See the [Codex harness guide](codex-workflow-harness.md) for the turn request and evidence rules.

In Codex, Antigravity, and OpenCode chats, including Plan, Review and Ask continuations, Enter clears the textbox and attachments as soon as Forgra accepts a turn locally. The transcript shows your input and image count above the reply. In chats and workflow transcripts, prompts and answers start with `>` and accepted corrections start with `↪` (`->` in ASCII mode). Each marker appears once. Wrapped and subsequent lines align under the message text, preserving typed indentation and blank lines. Copying a chat selection keeps the marker and original line breaks and omits display padding and soft wraps. The full row blends 95% textbox background with 5% white, lifting each non-white channel by at least one shade. Selection takes priority. Generated instructions stay out of the displayed message.

You can type the next draft immediately. Trying to send another message in the same chat during startup shows **Still sending** and keeps that draft. Press Enter again after the provider confirms submission. A new review starts immediately in a fresh chat, even during startup. Confirmation adds the submitted prompt to history. If startup or resume fails before sending, Forgra removes the provisional message and restores the text, collapsed pastes and images. If you have started another draft, empty the textbox before using **Ctrl+R** to recover the failed input. These drafts stay in memory per tab, newest first, until restored or discarded. Forgra never sends them automatically. Queued follow-ups enter history only after provider confirmation and use the same recovery rules when they start. If a preceding turn fails or stops, recover unsent follow-ups with **Ctrl+R**. If you close an Antigravity or OpenCode tab during startup and startup fails, the draft returns to the tab strip. If you used `/clear` or started a review, recover the original chat from the Dashboard. If a provider stops or disconnects before acknowledging a dispatched message, the message stays in the transcript. Check delivery before retrying.

Ordinary chat typing submits immediately. Text keys at most 10 ms apart, including keys in one terminal batch, trigger a 150 ms wait on plain Enter to detect a continuing unmarked paste. A single character immediately followed by Enter also gets this protection. A slower paste delivered as individual keys can submit early. Bracketed paste and clipboard paste avoid this ambiguity.

Chat, workflow and Settings model pickers omit the fresh label. They still show provider warnings and cached, built-in or saved sources. Doctor retains source details.

Drafts live only in memory. The first send starts the provider and creates the Dashboard card in the same tab. If startup fails before sending, the tab returns to an editable draft and the message stays out of history. You can change providers before the first successful send. During the conversation you can adjust the mode, model, effort and supported Speed options. Chats accept prompts, discovered skills, compatible interactive selectors, provider commands and quit. Stop appears during a turn. Closing a tab or pane or quitting asks once before discarding unsent chat input.

Press `Ctrl+V` or right-click anywhere in the editable prompt to attach a clipboard image or paste text if there’s no image. A plain right-click focuses the prompt and pastes text at the existing caret, replacing any selection without submitting. This works in workflow prompts, new chats, and Codex, Antigravity, and OpenCode follow-ups when the terminal forwards the click to Forgra. Dialogs, pickers, overlays, and suggestion lists block right-click paste.

Attached PNGs appear directly above the prompt. A draft can hold up to five images of up to 20 MiB each. With an empty prompt, press `Backspace` to remove the newest image or `Enter` to submit the images alone. If a selected model advertises inputs that exclude images, Forgra identifies it and keeps the draft so you can switch models and submit again. Models with unknown capabilities can receive the submission.

On Windows, Forgra tries native DIB and bitmap formats if the normal image read fails to find or convert an image. An unsupported image produces an error and keeps the draft intact. Text is the fallback when no image is present.

If Windows Terminal handles `Ctrl+V` itself, open its Settings, choose **Open JSON file**, and replace the existing `ctrl+v` entry in `keybindings` with `{ "keys": "ctrl+v", "id": null }`. Save the file. This terminal-wide user setting forwards the keystroke to the application in every Windows Terminal profile. To check it, copy a screenshot and press `Ctrl+V` in the Forgra prompt. The attachment row should show `image-1.png` for the first image. [Microsoft’s guide to unbinding keys](https://learn.microsoft.com/en-us/windows/terminal/customize-settings/actions#unbind-keys-disable-keybindings)

On Linux, Forgra uses native Wayland (`wayland-data-control`) and X11 clipboards with a process-scoped clipboard handle so copied text persists while the TUI runs. In headless or SSH sessions without a display server, text copy falls back to standard OSC 52 (up to 100,000 encoded bytes, in tmux, enable `set -g set-clipboard on`); normal terminal paste still inserts text, while clipboard image paste requires a display clipboard. Opening task artifact folders uses `xdg-open` with detached stdio on native Linux; under WSL without a Linux desktop session, it prefers `wslview` or `wslpath -w` + `explorer.exe` before falling back to `xdg-open`. On Unix, `forgra tui` traps `SIGTERM` and `SIGHUP` to abort active work, terminate `/terminal` process groups, restore terminal modes, and release `.forgra/tui-owner.json` cleanly.

Codex steps and chats show the resolved Speed and open the picker on that choice. An explicit override takes precedence over the role profile, which defaults to Standard. Selecting the speed marked `(role default)` clears the override. Other providers hide Speed.

Changing the model downgrades an unsupported UltraFast selection to Fast if supported, otherwise to Standard. Unsupported Fast becomes Standard. This applies to inherited speeds too. Forgra saves a local override when the replacement differs from the role default. Catalog refreshes, launches, resumes and retries preserve saved choices. Codex errors are shown without retrying at a different speed. Workflow task details show requested and effective tiers separately, using unknown when telemetry is absent.

Interactive Codex cards show `Codex → turn 2 → turn 3` without speed suffixes for active, completed, restored, and archived sessions. Saved turns retain the requested and effective tiers when available.

| Surface | Durable behavior |
| --- | --- |
| Normal workflow prompt | Prepares the selected workflow with the current target and captured node/delivery overrides. |
| `/backlog [prompt]` | Reveals Backlog or stores a pending item for the selected workflow; leading dependency flags are persisted. |
| `/serial` | Prepares the selected workflow with `serial = true`. |
| `/git` | Enqueues target-repository git work. |
| `/terminal` | Opens a local shell process tab. |
| `/for-each` | Requires one item source and a `--do` template containing `{{item}}`. The shared renderer also provides one-based `{{item_number}}`, `{{item_count}}`, and `{{source_prompt}}`. Literal items prepare directly; `--from-prompt` first runs `__for_each_items`. Items are parallel by default; `--serial` orders them. The warning threshold defaults to 50 and confirmation does not truncate. |
| `/audit-codebase` | Runs module extraction, then uses the standard Ask workflow for inventory and audit tasks, followed by a required structured summary. Default module cap is 6; generated counts over 100 require confirmation unless explicitly accepted. Deep mode inserts required prompt-refinement dependencies: each refiner writes execution `output.json`, each paired audit consumes that output, and the summary resolves each child task's latest execution `output.md`. Findings may remain in a dialog or best-effort create Backlog/queued fixes; optional severity filtering is applied to summary findings, not child prompts. |
| `/suggest-features` | Runs `__suggest_features`, normalizes and ranks up to 10 suggestions, and lets selected results become pending Backlog items without closing the result modal. |

Launch manifests capture the selected workflow and relevant `TaskOptions` so restored hidden extractors retain their original follow-up behavior. Hidden helper tasks stay detached; their user-facing result is the fanout or result dialog, not a generic task-result tab.

Ask runs one read-only step and displays the Markdown answer in the completion dialog. The step completes automatically by default. Select Manual to review the saved answer and request a revision. When you select Ask for `/for-each`, each item runs its own Ask task.

The Ask result dialog starts on **Open run**. Use Left and Right to choose **Continue** or **Close**, press Enter to activate the selection, or click a button. Esc closes the dialog. **Continue** is also in the saved output header (Shift+C), including completed CLI runs and individual `/for-each` items. Internal audit children and unfinished tasks have no chat action.

**Continue** opens the original question, saved activity with folded command output, and Markdown answer. Opening the tab sends nothing. The empty composer has its own draft, attachments and provider settings. Switch back to the previous tab to recover its draft. You can change the model, effort and supported Speed within the original provider. Codex continuations start with the recorded effective speed, falling back to the recorded request. Selecting `(role default)` restores inheritance from the Ask role for subsequent turns. Ask chat stays read-only even if the original workflow used Full Access. Passive instances can view saved conversations.

Select the dashboard card or press Enter to return to the active or most recently updated chat. Click the Ask step to inspect the original workflow output. After a retry, select an earlier successful execution or a file inside it and choose **Continue** to reopen the conversation for that execution. All conversations contribute to one Ask card and step.

The card is active during a reply. Confirm Stop to interrupt and discard queued prompts. Failed and interrupted replies stay in chat and the workflow remains complete. The card, execution details and Charts include follow-up usage and active reply time. Idle gaps do not count. Chart model filters apply to individual replies. The latest conversation activity determines card ordering and archival.

In **Settings → Prompts**, edit `workflow.ask.ask` to customize the [Ask template](workflows.md#built-in-workflows). The template receives the question as `{{user_prompt}}` and also applies to inventory and audit tasks in both audit modes.

In an idle Default chat, enter `/approval` to choose **Use profile** or any of the four policies. The choice follows the chat across turns and reopening. Switching providers keeps the selection. It applies to subsequent turns. Ask continuations and restricted presets retain their own limits.

Native launches show the effective policy and any restriction or fallback in the transcript. Codex and Antigravity auto-review can approve operations outside the workspace, including Antigravity edits to other repositories. OpenCode writable runs use OpenCode's configured primary agent and local permissions; the transcript warns that locally allowed actions can bypass Forgra dialogs. Expand a Codex auto-review entry for available rationale, risk and source. An approval gives permission to proceed. Check the separate execution result to see whether the command succeeded.

Each workflow step title opens a menu for controls that do not fit in the compact diagram. Codex, Antigravity, and OpenCode harness steps, including harness-backed Git steps, include an `Approval` selector with `Ask the User`, `Auto (Conservative)`, `Auto (Native)`, and `Full Access`. The selection is stored immediately in `.forgra/tui.json` as `workflow_overrides.<workflow_id>.<step_id>.approval_policy` (`ask_user`, `auto`, `provider_auto`, or `full_access`) and is captured in launched task options. Switches between Codex, Antigravity, and OpenCode preserve an explicit selection.

Feature and audit results use expandable cards: the selected visible card expands and stays in view while other cards retain compact rank/disposition, title, and badges. Their filters preserve selection by stable item key where possible. Feature results can switch between sourced and all items, and audit results between actionable and all. Confirmed batch actions apply only to visible eligible cards and retain idempotent action markers. Audit gaps are evidence-only cards and never expose actions.

### Workflow dialogs

For [ACP Plan interviews](workflows.md#antigravity-plan-interview), including Antigravity and OpenCode, choose a model-proposed answer or **Other** for custom text. Without clear choices, type a reply. Forgra adds no built-in plan decisions. Automatic execution still pauses for answers.

Results, step previews, failures, approvals, questions, permission prompts, audit findings, feature suggestions and confirmations adapt to the text and active controls. Agent Progress and Harness Limits do the same. Short dialogs keep their usual size. Longer dialogs grow taller first and widen only when that reveals more content. New growth stops at 90% of each terminal dimension, rounded down. A 200×60 terminal normally allows 180×54. Existing larger dimensions are preserved. Resizing the terminal, changing a filter or selection, or opening or closing an editor can change the fit.

When the task card is visible, Forgra tries both sides, above and below, leaving a two-cell connector gap. The dialog can shrink to keep the card visible if its minimum width, controls and five body rows still fit, or the whole body if shorter. Forgra chooses the placement that hides the least content and centers the dialog if none qualifies. Harness Limits stays anchored to the footer.

When a question overflows, use Page Up, Page Down or the mouse wheel over the question, even while typing an answer. The bottom border shows the visible line range. Up and Down keep the selected choice in view.

ACP permission prompts for OpenCode and Antigravity show the request's `toolCall.title` as the dialog body when available instead of the raw JSON. The top-right `[ D Details ]` control, or `D` when the notes editor is not active, expands the redacted JSON inline below a muted **Details** heading and changes the control to `[ D Hide ]`; expanded content uses the dialog's normal Page Up, Page Down and mouse-wheel scrolling while the options stay fixed. Without a usable title the dialog shows the original JSON body and no Details toggle. New permission requests start collapsed; expansion is kept while the same pending request is dismissed and restored.

When a confirmation shows the scroll hint, use Up, Down, Home, End or the mouse wheel to read the message. **Confirm** and **Cancel** stay fixed. Left and Right change focus, Enter activates the focused button and Esc cancels.

When **Explain** is closed, press Esc once to hide a checkpoint, question or permission prompt, including while editing feedback or notes. The task keeps waiting without showing a Dashboard `idle` timer. Answering restarts the idle countdown for the resumed work. Starting the 400 ms delay before an answer is sent closes Explain and cancels generation. Esc during that delay cancels the submission. An answer already sent stays final. The next waiting prompt appears automatically.

To reopen a prompt without restarting the workflow, click **Resume** on its task card. With the dashboard focused, you can also select the task and press `r`. Resume stays hidden while the dialog is open. Your composer draft stays intact.

The dialog opens at the main choices with your selection, Review checklist, filter and scroll position restored. Reopen the editor to continue at the saved cursor position. Dismissals and drafts apply only to that request in the current TUI session.

### Explain a question

Click **Explain** or press `E` on an ordinary Codex, Antigravity, or OpenCode question in a workflow, Plan interview or interactive chat. While editing, use `Alt+E` so you can still type either case of “e”. The workspace owner can request an explanation for a saved question when Forgra can verify the original task worktree and working directory. Secret questions, permissions, approvals, checkpoints, generic forms and older questions without eligibility information have no Explain button.

The action stays on the top-right border beside the title. While a request runs, an italic status or animated step icon appears beside **Cancel**. The dialog keeps its size and position. You can still scroll the question, select a choice, edit, paste or submit an answer. Esc cancels generation first.

Results and errors open a scrollable panel one-third of the terminal height, up to 12 rows. Page Up and Page Down scroll the panel. The mouse wheel scrolls the section under the pointer. Below 16 rows, the result fills the reading view. Press Esc or use **Hide** to return to the question. Retrying collapses the panel while the new request runs. Reopening a successful explanation uses the cached text and cost until you answer, the question changes or the TUI exits.

Each generation uses additional model capacity and may incur charges. Forgra opens a separate read-only request with the same provider and allows project inspection. It sends the current question and options, the step or chat mode, and redacted excerpts of up to 4,000 characters each from the submitted prompt and recent assistant prose when available. Batch questions omit assistant prose and sibling questions. Explain excludes drafts and attachments. Standalone chats and Ask follow-ups keep their existing histories. Workflow requests appear under the originating execution in Artifacts as **Explain 01**, **Explain 02** and so on. Each retry gets a new number. Reopening cached text creates no entry. A Plan execution that classifies difficulty also shows **Classification**. Open these files to see the question and choices or the reference to `plan.md`, tool details and the result. Unsuccessful requests retain partial activity and show their outcome in the list and transcript.

While the explanation is visible, the estimated USD cost of the successful attempt appears just before **Hide**. A positive amount below one cent shows as `<$0.01`, an explicitly free request as `$0.00` and an unknown cost as `$--`. If the full amount cannot fit beside **Hide**, widening the terminal brings it back.

Forgra prices each request using its own provider, model, service tier and reported usage. The originating workflow step or chat turn includes that cost as usage arrives, including partial usage from failed, cancelled or timed-out requests and retries. Cached text and requests without reported usage add nothing. A save failure triggers a warning and a local save retry without another model call.

Dashboard totals, execution details, Charts and usage-limit forecasts include this usage. Charts groups it under the original step or Ask reply model even when a retry changes models. Standalone chats remain outside Charts. Older records need no migration. Previously discarded usage cannot be recovered.

Requests time out after two minutes. Use **Retry** to try again or **Retry with provider defaults** when the selected model or effort is unavailable. Edit `tui.question.explain` under **Settings → Prompts** and keep `{{question_context}}` in the template.

### Review Extra Changes

If a workflow resolver needs additional files, the dialog shows the resolution summary, original conflicts, Git status and a scrollable unified diff of the extra changes. **Approve** accepts the entire proposal and continues the interrupted step. At a manual Git checkpoint this also confirms the resolution. **Retry** accepts optional feedback and starts from the original patch. A second scope violation blocks the task and saves the work. **Stop** preserves the proposal for reopening from the dashboard. Esc hides the dialog without deciding.

### Workflow model details

The live transcript shows the workflow provider, model and reasoning effort under its header. On Dashboard and Archived Tasks, completed Implement and Review previews open at the **Execution history** header. The table shows only that step's attempts, oldest first, including retries and rework. Its columns are **Step**, **Status**, **Cost**, **Tokens in**, **Tokens out**, **Cached**, **Provider**, **Model**, **Effort**, **Confirmed**, **Profile** and **Notes**. A step represented by one attempt numbered `1` omits the number; retried, reworked or differently numbered attempts keep `#1`, `#2` and so on, using the task's full history even when the preview shows one step. Missing values appear as em dashes. Per-attempt cost and token values appear once on an attempt's first model-setting line and cover every invocation, explanation and routed auxiliary request in that attempt. Narrow terminals wrap values and move fields that do not fit to labeled lines. The latest result or an unavailable message follows after one blank line. With no attempts, only the result or message appears.

Scroll the table and result together. **Ctrl+A** then **Ctrl+C** copies the history as the full twelve-column Markdown table with full model identifiers, conditional attempt numbers, cost markers, compact token values and selection explanations, followed by a blank line and the result. Copy uses the same cached per-attempt projection currently displayed. Drag to copy just the selected text. These previews have no **M** toggle.

Plan and Git show only the result or unavailable message. Other completed step previews show the model summary when available. Click it or press **M** to read **Model details**. Toggle it again to return to the result. The details compare requested and confirmed values, show full model identifiers and backend names, and explain the profile, overrides and repair policy.

**Planned** describes a forecast. **Requested** means a running request is awaiting confirmation. **Unconfirmed** means the request ended without evidence for that field. Confirmed values have no suffix. A warning mark indicates a confirmed difference. **Provider managed** identifies effort controlled by the provider.

In Artifacts, select **Execution history** at the top of the tree and press **Enter**, or click it to focus the right panel. It has no children and **Space** leaves it unchanged. Each visit starts at the oldest attempt. The table shows one selectable row per attempt, including retries, with **Step**, **Status**, **Cost**, **Tokens in**, **Tokens out**, **Cached**, **Provider**, **Model**, **Effort**, **Confirmed**, **Profile** and **Notes**. Conditional attempt numbers follow the task's full history. Distinct main requests line up in chronological order within the row. Identical settings and results appear once. Notes include selection reasons, Classification and Explain counts, and changes since the previous attempt of the same step. A **request only** change compares requests because one or both results lack evidence.

Cost uses the same provider-reported USD or API-equivalent estimate as Dashboard, Charts and step details, including `~`, `≈`, `+`, `<$0.01`, `$0.00` and an em dash when no price can be calculated. Token columns show total input including cached, output and cached input in the Charts compact format (`12.3k`, `1.2M`, exact integers below 1,000). They show `0` only for a recorded zero, em dashes for unrecorded counts and `+` for known incomplete counts; cache-write tokens still affect cost without adding a column. Running attempts combine recorded completed invocations with live ACP estimates for the active invocation, replace an estimate when its authoritative audit arrives, and mark text estimates with `≈`. Missing or corrupt per-execution audits show em dashes for multi-attempt steps; a single-execution step retains its attributable aggregate and incomplete markers. Attempt cost and token totals include every audit invocation, attached explanation and routed conflict-resolution or classification request once, and exclude interactive Ask follow-up chats.

**Confirmed** refers only to model evidence. **Yes** means the request recorded a model, **Pending** means a live request is awaiting evidence, **No** means a finished request lacks it, and **-** means there was no main request. A thread default, provider or effort alone cannot confirm a model. Model names are shortened when unambiguous. An arrow shows a change from requested to reported model or effort. **(req)** marks unverified effort and **Managed** means the provider controls effort.

Long values wrap. As the panel narrows, Notes, Profile, Confirmed, Effort and Provider move to labeled lines in that order. The three token columns then collapse into one labeled `Tokens:` line per attempt, followed by Model and then Cost on labeled lines. Step and Status stay inline until the extreme-narrow fallback. Token and cost fallback lines appear once per attempt. Clicking any line selects the whole attempt.

Selecting an execution folder shows that attempt's cost labeled **Attempt cost**, its exact unrounded token counts, and the price sources and incomplete reasons explaining the table's markers. It shows exact tokens even when no price can be calculated and excludes Ask follow-up chats.

Use **Left** and **Right** to jump between attempts. Navigation stops at either end. Scroll with **Up**, **Down**, **Page Up**, **Page Down**, **Home**, **End** or the mouse wheel. Once the selected attempt scrolls out of view, navigation continues from the first visible attempt. Retries, resizing and reopening a saved task tab preserve your selection and reading position. Press **c** or click **Copy** to copy the entire history as a twelve-column Markdown table at any panel width. The copy includes full model identifiers, conditional attempt numbers, cost markers, compact token values and selection explanations, matches the displayed cached attempt data, escapes cell text and separates multiple settings with `<br>`. Press **Esc** to return to the tree.

### Plan difficulty

Plan approvals and rework checkpoints open with **Why this rating?** above the plan, including when you resume a stopped checkpoint. A revised plan starts expanded. Completed Plan previews on Dashboard and Archived Tasks start collapsed. The plan has focus first. The accent border marks the focused dialog.

Click the difficulty label or press **D** to expand or collapse the explanation. The label moves between the two title bars and shortens on narrow screens. While editing feedback, use **Alt+D** so you can type either case of **d**. Toggling keeps your text and cursor position. A failed assessment shows **Difficulty unavailable** and the saved warning. Without an assessment or warning there is no toggle.

The upper dialog uses up to 40% of the combined height. When available, **Original forecast** lists each step’s saved provider, model, effort and profile. Narrow tables stack the five fields for each step. Copying preserves the Markdown table in either layout.

Use **Tab**, **Shift+Tab** or a click to switch focus. **Up**, **Down**, **Page Up**, **Page Down**, **Home** and **End** scroll the focused dialog, with editing keys reserved for feedback. The mouse wheel scrolls under the pointer without moving focus. **Ctrl+A** and **Ctrl+C** select and copy Markdown only in the focused dialog. Switching focus or toggling clears the selection. While the rating has focus, use the visible action buttons or switch back to the plan before using keyboard actions.

**Esc** closes a preview or hides an approval and keeps its draft. Reopening the same pending approval in the session restores expansion and both reading positions. On short terminals the plan appears alone. Toggle to the read-only rating and use **Esc** or the toggle to return. Resizing restores the requested layout and reading positions.

### Review checkpoint

**Review rework effort** below **Minimum review impact** offers Same, Adaptive and Always higher. First-time onboarding preselects Adaptive and preserves a configured choice on rerun. Skip leaves project settings alone. See [review repair rules](workflows.md#review-repair-effort).

**Reviewed by** identifies the Review request. **Rework with** describes the next Implement repair. The recommendation explains the original effort, policy and selected findings. A manual choice stays fixed while **Auto would use** follows the checklist.

In a Review checkpoint click the effort control or press **F** outside feedback. Use arrows and **Enter** to choose Auto or a model-supported level. **Esc** closes the picker. Auto updates as you check findings. A manual choice stays with the draft until a new review or restart. Empty reviews still need a note for Retry. The compact control shows **F** on narrow screens. Open the Implement execution folder to compare requested and confirmed effort.

In **Settings → General**, click **Minimum review impact** or select it and press Enter. Choose Low, Medium (default) or High with the arrow keys and Enter, or click an option. This edits the workspace project. New tasks use the target repository’s setting when launched or queued.

The Review dialog and completed-step preview show the verdict and saved minimum. Manual Review always pauses. Only findings at or above the minimum start checked. You can include optional findings in rework. The checklist shows the selection count. It lists `HIGH`, `MEDIUM`, then `LOW`, preserving reviewer order within each level.

- Use Up/Down to move the highlight and Space to toggle a finding, or click its checkbox. Page Up/Page Down and the mouse wheel scroll wrapped text. Drag to select text and use Ctrl+C to copy. Ctrl+A selects text for copying. Moving the highlight or toggling a finding clears the text selection.
- The buttons are **Continue**, **Rework**, and **Block**. **Rework** starts focused for a blocking review. Otherwise **Continue** starts focused. An empty review offers **Retry**. Left/Right moves button focus independently of the checklist. Enter activates the focused button.
- Press `R` or click **Rework** to open the optional feedback field. The title shows how many findings are selected. Press Enter to send the checked findings and your note to Implement. With no findings selected, enter a nonblank note.
- Esc hides the dialog. Choose **Resume** to restore the checklist, then **Rework** to continue editing your note. If the task is busy, the editor keeps your draft so you can retry with Enter. Unsubmitted drafts expire when the TUI restarts or a new Review arrives.
- **Continue** (`C` or `A`) accepts a passing review without a warning. For a blocking review it records a delivery warning with every qualifying finding, regardless of checkbox selection. **Block** (`S`) leaves the task blocked.

The same choices appear when automatic Review reaches its rework limit. The dashboard shows the new work, time, and cost under **Implement**. Click **Implement** for its latest output. The artifact browser keeps earlier attempts and reviews in their numbered folders.

Each new Review can report skipped findings again. [Workflow prompts](workflows.md#implementation-and-review-prompts) use the saved selection on retry and resume. Custom rework templates can omit findings or feedback. Review history is empty whenever any finding was unchecked.

## Backlog

Backlog is a filtered view of pending task records under `.forgra/tasks/`, with attachments under `.forgra/backlog/attachments/<task-id>/`. It is not a separate issue database.

Rows sort by creation time newest first. Starting an item reloads its record, applies the current target and workflow options, and prepares a detached launch under the same task ID. An existing graph and frozen prompts survive. After queueing, the row disappears and Forgra removes the temporary Backlog attachment directory. If enqueue fails, Forgra tries to return the task to Backlog.

Backlog detail tabs are durable and read-only. They restore only while the item exists; an already-open tab shows a missing-item message if the record later disappears.

Source-backed rows preserve original and sanitized labels. Deletion records the remote ID as ignored so sync does not re-import it. Starting copies generic tracker source into task metadata. Pressing `g` publishes a local item through the default tracker or returns an existing source link. See [concurrent Backlog changes](connectors.md#concurrent-changes).

## Repository views

Explorer excludes runtime/heavy directories such as `.git`, `.forgra`, `target`, and `node_modules`. Expanding and collapsing directories filters the repository projection without filesystem access. File tabs remain read-only.

In the Git panel, click **Generate Commit** or press `m` to focus the dashboard composer. A spinner and **Cancel** replace the prompt while generation runs. Click **Cancel** or press `Esc` with the composer focused to stop. Cancellation and failure leave the draft and attachments intact. Success replaces them with an editable `/git commit` command. Review it and press `Enter` to submit it to the queue. You can switch to chats, Ask sessions, or terminals while you wait. Their input stays available, and completion leaves focus where you moved it.

The Git panel groups staged, unstaged, untracked, renamed, deleted, and conflict state. Staging, unstaging, stash operations, and untracked deletion act directly on the current target; destructive untracked deletion uses `d` and requires a confirmation listing affected paths, while `x` never deletes untracked files. Conflicts remain visible but unsupported for diff action. Commit/amend/selected-path operations go through the queue.

Diff baselines are context-aware:

| State | Baseline -> result |
| --- | --- |
| Staged | `HEAD:path` -> index |
| Unstaged | Index when present, otherwise `HEAD:path` -> worktree |
| Untracked | Empty -> worktree |
| Deleted | Previous content -> empty |
| Renamed | Old path -> new path |
| History | First parent -> selected commit |

Git diff tabs are read-only review surfaces. They never stage, discard, edit, or otherwise mutate repository or filesystem state. Worktree, history, and transient agent-worktree diffs navigate only within the open file. Binary, oversized, unreadable, and conflicted files retain explicit non-interactive fallback messages.

Staged changes compare HEAD with the index. Unstaged changes compare the index with the worktree, falling back to HEAD only when the index entry is absent. New files and deletions use an empty side. Renames compare the original and destination paths. History stays pinned to the selected commit and its first parent, with an empty baseline for a root commit. Implementation checkpoints capture a labeled, in-memory snapshot against the task worktree HEAD after checking ownership. Closing a snapshot discards it.

Opening an untracked folder lists non-ignored files in a searchable picker. Type to filter, use Up and Down to select, then press Enter or click a file. Esc closes the picker.

Diffs load in the background. Revisiting or reopening a working copy comparison refreshes it. Ordinary project refreshes leave it in place. A failed refresh shows a warning above the previous preview. Switching branches discards obsolete working copy previews. A separate notice identifies which side lacks a final newline and summarizes line-ending conversions. Refresh requests during a load share one follow-up read. Resizing or switching layouts keeps the current source text in view on wrapped lines. The preview limit is 256 KiB per side.

The toolbar selects `Auto`, `Split`, or `Unified`, toggles unchanged-region folding, reports added/deleted line totals, and navigates the current file's hunks. Auto uses split when both code panes retain at least 40 columns after borders and gutters. A pinned Split preference temporarily renders Unified below 12 code columns per side without changing the saved preference. Split keeps synchronized baseline/result panes; Unified shows unchanged lines once and modified pairs as deletion then addition. Both layouts retain syntax and intraline highlighting, old/new line numbers, and a `-`/`+` semantic gutter.

Changed files open with the first change selected and three surrounding context lines visible. Maximal unchanged runs collapse only when at least four rows remain hidden; unchanged-only files remain fully visible. A placeholder exposes separate upper-20, expand-region, and lower-20 actions. Partial reveals survive refreshes with unchanged content. Expand shows all lines. Collapse resets partial reveals and folds unchanged regions.

| Diff key | Action |
| --- | --- |
| `Up` / `Down` | Select the previous/next logical row; wrapped continuations remain one selection. |
| `Page Up` / `Page Down` | Scroll one screen without moving selection. The wheel scrolls three screen rows, including wrapped continuations. |
| `r` | Refresh the current working copy comparison, keeping its original staging scope. |
| `Home` / `End` | Select the first/last displayed row. |
| `F7` / `Shift+F7` | Next/previous hunk, stopping at file boundaries. |
| `v` | Cycle Auto, Split, and Unified. |
| `c` | Collapse or expand unchanged regions. |
| `Left` / `Enter` / `Right` on a placeholder | Reveal the upper 20 rows, the entire region, or the lower 20 rows. |

Durable worktree and history tabs save `layout_mode`, `collapse_unchanged`, and cursor/viewport anchors based on old/new line numbers and unified-side identity in `.forgra/tui-state.json`. Restoration remaps stale anchors to the nearest surviving row and then falls back to the first change. An incompatible workspace-state file is ignored wholesale with a warning. Agent-worktree diff tabs remain transient.

## Charts contract

Opening Charts in any pane requests a background refresh. A cold view shows a loading message. Hiding all Charts panes keeps the cache and cancels the scan between files. An in-flight file operation or Git command can finish. A visible scan can publish its cache even if the Dashboard advanced during the scan. The next pass checks the newer snapshot. The next visible refresh compares task metadata, patch and artifact signatures once per task and reuses unchanged LOC entries. Filter changes and Ask replies can arrive during a scan and are reconciled against the latest in-memory state.

Charts includes only workflow tasks. Ask replies count under their owning task and step. Standalone chats stay outside Charts. The default rolling window is seven days by `TaskMetadata.created_at`; available windows are 24h, 7d, 30d, 90d, and all. Workflow and status filters include/exclude entire tasks. Harness and model filters select step contributions inside those tasks, so a task row may remain with zero matching cost/time/tokens. Empty multi-select sets mean All. All filters persist in `.forgra/tui-state.json`.

KPI totals include known cost, unknown-price usage, elapsed step time, token mix, changed LOC, cost per 1K changed LOC, project source LOC, unattributed cost, defect density, and code churn. Cached input and cache writes are categories within input; Token Mix splits ordinary input (`U`), written (`W`), and cached input (`C`), while the separate Cache writes KPI exposes write tokens without adding them to chart token totals. Provider limit dollar estimates are account/window scoped and deliberately ignore Charts filters.

### API-equivalent cost estimates

Dashboard, task details, Charts, and limit forecasts use the same offline USD estimator. It prices saved usage at the rates effective on the estimate date. A retired deployment can therefore change a saved task’s cost to unknown. Charts includes workflow tasks only. [Catalog audit and scheduled changes](model-pricing.md)

Codex costs use recorded [request usage](codex-workflow-harness.md#app-server-invariants), including updates saved before a turn completes. The selected model label and Speed chip alone cannot establish the actual charge.

For Antigravity workflow steps and standalone chats, Forgra saves live usage snapshots and reconciles each ACP prompt's final token counts, including steering and recovery prompts. A known Gemini or Claude model can price a turn aggregate. Saved turns that only identify the requested model use that model as an assumption. When the catalog covers only part of a turn, an attributable full USD amount from agy replaces the subtotal. A new session starts at zero, and resumed sessions use the change from a reliable saved or pre-prompt balance. Context occupancy and credits do not supply a USD price.  [ACP session usage update](https://agentclientprotocol.com/protocol/v1/schema#usageupdate)

For OpenCode workflow steps, Ask replies, and standalone chats, Forgra records per-turn parent prompt token counts, context occupancy, completed compaction IDs, and provider-reported USD balances from ACP usage updates. OpenCode reports only at prompt boundaries, so earlier live values remain unavailable without speculation. Positive provider-reported USD while a turn is open is a partial lower bound (`$0.03+`); only a confirmed terminal report displays an exact amount, and `$0.00` appears only for a completed turn with a confirmed final zero. OpenCode turns settle late usage for up to 500 ms after the final prompt response only when the terminal report is missing; other ACP providers keep their existing settlement behavior. Reported turn USD is carried once per Forgra turn, and resumed sessions use the change from a confirmed saved provider balance. Commit only a confirmed turn boundary to that baseline; an interrupted turn keeps any positive attributable amount as a partial lower bound and leaves the next baseline unconfirmed so later work is not attributed retroactively. Child-session records are not double counted. OpenCode has no bundled speculative price table, and its live path never consults Antigravity or direct-model rates even when display names overlap, so usage without provider-reported USD stays unknown (`$--`) instead of being estimated from text or model names. OpenCode contributes no live text estimate. Its Go allowances and Console budgets appear only when OpenCode's native usage-limits response reports them, as described under [Provider quotas](#provider-quotas). The last reported OpenCode context follows the active session and provider-qualified model identity across prompt, steering, recovery, and chat-turn boundaries and after restart; it is cleared for new or forked sessions, confirmed model changes, completed compactions, and incompatible state, and is never shown as completed-task history.

The owning TUI also estimates the cost of running Antigravity workflow steps from the moment it sends a prompt. Dashboard steps, task and subtask group totals, and execution folder details refresh every 500 ms. A value such as `≈$0.12` includes a text estimate. `≈<$0.01` means a positive estimate below one cent and `≈$0.12+` means some other usage remains unpriced. Live ACP usage registrations carry their provider identity, so Antigravity keeps its text/token estimates while OpenCode exposes only provider-reported partial or final USD without consulting bundled or direct rates. Closing the task tab or waiting for a live answer keeps the estimate active.

Forgra counts submitted prompts and tool results as input, and assistant text and tool arguments as output. Each direction rounds up to one token per four Unicode characters per prompt and model segment. Arguments sent with a permission request count once, even if agy repeats them in a tool update. Forgra tracks arguments and results separately so a model change between them can affect their prices. Images, hidden reasoning and transcript formatting do not count. The estimate can miss repeated context processing or include tool output that agy truncates.

Forgra uses the requested model until agy confirms a model. Complete token pricing takes precedence, followed by a positive USD charge attributable to the invocation. Otherwise Forgra estimates each missing count independently and respects reported zero token counts. A positive provider-reported USD value while the turn is open is a partial lower bound with a `+` suffix until a terminal report confirms an exact charge. An interim zero USD balance allows text estimation to continue. The cost can decrease as better information arrives.

Text estimates stay in memory and disappear when the invocation finishes, fails, stops or pauses for a later resume. Without enough reported usage the final cost can return to `$--`. Passive TUIs, standalone chats, Charts, forecasts and historical costs use reported usage only.

The estimator subtracts cache reads and writes from total input before pricing ordinary input. Thresholds use the entire request’s input count. With missing request boundaries it assumes short context. Unclassified writes use the short retention price when available. Antigravity uses Google API rates for identifiable Gemini models and Anthropic API rates for identifiable Claude models. Orchestrator and GPT-OSS require reported USD. Select an execution folder in the task’s Artifacts pane to see the step subtotal, price source, and assumptions. Antigravity chat turn rows also identify their price source. An explicitly free rate displays as `$0.00`, `~` marks an approximation, `+` marks a subtotal with unpriced usage, and `$--` means no priced amount is available.

Task LOC comes first from root `final.patch`, pairing added/deleted hunk lines as modified and counting surplus as added or deleted. Implementation `file_line_stats` is the fallback. Tasks without LOC remain visible; their known cost is unattributed. Cost per 1K LOC is `attributed known cost / filtered changed LOC * 1000`, not a rate over project source size.

Defect density counts one defect per task carrying exact case-insensitive label `bug` or `defect` in task labels or generic tracker original/sanitized labels. It respects time/workflow/status filters but ignores harness/model filters, then reports defects per 1,000 project source LOC with the raw count. Code churn is `(added + modified + deleted) * 100 / project source LOC` using filtered KPI LOC, not git history. Missing or zero source LOC yields `n/a`; zero changed LOC with known source LOC yields `0.00%`.

Project source LOC is counted once per TUI session using `git ls-files --cached --others --exclude-standard -z`, an extension allowlist, runtime/build-directory exclusions, and common lockfile exclusions. Binary/NUL and unreadable candidates are skipped; a failed git listing yields `n/a`.

The task-cost histogram uses positive known-cost filtered tasks only, reports excluded zero/unknown rows, and builds six linear rounded-up dollar buckets through the filtered maximum. Step cost/time groups by `step.id`, keeping plan/implement/review first when present; token bars also group by step ID. Task rows sort newest first.

## Onboarding and validation

On first launch and each time you choose **Settings → Rerun Onboarding**, the wizard enables every harness Doctor detects as available, regardless of saved preferences. The primary starts as the enabled harness with the best readiness—ready, then unknown, then attention—and ties keep Codex, then Antigravity, then OpenCode. Missing harnesses stay disabled.

Use **Tab** and **Shift+Tab** to move through Automation, Harnesses, Max active tasks, Minimum review impact and Review rework effort. Applying with OpenCode as primary uses `opencode-go/deepseek-v4.1-flash` for the OpenCode composer target and every role profile, resets role profiles each time (overwriting manual edits), and splits roles that shared a profile so each has a distinct profile. Efforts are `git`→`low`, `git_conflict_resolution`/`ask`/`plan`→`max`, Implement and Review High→`max`, Medium→`high`, and Low→`low`. Enabling OpenCode without making it primary does not change role profiles. Applying with OpenCode enabled records repository trust; choosing Full Access also records separate explicit Full Access profile trust.

The count and impact start at the current project values. Arrows adjust the count or cycle Low, Medium and High. **Space** restores automatic concurrency or Medium. Selecting a number fixes `tasks.max_active` in `.forgra/tui.json`, even when it equals today's default. Automatic mode omits the key so the limit follows available CPUs. Apply updates the live scheduler and `review.minimum_impact` in `.forgra/config.json`. Background automation keeps its own limit.

Press **Enter** or **N** for Project Tests and **Backspace** to return. Edits stay in the wizard through detection and failed tests. **Esc** cancels a command edit first, otherwise it discards drafts. Passive windows dismiss the wizard for this session without saving a marker. Saving requires workspace ownership. Existing version 1 completion markers remain valid.

Each opening checks Git and the launch directory in the background. Both steps warn if Git needs installing or adding to PATH (restart Forgra afterward), or if you need to open Forgra inside a usable repository. These warnings are advisory. While Git is pending or unusable, Forgra withholds a sole suggested `git status --short` from either detector and preserves existing workflow and delivery tests on Apply. Mixed lists and manual commands still run. Deliberately clearing the list clears both saved lists.

In the harness list, press **Space** to toggle a harness or **P** to make it primary. Disabling the primary promotes the next enabled harness. You need an enabled primary to continue.

The owner can apply or skip onboarding. Skip saves a completion marker and leaves the existing harness configuration unchanged. Apply saves the enabled harnesses, assigns the primary harness to the workflow roles and Ask, and updates workflow overrides and the current-branch push preference.

| Preset | Tool approvals | Step automation | Push after current-branch delivery |
| --- | --- | --- | --- |
| Manual | Ask the User | Manual | Off |
| Semi-auto (initial choice) | Auto (Native) | Inherit workflow defaults | On |
| Full Access | Full Access | Automatic | On |

The TUI composer applies the step automation preset to both public workflows. Manual adds a completion checkpoint to Ask. New CLI tasks use the shared role profiles but skip TUI step overrides, including automation and workflow test commands. [Delivery tests](worktrees.md#delivery-phases) apply to tasks from either launcher.

Semi-auto writes `provider_auto` to all ten role profiles. [Runtime restrictions](workflows.md#harness-and-runtime-resolution) still apply. Applying Full Access with Codex or OpenCode as primary also records repository trust for the configured role profiles; OpenCode additionally stores separate Full Access fingerprints. Review that choice carefully. Even with Full Access, Codex, Antigravity, and OpenCode can pause for interview answers. Antigravity and OpenCode sign-in instructions are in [First run](cli.md#first-run).

Set workflow commands under `workflow_overrides.plan_implement_review.tests.commands`. Unknown settings block saves.

The prompt editor and new snapshots use `callsite.task.tests_rework`, `tui.onboarding.test_command_repair`, `{{test_commands}}`, `{{tests_result}}` and `{{tests_rework_feedback}}`.

If another editor changes a prompt while you have a draft, autosave pauses until you reload with `l` or explicitly overwrite with `o`.

Onboarding uses the primary harness's normal defaults for the task role to suggest project test commands. Detection uses the Ask role and the one test-command repair attempt uses conflict resolution. Forgra runs the commands locally before saving them. If the test run fails, onboarding can ask for one revision and run the revised commands locally. Saved `plan`, `ask`, and `git_conflict_resolution` profiles do not affect these setup calls: when OpenCode is primary both roles use `opencode-go/deepseek-v4.1-flash` with `max` effort, Codex uses its normal catalog and role defaults (`xhigh` for both roles), and Antigravity uses its catalog defaults. Ordinary workflow runs continue to use saved role profiles.

If Cargo reports that `nextest` is missing during `cargo nextest run`, onboarding uses its one retry to verify the full list with `cargo test`. It saves the revised workflow and queue tests only if they all pass. For aliases or commands with extra options, onboarding keeps the list open for editing. To keep using nextest, run `cargo install cargo-nextest --locked` and verify `cargo nextest --version` before applying onboarding. Existing saved tests stay unchanged until you apply onboarding again.

Visual Studio C++ detection precedes .NET and can save the Developer Shell recipe. Rerunning onboarding preserves unrelated overrides and removes a stale project-environment recipe when no environment is detected. Ask uses the standalone default until its role is configured.

For TUI behavior changes, add focused tests and run `cargo test-tui` unless the scheduled full suite covers it. Follow the [validation rules](../AGENTS.md#validation) for broader changes. For latency investigations, begin with [Profiling](profiling.md). Render/input changes must keep action hitboxes limited to the visible glyph or text rather than trailing padding.

## Waiting for Git commit

Queued cards identify the blocking task. Open task output to see the waiting reason and owning workspaces. A background refresh reconsiders the queue after delivery. Waiting tasks leave capacity available for other checkouts and eligible recovery. In task output, press `s` and confirm to stop an idle blocker without outstanding delivery. Cancel pending delivery through the queue. Existing chats, terminals and standalone Git actions remain available.

## OpenCode chat controls

In Settings, select an OpenCode role and press **A** to choose a primary agent. In onboarding or Settings use **F7** to copy `opencode auth login` and **F6** to check again. Models appear as each provider responds. OpenCode probes selected and role models first. The live session verifies all explicit choices.

| Command | Action |
| --- | --- |
| `/agent` | Search writable primary agents. Ctrl+Enter accepts a typed, unverified ID. The default chat inherits Implement Medium. |
| `/provider name arguments` | Invoke a command advertised by the current OpenCode session, including names that conflict with local shortcuts. |
| `/attach` | Search workspace text in standalone chats or Ask follow-ups. Select a file to preview it, then press Enter to approve. Repeat to refresh or press Delete in the picker to remove it. |
| `/fork` | Open an independent conversation from an idle standalone chat. Both conversations share the same files. |

Attachments use immutable text snapshots. Select lines with **Ctrl+L** in the preview and enter a range such as `10-50`. Large files require a range. Each message accepts five UTF-8 files, up to 128 KiB each and 256 KiB combined. Ignored, sensitive, binary and escaping paths are excluded. Inspect the redacted preview before approving. Secret detection is best-effort. Queued messages and exact `/fresh` replay retain the approved text. Existing `@file` references are unchanged.

Full Access for another primary agent requires explicit authorization. **Ask User** is the default. **Cancel** keeps the draft. Local OpenCode permissions can allow actions without asking Forgra.

Use **Browse OpenCode Sessions** in the command palette to search sessions in this directory. Press Enter for an eligible preview or Ctrl+F to fork into Forgra. A session with additional or unknown directory grants is metadata-only. Forking requires restricted directory support and requests no additional roots. Expand **Forked from** to read the inherited transcript. The snapshot has no usage records.

ACP question and form dialogs show only the provider schema's real answers and, when the schema accepts a custom value, **Other**. Forgra does not add form-management rows such as **Skip**, **Cancel form**, **Submit**, **Edit**, **Decline**, or **Confirm selection**; a real choice with one of those names remains an ordinary answer. Every displayed field requires an answer even when the schema does not mark the property required. Single-select fields advance immediately after a choice or after Enter commits an **Other** value. Multi-select fields draw checkbox state from the current dialog: Space or a click toggles the highlighted real choice, Enter confirms the checked set, and **Other** commits the custom value together with the checked choices; a footer hint explains Space and Enter. There is no review page or confirmation row. The final valid field submits the form automatically. Validation failures stay on the field with guidance, and whole-form failures return to the offending property with earlier answers retained (or the first field for a root-level constraint). Esc only hides a pending question locally without sending a response; it remains answerable when reopened.

OpenCode choice questions use the field header as the dialog title and the field description as the body; the form message and counter/header/required line are omitted, and multi-question forms show `Question i of N`. Custom answers replace a single choice or supplement checked multiple choices. Forgra keeps writing the non-secret OpenCode draft after each completed field, and matching interrupted forms can restore those draft values; transient highlight and checkbox state are not persisted. Unsupported schemas retain the generic form behavior with the same schema-only choices and explicit **Other** row. Previously saved pending questions keep their recorded options unchanged, and saved or CLI protocol answers continue to decode accept, decline, cancel, and single-index form outcomes.

# TUI

Forgra's TUI is a restorable terminal workspace over the task runner, queue, repository views, Backlog, live harness sessions, and local processes. This page records persistence, scheduling, and interaction contracts rather than every control.

## Startup and restoration

Launch from the intended target checkout. Startup discovers the nearest git root; launching inside a retained task worktree creates a separate workspace namespace and therefore different `.forgra/` state.

Startup acquires the workspace owner lock, loads lightweight config and durable workspace state, and recovers interrupted task/queue ownership state before opening the shell. Task/dashboard, queue, connector, repository, Backlog, and audit data hydrate in background after the shell is visible. Model/limit refresh and Doctor also start in background, configured tracker sync is scheduled, and queued `tui-launch.json` manifests are restored when their projections arrive. Dashboard is always available.

| Restored from `.forgra/tui-state.json` | Deliberately transient |
| --- | --- |
| Side-panel visibility, auto-hide, active panel, width, and focus | Active-task output tabs |
| Explorer expansion/selection and Git status/history selection/scroll | Live Codex app-server tabs |
| Backlog selection/scroll and Charts filters | Claude Code, Antigravity, and opencode PTY tabs |
| Prompt history | Local `/terminal` process tabs |
| Core tabs; read-only file, Backlog detail, Git diff, and task detail tabs | Preview/render caches and collapsed paste markers |
| A pane tree pruned to durable tabs, including Markdown source/preview mode | In-memory app-server thread/session state |

Invalid or non-durable saved tabs are pruned. Unreferenced valid tabs attach to the first pane, and Dashboard is injected if missing. A Backlog detail tab restores only while its item still exists.

### In-memory projections

Rendering and ordinary input reducers consume memory only. They do not scan task directories, reopen harness audits, list queue files, reload connector config, inspect task metadata, or rebuild repository indexes. Explicit actions may start background I/O, and a durable mutation is completed before its domain is invalidated.

Task/dashboard, queue, connector-config, and repository-index domains publish immutable snapshots with runtime-only monotonic generations. Only a result for the current generation can publish. An invalidation that arrives during a load is coalesced into one follow-up refresh; overlapping workers are not started. A failed refresh keeps the last good snapshot and exposes a non-blocking warning. A later successful publication clears that warning. Before a domain's first publication, its surface shows a loading or empty-state presentation rather than falling back to synchronous disk reads.

Active task and queue projections reconcile external changes every 500 ms. Idle task, connector, project, and repository domains reconcile every 5 seconds. In-process writes invalidate immediately after persistence. These intervals are freshness bounds, not render timers: a redraw never performs reconciliation itself.

Each task projection is keyed by task-metadata and harness-audit signatures and the current pricing period. Every execution audit is loaded at most once for a matching generation, and total cost, per-step cost, and context-window compactions are derived in that pass. Dashboard cards and grid layouts are cached by projection generations, current in-memory runtime state, width, and icon mode. Elapsed and idle displays derive from timestamps already in memory. Dashboard animation ticks are scheduled only while a Dashboard pane is visible.

The repository projection owns one file index for the project for the TUI lifetime. Explorer expansion filters that index in memory, including a successfully completed empty index. Project/git mutations invalidate the index, and branch-switch file/diff follow-up reads publish as generation-tagged background deltas.

Persisted task-detail tabs build their Artifacts tree from recorded execution directories. Fileless executions are omitted; each remaining execution appears once in sequence order with canonical user-facing prompt, transcript, output, patch, and explicit diagnostic files. Raw logs, harness audits, questions, answers, and control records remain hidden, and separate step-metadata folders are not rendered.

Opening a running task selects its live transcript. Saved tasks select the latest existing execution's primary output, while Dashboard and Archived Tasks transcript actions open the latest existing execution transcript. There is no task-wide merged transcript replay.

Semantic transcript command events use a compact two-row presentation in saved previews, live task views, Codex sessions, and replay fallbacks. The first row shows a rotating running marker, a green success mark, or a red failure mark beside the command. A connected second row shows the represented output line count and the failure detail when applicable. Command output starts collapsed; use the existing keyboard fold action or click either command-summary row to expand it. Expanded output is indented beneath the summary. Copy and export actions continue to include the complete command output.

`.forgra/tui-owner.json` identifies the active workspace owner. If the owner lock is acquired while a prior owner file remains, startup writes a best-effort synthetic `tui_owner_lost` crash report before replacing it. Clean shutdown removes the owner file. Failure to write the synthetic report does not block startup.

Crash reports are redacted Markdown under `.forgra/crashes/`; process logs are under `.forgra/logs/`. Reports from the last seven days produce a non-blocking startup warning and appear in Doctor with explicit deletion actions. Ordinary startup, task cleanup, and owner replacement do not hide or delete them.

## Configuration boundaries

Keep the four configuration/state files separate:

| File | Authority |
| --- | --- |
| `.forgra/config.json` | Harness profiles, models/efforts, Codex service tier, approval and Codex sandbox policy, queue checks, worktree reuse, automation, and project environment setup. |
| `.forgra/prompts.json` | Project-scoped prompt overrides, versioned independently and written with the same crash-safe atomic persistence used by task artifacts. |
| `.forgra/tui.json` | User-facing TUI preferences, workflow overrides/delivery snapshots, scheduler settings, connectors, labels, Git behavior, and onboarding. |
| `.forgra/tui-state.json` | Runtime workspace restoration listed above. |

Contract-defining TUI defaults:

| Setting | Default and bounds |
| --- | --- |
| `tasks.max_active` | Omitted means available process parallelism (minimum fallback `1`); explicit values must be `1..=available_parallelism`. |
| `tasks.dashboard_max_age_hours` | `1`; valid `0..=168`; `0` disables automatic archiving. |
| `panes.max_auto_open` | `6`; valid `1..=12`. |
| `git.remote_push_after_task_delivery` | Omitted defaults to `true`. Set to `false` to keep current-branch deliveries local. An explicit `null` for this preference or the `git` section keeps push off. Malformed or unreadable Git settings also disable automatic push. |
| `labels` | Built-ins `bug=red`, `feature=green`, `refactor=blue`, `docs=cyan`, `tests=yellow`, `chore=gray`, `research=magenta`, `review=light_yellow`; explicit `[]` clears definitions. |

`.forgra/config.json` and `.forgra/tui.json` are recursively strict current-version schemas. Unknown top-level or nested fields produce ordinary parse errors. Loaders warn and use defaults; settings writes refuse to rewrite an invalid existing file.

In a fresh workspace, the workflow Git menu shows `Commit to: current branch`, `Push: on`, and `PR: off`. The queue pushes after successful delivery. Saved workflow choices override workspace defaults, and each workflow launch records its choices in the task.

General Settings exposes `git`, `git_conflict_resolution`, `ask`, `plan`, `implement`, and `review` role profiles with harness, model, effort, Speed, and supported approval pickers. Speed is shown only for Codex profiles and offers Inherit (Codex default), Standard, and Fast. Fast is disabled with a capability explanation for catalog-known unsupported models but remains selectable when capability is unknown. Editing Ask persists `roles.ask` and its profile through the same trust synchronization used by the other roles. An untrusted Codex Full Access selection is shown as ignored until explicitly reselected and trusted.

New Codex profiles use `gpt-6.2-astra` when the catalog lists it or has no models. If a populated catalog omits `gpt-6.2-astra`, the TUI uses its advertised default or, if none is marked, its first model. Saved profiles keep their model and effort selections, including explicit `gpt-6-astra` pins. Default role efforts are `xhigh` for Ask, Plan, Review, and conflict resolution, `high` for Implement, and `medium` for Git. Model-specific reasoning options, image input, and Fast availability follow catalog capabilities, including Astra `max` and `ultra` efforts when advertised.

The supported project environment recipe is `project_environment.setup.kind = "visual_studio_dev_shell"` on Windows, with installation/host/target architecture fields. It is resolved through Visual Studio tooling and injected into project-facing checks, harnesses, Codex app-server workers, and local terminals. Resolution failure warns and continues without injection. Internal git plumbing and queued `/git` commands do not receive it.

Connectors are canonical in [Connectors](connectors.md); worktree reuse and delivery are canonical in [Worktrees](worktrees.md); automation settings are canonical in [Automation](automation.md).

## Prompt catalog settings

Settings has `General | Prompts` subpages. A one-row navigation strip exposes both page tabs and, on Prompts, the List, Editor, and Inspector region tabs. Labels adapt from full names to abbreviations and then single letters without wrapping or clipping. The page tabs remain available when the prompt catalog cannot load. Prompts searches and categorizes registered workflow-step prompts plus task lifecycle, queue, context, transport, automation, and TUI utility prompts. The catalog is an always-expanded grouped list ordered for the user workflow: Workflows, Shared, Task lifecycle, Context, Transport, Queue, TUI, Automation, any unknown categories alphabetically, then Orphaned. Known prompts within those groups follow runtime phase order; other prompts follow title and stable ID. Each non-empty group has a non-selectable `Category (N)` header, while each prompt row retains its stable ID and call-site count without repeating the category. Compatible built-ins appear once as shared editable families under `Shared`; search still matches every member's stable ID, original title and category, description, and call site. Search omits groups without matches and header counts describe only the matching prompts. Badges distinguish Default, Modified, Drifted, Invalid/Fallback, Configured automation, Orphaned, risk-sensitive entries, and a separate Mixed state when family members currently use different effective templates. Wide terminals show the catalog, multiline editor, and inspector together; narrow terminals use `Tab` and `Shift+Tab` to focus one region. The inspector has its own Members, Variables, Preview, Default, and Info tab row and exposes family membership, supported variables, a member-specific deterministic preview, a default comparison, description, risk, and call sites.

Left-clicking a page or region tab navigates or focuses it; leaving Prompts still uses the dirty-draft guard. Clicking the search title starts search editing. A prompt row selects through the same guard as keyboard navigation, and double-clicking it also focuses the editor. Category headers are not selectable or collapsible; clicking one only focuses the list, and Up/Down navigation crosses group boundaries without stopping on headers. Clicking the editor places the caret at the nearest visible character, including on soft-wrapped or wide-Unicode text. Clicking an inspector tab switches mode. In Members, Up/Down or a member-row click selects the actual call site used for Preview; in a Mixed family it also loads that preserved member variant as the proposed shared draft after the abandonment guard. A variable row selects on one click and inserts its token into the editor on a double-click. Clicking a pane body focuses that region and, in a split workspace, activates that pane's Settings tab. Drag selection, hover, and right-click actions are not supported.

The wheel scrolls the region under the pointer without changing focus, prompt or variable selection, or the editor caret. The prompt list moves one logical prompt per notch while accounting for the one-line group headers and two-line prompt rows; the editor and inspector move three visual rows. Each inspector mode remembers its own offset until the selected prompt or catalog changes. Keyboard movement reveals an off-screen list or variable selection and editor caret after mouse scrolling. Keyboard shortcuts, autosave, validation, and keyboard-driven save/reset, conflict, and confirmation actions remain authoritative.

Templates use `{{name}}` for raw substitution, `{{#if name}}...{{/if}}` for nested conditional sections, and `\{{` for a literal opening delimiter. Values substituted into a template remain literal and are never evaluated again. Unknown variables, malformed or unmatched sections, loops, includes, expressions, environment expansion, and recursive evaluation are rejected. Call-site value bounds are applied before rendering and retain an explicit truncation marker.

Valid warning-free edits autosave after a short debounce; invalid syntax remains an unsaved draft. Autosave is disabled while a family is Mixed. `Ctrl+S` explicitly confirms promotion of the selected member variant to every family member even if the variant was not edited; warning acknowledgment and unification share one confirmation. Until the family is unified, reset, or explicitly abandoned, the same guard protects member changes, prompt changes, search, and leaving Settings. Missing recommended variables, an empty sample rendering, and security/protocol-sensitive edits require explicit Apply Anyway confirmation. Acknowledgment is tied to hashes of the template and warnings, so later content changes require acknowledgment again. Reset Current resets the whole selected family, Reset Category resets only families displayed in that category (so `Alt+R` on `Shared` resets the four shared families), and Reset All resets every non-configured family. External `prompts.json` changes to any active member require an explicit reload or overwrite decision; unrelated-family changes merge without discarding the local draft.

Overrides take precedence over compiled defaults. Invalid externally edited entries fall back independently while valid entries remain active, and unknown IDs remain visible as orphaned overrides. A stored `base_hash` that no longer matches the compiled default marks an active current-contract override Drifted until comparison or reset. Configured `automation.<rule_id>.action` entries have no compiled reset target and require canonical `{{name}}` syntax when loaded, edited, and saved in `.forgra/config.json`.

`.forgra/prompts.json` uses `version: 3`. Numeric versions below 3 are legacy: their customizations, orphan entries, and unknown fields are ignored, Settings shows a warning, and the first successful explicit or autosaved prompt edit/reset atomically replaces the whole file with a clean v3 document containing only that operation. No extra migration confirmation is required. Future versions, missing or non-numeric versions, malformed JSON, and structurally invalid documents load compiled defaults with a warning but remain write-blocked and byte-for-byte unchanged until repaired and reloaded. Ordinary valid v3 writes still preserve unrelated raw entries and fields.

Shared-family edits are stored under each production prompt ID, and stable IDs are used by runtime rendering, task metadata, and prompt snapshots. Differing member overrides are preserved as Mixed until explicit unification or reset. Overrides stay active when their compiled default changes and are marked Drifted. Retired prompt IDs, including `workflow.__subtask_planner.plan_subtasks`, have no active definition: saved v3 overrides remain visible but inert as orphan entries, while historical tasks can render them only from a persisted snapshot. Prompt Contract and task/queue prompt snapshots remain at version 2, so existing frozen snapshots keep their original prompts regardless of the override-file reset. Critical templates remain editable only after warning acknowledgment, and an override cannot remove definition-marked structural variables such as the semantic prompt, schema, or response markers.

## Scheduler

Composer, resume, Backlog, `/for-each`, audit, tracker auto-start, and restored launches prepare durable task records before execution. The task directory receives `tui-launch.json`; queued work can survive TUI restart.

`tasks.max_active` caps concurrently running workflow launches and the default in-memory launch window. Extra prepared tasks remain durable `Queued` records and hydrate in creation-time FIFO order as window space opens. `WaitingForDependencies` and other ineligible work do not bypass an older eligible launch.

Serial tasks are exclusive: a serial task starts only when no other task is active, and later tasks wait while it runs. `/for-each` items are non-serial by default; `--serial` makes the batch ordered/exclusive.

Before starting or resuming ordinary TUI workflow work, the scheduler uses cached provider limits plus global cost history and active reservations. If the candidate's upper cost band could exhaust an inferred remaining five-hour or weekly window, it remains queued behind a confirmation. Continue bypasses that warning for the pending start; cancel stops the queued task. CLI launches do not use this TUI forecast gate.

Closing an active-task tab detaches the view only. Stopping queued/running work remains explicit. Restored launches start only when dependency, serial, limit, and capacity gates allow.

Dashboard automatic archiving uses `TaskMetadata.updated_at`. Only completed, delivery-complete tasks age out: either a git commit/publication is recorded or the task has no patch requiring delivery. Patch-ready, undelivered completion stays on Dashboard regardless of age.

## Interaction safety

- Handle keyboard actions only for key-press events, never release or repeat events.
- File, diff, Backlog-detail, and task-detail views are read-only. Settings persists configuration, while Queue exposes confirm, retry, and cancel actions. Markdown opens in preview, persists source/preview mode per durable tab, and rebuilds width-aware preview caches transiently.
- Closing a live Codex session requires interruption confirmation. Closing an interactive PTY or local process requires kill confirmation. Shell focus/navigation shortcuts remain TUI-owned while ordinary main-focus keys go to the PTY.
- `/git` creates queue work; `/terminal` creates a user-controlled local process rooted at the current target and can mutate it directly. They do not share lifecycle or mutation semantics.
- Multi-line paste never submits automatically. Three or more physical lines render as one transient marker while preserving full prompt text; prompt history stores the expanded text.
- Visible live buffers are bounded while exact PTY/process bytes and Codex raw/semantic logs remain durable under `.forgra/interactive/`, `.forgra/terminal/`, and `.forgra/codex-sessions/`.

Open **Harness Limits** from the footer or command palette. When the OpenAI weekly allowance has 5% or less remaining, **Use banked reset** becomes available if Forgra can identify the first eligible credit to expire. A credit without an expiry comes last. Click the button or press Enter to review the weekly allowance and expiry. Click **Confirm**, or press Tab from **Cancel** and then Enter, to spend one credit. Esc cancels. Forgra rechecks the selection before spending and shows the provider’s outcome while refreshing the balance.

## Composer workflows

Workflow mode launches registered workflow graphs; interactive mode opens Codex app-server or supported harness PTY sessions. Workflow selectors and skill commands are generated from the registry and discovered skill roots.

Press `Ctrl+V` in the prompt to attach an image from the clipboard or paste text when the clipboard has no image. Attached PNGs appear directly above the prompt. A draft can hold up to five images of up to 20 MiB each. With an empty prompt, press `Backspace` to remove the newest image or `Enter` to submit the images alone. If a selected model advertises inputs that exclude images, Forgra identifies it and keeps the draft so you can switch models and submit again. Models with unknown capabilities can receive the submission.

If Windows Terminal handles `Ctrl+V` itself, open its Settings, choose **Open JSON file**, and replace the existing `ctrl+v` entry in `keybindings` with `{ "keys": "ctrl+v", "id": null }`. Save the file. This terminal-wide user setting forwards the keystroke to the application in every Windows Terminal profile. To check it, copy a screenshot and press `Ctrl+V` in the Forgra prompt. The attachment row should show `image-1.png` for the first image. [Microsoft’s guide to unbinding keys](https://learn.microsoft.com/en-us/windows/terminal/customize-settings/actions#unbind-keys-disable-keybindings)

Codex workflow steps and interactive composer targets expose a Speed chip with Profile default, Codex default, Standard, and Fast. Non-Codex targets omit it. User-driven harness or model changes clear a Codex-only value or reset known-unsupported Fast to the appropriate default; loading a catalog does not rewrite persisted choices. Chips continue to show configured values, while task and interactive-session details separately show requested and app-server-effective tiers, using unknown when telemetry is absent.

| Surface | Durable behavior |
| --- | --- |
| Normal workflow prompt | Prepares the selected workflow with the current target and captured node/delivery overrides. |
| `/backlog [prompt]` | Reveals Backlog or stores a pending item for the selected workflow; leading dependency flags are persisted. |
| `/serial` | Prepares the selected workflow with `serial = true`. |
| `/git` | Enqueues target-repository git work. |
| `/terminal` | Opens a local shell process tab. |
| `/for-each` | Requires one item source and a `--do` template containing `{{item}}`. The shared renderer also provides one-based `{{item_number}}`, `{{item_count}}`, and `{{source_prompt}}`. Literal items prepare directly; `--from-prompt` first runs `__for_each_items`. Items are parallel by default; `--serial` orders them. The warning threshold defaults to 50 and confirmation does not truncate. |
| `/audit-codebase` | Runs module extraction, then independent normal `ask` inventory/audit tasks plus a required structured summary. Default module cap is 6; generated counts over 100 require confirmation unless explicitly accepted. Deep mode inserts required prompt-refinement dependencies: each refiner writes execution `output.json`, each paired audit consumes that output, and the summary resolves each child task's latest execution `output.md`. Findings may remain in a dialog or best-effort create Backlog/queued fixes; optional severity filtering is applied to summary findings, not child prompts. |
| `/suggest-features` | Runs `__suggest_features`, normalizes and ranks up to 10 suggestions, and lets selected results become pending Backlog items without closing the result modal. |

Launch manifests capture the selected workflow and relevant `TaskOptions` so restored hidden extractors retain their original follow-up behavior. Hidden helper tasks stay detached; their user-facing result is the fanout or result dialog, not a generic task-result tab. Historical manifests may contain the retired `subtask_planner` field; deserialization ignores it, and restored or completed planner tasks open no review and create no group.

Each workflow step title opens a menu for controls that do not fit in the compact diagram. Codex and Antigravity harness steps, including harness-backed Git steps, include an `Approval` selector with `Ask the User`, `Auto`, and `Full Access`. The selection is stored immediately in `.forgra/tui.json` as `workflow_overrides.<workflow_id>.<step_id>.approval_policy` (`ask_user`, `auto`, or `full_access`) and is captured in launched task options. Codex-to-Antigravity switches preserve an explicit selection; switching that step to Claude or opencode clears it.

Feature and audit results use expandable cards: the selected visible card expands and stays in view while other cards retain compact rank/disposition, title, and badges. Their filters preserve selection by stable item key where possible. Feature results can switch between sourced and all items, and audit results between actionable and all. Review results instead show every visible finding fully expanded and switch between must-fix and all without selecting findings. Confirmed batch actions apply only to visible eligible cards and retain idempotent action markers. Audit gaps are evidence-only cards and never expose actions. Blocking reviews default to Rework; Continue immediately persists the blocking override and resumes, and the durable override warning follows the task into queue delivery.

## Backlog

Backlog is a filtered view of pending task records under `.forgra/tasks/`, with attachments under `.forgra/backlog/attachments/<task-id>/`. It is not a separate issue database.

Rows sort by creation time newest first. Starting an item resolves current target/options, copies retained images, prepares a detached scheduler launch, and removes the Backlog record and attachment directory only after queueing succeeds.

Backlog detail tabs are durable and read-only. They restore only while the item exists; an already-open tab shows a missing-item message if the record later disappears.

Source-backed rows preserve original and sanitized labels. Deletion records the remote ID as ignored so sync does not re-import it. Starting copies generic tracker source into task metadata. Pressing `g` publishes a local item through the default tracker or returns an existing source link. See [Connectors](connectors.md).

## Repository views

Explorer excludes runtime/heavy directories such as `.git`, `.forgra`, `target`, and `node_modules`. Expanding and collapsing directories filters the repository projection without filesystem access. File tabs remain read-only.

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

The toolbar selects `Auto`, `Split`, or `Unified`, toggles unchanged-region folding, reports added/deleted line totals, and navigates the current file's hunks. Auto uses split when both code panes retain at least 40 columns after borders and gutters. A pinned Split preference temporarily renders Unified below 12 code columns per side without changing the saved preference. Split keeps synchronized baseline/result panes; Unified shows unchanged lines once and modified pairs as deletion then addition. Both layouts retain syntax and intraline highlighting, old/new line numbers, and a `-`/`+` semantic gutter. The one-column full-file rail maps source rows independently of wrapping and folds; hunk markers jump to changes, while other rail clicks select the corresponding visible row or folded placeholder.

Changed files open with the first change selected and three surrounding context lines visible. Maximal unchanged runs collapse only when at least four rows remain hidden; unchanged-only files remain fully visible. A placeholder exposes separate upper-20, expand-region, and lower-20 actions. Partial reveals are transient, Collapse All clears them, Expand All disables folding, and reloads recompute folds without persisting reveal ranges.

| Diff key | Action |
| --- | --- |
| `Up` / `Down` | Select the previous/next logical row; wrapped continuations remain one selection. |
| `Page Up` / `Page Down` | Move selection by one viewport. |
| `Home` / `End` | Select the first/last displayed row. |
| `F7` / `Shift+F7` | Next/previous hunk, stopping at file boundaries. |
| `v` | Cycle Auto, Split, and Unified. |
| `c` | Collapse or expand unchanged regions. |
| `Left` / `Enter` / `Right` on a placeholder | Reveal the upper 20 rows, the entire region, or the lower 20 rows. |

Durable worktree and history tabs save `layout_mode`, `collapse_unchanged`, and cursor/viewport anchors based on old/new line numbers and unified-side identity in `.forgra/tui-state.json`. Restoration remaps stale anchors to the nearest surviving row and then falls back to the first change. An incompatible workspace-state file is ignored wholesale with a warning. Agent-worktree diff tabs remain transient.

## Charts contract

Charts includes only workflow tasks. The default rolling window is seven days by `TaskMetadata.created_at`; available windows are 24h, 7d, 30d, 90d, and all. Workflow and status filters include/exclude entire tasks. Harness and model filters select step contributions inside those tasks, so a task row may remain with zero matching cost/time/tokens. Empty multi-select sets mean All. All filters persist in `.forgra/tui-state.json`.

KPI totals include known cost, unknown-price usage, elapsed step time, token mix, changed LOC, cost per 1K changed LOC, project source LOC, unattributed cost, defect density, and code churn. Cached input and cache writes are categories within input; Token Mix splits ordinary input (`U`), written (`W`), and cached input (`C`), while the separate Cache writes KPI exposes write tokens without adding them to chart token totals. Provider limit dollar estimates are account/window scoped and deliberately ignore Charts filters.

### API-equivalent cost estimates

Dashboard, task details, interactive sessions, Charts, and limit forecasts price recorded usage in USD at the rates effective on the **estimate date**. Saved tasks use the same offline catalog as new tasks. Direct OpenAI and opencode Zen have separate prices. For example, one million ordinary GPT-5.1 input tokens cost $1.25 through OpenAI and $1.07 through Zen.

Forgra matches exact model and snapshot IDs first. GPT-4o input/output rates per million tokens are $5/$15 for the May 13, 2024 snapshot and $2.50/$10 for the August 6 snapshot. An undocumented date on a known family uses its family rate and marks the estimate approximate. An unknown family stays unpriced. [OpenAI’s snapshot pricing comparison](https://openai.com/index/introducing-structured-outputs-in-the-api/)

**Request pricing.** Forgra applies the model’s published Standard, Fast (including `priority`), Flex, Batch, or Ultrafast rate to each request. GPT-5.5 Standard and Fast input cost $5 and $12.50 per million tokens respectively for requests of up to 272,000 input tokens. Where OpenAI publishes a long-context price, it applies to the entire request above that threshold. A known tier or context size with no published rate stays unpriced. [OpenAI Fast-mode pricing](https://openai.com/api-fast-mode/)

**Incomplete records.** Forgra counts ordinary input, cached reads, cache writes, and output separately. It subtracts reads and writes from total input before pricing ordinary input. Positive write counts without a retention duration use the published 30-minute default when the 12-hour price differs. Missing write counts use zero. Missing request boundaries use short-context rates. If the tier cannot be resolved from recorded settings, Forgra assumes Standard. Task details list these assumptions. `~$` marks an approximate estimate, `+` marks a priced subtotal with additional unpriced usage, and `$--` means no priced amount is available. [OpenAI prompt caching](https://developers.openai.com/api/docs/guides/prompt-caching.md)

**Scheduled changes.** GPT-6.2 Astra and Sol Ultrafast move from 3× to 6× Standard at midnight Pacific on March 1, 2027. With no published successor, Forgra keeps GPT-5.6 Sol’s last verified rate and marks it approximate after November 30, 2026. It applies the same rule after December 31 to GPT-6 Rosalind and the two Astra Law configurations, whose promotional prices are confirmed at least through that date. These boundaries use Pacific dates. The running TUI reprices cached Dashboard and Charts data on its next task refresh. A cached Codex limit forecast uses current rates for usage recorded within the original observation window. If that usage is unavailable, the forecast expires. [GPT-5.6 Sol](https://developers.openai.com/api/docs/models/gpt-5.6-sol.md) · [OpenAI pricing tables](https://developers.openai.com/api/docs/pricing.md)

**Catalog coverage.** Rates and snapshot IDs were verified on **November 21, 2026** against the pricing tables, individual model pages, and deprecation notices. Retired text models retain their last published inference rates. The catalog covers GPT, Codex, o-series, legacy completions, and specialized text models including search, computer use, deep research, Cyber, Law, and Rosalind. Fine-tuned deployments use a separate inference rate when a rate is verified for that fine-tuned base. OpenAI published fine-tuned Babbage-002 and Davinci-002 inference at $1.60 and $12 per million tokens respectively. First-generation Davinci and GPT-4.1 nano fine-tunes remain unpriced because their historical inference unit or rate could not be verified. [OpenAI fine-tuning pricing announcement](https://openai.com/index/gpt-3-5-turbo-fine-tuning-and-api-updates/) · [Bundled catalog](../src/tui/task_cost/openai/catalog.rs) · [OpenAI model inventory](https://developers.openai.com/api/docs/models/all.md) · [OpenAI deprecations](https://developers.openai.com/api/docs/deprecations.md)

The open-weight GPT-OSS models, GPT-5.4 Cyber, the Codex Spark research preview, legacy Codex (`code-davinci-*` and `code-cushman-*`), and the retired Edits models have no verified direct per-token rate in these sources. Media, transcription, embedding, and moderation endpoints use different billing units or require modality counts absent from task usage. Capacity purchases (Scale), subscription charges, tools, background completion-window discounts, and account or regional adjustments fall outside the text-token estimate.

Task LOC comes first from root `final.patch`, pairing added/deleted hunk lines as modified and counting surplus as added or deleted. Implementation `file_line_stats` is the fallback. Tasks without LOC remain visible; their known cost is unattributed. Cost per 1K LOC is `attributed known cost / filtered changed LOC * 1000`, not a rate over project source size.

Defect density counts one defect per task carrying exact case-insensitive label `bug` or `defect` in task labels or generic tracker original/sanitized labels. It respects time/workflow/status filters but ignores harness/model filters, then reports defects per 1,000 project source LOC with the raw count. Code churn is `(added + modified + deleted) * 100 / project source LOC` using filtered KPI LOC, not git history. Missing or zero source LOC yields `n/a`; zero changed LOC with known source LOC yields `0.00%`.

Project source LOC is counted once per TUI session using `git ls-files --cached --others --exclude-standard -z`, an extension allowlist, runtime/build-directory exclusions, and common lockfile exclusions. Binary/NUL and unreadable candidates are skipped; a failed git listing yields `n/a`.

The task-cost histogram uses positive known-cost filtered tasks only, reports excluded zero/unknown rows, and builds six linear rounded-up dollar buckets through the filtered maximum. Step cost/time groups by `step.id`, keeping plan/implement/review first when present; token bars also group by step ID. Task rows sort newest first.

## Onboarding and validation

First-use onboarding detects harness availability and project check commands, sets the approval policy for the chosen preset, writes profiles for every configurable role including the dedicated Ask role, verifies checks before saving, and may use the configured Plan profile once to replace a failed detected check set. Semi-auto and Auto enable automatic push after delivery. Manual keeps current-branch commits local. Visual Studio C++ detection precedes .NET and can save the Developer Shell recipe. Rerunning onboarding preserves unrelated overrides and removes a stale project-environment recipe when no environment is detected. Merely loading an existing repository configuration does not add `roles.ask`, rewrite the file, or migrate persisted legacy Ask graphs; new Ask launches use the standalone default until the role is configured.

For TUI behavior changes, add focused tests and run the risk-based probe from [AGENTS.md](../AGENTS.md). For latency investigations, begin with [Profiling](profiling.md). Render/input changes must keep action hitboxes limited to the visible glyph or text rather than trailing padding.

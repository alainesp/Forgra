# Forgra Maintainer Guide

Forgra is a Rust CLI and terminal workspace for source-first, typed, resumable workflows across Codex, Antigravity, OpenCode, Copilot, Muse Code, and Claude Code. This file is the repository entrypoint; topic guides own detailed behavior.

## Architecture

These boundaries apply across the repository:

- Workflows are compiled Rust modules registered in the built-in registry, not user-authored graph configuration.
- Workflow handoffs are schema-validated JSON or non-empty Markdown artifacts.
- Every workflow task requires a git target and executes in one isolated task worktree, including read-only tasks.
- The task runner captures mutating results as patches and enqueues normal delivery; it does not mutate the target checkout.
- Normal task delivery and branch or pull-request publication use the queue safety path. Explicit TUI Git actions and target-rooted terminal sessions may also change the checkout; untracked-file deletion requires confirmation, while terminal commands remain user-directed.
- Runtime task data, worktrees, queue state, connector state, automation state, crash reports, and TUI state stay under `.forgra/` and are excluded through `.git/info/exclude`. Portable preferences go to [global defaults](docs/tui.md#global-defaults) in `~/.forgra/defaults.json`. The user-wide Muse allowance cache is `~/.forgra/muse-usage.json`. Only the owning TUI seeds missing project files.

Use the canonical guide for detail:

| Topic | Canonical guide |
| --- | --- |
| Capabilities and documentation map | [Features](docs/features.md) |
| First run, commands and side effects | [CLI](docs/cli.md#first-run) |
| Graphs, execution, artifacts, dependencies, and recovery | [Workflows](docs/workflows.md) |
| Isolation, replay, patch capture, delivery, and cleanup | [Worktrees](docs/worktrees.md) |
| Workspace state, scheduler, interaction, Backlog, and Charts | [TUI](docs/tui.md) |
| Usage, estimates and pricing gaps | [Model pricing](docs/model-pricing.md) |
| GitHub, Linear, Jira, tracker state, and GitHub publication | [Connectors](docs/connectors.md) |
| Non-interactive triggers, state, locks, and queue draining | [Automation](docs/automation.md) |
| Codex app-server maintenance | [Codex workflow harness](docs/codex-workflow-harness.md) |
| Copilot ACP, launch checks and qualification | [Copilot compatibility](docs/copilot.md) |
| Muse Code MSP, permissions, and recovery | [Muse Code compatibility](docs/muse.md) |
| Behavior-aware simplification | [Simplification](docs/simplify.md) |
| Windows TUI performance investigation | [Profiling](docs/profiling.md) |
| Third-party attribution and dependency compliance | [Third-party licensing](docs/licensing.md) |

## Ownership map

Use these entrypoints to find the owner of a change.

| Subsystem | Source entrypoints |
| --- | --- |
| Binary and command surface | `src/main.rs`, `src/cli.rs`, `src/commands.rs` |
| Harness and runtime configuration | `src/harness_config.rs`, `src/harness_catalog.rs`, `src/runtime_config.rs`, `src/project_environment.rs` |
| Runtime configuration for the shared `.forgra/tui.json` document | `src/runtime_config/tui_document.rs` owns its schema, validation, and persistence. |
| Portable preferences and Project Tests | `src/runtime_config/defaults.rs`, `src/tui/onboarding.rs`, `src/tui/tests/global_defaults.rs` |
| Checkout admission and Why diagnostics | `src/checkout_gate.rs`, `src/task_dependencies.rs`, `src/diagnostic.rs` |
| Workflow types and built-ins | `src/workflows/types.rs`, `src/workflows/types/`, `src/workflows/` |
| Prompt catalog and structured output | `src/prompt_catalog.rs`, `src/structured_output.rs` |
| Registry and skills | `src/registry.rs`, `src/skills.rs` |
| Task execution and durable options | `src/task_runner.rs`, `src/task_runner/types.rs`, `src/task_options.rs`, `src/task_dependencies.rs` |
| User questions and launch manifests | `src/user_questions.rs`, `src/launch_manifest.rs` |
| Test and review rework | `src/task_tests.rs` owns test-failure recovery and the queue calls it directly. `src/task_runner.rs` owns review rework. Both use `src/artifacts/rework.rs` through the artifacts facade to reset the implementation step and its descendants. |
| Artifacts and delivery state | `src/artifacts.rs`, `src/artifacts/records.rs` for numbered histories, `src/artifacts/store.rs` for execution paths and handoffs, `src/task_delivery.rs`. `src/task_runner/blocked_worktree.rs` coordinates capture and restore through `src/git/recovery.rs`. |
| UI preview store and types | `src/ui_preview_store.rs` owns isolated `before/`/`after/` worktree preparation, image ingestion, cache lookup, and bounded retention under `.forgra/ui-previews/`; `src/ui_preview_types.rs` defines the `tui.ui_preview` structured-output contract. |
| UI preview TUI | `src/tui/ui_preview.rs` owns the standalone background preview job, the `/preview-ui-changes` picker, and the `UiPreview` master-detail tab. |
| Plan Visual Summary | `src/plan_visual_store.rs` owns isolated `./plan.md` + `./images/` workspace preparation/cleanup, strict Markdown image ingestion, cache lookup, and bounded retention under `.forgra/plan-visuals/`; `src/plan_visual_runner.rs` runs standalone background jobs reusing `HarnessRole::UiPreview` with `tui.plan_visual_summary`; `src/tui/plan_visual.rs` owns the TUI controller, in-memory cache, cancellation, and startup stale-workspace sweep. |
| Question Explain visuals | `src/explain_visual_store.rs` owns isolated `./question.json` + `./images/` workspace preparation/cleanup, strict single-diagram PNG ingestion, cross-restart disk cache lookup, and bounded retention (20 entries) under `.forgra/explain-visuals/`; `src/tui/explain.rs` owns the Question Explain controller, progress updates, transcript recording, and startup stale-workspace sweep. |
| Git isolation and queue delivery | `src/git.rs` exposes the working-directory mapping in `src/git/task_cwd.rs` for both task execution and queue rehearsals. `src/git/context.rs` owns `RepoContext`, `VerifiedRepoHandle`, `GitInvocationIntent`, and batched `cat-file`/diff helpers. `src/queue.rs` owns delivery. |
| Trackers and GitHub code hosting | `src/connectors.rs`, `src/connectors/`, `src/github.rs` |
| Automation operator and trigger placeholders | `src/automation.rs` exposes the operator. `src/automation/operator.rs` drives cycles and `src/automation/launch.rs` checks new and recovered launches. `src/automation/types.rs` defines the trigger placeholders used by the prompt catalog. |
| Harness adapter facade | `src/harness_adapters.rs`, `src/harness_adapters/types/` |
| Codex app-server path | `src/harness_adapters/codex_app.rs`, `src/codex_app_server.rs`, `src/codex_process_pool.rs`, `src/codex_semantic.rs` |
| Interactive Codex sessions | `src/tui/codex_session.rs` runs turns. `src/tui/interactive_sessions.rs` persists session and turn records and restores them on startup. |
| Codex effort | `src/codex_app_server/effort.rs` sets turn parameters and evaluates turn-specific evidence. |
| Ask and chat input | `src/tui/ask_chat.rs` binds continuations to answer executions. `src/tui/composer.rs` owns drafts and `src/tui/codex_session/steering.rs` handles corrections and recovery. |
| Interactive plan handoffs | `src/tui/shell/proposal.rs` selects the destination. `src/tui/interactive_sessions.rs` captures the source and `src/task_runner.rs` prepares the imported Plan. |
| OpenCode sessions and permissions | `src/tui/opencode.rs`, `src/acp/opencode.rs`, `src/acp/dialog/opencode.rs`, `src/acp/chat_host.rs`, `src/tui/codex_session/acp_chat_host.rs` (persistent OpenCode chat hosts) |
| Agent progress | `src/agent_progress.rs`, `src/tui/shell/progress.rs`, `src/tui/dashboard.rs` |
| Per-request Codex usage | `src/harness_adapters/codex_app/usage.rs` captures usage. `src/artifacts/metadata.rs` defines the durable request record. |
| Claude Code | `src/claude.rs` hosts the embedded worker, permission helper and CLI checks. `src/acp/claude.rs` owns scopes and model confirmation. See [Claude Code](docs/cli.md#claude-code). |
| ACP (Antigravity, OpenCode, Claude Code and Copilot) | `src/acp.rs` owns the shared connection. `src/acp/provider.rs` owns provider launch specs and OpenCode read-only config. `src/acp/dialog.rs` handles provider requests, `src/harness_adapters/acp_workflow.rs` handles workflow recovery, `src/harness_adapters/acp_workflow/plan.rs` owns Plan interviews, and `src/tui/codex_session/acp_chat.rs` runs native chats. `src/acp/antigravity_compaction.rs` owns the local transcript compaction fallback. |
| Harness routing and shared adapter helpers | `src/harness_adapters/routing.rs`, `src/harness_adapters/common.rs` |
| Copilot | `src/acp/copilot.rs` owns launch specs, discovery, configuration and accounting. Workflows and chat use the shared ACP driver. |
| Muse Code diagnostics | `src/muse.rs` owns the native MSP discovery probe. See [baseline and limitations](docs/muse.md) before changing the accepted contract. |
| Muse policy and workflow adapter | `src/muse/policy.rs` owns Muse posture resolution. `src/harness_adapters/muse_workflow.rs` adapts workflow steps; `src/muse/` owns transport, dialogs, runs, recovery, and usage. |
| Muse interactive chats | `src/tui/codex_session/muse_chat.rs` launches native chats and Ask continuations. `src/muse/host.rs`, `src/muse/chat_worker.rs`, and `src/muse/chat_record.rs` own persistent Muse chat hosts and background reconciliation. |
| TUI application and scheduler | `src/tui/app.rs`, `src/tui/mod.rs`, `src/tui/owner.rs`, `src/tui/scheduler.rs`, `src/tui/active_task.rs` |
| Background reads and writes | `src/tui/projections.rs` owns generation checks and snapshots. `src/tui/runtime.rs` services refreshes and drains the `src/tui/workspace_state.rs` writer at shutdown. |
| Repaint and input checks | `src/tui/shell/render.rs`, `src/tui/shell/input.rs`, `src/tui/guarded_fs.rs`, `src/tui/tests.rs` |
| Task output and transcript previews | `src/tui/tasks.rs`, `src/tui/tasks/output_entries.rs`, `src/tui/tasks/output_preview.rs`, `src/tui/tasks/transcript_reader.rs`, `src/tui/tasks/transcript_replay.rs` |
| Syntax highlighting | `src/tui/syntax.rs` is shared by File tabs, Git diff tabs, Markdown code blocks, and Task output previews. |
| TUI state and surfaces | `src/tui/config.rs`, `src/tui/state.rs`, `src/tui/workspace_state.rs`, `src/tui/composer.rs`, `src/tui/panes.rs`, `src/tui/tabs.rs` |
| Provider check health | `src/tui/provider_health.rs` owns per-provider model-discovery availability history, evidence seeding, warning projection, and notice transitions; legacy `usage` keys remain loadable as inert data. Catalog owners emit structured outcomes. |
| Usage and pricing | `src/acp/live_usage.rs`, `src/acp/usage.rs`, `src/tui/task_cost.rs`, `src/tui/task_cost/`, including `src/tui/task_cost/opencode.rs`. See [live estimates](docs/tui.md#api-equivalent-cost-estimates). |
| Model labels and quotas | `src/tui/model_labels.rs`, `src/rate_limits.rs`, `src/antigravity_limits.rs`, `src/opencode_limits.rs`, `src/tui/harness_limits/opencode.rs`, `src/tui/harness_limits.rs`, `src/tui/harness_limits/antigravity.rs`, `src/tui/limit_forecast.rs`, `src/tui/usage_limit_estimates.rs`, `src/tui/harness_limits/claude.rs`, `src/tui/harness_limits/relevance.rs` (live-demand footer relevance) |
| Terminal input and redraw | `src/tui/terminal.rs`, `src/tui/shell/input.rs`, `src/tui/clipboard.rs`, `src/tui/runtime/redraw_recovery.rs` |
| Crash reporting and diagnostics | `src/crash.rs`, `src/crash/`, `src/doctor.rs`, `src/command_display.rs`, `src/labels.rs` |
| Process, HTTP, redaction, and path safety | `src/bounded_process.rs`, `src/bounded_http.rs`, `src/log_redaction.rs`, `src/path_containment.rs` |
| Workflow live steering | `src/workflow_steering.rs`, `src/tui/composer/steering.rs` |
| Plan difficulty, subtasks, refactor & review effort | `src/artifacts/difficulty.rs`, `src/task_runner/difficulty.rs`, `src/task_runner/plan_models.rs`, `src/task_runner/plan_subtasks.rs`, `src/task_runner/refactor.rs`, `src/task_runner/review_effort.rs` |
| Fix investigations & Explain | `src/task_runner/fix.rs`, `src/task_runner/fix/repair.rs`, `src/tui/fix.rs`, `src/tui/explain.rs` |
| Repository views, Backlog, Charts & Project picker | `src/tui/explorer.rs`, `src/tui/git_panel.rs`, `src/tui/diff_view.rs`, `src/tui/backlog.rs`, `src/tui/charts.rs`, `src/tui/project_picker.rs`, `src/runtime_config/projects.rs` |
| TUI themes, Markdown & assistant images | `src/tui/config.rs`, `src/tui/markdown.rs`, `src/tui/model_images.rs`, `src/tui/image_history.rs`, `src/tui/shell/settings.rs` |

## Repository-wide rules

For `plan_implement_review`, keep the stored graph frozen. Use the runtime graph for execution and the exact step ID for usage, artifacts and history. The shared rework transition inserts a numbered step and resets downstream steps in one metadata write.

- Classification is an independent read-only role and an auxiliary request of the exact Plan execution. Missing `classification`, `explain`, `ui_preview`, and `labeling` mappings are copied once in memory on load from their source roles (`plan`, `ask`, `implement_medium`, and `classification`) and persisted independently on the next role write or global defaults export, with no `(Follow ...)` UI or `Follow Ask` option; reading `.forgra/config.json` remains read-only and editing a source role never mutates a copied role. Never give Classification write-related permissions, skills, images, or Plan step overrides. Manual Plan approval precedes any eligible Replan, including imported proposals. Repository `classification.enabled` (default `true`) is frozen as `plan_classification_enabled` at preparation; when disabled, skip classification, route automatic Implement/Review and Replan/Refactor through the `9–10` fallback (`7–8` on legacy tasks), and do not run Plan subtasks.
- Only the owning TUI can start ordered Plan subtasks. Manual Plan retains explicit splitting at any threshold. Auto Plan splits before any eligible parent Replan (including Manual) when the original Plan already has a valid numeric assessment meeting the frozen subtask threshold and a complete ordered split of at least two outcomes. Never trigger Classification for this threshold alone. Before publication, a failed split requires owning-TUI Resume with the same attempt and evidence (switch to Manual for approval), or explicit fresh Plan retry. After publication, reconcile the existing group and reserved IDs. Children run sequentially in separate worktrees and verify predecessors before progressing. Only the verified parent result enters delivery. An ordinary accepted empty implementation skips Tests, Review, and Git, but Plan group members still require passing Tests and enabled Review.

- Preserve resumability. Keep task metadata, logs, artifacts, and histories. Failed, stopped, waiting, and interrupted runs retain their worktrees. A blocked workflow saves its editable recovery files under the task directory before releasing its worktree. Preserve the original checkout if capture fails.
- Resume and retry use the task's stored graph, frozen prompt snapshot, and saved `TaskOptions`, including Codex service-tier overrides. Ask uses the dedicated `ask` role. Require current formats recursively, including Tests identifiers, ReviewResultV3 and readable v3 transcripts. Unsupported records stay untouched. Block unsafe launches, recovery and delivery, and report skipped paths.
- Preserve `TaskOptions` when handling checkpoints and harness questions, including dependencies, labels, tracker source, serial/subtask state, and TUI overrides.
- Keep durable JSON, patch, and state writes atomic, flushed, and failure-reporting. Numbered histories are append-only.
- Keep pre-removal OpenCode records untouched and excluded as unsupported; require `acp_backed` on OpenCode and Copilot tasks and launch manifests and `acp` on their interactive chats, and `claude_acp_backed`/`acp` for Claude Code tasks, launch manifests, and chats. Reject retired records recursively without rewriting them.
- Keep Claude inspection restricted with explicit tool selection. Writable runs load project customization. Review adds Bash and can change files. Keep questions interactive. Test through the embedded adapter and fake Claude CLI.
- Honor configured `approval_policy` (`auto` / `full_access`) and read-only role restrictions directly without local repository trust gates or downgrades. Global defaults preserve `approval_policy` and `codex_sandbox` while canonicalizing legacy approval identifiers (`ask_user`/`provider_auto` -> `auto`). Jira connectors validate HTTPS `site_url` values and allow any valid HTTPS origin. Read-only OpenCode runs pass `OPENCODE_CONFIG_CONTENT` defining the managed `forgra-readonly` agent and confirm its ACP mode before submission.
- Keep Copilot preview checks on new and loaded ACP sessions. Restricted roles keep explicit tool allow/deny flags. Review receives a complete bounded text diff. Keep native credentials out of Forgra and use the fake CLI for tests.
- Build every native Muse MSP host with `--disable-sandbox` exactly once on Windows, Linux and macOS. No fallback or toggle. Shell commands run as the local user with access outside the worktree and to the network. Interactive Plan and Review always disable direct writes; Review enables the shell, and Plan enables the shell with Full Access under `allowAll`. Workflow Review enables the shell and disables direct writes. Workflow Ask, workflow Plan, Classification, Labeling, restricted diagnostics (`workspace.diagnostic`), probes and forks disable both. Writable Muse runs (including `ui_preview` and verified isolated disposable-workspace Question Explain under `.forgra/explain-visuals/`) pass `--trust-workspace`. Interactive chats, including Ask continuations, work outside Git with their configured policy; workflow tasks still require Git.
- Allow compatible Muse continuation and completed workflow result reuse when policy mode, write, and shell posture match (including `Policy::same_mode()` compatibility, with `onRequest`/`promptUnmatched` treated as Auto); hand off completed chat context to a fresh session when posture or model changes require one. Never replay an old session or resend uncertain input automatically.
- Do not require live harness or service credentials in automated tests. Use deterministic fake adapters and APIs. For a Codex-only regression, confirm real credentialed behavior first, then encode it in fakes.
- Keep workflow execution git-targeted and isolated. Read-only steps may inspect task worktree state but must not change git-visible files unless the workflow source explicitly sets `allow_read_only_mutations = true`, which changes the violation to a delivery-visible warning.
- Keep `worktrees.reuse` as the only worktree-pool setting. Forced cleanup of a running task or one with an active execution owner removes the task record and preserves its pooled worktree lease. Idle pooled slots are removed only by the explicit prune path.
- Check [checkout admission](docs/worktrees.md#checkout-delivery-coordination) against direct dependencies and recorded serial predecessors. Ignore self and unrelated owners. Validate diagnostic exceptions on resume as well as launch.
- Keep queue delivery conservative: clean target, remote synchronization, isolated rehearsal, conflict handling, configured tests, path-scope validation, then destination-specific commit or publication.
- Keep `--jobs` at `1` by default and higher values opt-in. The runner executes graph steps sequentially. TUI and automation concurrency limits govern separate tasks.
- There are 18 managed roles, including `ui_preview`, `explain`, and `labeling`. Only `classification` and `labeling` are strictly read-only roles (`HarnessRole::read_only_role()`), while `explain` supports configurable approval (`auto` / `full_access`) and OpenCode custom agent for isolated disposable-workspace Question Explain runs under `.forgra/explain-visuals/` (Task Why/Fix diagnostics set `workspace.diagnostic = true` and stay strictly read-only across all 6 harnesses). A missing `ui_preview` mapping copies `implement_medium` once in memory on load and persists independently on the next role write or global defaults export; it runs in disposable `before/`/`after/` worktrees under `.forgra/ui-previews/` without mutating the target or task worktrees. `labeling` is a read-only auxiliary Plan role whose missing mapping copies `classification` once in memory on load under the same persistence rule; `labeling.enabled` (default `true`) is frozen as `plan_labeling_enabled` and runs independently of classification for locally created, user-unlabeled `plan_implement_review` tasks (including locally created tracker-backed tasks with `tracker_source.locally_created == true`, ignoring connector default create labels), applying best-effort canonical labels in one non-blocking attempt recorded as `labeling.md` and syncing delta labels best-effort to the remote tracker issue.
- Locally created `plan_implement_review` tasks automatically create (and, when immediately active, claim) remote issues through the enabled resolved `default_tracker` when `create_for_local_tasks` is true (default `true`, omitted when default; explicit disabled/missing `default_tracker` does not fall back), excluding `ask`, hidden `__*` workflows, diagnostics, Plan subtasks, and `--no-tracker` (`skip_tracker_creation`) tasks. TUI creation runs asynchronously off the UI thread with in-flight deduplication and non-blocking redacted warnings; CLI and scheduled automation run inline off Tokio worker threads via `spawn_blocking`. Tracker sync never re-imports or duplicate-auto-starts open remote issues already linked to non-Backlog local tasks.
- Approved or auto-completed `plan` / `replan` steps on tracker-linked `plan_implement_review` tasks automatically sync `## Difficulty` (when available, excluding subtask breakdowns) and `## Plan` to enabled GitHub, Linear, and Jira connectors (`src/connectors/plan_sync.rs`), never pushing unapproved drafts or child subtasks: locally created issues (`tracker_source.locally_created == true`) update description (`prompt` + `## Difficulty` + `## Plan`) and title via `plan_title_from_markdown`, while tracker-originated issues upsert one comment in-place (falling back to create only on 404/not-found). Jira descriptions and comments convert Markdown to structured ADF via `pulldown-cmark`; sync state persists in `TaskTrackerPlanSync` (preserved in `preserve_user_owned_metadata_fields`), converges with async local issue creation, and runs single-attempt off the UI/Tokio worker threads with non-blocking redacted warnings.
- `questions.auto_answer` defaults to `wait_for_user`. `recommended` auto-answers only non-sensitive model questions with explicit recommendations (provider `recommended` flags, `(Recommended)` labels, or Markdown `Recommendation:` prose), freezing per workflow task and snapshotting per chat turn. Permissions, checkpoints, Forgra control prompts, sensitive/free-text prompts, and ambiguous recommendations always wait.
- GitHub tracker sync and pull-request publication execute bounded non-interactive `gh api` subprocesses with `GH_PROMPT_DISABLED=1` and no retries on mutations. PR UI preview images additionally use `gh pr create --attach` / `gh pr edit --attach` (bounded 300s) to upload to GitHub's asset CDN in the create/update mutation, falling back to text-only `gh api` bodies on failure.
- Preserve raw non-UTF-8 bytes through patch capture, replay, delivery rehearsal, and subtask archives, confining lossy decoding to prompt/display boundaries. `verify_saved_tests` in Tests Fix is reproduction-only: it never answers the checkpoint or mutates step executions.
- Footer Harness Limits render only providers in active composer/running-task/active-chat demand (Claude Code → Muse → Codex → Copilot → Antigravity → OpenCode), while provider health tracks model discovery only.
- Publish only current projection generations. Preserve the last good snapshot on refresh failure. Coalesce pending workspace layout and usage-limit writes independently, surface failures and drain the writer before releasing ownership.
- Keep the TUI scheduler bounded and serial semantics exclusive. Closing an active-task tab detaches the view; interrupting live sessions or killing processes requires confirmation.
- Keep Ask continuations separate from the original workflow while preserving the original Ask execution and its usage. Default-mode continuations use the configured Settings chat approval (`chats.default_mode_approval`, defaulting to Full Access) or an explicit `/approval` choice; Plan mode stays read-only. Enable skills, `/approval`, OpenCode `/agent`, and OpenCode or Claude `/provider` and `/attach` in Ask tabs. [Implementation](docs/tui.md#reviewing-an-interactive-plan) from an Ask Plan proposal implements in the current Ask tab in Default mode, opens a clear Default session, or imports the proposal into a new workflow task. Legacy saved read-only continuations upgrade to Default mode; providers that cannot upgrade a read-only native session hand off to a fresh session with saved Ask context in the same tab only after the prior turn is settled. An accepted correction belongs to the current chat turn. Never resend uncertain input automatically. Start queued replies only after durable success of the preceding turn.
- Set Codex effort on every turn in both `effort` and `collaborationMode.settings.reasoning_effort`. Keep requested and confirmed effort separate. Thread defaults cannot confirm a turn.
- TUI repainting and ordinary typing must never perform synchronous filesystem or disk I/O on the UI thread. Render exclusively from in-memory state. Both paths may enqueue nonblocking background work and must never wait for disk-backed results.
- Apply this to every view, dialog and pane, including frame preparation, layout, animation, resize and recovery repaint. Forbid direct and indirect reads, writes, metadata and existence checks, directory enumeration, canonicalization, persistence and disk-dependent Git operations. Show cached data or loading state and repaint on worker publication. Explicit actions and independent workers may access disk outside these paths. Preserve durable writes and recovery. See [TUI disk-free repainting rules](docs/tui.md#disk-free-repainting-and-typing).
- Process keyboard actions only for key-press events. File and diff tabs remain read-only.
- For terminal encoding fixes, replay the failing raw input through the decoder, cover relevant fragmentation, modifiers, lock states, releases and paste variants, and verify composer editing and submission. Preserve context-specific chat shortcuts. Run `cargo nextest run --lib windows_vt_ tui::tests::composer::`.
- Do not edit tracked ignore files for `.forgra/`, revert unrelated worktree changes, or weaken secret redaction in retained output.

## Validation

Match validation to the change risk. During workflow implementation, run focused tests for the changed behavior. Leave scheduled commands to the Tests step, including formatting, Clippy, and the default test suite. Changing reporting, retry flags, worker counts, or the test runner still duplicates an unfiltered scheduled suite. Run any other required checks during implementation and report which commands you ran.

`cargo nextest run` is the default and only Tests suite; it runs every automated test. The warm budget for the test suite alone is 4:30 (a five-minute ceiling), measured on this PC after the test targets have been built once. That budget is a local acceptance check, not a CI wall-clock gate, and it is separate from formatting, Clippy, and the configured failure timeout. To run one scenario on its own, use `cargo nextest run <test_name>`.

The table describes the full validation gate across implementation and Tests. Use this repository’s Cargo aliases for broad implementation runs. Focused tests can run directly. These aliases are local to the Forgra source repository.

| Change | Required checks |
| --- | --- |
| Markdown only | `git diff --check`; validate relative links, anchors, referenced paths, tables and fenced JSON |
| Focused Rust behavior | `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings`; focused tests, then `cargo nextest run` |
| Broad Rust behavior | Focused gate above, then the complete `cargo nextest run` |
| Command or registry surface | Add `cargo run --bin forgra -- workflow list --json` and `cargo run --bin forgra -- doctor --json` |
| TUI behavior | Add focused regressions and `cargo test-tui` |
| Broad scheduler, PTY, process, or live-session behavior | Run relevant focused tests and the complete `cargo nextest run` |
| Terminal encoding | Run the Windows decoder and composer regressions specified above |
| Performance investigation | Optionally use the [Windows profiling and tracing tools](docs/profiling.md#optional-windows-tracing) |

For changes affecting repaint or ordinary typing, require [focused no-I/O regression coverage](docs/profiling.md#checking-for-ui-thread-io). Exercise cold and warm paths. OS tracing is optional.

`cargo test-tui` runs the TUI library tests. `cargo test-cli` runs the CLI and ACP integration targets. Fixture self-tests run in the `fixture` test target; `tests/public_api.rs` runs alongside `tests/fixture.rs`, `tests/cli.rs`, and `tests/acp.rs` in `cargo nextest run`. The default suite includes all of them, so skip the focused aliases when the scheduled full suite runs. For broad Windows validation, schedule `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo nextest run` once each in Tests. See [Cargo aliases](.cargo/config.toml) and [targets](Cargo.toml).

When validating Linux builds from Windows via WSL (`Ubuntu`), set a persistent Linux ext4 `CARGO_TARGET_DIR` (for example `CARGO_TARGET_DIR="$HOME/.cache/forgra-linux-target"`) so Linux artifacts stay fast, survive WSL VM restarts (unlike `/tmp`), and do not overwrite Windows `./target` outputs.

Run `cargo coverage` only when explicitly requested. It uses the committed `cargo llvm-cov --all-targets` alias (which invokes `cargo test`, not `cargo nextest run`) and the default test suite, reporting coverage without a failure floor.

For end-to-end Codex workflow validation, use a disposable branch or worktree, exercise plan through queue delivery, and finish by checking queue status and `git status --short`.

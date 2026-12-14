# Workflows

Forgra workflows are compiled Rust implementations registered in the built-in registry. Configuration selects harness and runtime policy; it does not define the workflow graph. `src/workflows/types.rs` is the public type facade, with focused definitions under `src/workflows/types/`.

Each built-in step has a stable catalog prompt and a v2 output contract for schema-backed JSON or non-empty Markdown. Task preparation freezes the effective prompt templates in a v2 snapshot that resume and retry reuse. The editable project prompt overrides in `.forgra/prompts.json` use the v3 file format.

## Graph contract

A workflow builds a validated `WorkflowGraph` for `WorkflowInput`. The graph is a DAG of typed steps, with an optional explicit final step.

| Step field | Contract |
| --- | --- |
| Identity | Stable step ID and a non-empty single-line description. |
| Kind | Harness, built-in tool, or ask-user. |
| Dependencies | `required_artifacts` IDs form graph edges and are supplied to the step prompt/tool. `run_after` IDs are ordering-only edges: they are not rendered into prompts and do not contribute mutating lineage. |
| Mode | Read-only or mutating. |
| Output | Schema-backed JSON or non-empty Markdown. |
| Prompt | Required stable `prompt_catalog_id`; execution renders current runtime values from the catalog. |
| Contract | Required `output_contract_version = 2`. Missing or different versions are rejected. |
| Harness policy | Harness kind, role/profile lookup, permission posture, optional model/effort and skill selection. |
| Runtime policy | Timeout, retries, checkpoint behavior, automation mode, change scope, and any explicit no-change allowance. |

`timeout_seconds = 0` removes the wall-clock deadline for a harness step. Check/tool timeouts remain separately bounded; a zero check timeout selects the task-runner default.

Graph construction rejects empty graphs, invalid or duplicate IDs, missing artifact or ordering references, duplicate/mixed dependency declarations, cycles across either edge kind, invalid final steps, malformed tool/question definitions, bad checkpoint references, invalid change scopes, and ambiguous mutating lineage. Multiple mutating parents require an explicit merge tool rather than an implicit choice of state.

## Built-in workflows

`forgra workflow list --json` exposes only public workflows.

| ID | Shape and result |
| --- | --- |
| `ask` | One read-only Markdown step writing `output.md` in its execution directory. It uses the dedicated `ask` role, runs automatically, and has no checkpoint. |
| `plan_implement_review` | `plan` -> `implement` -> `checks` -> `review` -> `git`. Plan writes `plan.md`. Plan, Implement, and Review have manual checkpoints by default. Implement edits the worktree, then Checks and Review inspect it. Git replays the patch onto the current target `HEAD` and produces commit-message JSON. |

New `plan_implement_review` graphs save `format_edited_rust_files` on Implement. After a valid Implement response, including during rework, the runner looks for `cargo fmt --check` or `cargo fmt -- --check` in the Checks step. It honors `--all`, `-p` or `--package`, and worktree-contained `--manifest-path` selectors. Saved graphs without the setting default to `false`.

When the Git diff includes added or edited regular Rust files, the runner creates a private source copy beside the task worktree. This preserves ancestor rustfmt configuration. The copy includes Git-ignored Rust modules and preserves links to sources inside the worktree. From the mirrored task directory, Cargo uses the project environment and emits formatted source to stdout. Forgra applies the result only to edited files in Cargo’s selected scope, then records the patch and line statistics.

The Implement transcript records how many files changed or why formatting was skipped. Before invoking rustfmt, Forgra checks every selected Cargo target, including declared local dependencies for `--all`. If a target is outside the copy or a formatter configuration link cannot be mirrored safely, formatting is skipped. A formatter error or timeout also leaves the original edits available to Checks. Cancellation stops the task. Scheduled Checks still run the saved commands and can report existing formatting issues in untouched files.

Newly prepared Ask tasks use the built-in `workflow.ask.ask` template unless a project override in `.forgra/prompts.json` takes precedence. The template places the user's text verbatim under `## User Prompt`, followed by `## Constraints` (read only, no repository edits) and `## Output Contract` (a non-empty Markdown answer). Resumed and retried tasks use the template frozen at preparation.

The Plan step and the interactive Plan preset share a default template. It places the user's request under `## User Prompt` and the guidance for asking questions under `## Interview Instructions`.

Hidden workflows are registered support mechanisms, not public launch choices:

| ID | Owner and purpose |
| --- | --- |
| `__for_each_items` | TUI prompt-to-item extraction for `/for-each --from-prompt`. |
| `__suggest_features` | TUI structured feature suggestions. |
| `__audit_codebase_modules` | TUI subsystem extraction for codebase audits. |
| `__audit_codebase_prompt` | Deep-audit prompt refinement. |
| `__audit_codebase_summary` | Structured audit finding aggregation. |

The hidden workflows remain ordinary validated workflow graphs. Deep-audit prompt refinement writes execution `output.json`, paired audits consume that structured output, and audit summary tasks resolve each child's latest execution `output.md`. Their fanout, modal, and follow-up behavior belongs to the [TUI guide](tui.md).

## Harness and runtime resolution

Harness profiles in `.forgra/config.json` can select `codex` or `antigravity`. The parser accepts `agy` as an Antigravity alias but writes and displays `antigravity`.

The public Ask workflow has a standalone `roles.ask` mapping. When that mapping is absent, Ask uses its own Codex profile with `xhigh` reasoning and `ask_user` approval; it never falls back to `roles.plan`. Explicit Ask profiles, task role overrides, and step overrides follow the normal precedence. A trusted Ask profile with `approval_policy: "full_access"` gives Codex the effective `danger-full-access` sandbox and automatically approves supported command, file-change, and permission requests. Repository trust gates an untrusted Full Access profile back to Ask the User and records the role warning. Model user-input questions remain interactive.

- Codex workflow steps always use `codex app-server --stdio`; Ask uses the default collaboration mode rather than Plan mode.
- Every Antigravity role runs through `agy acp`. Markdown planning steps select the session’s plan mode and follow the [Antigravity Plan interview](#antigravity-plan-interview) rules. Forgra validates artifacts locally and captures implementation patches from Git.
- With `model` and `effort` unset, a new Antigravity session selects Gemini 4 Neon and then High from the choices agy advertises. If Neon lacks High, Forgra keeps Neon's current effort. If agy omits Neon, it keeps the session's model and effort. A role or step can override either field. Unavailable explicit choices report an error before the prompt runs. When a step resumes, Forgra restores the session's saved model and effort before sending the next prompt.
- Install a CLI with ACP v1 support and sign in with `agy acp --login`. With Full Access, fresh and resumed steps run `agy acp --dangerously-skip-permissions`. With Auto or Ask the User, read-only steps run with `--sandbox`. Read-only instructions and the runner’s file-change checks apply under every policy. [Antigravity ACP guide](https://antigravity.google/docs/ide/extensions/acp/)
- When a step resumes, Forgra replays the user's saved decision once for the matching request, including a denial saved under Full Access. For new tool permission requests under Full Access, Forgra selects Allow once first, then Always allow if that is the only grant. The provider determines the scope and duration of Always allow. If neither grant is offered, Forgra selects Reject once or cancels the request. Forms and planning questions still reach the user. [ACP permission options](https://agentclientprotocol.com/protocol/v1/tool-calls#permission-options)
- An unattended form puts the step into `waiting_for_user`. Under Ask the User or Auto, a permission that needs user input also pauses the step if the request is replayable. If Forgra cannot verify the action or workspace scope for replay, the request requires live interaction. Use `task answer` and `task resume`. For a permission, pass the offered option ID in `{"optionId":"…"}`. The saved decision applies once to a matching request in the restored worktree. For a form, pass the requested JSON object. If the provider session is missing, `task retry-step` starts a fresh session using the saved workflow inputs. Queue conflict questions use `queue answer` with the permission ID or clarification text. Shell commands that require approval must be reviewed live. If a queue resolver needs live review, resolve and stage the original conflicts in the worktree named in the queue log, then run `forgra queue retry <item_id>`. The TUI queue worker or automation operator runs the retry. Leave the Git operation in place for Forgra to validate and continue.
- Project environment setup is resolved before project-facing checks, harnesses, and Codex app-server processes. Internal git plumbing does not inherit it.
- Skills are resolved from project and global skill roots, validated, and converted to a harness-specific prompt/command prefix.

`TaskOptions` can override a single task's step harness, model, effort, Codex sandbox, automation mode, skill, checks, and role profile. It also carries dependencies, labels, serial/subtask state, tracker source, images, and delivery settings. The durable options snapshot is restored for start, resume, retry, checkpoint answers, and harness-question answers. Effective invocation metadata records runtime overrides.

Only newly compiled Ask graphs carry `harness_role: "ask"`. Existing task graphs that persisted the former Plan profile-selector retain their lookup-only behavior, including stripped inherited approval/sandbox policy; loading configuration or task state does not migrate or reinterpret them.

The retired `__subtask_planner` workflow is likewise absent from the registry. Historical planner tasks may resume from their embedded graph and render `workflow.__subtask_planner.plan_subtasks` only from their persisted prompt snapshot. The current prompt catalog has no active definition for that ID, so old configured overrides are inert orphan entries. Planner completion has no review or group-creation follow-up.

Structured schemas are normalized once when a structured step or direct contract is built: local references are inlined, unsupported annotations/defaults are removed, every object is closed, every property is required, and optional values are represented by required nullable keys. Every adapter receives that identical schema, and Forgra validates the response with it before typed parsing and semantic validation. One repair attempt is allowed; it repeats the authoritative objective and includes a bounded head/tail excerpt of the rejected output as untrusted evidence. Markdown output must be non-empty.

### Antigravity Plan interview

For an agy workflow step with the Plan role and Markdown output, Forgra asks the model to prefer native ACP elicitation and ask one question at a time. A clear decision request in ordinary Markdown also opens **Ask User Question**, even inside a proposed plan. Forgra looks for interview headings, open questions and direct requests. It skips quoted examples, code blocks and questions the plan already answers. Full Access and automatic Plan execution still require answers.

The dialog shows the decision first. Scroll through the original response with Page Up and Page Down. When the question has a clear list of choices, the dialog shows them with any recommendation. Select a choice or choose **Other** to write a custom answer. If Forgra cannot identify the choices, type the answer directly.

The TUI keeps the worker and ACP session open. Forgra saves each numbered question before displaying it and records each text answer as a clarification before sending it. An unattended or interrupted interview can be answered from `waiting_for_user`. For a text question, pass a JSON string or a one-based choice such as `{"index":2}` to `forgra task answer <task-id> plan --answer-json`, then run `forgra task resume <task-id>` to reopen the saved session. The execution's `prompt.md` records the continuation sent on resume. A process retry continues the conversation without resending an answer already submitted.

Only a complete, nonempty response wrapped in `<forgra_plan>` and `</forgra_plan>` supplies the plan. After a decision the model must provide an updated plan. Forgra removes the markers, saves the Markdown in `plan.md`, and applies the configured checkpoint.

An unclear, empty, or malformed reply gets one clarification prompt in the same session. This limit survives process restarts. A user answer resets the allowance. Two consecutive unclear replies fail Plan and stop the task without automatic retries. The transcript and worktree remain available, and Implement stays pending. Use `forgra task retry-step <task-id> plan` to start a fresh interview.

These rules apply when Plan executes, including explicit retries. Resume retains previously completed plans. Ask, interactive chats, Codex, and JSON extraction keep their existing output contracts.

### Upgrading a workspace that used opencode or claude

Edit the reported setting before launching again. In `.forgra/config.json`, remove `opencode` or `claude` from `harnesses.enabled` and choose a supported harness in each affected `harness_profiles.<name>.harness`. In `.forgra/tui.json`, update `composer.interactive_harness` and affected `workflow_overrides.<workflow>.<step>.harness` entries, and remove `composer.targets.opencode` or `composer.targets.claude`. Check model and effort choices for the replacement harness. Forgra also no longer scans `.claude/skills` or `.config/opencode/skills`; move shared skills into `.agents/skills`, global `.codex/skills`, or `.gemini/antigravity-cli/skills`.

Saved tasks and chats that require `opencode` or `claude` stay on disk with their original metadata, transcripts, attachments, and worktrees. Background scans skip them and recover supported records. Opening, resuming, or retrying an incompatible run reports an unsupported harness. Start a new run with a supported harness to continue the work.

## Task lifecycle

1. Preparation resolves the workflow, normalizes the target, requires git, validates task dependencies, builds the graph, and writes root `task.json` with required `storage_layout = execution_v1`, plus graph, runtime-option, and effective prompt-dependency snapshots. Discovery silently skips unmarked task directories; direct resume, retry, cleanup, and delivery treat them as unknown tasks.
2. A prepared task remains `Queued` without a worktree or empty category/execution directories. `TaskEvent::Started` is emitted once metadata exists so the TUI can attach early.
3. Unsatisfied dependencies place the task in `WaitingForDependencies`. Runnable work acquires one task-scoped worktree shared by every executable step.
4. On start or resume, Forgra refreshes the retained worktree once immediately before the first runnable harness or non-git tool step. A resume that is still waiting does not touch it. Refresh/replay details are canonical in [Worktrees](worktrees.md).
5. Steps run in topological order. Before its first persisted output, each attempt records an immutable relative execution directory such as `01-plan/`, `02-implement/`, `03-checks/`, or `04-implement/`. Normal retries create later directories; resuming an execution that is still running or waiting reuses its directory. Required JSON artifacts are rendered as pretty JSON; Markdown remains raw text. Ask-user steps and manual checkpoints persist numbered question/answer records and pause without discarding the worktree.
6. Mutating steps are patch-captured. Read-only steps are compared before and after; a git-visible mutation is a policy failure unless the source step sets `allow_read_only_mutations = true`, which keeps the edits and records a delivery-visible warning. Disallowed changes are reverted to the pre-step baseline before the task stops.
7. Completion writes final metadata. A non-empty mutating result writes a cumulative `patch.patch` in that execution and root `final.patch`, then produces a delivery queue item. The runner never applies that patch to the target checkout.

Failures, stops, and pending questions retain any leased worktree. A task blocked before execution acquires no worktree. A mid-run block saves an editable working copy under the task directory and releases the checkout. Resume, Retry, or a checkpoint decision can continue the workflow. Successful completed pooled worktrees are released only after artifacts and patches are durable.

## Dependencies and grouped work

Dependencies are task IDs, not graph edges. Validation rejects duplicates, self-dependencies, cycles, unreadable/missing tasks, and targets that differ from the new task.

A dependency is satisfied when:

- a completed non-mutating task needs no delivery; or
- mutating work has completed its required delivery state, including the latest applicable `TaskDelivery` item; or
- a direct target-branch commit is already recorded where that is the applicable completion contract.

Failed, stopped, blocked, target-mismatched, or missing dependencies block the dependent task. Failed, blocked, conflicted, or cancelled required delivery also blocks it. Dependency checks and outcomes are written to an append-only audit history.

Subtask groups use a `__subtask_group` parent plus normal child tasks. Ordered groups add previous-sibling dependencies; parallel groups do not. The parent aggregates the final patch and delivery state, so direct delivery of an individual child is rejected. Persisted `subtask_planner` metadata remains a read-only compatibility field on historical groups and children; it does not activate planner behavior. TUI audit fanout is deliberately not a subtask group: its visible audit tasks are independent and its structured summary depends on them directly.

## Artifacts and persistence

Task state lives under `.forgra/tasks/<task_id>/` in the execution-v1 layout.

| Path | Contents |
| --- | --- |
| `task.json` | Required current task metadata, including the layout marker, graph and prompt snapshots, execution records, statuses, options projection, source metadata, usage, and delivery state. |
| `final.patch` | Optional stable cumulative delivery selector for a non-empty mutating result. |
| `tui-launch.json` | Optional durable launch metadata. |
| `<sequence>-<label>/` | One flat execution directory, created by its first non-empty write. Canonical names are `prompt.md`, plan `plan.md`, other Markdown `output.md`, structured `output.json`, `transcript.md`, `patch.patch`, `stdout.log`, `stderr.log`, and `harness-invocations.json`. Descriptive numbered questions, answers, revisions, reworks, retry feedback, and diagnostics stay with that execution. |
| `attachments/` | Optional task attachments, created by the first attachment write. |
| `history/` | Optional dependency audits, queue/recovery activity, and other records outside an execution, created by the first such write. |

Empty optional files are omitted. The current pending-question path in step metadata identifies pending input. Earlier execution directories remain frozen after a retry, and saved rendering reads each execution's own transcript.

Newly prepared tasks write `transcript_format = readable_v3` in `task.json`. Resume and retry preserve the task's recorded format so one task never mixes semantic record formats.

Readable v3 semantic transcript records use a compact JSON header followed by the verbatim UTF-8 body:

```md
<!-- forgra:transcript-v3 {"type":"agent","body_bytes":21} -->
I updated the parser.
```

The header retains the event's tool metadata and uses `body_bytes` to delimit the exact body, including trailing newlines and marker-like text. Comment-unsafe metadata sequences are JSON-escaped. A framing newline is added only when a body does not already end at a line boundary, and that newline is not part of the body. Transcript-aware TUI preview, replay, and copy decode the stored semantic records.

JSON, patch, and state writes use same-directory atomic persistence with flush/sync semantics and bounded retries for transient Windows replace/share failures. Parents are created on the first non-empty write; an ordinary failed first write removes its newly created parent if it remains empty, without removing existing non-empty directories. Execution `patch.patch` and root `final.patch` retain the crash-safe paired-write guarantee. Exhausted writes fail the operation; they are not best-effort. Retained command and harness output is redacted before new logs are written.

Labels are normalized once and stored without a leading `#`; matching and deduplication are case-insensitive. Tracker-backed tasks preserve both original provider labels and sanitized task labels together with provider, connector ID, remote ID/key, and source URL. See [Connectors](connectors.md).

Task preparation snapshots the version-2 effective prompt dependency closure into `prompt_snapshot` metadata. The closure contains the selected workflow step prompts and the task lifecycle, context, transport, conflict, and queue templates that later attempts or delivery can consume. Resume and retry keep using that snapshot even if `.forgra/prompts.json` changes. Standalone queue items capture their queue/transport closure when first persisted. Immediate TUI utilities intentionally resolve the current catalog at dispatch. The exact final prompt for every attempt is stored as that execution's `prompt.md`.

Every model-facing workflow step requires a registered catalog ID in its workflow namespace. Most built-in semantic prompts use non-empty sections ordered from Objective through Authoritative Context, Evidence/Data Context, Constraints, Uncertainty, and Output Contract.

The default `workflow.plan_implement_review.implement` template inserts the accepted Markdown plan with `{{plan}}`, followed by one blank line and `## Output Contract`. The prompt stays the same whether or not the Checks step has commands to run. Project overrides and frozen snapshots can use the optional `{{check_commands}}` placeholder to list scheduled commands with sensitive arguments redacted. It renders as an empty string when no commands are scheduled.

For newly prepared tasks, the default implementation rework prompt keeps the original plan text and its existing output contract first. A single `## Rework feedback` section follows when there is feedback. The latest check or review request for that implementation step supplies its content.

- Failed checks include the operator's feedback, the check summary, and each failed command with its exit status and nonempty stdout and stderr. The `{{check_commands}}` placeholder is empty during this rework. The numbered check artifact retains every command and its captured output, including passing commands.
- Blocked reviews include the current round's blockers, their recorded locations, and any distinct operator feedback. Earlier rounds stay in numbered review history.
- Process retries include the available error and operator retry note within the 1,200-character diagnostic limit. A process failure during check or review rework appends its diagnostic to that request's feedback. The execution saves retry input in `implementation-retry.json` so resume can recover it after an interruption or rate-limit stop. Resumed repairs include any subsequent clarification answers. Retrying a completed implementation starts with its resolved diagnostics cleared.

Project overrides can include `{{checks_result}}` in `callsite.task.checks_rework` and `{{review_result}}` and `{{review_history}}` in `callsite.task.review_rework`. Prepared tasks retain the templates and rework behavior frozen at preparation.

The default review prompt uses `workflow.plan_implement_review.review_v2` and has three sections named Objective, Original Plan, and Output Contract. The reviewer receives the same plan text as Implement. Its JSON output contains a single `blockers` array of up to 20 distinct, nonblank strings. An empty array passes review. Saved reviews use the prompt and output schema captured for their task.

The workflow Git step, queue delivery, and TUI commit generator share a two-section default. Objective asks for a commit message for the current changes. Output Contract specifies the JSON `subject` and `body`. Project overrides and frozen snapshots can include `{{commit_context}}` to render the implementation artifact for the workflow Git step, staged delivery metadata, paths, and diff for the queue, or the selected scope, paths, and diff for the TUI.

Lifecycle revision, review/check rework, retry feedback, clarification answers, and structured-output validation use complete registered templates. Skills, semantic prompts, attachments, optional idle recovery, and structured output schemas are assembled in that order through the adapter transport helpers.

## Approvals, resume, and retry

Manual checkpoints are attached to completed steps, after the artifact is durable. Plan, review, checks/failure, conflict-resolution, and generic checkpoints use distinct presentations but the same durable question mechanism. Automatic check rework allows one automatic rework per review-rework cycle (capped at three per task), and failed-checks checkpoints warn when configured delivery queue checks include the same failing command.

- Accept records approval and resumes downstream work.
- Reject or rework appends feedback beside the owning execution, freezes it, resets latest metadata pointers for the owning step range, and resumes in a later execution.
- Dismiss leaves the task blocked.
- Harness user-input answers remain numbered beside the execution; metadata clears the pending pointer, and a retried prompt includes prior answers without deleting earlier files.
- `task retry-step` resets the requested step and dependent incomplete state while restoring the task's original runtime options. An explicit git-step retry replays the latest durable `original.patch`, including after a completed task released its pooled worktree, before applying the normal stale-HEAD, conflict, path-scope, check, and delivery safeguards.

Continuing from a failed step marks that step skipped. Downstream model prompts render a visible `Step skipped; no artifact produced.` marker for a skipped required artifact instead of opening a nonexistent file; a missing artifact from any completed or otherwise non-skipped prerequisite remains an error.

Lifecycle replay conflicts, stale-target races, failed checks, and policy violations become inspectable blocked or failed states rather than silent patch loss. The [Worktrees guide](worktrees.md) defines replay and delivery recovery; the [CLI guide](cli.md) lists the public answer, resume, retry, and queue commands.

## Automation boundary

Step automation (`manual` or `auto`) controls checkpoints inside a workflow. The automation operator is a separate launcher.

For each automation fire, the operator prepares a normal durable task, writes its launch manifest and automation source metadata, and then invokes the same task runner. Task execution still ends at the queue boundary. After launch evaluation, the operator reconciles task delivery and drains the shared queue through the normal safety path; trigger evaluation never writes the target checkout directly. Locks, fire keys, prepared-launch recovery, concurrency, and reset behavior are canonical in [Automation](automation.md).

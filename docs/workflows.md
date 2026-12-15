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
| Prompt | Required stable `prompt_catalog_id`; execution renders current runtime values using the task’s frozen templates. |
| Contract | Required `output_contract_version = 2`. Missing or different versions are rejected. |
| Harness policy | Harness kind, role/profile lookup, permission posture, optional model/effort and skill selection. |
| Runtime policy | Timeout, retries, checkpoint behavior, automation mode, change scope, and any explicit no-change allowance. |

`timeout_seconds = 0` removes the wall-clock deadline for a harness step. Test command timeouts remain separately bounded; a zero test timeout selects the task-runner default.

The [graph traversal](../src/workflows/types/graph.rs) starts with dependency-free IDs in lexical order. Newly ready children join the back of the queue. Use `run_after` for a required sequence between otherwise independent steps.

Graph construction rejects empty graphs, invalid or duplicate IDs, missing artifact or ordering references, duplicate/mixed dependency declarations, cycles across either edge kind, invalid final steps, malformed tool/question definitions, bad checkpoint references, invalid change scopes, and ambiguous mutating lineage. Multiple mutating parents require an explicit merge tool rather than an implicit choice of state.

## Built-in workflows

[Built-in registration](../src/workflows/mod.rs) supplies seven workflows. The [registry](../src/registry.rs) filters hidden entries from `forgra workflow list --json`.

| ID | Shape and result |
| --- | --- |
| `ask` | Plan interviews the user as needed and writes `plan.md`. Ask investigates the repository and writes the answer to `output.md`. Both steps are read-only and advance automatically by default. |
| `plan_implement_review` | `plan` -> `implement` -> `tests` -> `review` -> `git`. Plan writes `plan.md`. Plan, Implement, and Review have manual checkpoints by default. Implement edits the worktree, then Tests and Review inspect it. Git replays the patch onto the current target `HEAD` and produces commit-message JSON. |

The verification step is now **Tests**. This rename breaks Rust source compatibility. Use `ToolSpec::RunTests`, `RunTestsResult`, `TestCommandResult`, `run_test_commands`, `tests_step`, `tests_artifact` and `test_summary`. Test commands include formatting, linting and builds. Implement captures edits without running a formatter.

Forgra indefinitely accepts historical inputs. Loading does not migrate tasks or settings. Normal writes use canonical field names and the `run_tests` tool ID, preserving saved step IDs, dependencies, option keys, schemas, frozen templates and execution directories. A saved finalizer schema that requires `check_summary` still gets that field. Newly prepared tasks align overrides to the chosen graph. Existing prepared tasks keep their saved options.

The built-in Tests tool starts with an empty command list and a 30-minute timeout. An empty batch passes without running commands. Configured commands run in order against a shared deadline. Ordinary nonzero exits are recorded and later workflow tests still run. During Implement, run focused tests and leave scheduled commands to Tests.

- [Onboarding](tui.md#onboarding-and-validation) saves `workflow_overrides.plan_implement_review.tests.commands` in `.forgra/tui.json` for the TUI composer. It separately saves [delivery tests](worktrees.md#delivery-phases) as `queue.tests` in `.forgra/config.json`.
- CLI `task create` and `task run` use default `TaskOptions` plus dependencies and labels. Their workflow Tests batch stays empty even after onboarding. Queue tests still apply at delivery.
- [Tracker auto-start and automation](../src/launch_manifest.rs) take the workspace delivery settings but also skip the composer's step overrides.
- Changing `queue.tests` affects delivery. Starting, resuming, or retrying an existing task uses its saved workflow test commands.

To change workflow tests, select `plan_implement_review` in the [TUI composer](tui.md#composer-workflows) and click the **Tests** title. Select a command to edit it or choose **Add command**. Press `Enter` to save each command. Use the delete icon to remove a command. Launch a fresh task from the composer to run the revised tests.

After validating an Implement response, Forgra captures the patch, changed files, and line statistics directly from the worktree. This applies to new attempts, resumes, retries, and rework, including tasks saved with automatic Rust formatting enabled. Forgra ignores the old setting.

If the Tests step includes `cargo fmt --check`, it runs against the edits as submitted. A formatting failure follows the usual test-failure recovery path. Automatic rework can send the failure back to Implement to correct the edits before the Tests step runs again.

New Ask tasks from the CLI, TUI, `/for-each`, trackers and automation use the same two steps. Plan uses `roles.plan` and the exact `workflow.plan_implement_review.plan` interview prompt, including project overrides. Its Markdown supplies the task title. Both steps receive attached images. A manual Plan checkpoint allows approval or revision with feedback. A manual Ask checkpoint opens after the answer is saved.

The `workflow.ask.ask` template receives the latest completed `plan.md` as `{{plan}}`. The legacy `{{user_prompt}}` placeholder also receives the plan. Forgra does not append the original question. Each value is limited to 65,536 characters with a truncation notice. If a project override omits both placeholders, Forgra warns and uses the built-in answer template without changing `.forgra/prompts.json`.

Preparation freezes the prompts and graph. Saved one-step Ask tasks still use their original request and frozen prompt. Generated `/audit-codebase` inventory and audit children, including deep audits, keep the `ask` ID and run a single direct Ask step using the separately editable `workflow.ask.audit` template.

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

The answer step has a standalone `roles.ask` mapping. When that mapping is absent, Ask uses its own Codex profile with `xhigh` reasoning and `ask_user` approval; it never falls back to `roles.plan`. Explicit Ask profiles, task role overrides, and step overrides follow the normal precedence. A trusted Ask profile with `approval_policy: "full_access"` gives Codex the effective `danger-full-access` sandbox and automatically approves supported command, file-change, and permission requests. Repository trust gates an untrusted Full Access profile back to Ask the User and records the role warning. Model user-input questions remain interactive.

- Codex workflow steps always use `codex app-server --stdio`; the Ask workflow uses Plan mode for the interview and default collaboration mode for the answer.
- Every Antigravity role runs through `agy acp`. Markdown planning steps select the session’s plan mode and follow the [Antigravity Plan interview](#antigravity-plan-interview) rules. Forgra validates artifacts locally and captures implementation patches from Git.
- With `model` and `effort` unset, a new Antigravity session selects Gemini 4 Neon and then High from the choices agy advertises. If Neon lacks High, Forgra keeps Neon's current effort. If agy omits Neon, it keeps the session's model and effort. A role or step can override either field. Unavailable explicit choices report an error before the prompt runs. When a step resumes, Forgra restores the session's saved model and effort before sending the next prompt.
- Install a CLI with ACP v1 support and use a personal Google Account for `agy acp --login`. With Full Access, fresh and resumed steps run `agy acp --dangerously-skip-permissions`. With Auto or Ask the User, read-only steps run with `--sandbox`. Read-only instructions and the runner’s file-change checks apply under every policy. [Antigravity ACP guide](https://antigravity.google/docs/ide/extensions/acp/)
- When a step resumes, Forgra replays the user's saved decision once for the matching request, including a denial saved under Full Access. For new tool permission requests under Full Access, Forgra selects Allow once first, then Always allow if that is the only grant. The provider determines the scope and duration of Always allow. If neither grant is offered, Forgra selects Reject once or cancels the request. Forms and planning questions still reach the user. [ACP permission options](https://agentclientprotocol.com/protocol/v1/tool-calls#permission-options)
- With Ask the User or Auto, Forgra declines ACP edit, delete and move requests on read-only steps. Auto evaluates the actual command, working directory or edit path from the tool input. Conflicting action details require review. See [ACP decisions](../src/acp/dialog.rs).
- An unattended form puts the step into `waiting_for_user`. Under Ask the User or Auto, a permission that needs user input also pauses the step if the request is replayable. If Forgra cannot verify the action or workspace scope for replay, the request requires live interaction. Use `task answer` and `task resume`. For a permission, pass the offered option ID in `{"optionId":"…"}`. The saved decision applies once to a matching request in the restored worktree. For a form, pass the requested JSON object. If the provider session is missing, `task retry-step` starts a fresh session using the saved workflow inputs. Queue conflict questions use `queue answer` with the permission ID or clarification text. Shell commands that require approval must be reviewed live. For manual resolution, follow [queue conflict recovery](worktrees.md#conflict-recovery) to identify the correct checkout.
- Project environment setup is resolved before project-facing tests, harnesses, and Codex app-server processes. Internal git plumbing does not inherit it.
- Skills are resolved from project and global skill roots, validated, and converted to a harness-specific prompt/command prefix.

`TaskOptions` can override a single task's step harness, model, effort, Codex sandbox, automation mode, skill, tests, and role profile. It also carries dependencies, labels, serial/subtask state, tracker source, images, and delivery settings. The durable options snapshot is restored for start, resume, retry, checkpoint answers, and harness-question answers. Effective invocation metadata records runtime overrides.

Current Ask answer steps carry `harness_role: "ask"`. Existing task graphs that persisted the former Plan profile-selector retain their lookup-only behavior, including stripped inherited approval/sandbox policy; loading configuration or task state does not migrate or reinterpret them.

The registry excludes `triage`, `__auto_learn` and `__subtask_planner`. Historical planner tasks may resume from their embedded graph and render `workflow.__subtask_planner.plan_subtasks` only from their persisted prompt snapshot. The current prompt catalog has no active definition for that ID, so old configured overrides are inert orphan entries. Planner completion has no review or group-creation follow-up.

Structured schemas are normalized once when a structured step or direct contract is built: local references are inlined, unsupported annotations/defaults are removed, every object is closed, every property is required, and optional values are represented by required nullable keys. Every adapter receives that identical schema, and Forgra validates the response with it before typed parsing and semantic validation. One repair attempt is allowed; it repeats the authoritative objective and includes a bounded head/tail excerpt of the rejected output as untrusted evidence. Markdown output must be non-empty.

### Codex Plan interview

Markdown Plan uses native Plan collaboration. A blocking request can contain several questions. The live TUI collects one answer per question and returns the batch. For an asynchronous question, Forgra interrupts an active turn and sends the answers on a new turn in the same thread. Only a nonempty native plan supplies `plan.md`. Assistant commentary and earlier drafts cannot replace it. The Plan checkpoint follows artifact validation. See [Codex protocol and recovery](codex-workflow-harness.md#app-server-invariants) and [CLI answers](cli.md#answering-a-waiting-task).

### Antigravity Plan interview

For an agy workflow step with the Plan role and Markdown output, Forgra asks the model to prefer native ACP elicitation and ask one question at a time. A clear decision request in ordinary Markdown also opens **Ask User Question**, even inside a proposed plan. Forgra looks for interview headings, open questions and direct requests. It skips quoted examples, code blocks and questions the plan already answers. Full Access and automatic Plan execution still require answers.

The dialog shows the decision first. Scroll through the original response with Page Up and Page Down. When the question has a clear list of choices, the dialog shows them with any recommendation. Select a choice or choose **Other** to write a custom answer. If Forgra cannot identify the choices, type the answer directly.

The TUI keeps the worker and ACP session open. Forgra saves each numbered question before displaying it and records each text answer as a clarification before sending it. An unattended or interrupted interview can be answered from `waiting_for_user`. For a text question, pass a JSON string or a one-based choice such as `{"index":2}` to `forgra task answer <task-id> plan --answer-json`, then run `forgra task resume <task-id>` to reopen the saved session. The execution's `prompt.md` records the continuation sent on resume. A process retry continues the conversation without resending an answer already submitted.

Only a complete, nonempty response wrapped in `<forgra_plan>` and `</forgra_plan>` supplies the plan. After a decision the model must provide an updated plan. Forgra removes the markers, saves the Markdown in `plan.md`, and applies the configured checkpoint.

An unclear, empty, or malformed reply gets one clarification prompt in the same session. This limit survives process restarts. A user answer resets the allowance. Two consecutive unclear replies fail Plan and stop the task without automatic retries. The transcript and worktree remain available, and Implement stays pending. Use `forgra task retry-step <task-id> plan` to start a fresh interview.

These rules apply when Plan executes, including explicit retries. The [interview tests](../src/harness_adapters/tests/acp_plan.rs) cover cancellation, process retries and session restoration. Resume retains previously completed plans. The Ask answer step, interactive chats, Codex, and JSON extraction keep their existing output contracts.

### Upgrading a workspace that used opencode or claude

Edit the reported setting before launching again. In `.forgra/config.json`, remove `opencode` or `claude` from `harnesses.enabled` and choose a supported harness in each affected `harness_profiles.<name>.harness`. In `.forgra/tui.json`, update `composer.interactive_harness` and affected `workflow_overrides.<workflow>.<step>.harness` entries, and remove `composer.targets.opencode` or `composer.targets.claude`. Check model and effort choices for the replacement harness. Forgra also no longer scans `.claude/skills` or `.config/opencode/skills`; move shared skills into `.agents/skills`, global `.codex/skills`, or `.gemini/antigravity-cli/skills`.

Saved tasks and chats that require `opencode` or `claude` stay on disk with their original metadata, transcripts, attachments, and worktrees. Background scans skip them and recover supported records. Opening, resuming, or retrying an incompatible run reports an unsupported harness. Start a new run with a supported harness to continue the work.

## Task lifecycle

1. Preparation resolves the workflow, normalizes the target, requires git, validates task dependencies, builds the graph, and writes root `task.json` with required `storage_layout = execution_v1`, plus graph, runtime-option, and effective prompt-dependency snapshots. Discovery silently skips unmarked task directories; direct resume, retry, cleanup, and delivery treat them as unknown tasks.
2. `task create` saves a prepared `Backlog` record. `task start` uses that same ID. Scheduler launches are prepared as `Queued`. Neither preparation needs a worktree or an empty execution directory. Direct runs can emit `TaskEvent::Started` as soon as metadata exists.
3. Unsatisfied dependencies place the task in `WaitingForDependencies`. Runnable work acquires one task-scoped worktree shared by every executable step.
4. On start or resume, Forgra refreshes the retained worktree once immediately before the first runnable harness or non-git tool step. A resume that is still waiting does not touch it. Refresh/replay details are canonical in [Worktrees](worktrees.md).
5. The runner visits steps one at a time in topological order within the shared checkout. The saved `jobs` value does not schedule independent graph nodes concurrently. Before its first persisted output, each attempt records an immutable relative execution directory such as `01-plan/`, `02-implement/`, `03-tests/`, or `04-implement/`. Normal retries create later directories; resuming an execution that is still running or waiting reuses its directory. Required JSON artifacts are rendered as pretty JSON; Markdown remains raw text. Ask-user steps and manual checkpoints persist numbered question/answer records and pause without discarding the worktree.
6. Mutating steps are patch-captured. Read-only steps are compared before and after; a git-visible mutation is a policy failure unless the source step sets `allow_read_only_mutations = true`, which keeps the edits and records a delivery-visible warning. Disallowed changes are reverted to the pre-step baseline before the task stops.
7. Completion writes final metadata. A non-empty mutating result writes a cumulative `patch.patch` in that execution and root `final.patch`, then produces a delivery queue item. The runner never applies that patch to the target checkout. If enqueue fails, check [pending delivery recovery](worktrees.md#delivery-phases).

Failures, stops, and pending questions retain any leased worktree. A task blocked before execution acquires no worktree. A mid-run block normally saves an editable working copy under the task directory and releases the checkout. If capture fails, repair the retained checkout using [the recorded diagnostic](worktrees.md#refresh-and-replay). Resume, Retry, or a checkpoint decision can continue the workflow. Successful completed pooled worktrees are released only after artifacts and patches are durable.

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

Auxiliary artifact names must be safe single path components. [Path validation](../src/artifacts/paths.rs) reserves canonical outputs, recovery files and numbered record names even with different casing. A new execution cannot take over an unclaimed directory or overwrite a conflicting record.

Use the execution sequence in metadata to find the latest attempt. Directory names, modification times and step order alone can mislead after rework. A broken selected patch raises an error instead of silently selecting an older patch. On read, Forgra checks JSON against the saved step schema when available and rejects blank Markdown. A bad handoff stays in place with its step and path in the error. Inspect the file and repair it or retry the producer.

The append-only `test-rework-NNNN.json` history includes historical `check-rework-NNNN.json` files across all execution and history directories. Quarantined numbers stay reserved. Duplicate live indexes block history operations and report both paths. New records use `TestRework` with `tests_step` and `tests`. Git records new post-conflict results in `post_conflict_tests.json`. Older `post_conflict_checks.json` files remain accessible.

Questions use local names such as `question-0001.json` in their execution. Answers, revisions, review and test reworks, retries and retry feedback each have their own task-wide numbering across executions. Appends reserve the next index above the highest known number and refuse collisions or overflow. Readers of numbered history can move malformed JSON to a sibling `.corrupt/` directory and skip it while reserving its number. I/O failures propagate and leave the file in place. See [artifact regression tests](../src/artifacts/tests/store.rs).

Newly prepared tasks write `transcript_format = readable_v3` in `task.json`. Resume and retry preserve the task's recorded format so one task never mixes semantic record formats.

Readable v3 semantic transcript records use a compact JSON header followed by the verbatim UTF-8 body:

```md
<!-- forgra:transcript-v3 {"type":"agent","body_bytes":21} -->
I updated the parser.
```

The header retains the event's tool metadata and uses `body_bytes` to delimit the exact body, including trailing newlines and marker-like text. Comment-unsafe metadata sequences are JSON-escaped. A framing newline is added only when a body does not already end at a line boundary, and that newline is not part of the body. Transcript-aware TUI preview, replay, and copy decode the stored semantic records.

JSON, patch, and state writes use same-directory atomic persistence with flush/sync semantics and bounded retries for transient Windows replace/share failures. Parents are created on the first non-empty write; an ordinary failed first write removes its newly created parent if it remains empty, without removing existing non-empty directories. Execution `patch.patch` and root `final.patch` retain the crash-safe paired-write guarantee. Exhausted writes fail the operation; they are not best-effort. Retained command and harness output is redacted before new logs are written.

Labels are normalized once and stored without a leading `#`; matching and deduplication are case-insensitive. Tracker-backed tasks preserve both original provider labels and sanitized task labels together with provider, connector ID, remote ID/key, and source URL. See [Connectors](connectors.md).

Task preparation snapshots the version-2 effective prompt dependency closure into `prompt_snapshot` metadata. The [catalog](../src/prompt_catalog.rs) captures `workflow.<workflow_id>.*`, `callsite.task.*`, `context.*`, `transport.*` and `queue.*` with default hashes, capture time and warnings. Rendering rejects unsupported snapshot versions. A saved entry wins over the current template. An absent active entry can fall back to the catalog, while retired prompts require a saved template. Resume and retry keep using that snapshot even if `.forgra/prompts.json` changes. Standalone queue items capture their queue/transport closure when first persisted. Immediate TUI utilities intentionally resolve the current catalog at dispatch. Inspect `prompt.md` for the rendered execution prompt. A continuation can update it within that execution. Use the transcript and numbered answers for the conversation.

Every current model-facing workflow step requires a registered catalog ID in its workflow namespace. Most built-in semantic prompts use non-empty sections ordered from Objective through Authoritative Context, Evidence/Data Context, Constraints, Uncertainty, and Output Contract.

### Implementation and review prompts

The default `workflow.plan_implement_review.implement` template inserts the accepted Markdown plan with `{{plan}}`, followed by one blank line and `## Output Contract`. The prompt stays the same whether or not the Tests step has commands to run. Project overrides and frozen snapshots can use the optional `{{test_commands}}` placeholder to list scheduled commands with sensitive arguments redacted. The runner looks for a runnable `RunTests` tool named `tests` or `checks`. If both exist, Git must identify one unambiguously. If neither exists, only a unique `RunTests` tool qualifies. Saved command overrides take precedence over the graph. It renders as an empty string when no commands are scheduled.

For newly prepared tasks, the default implementation rework prompt keeps the original plan text and its existing output contract first. A single `## Rework feedback` section follows when there is feedback. The latest test or review request for that implementation step supplies its content.

- Failed tests include the operator's feedback, the test summary, and each failed command with its exit status and nonempty stdout and stderr. The `{{test_commands}}` placeholder is empty during this rework. The numbered test artifact retains every command and its captured output, including passing commands.
- Review rework includes the checked findings in dialog order followed by the operator note. Rated findings have an impact label. V2 findings remain plain text. Automatic rework and CLI rejection include all findings.
- Process retries include the available error and operator retry note within the 1,200-character diagnostic limit. A process failure during test or review rework appends its diagnostic to that request's feedback. The execution saves retry input in `implementation-retry.json` so resume can recover it after an interruption or rate-limit stop. Resumed repairs include any subsequent clarification answers. Retrying a completed implementation starts with its resolved diagnostics cleared.

Project overrides can include `{{tests_result}}` in `callsite.task.tests_rework`. In `callsite.task.review_rework`, `{{review_result}}` contains the review JSON filtered to the checked findings. `{{review_rework_feedback}}` contains the selected text and any note. If any finding is unchecked, `{{review_history}}` is empty so earlier rounds cannot reintroduce skipped issues. With a note alone, the filtered JSON contains an empty `blockers` array. Forgra respects omitted variables and adds no fallback text. Prepared tasks retain their frozen templates.

Numbered rework history keeps the complete original review and, for checklist submissions, the selected zero-based indices in the original array. Resume and retry use the recorded selection. Older records without indices retain their previous behavior. A later Review examines the work afresh and can report skipped issues again.

The [Review checklist](tui.md#review-checkpoint) also offers same-session editing. Forgra stages the submitted selection and note under the task execution lock. It verifies the originating Review execution, workspace and provider session before appending the numbered rework record and resetting Implement and its descendants. A failed reopen restores the checklist. Older records default to the Implement destination. A manual submission leaves the automatic Review budget unchanged.

The frozen `callsite.task.review_session_rework` template receives `{{review_rework_feedback}}` with only the checked findings and operator note. If an older snapshot lacks this template, Forgra saves the current version when staging the first session request and leaves the other templates intact. It switches the reviewer to editing, asks for an `ImplementationResult` and requires an explanation if no edits are needed. The session already contains the plan and initial context. Forgra omits attachments and skills from the continuation.

**Review rework** has a separate execution directory, transcript, usage and implementation artifact. It belongs to Implement in the saved graph. A valid result captures the cumulative patch and bypasses only that successful Implement approval. Tests run even if the patch is unchanged. Failed Tests use normal Implement recovery. A fresh read-only Review follows passing Tests.

The TUI links each labeled editing attempt to the preceding Review that depends on that implementation step. During editing the saved submission identifies the originating Review, including across retries. This display mapping keeps the original execution IDs for streaming and recovery. It does not change task totals, Charts, or the saved history. Missing invocation audits can leave individual step costs unavailable or partial.

The default review prompt `workflow.plan_implement_review.review_v3` receives the same approved plan as Implement. Its `ReviewResultV3` output contains one array of up to 20 distinct, nonblank issues. An empty array passes. Every finding blocks approval, regardless of impact.

```json
{"blockers":[{"impact":"high","issue":"src/storage.rs:42 discards pending changes when recovery fails."}]}
```

Describe the failure, triggering conditions, consequences and location when known. Exclude style preferences and optional improvements. Use `high` for data loss, security exposure or broken core functionality, `medium` for a meaningful malfunction with limited consequences, and `low` for a minor concrete defect that still requires fixing. Lower the rating one level for clearly rare triggers, even for severe failures. Stop at Low. Unknown frequency alone does not lower impact.

Saved workflows retain their frozen prompt and schema. The retired `review_v2` template uses `ReviewResultV2` with plain strings. The original `review` template keeps its verdict, summary and advisory findings. See the [Review checkpoint controls](tui.md#review-checkpoint).

The workflow Git step, queue delivery, and TUI commit generator share a two-section default. Objective asks for a commit message for the current changes. Output Contract specifies the JSON `subject` and `body`. Project overrides and frozen snapshots can include `{{commit_context}}` to render the implementation artifact for the workflow Git step, staged delivery metadata, paths, and diff for the queue, or the selected scope, paths, and diff for the TUI.

Lifecycle revision, review/test rework, retry feedback, clarification answers, and structured-output validation use complete registered templates. Skills, semantic prompts, attachments, optional idle recovery, and structured output schemas are assembled in that order through the adapter transport helpers.

## Approvals, resume, and retry

A [review of extra conflict changes](worktrees.md#reviewing-extra-conflict-changes) pauses the interrupted step before it completes. This approval applies in both manual and automatic workflows. Neither a harness answer nor step automation approves additional files.

Manual checkpoints are attached to completed steps, after the artifact is durable. Plan, review, tests/failure, conflict-resolution, and generic checkpoints use distinct presentations but the same durable question mechanism. A blocking automatic Review can send work back to Implement once per review step. Another blocking result opens a checkpoint. Automatic test rework allows one automatic rework per review-rework cycle (capped at three per task), and failed-tests checkpoints warn when configured delivery queue tests include the same failing command.

- CLI checkpoint `--accept` resumes after a successful decision. It normally skips a failed step. Ask requires a non-empty plan, so after Plan exhausts its retries, choose retry or stop. Forgra rejects `--accept` for this failure. A blocking review refuses plain acceptance. Choose rework or explicitly override in the TUI, which records a delivery warning.
- CLI `--reject [feedback]` or `--reject-file <path>` resumes after resetting Plan, a generic step or a failed step for retry. Rejection of Review or failed Tests records rework and resets Implement and its descendants. Conflict checkpoints reject this action.
- `--dismiss` leaves the task blocked.
- CLI `--answer-json` and `--answer-file` record ask-user or harness input without resuming. Answer any remaining questions, then run `forgra task resume <task_id>`. Live TUI dialogs can return answers to the waiting worker directly.
- `task retry-step` normally resets only the requested step and visits it and unfinished steps with the saved options. In Ask, retrying Plan also resets Ask and regenerates the answer. Retrying Ask alone reuses the latest completed plan. Earlier executions stay on disk. For a blocked failed test, retrying Tests or its implementation can instead start test rework from Implement. An explicit git-step retry replays the latest durable `original.patch`, including after a completed task released its pooled worktree, before applying the normal stale-HEAD, conflict, path-scope, test, and delivery safeguards.

Continuing from a failed step marks that step skipped. Downstream model prompts render a visible `Step skipped; no artifact produced.` marker for a skipped required artifact instead of opening a nonexistent file; a missing artifact from any completed or otherwise non-skipped prerequisite remains an error.

Lifecycle replay conflicts, stale-target races, failed tests, and policy violations become inspectable blocked or failed states rather than silent patch loss. The [Worktrees guide](worktrees.md) defines replay and delivery recovery; the [CLI guide](cli.md) lists the public answer, resume, retry, and queue commands.

## Automation boundary

Step automation (`manual` or `auto`) controls checkpoints inside a workflow. The automation operator is a separate launcher.

For each automation fire, the operator prepares a normal durable task, writes its launch manifest and automation source metadata, and then invokes the same task runner. Task execution still ends at the queue boundary. After launch evaluation, the operator reconciles task delivery and drains the shared queue through the normal safety path; trigger evaluation never writes the target checkout directly. Locks, fire keys, prepared-launch recovery, concurrency, and reset behavior are canonical in [Automation](automation.md).

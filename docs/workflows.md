# Workflows

Forgra workflows are compiled Rust implementations registered in the built-in registry. Configuration selects harness and runtime policy; it does not define the workflow graph. `src/workflows/types.rs` is the public type facade, with focused definitions under `src/workflows/types/`.

Each built-in step has a stable catalog prompt and a v2 output contract for schema-backed JSON or non-empty Markdown. Task preparation freezes the effective prompt templates in a v2 snapshot that resume and retry reuse. The editable project prompt overrides in `.forgra/prompts.json` use the v3 file format.

## Graph contract

In `plan_implement_review`, Implement and every numbered Rework can report `changed_files: []` when Git confirms an empty cumulative diff. A valid report keeps empty file statistics and a null patch reference without consuming a retry. For ordinary tasks, Auto accepts immediately and Manual waits for approval. Acceptance skips Tests, Review and Git, satisfies dependencies and creates no delivery. A nonempty diff still determines the patch. Claims of missing edits go through normal repair. Ordered Plan subtask members are the exception: an empty member result still requires passing Tests and, when enabled, Review before it verifies, Git is skipped, and a verified empty parent group creates no delivery.

Refactor compares its worktree with the accepted implementation frozen before the request under the accepted Implement or numbered Rework execution. Its execution `patch.patch` is the Refactor delta rather than the cumulative task patch, and root `final.patch` remains the cumulative delivery result. An unchanged Refactor writes an empty delta with empty `file_line_stats` and no Refactor patch reference while keeping the cumulative patch available. A complete reversal writes a nonempty delta and statistics with an empty cumulative patch and requires confirmation even in Auto. Refactor statistics classify additions, deletions, modifications, pure renames, edited renames, unchanged or mode-only content, and omit binary, invalid UTF-8 or unreadable entries. Stored `file_line_stats` is a complete `changed_files` array, a partial unique subset (allowing `[]` when no changed path was countable), or `null` when unavailable or historical. Implement and numbered Rework retain exact statistics coverage; only Refactor accepts a subset.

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
| `ask` | One read-only Markdown step using the dedicated `ask` role. By default it writes `output.md` and completes automatically. A manual step override, including the TUI Manual preset, adds a generic completion checkpoint after the answer is saved. |
| `plan_implement_review` | The stored graph has seven steps in order: `plan` -> `replan` -> `implement` -> `refactor` -> `tests` -> `review` -> `git` (final). The runner skips ineligible Replan and Refactor and records disabled Review as `Skipped` without invoking a reviewer or writing a Review artifact. Plan writes `plan.md`. Plan, Replan, Implement, and Review have manual checkpoints by default. Implement edits the worktree, then Tests and Review inspect it. Git replays the patch onto the current target `HEAD` and produces commit-message JSON. Artifact dependencies differ from ordering edges: Implement requires `plan` and runs after `replan`; Refactor requires `plan` and `implement`; Tests requires `implement` and runs after `refactor`; Review requires `plan`, `implement`, and `tests`; Git requires `implement`, `tests`, and `review`. |

The verification step is now **Tests**. This rename breaks Rust source compatibility. Use `ToolSpec::RunTests`, `RunTestsResult`, `TestCommandResult`, `run_test_commands`, `tests_step`, `tests_artifact` and `test_summary`. Test commands include formatting, linting and builds. Implement captures edits without running a formatter.

**Breaking change.** Only current formats are supported, regardless of when a task was created. Forgra validates nested execution records and saved history before resuming, retrying or delivering a task. Unsupported records remain in place. There is no migration command. Use `tests` for the step and `run_tests` for the tool. Keep the original graph, options, skill pins, and frozen prompts with the task.

The built-in Tests tool starts with an empty command list and a 30-minute timeout. An empty batch passes without running commands. Configured commands run in order against a shared deadline. Ordinary nonzero exits are recorded and later workflow tests still run. During Implement, run focused tests and leave scheduled commands to Tests.

- [Onboarding](tui.md#onboarding-and-validation) saves `workflow_overrides.plan_implement_review.tests.commands` in `.forgra/tui.json` for the TUI composer. It separately saves [delivery tests](worktrees.md#delivery-phases) as `queue.tests` in `.forgra/config.json`.
- CLI `task create` and `task run` use default `TaskOptions` plus dependencies and labels. Their workflow Tests batch stays empty even after onboarding. Queue tests still apply at delivery.
- [Tracker auto-start and automation](../src/launch_manifest.rs) take the workspace delivery settings but also skip the composer's step overrides.
- Changing `queue.tests` affects delivery. Starting, resuming, or retrying an existing task uses its saved workflow test commands.

To change workflow tests, select `plan_implement_review` in the [TUI composer](tui.md#composer-workflows) and click the **Tests** title. Select a command to edit it or choose **Add command**. Press `Enter` to save each command. Use the delete icon to remove a command. Launch a fresh task from the composer to run the revised tests.

In `plan_implement_review`, Tests, Review, Git post-conflict tests and delivery tests can request a repair. Rejecting a successful Implement or Rework checkpoint also creates a round, even without feedback. One atomic metadata update adds `rework-N` and resets downstream steps. The stored graph stays frozen. The runtime graph substitutes the active round for Implement in the step list, artifact requirements and ordering edges. Each round inherits Implement settings and frozen templates but keeps its own artifacts, usage and history. Actions on `implement` select the active round. Earlier numbered rounds are read-only. After approval, Tests, Review and Git consume the latest result. Automatic budgets span rounds. Failures, clarification, resume and ordinary retries stay in the current round. Existing tasks keep their original history and start numbering at the next repair.

After validating an Implement response, Forgra captures the patch, changed files, and line statistics directly from the worktree. This applies to new attempts, resumes, retries, and rework. Refactor captures its execution delta and statistics from the same accepted tree and temporary index used to produce the Refactor patch, without rereading mutable worktree files for statistics. Recovery capture and restoration use the patch-only path.

If the Tests step includes `cargo fmt --check`, it runs against the edits as submitted. A formatting failure follows the usual test-failure recovery path. Automatic rework can send the failure back to Implement to correct the edits before the Tests step runs again, up to three automatic Tests reworks per task.

The CLI, TUI, trackers, automation and `/for-each` all use the same Ask workflow. Both normal and deep `/audit-codebase` runs use it for inventory and audit children. The built-in `workflow.ask.ask` template places the original question under `## User Prompt`, followed by `## Constraints` for read-only work and `## Output Contract` for a non-empty Markdown answer. The first answer is saved to `01-ask/output.md`. Resume and retry use the graph and prompt frozen at preparation.

The TUI starts new [Fix investigations](tui.md#queue-investigations-and-workflow-recovery) only for eligible Queue deliveries and automatic pushes. Each investigation prepares an independent `ask` against the original target with its own worktree, launch manifest and frozen prompt. Its graph keeps the `ask` step. New diagnostics set `explain_diagnostic` in saved task options, finish automatically, and record `explain` as the invocation role. Launch, resume and retry resolve the target's current Explain profile without Ask step overrides or custom skills. Older diagnostics retain saved provider and model selections. Every diagnostic investigation runs read-only without Full Access, including on resume and retry; its follow-up conversations open in Default mode with Settings chat approval or read-only Plan mode. The investigation uses `tui.task.why` for compatibility. Each attempt has its own Markdown report. Queue reports retain the originating item ID for **Try Again** and **Open Queue**. They leave delivery under queue control.

Existing workflow investigations retain their recovery steps. After investigation the runner checks the original failure and task revision under the execution lock. It can rebuild a missing Resume manifest for an unstarted blocked workflow with a consistent graph, prompt snapshot, input and saved settings. It leaves ambiguous ordering and pending decisions for the user. No task status, execution or approval is fabricated. Workflow reports offer **Ask follow-up** and **Close**.

For a blocked Tests checkpoint in `plan_implement_review`, Fix reproduces the failed commands on a restored snapshot. When the failure persists and the saved checkout is still at target HEAD, Fix can run one Implement request using the saved task settings and `tui.task.repair`. This explicit request does not spend an automatic rework retry. The runner stages a numbered Rework using the shared transition and verifies the failed commands before publishing the execution. Resume reopens Manual implementation approval or runs full Tests for Auto. A transient failure leaves the original checkpoint intact.

For an unresolved Git step with a saved original patch, Fix can run the configured conflict resolver on an isolated replay. A verified resolution waits at a Git checkpoint. Fix never approves a pending user decision. Changes beyond the original paths need explicit review of the extra diff, and a changed proposal invalidates approval. A matching checkout hold can admit the diagnostic only for its source or direct blocking dependency in the same workspace and target. Unrelated owners do not delay the diagnostic. Normal scheduler limits still apply.

The diagnostic question includes up to 24,000 characters of redacted, untrusted evidence. It summarizes the failure attempt, errors, failed test commands, log excerpts, direct blocker and applicable delivery details. A failed automatic push can leave a successful local commit. Missing and shortened evidence is marked. Forgra excludes transcripts, patches and attachments. The answer recommends recovery actions for you to review and never initiates recovery.

A completed user-facing Ask can be [continued in the TUI](tui.md). Each successful execution owns one local chat under `.forgra/tasks/<task-id>/ask-chat/<sequence>/`. Its settings, session identity, turn records, attachments, transcripts and usage are separate from the frozen workflow and original answer. Follow-ups never run another workflow step or enter the delivery queue. The execution lock protects active replies from normal task cleanup. The [cleanup check](../src/task_runner.rs) considers both `session.json` updates and `terminal-result.json` completion timestamps. Age-based cleanup checks the latest conversation activity across all executions, including replies saved just before a restart. Cleaning up the task removes all of its local chats and attachments.

An Ask continuation can switch to read-only Plan mode. Planning usage stays with that Ask execution. **Send to plan_implement_review** creates a separate task using saved workflow settings. Its imported Plan includes the approved Markdown, the original Ask question and answer as labeled background, and the redacted transcript and attachments from consecutive completed Plan turns. The source records identify the Ask execution. Difficulty classification when required, checkpoints, isolated implementation, review and queued delivery follow the normal workflow. Preparation errors leave the proposal available for retry. The two interactive implementation choices instead run in Default mode without creating a workflow task: **Implement plan** switches the current Ask tab to Default mode, and **Implement in a clear session** replaces it with a fresh Default session.

The TUI retains the native Codex thread for eligible Ask runs. Worktree release is unchanged. Follow-ups use the original target checkout. Antigravity and OpenCode can resume only in the same directory and with the same ACP provider. If the provider cannot reopen a session before submission, including a missing or provider-mismatched ACP session, Forgra starts a new one with the original question, answer, available original images and up to 64 KiB of additional text from the most recent whole completed exchanges in chronological order. Completed exchanges include answers to clarification questions. Tool logs stay out of that context. Chat reports fallback, omitted history and missing images. Once submission starts, an error ends the turn without automatic resubmission.

Use `{{user_prompt}}` in a project override of `workflow.ask.ask` in `.forgra/prompts.json` to include the question. An override referencing `{{plan}}` triggers the catalog warning and fallback to the built-in template. Overrides for the retired audit prompt remain orphaned. Forgra treats saved two-step Ask graphs and tasks using the retired audit prompt as unsupported and leaves their files untouched.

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

Graph validation rejects the retired `fast` harness role. Legacy Implement ETA settings and invocation history remain readable. Implement runs without a separate forecast request, including on retry and resume. Codex Fast and UltraFast are still service tiers.

Harness profiles in `.forgra/config.json` can select `codex`, `antigravity`, `opencode`, or `muse`. The parser accepts `agy` as an Antigravity alias but writes and displays `antigravity`.

Project model-question behavior is set in `.forgra/config.json` as `questions.auto_answer`: `"wait_for_user"` (default) waits for every model question, while `"recommended"` automatically answers eligible non-sensitive model questions from Codex, Antigravity, OpenCode, Claude Code, Copilot and Muse Code when the provider marks exactly one recommended choice (or a non-empty recommended multi-select set within selection bounds and schema validation). The explicit signals are provider `recommended` flags, leading or trailing `(Recommended)` option labels, and Markdown Plan `Recommendation:` prose; descriptions and schema defaults do not count. Workflow tasks freeze this setting in `TaskOptions` at launch, so resume, retry and ordered Plan child subtasks keep the original value, while queue conflict resolution uses the current project value. Live TUI, headless CLI and automation runs answer eligible questions immediately, record them as **Auto (recommended)** (`forgra/question` with `"auto": true`) and append the choice to step user answers without setting `WaitingForUser`. Permission approvals, checkpoints, Forgra control prompts, sensitive or free-text prompts, custom options, ambiguous recommendations and validation retries always wait. Changing the setting never retroactively answers an already-waiting question. Global defaults export and initialize this section. Ask continuations and interactive chats snapshot the project setting at the start of each turn; persistent OpenCode and Muse hosts apply that snapshot per turn.

The target project's `.forgra/tui.json` → `onboarding.model_preset` chooses the shared [Quality, Balance or Cheap matrix](tui.md#model-presets); missing files, sections, fields or supported null sections resolve to Balance. Verified Forgra-managed worktrees use their owning workspace's preference, while ordinary linked worktrees and independently nested repositories keep independent preferences and an unrelated storage workspace never supplies a preset. Invalid values, capitalization, types or null preset fields fail strict validation without rewriting the file and block launch rather than silently using Balance.

The [approval policy](cli.md#tool-approvals) saved with a task remains the requested policy. Each launch, retry, resume and rework evaluates the current provider. Provider-native Auto requires a verified, writable Implement worktree or a normal interactive chat. Forgra checks the task lease, writable root and working directory before allowing native Auto in Implement. Invalid ownership stops execution. A conflicting `danger_full_access` setting is ignored and recorded. Explicit read-only sandboxes stay read-only. OpenCode writable launches use the provider's configured primary agent and local permissions.

Plan, Review, workflow Ask, Git and conflict resolution resolve Auto to local Auto. Diagnostics, explanations and difficulty classification retain their stricter limits. Ask Plan continuations are read-only with Plan approval, while Default Ask continuations follow the Settings chat approval like other Default chats. Delivery still requires queue checks. Provider approval can extend beyond the workspace and does not enforce filesystem isolation. If provider-native Auto cannot be confirmed, Forgra requests manual review from the provider before using local Auto. Failure to confirm safe settings stops submission.

Antigravity with native Auto starts `agy acp --sandbox`. It requires a personal account and a working terminal sandbox. The [mode requirements](https://antigravity.google/docs/cli/modes/) include user namespaces on Linux and Windows 11 24H2 with the August 2026 update or later on Windows. Antigravity may read outside the workspace, edit other repositories and create files elsewhere. Forgra checks fresh session options for `auto`, `default` or planning mode `plan`. A saved permission answer forces confirmed `default` throughout native recovery. Only the matching request receives the saved answer, once. New permissions require human review. The next launch can negotiate native Auto again.

The public Ask workflow uses `roles.ask`. When that mapping is absent, Ask resolves the project preset's Ask/Medium selection (Balance: Astra with `low`; Quality: Astra with `medium`; Cheap: Luna with `high`) with Auto approval. It never falls back to `roles.plan`. Explicit Ask profiles, task role overrides and step overrides follow the normal precedence. An Ask profile with `approval_policy: "full_access"` gives Codex the effective `danger-full-access` sandbox and automatically approves supported command, file-change and permission requests. Model user-input questions wait for the user unless the project's `questions.auto_answer` is `"recommended"` and the question carries one unambiguous recommended choice.

Question explanations and new Fix diagnostics use `roles.explain`. An absent mapping follows the saved Ask provider, model, effort and supported Codex speed, including built-in defaults. A different provider can receive the redacted [question context](tui.md#explain-a-question) or diagnostic evidence and inspect the working directory. OpenCode uses its managed read-only agent. Fix investigations use local automatic approval for inspection commands and decline requests that require further permission. Follow-up conversations use the interactive chat permissions for their selected mode.

Ordinary OpenCode Ask preserves the saved Full Access request across resume and retry. The transcript announces Full Access once per turn and the invocation records the requested and effective policy. The managed agent and worktree file-change checks still apply. Continue for ordinary Ask opens in Default mode using the configured Settings chat approval (`chats.default_mode_approval`) or an explicit `/approval` pin, while Plan mode remains read-only.

- Codex workflow steps always use `codex app-server --stdio`. Ask uses the default collaboration mode.
- Every Antigravity role runs through `agy acp`. Markdown planning steps select the session's plan mode and follow the [Antigravity Plan interview](#antigravity-plan-interview) rules. Forgra validates artifacts locally and captures implementation patches from Git.
- Selecting OpenCode in a workflow uses the step's effective pair first, then the target role's active or remembered OpenCode pair, then the project's [preset matrix](tui.md#model-presets). Manual Implement uses Implement 4–6 and Manual Review uses Review 7–8. Settings stores role choices in `remembered_opencode` in `.forgra/config.json`. Clearing a Settings model restores the selected preset's OpenCode pair rather than a hard-coded model. An explicit model without effort leaves effort to OpenCode's provider default; an explicit Default effort is preserved; changing an explicit model clears inherited effort to provider default. Provider switches clear incompatible inherited settings before preset defaults apply.
- In `.forgra/tui.json`, each workflow step can remember an OpenCode pair independently. Editing either field saves both values. Clearing the step model restores `follow_opencode_role`, so changing Settings, the project preset or the target updates the selection. Task options retain that link on resume and retry. Inherited preset-derived effort remains eligible for automatic review repair increases. Inactive choices stay out of task options, and an existing task's saved overrides, graph, prompts and history are never rewritten when the project preset changes.
- Every OpenCode role runs through `opencode acp`. Forgra discovers available model IDs with `opencode models --standalone`, learns per-model effort variants by probing an ephemeral ACP session during background catalog refresh, and treats the ACP session's `model`, `thought_level` effort and mode config options as authoritative for validation and learned variants. Automatic role selections use the project preset matrix; explicit selections persist exact `provider/model` identifiers and explicit Default effort where chosen. An explicitly selected unavailable model or variant stops before submitting the prompt with an actionable error naming the affected model, effort and where to change it (composer or Settings), preserving the task and draft. DeepSeek Flash requires Global in the OpenCode workspace privacy region settings; Forgra reports that guidance without changing the workspace's privacy settings. Model and effort discovery and catalog persistence stay off the TUI render and typing paths. Project and global skills are discovered from `.opencode/skills` and `~/.config/opencode/skills`.
- OpenCode read-only steps use a generated `OPENCODE_CONFIG_CONTENT` configuration with a custom primary agent named `forgra-readonly`. Its permissions deny edits, writes, subagents and external directories while allowing read, search, web and question tools. Forgra requires the ACP session to select and confirm `forgra-readonly` before submission.
- The read-only agent requests permission for each shell command and continues to deny direct edit and write tools. Local Auto grants one-time approval only for inspection commands such as `git status --short`, `git diff` and `git diff --cached` in the current workspace; it declines known destructive commands, requests with a different working directory, conflicting action details and direct edit, delete or move requests, while other commands require one-time approval. In interactive chats and Ask continuations, requests the effective policy leaves undecided use the interactive permission question. Full Access automatically answers every OpenCode read-only permission request with a one-time `allow_once` grant without command, directory, kind or raw-input checks. If no one-time allow grant is offered, Forgra declines once or cancels instead of selecting `allow_always`. The managed agent configuration still denies direct edit and write tools, but Forgra does not reject a request if OpenCode still emits one. Using only one-time grants prevents a persistent grant from surviving into a later Ask or Auto turn in the same session. Check the command before approving it because the shell can write files. Workflow checks for file changes still restore changes and stop the task unless the step allows read-only mutations.
- Writable OpenCode steps load the repository's project configuration and plugins and use its configured primary agent and local permissions; the transcript warns that locally allowed actions can bypass Forgra dialogs. Forgra restores the saved writable primary agent when a session resumes a writable turn after read-only mode. Provider permission requests still follow the configured approval policy, and read-only instructions plus the runner's file-change checks apply under every policy.
- When a step resumes, Forgra replays the user's saved decision once for the matching request, including a denial saved under Full Access. OpenCode read-only Full Access applies its automatic one-time answer to new requests and previously pending requests without a saved decision. Outside OpenCode read-only mode, Full Access selects Allow once for new tool requests, then Always allow if that is the only grant. The provider determines the scope and duration of Always allow. If neither grant is offered, Forgra selects Reject once or cancels the request. Forms and planning questions still reach the user unless **Use recommended** auto-answers a non-sensitive question with an explicit recommended choice. [ACP permission options](https://agentclientprotocol.com/protocol/v1/tool-calls#permission-options)
- Under local Auto, Forgra declines ACP edit, delete and move requests on read-only steps. Local Auto evaluates the actual command, working directory or edit path from the tool input. Conflicting action details require review. See [ACP decisions](../src/acp/dialog.rs).
- An unattended form puts the step into `waiting_for_user`. Under any policy that still requires review, a permission that needs user input also pauses the step if the request is replayable. If Forgra cannot verify the action or workspace scope for replay, the request requires live interaction. Use `task answer` and `task resume`. For a permission, pass the offered option ID in `{"optionId":"…"}`. The saved decision applies once to a matching request in the restored worktree. For a form, pass the requested JSON object. If the provider session is missing, `task retry-step` starts a fresh session using the saved workflow inputs. Queue conflict questions use `queue answer` with the permission ID or clarification text. Shell commands that require approval must be reviewed live. For manual resolution, follow [queue conflict recovery](worktrees.md#conflict-recovery) to identify the correct checkout.
- ACP question and form dialogs show only the provider schema's real answers and, when the schema can accept a custom value, **Other**. Forgra adds no Skip, Cancel form, Submit, Edit, Decline, or Confirm selection rows. Every displayed field requires an answer, even when the schema marks it optional. Single-select fields advance after a choice or after Enter commits **Other**; multi-select fields use Space or a click to toggle the highlighted real choice, Enter to confirm the checked set, and **Other** to commit custom text with the checked choices. The final valid field validates the whole form and submits automatically, returning to the offending property (or the first field for a root-level constraint) with earlier answers retained when validation fails. Esc hides a pending dialog locally without responding and leaves the request answerable. Previously saved pending questions keep their stored options, and saved or CLI protocol answers retain their existing accept, decline, cancel, and single-index decoding outcomes.
- Every native Muse MSP host uses `--disable-sandbox`. Shell commands run as the local user with access beyond the worktree and to the network. Writable steps pass `--trust-workspace`. Review enables the shell and disables direct writes. Ask, Plan, Classification and restricted diagnostics disable shell and direct writes. Worktree isolation, patch capture and queue checks still apply. See [Muse permissions and recovery](muse.md#permissions-and-sandbox-posture).
- Project environment setup is resolved before project-facing tests, harnesses, and Codex app-server processes. Internal git plumbing does not inherit it.
- Skills are resolved from project and global skill roots, validated, and converted to a harness-specific prompt/command prefix. Supported roots include `.agents/skills`, `.gemini/antigravity-cli/skills`, `.opencode/skills`, global `.codex/skills`, global `.gemini/antigravity-cli/skills`, and global `~/.config/opencode/skills`; Codex uses `$skill`, while Antigravity, OpenCode, and Muse use `/skill`. Muse workflow steps inline the pinned skill contents after verifying the pinned source, and writable Muse runs pass `--trust-workspace` to load project instructions, skills, and integrations. Writable Claude Code steps use project and user `.claude/skills` and verify the pinned source before including it. Writable Copilot steps discover skills from project `.github/skills`, `.agents/skills` and `.claude/skills` plus personal `~/.copilot/skills`, `~/.agents/skills` and `~/.claude/skills`, pin `SKILL.md` by SHA-256 under a `copilot:<configuration_id>` key, and inline the verified contents (never a leading `/skill` token, which Copilot input checks reject). Skill requests on restricted or read-only Copilot workflows and chats are rejected before launch. Antigravity honors its configured approval policy directly, and read-only steps run with `--sandbox` unless Full Access is configured.

`TaskOptions` can override a single task's step harness, model, effort, Codex sandbox, automation mode, skill, tests, and role profile. It also carries dependencies, labels, serial/subtask state, tracker source, images, and delivery settings. The durable options snapshot is restored for start, resume, retry, checkpoint answers, and harness-question answers. Effective invocation metadata records runtime overrides.

The saved Ask step requires `harness_role: "ask"`.

Unregistered workflow IDs and retired planner metadata are unsupported. Hidden audit, extraction and summary workflows remain available through their owning actions.

Structured schemas are normalized once when a structured step or direct contract is built: local references are inlined, unsupported annotations/defaults are removed, every object is closed, every property is required, and optional values are represented by required nullable keys. Every adapter receives that identical schema, and Forgra validates the response with it before typed parsing and semantic validation. One repair attempt is allowed; it repeats the authoritative objective and includes a bounded head/tail excerpt of the rejected output as untrusted evidence. Markdown output must be non-empty.

### Execution transcripts

[Steering in Artifacts](tui.md#steering-a-workflow-step) targets the current task, execution sequence, step, invocation and provider turn. The runner appends v3 `forgra/steer` events with the same item ID for submission and delivery. Transcript views and copies resolve the latest status at the initial position. Corrections leave the workflow graph, frozen prompt, output validation and handoff unchanged.

Antigravity accepts overlapping ACP `session/prompt` requests for steering, and a steering prompt can outlive the original prompt it raced. Forgra keeps the turn and steering input active until all overlapping Antigravity prompts complete, so follow-up corrections can still be sent during a steered turn. Once turn activity unambiguously starts on an active steering prompt, Forgra confirms that correction as accepted. Pre-steer interim output is replaced only when the steered prompt emits new output; if the steered prompt is rejected without output, the completed handoff stands. A failure or disconnect on the surviving steering prompt is surfaced instead of returning pre-steer prose. Their usage belongs to the active invocation. Antigravity receives steering images inline.

OpenCode and Copilot use the advertised `_session/steering` extension, stop accepting new corrections when the primary prompt finishes, and use a brief receipt wait for acknowledgments already in flight. Only an injected outcome confirms delivery. A request for a new prompt leaves the correction available for manual recovery. Missing replies leave the correction **Unconfirmed** and preserve the completed handoff. OpenCode also receives steering images inline. No workflow correction starts a follow-up turn.

Completed assistant Markdown can add v3 tool-output events with method `forgra/image`. Each event carries an opaque item ID. The exact execution owns an `images/manifest.json` and SHA-256-named originals under its execution directory. Images from retries stay with the attempt that produced them. Task cleanup removes this history.

Forgra validates the original handoff before extracting inline images from model prose, then validates the transformed result again. A saved data URL becomes `forgra:image/<id>`. The runner groups receipts with their validated Markdown field so a transcript can replay separate images from the summary and validation summary. Paths, commands and other machine fields retain their original meaning. An unavailable image does not invalidate an otherwise successful answer.

Imported Plans copy referenced originals before publication. The proposal has first claim on the execution’s 100 MiB allowance, followed by the discussion from newest to oldest. For a Plan from an Ask continuation, the original Ask answer comes last. An imported Plan keeps its copies after the source chat or task is removed.

Each eligible workflow Explain request gets a readable v3 file such as `explain-01-transcript.md` alongside the execution’s `transcript.md`. Numbering starts again for each execution. A Plan execution that runs classification writes one readable v3 file, including when a local repair adds a second audited classifier request: new records use `classification.md`, while older tasks retain `classification-transcript.md`. The file retains redacted activity, per-attempt rejection causes, bounded redacted rejected output, validated results and failure notices; unexpected question payloads are omitted. A cancelled or timed-out request can still report usage during shutdown.

Execution metadata links explanations by request UUID and classification by invocation index. Separately routed conflict resolution records the destination execution. Remaining invocations belong to the main transcript. Both classifier requests (the initial request and any repair) share the Plan execution’s classification transcript; Plan’s primary request still maps to `transcript.md`. Each classifier request remains a separate invocation audit entry with its own usage and elapsed accounting, counted once. The Artifacts header and execution history use these assignments. Execution history totals one attempt per execution sequence: every invocation in its audit, attached explanation usage and routed classification or conflict-resolution work belong to the attempt where their transcript and model request appear, without double counting. Missing or corrupt audits never spread a multi-attempt step aggregate across rows; only a single unambiguous execution can keep the step aggregate with its incomplete markers. Step totals still include all requests. Interactive Ask follow-up chats remain in task and chat-session usage, not an execution attempt. Older tasks retain their original files and show usage where it can be attributed without reconstructing conversations.

### Execution selection records

Fresh workflow attempts resolve the current model again, including process retries, structured repairs and numbered Implement rework. An explicit Review repair choice takes priority over an approved Plan or Replan edit. Only committed edits pin rows. Other rows use the current eligible workflow diagram, target role, project preset, catalog and provider defaults in that order. A removed diagram override restores inheritance. An unavailable explicit model needs correction before retry.

The launch workspace owns the diagram even for another Git target. The target owns role profiles and model discovery. Composer launches, diagram batches and imported Plans follow the diagram. Backlog excludes composer Implement and Review choices. CLI, automatic tracker and automation launches keep independent selections. Changing interfaces does not change this policy. Older tasks retain ambiguous selections. The saved graph, prompts, approvals, automation, skills, Tests and delivery choices stay with the task.

Answers to pending provider requests belong to the original invocation. Use an explicit retry if the session cannot safely continue. The original Plan forecast and completed request history remain historical. A new model selection does not rerun an assessment.

Each model-backed attempt can carry a list of request snapshots. The invocation audit stores the corresponding selection alongside its existing requested, actual and usage records. Each snapshot identifies its owning execution and invocation, the applicable Plan sequence, profile, field origins, fallbacks and repair decision. Conflict requests follow the recorded transcript destination. Classification and Explain remain auxiliary requests. Missing history is displayed as unavailable. Reading an older record requires no migration.

### Plan difficulty

After each Plan execution is finalized, the runner saves an immutable forecast for Implement, eligible Refactor and Review on it, including the automatic fallback after a failed classification and the existing Manual and Disabled labels when classification is omitted. Approval recomputes expectations from the target profiles and saved task overrides. Resume and retry resolve settings again. Forecasts provide context only and never determine billing or delivery.

At either planning checkpoint, set Manual overrides independently for Implement, active Refactor and enabled Review. Continue checks the displayed execution, Markdown and selected values under the execution lock. It saves edited steps alongside the accepted artifact, scheduled steps and cleared question. These choices follow the task through resume, retry and numbered rework. The original execution forecast, workflow graph, prompts and project preferences stay unchanged.

Changing providers starts with that provider's workflow settings; incompatible inherited model and effort fields are cleared before preset defaults resolve for the destination role and provider. Explicit step model or effort fields take precedence. Changing models carries a compatible explicit effort forward or uses the new model's default; a supplied model without effort prefers the preset role effort through `codex_default_effort_for_model`, then the model's advertised default, then `medium`. An effort-only selection keeps the preset model. Explicit Implement effort pins automatic review repairs. A carried preset-derived effort remains a baseline that automatic repairs can raise unless it was already pinned.

Classification runs when either Minimum replan difficulty or Minimum refactor difficulty is 4+, 7+ or 9+, or when an enabled downstream step uses **By difficulty**. The table covers the 1+ and Disabled minimums and older tasks without Refactor. Explicit step selections, legacy overrides that imply Manual and saved task options all apply. Manual approval checkpoints remain independent.

The repository-scoped **Plan classification** setting (`classification.enabled` in `.forgra/config.json`, default `true`, and included in [portable global defaults](tui.md#global-defaults)) turns the auxiliary classification request off. Every launch path — TUI composer, Backlog, imported interactive Plans, CLI, tracker auto-start and automation — freezes `plan_classification_enabled` into `TaskOptions` in `task.json` and `tui-launch.json` at preparation; later Settings changes leave an existing or resumed task unchanged, and legacy task records without the field resolve to enabled. When classification is disabled, the runner skips the `plan_difficulty` request, repair attempt, `classification.md` transcript, usage, warning and difficulty assessment. Automatic Implement and Review route through the `9–10` fallback profiles (`implement_xhigh` / `review_xhigh`; legacy non-numeric tasks use the `7–8` fallback), while explicit Manual choices still apply. Replan and Refactor also evaluate against `9–10`: every non-Disabled threshold (`1+`, `4+`, `7+`, `9+`) runs the step automatically and `Disabled` skips it; manual Refactor toggling at Plan Checkpoint remains available whenever Minimum refactor difficulty is not Disabled. Automatic and manual Plan subtasks never run because no `Scored` assessment or subtask breakdown is produced. Image-compatibility preflight, skill-source reconciliation, and quota and cost forecasts consider only the reachable `9–10` fallback role and omit Classification.

| Implement | Review | Classify Plan |
| --- | --- | --- |
| Manual | Manual | No |
| Manual | Disabled | No |
| Manual | By difficulty | Yes |
| By difficulty | Manual | Yes |
| By difficulty | Disabled | Yes |
| By difficulty | By difficulty | Yes |

Classification is an independent read-only role. A missing mapping inherits safe Plan settings in memory until the first role edit saves both selections independently. See [role configuration](tui.md#model-presets). When required, the runner starts a fresh auxiliary request for the exact Plan execution after saving `plan.md` and before approval or automatic progression. The editable `workflow.plan_implement_review.difficulty_numeric` prompt is frozen at task creation. Only the saved plan is supplied as task input. The request runs in an isolated temporary directory without repository instructions, skills, or images, and uses Plan’s timeout and the target project’s current Classification provider, model, effort and supported Codex Speed. Diagram and task overrides for Plan do not apply. A repair keeps this selection even if Settings changes mid-request. Its usage and elapsed time count toward Plan.

The default numeric prompt prefers completing cohesive plans in a single execution cycle. A plan stays indivisible when implementation and verification are reasonably manageable in one cycle, even if splitting offers some benefit, because each additional subtask adds execution and integration cost that decomposition must justify. Splitting is reserved for cases where merging would materially increase implementation difficulty or risk, including excessive context requirements or coordination difficulty; when justified, prefer 2–3 substantial outcomes, reserve four for particularly large changes, and allow larger decompositions exceptionally, with counts as guidance rather than quotas. Related architectural layers, supporting work, straightforward shared foundations and focused tests stay together, and boundaries are reconsidered and merged before suggestions are returned. Decomposition is evaluated independently of the difficulty score, so a difficult cohesive plan can remain one outcome. Each direct prerequisite has a reason, and complexity assumes prerequisites are complete and is independent of the whole-plan score.

The frozen expansion of `{{plan_subtasks_contract_v1}}` requests `subtasks` and `no_split_reason`. Existing numeric overrides without that expansion keep the seven-field scoring contract. Add the variable or reset to the default to opt in for future tasks. An indivisible Plan has an empty list and an explanation. A split has at least two outcomes and a null explanation. Forgra validates references and orders outcomes prerequisite first, using classifier order to break ties. Missing or invalid suggestions leave a valid score intact without a warning, retry or routing change.

The assessment belongs to the exact Plan execution, including imported proposals. A fresh Plan attempt gets its own assessment. Resume uses the frozen contract and never backfills earlier scores. Replan keeps the original assessment without another classification.

When classification is omitted or disabled, the runner preserves `plan.md`, saves the Implement and Review forecast with the existing Manual and Disabled labels, produces no classifier request, repair attempt, transcript, usage, warning or difficulty assessment, and continues through the configured Plan checkpoint or automatic progression.

The classifier reports four integers. Add one to the sum of architectural interactions (0–3), implementation complexity (0–2), defect risk (0–2) and verification difficulty (0–2). The reported `difficulty` must equal this raw score. A two- or three-sentence explanation must address any material risks. The rubric calibrates work from a typo (1) to concurrent delivery with crash recovery across platforms (10).

Rust validates the sum before enforcing a minimum of 7 for material changes to permissions, sensitive information, data integrity, durable execution recovery or Git isolation and delivery. The `material_risks` list must contain distinct known values. Incidental mentions and display-only changes do not qualify. For example, a permission change with components 1, 1, 2 and 0 scores 5 before adjustment and routes as High at 7. The `scored` record keeps both values, the tier, components, risks and explanation. Forgra checks their consistency again before routing and leaves inconsistent evidence intact.

ACP appends a textual JSON contract and tolerates harmless echoed schema metadata. Codex uses a strict title-free schema that excludes extra properties.

An invalid core classification (missing or non-JSON output, invalid shape or fields, wrong sentence count, or an unexpected returned tool use or question) gets one bounded repair attempt inside the active classification operation. The repair reuses the frozen `callsite.task.invalid_json_retry` template with a classifier-specific instruction, the same isolated read-only request profile, and a bounded redacted rejected-output block. Provider failures, timeouts, rate limits, cancellation and worktree safeguards do not trigger repair. A successful repair leaves no Plan warning. If the repair also fails validation or the repair request fails or times out, classification becomes skipped and the Plan warning states the fixed validation causes; the shared transcript records each attempt’s cause, bounded redacted rejected output and the final result or failure. Repair state is not durable across process interruption; an interrupted `Submitted` classification still becomes skipped with the applicable automatic fallback. Existing skipped, scored or classified task records are not reclassified or migrated.

By default Implement and Review independently select profiles from the accepted Plan attempt. Each revision has its own assessment or intentional omission. Missing or invalid results leave the score absent. The frozen version 2 snapshot determines the contract and fallback. Numeric tasks use the 9–10 profile when classification is unavailable. Tasks with the original `workflow.plan_implement_review.difficulty` template retain the three stored tiers and the 7–8 fallback profile. Tasks with neither template skip classification and use 7–8. Historical tasks exclude 9–10 from automatic preflight checks. Retired project overrides remain visible as orphaned entries.

Preset resolution happens after configured profiles, task role overrides, legacy overrides, manual step settings and repair-model selections. Provider switches clear incompatible inherited settings before the destination role's preset selection supplies missing model or effort values. The table shows the default Balance Codex example; see the [canonical matrix](tui.md#model-presets) for Quality, Balance and Cheap across all harnesses.

| Plan rating | Implement role | Codex default (Balance) | Review role | Codex default (Balance) |
| --- | --- | --- | --- | --- |
| 9–10 | `implement_xhigh` | Astra 6.3 High | `review_xhigh` | Astra 6.3 High |
| 7–8 | `implement_high` | Astra 6.3 Medium | `review_high` | Astra 6.3 Medium |
| 4–6 | `implement_medium` | Astra 6.3 Low | `review_medium` | Astra 6.3 Low |
| 1–3 | `implement_low` | Astra 6.3 Low | `review_low` | Astra 6.3 Low |

Difficulty and reasoning effort are independent. Manual steps inherit the Implement 4–6 or Review 7–8 role selection, including the project preset when no explicit override exists. An example `.forgra/config.json` fragment assigns separate 9–10 profiles; explicit values are preserved as written.

```json
{
  "roles": {"implement_xhigh": "build", "review_xhigh": "inspect"},
  "harness_profiles": {
    "build": {"harness": "codex", "model": "gpt-6.3-astra", "effort": "high"},
    "inspect": {"harness": "antigravity", "model": "Gemini Neon", "effort": "XHigh"}
  }
}
```

This applies to CLI, tracker and automation launches and existing tasks. Start, resume and retry read current project profiles while retaining the task’s graph, frozen prompts and saved task decisions. Each invocation records its effective role and settings. Before a launch with images, Forgra checks all automatic candidates and each Manual selection for known incompatibilities. The selected model is checked again during execution.

When you send a proposal from a standalone chat or an Ask continuation to `plan_implement_review`, the task imports the consecutive completed Plan turns ending with that proposal. The first Plan execution is marked `interactive_import` and contains the task request in `prompt.md`, the redacted proposal in `plan.md`, a readable redacted v3 `transcript.md` without raw tool arguments, and `interactive-source.json` with turn details and references to archived images and OpenCode text snapshots. These copies remain available after chat deletion. Attachments are for reference only. Historical usage stays with the source conversation. For Ask, the task prompt and transcript include the original question and answer as background. The source JSON identifies the exact Ask execution.

Scheduling acquires an isolated worktree from the chat’s Git target, excluding uncommitted edits. Plan timing and task usage begin with classification when required, using the current Classification profile and only the proposal as input. When classification is unnecessary, the imported Plan is finalized directly without regenerating it or calling a classifier. The configured Plan checkpoint applies. Rejecting it starts a fresh planning attempt and retains the imported execution.

Each Plan execution stores classification progress and, on success, the assessment and explanation. The classification requirement is applied again to existing unsubmitted classifications, including pending requests and imported plans, using saved task options: when classification is unnecessary, Forgra reuses the saved Plan and finalizes it without a new classifier request, transcript, usage, warning or difficulty assessment. Submitted-request recovery, completed assessments, historical transcripts and usage are preserved. A pending, unsubmitted classification can still start safely on resume; an interrupted `Submitted` classification is never automatically resent and becomes skipped with an automatic fallback. An uncertain submission, invalid answer after its bounded repair attempt, unexpected question or ordinary provider failure produces a concise fixed-cause warning and a neutral Difficulty unavailable badge. Cancellation, rate limits and worktree safeguards still apply. Older tasks without the frozen prompt skip classification.

### Ordered Plan subtasks

Inspecting suggestions creates no tasks. Only the owning TUI can execute a validated split. At a Manual original Plan approval, **Run N subtasks** remains available even when automatic splitting is disabled. For Auto Plan, Forgra uses the minimum auto-subtask difficulty frozen at preparation (**Disabled** by default when the project has no saved threshold; existing saved configurations and frozen task thresholds are preserved). The original Plan must already have a valid numeric assessment at or above that threshold and a complete ordered split of at least two outcomes. The setting never triggers Classification. When [Plan classification](#plan-difficulty) is disabled, neither automatic splitting nor manual **Run N subtasks** runs because no `Scored` assessment or subtask breakdown is produced. CLI and unattended execution follow ordinary routing. An automation-origin task can split when the owning TUI executes it. Child Plans and Replan revisions cannot automatically split.

Automatic splitting precedes every eligible parent Replan, including Manual Replan. If creation fails before publication, correct the reported problem and choose **Resume** in the owning TUI. Forgra checks the saved Markdown and assessment and retries the same attempt without another interview or Classification. Switch Plan to Manual before Resume to open the original approval instead. Explicitly retry Plan to replace the attempt, including when the saved evidence cannot be restored. After publication, the owning TUI resumes preparation of the existing group with its reserved IDs.

Group creation freezes the assignment order and reserves child IDs on the original workflow, and the parent bypasses its own Replan while it waits for children to run sequentially in separate worktrees. Each child inherits the saved workflow inputs, graph, prompt snapshot and dependencies, and runs its own planning and verification. The parent retains tracker, automation, and delivery ownership.

Only a completed child with a verified cumulative result unlocks its successor; each successor replays a generation-specific cumulative patch from its verified predecessor. Preparation can resume after interruption from the owning TUI. Before integration, use the owning TUI to confirm a retry of a published child. Direct retries are blocked. A confirmed retry preserves earlier verified results, reopens the selected child from its verified result, and restarts later children from Plan under a new generation. The integration handoff closes child execution and resumes the original Implement step with the assignments and cumulative edits, followed by the original Tests, enabled Review, and Git preparation for combined verification. Only the verified parent result can enter delivery; a verified empty group produces no Git request or delivery.

### Codex Plan interview

Markdown Plan uses native Plan collaboration. A blocking request can contain several questions. The live TUI collects one answer per question and returns the batch. For an asynchronous question, Forgra interrupts an active turn and sends the answers on a new turn in the same thread. Only a nonempty native plan supplies `plan.md`. Assistant commentary and earlier drafts cannot replace it. The Plan checkpoint follows artifact validation. See [Codex protocol and recovery](codex-workflow-harness.md#app-server-invariants) and [CLI answers](cli.md#answering-a-waiting-task).

### Antigravity Plan interview

For an agy or OpenCode workflow step with the Plan role and Markdown output, Forgra asks the model to prefer native ACP elicitation and ask one question at a time. A clear decision request in ordinary Markdown also opens the **Question** dialog, even inside a proposed plan. Forgra looks for interview headings, open questions and direct requests. It skips quoted examples, code blocks and questions the plan already answers. Full Access and automatic Plan execution still require answers.

The dialog shows the decision first. Scroll through the original response with Page Up and Page Down. When the question has a clear list of choices, the dialog shows them with any recommendation. Select a choice or choose **Other** to write a custom answer. If Forgra cannot identify the choices, type the answer directly. Every displayed field requires an answer; multi-select choices use Space or a click to toggle and Enter to confirm, and the final valid field submits automatically. Esc hides a pending question locally without sending a response. The interview adds no built-in approval or completion actions. The Plan checkpoint follows a validated plan.

The TUI keeps the worker and ACP session open. Forgra saves each numbered question before displaying it and records each text answer as a clarification before sending it. An unattended or interrupted interview can be answered from `waiting_for_user`. For a text question, pass a JSON string or a one-based choice such as `{"index":2}` to `forgra task answer <task-id> plan --answer-json`, then run `forgra task resume <task-id>` to reopen the saved session. The execution's `prompt.md` records the continuation sent on resume. A process retry continues the conversation without resending an answer already submitted.

Only a complete, nonempty response wrapped in `<forgra_plan>` and `</forgra_plan>` supplies the plan. After a decision the model must provide an updated plan. Forgra removes the markers, saves the Markdown in `plan.md`, and applies the configured checkpoint.

An unclear, empty, or malformed reply gets one clarification prompt in the same session. This limit survives process restarts. A user answer resets the allowance. Two consecutive unclear replies fail Plan and stop the task without automatic retries. The transcript and worktree remain available, and Implement stays pending. Use `forgra task retry-step <task-id> plan` to start a fresh interview.

These rules apply when Plan executes, including explicit retries. The [interview tests](../src/harness_adapters/tests/acp_plan.rs) cover cancellation, process retries and session restoration. Resume retains previously completed plans. Ask, interactive chats, Codex, and JSON extraction keep their existing output contracts.

### Upgrading a workspace that used claude or pre-removal OpenCode

Only the retired `claude` harness is unsupported. Edit the reported setting before launching again: remove `claude` from `harnesses.enabled`, choose a supported harness in each affected `harness_profiles.<name>.harness`, update `composer.interactive_harness` and affected `workflow_overrides.<workflow>.<step>.harness` entries in `.forgra/tui.json`, and remove `composer.targets.claude`. Current `opencode` settings are supported as described above.

Tasks, launch manifests, and chats created by the pre-removal OpenCode implementation lack the current ACP-backed markers (`acp_backed` on tasks and launch manifests, `acp` on interactive sessions). Forgra leaves those legacy records on disk untouched, skips them during background scans, and reports them as unsupported records when opened, resumed, retried, or listed directly. Start a new task or chat with the current OpenCode ACP integration, or choose another supported harness, to continue the work. Claude Code tasks and launch manifests require `claude_acp_backed` and chats require `acp`. Retired records remain unsupported even when nested. OpenCode skills are discovered from `.opencode/skills` and global `~/.config/opencode/skills`.

## Task lifecycle

1. Preparation resolves the workflow, normalizes the target, requires git, validates task dependencies, builds the graph, and writes root `task.json` with required `storage_layout = execution_v1`, plus graph, runtime-option, and effective prompt-dependency snapshots. Discovery silently skips unmarked task directories; direct resume, retry, cleanup, and delivery treat them as unknown tasks.
2. `task create` saves a prepared `Backlog` record. `task start` uses that same ID. Scheduler launches are prepared as `Queued`. Neither preparation needs a worktree or an empty execution directory. Direct runs can emit `TaskEvent::Started` as soon as metadata exists.
3. Unsatisfied dependencies place the task in `WaitingForDependencies`. Runnable work acquires one task-scoped worktree shared by every executable step.
4. On start or resume, Forgra refreshes the retained worktree once immediately before the first runnable harness or non-git tool step. A resume that is still waiting does not touch it. Refresh/replay details are canonical in [Worktrees](worktrees.md).
5. The runner visits steps one at a time in topological order within the shared checkout. The saved `jobs` value does not schedule independent graph nodes concurrently. Before its first persisted output, each attempt records an immutable relative execution directory such as `01-plan/`, `02-implement/`, `03-tests/`, or `04-implement/`. Normal retries create later directories; resuming an execution that is still running or waiting reuses its directory. Required JSON artifacts are rendered as pretty JSON; Markdown remains raw text. Ask-user steps and manual checkpoints persist numbered question/answer records and pause without discarding the worktree.
6. Mutating steps are patch-captured. Read-only steps are compared before and after; a git-visible mutation is a policy failure unless the source step sets `allow_read_only_mutations = true`, which keeps the edits and records a delivery-visible warning. Disallowed changes are reverted to the pre-step baseline before the task stops.
7. Completion writes final metadata. A non-empty mutating result normally writes a cumulative `patch.patch` in that execution and root `final.patch`, then produces a delivery queue item. Refactor is the exception: its execution `patch.patch` is the delta against the accepted implementation while root `final.patch` remains cumulative. The runner never applies that patch to the target checkout. If enqueue fails, check [pending delivery recovery](worktrees.md#delivery-phases).

Failures, stops, and pending questions retain any leased worktree. A task blocked before execution acquires no worktree. A mid-run block normally saves an editable working copy under the task directory and releases the checkout. If capture fails, repair the retained checkout using [the recorded diagnostic](worktrees.md#refresh-and-replay). Resume, Retry, or a checkpoint decision can continue the workflow. Successful completed pooled worktrees are released only after artifacts and patches are durable.

## Dependencies and grouped work

Dependencies are task IDs, not graph edges. Validation rejects duplicates, self-dependencies, cycles, unreadable/missing tasks, and targets that differ from the new task.

A dependency is satisfied when:

- a completed non-mutating task needs no delivery; or
- mutating work has completed its required delivery state, including the latest applicable `TaskDelivery` item; or
- a direct target-branch commit is already recorded where that is the applicable completion contract.

Failed, stopped, blocked, target-mismatched, or missing dependencies block the dependent task. Failed, blocked, conflicted, or cancelled required delivery also blocks it. Dependency checks and outcomes are written to an append-only audit history.

Generic subtask groups use a `__subtask_group` parent plus normal child tasks. Ordered groups add previous-sibling dependencies; parallel groups do not. The parent aggregates the final patch and delivery state, so direct delivery of an individual child is rejected. The owning TUI creates [ordered Plan subtasks](#ordered-plan-subtasks) through explicit Manual approval or qualifying Auto Plan completion. Merely inspecting suggestions creates no parent, children, or dependencies. Independent `/for-each` tasks are separate top-level tasks with their own worktrees and delivery, not group children. TUI audit fanout is deliberately not a subtask group: its visible audit tasks are independent and its structured summary depends on them directly.

## Artifacts and persistence

Task state lives under `.forgra/tasks/<task_id>/` in the execution-v1 layout.

| Path | Contents |
| --- | --- |
| `task.json` | Required current task metadata, including the layout marker, graph and prompt snapshots, execution records, statuses, options projection, source metadata, usage, and delivery state. New OpenCode ACP tasks also record `acp_backed: true`; pre-removal OpenCode records without it are rejected as unsupported. |
| `final.patch` | Optional stable cumulative delivery selector for a non-empty mutating result. |
| `tui-launch.json` | Optional durable launch metadata. OpenCode ACP launches record `acp_backed: true`; legacy OpenCode manifests without it are rejected as unsupported. |
| `<sequence>-<label>/` | One flat execution directory, created by its first non-empty write. Canonical names are `prompt.md`, original plan `plan.md`, revised plan `replan.md`, other Markdown `output.md`, structured `output.json`, `transcript.md`, `patch.patch`, `stdout.log`, `stderr.log`, and `harness-invocations.json`. Descriptive numbered questions, answers, revisions, reworks, retry feedback, and diagnostics stay with that execution. |
| `attachments/` | Optional task attachments, created by the first attachment write. |
| `history/` | Optional dependency audits, queue/recovery activity, and other records outside an execution, created by the first such write. |

Empty optional files are omitted. The current pending-question path in step metadata identifies pending input. Earlier execution directories remain frozen after a retry, and saved rendering reads each execution's own transcript.

Auxiliary artifact names must be safe single path components. [Path validation](../src/artifacts/paths.rs) reserves canonical outputs, recovery files and numbered record names even with different casing. A new execution cannot take over an unclaimed directory or overwrite a conflicting record.

Git replay, Implement preflight, and lifecycle worktree refresh write conflict-resolution results to canonical `prompt.md` and `output.json` files in their dedicated resolver execution directory, so the parent step keeps its own output separate. Resolver diagnostics keep distinct names such as `git_apply.log`, `worktree_refresh_git_apply.log`, `post_conflict_tests.json`, and `conflict_resolution_result.json`. Historical `conflict_resolution_prompt.md`, `conflict_resolution_output.json`, `worktree_refresh_conflict_resolution_prompt.md`, and `worktree_refresh_conflict_resolution_output.json` files remain readable and are not migrated.

Use the execution sequence in metadata to find the latest attempt. Directory names, modification times and step order alone can mislead after rework. A broken selected patch raises an error instead of silently selecting an older patch. On read, Forgra checks JSON against the saved step schema when available and rejects blank Markdown. A bad handoff stays in place with its step and path in the error. Inspect the file and repair it or retry the producer.

The append-only `test-rework-NNNN.json` history stores `TestRework` with `tests_step` and `tests`. Mixed formats and duplicate live indexes block recovery. Quarantined numbers stay reserved. Git stores post-conflict results in `post_conflict_tests.json`.

Questions use local names such as `question-0001.json` in their execution. Answers, revisions, review and test reworks, retries and retry feedback each have their own task-wide numbering across executions. Appends reserve the next index above the highest known number and refuse collisions or overflow. Readers of numbered history can move malformed JSON to a sibling `.corrupt/` directory and skip it while reserving its number. I/O failures propagate and leave the file in place. See [artifact regression tests](../src/artifacts/tests/store.rs).

Tasks require `transcript_format = readable_v3`. Preview and replay recover readable sections when a v3 record is damaged.

Readable v3 semantic transcript records use a compact JSON header followed by the verbatim UTF-8 body:

```md
<!-- forgra:transcript-v3 {"type":"agent","body_bytes":21} -->
I updated the parser.
```

The header retains the event's tool metadata and uses `body_bytes` to delimit the exact body, including trailing newlines and marker-like text. Comment-unsafe metadata sequences are JSON-escaped. A framing newline is added only when a body does not already end at a line boundary, and that newline is not part of the body. Workflow recording appends and flushes complete batches. Readers join adjacent compatible fragments while preserving cumulative ACP snapshots. Step-start notifications record the transcript path and byte length so the TUI can read earlier records separately from subsequent live events. Format validation seeks over declared bodies. Existing v3 files require no migration.

JSON, patch, and state writes use same-directory atomic persistence with flush/sync semantics and bounded retries for transient Windows replace/share failures. Parents are created on the first non-empty write; an ordinary failed first write removes its newly created parent if it remains empty, without removing existing non-empty directories. Execution `patch.patch` and root `final.patch` retain the crash-safe paired-write guarantee. Exhausted writes fail the operation; they are not best-effort. Retained command and harness output is redacted before new logs are written.

Labels are normalized once and stored without a leading `#`; matching and deduplication are case-insensitive. Tracker-backed tasks preserve both original provider labels and sanitized task labels together with provider, connector ID, remote ID/key, and source URL. See [Connectors](connectors.md).

Task preparation snapshots the version-2 effective prompt dependency closure into `prompt_snapshot` metadata. The [catalog](../src/prompt_catalog.rs) captures `workflow.<workflow_id>.*`, `callsite.task.*`, `context.*`, `transport.*` and `queue.*` with default hashes, capture time and warnings. Rendering rejects unsupported snapshot versions. A saved entry wins over the current template. Missing frozen templates block execution. Resume and retry keep using that snapshot even if `.forgra/prompts.json` changes. Standalone queue items capture their queue/transport closure when first persisted. Immediate TUI utilities intentionally resolve the current catalog at dispatch. Inspect `prompt.md` for the rendered execution prompt. A continuation can update it within that execution. Use the transcript and numbered answers for the conversation.

Every current model-facing workflow step requires a registered catalog ID in its workflow namespace. Most built-in semantic prompts use non-empty sections ordered from Objective through Authoritative Context, Evidence/Data Context, Constraints, Uncertainty, and Output Contract.

### Implementation and review prompts

The default `workflow.plan_implement_review.implement` template inserts the accepted Markdown plan with `{{plan}}`, followed by one blank line and `## Output Contract`. The prompt stays the same whether or not the Tests step has commands to run. Project overrides and frozen snapshots can use the optional `{{test_commands}}` placeholder to list scheduled commands with sensitive arguments redacted. The runner looks for a runnable `RunTests` tool named `tests`. If both exist, Git must identify one unambiguously. If neither exists, only a unique `RunTests` tool qualifies. Saved command overrides take precedence over the graph. It renders as an empty string when no commands are scheduled.

For newly prepared tasks, the latest Tests or Review request for an implementation step supplies the default rework feedback. Tests rework keeps the original plan and output contract first, followed by `## Rework feedback` when present.

Review rework starts with `## Review repair`, then a single `## Rework feedback` section with the current request. The original implementation request and its output contract appear once at the end as a reference. The repair instructions ask Implement to preserve previous fixes, confirm root causes, check equivalent paths and nearby working cases, and leave scheduled validation to Tests. The next independent Review keeps its full scope.

When all findings in a nonempty review are selected, Implement may fix confirmed variants of the same defect within the approved plan. For partial selections (including impact filtering) and notes alone, edits are limited to the supplied feedback. A shared fix may benefit other paths, but independently discovered variants stay outside the repair.

- Failed tests include the operator's feedback, the test summary, and each failed command with its exit status and nonempty stdout and stderr. The `{{test_commands}}` placeholder is empty during this rework. The numbered test artifact retains every command and its captured output, including passing commands.
- Review rework includes the checked findings in dialog order followed by the operator note. Rated findings have an impact label. Automatic rework and CLI rejection include only findings at or above the saved minimum impact.
- Process retries include the available error and operator retry note within the 1,200-character diagnostic limit. A process failure during test or review rework appends its diagnostic to that request's feedback. The execution saves retry input in `implementation-retry.json` so resume can recover it after an interruption or rate-limit stop. Resumed repairs include any subsequent clarification answers. Retrying a completed implementation starts with its resolved diagnostics cleared.

Project overrides can include `{{tests_result}}` in `callsite.task.tests_rework`. In `callsite.task.review_rework`, `{{review_result}}` contains the review JSON filtered to the checked findings. `{{review_rework_feedback}}` contains the selected text and any note. If any finding is unchecked, `{{review_history}}` is empty so earlier rounds cannot reintroduce skipped issues. With a note alone, the filtered JSON contains an empty `blockers` array. Forgra respects omitted variables and adds no fallback text. Prepared tasks retain their frozen templates.

Use `{{#if review_all_findings_selected}}…{{/if}}` for complete, nonempty selections, whether automatic or manual. Older unfiltered records qualify when they contain findings. The complementary `{{#if review_restricted_scope}}…{{/if}}` applies to all other requests.

Numbered rework history keeps the complete original review and, for filtered rework, the selected zero-based indices in the original array. Resume and retry use the recorded selection. A later Review examines the work afresh and can report skipped issues again.

Submitting the [Review checklist](tui.md#review-checkpoint) records the feedback and starts a numbered repair in `plan_implement_review`. Manual submissions leave the automatic Review budget unchanged. Tests and Review repairs keep the selected Implement role and use its effort as the baseline. An explicit Manual effort stays pinned unless you choose a different effort for that repair. In `plan_implement_review`, Tests follow the accepted implementation and any eligible Refactor. Passing Tests lead to a fresh Review unless the saved minimum is Disabled. Muse Review permits shell commands that can change files.

#### Review repair effort

At a Review checkpoint with findings, Rework can change the Implement provider and model for this task. Forgra selects the difficulty profile first, then applies the saved provider and model to the repair and subsequent Implement attempts, including repairs requested by Tests or delivery. Review settings, project preferences, the original forecast and earlier execution records stay unchanged. Each execution records its own selection. Forgra checks the current model catalog before accepting a change.

The target repository’s `review.rework_effort` in `.forgra/config.json` is saved with the task at preparation or queue time. Missing settings and older tasks use `same`, which repeats the original Implement effort. `always_higher` raises effort even for a note alone. `adaptive` raises it for two High findings, five combined High and Medium findings, or a High issue selected again after the previous completed repair of the same Review and Implement steps. Matching ignores case and whitespace differences. Intervening Tests repairs do not reset this comparison. Automatic and CLI repairs count findings meeting the saved minimum. Interactive repairs count checked findings.

Consecutive increases advance one supported level per repair through XHigh. Max and Ultra remain unchanged. A simple Adaptive repair returns to baseline. Task and step effort overrides pin Auto. A manual choice applies once and resets escalation while retaining the selected issues for matching. These rules leave Review, Tests, approvals and the configured automatic Review rework limit unchanged.

The default review prompt `workflow.plan_implement_review.review_v3` receives the same approved plan as Implement. Its `ReviewResultV3` output contains one array of up to 20 distinct, nonblank issues. An empty array passes. The reviewer reports concrete findings at every impact level. The target repository’s `review.minimum_impact` determines which findings block progression.

| Minimum | Blocking findings | Optional findings |
| --- | --- | --- |
| Low | High, Medium, Low | None |
| Medium (default) | High, Medium | Low |
| High | High | Medium, Low |
| Disabled | None; Review is skipped and Tests proceed directly to Git | Not produced |

The TUI, CLI and unattended automation save the minimum in task options at launch or queue time, including when queueing from Backlog. Checkpoint answers, restarts, retries and resumes keep that value. Older tasks without a saved minimum use Low. Automatic Review advances without using any rework allowance when every finding is optional. Manual Review always pauses.

`ReviewMinimum` adds `disabled` to the three `ReviewImpact` finding levels. Disabled applies only to the built-in workflow Review step; standalone interactive reviews, reviewer role settings and unrelated workflows are unchanged. No finding qualifies against Disabled, and `ReviewResultV3` continues to accept only High, Medium and Low findings. The workflow graph and frozen prompt snapshots stay intact. When execution reaches a disabled Review in either Manual or Automatic mode, including after Tests or delivery rework, Forgra persists `Skipped` with zero attempts before dispatch, produces no reviewer invocation, artifact, checkpoint, usage or rework, and continues to Git through its normal execution path. An explicit Review retry is rejected before changing task state.

Reviewer-specific image validation, skill resolution, Plan difficulty forecasts and active usage reservations exclude disabled Review. A disabled Review does not count as an enabled **By difficulty** step for classification, and the forecast shows `Review — Disabled` without a provider, model, effort or reservation. Normal configuration validation and prompt snapshots still run. Disabling Review adds no delivery warning.

```json
{"blockers":[{"impact":"high","issue":"src/storage.rs:42 discards pending changes when recovery fails."}]}
```

Describe the failure, triggering conditions, consequences and location when known. Exclude style preferences and optional improvements. Use `high` for data loss, security exposure or broken core functionality, `medium` for a meaningful malfunction with limited consequences, and `low` for a minor concrete defect that still requires fixing. Lower the rating one level for clearly rare triggers, even for severe failures. Stop at Low. Unknown frequency alone does not lower impact.

Only `ReviewResultV3` is supported. See the [Review checkpoint controls](tui.md#review-checkpoint).

The workflow Git step, queue delivery, and TUI commit generator share a two-section default. Objective asks for a commit message for the current changes. Output Contract specifies the JSON `subject` and `body`. Project overrides and frozen snapshots can include `{{commit_context}}` to render the implementation artifact for the workflow Git step, staged delivery metadata, paths, and diff for the queue, or the selected scope, paths, and diff for the TUI.

Lifecycle revision, review/test rework, retry feedback, clarification answers, and structured-output validation use complete registered templates. Skills, semantic prompts, attachments, optional idle recovery, and structured output schemas are assembled in that order through the adapter transport helpers.

## Approvals, resume, and retry

A [review of extra conflict changes](worktrees.md#reviewing-extra-conflict-changes) pauses the interrupted step before it completes. This approval applies in both manual and automatic workflows. Neither a harness answer nor step automation approves additional files.

### Checkpoint decisions

For each new decision, the runner first honors an explicit whole-task Manual or Auto override. Tasks executed by the TUI then use the [current workspace icon](tui.md#live-workflow-approvals) for the workflow and step, including its default when an override is cleared. Without a live value, the saved step override and frozen workflow default apply in that order. CLI and unattended execution always use this saved policy.

The runner checks once per decision, after Plan classification when applicable. This covers successful and no-change results, failure retries, failed Tests, blocking Review, Git conflict resolution and interrupted decisions on resume. Existing approvals, recorded rework requests, mandatory questions and retry limits still apply. Numbered Rework uses Implement. Fix verification follows the decision made when the repair completed. Live settings leave task options, graphs, launch manifests, execution history, models, effort, skills, tool permissions, test commands, Review thresholds and delivery settings intact.

After Git resolves a conflict, only a Manual Git step pauses at **Conflict Resolution** for **Continue** or **Stop** before post-conflict tests. Auto Git proceeds directly to those tests and, if they pass, generates the commit message. Other steps' modes have no effect on this confirmation. The TUI, CLI, and unattended runs honor already saved checkpoints.

Manual checkpoints are attached to completed steps, after the artifact is durable. When you request an Ask revision with feedback, the retry receives the prior Markdown answer and your feedback. Plan, review, tests/failure, conflict-resolution, and generic checkpoints use distinct presentations but the same durable question mechanism. Each Auto Review step can send blocking findings back to Implement up to `review.max_auto_reworks` times (integer 0–3, default 1). Forgra saves the target repository’s value from `.forgra/config.json` at launch or queue time. Retries, resumes and restarts keep it. Older tasks use 1. The runner counts recorded automatic reworks across numbered rounds for each Review step. Manual reworks neither spend nor reset the allowance. Once exhausted, every blocking result opens a checkpoint. Zero asks on the first blocking result. Passing results always advance in Auto mode. Automatic Tests rework allows three automatic reworks per task, including consecutive failures of the same or different commands. It counts durable automatic test-rework records across all Tests steps, resumes and restarts. Review reworks do not replenish the allowance, and manual reworks do not consume it. A fourth failure opens a failed-tests checkpoint with the notice `Auto paused after 3 automatic Tests reworks for this task.` and warns when configured delivery queue tests include the same failing command.

- CLI checkpoint `--accept` resumes after a successful decision. It skips eligible non-Git, non-Plan failures. A failed Git tool or a failed Plan checkpoint only supports Retry and Stop; a failed Plan must be retried with `--reject`/`--reject-file` or stopped with `--dismiss`. A blocking review refuses plain acceptance. Choose rework or explicitly override in the TUI, which records a delivery warning.
- CLI `--reject [feedback]` or `--reject-file <path>` resumes after resetting Plan, a generic step or a failed step for retry. Rejecting a Review with no findings retries Review alone with its configured effort and any retry feedback. Rejecting a Review with findings or failed Tests records rework. In `plan_implement_review`, this creates a numbered round and resets downstream steps. Conflict checkpoints reject this action.
- `--dismiss` leaves the task blocked.
- CLI `--answer-json` and `--answer-file` record ask-user or harness input without resuming. Answer any remaining questions, then run `forgra task resume <task_id>`. Live TUI dialogs can return answers to the waiting worker directly.
- `task retry-step` normally resets only the requested step and visits it and unfinished steps with the saved options. Other completed or skipped steps stay terminal. Retrying the built-in Review step of a task with Disabled saved fails with an explanation before changing task state. For a blocked failed test, retrying Tests or its implementation can instead start test rework from Implement. An explicit git-step retry replays the latest durable `original.patch`, including after a completed task released its pooled worktree, before applying the normal stale-HEAD, conflict, path-scope, test, and delivery safeguards.

A Git failure cannot be skipped. Retry can use the original patch from an earlier execution even when the failure question belongs to a later one. Restore missing replay evidence before retrying. A successful Git artifact and a conflict resolution still have their own approvals. Stopping leaves the task recoverable.

Continuing from an eligible non-Git, non-Plan failure marks that step skipped. A failed Plan checkpoint (excluding Replan, whose original-plan fallback remains available) cannot be skipped this way. Downstream model prompts render a visible `Step skipped; no artifact produced.` marker for a skipped required artifact instead of opening a nonexistent file; a missing artifact from any completed or otherwise non-skipped prerequisite remains an error.

Lifecycle replay conflicts, stale-target races, failed tests, and policy violations become inspectable blocked or failed states rather than silent patch loss. The [Worktrees guide](worktrees.md) defines replay and delivery recovery; the [CLI guide](cli.md) lists the public answer, resume, retry, and queue commands.

## Automation boundary

Step automation (`manual` or `auto`) controls checkpoints inside a workflow. The automation operator is a separate launcher.

For each automation fire, the operator prepares a normal durable task, writes its launch manifest and automation source metadata, and then invokes the same task runner. Task execution still ends at the queue boundary. After launch evaluation, the operator reconciles task delivery and drains the shared queue through the normal safety path; trigger evaluation never writes the target checkout directly. Locks, fire keys, prepared-launch recovery, concurrency, and reset behavior are canonical in [Automation](automation.md).

## Checkout admission

After dependency checks, starts, resumes and retries (including Ask) wait only for relevant direct prerequisite owners under [checkout delivery coordination](worktrees.md#checkout-delivery-coordination). Recorded serial predecessors also count. Running work continues and independent launches remain eligible. Grouped children use their parent’s aggregate delivery. A validated **Fix** diagnostic can inspect a held source or direct blocker. See [Git wait recovery](cli.md#resolving-a-git-wait).

## Codex workflow inactivity

Forgra checks `thread/read` after 10 minutes without meaningful progress. While any tool is executing, the interval is 60 minutes. All calls share one clock. Pending calls and a child agent running independently use ordinary timing. An executing collaboration or wait call counts as a tool. When the last tool finishes, a fresh ordinary interval begins.

An active thread gets one extra interval from the original deadline. If still active after 20 minutes of ordinary silence or 120 minutes of tool silence, Forgra interrupts and continues. An idle thread continues immediately on the same thread. Failed or unhealthy checks trigger interruption and recovery. A second stall without progress fails the step, even after an app-server restart.

New output, tool transitions, changed plans, diffs, patches or child statuses, and new questions or approvals restore the allowance. Repeated snapshots, usage, diagnostics and HTTP 429 retries do not. Continuous output can keep a turn running until an explicit step deadline. Human input pauses the timers. Invocation history keeps every recovery. The extra wait appears only in stderr. These rules apply only to workflows.

## Copilot workflow execution

[Copilot](copilot.md) shares the ACP interview, question, artifact and validation paths. Ask, Explain, Plan, Classification, Replan and Review run restricted. Implement, Refactor, Git and conflict work use the applicable workflow posture. Tests remain a separate tool step. A restricted step never inherits Full Access.

Review gets a text comparison from an isolated Git index, including eligible untracked paths. Forgra shows staged and unstaged changes separately so a later reversal cannot hide an earlier change. A branch review also shows committed changes from the merge base to HEAD separately. External diff and text conversion helpers are disabled. The combined input must fit within 256 KiB. Split oversized changes or choose another reviewer for binary, submodule or incomplete comparisons.

On a question, answer the saved request through Forgra. When submission is uncertain, inspect the transcript and retained worktree before explicitly retrying the step. Resume cannot safely infer whether a pending prompt ran. A new attempt may repeat prior work.

## OpenCode selection and stalled turns

Writable steps use `opencode_agent` from the mapped profile when configured. Read-only steps always require the validated `forgra-readonly` agent. The session must confirm the agent before Forgra checks the provider-qualified model and its effort options. Switching models clears inherited effort. An explicit effort must be available on the destination model.

Antigravity workflows normally send a continuation after 10 minutes of inactivity and fail after another 10 minutes of silence. While a tool is running, both intervals extend to 60 minutes. Meaningful provider activity restores the recovery allowance even if the earlier continuation is still outstanding. Each recovery stays in the invocation history. A zero recovery budget fails at the first threshold. These rules do not change interactive Antigravity chats.

OpenCode workflows and chats run a single prompt at a time. Forgra warns after 10 minutes of inactivity and requests cancellation at 20 minutes. While a tool is running, Forgra warns at 60 minutes and requests cancellation at 70 minutes. Inspect the preserved worktree and transcript before explicitly resuming or retrying the step. No automatic continuation is sent.

Both providers share one inactivity clock across all running tools in a turn, including OpenCode child tools. Pending calls use ordinary timing. Tool starts, changed nonempty output, tool completion, assistant text or thoughts, changed plans and new provider questions restart the clock. Repeated status reports, unchanged output, usage and configuration updates do not extend the running-tool window. A busy tool can keep a silent sibling alive indefinitely unless a step deadline applies. When the last running tool finishes, a fresh ordinary interval begins.

Permission dialogs and user questions suspend inactivity checks. A provider retry suspends them until the announced retry time or an earlier retry-start notification. An explicit step deadline and manual cancellation still apply. The provider can schedule successive waits indefinitely without a deadline.

Child tools appear with their session identity in the transcript. The parent answer supplies the artifact. Parent prompt tokens and the aggregate session cost remain the accounting sources.

## OpenCode completion and form correction

After a successful prompt, Forgra waits up to 500 ms for a final usage report within the execution deadline. A closed connection during this optional wait leaves accounting incomplete. A required continuation still needs a successful response.

When validation identifies a field, the form returns to it. Otherwise, review each field in order and choose **Keep current answer** or supply a replacement. Forgra validates the complete form again after the last field.

## Question and answer history

New readable v3 transcripts store a pending question in event metadata. A submitted answer adds a Markdown blockquote containing both **Model** and **You**. The question ID links these records across a pause or restart. Separate fields and retries have their own entries. Selected labels and notes appear in the answer. Sensitive answers appear as `[REDACTED]`. The transcript is a display record. Recovery still uses the saved question and answer history.

Opening an existing transcript leaves the file unchanged. Forgra groups older records only when structured markers identify the exchange. Ordinary prose, approvals, permissions and checkpoints keep their existing presentation.

## Plan and Replan approval

When restoring older tasks with a Replan step but no saved Replan mode, Forgra uses the saved Plan mode for Replan, defaulting to Manual. An explicit saved Replan choice always survives restoration.

New tasks and imported proposals use the target project's saved Replan threshold, which defaults to **Disabled** when no `replan.minimum_difficulty` is saved, so Replan is skipped unless explicitly enabled. The original risk-adjusted rating governs both optional steps and downstream model routing. An unavailable assessment keeps its warning and counts as 9–10. Tasks created without Replan keep their stored workflow, and existing tasks keep the threshold frozen at preparation.

The editable prompt `workflow.plan_implement_review.replan` requires `{{plan}}`. A fresh read-only session receives the complete original Markdown and repository access. It checks repository references and ownership, traces correctness through callers, examines edge cases, specifies deterministic regression tests and simplifies implementation choices, in that order. It preserves scope and user decisions, asks only about blocking decisions and returns a complete plan, unchanged if warranted. It never implements changes or runs scheduled validation.

Plan controls approval of the original `plan.md`. Replan controls approval of the revision `replan.md`. Both default to Manual. For each new decision, Forgra checks the task-wide Manual or Automatic setting first, then the live Dashboard setting for that step, its saved override and its frozen workflow default. Changing automation leaves existing questions open until you answer them.

Manual Plan waits for approval before scheduling an eligible Replan. Automatic Plan schedules it immediately unless it publishes a group or blocks on group creation. Imported proposals follow the same rules without a new Plan request. Choosing sequential subtasks keeps the original for parent integration. Each child evaluates its own Plan independently.

The table applies when planning proceeds without a split. When an eligible Replan succeeds, Implement receives the revision.

| Plan | Replan | Planning approvals, in order | Markdown supplied to Implement |
| --- | --- | --- | --- |
| Manual | Manual | `plan`, `replan` | `replan.md` |
| Manual | Auto | `plan` | `replan.md` |
| Auto | Manual | `replan` | `replan.md` |
| Auto | Auto | None | `replan.md` |

Forgra freezes the Replan threshold when it prepares the task. If the original assessment falls below that threshold or Replan is disabled, Forgra never schedules Replan. Only Manual Plan pauses for approval, and Implement receives `plan.md`.

The accepted revision supplies `{{plan}}` during implementation, rework, refactoring and review. Both planning steps lock when Implement starts. Before then, retries preserve execution history and committed downstream models.

- **Retry Plan** reassesses the replacement, resets the Refactor override and detaches obsolete revision feedback. Plan automation governs the new original. If it no longer qualifies for Replan, Forgra removes the previous runtime Replan.
- **Retry Replan** keeps the original assessment and committed choices, including Refactor. Sending the revision back includes the current original, previous revision and your feedback. Replan automation governs the new revision.
- **Resume** uses an already saved revision without rerunning Replan or Classification. If approval publication was interrupted, the current Replan setting determines whether to ask. Resuming a completed Plan alone never schedules a revision.

Automatic Replan may retry a failure before asking for a decision. If the failure persists, Implement waits until you choose **Retry**, **Use original plan** or **Stop**. Automation never selects the original for you.

**Use original plan** marks the failed Replan `Skipped` and clears its question. An explicitly approved original proceeds directly. Without a recorded approval, the current Plan setting applies. Manual asks you to approve `plan.md` and Automatic proceeds directly. Accepting the original here never schedules another Replan.

## Refactor after Implement

New tasks freeze the editable elevated-risk prompt `workflow.plan_implement_review.refactor`. Its default contains only Objective, Authoritative Context with the full approved plan via `{{plan}}`, and Output Contract. Keep `{{plan}}` in custom templates. Project overrides and frozen snapshots can optionally use `{{implementation_result}}` for the accepted implementation artifact and `{{test_commands}}` for scheduled commands with sensitive arguments redacted. A fresh writable session checks correctness, architecture, maintainability, code size and focused tests in that order.

The risk-adjusted rating controls eligibility even with manually selected models. The 1+ and Disabled minimums alone require no classification. An unavailable rating uses 9–10. The first accepted implementation can trigger Refactor once. Rejection of Implement defers it until a round is accepted. Repairs after Tests, Review, Git or delivery go directly to Tests. A Refactor that leaves the implementation unchanged succeeds. On failure, **Continue** restores the accepted implementation only after checking HEAD and the saved diff. Unexpected edits block restoration. See [Refactor recovery](worktrees.md#refactor-recovery). Refactor previews are titled **Refactor** and approvals **Refactor Results**, with comparison labels resolved to the preceding accepted Implement or numbered Rework (`vs Implement`, `vs Rework #N`, or `vs accepted implementation` when unavailable).

## Claude Code execution

Use `claude` in a role profile, including mixed-provider workflows and automation. Automatic model and effort follow the installed CLI. Explicit choices must be advertised and confirmed for this session before submission.

Ask, Plan, Replan and continuations use restricted file inspection, questions and built-in web search. Classification, Explain, Git and diagnostics use restricted inspection. Review adds Bash without enabling direct editing tools or project customizations; shell commands can still modify files, and workflow mutation checks remain in effect. Implement, Refactor and conflict resolution run writable with project customizations loaded, and the workflow captures patches for the normal queue and isolated rehearsal.

Local Auto applies Forgra’s tool checks and prompts once for undecided requests. Provider-native Auto requests Claude’s `auto` mode on eligible writable turns, with Auto shown either way and the fallback reason recorded separately. Fallback requires a confirmed manual mode and reports the reason. Full Access selects eligible one-time approvals and never enables `bypassPermissions`.

A failed reopen needs an explicit fresh attempt. Inspect the transcript, saved answers and retained worktree before retrying an interrupted submission.

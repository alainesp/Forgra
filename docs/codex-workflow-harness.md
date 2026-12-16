# Codex Workflow Harness

This runbook covers Forgra's Codex app-server boundary. General workflow, artifact, and resume contracts live in [Workflows](workflows.md).

## Module map

The integration has two ownership levels.

### Protocol and process layer

| Module | Owns |
| --- | --- |
| `src/codex_app_server.rs` | `codex app-server --stdio` spawn, newline JSON-RPC framing, request/response matching, notifications, server-request replies, account/model/rate-limit calls, thread methods, and turn methods. |
| `src/codex_process_pool.rs` | Reusable workers, checkout serialization, owner/borrower references, environment-sensitive keys, fatal eviction, process logs, and shutdown. |
| `src/codex_semantic.rs` | Conversion of app-server notifications and requests into semantic transcript events. |
| `src/project_environment.rs` | Project environment resolution and fingerprints used in app-server worker keys. |

### Consumer and policy layer

| Module | Owns |
| --- | --- |
| `src/harness_adapters/codex_app.rs` | Workflow turns, native plan collaboration, output schemas, streaming, user input, approvals, sandbox/policy projection, usage, transcripts, and final artifact extraction. |
| `src/harness_adapters/codex_approval.rs` | Decisions for command, file-change, and permission approval requests. |
| `src/tui/codex_session.rs` | Interactive Codex tabs, resumed turns, questions, approvals, environment injection, and semantic rendering. |
| `src/harness_adapters/fake.rs` | Deterministic task-runner fake behavior. |
| `src/bin/tui_status_probe.rs`, `src/bin/tui_status_probe/` | Fake app-server protocol and end-to-end TUI scenarios. |
| `src/harness_adapters/stream_display.rs` | Presentation-only normalization of streamed JSONL/log chunks. |
| `src/harness_adapters/types/` | Shared requests, responses, streams, terminal size, and live-answer types. |

Keep a fix at the observed boundary. Protocol framing or method support belongs in `codex_app_server.rs`; worker reuse in `codex_process_pool.rs`; workflow-turn semantics in `codex_app.rs`; approval classification in `codex_approval.rs`; interactive-only behavior in `tui/codex_session.rs`; display cleanup in `stream_display.rs`.

Antigravity uses the ACP client in `src/acp.rs` and a separate [Plan interview](workflows.md#antigravity-plan-interview).

### Workflow reviews

Codex starts an ephemeral thread for each workflow Review, including manual reviews and reviews that reach the automatic rework limit. For both Codex and Antigravity, [Rework](tui.md#review-checkpoint) sends feedback to Implement. The runner uses the [frozen rework prompt](workflows.md#implementation-and-review-prompts) and the configured Implement profile. The next Review starts fresh.

### Provider contract

Checked December 15, 2026 against [OpenAI's app-server reference](https://developers.openai.com/codex/app-server/). It documents default stdio transport (`--listen stdio://`), newline framing, user-input requests and account rate limits. It describes omitting the JSON-RPC version field on the wire. [Forgra's client](../src/codex_app_server.rs) invokes `--stdio` and includes `jsonrpc` in outbound messages. Local `codex app-server --help` (codex-cli 0.177.4) confirms `--stdio` is equivalent to `--listen stdio://`. The asynchronous question format below remains unconfirmed in the public reference. Treat that format as adapter behavior and check the installed version when diagnosing compatibility.

## Real Codex first

When a regression involves planning, turn output, user-input requests, approvals, account/model/rate-limit methods, or app-server message order, reproduce it with real credentialed Codex before changing production behavior or fakes. Do not use real credentials in automated tests.

Use a disposable branch/worktree and exercise the full boundary:

1. Start `plan_implement_review` from the TUI.
2. Confirm each planning turn sets `collaborationMode.mode` to `plan`.
3. Answer any app-server user-input request through Forgra.
4. Exercise the relevant plan/review/checkpoint path.
5. Complete implementation, tests, review, and commit-message generation.
6. Deliver through the queue.
7. Verify applied task state, succeeded queue items, the expected commit, and clean `git status --short`.

After observation, encode the smallest deterministic protocol fixture and focused tests, then update the probe if the scenario is user-visible.

## App-server invariants

- All Forgra-owned Codex workflow and TUI launches use `codex app-server --stdio`. There is no alternate Codex CLI fallback.
- Messages are newline-delimited JSON-RPC 2.0. Responses, notifications, and server requests may interleave. Unknown notifications are retained as raw JSONL and ignored; unsupported server requests receive an explicit unsupported-method error.
- Markdown `WorkflowPlan` steps use native Plan collaboration mode. Only a nonempty native `plan` item can supply the artifact. A completed plan from the turn or an item notification takes precedence over `item/plan/delta` text. Assistant messages, tool output, and progress updates cannot supply a missing plan. A missing plan goes through Markdown repair, and an exhausted repair leaves Implement waiting for a valid plan.
- Structured steps send `outputSchema` and still pass local schema validation plus normal repair retry. Stream formatting never becomes the validation or extraction source.
- `serviceTier` follows the app-server request contract exactly: Standard is explicit JSON `null`, Fast is `"fast"`, and UltraFast is `"ultrafast"`. Forgra does not retry or fall back when the app-server rejects a tier.
- Blocking `item/tool/requestUserInput` batches use one Ask User dialog per question and receive one response with every requested question ID.
- Codex also sends `agentMessage` items with `delivery: "async"` and a structured `questions` array. The workflow adapter checks item start, item completion, and the turn summary. It prompts once per question in each distinct thread, turn, and item, recommends the first suggested option, and accepts custom answers in notes.
- For a live async question, Forgra interrupts the originating turn and continues processing usage and completion events. A normal completion racing the interrupt still requires answers. A question seen only in the summary needs no interrupt. After the answers are saved, a new turn on the same thread receives the questions and answers. Earlier drafts and late events from that turn cannot become the new plan.
- Supported approvals include current command-execution, file-change, and permission requests. App-server launches request on-demand user-reviewed approvals; Forgra answers according to the resolved profile policy. Unsupported request methods receive the normal JSON-RPC unsupported-method response.
- `ask_user` surfaces approval. `auto` approves direct read-only inspection, `cargo fmt --check`, and request-scoped writes that stay inside the workspace without sensitive paths or existing symlink ancestors. Build/test/package scripts, network, broad/session grants, full access, or ambiguous writes ask; escaping, dangerous, or sensitive requests are rejected. `full_access` approves supported requests.
- Live [Agent Progress](tui.md#agent-progress) uses the current thread and turn’s `thread/tokenUsage/updated` notification. Read `tokenUsage.last.totalTokens` and `tokenUsage.modelContextWindow`. Never substitute cumulative billing totals or a catalog capacity. A confirmed compaction or model change invalidates only the occupancy reading.
- `turn/plan/updated` replaces the ordered checklist, including an empty plan. This is independent of native Plan Markdown, assistant output and workflow artifacts. The ACP v1 equivalent uses `session/update` with `usage_update.used`, `usage_update.size` and structured `plan` entries. Actual plan emission by installed `agy` versions is unverified.
- These events update only the owning TUI. A new step, attempt or turn starts blank. Detaching keeps live readings and an open tab keeps its final snapshot until closed. The dialog reads in-memory state and requires no transcript or recovery changes.
- Context compaction is counted only from exact completion signals: `thread/compacted`, completed `contextCompaction` items, and completed `context_compaction` raw response items. Deduplicate by thread plus turn and emit one semantic `Context compacted` notice.
- Token usage is read from `thread/tokenUsage/updated`. Forgra records `tokenUsage.last` as one request, uses the thread cumulative total as a duplicate/gap/reset watermark, and keeps that watermark across interactive follow-ups and terminal recovery. Each record carries its thread, turn, token categories, observed model and service tier, cumulative watermark, and completeness reasons. Live snapshots are persisted before terminal success, so waiting, interruption, retry, and failure retain usage already received.
- Project environment resolution happens before worker launch. Resolution failure warns and continues without injection. A resolved environment fingerprint is part of the pool key, so incompatible environments cannot share a worker.
- Pooling is an implementation detail. Reuse must preserve request handling, approval decisions, semantic/raw transcripts, account/model/rate-limit operations, fatal-error eviction, and shutdown. Checkout access serializes use of one worker.
- Every app-server is attached to the kill-on-close process-tree container at spawn. Explicit worker shutdown terminates the entire descendant tree, waits for process exit and stderr closure, and reports failure if app-server shutdown does not complete within five seconds. The worker wrapper allows five additional seconds only for the app-server shutdown result to reach the caller. Bounded command timeout and cancellation likewise wait for termination before a retry can begin, so validation descendants cannot retain executable or artifact locks.
- Task dependencies, labels, tracker source, and subtask state belong to task metadata, not the Codex adapter.

## Implement ETA forecasts

The [attempt controller](../src/task_runner/eta.rs) observes TUI-owned Implement requests, excluding structured output repair. The runner resolves the Fast role from the workflow start or resume settings. Only one forecast can run at a time. Each request opens an ephemeral Codex thread in an independent process pool or a new Antigravity ACP session without recovery state. Fast runs read-only and cannot ask questions or obtain interactive approvals. It never steers the implementation session or changes its idle recovery.

The 64 KiB compact input budget approximates the experimental context size. It covers the rendered Implement instructions, retry feedback, elapsed active time, completed request count, recent progress, commands and short output excerpts. Failures receive priority. Only implementation events enter the context. The model estimates focused validation and likely fixes and excludes later Tests, Review and Git steps.

Require numeric JSON fields `remaining_minutes`, `remaining_requests` and `completion_percentage`. Fractions are valid. Reject negative, overflowing or malformed values and percentages above 100. Multiply remaining minutes by 2.56 for Sol 6.2 Low, 2.43 for Medium or 2.69 for High and round up once. Use the reported model and effort when available, falling back to the requested settings. The 2.56 fallback for other combinations is a heuristic without independent calibration evidence.

Both countdown and [adaptive refresh](tui.md#implement-estimates) use calibrated minutes. A forecast expires after 60 active seconds. Retry the first miss immediately, clear the countdown and wait ten active minutes after the second, then stop after the third. Success resets the miss count. Rejection or quota exhaustion disables forecasting for the attempt. Questions and provider waits freeze the clock. A result during a pause becomes visible on resume. Attempt completion cancels outstanding work and discards late results.

Only threshold qualification and invocation accounting persist. The saved threshold triggers immediate forecasts on retries, rework and restarts. Fast records under Implement carry their own provider, model, effort, usage and safe diagnostics. Price each invocation once and keep the main invocation as the step identity. Forecast prompts, predictions and transcripts stay out of task artifacts.

## Overrides and resume

`.forgra/config.json` Codex profiles may set `codex_sandbox` to `read_only`, `workspace_write`, or `danger_full_access`. The field is rejected on non-Codex profiles. When omitted, Forgra derives sandbox policy from step permissions.

Codex profiles, workflow steps and chat targets accept `"standard"`, `"fast"` and `"ultrafast"` in `codex_service_tier`. Forgra resolves the explicit override first, then the role profile, then Standard. A legacy `"codex-default"` override selects Standard explicitly. Existing histories remain unchanged.

Forgra sends the resolved `serviceTier` on `thread/start`, `thread/resume` and `turn/start`, including queued and Ask turns. Standard overrides any global Codex setting. Resume requires no `config/read`. Invocation audits and interactive turn records distinguish the requested speed from any effective tier reported by Codex. Usage tracking prefers reported tiers and uses the resolved request when tier telemetry is missing.

Model discovery checks `serviceTiers` independently for Fast (`fast` or `priority`) and UltraFast (`ultrafast`). An explicit list without a tier marks it unsupported. Missing metadata, including older caches, leaves support unknown and selectable. Only a user model edit downgrades unsupported speeds. UltraFast falls back to supported Fast or Standard, and Fast falls back to Standard. Catalog refresh, launch, resume and retry preserve saved speeds.

Workflow Git steps, queue-generated commit messages, and the TUI Git panel use the Codex Git role, which prefers `gpt-6.2-sol` with `high` effort. The Fast forecast role prefers `gpt-6.2-sol` with `low` effort. Other Codex roles prefer `gpt-6.3-astra`. Conflict resolution, Ask, Plan, and Review default to `xhigh` effort, and Implement defaults to `high`.

Every Codex `turn/start` sends `effort` and the same value in `collaborationMode.settings.reasoning_effort`. The settings include the selected model and null `developer_instructions` for built-in instructions. Workflow Plan uses native `plan` mode. All other roles explicitly select `default`. The same contract applies to question continuations, retries, rework, resumed tasks and pooled workers. Codex CLI 0.177.4 ignored thread `config.collaborationMode` and the turn parameter `reasoningEffort`. A legacy standalone Medium request ran at High. A legacy workflow xhigh request also carried the selection in its turn collaboration settings and ran at xhigh. In read-only Astra probes with a High thread default, the corrected Plan turn ran at Medium and a resumed Default turn ran at xhigh without configuration warnings.

Forgra checks explicit efforts against the target repository's model catalog, including when queue Git and conflict resolution run in isolated rehearsal directories. An unadvertised effort produces a warning and is sent unchanged. A confirmed mismatch also warns and preserves the result without retrying.

Invocation `requested_effort` records the resolved selection. Only the current turn's start response or an explicitly matching turn notification can establish `actual.effort` and summary `actual_effort`. Conflicting or ambiguous reports leave effort unknown. Before starting a live question continuation, Forgra reports any confirmed mismatch on the completed turn. Each new turn starts with empty evidence. In the probes, the public settings notification identified only the thread. The private execution metadata used to verify these probes is never read by Forgra. Thread defaults, including those in historical records, cannot verify a turn. Fast uses requested effort for ETA calibration when the effective value is unknown.

Forgra resolves model and effort independently after applying saved profiles and step overrides. An unset model takes the role’s preferred model when the catalog lists it or is empty. If a populated catalog omits the preferred model, Forgra uses its advertised default or, if none is marked, its first model. An unset effort takes the role default when supported. If the selected model lacks that effort, Forgra uses the model’s advertised default effort or `medium` if none is given. Reasoning, image, and Fast controls come from discovered capabilities, including Astra’s `max` and `ultra` efforts when advertised. Offline capabilities stay conservative.

For workflow roles with selectable approvals, the app-server request uses `approvalPolicy: on-request` and `approvalsReviewer: user`. Forgra's approval module applies the selected policy. Fast forecasts send `approvalPolicy: never` at thread and turn start and reject interaction requests.

TUI and CLI resume/retry must restore step harness, model, effort, Codex service tier, Codex sandbox, automation, skill, test-command, role-profile, serial, dependency, label, and tracker-source options. The stored graph remains the source shape, so verify effective behavior from invocation and step metadata rather than expecting runtime overrides to rewrite the graph snapshot. Invocation audits and summaries store both the requested and app-server-effective service tier. Unrecognized reported strings are preserved; missing telemetry is shown as unknown and never changes an otherwise successful turn.

Invocation audits, step summaries, interactive turns, and terminal recovery records store optional per-request usage alongside aggregate counters. Optional usage fields can be absent. Forgra leaves saved files untouched.

Forgra records numbered questions and answers beside the owning execution. Before the first live dialog opens, the pending question file already contains the rest of the batch. Each answer advances the numbered file while the task stays in `waiting_for_user`. The TUI checks that file's identity under the execution lock so a stale dialog cannot answer a later question.

For a saved workflow batch, [answer each pending question and resume](cli.md#answering-a-waiting-task). Checkpoint approval is a separate decision.

Without a live answer channel, or if the interrupt fails, Forgra saves the batch for recovery. Live continuations, resumed steps and Codex repairs use the frozen `callsite.task.question_answers` template. Resume also uses the stored graph and task options. Queue conflict recovery stores its own pending batch and retries the resolver only after all answers are available.

## Fake and probe expectations

The probe fake models the observed app-server protocol.

- It handles `initialize`, account, rate-limit, model and config reads, thread start, resume and unsubscribe, and turn start and interrupt.
- It interleaves turn notifications, completion, blocking and async questions, and approval requests.
- It returns schema-matching JSON for structured steps, native plan items for Markdown Plan steps, and assistant text for ordinary Markdown.
- Only the implementation fixture changes files.
- It records argv, thread and turn parameters, collaboration mode, sandbox, approval policy, model, effort, service tier, and prompt excerpts.
- It reports cumulative and per-request usage across turns, including cache writes.
- It validates response shapes for command, file-change, permission, and question answers.

Run broad validation with:

```powershell
cargo run --bin tui_status_probe -- --all --timeout 300
```

The probe lists the feature-gated TUI library tests. To execute them, use `cargo test-tui` separately. Follow [scheduled Tests guidance](../AGENTS.md#validation) for overlapping commands.

Use `--out-dir <path>` to choose a new or empty report directory. Inspect `report.json` or `report.md`. The exit summary passes with `required_failures: 0`. Check skipped and best-effort scenarios separately. The smaller fake adapter remains preferred for task-runner unit tests.

## Failure triage

Inspect evidence in this order:

1. `.forgra/tasks/<task-id>/task.json` for task/step state, attempts, effective invocation, worktree, execution directories, and artifact paths.
2. The relevant `<sequence>-<step>/` directory for evidence from that exact execution.
3. `stdout.log` and `stderr.log` there for raw method failures, unsupported requests, or process exit, and `transcript.md` for semantic message order and compaction/approval events.
4. `harness-invocations.json` for the effective request and invocation audit.
5. `question-NNNN.json` and numbered `answer-NNNN.json` records for pending and applied user input.
6. Numbered `revision-NNNN.json`, `rework-NNNN.json`, `test-rework-NNNN.json`, `retry-NNNN.json`, and `retry-feedback-NNNN.json` records for checkpoint and retry routing.
7. Probe snapshots and fake records for the actual rendered screen, argv, prompt, and policy.

Do not fix only the fake. When fake and real Codex differ, first make the production path correctly handle observed output, then align deterministic fixtures.

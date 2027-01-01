# Codex Workflow Harness

This runbook covers Forgra's Codex app-server boundary. General workflow, artifact, and resume contracts live in [Workflows](workflows.md).

## Assistant images

The [Model images setting](tui.md#model-images) controls display independently of capture. Auto probes at startup and falls back to blocks in tmux, on an inconclusive response or when only part of the image is visible. Blocks and Labels skip probes. In Labels mode, Forgra reads the manifest and defers loading image bytes until activation. Restart in Auto after changing terminals. Use Blocks to isolate terminal graphics problems from missing history.

For saved images, follow the v3 receipt to the exact session turn, Ask answer or step execution. The current message revision controls placement. A download link matching a verified generation uses the checked original and counts as a mention for **Copy reply**. Preserve enclosing Markdown links.

Live and replayed assistant prose can also preview local image links, reference links and external embeds without saved originals. Resolve these **current file** references on a worker without adding copies or changing transcripts. Absolute local paths and `file:///` URLs may point outside the workspace for supported images. Keep relative paths inside the authorized checkout or worktree. Check file type, extension, content and decoder limits. Reject remote paths, redirects, hard links, protected directories and unowned worktrees.

**Click** or **Ctrl+click** the preview, link text, filename hint or label to open it with the registered application. Recheck ownership and the digest before opening. A changed current file requires a fresh preview and another click. A missing or invalid image leaves the surrounding response readable.

The assistant tracker reconciles streamed text with completed items and the turn summary. Image references use the existing v3 event framing described in [Execution transcripts](workflows.md#execution-transcripts). Keep encoded image payloads out of raw JSONL, semantic events and diagnostic tails. Only assistant prose may initiate Markdown capture. The tracker publishes images at closed block boundaries and retains unfinished syntax and reference definitions until the message ends. A corrected completion updates the current placements while earlier receipts remain in history. Neither raw logs nor tool output authorize file reads.

Chat and workflow adapters accept completed `imageGeneration` items from `item/completed` and `turn/completed` for the active thread and turn. They prefer valid inline `result` bytes. A repeated item ID can supply a missing result. The completed summary establishes the relative order of the generations it lists, including any that had no earlier notification. If the summary adds a saved path after an inline result, Forgra verifies that the file matches the saved digest before associating it with the original receipt. If the summary identifies streamed prose as an asynchronous notification or question, its images leave the current reply. The earlier receipts remain in the transcript.

For a Codex file, require a local `savedPath` in the initialized Codex home's `generated_images/<thread-id>/` directory and matching completion evidence. The [v2 thread item schema](https://github.com/openai/codex/blob/main/codex-rs/app-server-protocol/schema/json/v2/ThreadListResponse.json) distinguishes a display spelling from a saved path. Display paths, URIs, attachment IDs alone, inspected images and generation inputs cannot authorize file reads. Historical replay never uses the saved provider path as authority to reopen an external file.

For an image-only response, chat and the Markdown Ask role record short references in provider order. Other workflow roles still need their usual output, including a native Plan when requested. Structured handoffs pass validation before extraction and again after transformation.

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
| `src/harness_adapters/codex_app.rs` | Workflow turns, native plan collaboration, output schemas, streaming, user input, approvals, sandbox/policy projection, usage, transcripts, and final artifact extraction. Its `codex_app/` submodules (`idle.rs`, `messages.rs`, `params.rs`, `requests.rs`, `turn.rs`, `usage.rs`) own focused parts of that work. |
| `src/harness_adapters/codex_approval.rs` | Decisions for command, file-change, and permission approval requests. |
| `src/harness_adapters/codex_questions.rs` | Async question extraction and delivery for Codex workflow turns. |
| `src/tui/codex_session.rs` | Interactive Codex tabs, resumed turns, questions, approvals, environment injection, and semantic rendering. |
| `src/codex_app_server/effort.rs` | Turn parameters and turn-specific model and effort evidence. |
| `src/tui/codex_session/steering.rs` | Interactive corrections and fallback to queued replies. |
| `src/harness_adapters/fake.rs` | Deterministic task-runner fake behavior. |
| `tests/fixtures/fake_harness.rs`, `tests/fixtures/integration.rs` | Shared executable and integration-only ACP and Doctor responses. |
| `src/harness_adapters/stream_display.rs` | Presentation-only normalization of streamed JSONL/log chunks. |
| `src/harness_adapters/types/` | Shared requests, responses, streams, terminal size, and live-answer types. |

Keep a fix at the observed boundary. Protocol framing or method support belongs in `codex_app_server.rs`; worker reuse in `codex_process_pool.rs`; workflow-turn semantics in `codex_app.rs`; approval classification in `codex_approval.rs`; interactive-only behavior in `tui/codex_session.rs`; display cleanup in `stream_display.rs`.

Antigravity, OpenCode, Claude Code, and Copilot use the shared ACP client in `src/acp.rs`, with provider-specific launch and read-only handling in `src/acp/provider.rs`, and a separate [Plan interview](workflows.md#antigravity-plan-interview). OpenCode runs only through `opencode acp`; pre-removal OpenCode records without current ACP markers are left untouched and reported as unsupported. Muse Code uses a dedicated native MSP host instead; its maintenance contract lives in [Muse Code compatibility](muse.md), not in this Codex runbook.

### Workflow reviews

Codex starts an ephemeral thread for each workflow Review, including manual reviews and reviews that reach the automatic rework limit. An empty Review offers Retry, which repeats Review alone at the configured effort. For reviews with findings on every harness, [Rework](tui.md#review-checkpoint) sends feedback to Implement. The runner uses the [frozen rework prompt](workflows.md#implementation-and-review-prompts) and the configured Implement profile. The next Review starts fresh.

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

After observation, encode the smallest deterministic protocol fixture and focused tests.

## App-server invariants

- All Forgra-owned Codex workflow and TUI launches use `codex app-server --stdio`. There is no alternate Codex CLI fallback.
- Messages are newline-delimited JSON-RPC 2.0. Responses, notifications, and server requests may interleave. Unknown notifications are retained as raw JSONL and ignored; unsupported server requests receive an explicit unsupported-method error.
- Markdown `WorkflowPlan` and Markdown `Replan` steps use native Plan collaboration mode. Only a nonempty native `plan` item can supply the artifact. A completed plan from the turn or an item notification takes precedence over `item/plan/delta` text. Assistant messages, tool output, and progress updates cannot supply a missing plan. A missing plan goes through Markdown repair, and an exhausted repair leaves Implement waiting for a valid plan.
- Structured steps send `outputSchema` and still pass local schema validation plus normal repair retry. Stream formatting never becomes the validation or extraction source.
- `serviceTier` follows the app-server request contract exactly: Standard is explicit JSON `null`, Fast is `"fast"`, and UltraFast is `"ultrafast"`. Forgra does not retry or fall back when the app-server rejects a tier.
- Blocking `item/tool/requestUserInput` batches use one question dialog per question and receive one response with every requested question ID.
- Forgra tracks assistant items within each provider turn. An async message with text and no structured questions appears as soon as it arrives. Completion and summary events fill missing text or replace earlier wording for the same item. Async items never supply workflow results, even with the `final_answer` phase. Native plans still require plan items.
- Codex also sends `agentMessage` items with `delivery: "async"` and a structured `questions` array. The workflow adapter checks item start, item completion, and the turn summary. It prompts once per question in each distinct thread, turn, and item, marks every option `recommended: false` (so `questions.auto_answer = "recommended"` does not auto-pick option 0), and accepts custom answers in notes.
- For a live async question, Forgra interrupts the originating turn and continues processing usage and completion events. A normal completion racing the interrupt still requires answers. A question seen only in the summary needs no interrupt. After the answers are saved, a new turn on the same thread receives the questions and answers. Earlier drafts and late events from that turn cannot become the new plan.
- Supported approvals include current command-execution, file-change, and permission requests. App-server launches request on-demand approvals; Forgra answers according to the resolved profile policy. Unsupported request methods receive the normal JSON-RPC unsupported-method response.
- Local `auto` approves direct read-only inspection, `cargo fmt --check`, and request-scoped writes that stay inside the workspace without sensitive paths or existing symlink ancestors. Build/test/package scripts, network, broad/session grants, full access, or ambiguous writes ask; escaping, dangerous, or sensitive requests are rejected. `full_access` approves supported requests.
- Live [Agent Progress](tui.md#agent-progress) uses the current thread and turn’s `thread/tokenUsage/updated` notification. Read `tokenUsage.last.totalTokens` and `tokenUsage.modelContextWindow`. Never substitute cumulative billing totals or a catalog capacity. A confirmed compaction or model change invalidates only the occupancy reading.
- The progress reader correlates `subAgentActivity` and `collabAgentToolCall` items by child thread ID within the parent thread and turn. Launch acknowledgements and final child states have different meanings. Child counts do not affect billing.
- Standalone chat maintenance uses `thread/compact/start`. The response can be empty. Buffer notifications across the acknowledgement, obtain the native turn ID and replay the buffered messages through the normal turn reader. Count confirmed compactions only. Wait for durable terminal success before starting queued work.
- Saved standalone chats can carry raw replay input, explicit composer selections and native thread identity. Dashboard reopening reads local data. Submission uses `thread/resume` and checks the response before sending input. The worker waits for the TUI to confirm that it saved the native identity before starting the turn. A failed resume never starts a replacement thread automatically.
- `turn/plan/updated` replaces the ordered checklist, including an empty plan. This is independent of native Plan Markdown, assistant output and workflow artifacts. The ACP v1 equivalent uses `session/update` with `usage_update.used`, `usage_update.size` and structured `plan` entries. Antigravity additionally reports its checklist as `update_steps` tool calls carrying `rawInput.steps` (`pending`, `in_progress`, `done`/`completed`), read only from the incoming tool call for the current session and prompt. Each fresh valid list replaces prior entries (an empty list clears them); malformed or unsupported statuses such as `failed` and `skipped` leave the previous checklist intact. Other ACP providers do not interpret `update_steps`. When `agy acp` does not advertise native `compaction_update`, Antigravity compaction falls back to local `transcript.jsonl` `SYSTEM CHECKPOINT` markers.
- These events update only the owning TUI. A new step, retry or chat turn starts blank. A live answer that starts another turn in the same workflow step clears the checklist and agent counts but retains the last valid context reading. Track the latest model reported by turn starts, settings updates and current-turn reroutes when deciding whether that reading still applies.
- Detaching keeps live readings and an open tab keeps its final snapshot until closed. The dialog reads in-memory state and requires no transcript or recovery changes.
- Context compaction is counted only from exact completion signals: `thread/compacted`, completed `contextCompaction` items, and completed `context_compaction` raw response items. Deduplicate by thread plus turn and emit one semantic `Context compacted` notice.
- Token usage is read from `thread/tokenUsage/updated`. Forgra records `tokenUsage.last` as one request, uses the thread cumulative total as a duplicate/gap/reset watermark, and keeps that watermark across interactive follow-ups and terminal recovery. Each record carries its thread, turn, token categories, observed model and service tier, cumulative watermark, and completeness reasons. Live snapshots are persisted before terminal success, so waiting, interruption, retry, and failure retain usage already received.
- Project environment resolution happens before worker launch. Resolution failure warns and continues without injection. A resolved environment fingerprint is part of the pool key, so incompatible environments cannot share a worker.
- Pooling is an implementation detail. Reuse must preserve request handling, approval decisions, semantic/raw transcripts, account/model/rate-limit operations, fatal-error eviction, and shutdown. Checkout access serializes use of one worker.
- Workflow checkouts remain serialized in the global pool by directory and environment. Each interactive Codex chat uses a private pool, including linked chats, background implementations, reviews and Ask continuations. The tab retains its lazy worker across turns. A reopened chat retains its new worker after validating the saved thread and directory. Cancellation interrupts checkout and is checked before initialization, log creation and submission.
- Harness Limits and reset-credit verification bound global worker checkout separately with `CODEX_LIMITS_TIMEOUT` (ten seconds). Checkout failure sends no consumption request. Provider request timeouts and workflow rate-limit checks are independent of this wait.
- Every app-server is attached to the kill-on-close process-tree container at spawn. Explicit worker shutdown terminates the entire descendant tree, waits for process exit and stderr closure, and reports failure if app-server shutdown does not complete within five seconds. The worker wrapper allows five additional seconds only for the app-server shutdown result to reach the caller. Bounded command timeout and cancellation likewise wait for termination before a retry can begin, so validation descendants cannot retain executable or artifact locks.
- Task dependencies, labels, tracker source, and subtask state belong to task metadata, not the Codex adapter.

### Live workflow corrections

[Steer in Artifacts](tui.md#steering-a-workflow-step) uses `turn/steer` with the active thread and `expectedTurnId`. Each response must match the request ID and confirm the expected turn. Corrections carry text and temporary local images without resending the skill or changing effort, permissions or the output schema. A continuation or retry gets a fresh steering channel. A missing or mismatched reply leaves the original available for manual recovery in the owning TUI.

### Workflow heartbeat

The [idle tracker](../src/harness_adapters/codex_app/idle.rs) implements [workflow inactivity](workflows.md#codex-workflow-inactivity). A credentialed read-only probe on December 21, 2026 observed `commandExecution` with `inProgress` and `completed` statuses, an item ID, `threadId` and `turnId`. During execution `thread/read` returned `thread.status.type = active`. After `turn/completed` it returned `idle`.

Check deadlines before reading more traffic. Require a matching turn for output and both scope IDs plus a nonempty call ID for tool timing. Keep transcript, usage and artifact processing independent. Identical appended chunks count separately. Compare snapshots by item and apply the same child status ordering as the TUI.

Replay the bounded prefix before applying a heartbeat decision. Resume a yielded read with its original deadline. Completion and questions take precedence, and progress invalidates the old decision. Only a confirmed active response grants grace. Zero idle timeout disables checks and zero recovery budget fails at the first deadline. Keep the consecutive count outside the turn and record each actual recovery separately, including after progress resets the count.

### Selection evidence

A workflow adapter emits a selection snapshot at turn start and when evidence changes. The runner consumes the invocation’s own event channel and publishes through the existing metadata projection. A continuation starts fresh. Only a matching turn can confirm the model or effort. Conflicting observations withdraw the affected field for the rest of that turn. A thread model is shown separately as **Thread default**. The backend identifier is distinct from the Codex workflow provider.

Keep the turn evidence independent of usage attribution, requested parameters and catalog defaults. Preserve the original audit fields when adding evidence. Use deterministic fixtures for missing, conflicting, late and continuation events.

## Overrides and resume

`.forgra/config.json` Codex profiles may set `codex_sandbox` to `read_only`, `workspace_write`, or `danger_full_access`. The field is rejected on non-Codex profiles. When omitted, Forgra derives sandbox policy from step permissions.

Codex profiles, workflow steps and chat targets accept `"standard"`, `"fast"` and `"ultrafast"` in `codex_service_tier`. Forgra resolves the explicit override first, then the role profile, then Standard. A legacy `"codex-default"` override selects Standard explicitly. Existing histories remain unchanged.

Forgra sends the resolved `serviceTier` on `thread/start`, `thread/resume` and `turn/start`, including queued and Ask turns. Standard overrides any global Codex setting. Resume requires no `config/read`. Invocation audits and interactive turn records distinguish the requested speed from any effective tier reported by Codex. Usage tracking prefers reported tiers and uses the resolved request when tier telemetry is missing.

Model discovery checks `serviceTiers` independently for Fast (`fast` or `priority`) and UltraFast (`ultrafast`). An explicit list without a tier marks it unsupported. Missing metadata, including older caches, leaves support unknown and selectable. Only a user model edit downgrades unsupported speeds. UltraFast falls back to supported Fast or Standard, and Fast falls back to Standard. Catalog refresh, launch, resume and retry preserve saved speeds.

The Classification role runs `plan_difficulty` as an auxiliary request under Plan. Codex uses default collaboration mode, both turn effort fields, conservative automatic approval and a read-only sandbox in an isolated directory. The request audit retains its own selection and Speed. A repair shares the classification transcript and leaves the main Plan invocation visible.

When Codex is selected, workflow Git steps can override the Git role. Queue-generated commit messages and the TUI Git panel independently use the Codex Git role resolved through the target project's [preset matrix](tui.md#model-presets). With the default Balance preset, Git and 1–3 work use Astra with `low`; Ask, Explain, UI Preview (`ui_preview`), and 4–6 work use Astra with `low`; 7–8 work uses Astra with `medium`; conflict resolution, Plan, Classification, Replan, Refactor, Implement 9–10 and Review 9–10 use Astra with `high`. Quality uses Astra with `medium` for Git, 1–3/Ask/Explain/UI Preview, and 4–6 work and `high` for 7–8 and 9–10 work. Cheap uses Luna with `high` for Git, 1–3/Ask/Explain/UI Preview, and 4–6 work and Astra with `low` for 7–8 and 9–10 work. Explicit profile, workflow-step, manual and repair-model selections retain their normal precedence; provider switches clear incompatible inherited settings before destination preset defaults apply. Automatic difficulty routing, Manual Implement 4–6 and Manual Review 7–8, numeric 9–10 fallback, legacy 7–8 fallback and the strict isolated Plan classifier remain unchanged. A one-time Codex Review or `/fresh` replay resolves the Review 7–8 role unless an explicit effort is saved. Explicit effort selections take precedence. See [Plan difficulty](workflows.md#plan-difficulty) for scoring and model selection.

Forgra resolves reasoning effort for the upcoming turn and sends the same value in all four places. For example, a selection of `xhigh` produces these parameters.

| RPC | Parameter | Value |
| --- | --- | --- |
| `thread/start` | `config.model_reasoning_effort` | `xhigh` |
| `thread/resume` | `config.model_reasoning_effort` | `xhigh` |
| `turn/start` | `effort` | `xhigh` |
| `turn/start` | `collaborationMode.settings.reasoning_effort` | `xhigh` |

Collaboration settings include the selected model. `WorkflowPlan` and `default` roles send null `developer_instructions` for built-in instructions, while `Replan` supplies explicit `collaborationMode.settings.developer_instructions`. Workflow Plan and Replan use native `plan` mode. All other roles explicitly select `default`. The same contract applies to question continuations, queued follow-ups, retries, rework, resumed tasks and pooled workers.

If Codex rejects the thread configuration, Forgra stops and reports the requested model, effort and redacted provider error. It never downgrades the effort, retries without the setting or replaces a thread to bypass a rejection. When a saved Ask thread is unavailable, its replacement receives the same resolved effort.

In a read-only Astra probe with Codex CLI 0.177.4, Plan ran at `medium` and Default ran at `xhigh` on the same resumed thread without configuration warnings. The resume response still reported `medium`, even though the second turn recorded `xhigh`.

An [accepted chat correction](tui.md#steering-and-recovering-chat-messages) stays in the original turn and inherits its effort. A queued follow-up starts a new turn with its saved selection after durable completion. Treat a missing steering acknowledgment as uncertain delivery and avoid automatic replay.

Forgra checks explicit efforts against the destination repository's project preset and model catalog, including when queue Git, commit-message generation and conflict resolution run in isolated rehearsal directories. The destination repository supplies the project preset even when execution occurs elsewhere, and queue role overrides and a valid workflow-provided commit message are preserved. An unadvertised effort produces a warning and is sent unchanged. A confirmed mismatch also warns and preserves the result without retrying.

Invocation `requested_effort` records the resolved selection. Only the current turn's start response or an explicitly matching turn notification can establish `actual.effort` and summary `actual_effort`. Conflicting or ambiguous reports leave effort unknown. Before starting a live question continuation, Forgra reports any confirmed mismatch on the completed turn. Each new turn starts with empty evidence. In the probes, the public settings notification identified only the thread. The private execution metadata used to verify these probes is never read by Forgra. Thread defaults, including those in historical records, cannot verify a turn.

Forgra resolves model and effort independently after applying configured profiles, task role overrides, legacy overrides, manual step settings and repair-model selections, using the target project's preset for missing fields. A supplied model without effort prefers the preset role effort through `codex_default_effort_for_model`; if the selected model lacks that effort, Forgra uses the model's advertised default effort or `medium` if none is given. A supplied effort without a model uses the preset model and retains the effort. Supplying both preserves both. Provider switches clear incompatible inherited model and effort values before preset defaults resolve. Explicit ACP Automatic and Default selections keep their existing clearing or provider-default behavior. Catalog omission never substitutes a different preset model or clears the preset effort. Reasoning, image and Fast controls come from discovered capabilities, including Astra's `max` and `ultra` efforts when advertised. Offline capabilities stay conservative. Preset resolution changes only these defaults: requested and confirmed turn-evidence requirements remain unchanged, and every turn still sends the same resolved effort in both `effort` and `collaborationMode.settings.reasoning_effort` while keeping requested and confirmed evidence separate.

[Shared approval resolution](../src/harness_adapters/approval.rs) sets `approvalPolicy: on-request` and `approvalsReviewer: auto_review` for eligible Auto launches on native-capable providers; ineligible contexts resolve to local Auto. Check the reviewer, approval policy, cwd, sandbox, network flag and additional roots in the [start](https://github.com/openai/codex/blob/rust-v0.178.0/codex-rs/app-server-protocol/schema/typescript/v2/ThreadStartResponse.ts) and [resume](https://github.com/openai/codex/blob/rust-v0.178.0/codex-rs/app-server-protocol/schema/typescript/v2/ThreadResumeResponse.ts) replies before sending input. Empty additional writable roots are normal. Send the reviewer on every turn, including continuations. Restore `user` when local Auto handles a turn. Ask continuations follow their selected chat mode and Settings chat approval rather than forcing `never` or read-only; Plan mode remains read-only.

Native escalations require a person. Never retry a [denial or timeout](https://learn.chatgpt.com/docs/sandboxing/auto-review) automatically. Correlate `item/autoApprovalReview/started` and `completed` by thread, turn and review ID even if the target is null. Keep the provider decision separate from tool execution in Markdown and JSONL. Verify redaction on replay.

For [current permissions](https://github.com/openai/codex/blob/rust-v0.178.0/codex-rs/app-server-protocol/schema/typescript/v2/AdditionalFileSystemPermissions.ts), validate each explicit filesystem write or typed write path. Denials grant an empty permissions object for the turn. Keep legacy `writeAccess` handling for older servers.

A fresh workflow request resolves model and speed from the launch policy. Review repair and approved Plan edits precede eligible diagram selections from the launch workspace, then target roles and presets. Independent launches retain their own overrides. Pending turns use the original request selection. Compare each invocation with its own requested and confirmed evidence. The original forecast remains historical. Failed workflow Git offers Retry or Stop. Retry reloads settings without discarding earlier attempts.

TUI and CLI resume/retry must preserve task-specific choices, Codex sandbox, automation, skill, test-command, role-profile, serial, dependency, label, and tracker-source options. The stored graph remains the source shape, so verify effective behavior from invocation and step metadata rather than expecting runtime overrides to rewrite the graph snapshot. Invocation audits and summaries store both the requested and app-server-effective service tier. Unrecognized reported strings are preserved; missing telemetry is shown as unknown and never changes an otherwise successful turn.

Invocation audits, step summaries, interactive turns, and terminal recovery records store optional per-request usage alongside aggregate counters. Optional usage fields can be absent. Forgra leaves saved files untouched.

Forgra records numbered questions and answers beside the owning execution. Before the first live dialog opens, the pending question file already contains the rest of the batch. Each answer advances the numbered file while the task stays in `waiting_for_user`. The TUI checks that file's identity under the execution lock so a stale dialog cannot answer a later question.

For a saved workflow batch, [answer each pending question and resume](cli.md#answering-a-waiting-task). Checkpoint approval is a separate decision.

Without a live answer channel, or if the interrupt fails, Forgra saves the batch for recovery. Live continuations, resumed steps and Codex repairs use the frozen `callsite.task.question_answers` template. Resume also uses the stored graph and task options. Queue conflict recovery stores its own pending batch and retries the resolver only after all answers are available.

## Deterministic fixtures

Library tests install the executable built by [build.rs](../tests/fixtures/build.rs) and embedded in the test binary; the CLI and ACP integration targets use the same embedded fixture for ACP and Doctor. The fixture also serves deterministic OpenCode CLI and ACP responses (`opencode models --standalone`, session config options, steering, usage, compaction, and Plan proposals). Set `FORGRA_FAKE_AGENT_RECORD` to the invocation log path and select behavior with `FORGRA_FAKE_AGENT_MODE`. Prefer the fake adapter for task-runner unit tests.

Run focused protocol regressions and use `cargo test-tui` for TUI changes. Broad live-session changes run the complete default suite (`cargo nextest run`). Follow the [scheduled Tests guidance](../AGENTS.md#validation).

## Failure triage

Inspect evidence in this order:

1. `.forgra/tasks/<task-id>/task.json` for task/step state, attempts, effective invocation, worktree, execution directories, and artifact paths.
2. The relevant `<sequence>-<step>/` directory for evidence from that exact execution.
3. `stdout.log` and `stderr.log` there for raw method failures, unsupported requests, or process exit, and `transcript.md` for semantic message order and compaction/approval events.
4. `harness-invocations.json` for the effective request and invocation audit.
5. `question-NNNN.json` and numbered `answer-NNNN.json` records for pending and applied user input.
6. Numbered `revision-NNNN.json`, `rework-NNNN.json`, `test-rework-NNNN.json`, `retry-NNNN.json`, and `retry-feedback-NNNN.json` records for checkpoint and retry routing.
7. For fixture failures, inspect the recorded arguments, working directory and prompt.

Do not fix only the fake. When fake and real Codex differ, first make the production path correctly handle observed output, then align deterministic fixtures.

## Review repair effort

Review repair records keep the selection source, original Implement baseline, model and decision reason. The Implement execution links to the numbered repair. Retries reuse the decision. A changed model triggers a fresh Auto calculation. An unavailable manual level prompts for Auto or an available level without adding the answer to the implementation prompt.

The invocation audit records the request separately from provider evidence. Codex still needs turn-specific confirmation. Antigravity uses its reported active selection when available, including for an implicit original effort. OpenCode records exact provider/model selections, reports omitted effort as provider-defaulted, and records provider-reported USD when the ACP usage update supplies it: positive open-turn readings are partial lower bounds, only confirmed terminal reports are exact, and zero is priced only on a completed turn with a confirmed final zero. OpenCode reports token usage at prompt boundaries, while the shared live character/token estimate counts observed text in memory until reported deltas cover it and prefers authoritative provider USD for the turn. Without authoritative provider USD, a confirmed exact provider-qualified model ID is priced from the reviewed bundled vendor-rate catalog with approximation markers; other models, unconfirmed identities and aggregates without confirmed model coverage stay unpriced or unknown. Interrupted turns retain any positive attributable amount as a partial lower bound and leave the next baseline unconfirmed. OpenCode settles missing terminal usage for up to 500 ms after the final prompt response without changing other ACP providers' settlement, and retains its last reported context with the active session and provider-qualified model identity across restarts, without showing it as completed-task history.



During a multi-prompt OpenCode interview, only a report covering the latest prompt can establish a final USD charge and seed the next turn. Earlier reports and untagged totals can establish a positive lower bound. The optional settlement wait ends early when the execution deadline is near.

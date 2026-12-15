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

### Provider contract

Checked December 15, 2026 against [OpenAI's app-server reference](https://developers.openai.com/codex/app-server/). It documents default stdio transport (`--listen stdio://`), newline framing, user-input requests and account rate limits. It describes omitting the JSON-RPC version field on the wire. [Forgra's client](../src/codex_app_server.rs) invokes `--stdio` and includes `jsonrpc` in outbound messages. Local `codex app-server --help` (codex-cli 0.177.4) confirms `--stdio` is equivalent to `--listen stdio://`. The asynchronous question format below remains unconfirmed in the public reference. Treat that format as adapter behavior and check the installed version when diagnosing compatibility.

## Real Codex first

When a regression involves planning, turn output, user-input requests, approvals, account/model/rate-limit methods, or app-server message order, reproduce it with real credentialed Codex before changing production behavior or fakes. Do not use real credentials in automated tests.

Use a disposable branch/worktree and exercise the full boundary:

1. Start `plan_implement_review` from the TUI.
2. Confirm the plan thread uses native `collaborationMode: plan`.
3. Answer any app-server user-input request through Forgra.
4. Exercise the relevant plan/review/checkpoint path.
5. Complete implementation, checks, review, and commit-message generation.
6. Deliver through the queue.
7. Verify applied task state, succeeded queue items, the expected commit, and clean `git status --short`.

After observation, encode the smallest deterministic protocol fixture and focused tests, then update the probe if the scenario is user-visible.

## App-server invariants

- All Forgra-owned Codex workflow and TUI launches use `codex app-server --stdio`. There is no alternate Codex CLI fallback.
- Messages are newline-delimited JSON-RPC 2.0. Responses, notifications, and server requests may interleave. Unknown notifications are retained as raw JSONL and ignored; unsupported server requests receive an explicit unsupported-method error.
- Markdown `WorkflowPlan` steps use native Plan collaboration mode. Only a nonempty native `plan` item can supply the artifact. A completed plan from the turn or an item notification takes precedence over `item/plan/delta` text. Assistant messages, tool output, and progress updates cannot supply a missing plan. A missing plan goes through Markdown repair, and an exhausted repair leaves Implement waiting for a valid plan.
- Structured steps send `outputSchema` and still pass local schema validation plus normal repair retry. Stream formatting never becomes the validation or extraction source.
- `serviceTier` follows the app-server request contract exactly: Codex default is omitted on a fresh thread, Standard is explicit JSON `null`, and Fast is `"fast"`. Forgra does not retry or fall back when the app-server rejects a tier.
- Blocking `item/tool/requestUserInput` batches use one Ask User dialog per question and receive one response with every requested question ID.
- Codex also sends `agentMessage` items with `delivery: "async"` and a structured `questions` array. The workflow adapter checks item start, item completion, and the turn summary. It prompts once per question in each distinct thread, turn, and item, recommends the first suggested option, and accepts custom answers in notes.
- For a live async question, Forgra interrupts the originating turn and continues processing usage and completion events. A normal completion racing the interrupt still requires answers. A question seen only in the summary needs no interrupt. After the answers are saved, a new turn on the same thread receives the questions and answers. Earlier drafts and late events from that turn cannot become the new plan.
- Supported approvals include current command-execution, file-change, and permission requests. App-server launches request on-demand user-reviewed approvals; Forgra answers according to the resolved profile policy. Unsupported request methods receive the normal JSON-RPC unsupported-method response.
- `ask_user` surfaces approval. `auto` approves direct read-only inspection, `cargo fmt --check`, and request-scoped writes that stay inside the workspace without sensitive paths or existing symlink ancestors. Build/test/package scripts, network, broad/session grants, full access, or ambiguous writes ask; escaping, dangerous, or sensitive requests are rejected. `full_access` approves supported requests.
- Context compaction is counted only from exact completion signals: `thread/compacted`, completed `contextCompaction` items, and completed `context_compaction` raw response items. Deduplicate by thread plus turn and emit one semantic `Context compacted` notice.
- Token usage is read from `thread/tokenUsage/updated`. Forgra records `tokenUsage.last` as one request, uses the thread cumulative total as a duplicate/gap/reset watermark, and keeps that watermark across interactive follow-ups and terminal recovery. Each record carries its thread, turn, token categories, observed model and service tier, cumulative watermark, and completeness reasons. Live snapshots are persisted before terminal success, so waiting, interruption, retry, and failure retain usage already received.
- Project environment resolution happens before worker launch. Resolution failure warns and continues without injection. A resolved environment fingerprint is part of the pool key, so incompatible environments cannot share a worker.
- Pooling is an implementation detail. Reuse must preserve request handling, approval decisions, semantic/raw transcripts, account/model/rate-limit operations, fatal-error eviction, and shutdown. Checkout access serializes use of one worker.
- Every app-server is attached to the kill-on-close process-tree container at spawn. Explicit worker shutdown terminates the entire descendant tree, waits for process exit and stderr closure, and reports failure if app-server shutdown does not complete within five seconds. The worker wrapper allows five additional seconds only for the app-server shutdown result to reach the caller. Bounded command timeout and cancellation likewise wait for termination before a retry can begin, so validation descendants cannot retain executable or artifact locks.
- Task dependencies, labels, tracker source, and subtask state belong to task metadata, not the Codex adapter.

## Implement ETA steering

The TUI scheduler marks its workflow runs. The task runner supplies the saved `eta_threshold_reached` flag only for an original Implement request or a new implementation attempt. An absent capability leaves the timer disabled. A provider that supports mid-turn input starts [EtaController](../src/harness_adapters/eta.rs) after sending the primary prompt, services its deadline in the receive loop and pauses it during provider waits. Idle recovery and cancellation retain their own deadlines. No background sender owns a session.

Codex writes [turn/steer](https://developers.openai.com/codex/app-server/#steer-an-active-turn) with the current thread and expected turn ID. The active loop tracks each steering RPC ID until its acknowledgement arrives. A delayed decline clears the countdown and stops polling even if Codex has already acknowledged a retry. The loop filters agent deltas, completed items and turn snapshots before transcript emission and final extraction. Questions discovered in the completed turn pause the clocks until the follow-up starts. When the first check and idle heartbeat coincide, Forgra records the threshold before attempting recovery so a replacement process can request an estimate immediately.

Antigravity sends another ACP `session/prompt` on the same session. The primary RPC can finish before the implementation result arrives. Once that RPC ends and the adapter has a JSON result, including a fenced result, Forgra keeps it and allows up to two seconds for outstanding ETA usage. Late steering replies cannot replace the result or extend this deadline. Steering acknowledgements do not reset idle recovery.

The prompt reports completed active minutes since controller creation and requests a separate JSON progress message. Only a complete object with the outstanding `forgra_eta` ID and an unsigned integer `remaining_minutes` qualifies. Process the closing brace strictly before the 10-minute response deadline, even if the timer has yet to fire. An acknowledgement alone leaves the request unanswered. The filter recognizes object boundaries across fragments, including adjacent estimates and results without a newline. It removes stale, duplicate and malformed tagged objects.

Calculate countdown expiry and the [adaptive refresh interval](tui.md#implement-estimates) independently from reply completion. Questions, approvals and provider waits freeze active time. A valid reply during a pause uses that frozen time and publishes the countdown on resume.

For consecutive misses, the controller sends at active minutes 0, 10 and 30 relative to the first unanswered request. At minute 20 it clears the countdown and enters cooldown. At minute 40 it disables polling. Both transitions return no prompt from `due()`. Resume the receive loop without sending an RPC, recording usage or resetting idle recovery. A valid reply resets backoff. A failed or declined steer disables polling immediately.

An ETA-only completion gets one same-session continuation with the original output requirements, even after earlier commentary. A validly shaped reply for a timed-out ID can also trigger this recovery, but cannot update the estimate or restart polling. Unknown IDs never qualify. Preserve a completed implementation result and apply normal validation. Keep steering text out of workflow prompts, transcripts and artifacts. Preserve provider accounting and redacted diagnostics.

Only threshold qualification persists in step metadata. Same-session continuations retain the controller, including disabled polling and timed-out IDs. Process replacement, retry and rework start a fresh controller that requests an estimate immediately if qualified. Countdown deadlines and clears travel through `HarnessStreamEvent::Eta` to the active task and never enter the saved transcript.

## Overrides and resume

`.forgra/config.json` Codex profiles may set `codex_sandbox` to `read_only`, `workspace_write`, or `danger_full_access`. The field is rejected on non-Codex profiles. When omitted, Forgra derives sandbox policy from step permissions.

Codex profiles may also set `codex_service_tier` to `"standard"` or `"fast"`; omission means the Codex runtime-effective default. Workflow-step and interactive targets use the same field with `"codex-default"`, `"standard"`, or `"fast"`; omission means profile default. Resolution is explicit step/session override, then role profile, then Codex's runtime-effective global setting. Flex is intentionally not selectable, though an effective tier such as Flex is retained in diagnostics when Codex reports it.

Fresh Codex threads omit `serviceTier` for Codex default. Existing interactive threads cannot safely infer that default from the original launch, so Forgra calls `config/read` for the current working directory before every resumed Codex-default turn and sends the returned runtime-effective tier; a missing global tier becomes explicit `null`. Resolution failure leaves the existing thread intact and fails the turn visibly.

Model discovery treats modern `serviceTiers` and deprecated `additionalSpeedTiers` as capability evidence. Metadata containing Fast marks it supported; explicit tier metadata without Fast marks it unsupported; absent metadata remains unknown and launchable. The UI disables Fast only for known-unsupported models. A user-driven model or harness edit resets an incompatible Fast selection, while catalog refresh and launch never rewrite stale or hand-authored configuration.

Workflow Git steps, queue-generated commit messages, and the TUI Git panel use the Codex Git role, which prefers `gpt-6.2-sol` with `high` effort. Other Codex roles prefer `gpt-6.3-astra`. Conflict resolution, Ask, Plan, and Review default to `xhigh` effort, and Implement defaults to `high`.

Forgra resolves model and effort independently after applying saved profiles and step overrides. An unset model takes the role’s preferred model when the catalog lists it or is empty. If a populated catalog omits the preferred model, Forgra uses its advertised default or, if none is marked, its first model. An unset effort takes the role default when supported. If the selected model lacks that effort, Forgra uses the model’s advertised default effort or `medium` if none is given. Reasoning, image, and Fast controls come from discovered capabilities, including Astra’s `max` and `ultra` efforts when advertised. Offline capabilities stay conservative.

Profiles also select ask/auto/full-access approval behavior. Regardless of that selection, the app-server request uses `approvalPolicy: on-request` and `approvalsReviewer: user`; Forgra's approval module decides each server request.

TUI and CLI resume/retry must restore step harness, model, effort, Codex service tier, Codex sandbox, automation, skill, check-command, role-profile, serial, dependency, label, and tracker-source options. The stored graph remains the source shape, so verify effective behavior from invocation and step metadata rather than expecting runtime overrides to rewrite the graph snapshot. Invocation audits and summaries store both the requested and app-server-effective service tier. Unrecognized reported strings are preserved; missing telemetry is shown as unknown and never changes an otherwise successful turn.

Invocation audits, step summaries, interactive turns, and terminal recovery records store optional per-request usage alongside aggregate counters. These fields are additive and default when older JSON is loaded; historical files are neither rewritten nor reconstructed from logs.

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

The probe lists the feature-gated TUI library tests. To execute them, use `cargo test-tui` separately. Follow [scheduled Checks guidance](../AGENTS.md#validation) for overlapping commands.

Use `--out-dir <path>` to choose a new or empty report directory. Inspect `report.json` or `report.md`. The exit summary passes with `required_failures: 0`. Check skipped and best-effort scenarios separately. The smaller fake adapter remains preferred for task-runner unit tests.

## Failure triage

Inspect evidence in this order:

1. `.forgra/tasks/<task-id>/task.json` for task/step state, attempts, effective invocation, worktree, execution directories, and artifact paths.
2. The relevant `<sequence>-<step>/` directory for evidence from that exact execution.
3. `stdout.log` and `stderr.log` there for raw method failures, unsupported requests, or process exit, and `transcript.md` for semantic message order and compaction/approval events.
4. `harness-invocations.json` for the effective request and invocation audit.
5. `question-NNNN.json` and numbered `answer-NNNN.json` records for pending and applied user input.
6. Numbered `revision-NNNN.json`, `rework-NNNN.json`, `check-rework-NNNN.json`, `retry-NNNN.json`, and `retry-feedback-NNNN.json` records for checkpoint and retry routing.
7. Probe snapshots and fake records for the actual rendered screen, argv, prompt, and policy.

Do not fix only the fake. When fake and real Codex differ, first make the production path correctly handle observed output, then align deterministic fixtures.

# Muse Code compatibility

Forgra uses a dedicated Muse Code MSP host for workflow and automation steps, Ask, and interactive chats. Use `muse` in harness profiles or `/muse`, `/muse-plan` and `/muse-review` in the TUI. Omitted models and efforts use `muse-ember-1.1` with `max` effort for all three presets. [CLI Doctor](cli.md) probes availability separately. A successful probe does not grant trust or establish that a turn will succeed.

In an existing project with a restricted provider list, open a role’s Harness picker in Settings and choose **Enable Muse**. This appends Muse to the project list and highlights **Muse**. Confirm again to assign that role. A new assignment starts with `muse-ember-1.1` and `max` effort from the preset. Reselecting Muse keeps explicit choices. Choosing **Automatic** for model or effort clears that explicit override so the preset pair applies again. These actions grant no permissions.

Muse onboarding presets and new Settings assignments use `muse-ember-1.1` with `max` effort for every role and preset. Selecting Muse for a workflow step in the composer is separate: it can save `muse-ember-1.1` with confirmed `max` effort from the target catalog, save Ember with automatic effort when `max` is unconfirmed, or clear overrides to inherit the Muse role when Ember is unavailable. Manual reselection and saved overrides are preserved across catalog refreshes. See [TUI model selection](tui.md#composer-workflows) and [workflow resolution](workflows.md#harness-and-runtime-resolution).

## Repository grants

On Windows, Linux and macOS, Forgra starts every native `muse serve` host with `--disable-sandbox`. There is no sandbox toggle or fallback. If the launcher rejects this flag, install a compatible Muse release before retrying. The flag leaves the approval mode, enabled tools and workspace trust unchanged.

**Shell commands run as the local user. They can access files beyond the worktree and use the network.** A workflow still runs in its isolated task worktree and goes through patch capture and queue delivery. A standalone chat runs in its selected directory.

| Operation | Shell | Direct writes | Required repository permissions |
| --- | --- | --- | --- |
| Implementation, refactoring, conflict resolution | Enabled | Enabled | `unsandboxed-shell` and, for Full Access, `workflow-full-access` |
| Writable chat | Enabled | Enabled | `unsandboxed-shell` and either `chat` or `chat-full-access` for the selected mode |
| Interactive Plan or Review with Full Access, inside Git | Enabled | Disabled | `unsandboxed-shell` and `chat-full-access` |
| Interactive Review with Ask the User or Auto, inside Git | Enabled | Disabled | `unsandboxed-shell` |
| Interactive Plan with Ask the User or Auto | Disabled | Disabled | None |
| Interactive Plan or Review with Full Access, outside Git | Disabled | Disabled | None |
| Workflow Review inside Git | Enabled | Disabled | `unsandboxed-shell` |
| Workflow Plan, Ask, Classification and restricted diagnostics | Disabled | Disabled | None |
| Discovery, usage probes and forks | Disabled | Disabled | None |

Inspect or change one grant in the repository with these commands. Add `--target PATH` to select another repository.

```powershell
forgra trust muse inspect --json
forgra trust muse grant unsandboxed-shell
forgra trust muse revoke unsandboxed-shell
```

Grants live in Git's local `info/forgra-muse-trust.json`. A verified Forgra worktree uses the owner's permissions. The shell grant defaults to off and lasts until explicitly revoked. The retired `windows-unsandboxed-workflow` grant gives no authorization. The next trust update removes that field and preserves the other grants. Run the new grant command only if you accept the exposure for all shell-enabled Muse roles in this repository.

The optional `workspace` grant enables project instructions, skills and integrations on writable runs. It is independent of shell access. The `workflow-full-access` grant covers current Full Access profiles and role mappings. Repeat that grant after changing them. An override must match the configured profile. Native tool decisions apply once and never grant repository access. Interactive Plan and Review chats never use the workflow grant: with Full Access inside Git they keep direct writes disabled, run the shell under the `allowAll` approval mode, and require `chat-full-access` with `unsandboxed-shell`; outside Git the shell is disabled, the approval mode stays `allowAll`, and no grants are required.

In Settings → General, press `m`, select a scope and press `+` to grant or `-` to revoke. At first use the owning TUI lists all missing permissions together. **Cancel** is selected initially. **Grant permission** verifies the repository and configuration again, saves the displayed permissions together and continues the waiting launch once. Invalid configuration or unreadable trust records block authorization. Cancel or Esc leaves a message unsent or stops the step with recoverable work retained. Declining Git Review stops it. Accepting a plan for implementation opens a separately authorized writable session.

CLI, automation, queue delivery and passive windows cannot approve a launch interactively. They stop at the first affected step with grant instructions. Resume or retry after reviewing permissions. Revocation blocks subsequent launches, submissions, corrections, queued replies and provider answers. It does not interrupt commands already running.

## Workflow corrections

[Steer in Artifacts](tui.md#steering-a-workflow-step) sends text to the active Muse turn with MSP `turn/steer`. Forgra rechecks the workflow authorization before dispatch and correlates the reply with the command and expected turn. Chat grants do not authorize workflow corrections. An uncertain correction is never replayed on resume or fresh-session retry.

## Tool activity in transcripts

New Muse tool activity records the exact redacted shell command when the host exposes one — the item’s explicit `commandText`, or the `command`/`cmd` field of its serialized `args` — for the `powershell`, `shell` and `bash` tools. The command is stored in transcript command metadata and shown once with the tool’s output beneath it; the tool name stays in the header. Running events carry no generated `Running <tool>` body, and completed events contain only the tool output, with no tool-name prefix. While a shell command runs, the live progress notice shows a bounded first-line preview of the command (`Running …`). When no command is exposed, a bounded redacted `displayLabel` or `bashTitle` supplies the running event’s display detail and progress notice, but it is never recorded as the command; with neither available, the running event has no generated body and the shell tool has no progress notice. Multiline commands are kept intact in expanded details. Transcripts and interactive sessions recorded before this change are deliberately left unchanged, including any existing `Running powershell` wording: only new activity uses the exact-command presentation.

## Interrupted work

If a submitted writable workflow turn is interrupted without a pending question, inspect the retained worktree before choosing **Resume** in the owning TUI. **Retry in fresh session** sends the step prompt again with the retained edits in place. The previous turn may already have run commands. **Cancel** is selected by default and keeps the interrupted record. Plan subtasks use the same recovery path.

Forgra verifies the workspace, step, model, effort and permissions before retrying. Only the sandbox setting may differ. It archives the interrupted record under the task directory before saving the fresh turn. Choosing **Retry** on an interrupted writable step requires the same confirmation, including when replacing a pending request. Unattended runs cannot confirm this retry.

After authorization, a completed workflow turn can supply its saved result and original audit for the same prompt after Forgra verifies the workspace, invocation, restrictions and model selection. Only sandbox posture may differ. Shell-disabled sessions, including pending Plan interviews, can continue across this change. Forgra never resumes a previously sandboxed shell-enabled session. Completed chats hand their conversation to a fresh session. An incompatible pending request needs an explicit retry. Writable results also require unchanged HEAD, index and worktree edits. A pending question follows the saved request path below.

Forgra saves the session, turn and pending request before presenting a workflow or queue wait. For a saved permission, submit JSON such as `{"museRequest":"REQUEST_TOKEN","index":1}` with the displayed request token and the one-based number of the desired choice. Pass the JSON to `forgra task answer <task_id> <step_id> --answer-json <json>` for a workflow or `forgra queue answer <item_id> <json>` for a delivery conflict. Generic queue confirmation cannot grant permission. Saved answers to native Muse requests contain choice positions only. Use a live TUI session for native free-text answers, notes and multi-question interviews.

For a Markdown Plan question, select **Enter answer** or **Other** and put your answer in the notes. For example, submit `{"museRequest":"REQUEST_TOKEN","index":1,"notes":"Use the existing database"}` when **Enter answer** is the first choice. Forgra stores the text in the task recovery file until it starts the next turn. Keep sensitive information out of saved answers.

A changed or expired request requires a fresh decision or explicit retry. Check retained edits before retrying an interrupted submission. Use `/fork` to branch a completed chat or `/fresh` for a new conversation if chat recovery is unavailable. Clearing a pinned model starts a new session using a conversation handoff. Images and native compaction are unavailable in this execution path.

### Persistent chat hosts and background activity

Only interactive Muse chats get a persistent host. Each open chat owns at most one `muse serve` process behind a per-chat worker: the host launches lazily on the first prompt that needs one, is reused across idle turns, and every launch carries exactly one `--disable-sandbox` with the posture resolved for that launch. An epoch counter distinguishes host generations; an event, acknowledgement, or question answer from a closed or replaced host cannot affect its successor. Workflow steps, Ask, probes, and discovery keep their existing ephemeral hosts and close them after each step exactly as before; they never consume background turns or import replies.

The saved Muse cursor in a chat recovery record remains the recovery watermark for the saved user turn. A versioned chat record beside it (`muse-chat.json`) holds the authoritative reconciliation checkpoint, the identities and delivery state of prompts Forgra itself steered into automatic turns, and durable blocked background requests. Background activity never writes the recovery record. When the chat record is absent, the recovery cursor seeds the first checkpoint. Records are atomic and validated; an invalid record blocks prompts instead of resetting.

While a host is connected, a reader keeps receiving notifications and provider requests and a writer serializes commands; responses are matched by ID and unsolicited frames fail the host rather than being discarded. Stderr drains into a bounded, secret-redacted buffer used for diagnostics on failure. `session/resume` runs when a new host attaches to the existing session, not repeatedly while the current host stays connected. At attach, an automatic turn discovered on the session is settled through the same live path: reconciliation observes it without interrupting it, answers its requests through the durable question path, and imports its completed final reply before new work starts.

One history classifier serves attach-time recovery and live reconciliation. It consumes the ordered history window, the last committed checkpoint, the saved user turn, the recorded Forgra-originated prompts, and the authoritative snapshot — never `lastTurn` alone. It returns only benign advancement, completed background replies to import, or a blocking condition. Live reconciliation runs at safe points: when an automatic turn or a detached command finishes, before a prompt is sent, and when a request stops blocking progress. It never advances across an active turn or an unresolved provider request. Late lifecycle updates to the saved turn or its backgrounded tools stay silent and never change the saved reply, which remains verified exactly as before.

Only a completed final answer from a turn whose terminal state is `completed` is imported, written to the transcript as **Muse background update** Markdown with the same redaction and image handling as live turns. Images are persisted and the transcript batch is flushed before the checkpoint advances; a crash in between is recovered by finding the stable `muse-background:<session>:<turn>:<itemId>@<revision>` identity in the transcript, skipping the import, and advancing. Background replies never create or change a saved turn, carry no retry or approval actions, and survive reload, fork, and handoff through the transcript.

An automatic turn is tracked separately from the saved user turn. While it runs or waits for input, or while a managed background command has no observed terminal result, the chat shows the existing Running presentation; the completed saved turn stays completed and its actions do not reappear. A provider approval or input request from background work uses the existing question dialog with a session/host-scoped identity, is recorded before presentation, and is never answered automatically. Authorization is rechecked off the UI thread before submitting an answer, without bundling a grant request; if the host is lost, the question stays blocked until you explicitly reconnect and answer, cancel the interrupted turn, or start fresh. An answer whose submission became uncertain is never resent.

Prompt intent is recorded at submission from what the chat shows. A prompt submitted while an automatic turn is visibly active attempts `turn/steer` into that turn: acceptance records it once as a read-only steered-prompt note tied to the background turn, and the turn's final answer still arrives as a **Muse background update**. A clean rejection queues the prompt at the front of the normal FIFO stream; an uncertain delivery becomes Unconfirmed, keeps its text, blocks later prompts from overtaking it, and requires explicit retry or discard. A normal prompt — including one submitted before an automatic turn was visible or one that caused host recovery — waits for idle and starts a normal turn; a newly appearing automatic turn never converts it into a steer. Steer is unavailable while the turn waits for provider input.

Stop remains the control for a Forgra-owned turn. With only an automatic turn active, Stop sends `turn/interrupt` for that turn. With only detached commands active, Stop asks before stopping the host, explaining that managed commands are cancelled and the session resumes later; queued prompts then pause until you explicitly submit one again. Revocation, recovery, a new prompt, or a posture check never interrupts automatic work by itself.

A host's launch specification — workspace, cwd, project environment, and resolved posture — is immutable. Model and effort changes apply per turn where Muse supports them; model resets and handoffs still require a new session and host. With an equivalent specification the host is reused after authorization checks, including restoring a missing grant through the existing consent question on a newly submitted prompt. When a new specification is needed with no active work, the old host closes only after authorization and consent, then the replacement launches once. With active work, Forgra first names the work that will stop and asks for confirmation; declining leaves the host unchanged and the prompt unsent. Queued prompts keep the posture captured at submission and drain, cancel, or return to drafts before a later prompt can change the host. A posture-changing prompt never steers the old host.

Closing the chat, exiting Forgra, `/fresh`, session replacement, and required workspace or posture changes share one teardown: with active background work the confirmation names it and states that detaching Muse cancels managed commands; teardown interrupts where appropriate, closes input, waits with bounded timeouts off the UI thread, drains diagnostics, and terminates the tree if needed. A spontaneous host failure fails the in-flight user turn through the existing recovery path without replaying input or auto-restarting; the next explicit prompt relaunches, resumes, reconciles before accepting work, and respects any blocked request. `/fresh` stops the old host first and carries no queued inputs, pending requests, or background identities into the new session. Background work is lost on close, exit, `/fresh`, or posture change — see the [Muse background commands follow-up](muse-background-commands-followup.md).

A new user message from another client (other than a recorded Forgra steer), a queued user turn, pending requests at attach, a rewritten, retracted or missing saved reply, a truncated `agentMessage` or `userMessage` item, an unavailable cursor range, or any other unaccounted event is a conflict. Continuation does not submit or skip content in that case; it restores your prompt and explains that `/fresh` is required. Workflow and Ask recovery have no interactive surface for unsolicited replies: they may absorb a benign tail, but a new assistant reply still stops continuation rather than being discarded. Existing recovery records need no migration; a chat saved at an older cursor reconciles through the current head on its next send.

Install Muse Code separately and authenticate in Muse. Forgra resolves `muse` on `PATH` first; on Windows it falls back to `%LOCALAPPDATA%\Programs\muse\muse.cmd` when the launcher is not on `PATH`. Run `muse --version` and `forgra doctor --json` from the same shell. Doctor sets `MUSE_NO_AUTO_UPDATE=1` and `MUSE_LOGIN=0` for its child processes. It leaves the configured backend, authentication and [Contributor mode](https://dev.meta.ai/docs/muse-code/subscriptions) unchanged. Contributor mode can allow Meta to use submitted content and responses for training.

In the onboarding Harness tab, **Ready** means Doctor resolved the launcher and a bounded `muse --version` check succeeded with a non-empty version line; the confirmed version is shown in the Version column. **Ready** reflects only that launcher-plus-version confirmation: it does not mean signed in, trusted, MSP-compatible, or ready to run a turn, and detection grants no permissions and never requests repository trust. If the version check fails, times out, or returns no output, Muse stays selectable as **Check Doctor** with `-` for the version and Unknown readiness; leaving and reopening the Harness tab retries the check in the background. With no resolved launcher, the row is **Missing** and cannot be selected.

Doctor starts `muse serve --disable-sandbox --no-session-log --disable-write --disable-shell` in a temporary directory with an explicit workspace root. It never requests workspace trust, enables experimental methods or attaches to a daemon. Doctor reports the sandbox policy and repository permissions separately. The flag does not apply to `muse --version` or `muse usage --json`. Workspace trust can activate repository rules, skills and integrations. Even with direct writes disabled, a shell-enabled session can run locally permitted commands and change files without a Forgra dialog.

## MSP compatibility

Durable execution and restricted probes validate each connection before sending `initialized`. The server must identify itself as `muse` and report integer schema version 1 and compatibility epoch 2. The stable `schema.fingerprint` must start with exactly `sha256:` followed by 64 ASCII hexadecimal digits. Forgra compares the digits case-insensitively. Neither the launcher version nor the experimental fingerprint can substitute for this field.

The [Muse host security model](https://meta-models.github.io/muse-code-sdk/next/guides/host-operations/#security-model) defines `sandboxAvailability` as an enforcement capability. Both `available` and `unavailable` are valid with the required launch flag. The host must report `experimentalApi: false`, an empty `grantedCapabilities` array and the requested session durability. Execution requires `durable` and enables user-input dialogs. Discovery and sessionless usage require `ephemeral` and disable those dialogs. Missing, mistyped or invalid fields stop initialization even for a known fingerprint.

| Recorded Windows release | Stable fingerprint |
| --- | --- |
| `1.5.4-R11531.1` | `sha256:2d615f67fd3e1a6f809d70d6943e761a0cb8c39b54315ee7be869c13c6dc9529` |
| `1.5.5-R11585.1` | `sha256:3021e84b1e324a9e5b68e24ad3434460aaee7c2c767f0bfe8fc862901f4b54d1` |

Other stable fingerprints pass automatically under the same checks. Only CLI Doctor adds “Previously unseen MSP fingerprint accepted under schema v1, epoch 2.” to the adapter details after successful discovery and shutdown. This notice leaves readiness, repository grants and subscription checks unchanged. Forgra does not register new fingerprints.

## Windows baseline

The original inventory used `1.5.4-R11531.1`. The [schema inventory](../tests/fixtures/muse_schema.json) records the two fingerprints, capabilities and exported method names. Reproduce it by running `muse schema generate-json-schema --out DIR` and repeating with a separate directory and `--experimental`. Compare both exports with the live initialize response. The [MSP wire guide](https://meta-models.github.io/muse-code-sdk/next/guides/msp-wire/) describes the protocol. Method availability also depends on host configuration.

| Check | Observation |
| --- | --- |
| Initialize | Schema version 1, compatibility epoch 2, sandbox available. Stable discovery requests no grantable capabilities. |
| Approval | The [sanitized echo exchange](../tests/fixtures/muse_echo.jsonl) starts without an explicit mode and gets `onRequest`. Setting `promptUnmatched` returned `completed` and the requested effective mode. A matching initial mode can yield `noop`. |
| Session | Durable echo supported read, fork and resume. The ephemeral host rejected `session/read` with -32601. A compaction attempt following interruption and fork returned -32030. |
| Models | An unscoped list was empty. A session-scoped provider catalog returned model IDs and variants. Echo can report a Meta catalog, so compare the session provider before using the list. The stable catalog lacks input modalities. |
| Selection | The signed-in host accepted `session/setModel` followed by `session/setReasoningEffort`. Admission alone cannot confirm execution. Permission profile listing and fallback changes require experimental API negotiation. |
| Usage | `session/tokenUsage` describes a model call. Use `promptTokens` for counted-once input and `usage.outputTokens` for output including reasoning. Session cumulative totals overlap these events. The cumulative cost is a provider estimate and cannot establish a billed charge. Native Muse accounting is separate from OpenCode-hosted Muse models, subscription allowances, and API-equivalent estimates. See [pricing](model-pricing.md#native-muse-code). |
| Subscription | `muse usage --json` returned schema version 1 with `allowance.asOfMs`, `window` and `weekly`. Doctor omits expired windows and rejects readings older than five minutes. |

Windows `1.5.5-R11585.1` originally reported the second stable fingerprint during restricted probing. A separate live check confirmed the same fingerprint and all initialization fields on a durable host with writes and shell disabled. The host exited successfully after `initialized` and input closure, logging `stdin_closed`. CLI Doctor also verified conservative approval mode and listed five provider models without a compatibility notice. Neither check submitted a turn.

## Subscription allowance

The TUI first runs `muse usage --json`. If it yields no valid allowance, Forgra gives a new restricted ephemeral host five seconds to initialize, answer one stable `usage/read` request without parameters and shut down. This requires no session or turn.

The stable schema defines `usage.observedAtMs`, tier, a five-hour window and weekly usage with separate reset times. An [empty result](../tests/fixtures/muse_usage_read.json) means the host has no observation for the current account. A confirmed absence from either source gives `Muse · no usage reported` once any stale windows expire. Doctor uses only the CLI for allowance data.

## Model discovery

The [TUI Doctor](tui.md#provider-readiness) looks for the launcher. A separate background refresh starts a restricted, ephemeral MSP host in a temporary workspace. It confirms the approval mode, requests the session’s provider catalog, closes input and drains output through shutdown. Each attempt has a five-second deadline. After a timeout, disconnect or matching empty catalog, the refresh waits 100 ms and tries one new host. A failure leaves previous choices in place. Muse has no built-in model list. Settings shows loading or refreshing while discovery runs. Cached choices remain available. A saved result updates open pickers immediately. Separate hints identify empty results and failures. Automatic remains available as a picker choice that clears the explicit override and inherits the preset `muse-ember-1.1` with `max` effort, and only confirmed variants for the selected model are offered alongside saved overrides.

CLI Doctor makes one restricted attempt and separately checks the version, subscription and repository grants. Neither discovery path submits a turn or grants permissions.

## Recovery evidence

The [host lifecycle](https://meta-models.github.io/muse-code-sdk/next/guides/host-operations/) matters even for durable sessions. A turn acknowledgement precedes the terminal event. An interrupt acknowledgement alone cannot confirm cancellation.

In disposable signed-in sessions a pending user-input request disappeared after closing stdin and the resumed turn was cancelled. After abrupt host termination the request remained listed but the resumed turn was failed. Neither observation establishes a resumable wait. Do not replay answers based solely on a pending list. The direct file and shell probes produced no pending approval, so approval survival remains unverified.

An [approval presentation receipt](https://meta-models.github.io/muse-code-sdk/next/guides/msp-concepts/approvals/) acknowledges display only. A decision requires the session, approval, current requirement, advertised choice and a separate [command ID](https://meta-models.github.io/muse-code-sdk/next/guides/msp-concepts/commands-and-idempotency/). Doctor never issues decisions or answers.

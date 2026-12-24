# Muse Code compatibility

Forgra uses a dedicated Muse Code MSP host for workflow and automation steps, Ask, and interactive chats. Use `muse` in harness profiles or `/muse`, `/muse-plan` and `/muse-review` in the TUI. Omitted models and efforts use Automatic for all three presets. [CLI Doctor](cli.md) probes availability separately. A successful probe does not grant trust or establish that a turn will succeed.

In an existing project with a restricted provider list, open a role’s Harness picker in Settings and choose **Enable Muse**. This appends Muse to the project list and highlights **Muse Code**. Confirm again to assign that role. A new assignment starts with Automatic model and effort. Reselecting Muse keeps explicit choices. These actions grant no permissions.

Muse onboarding presets and new Settings assignments use Automatic model and effort. Selecting Muse for a workflow step in the composer is separate: it can save `muse-ember-1.1` with confirmed `high` effort from the target catalog, save Ember with automatic effort when `high` is unconfirmed, or clear overrides to inherit the Muse role when Ember is unavailable. Manual reselection and saved overrides are preserved across catalog refreshes. See [TUI model selection](tui.md#composer-workflows) and [workflow resolution](workflows.md#harness-and-runtime-resolution).

## Repository grants

Use `forgra trust muse inspect --json` to see saved grants. Use `forgra trust muse grant SCOPE` or `forgra trust muse revoke SCOPE` with an optional `--target PATH`. In Settings → General, press `m` to inspect saved grants. Select a scope and press `+` to grant it or `-` to revoke it. The four scopes in Settings are independent.

- `workspace` enables project instructions, skills and integrations on writable runs.
- `workflow-full-access` authorizes current Full Access Muse profiles and their role mappings. Repeat the grant after changing them.
- `chat` allows ordinary writable chats. `chat-full-access` authorizes writable chats with Full Access selected.

Before starting Muse, the owning TUI asks for a missing writable chat grant or a missing or stale workflow Full Access grant. **Grant permission** saves only the displayed scope in the configuration repository and continues the waiting launch once. Workflow hosts start in the isolated task worktree. Ordinary writable workflow steps need no grant. Workspace trust stays independent.

A workflow grant covers all listed Full Access profiles and role mappings. Changing a covered profile or mapping while the dialog is open invalidates the decision. Launch again to review the new settings. An override must match the configured profile. Invalid configuration and unreadable trust records block the launch.

**Cancel** is selected initially. Enter on Cancel or Esc leaves the message unsent or the workflow stopped with its worktree retained. Resume checks current trust again. CLI, automation, queue delivery and passive windows cannot approve a launch interactively. Automatic step settings never grant permission.

Native Muse tool requests during a turn offer one-time choices. They cannot change repository grants. A saved repository grant survives later launch failures.

Ask and Plan disable direct writes and shell commands. Review disables direct writes but permits shell commands that can change files without a dialog. Review in a standalone chat operates in the checkout. Accepting a Muse plan for implementation opens a new writable session with its own trust check.

### Windows workflow shells

Muse’s Windows sandbox may spend several minutes refreshing file permissions. Its separate Windows account can also cause Git to reject a worktree with a dubious ownership error. Full Access normally leaves this sandbox enabled.

For a repository where you trust every mapped Full Access workflow profile, run `forgra trust muse grant windows-unsandboxed-workflow` after granting `workflow-full-access`. This CLI-only exception starts matching writable workflow hosts with `--disable-sandbox`. **Shell commands run as your Windows account and can access files outside the worktree and use the network.** The working directory stays in the task worktree. Chats, read-only steps, other profiles and workspace trust are unchanged.

Check the saved profile fingerprints with `forgra trust muse inspect --json`. Use `forgra trust muse revoke windows-unsandboxed-workflow` to restore sandboxing for future launches. Revoking workflow Full Access also clears the exception. Changed profiles or role mappings require fresh grants. A saved Muse turn cannot resume under a different sandbox policy.

## Interrupted work

If a submitted writable workflow turn is interrupted without a pending question, inspect the retained worktree before choosing **Resume** in the owning TUI. **Retry in fresh session** sends the step prompt again with the retained edits in place. The previous turn may already have run commands. **Cancel** is selected by default and keeps the interrupted record. This also works for a Plan subtask after enabling or revoking the [Windows sandbox exception](#windows-workflow-shells).

Forgra verifies the workspace, step, model, effort and permissions before retrying. Only the sandbox setting may differ. It archives the interrupted record under the task directory before saving the fresh turn. Unattended runs cannot confirm this retry.

A completed workflow turn can supply its saved result for the same prompt after Forgra verifies the workspace, invocation, restrictions and model selection. Writable results also require unchanged HEAD, index and worktree edits. A pending question follows the saved request path below.

Forgra saves the session, turn and pending request before presenting a workflow or queue wait. For a saved permission, submit JSON such as `{"museRequest":"REQUEST_TOKEN","index":1}` with the displayed request token and the one-based number of the desired choice. Pass the JSON to `forgra task answer <task_id> <step_id> --answer-json <json>` for a workflow or `forgra queue answer <item_id> <json>` for a delivery conflict. Generic queue confirmation cannot grant permission. Saved answers to native Muse requests contain choice positions only. Use a live TUI session for native free-text answers, notes and multi-question interviews.

For a Markdown Plan question, select **Enter answer** or **Other** and put your answer in the notes. For example, submit `{"museRequest":"REQUEST_TOKEN","index":1,"notes":"Use the existing database"}` when **Enter answer** is the first choice. Forgra stores the text in the task recovery file until it starts the next turn. Keep sensitive information out of saved answers.

A changed or expired request requires a fresh decision or explicit retry. Check retained edits before retrying an interrupted submission. Chat continuation checks the saved turn and conversation cursor. Use `/fork` to branch a completed chat or `/fresh` for a new conversation if chat recovery is unavailable. Clearing a pinned model starts a new session using a conversation handoff. Images and native compaction are unavailable in this execution path.

Install Muse Code separately and authenticate in Muse. Forgra resolves `muse` on `PATH` first; on Windows it falls back to `%LOCALAPPDATA%\Programs\muse\muse.cmd` when the launcher is not on `PATH`. Run `muse --version` and `forgra doctor --json` from the same shell. Doctor sets `MUSE_NO_AUTO_UPDATE=1` and `MUSE_LOGIN=0` for its child processes. It leaves the configured backend, authentication and [Contributor mode](https://dev.meta.ai/docs/muse-code/subscriptions) unchanged. Contributor mode can allow Meta to use submitted content and responses for training.

Doctor starts `muse serve --no-session-log --disable-write --disable-shell` in a temporary directory with an explicit workspace root. It never requests workspace trust, enables experimental methods, attaches to a daemon or disables the OS sandbox. Workspace trust can activate repository rules, skills and integrations. Even with direct writes disabled, a shell-enabled session can run locally permitted commands and change files without a Forgra dialog.

## MSP compatibility

Durable execution and restricted probes validate each connection before sending `initialized`. The server must identify itself as `muse` and report integer schema version 1 and compatibility epoch 2. The stable `schema.fingerprint` must start with exactly `sha256:` followed by 64 ASCII hexadecimal digits. Forgra compares the digits case-insensitively. Neither the launcher version nor the experimental fingerprint can substitute for this field.

The host must report an available sandbox, `experimentalApi: false`, an empty `grantedCapabilities` array and the requested session durability. Execution requires `durable` and enables user-input dialogs. Discovery and sessionless usage require `ephemeral` and disable those dialogs. Missing, mistyped or invalid fields stop initialization even for a known fingerprint.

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

The [TUI Doctor](tui.md#provider-readiness) looks for the launcher. A separate background refresh starts a restricted, ephemeral MSP host in a temporary workspace. It confirms the approval mode, requests the session’s provider catalog, closes input and drains output through shutdown. Each attempt has a five-second deadline. After a timeout, disconnect or matching empty catalog, the refresh waits 100 ms and tries one new host. A failure leaves previous choices in place. Muse has no built-in model list. Settings shows loading or refreshing while discovery runs. Cached choices remain available. A saved result updates open pickers immediately. Separate hints identify empty results and failures. Automatic remains available, and only confirmed variants for the selected model are offered alongside saved overrides.

CLI Doctor makes one restricted attempt and separately checks the version, subscription and repository grants. Neither discovery path submits a turn or grants permissions.

## Recovery evidence

The [host lifecycle](https://meta-models.github.io/muse-code-sdk/next/guides/host-operations/) matters even for durable sessions. A turn acknowledgement precedes the terminal event. An interrupt acknowledgement alone cannot confirm cancellation.

In disposable signed-in sessions a pending user-input request disappeared after closing stdin and the resumed turn was cancelled. After abrupt host termination the request remained listed but the resumed turn was failed. Neither observation establishes a resumable wait. Do not replay answers based solely on a pending list. The direct file and shell probes produced no pending approval, so approval survival remains unverified.

An [approval presentation receipt](https://meta-models.github.io/muse-code-sdk/next/guides/msp-concepts/approvals/) acknowledges display only. A decision requires the session, approval, current requirement, advertised choice and a separate [command ID](https://meta-models.github.io/muse-code-sdk/next/guides/msp-concepts/commands-and-idempotency/). Doctor never issues decisions or answers.

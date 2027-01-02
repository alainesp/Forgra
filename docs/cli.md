# CLI Reference

This page indexes the public command surface by purpose, side effects, and recovery behavior. `src/cli.rs` and the executable help are authoritative for routine arguments and flags; use `forgra --help` and `forgra <command> --help` for syntax.

## Apple silicon on macOS 26

Use a native terminal session. Check that `uname -m` prints `arm64`, `sw_vers -productVersion` starts with 26 and `rustc -Vv` reports `aarch64-apple-darwin`. Install Apple's Command Line Tools with `xcode-select --install` if Git or the linker is missing. Install native stable Rust with Cargo (Rust 1.92 minimum). Intel Macs, signed packages and a Homebrew formula are outside this release.

From the Forgra source checkout, run these commands in zsh.

```sh
git --version
cargo build --locked --release --bin forgra
export PATH="$PWD/target/release:$PATH"
forgra --help
forgra workflow list --json
forgra doctor --json
```

For future windows, add the absolute release directory and your harness executable directories to the PATH in your zsh startup files. Check `command -v forgra` and the equivalent for your harness in a fresh Terminal window. If Doctor reports a missing provider, check its installation and sign-in from that same shell. Set `SHELL=/bin/zsh` for Forgra if your inherited shell is wrong. Use a writable Git checkout and configure Git's user name and email before local delivery. See [first run](#first-run) before starting the TUI.

Maintainers can run [macOS 26](../.github/workflows/macos.yml) from GitHub Actions with **Run workflow**. The job records the tested commit and native environment, runs both Clippy and test configurations with fake harnesses, then builds and smoke-tests the release binary. It needs no provider credentials. Record [desktop checks](tui.md#macos-desktop-checklist) separately.

## First run

Install Git and Rust 1.92 or newer with Cargo. For 1.92 use the [build helper](../scripts/cargo-1.92.py) as described in the [README](../README.md). In the Forgra source checkout, run `cargo build --release --bin forgra`. Add the absolute path of its `target/release` directory to your PATH or substitute the full executable path below.

Install a harness on PATH. The default Ask role uses Codex. Run `codex login` for ChatGPT sign-in or configure [API key access](https://developers.openai.com/codex/auth/). For Antigravity, install an ACP-capable `agy`. Sign in through an interactive `agy` session or use `agy acp --login` with a **personal Google Account**. ACP reuses the cached credentials. See [Google's ACP guide](https://antigravity.google/docs/ide/extensions/acp/). For OpenCode 2, install `opencode` and run `opencode acp --help`; authenticate with `opencode auth login` if your configured provider requires it. For Muse, install the `muse` launcher and authenticate in Muse itself; Forgra resolves `muse` on `PATH` and, on Windows, `%LOCALAPPDATA%\Programs\muse\muse.cmd` as a fallback. See [Muse Code compatibility](muse.md). Forgra discovers OpenCode models with `opencode models --standalone`. Read-only OpenCode runs pass `OPENCODE_CONFIG_CONTENT` defining the Forgra-managed `forgra-readonly` agent and confirm its ACP mode before submission. For Claude Code, install the native `claude` CLI and run `claude auth login`; see [Claude Code](#claude-code). For GitHub Copilot, install Copilot CLI 1.0.129 or newer and run `copilot login`; see [Copilot startup](#copilot-startup).

Change to the Git checkout you want to inspect, with at least one commit. If using Antigravity, run `forgra tui` there and select Antigravity for the Ask role in [Settings](tui.md#configuration-boundaries). **Opening the owning TUI can start existing tasks and drain the queue immediately**, including commits and pushes. Check the selected harness and discover the public workflows.

```sh
forgra doctor --verbose
forgra workflow list --json
```

Once the selected harness is ready, ask a read-only question.

```sh
forgra ask "Where does this project define its entry points?" --target .
```

Ask sends your question directly to the Ask role in an isolated worktree based on committed HEAD. The single read-only step saves its Markdown answer to `01-ask/output.md` in the task directory. If the harness asks a question, use [the task answer command](#answering-a-waiting-task) with step ID `ask`.

To follow up on a completed answer, open its output in the TUI and choose **Continue**. This opens an [interactive chat](tui.md#composer-workflows) for that execution in Default mode with the configured Settings chat approval (`chats.default_mode_approval`), or in read-only Plan mode when you switch modes. Use `task resume` for unfinished workflow work.

Only the owning TUI in a Git project imports [global defaults](tui.md#global-defaults) from `~/.forgra/defaults.json`. Each existing project file wins in full. If defaults create `.forgra/tui.json`, setup opens the 2-tab project setup (**Git & GitHub** and **Project Tests**). Review the settings and test commands before saving, since Forgra runs the test commands locally.

Resuming a diagram task from the CLI still uses its original workspace for diagram settings and its Git target for roles. Review repair choices and approved Plan edits take priority. Clear an unavailable diagram model to inherit the target role, then retry. Pending provider answers continue the original request. Earlier forecasts and attempts stay unchanged.

CLI workflow launches resolve missing role model and effort fields from the target project's [model preset](tui.md#model-presets) in `.forgra/tui.json` → `onboarding.model_preset`. Missing files, absent onboarding sections, supported `null` sections and absent preset fields use **Balance**. A verified Forgra-managed worktree uses its owning workspace's preference; ordinary linked worktrees and independently nested repositories retain independent preferences, and an unrelated storage workspace never supplies the target's preset. Unknown values, incorrect capitalization, `null` values and incorrect types are rejected by strict validation without rewriting the source file, and launch reports the offending configuration instead of silently proceeding with Balance. Explicit saved profiles, task options, legacy overrides and historical records keep their precedence and are not rewritten. Queue commit messages and conflict recovery resolve the destination repository's preference even when rehearsing in a worktree. Muse presets resolve every role to `muse-ember-1.1` with `max` effort, and new Settings assignments inherit the same pair; composer selection of Muse can instead save confirmed catalog values such as `muse-ember-1.1` with `max`. See [model presets](tui.md#model-presets) and [runtime resolution](workflows.md#harness-and-runtime-resolution).

Before editing, review approvals and tests in [onboarding](tui.md#onboarding-and-validation). The saved workflow tests apply to launches from the TUI composer. CLI `task create` and `task run` keep the built-in Tests batch empty even after onboarding. Configured [queue tests](worktrees.md#delivery-phases) still run during delivery.

### Tool approvals

Set `approval_policy` on a role profile in `.forgra/config.json`. Existing profiles and tasks keep their values. Legacy `ask_user` and `provider_auto` values in existing files are still accepted and read as `auto`; they are never written again. Selecting `auto` uses provider-native review on providers that support it in eligible writable contexts and Forgra's local Auto checks elsewhere. Providers with native Auto may approve operations outside the workspace. **Antigravity can edit other repositories.** Review the project configuration before starting tasks. Workflow checkpoints, provider tool permissions, and sandbox enforcement are separate decisions.

| Value | Policy | Who reviews tool requests |
| --- | --- | --- |
| `auto` | Auto | The provider reviews eligible requests natively where supported and sends escalations to you; otherwise Forgra checks commands and paths locally and asks about uncertain requests. The header shows Auto either way, with the fallback reason shown separately. |
| `full_access` | Full Access | Approves supported tool requests automatically according to the configured role and provider restrictions. |

See [workflow restrictions and recovery](workflows.md#harness-and-runtime-resolution). Check the transcript for the launch warning and any fallback before retrying a stopped step.

Interactive OpenCode chats use one persistent ACP host per open tab: the process and session survive individual turns, provider background activity after `end_turn` is journaled separately (labeled **Background**, with its own usage included in session totals), and later messages steer into an active background turn when the provider advertises steering or queue behind it. Confirming a close, quit, `/clear`, `/fresh`, worktree switch, or launch-posture change stops background work; **Stop background** stops it without closing the chat. Workflows and non-chat callers keep the one-shot path.

OpenCode writable execution uses OpenCode's configured primary agent and local permissions; the transcript warns that locally allowed actions can bypass Forgra approval dialogs. OpenCode resolves Auto with Forgra's local checks and forwards undecided permission requests to Forgra dialogs, but OpenCode can still allow local actions without asking. Read-only OpenCode roles pass `OPENCODE_CONFIG_CONTENT` defining the managed `forgra-readonly` agent and require the confirmed ACP `forgra-readonly` mode before submitting a prompt. On read-only OpenCode turns, Full Access selects `allow_once` without command or directory checks and declines if that option is missing; the managed agent still denies direct edit tools, and workflow read-only file-change checks still apply.

Fix investigations remain read-only, while their follow-up conversations open in Default mode using the configured Settings chat approval (`chats.default_mode_approval`) or an explicit `/approval` choice; Plan mode stays read-only. Ordinary OpenCode Ask honors its configured approval policy; Continue runs in the actual checkout, where Default-mode shell commands can modify files.

Every native Muse MSP host uses `--disable-sandbox` on Windows, Linux and macOS. Shell commands can run as the local user, access files beyond the worktree and use the network. Writable runs pass `--trust-workspace`. Workflow Ask, workflow Plan, Classification and restricted diagnostics disable shell and direct writes. Interactive Plan and Review disable direct writes; Review enables the shell and Plan enables it with Full Access under `allowAll`. Interactive Ask continuations use their chat mode's posture: Default is writable under Settings chat approval or `/approval`, while Plan is read-only. Native Muse tool requests offer one-time choices. Saved Muse workflow answers use `forgra task answer <task_id> <step_id> --answer-json <json>` with the displayed request token and a one-based choice index, for example `{"museRequest":"REQUEST_TOKEN","index":1}`; generic `queue confirm` cannot answer a Muse permission. See [Muse Code compatibility](muse.md#permissions-and-sandbox-posture).

## Side-effect classes

| Class | Meaning |
| --- | --- |
| Inspect | Reads repository, runtime, or remote state without intentional mutation. |
| Local | Writes `.forgra/` state. |
| Prepare | Creates durable Backlog or queued task metadata without starting workflow execution. |
| Run | Executes workflow, harness, or tool work in task worktrees and writes runtime state. |
| Enqueue | Creates or changes queue items; it does not itself apply a patch. |
| Queue mutation | Drains queue work and may commit to the target, push a branch, or publish a pull request. |
| Direct target | Writes the target checkout without the normal delivery queue. This is intentionally rare. |
| Remote mutation | Creates or updates a remote service object. |

Commands discover the nearest git or Forgra state root from the current directory unless `--target` supplies the target. Every workflow execution still requires a git repository, including read-only workflows.

Task, queue item and Backlog IDs are UUIDs. Step IDs such as `plan` come from the saved graph. Use `--json` for structured output where listed by help. `task cleanup`, `queue logs` and `automation reset` have text output only.

## Entry and diagnostics

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra` | Launches the TUI when stdin/stdout are interactive, otherwise prints help and fails. **Local / Run / Queue mutation / Direct target.** | On startup the owner restores eligible tasks and drains runnable queue items. It can commit or push without further input. A second TUI can open [passively](tui.md#startup-and-restoration). |
| `forgra tui` | Explicit TUI launch. **Local / Run / Queue mutation / Direct target.** | Same automatic task execution and queue draining as `forgra`. Explicit Git actions and user-directed terminal commands can also change the target. Deleting untracked files through the Git UI requires confirmation. |
| `forgra doctor` | Reports command, harness, and recent-crash diagnostics. **Inspect.** | `--json` is machine-readable. `--verbose` adds identity detail. The Codex probe starts or borrows an app-server and reads account status. |

## Workflows and tasks

For Antigravity, doctor checks that `agy acp --help` succeeds. For OpenCode, doctor checks `opencode acp --help`, confirms the ACP v1 handshake for readiness, and reports its ACP adapter detail. A handshake that requires authentication reports attention; an unverified handshake stays unknown. See [First run](#first-run).

For [Muse](muse.md), TUI Doctor (`src/doctor.rs` `check_muse_harness`) looks on PATH, then checks `%LOCALAPPDATA%\Programs\muse\muse.cmd` on Windows as a fallback, and reports available only when a bounded `muse --version` probe succeeds with a non-empty version (`ok`, `"available": true`); a resolved launcher without a confirmed version shows `check`. CLI Doctor (`forgra doctor` via `crate::muse::diagnose`) is stricter: it runs the live restricted MSP probe and a 5-second `muse usage --json` check, and reports `"available": true` (`ok`) only when both MSP discovery and current subscription evidence succeed. Its `auth` field reports `"Current subscription verified, inference access unverified"`, `"unknown (no current Muse subscription evidence)"`, or `"unknown"`. Launcher availability alone is not turn readiness. This check can contact the configured provider to read models and allowances. It submits no inference request.

Codex availability and sign-in are separate. When `account/read` returns no account and `requiresOpenaiAuth` is false, the configuration can run without an OpenAI account. Inconclusive checks show unknown readiness. The owning TUI also uses the bounded `agy usage --json` quota check during onboarding and **Refresh providers**. See [Provider readiness](tui.md#provider-readiness).

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra workflow list` | Lists public workflows and, with `--json`, their input schemas. **Inspect.** | Hidden support workflows are omitted. |
| `forgra task create <workflow_id> --user-prompt <text> --target <path>` | Creates a `Backlog` task without starting it. **Prepare** (and **Remote mutation** when auto-creating a tracker issue). | Persists input, dependencies, labels, and runtime options; `--jobs` defaults to `1`. For `plan_implement_review`, automatically creates an unclaimed remote issue in the enabled default tracker when `create_for_local_tasks` is enabled; pass `--no-tracker` to opt out (persisted on the task). Creation warnings print to stderr without failing creation. |
| `forgra task run <workflow_id> --user-prompt <text> --target <path>` | Prepares and immediately runs a task. **Run**, then possibly **Enqueue** (and **Remote mutation** when auto-creating/claiming a tracker issue). | Non-empty changes produce root `final.patch` for queued delivery. Check [delivery state](worktrees.md#delivery-phases) separately from task completion. For `plan_implement_review`, automatically creates and claims a remote issue inline before execution unless `--no-tracker` is passed; remote errors warn on stderr without blocking execution. |
| `forgra task stop <task_id>` | Stops an idle checkout owner, removes its launch manifest and releases its hold. **Local.** | Retains the task and work. Requires the execution lock and no outstanding delivery. Cancel pending delivery through the queue. |
| `forgra task release-orphan <task_id>` | Removes a verified orphan ownership record from the target checkout. **Local.** | Requires an accessible owning workspace, absent task directory, free execution lease, no outstanding delivery and no queue drain lock. |
| `forgra task start <task_id>` | Starts a prepared Backlog, queued or dependency-waiting task. **Run**, then possibly **Enqueue** (and **Remote mutation** when verifying/claiming or auto-creating a tracker issue). | Reuses the task ID and restores the durable `TaskOptions` snapshot. For a tracker-linked Backlog item, verifies remote backlog eligibility and claims on start, refusing ineligible or unreachable issues with an error unless `--no-tracker` is passed. For an unlinked `plan_implement_review` Backlog item without persisted `--no-tracker`, auto-creates and claims a remote issue unless `--no-tracker` is passed. |
| `forgra task status <task_id>` | Shows compact task status. **Inspect.** | JSON returns task metadata. |
| `forgra task show <task_id>` | Shows full task metadata. **Inspect.** | Output is JSON with or without the accepted `--json` flag. For a saved blocked worktree, `worktree_recovery.folder` points to the editable files. |
| `forgra task resume <task_id> --conflict-review-only` | Prepares a saved extra-changes review. **Local.** | May restore an isolated worktree. Never runs the resolver, workflow tests or delivery. |
| `forgra task resume <task_id>` | Resumes incomplete, waiting, stopped, or actionable blocked work. **Run**, then possibly **Enqueue**. | Restores runtime options. A still-waiting resume does not refresh the retained worktree until executable work is reachable. |
| `forgra task answer <task_id> <step_id>` | Records one decision. **Local**. Checkpoint acceptance or rejection also triggers **Run**, then possibly **Enqueue**. | Choose one answer form below. Use `task show` to identify the pending step. |
| `forgra task retry-step <task_id> <step_id>` | Retries the requested step and continues unfinished work. **Run**, then possibly **Enqueue**. | Keeps earlier attempts and task-specific choices. Fresh attempts reload eligible model settings. Retrying blocked failed Tests can restart Implement and its descendants. |
| `forgra task label add <task_id> <labels>...` | Adds normalized labels. **Local.** | Deduplicates case-insensitively and keeps the first spelling. |
| `forgra task label remove <task_id> <labels>...` | Removes matching labels. **Local.** | Matches case-insensitively. |
| `forgra task label set <task_id> <labels>...` | Replaces all labels. **Local.** | Requires at least one label. Use clear to remove all. |
| `forgra task label clear <task_id>` | Clears task labels. **Local.** | Uses the same metadata-preserving write path as other label edits. |
| `forgra task cleanup` | Use exactly one of `--task <task_id>` to remove a single record or `--older-than <duration>` to remove eligible older records. Durations are positive whole numbers ending in `s`, `m`, `h`, or `d`. **Local.** | Normal cleanup refuses running tasks and tasks with an active execution owner. Age cleanup skips both and checks `updated_at` plus recent Ask chat activity. Removing a task also deletes its local conversations and attachments. Only `--task` accepts `--force`, which may remove an actively owned record but preserves its pooled lease. Worktree directories are retained. Save any needed [blocked-task recovery files](worktrees.md#retention-and-cleanup) outside the task record first. |
| `forgra task commit <task_id>` | Queues current-branch delivery of the task's root `final.patch`. **Enqueue.** | Adds required remote sync first, deduplicates in-flight delivery, and rejects missing, blocked, child-subtask, patchless, or already delivered work. |
| `forgra task pr create <task_id>` | Requests GitHub pull-request delivery of the task's root `final.patch`, with branch naming deferred to delivery. **Enqueue.** | An in-flight delivery keeps its destination, even if the command reports a proposed PR branch. Reports a proposed branch only when a valid workflow commit message already exists (`null` in JSON otherwise, with a deferred-branch message in text output). Check `queue show` for the returned ID. Pushing and PR creation happen only when a worker drains a PR item. |
| `forgra ask <prompt>` | Runs the public read-only `ask` workflow and prints the latest `ask` execution's `output.md`. **Run.** | Target defaults to the current directory but must resolve to git. Before completion it prints task status. JSON includes `task_id`, `status`, `task_dir` and nullable `answer` and `artifact`. |

Both `task create` and `task run` accept `--input-file <path>` for additional JSON, repeated `--label` and `--depends-on` flags, `--no-tracker`, and `--jobs` (default `1`); `task start` also accepts `--no-tracker`; `forgra ask` accepts repeated `--depends-on` and `--label` flags (and never auto-creates tracker issues). Run `task start` from the task’s repository. See [execution order](workflows.md#task-lifecycle) and [automatic issue creation](connectors.md#automatic-issue-creation-for-local-tasks).

Use the exact current step ID from `forgra task show <task_id>` for retry and answer operations. Workspace scans report skipped counts and paths separately from successful JSON output. Direct access reports unsupported formats. Malformed JSON may be quarantined. Unsupported records remain untouched and block dependent tasks.

Use `forgra task retry-step <task_id> ask` to answer the original question again. The new execution gets its own directory and earlier answers stay on disk.

Existing tasks keep their saved workflow tests on start, resume, and retry. Changing `queue.tests` affects [delivery](worktrees.md#delivery-phases). To run different workflow tests, edit the **Tests** commands in the [TUI composer](workflows.md#built-in-workflows) and launch a fresh task there.

### Answering a waiting task

For an ordinary task with a verified empty Implement or Rework report, use `forgra task answer <task_id> implement --accept` to finish without delivery. Use `--reject` with optional feedback for numbered Rework or `--dismiss` to stop. After completion, retry `implement` to reopen downstream steps. Direct retries of Tests, Review and Git are unavailable while the empty result is active.

For a task blocked by extra resolver edits, run `forgra task resume <task_id> --conflict-review-only` to prepare or display the review without starting execution. Text output includes the saved diff. Inspect the proposal before using `forgra task answer <task_id> <step_id> --accept`. Use `--reject` with optional feedback for a fresh attempt within the original scope or `--dismiss` to stop. [Review rules](worktrees.md#reviewing-extra-conflict-changes) apply in Auto mode too.

After dismissal, `--conflict-review-only` displays the saved diff and leaves the task blocked. If the proposal is missing or damaged, use `--reject` to replay the verified original input. For a dismissed proposal with damaged evidence, you can also use `forgra task retry-step <task_id> <step_id>`. If the original input cannot be verified, the task stays paused for manual recovery.

- Set `review.max_auto_reworks` in the target repository’s `.forgra/config.json` to an integer from 0 to 3 (default 1). For example, `{"review":{"max_auto_reworks":2}}` lets each Auto Review step request two automatic reworks before the next blocking result opens a checkpoint. Zero asks immediately on a blocking result. Passing results advance automatically. Tasks keep the value saved at launch or queue time across retries and resumes.
- Set `review.minimum_impact` in the target repository’s `.forgra/config.json` to `low`, `medium` (default), `high` or `disabled`. For example, `{"review":{"minimum_impact":"high"}}` makes only High findings blocking on new launches. With `disabled`, successful Tests proceed directly to Git on new launches. Forgra skips the built-in Review step and rejects explicit retries of that step. Existing tasks keep their [saved minimum](workflows.md#implementation-and-review-prompts). Saving global defaults includes `review.minimum_impact`.
- Set `questions.auto_answer` in the target repository’s `.forgra/config.json` to `"recommended"` (default `"wait_for_user"`) to automatically answer eligible non-sensitive model questions with an explicit recommendation during headless CLI runs. Permissions, checkpoints, Forgra control prompts, and sensitive or free-text questions still wait.
- Set `review.rework_effort` in the target repository’s `.forgra/config.json` to `"same"` (default), `"adaptive"`, or `"always_higher"` alongside `review.max_auto_reworks` and `review.minimum_impact` to control the Implement effort used for Review repairs. See [Review repair effort](workflows.md#review-repair-effort).
- For `plan_implement_review`, task JSON lists `rework-1`, `rework-2` and later rounds between Implement and Tests. Use the current ID with `task answer` or `task retry-step`. The shortcut `implement` selects the latest round. Historical numbered IDs are read-only.

- Outside [Plan subtask groups](#plan-subtask-groups), checkpoint decisions with `--accept`, `--reject [feedback]` and `--reject-file <path>` invoke resume immediately after recording the decision. Rejection requests revision, retry or rework. Ordinary Git conflict checkpoints do not accept rejection. **Review Extra Changes** also supports `--reject [feedback]` to retry with the original paths. Accepting an eligible non-Git, non-Plan failure skips the step. A failed Git tool or a failed Plan checkpoint refuses `--accept` without resuming; a failed Plan cannot be skipped. Use `--reject [feedback]` or `--reject-file <path>` to retry, or `--dismiss` to stop. A failed Replan is excluded from this Plan restriction and still accepts the original-plan fallback. For Review, `--accept` succeeds when no finding meets the task’s saved minimum. A blocking review needs the explicit TUI override or rework. With findings present, `--reject` sends qualifying findings plus your feedback to Implement. Supply nonblank feedback if all findings are optional. With no findings, `--reject` retries Review alone at its configured effort. `--dismiss` leaves the task blocked.
- For an ask-user step or a saved harness question, use `--answer-json <json>` or `--answer-file <path>` with a JSON value matching the question. The task stays waiting while questions remain and becomes `Stopped` after the final answer. For Plan groups, continue in the owning TUI. Otherwise run `forgra task resume <task_id>`. A live TUI worker can continue directly when answered in its dialog.
- For a delivery conflict use [queue answer](#queue-and-worktrees). A queue worker processes the pending item.

New task records use the execution-v1 layout: required root `task.json`, optional root `final.patch` and launch metadata, and execution directories created only when their first non-empty file is written. Workflow execution, dependencies, answers, and retry semantics are canonical in [Workflows](workflows.md). Isolation and delivery are canonical in [Worktrees](worktrees.md).

## Queue and worktrees

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra queue list` | Lists queue items and phases. **Inspect.** | Does not drain work. |
| `forgra queue show <item_id>` | Shows persisted queue state. **Inspect.** | Text output includes blocked/conflict recovery guidance; JSON is the raw item. |
| `forgra queue logs <item_id>` | Prints retained queue logs. **Inspect.** | No JSON form. |
| `forgra queue retry <item_id>` | Returns an item to pending. **Local.** | Does not drain it; the TUI queue worker or automation operator performs execution. |
| `forgra queue confirm <item_id>` | Approves a high-risk Git operation in `ConfirmationRequired`. **Local.** | In `WaitingForUser` it submits fixed confirmation text. Use it only when that text answers the question. Saved ACP permissions (Antigravity, OpenCode, Claude Code, or Copilot) and structured forms require `queue answer`. Muse permissions also require `queue answer`. |
| `forgra queue answer [--json] <ITEM_ID> <ANSWER>...` | Answers the current queue question in `WaitingForUser`. **Local.** | Supply non-empty text, an offered permission ID or schema-valid JSON for a form. Only the last answer returns the item to pending. Neither answer nor confirm drains it. For a Muse conflict, pass JSON with the current queue request’s `museRequest` token and one-based `index`. See [conflict recovery](worktrees.md#conflict-recovery) and [Muse answers](muse.md#interrupted-work). |
| `forgra queue cancel <item_id>` | Cancels a non-running item. **Local.** | Preserves audit metadata and performs the queue store's retained conflict-lease cleanup. |
| `forgra worktree list` | Inventories pooled and per-task worktrees. **Inspect.** | Reports active, retained, idle, and reclaimable idle state. |
| `forgra worktree prune` | Removes idle pooled slots and their Git registrations. **Local** or **Inspect** with `--dry-run`. | `--dry-run` only reports. Active, leased, retained, waiting, and per-task worktrees are never candidates. |

Queue execution is intentionally not exposed as a general manual drain command. The TUI and `automation run` own queue draining. See [Worktrees](worktrees.md).

## Connectors

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra github sync` | Syncs the configured GitHub tracker connector through the GitHub CLI (`gh`, authenticated with `gh auth login`). **Inspect / Local / Prepare.** | A missing or disabled connector returns a disabled report without resolving or invoking `gh`. Enabled sync can update Backlog state and prepare auto-start tasks. TUI sync covers all enabled tracker providers. |
| `forgra github issue create --backlog-id <id>` | Creates or returns a GitHub issue for a local Backlog item through the GitHub CLI (`gh`, authenticated with `gh auth login`). **Remote mutation / Local.** | The CLI resolves `gh` up front even for an existing GitHub link. It reuses that link and refuses a different provider’s link. See [concurrent creation](connectors.md#concurrent-changes). |

Configuration, authentication, untrusted issue handling, and publication are canonical in [Connectors](connectors.md).

## Automation

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra automation run` | Runs one automation cycle with `--once`, or polls while enabled. **Prepare / Run / Queue mutation.** | Holds the operator lock. A disabled cycle only records evaluation time. An enabled cycle recovers prepared launches, evaluates triggers, executes within automation concurrency, reconciles delivery, and drains the queue. |
| `forgra automation status` | Reports config, rule state, and lock state. **Inspect.** | Lock state distinguishes unlocked, active, and stale with diagnostics. |
| `forgra automation reset --rule <id>` | Clears durable fire/error/due state for a rule, or one fire key. **Local.** | Use `--fire-key <key>` for a single fire. Acquires the operator lock and fails while an active operator owns it. |
| `forgra automation unlock --force` | Removes a stale operator lock. **Local.** | `--force` is required, active locks are refused, and no process is killed. |

Prompt-catalog load or fallback warnings captured while automation prepares a task are stored in `prompt_snapshot.warnings`; queue items expose the corresponding warnings in their normal status and JSON output.

See [Automation](automation.md) for trigger, recovery, concurrency, and failure semantics.

## Resolving a Git wait

A [checkout wait](worktrees.md#checkout-delivery-coordination) concerns direct prerequisites, including recorded serial predecessors. Independent launches can proceed. A deferred run, start, resume or retry exits unsuccessfully and identifies the blocking task and workspace. Task preparation and answer persistence remain available. After saving an answer, use `forgra task resume <task_id>` once delivery clears. In the owning workspace, resume the blocker or use `forgra task stop <task_id>` to stop an idle blocker while retaining its work. For a stopped subtask group awaiting delivery, use `forgra task resume <parent_task_id>` to enqueue its saved aggregate patch without rerunning children. For outstanding deliveries use `forgra queue cancel <item_id>`. Explicit queue retry restores the pause. From the target checkout, `forgra task release-orphan <task_id>` checks that the task directory is absent and no execution or delivery owner remains. Restore access to the owning workspace before attempting recovery.

## Claude Code

Install the native `claude` CLI on PATH and run `claude auth login`. Claude Code manages credentials. `forgra doctor --json` checks the version, [restricted mode and tool flags](https://code.claude.com/docs/en/cli-reference), sign-in and a disposable session through the embedded ACP v1 adapter. Forgra requires version 2.1.248 or newer and stops before submitting a prompt if it cannot confirm the required controls. Use `claude` for the harness identifier.

Writable runs load project configuration, hooks, integrations and skills. Review gains shell access and keeps project customization disabled; **shell commands can change files**, including the checkout in Review chat. Claude can still deny tools, and questions stay interactive.

### Optional authenticated smoke test

In a disposable Git repository with one committed README, run Doctor and select Claude Code in onboarding. Ask for a summary of the README, close and reopen the chat, then ask a follow-up. Run a small Plan through Git with Auto and a configured test command, then inspect the queue, patch and `git status --short`. Check the chat history and Harness Limits. Use a disposable remote if exercising publication.

## Copilot startup

Install GitHub Copilot CLI 1.0.129 or a compatible later stable version on PATH. Run `copilot login` outside Forgra or configure a native model provider. Run `forgra doctor --json` to distinguish executable discovery, ACP readiness and model availability. The GitHub connector is independent.

Set a role's harness to `copilot` and select an advertised model. See [Copilot configuration and restrictions](copilot.md). Shell commands may run unsandboxed on writable sessions.

## OpenCode diagnostics and profiles

Run `forgra doctor --json` to inspect executable availability, version, ACP command availability and cached discovery. A model list does not prove access to a provider. Sign in externally with `opencode auth login`. Forgra never requests login credentials.

A writable OpenCode harness profile accepts an optional `opencode_agent` string. For example, `{"harness":"opencode","opencode_agent":"build","model":"provider/model"}` selects an advertised primary agent. Omitting the agent leaves selection to OpenCode. See [OpenCode recovery](workflows.md#opencode-selection-and-stalled-turns).

## Replan eligibility

Set the threshold in `.forgra/config.json` before preparing a task.

```json
{
  "replan": {
    "minimum_difficulty": "high"
  }
}
```

Choose `low` for every plan, `medium` for scores 4–10, `high` for 7–10, `xhigh` for 9–10 or `disabled` (default) to skip Replan. A missing `replan` section or `minimum_difficulty` field also means `disabled`; enable Replan in Settings under **Preferences → Workflow → Minimum replan difficulty** or with this configuration. Set `classification.enabled` to `false` (default `true`) to skip classification entirely: automatic Implement/Review and Replan/Refactor route through the `9–10` fallback (`7–8` on legacy tasks), and Plan subtasks do not run.

Plan and Replan default to Manual. Each Automatic setting skips only its own approval. For a planning approval, check JSON `pending_step_id` to choose the command.

- `plan` means the original is waiting. Run `forgra task answer <task_id> plan --accept` to schedule an eligible Replan or proceed with the original.
- `replan` means the revision is waiting. Run `forgra task answer <task_id> replan --accept` to proceed with `replan.md`.

At a **Replan failure**, the same `replan --accept` command chooses the original. Automatic Replan may retry before asking for recovery. If the original has no recorded approval, Manual Plan asks for one at `plan`. See [Plan and Replan approval](workflows.md#plan-and-replan-approval).

Task-wide overrides take precedence over live Dashboard settings, then saved step settings and frozen workflow defaults. Changing automation leaves pending questions open. Dashboard model and Refactor selections persist through Replan. Use the owning TUI to run sequential subtasks instead of parent Replan. Retrying Plan reassesses eligibility and resets the Refactor override. Retrying Replan preserves the original rating. Both planning steps lock when Implement starts.

## Refactor eligibility

Set `refactor.minimum_difficulty` in `.forgra/config.json` to `low` (all), `medium` (4+), `high` (7+, default), `xhigh` (9+) or `disabled`. CLI and automatic Plan approvals use the threshold saved at task preparation. Refactor defaults to Auto. For a manual checkpoint use `forgra task answer <task_id> refactor --accept`. An explicit retry is unavailable once Tests starts.

## Plan subtask groups

Inspect the original task and its children with the ordinary task commands. The owning TUI coordinates execution, recovery and integration. Saving an approval or rejection for a group member leaves continuation to the TUI. Use the original task ID for delivery and for downstream dependencies. Set `subtasks.minimum_difficulty` in `.forgra/config.json` to `low`, `medium`, `high`, `xhigh`, or `disabled` (default `disabled`) to control when Auto Plan splits before an eligible Replan; Manual Plan approval retains explicit splitting at any threshold.

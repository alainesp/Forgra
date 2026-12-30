# Forgra

Forgra is a Rust CLI and terminal workspace for AI coding with **Codex**, **Antigravity**, **OpenCode**, **Muse**, and **Claude Code**. Ask questions about a repository, chat with an agent, or take a change from a plan to a reviewed patch.

You can **[automate almost the entire development process](#integrations-and-automation)**. Forgra can pick up a labeled issue, plan and implement a change, run configured tests, review the patch, fix findings, and open a GitHub pull request. You choose which steps need your approval.

**v0.1.0 · Early beta** · Windows, Linux, and [macOS 26 on Apple silicon](docs/cli.md#apple-silicon-on-macos-26)

[Features](#key-features) · [Quick start](#quick-start) · [Workflows](#built-in-workflows) · [CLI](#cli-examples) · [Terminal workspace](#terminal-workspace) · [Permissions](#tool-approvals-and-trust) · [Guides](#documentation)

[![Forgra dashboard showing the file explorer, active and completed tasks, and the workflow from Plan through Git](docs/images/forgra.png)](docs/images/forgra.png)

## Key features

### Smart assistance

- **[Explain before you answer](docs/tui.md#explain-a-question)** — Unsure whether to run database migrations at startup or manually? Click **Explain** in the **Question** dialog. A separate read-only agent can inspect your code and explain each option's trade-offs. Your selection and draft stay intact.
- **[Automatic model selection](docs/workflows.md#plan-difficulty)** — Forgra rates a plan's difficulty from **1 to 10**, then selects the model and reasoning effort for implementation and review independently. Open **Why this rating?** to see the score breakdown and the proposed models.
- **[Adaptive review rework](docs/workflows.md#review-repair-effort)** — Select the findings you want fixed. Adaptive mode can raise the implementing agent's reasoning effort for several serious findings or a High finding that recurs after a fix. Simple repairs return to the original effort.
- **[Test discovery and repair](#open-your-project)** — Forgra suggests project checks and verifies them locally with your approval. If a workflow test later fails, Forgra can send the failure details back to the agent, then rerun the checks after the fix.

### From a question to a pull request

- **[Chat and planning](#terminal-workspace)** — Ask how a module works, follow up on the answer, then use `/plan` to sketch a change. Send the approved plan to a new workflow without rewriting the request.
- **[Resumable workflows](#built-in-workflows)** — Mix providers between steps, such as Codex implementing a change and Antigravity, OpenCode, or Muse reviewing it against the approved plan. Resume interrupted work with the original prompts, settings, and history.
- **[Isolated Git delivery](#delivery-and-recovery)** — Run tasks in parallel in separate [Git worktrees](docs/worktrees.md#isolation). The queue rehearses each patch against the latest target commit and runs configured checks before committing or opening a pull request.
- **[Batch tasks and code audits](#run-a-workflow-across-many-items)** — Use `/for-each` to add email validation to several forms with one prompt. For a combined report across modules, run `/audit-codebase` and send selected findings to Backlog.
- **[Usage and cost charts](docs/tui.md#charts-contract)** — Check provider quotas as you work. Compare token usage, estimated costs, and code changes by task, model, or workflow.
- **[Issue tracking and automation](#integrations-and-automation)** — Sync GitHub Issues, Linear, or Jira with Backlog. Start workflows on a schedule or when an issue matches your label filters.

<details>
<summary><strong>What sets Forgra apart from other coding tools?</strong></summary>

You can switch providers between steps and still keep one task history. When you return to a change, you can see why Forgra chose a model, which findings went back for repair, and how the patch changed each time.

| Decision | Examples from other tools | What you can do in Forgra |
| --- | --- | --- |
| How should I answer? | [Antigravity](https://antigravity.google/docs/plan/) asks clarifying questions during planning. [Claude Code](https://code.claude.com/docs/en/interactive-mode#side-questions-with-%2Fbtw) answers `/btw` questions from the conversation. | Get a second opinion on the choices in the dialog. You can use a different provider for **Explain** and let it inspect the repository. |
| Which model should do the work? | [Cursor](https://cursor.com/guides/model-routing) and [GitHub Copilot](https://docs.github.com/en/copilot/concepts/models/auto-model-selection) can route requests by complexity. | Inspect the plan's score and risk factors. Assign separate implementation and review profiles to each difficulty tier, or override either one for a task. |
| What happens after review? | [OpenCode](https://opencode.ai/docs/agents/) supports custom reviewer agents. [Cursor Bugbot](https://cursor.com/changelog/02-26-26) can fix findings on a pull request. | Choose which findings to fix before publication. After the repair, Forgra reruns the configured tests and starts a fresh review against the full plan. |
| How do parallel changes land? | [Codex](https://learn.chatgpt.com/docs/environments/git-worktrees) and [Conductor](https://www.conductor.build/docs/concepts/git-worktrees) use Git worktrees to isolate parallel work. | Rehearse each patch in a separate worktree. If tests change files outside the patch, the queue stops before applying it to your checkout. |

</details>

## Quick start

### Install from source

You need **Rust 1.92+** with Cargo, **Git** (2.45+ recommended for conflict recovery), and at least one of these agent CLIs on your `PATH`.

| Agent | CLI setup | Chat command |
| --- | --- | --- |
| Codex | Run `codex login` or configure an OpenAI API key | `/codex` |
| Antigravity | Use an ACP-capable `agy` and sign in with a personal Google account via `agy` or `agy acp --login` | `/agy` |
| OpenCode 2 | Check `opencode acp --help`, then run `opencode auth login` if your provider requires it | `/opencode` |
| Muse | Install the `muse` launcher and authenticate in Muse (`muse --version` to verify; Windows also checks `%LOCALAPPDATA%\Programs\muse\muse.cmd`) | `/muse` |
| Claude Code | Install Claude Code 2.1.248+ and run `claude auth login`. See [restricted execution and trust](docs/cli.md#claude-code). | `/claude` |

```sh
git clone https://github.com/alainesp/Forgra.git
cd Forgra
cargo install --path . --locked --bin forgra
```

Make sure Cargo's `bin` directory is on your `PATH`. For a local build, run `cargo build --locked --release --bin forgra` and use the binary in `target/release`.

Claude Code runs through the embedded Rust ACP adapter. No additional ACP executable or Node.js installation is needed.

**Building on Rust 1.92** requires `rustup toolchain install 1.92.0` and Python 3.9+. Run `python scripts/cargo-1.92.py build --release --bin forgra` from this repository. The [build helper](scripts/cargo-1.92.py) runs Cargo outside the optional configuration includes and backports one match guard in a temporary copy of the locked adapter. It leaves the registry and lockfile unchanged.

### Open your project

In a writable Git checkout with at least one commit, run `forgra doctor --verbose` to check which agents are ready.

> [!IMPORTANT]
> In an existing workspace, starting `forgra` can resume tasks and **commit or push queued changes** without another prompt. Inspect pending deliveries first with `forgra queue list`. A second window in the same checkout opens in inspection mode.

Run `forgra` to open the terminal UI (TUI). The full [setup wizard](docs/tui.md#onboarding-and-validation) preselects **Full Access** on first launch and every rerun. Opening or skipping setup leaves permissions and saved automation unchanged. If you imported [global defaults](docs/tui.md#global-defaults), setup may open directly on standalone **Project Tests**.

1. **Harnesses** — Choose a primary agent and any secondary harnesses. Check the OpenCode repository trust and Muse privacy and workspace trust notices here. Saving with OpenCode enabled trusts project configuration and plugins. Muse grants remain separate.
2. **Automation** — Review the permission warnings here. **Full Access** allows actions outside the workspace without approval. Saving it automates workflow steps, trusts applicable primary Codex or OpenCode profiles and enables pushes after delivery to the current branch. **Auto** uses provider-native approvals where supported and Forgra's local checks otherwise, and keeps pushes on.
3. **Models** — Choose a [model preset](docs/tui.md#model-presets) and review the sixteen-role reset notice and model availability warnings.
4. **Tasks & Review** — Adjust five settings for concurrency, review, subtasks and refactoring. Each description sits beside its name with controls below. Narrow terminals shorten names and hide descriptions that still do not fit.
5. **Project Tests** — Check the setup summary, detection messages and suggested commands. **Run tests & save** verifies commands locally, with one repair attempt if needed. An empty list shows **Save setup**. Both buttons apply the selected automation level without another confirmation. Forgra saves passing commands for new TUI workflows and delivery. Deliberately clearing the list clears both sets of checks.

On the Dashboard, select `ask`, type “Where does this project handle command-line arguments?” and press `Enter`.

## Built-in workflows

**`ask`** inspects committed code in one read-only step and saves the answer to `01-ask/output.md` in the task directory. Choose **Continue** for a read-only chat in the original checkout. Use `/plan` there to draft a change, then [send the proposal](docs/tui.md#reviewing-an-interactive-plan) to a new workflow task or a separate implementation chat.

**`plan_implement_review`** stores seven steps. The built-in workflow asks you to approve Plan, Implement, and Review. Saving **Full Access** in onboarding automates those checkpoints for new TUI tasks. Plan automation also controls Replan. In Manual mode you approve the original Plan before an eligible Replan and then review the revision. You can automate individual checkpoints or the whole task.

```mermaid
flowchart LR
    accTitle: From plan to delivery
    accDescr: Optional Replan and Refactor run only when eligible. Tests and Review repairs run as numbered rework rounds before retesting. Git sends the patch to the queue for a commit or pull request.
    subgraph work[Task worktree]
        Plan -->|if eligible| Replan --> Implement -->|if eligible| Refactor --> Tests --> Review --> Git
        Plan -->|skip revision| Implement
        Implement -->|skip refactoring| Tests
        Tests -->|review disabled| Git
        Tests -.-> Rework[rework-N]
        Review -.-> Rework
        Rework --> Tests
    end
    Git -->|Patch| Queue
    Queue --> Commit
    Queue --> PR
```

| Step | What happens |
| --- | --- |
| Plan | The agent clarifies your request and writes `plan.md`. When needed, Forgra rates the [plan's difficulty](docs/workflows.md#plan-difficulty). |
| Replan (optional) | After original Plan approval, a fresh read-only session verifies and revises the plan when eligible. |
| Implement | The agent edits the task worktree. Forgra captures the cumulative diff. |
| Refactor (optional) | When eligible, a writable step improves the accepted implementation; its execution patch is the delta, while the root patch stays cumulative. |
| Tests | Forgra runs the configured commands in order under one shared deadline. |
| Review | A fresh reviewer checks the changes against the plan. Muse Review permits shell commands that can change files. Medium and High findings block progress by default. Disabled Review is skipped with no reviewer invocation. |
| Git | Forgra replays the patch against the latest target `HEAD` and prepares a commit message. |

An ordinary empty implementation finishes on acceptance without Tests, Review or delivery. Ordered Plan groups still run Tests and any enabled Review.

The dotted arrows show numbered `rework-N` rounds. Failed tests can trigger up to three automatic repairs per task. Auto Review allows one automatic rework per Review step by default. Set **Auto review reworks** in **Settings → General → Preferences → Review** or set `review.max_auto_reworks` in `.forgra/config.json` to an integer from 0 to 3. Zero opens the checkpoint on the first blocking review. At a [Review checkpoint](docs/tui.md#review-checkpoint), select specific findings and add instructions for the next attempt.

When Classification suggests a valid split, press **X** at Plan approval in the owning TUI to run them sequentially: each child builds on the verified predecessor in its own worktree, the parent bypasses its own Replan and integrates through its Implement step, and only the verified parent patch is delivered. Inspecting suggestions creates no tasks. See [ordered subtasks](docs/workflows.md#ordered-plan-subtasks).

### Delivery and recovery

**A completed task can still be waiting for delivery.** Inspect the changes in `.forgra/tasks/<task_id>/final.patch`. Run `forgra queue list` to check delivery status.

The first TUI window or an enabled automation worker processes the [delivery queue](docs/worktrees.md#delivery-phases). For each patch, Forgra follows three steps.

1. Sync with the remote when required and check that the target checkout is clean.
2. Rehearse the patch in a separate worktree, run `queue.tests`, and verify that only files in the patch changed.
3. Commit to the current branch or push a separate branch and open a GitHub pull request.

If the workflow's conflict resolver edits files outside the patch, [Review Extra Changes](docs/worktrees.md#reviewing-extra-conflict-changes) requires your approval even in Auto mode.

Resume and retry reuse the task's saved workflow, options, and prompts while preserving [earlier attempts](docs/workflows.md#artifacts-and-persistence). For a blocked task, check `worktree_recovery.folder` in `forgra task show <task_id>` to locate [recovery files](docs/worktrees.md#retention-and-cleanup). An interrupted writable Muse step retries only from the owning TUI, in a fresh session with its edits retained; see [Muse recovery](docs/muse.md#interrupted-work).

## CLI examples

List workflows and ask a read-only question from your project. Ask defaults to Codex until you configure another agent.

```sh
forgra workflow list --json
forgra ask "Where are command-line arguments parsed?" --target .
```

To start a change and queue the resulting patch, run the implementation workflow.

```sh
forgra task run plan_implement_review --user-prompt "Add a --version flag" --target .
```

> [!NOTE]
> `task run` and `task create` start with an **empty Tests step**, even after onboarding. Launch from the TUI composer to run saved workflow tests. Configured delivery tests apply to both launchers.

| Action | Command |
| --- | --- |
| Inspect a task and find its pending step | `forgra task show <task_id>` |
| Accept the plan and continue | `forgra task answer <task_id> plan --accept` |
| Resume interrupted work | `forgra task resume <task_id>` |
| Retry a step with its saved inputs | `forgra task retry-step <task_id> <step_id>` |
| Check a delivery | `forgra queue show <item_id>` |
| List active and idle worktrees | `forgra worktree list` |
| Preview cleanup of idle [pooled worktrees](docs/worktrees.md#pooling) | `forgra worktree prune --dry-run` |
| Inspect Muse repository grants | `forgra trust muse inspect --json` |

## Terminal workspace

Use the Dashboard to track tasks, open diffs, and inspect earlier attempts. Type `/codex`, `/agy`, `/opencode`, or `/muse` in the composer to open a standalone chat.

| Where | What to try |
| --- | --- |
| [Repository views](docs/tui.md#repository-views) | `Ctrl+E` opens Explorer, `Ctrl+G` opens Git, and `Ctrl+B` toggles the sidebar. Files and diffs are read-only. Git actions and `/terminal` commands can change your checkout. |
| [Standalone chat](docs/tui.md#composer-workflows) | Switch modes with `/plan` or `/default`, inspect changes with `/review`, and adjust `/model` or `/effort`. |
| [Running chat](docs/tui.md#steering-and-recovering-chat-messages) | Press `Enter` to correct the current turn or `Ctrl+Enter` to queue a follow-up. With an empty draft, `Ctrl+R` restores an unsent or unconfirmed message. |
| [Agent questions](docs/tui.md#explain-a-question) | Press `E` for **Explain** (`Alt+E` while editing) to get repository context without losing your draft. |
| Failed delivery or automatic push | In [Queue](docs/tui.md#queue-investigations-and-workflow-recovery), select the item and click **Fix** or press `Shift+F` to investigate. For an existing workflow repair marked **Ready to resume**, choose **Resume** on the task card. |
| [Usage](docs/tui.md#provider-quotas) | Click a footer quota to see reset times or redeem an eligible Codex reset credit. Open [Charts](docs/tui.md#charts-contract) to compare token usage, estimated costs, and code changes. |

### Run a workflow across many items

#### Provide a list with `--items`

Suppose you want every account form in a web app to flag invalid email addresses. Select `plan_implement_review` in the Dashboard composer and run one command.

```text
/for-each --items [login, signup, password reset] --do 'Add inline email validation and tests to the {{item}} form'
```

Forgra replaces `{{item}}` with each form name and queues **three independent tasks**, each with its own worktree, review, and patch. You can approve the login change while the password reset task is still running. Append `--serial` to run them in order.

#### Let Forgra build the list with `--from-prompt`

Forgra first inspects the repository in read-only mode. It then runs the selected workflow once for each item it finds, substituting that item for `{{item}}` in the `--do` prompt.

Select **`ask`** to get a separate read-only report for every form that accepts an email address.

```text
/for-each --from-prompt 'List forms with an email field' --do 'How does {{item}} handle an invalid email?'
```

Select **`plan_implement_review`** to write missing package documentation in a monorepo.

```text
/for-each --from-prompt 'List package paths missing README.md' --do 'Write {{item}}/README.md with usage examples'
```

If Forgra finds `packages/cli` and `packages/sdk`, it queues two tasks, one for `packages/cli/README.md` and one for `packages/sdk/README.md`. You can review and deliver each patch independently.

For a broader audit, `/audit-codebase` combines findings across modules. Use `/suggest-features` for ranked ideas. Send selected results to [Backlog](docs/tui.md#backlog) or open it with `/backlog`.

## Customize a workflow

- **Models** — Configure Implement and Review profiles for 1–3, 4–6, 7–8, and 9–10. Classification has its own read-only role. Missing mappings inherit safe Plan settings until the first role edit. Muse onboarding presets use `muse-ember-1.1` with `max` effort for every role, as do new Settings assignments and new/default Muse chats; selecting Muse in the composer saves that pair when the catalog confirms both. Material changes to permissions, sensitive data, data integrity, task recovery, or Git isolation and delivery score at least 7. Press `D` in the [Plan dialog](docs/tui.md#plan-difficulty) to inspect the rating.
- **Review** — Set `review.minimum_impact` to `low`, `medium`, `high`, or `disabled` in `.forgra/config.json`. Disabled skips Review.
- **Repair effort** — Set `review.rework_effort` to `adaptive` to raise effort one supported level for two or more High findings, five or more High and Medium findings combined, or a High finding that recurs after the previous repair. You can override the effort for a single repair at the [Review checkpoint](docs/tui.md#review-checkpoint).
- **Prompts** — Open [Settings → Prompts](docs/tui.md#prompt-catalog-settings) to edit and preview templates. For example, edit `workflow.ask.ask` to request file paths and symbol names in answers. Keep `{{user_prompt}}` for the question. Edits apply to new tasks.
- **Skills** — Invoke project and user skills with `$skill` for Codex or `/skill` for Antigravity, OpenCode, and Muse.

Forgra defines [workflows in Rust](docs/workflows.md#graph-contract). Each step must produce JSON that matches its schema or non-empty Markdown. Project settings, prompt overrides, tasks, and worktrees live under `.forgra/`, excluded locally through `.git/info/exclude`.

### Tool approvals and trust

Set [tool approvals](docs/cli.md#tool-approvals) per role in `.forgra/config.json`. Workflow checkpoints control when steps advance. Tool approvals control what an agent may do during a step.

| `approval_policy` | Who approves requests |
| --- | --- |
| `auto` | The provider reviews eligible requests natively where supported, including Codex and Antigravity actions outside the workspace; otherwise Forgra checks locally and asks when unsure. OpenCode's local permissions can allow actions without a prompt. Legacy `ask_user` and `provider_auto` values read as `auto`. |
| `full_access` | Forgra approves tool requests automatically. Codex, writable OpenCode, Muse and Claude Code workflow profiles require explicit trust. Antigravity skips permission checks without a repository trust prompt. |

Claude Code requires explicit repository trust for writable runs. Trusted Review can run shell commands that change the checkout. [Grant each Full Access scope separately](docs/cli.md#claude-code).

Writable OpenCode runs require trust in the project's configuration and plugins. OpenCode **Continue** needs separate consent for Full Access because shell commands can change the original checkout. Every native Muse host starts with `--disable-sandbox`. Shell commands can run as the local user, access files outside the worktree and use the network. Writable steps, writable chats and Review inside Git require the repository's `unsandboxed-shell` grant. Workspace trust, Full Access and chat permissions stay independent. Ask and Plan disable shell and direct writes. See [Muse trust](docs/muse.md#repository-grants). [Repository trust](docs/cli.md#trust-and-connectors) stays in `.git/info/` and never transfers through global defaults.

## Integrations and automation

[Sync Backlog](docs/connectors.md#configuration) with GitHub Issues, Linear, or Jira. Configure GitHub in **Settings → Git & GitHub** and other trackers in `.forgra/tui.json`. You can [publish GitHub pull requests](docs/connectors.md#github-publication) for work from any tracker.

Set up [automation rules](docs/automation.md#configuration) in `.forgra/config.json` to start workflows on a schedule or match issues by label. Automation is disabled by default and polls every 900 seconds when enabled. Run `forgra automation run --once` for one cycle or `forgra automation run` to keep polling. Enabled cycles recover interrupted launches and process the same delivery queue as the TUI.

For example, match issues labeled `ready` and select `plan_implement_review`. Set `automation` to `auto` in the rule's `action` to advance through checkpoints automatically. Agent questions and required approvals can still pause a task.

Automated launches skip the TUI composer's Tests commands. Set [`queue.tests`](docs/worktrees.md#delivery-phases) to run checks before delivery.

## Documentation

- [Feature overview](docs/features.md) · [CLI reference](docs/cli.md) · [Terminal workspace](docs/tui.md)
- [Workflows](docs/workflows.md) · [Worktrees and delivery](docs/worktrees.md) · [Model pricing](docs/model-pricing.md)
- [Connectors](docs/connectors.md) · [Automation](docs/automation.md) · [Codex workflow harness](docs/codex-workflow-harness.md) · [Muse Code](docs/muse.md)

## Development

Tests use fake agents and APIs, so you can run them without provider credentials. Install [cargo-nextest](https://nexte.st/) and run these checks from the Forgra source directory.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo nextest run
```

[Cargo aliases](.cargo/config.toml) include the focused `cargo test-tui` and `cargo test-cli` filters; the default `cargo nextest run` executes the complete suite. See the [maintainer guide](AGENTS.md) for validation rules and the guides to [simplification](docs/simplify.md) and [Windows profiling](docs/profiling.md).

### Sharing builds across worktrees

To reuse Clippy diagnostics and linked Rust executables, install [Kache](https://github.com/kunobi-ninja/kache). On Windows, use a build with [MSVC library path normalization](https://github.com/kunobi-ninja/kache/commit/50e33df853c6ecde6e46bf9b87a89b560d26bccf). The following revision includes that fix.

```sh
cargo install --locked --git https://github.com/kunobi-ninja/kache.git --rev 6ae8e52d8c244556b71726c63981e5a7c79c1b96 --bin kache --bin kache-engine kache
```

Copy [the example](.cargo/kache.example.toml) to `.cargo/kache.toml` in the main checkout. Use an absolute path for `rustc-wrapper` if Kache is outside your `PATH`. Cargo also reads this file in nested Forgra worktrees.

On Windows, uncomment `build-dir` and choose a writable absolute path outside the repository and Cargo home. Keep the [`{workspace-path-hash}` placeholder](https://doc.rust-lang.org/cargo/reference/config.html#buildbuild-dir). Each checkout then has its own `target` and intermediate build directories. Equal-length paths keep the Windows archiver's object order stable. The example also disables debug info for `onig_sys` alone so its generated header path does not change the link inputs.

This local file takes precedence over `.cargo/sccache.toml`. Remove it to restore the previous wrapper. An explicit `RUSTC_WRAPPER` environment variable overrides both files.

Use `kache explain forgra` to check hits after building the same sources in two worktrees. Compiler probes still run. If the same revision misses, compare `git ls-files --eol -- '*.rs'` in both checkouts. Git can report a clean tree even when the working files have different line endings.

## License

**Copyright © 2026 Alain Espinosa**

Forgra is licensed under the [Mozilla Public License, v. 2.0](LICENSE). The official Exhibit A notice is:

> This Source Code Form is subject to the terms of the Mozilla Public
> License, v. 2.0. If a copy of the MPL was not distributed with this
> file, You can obtain one at http://mozilla.org/MPL/2.0/.

This license covers Forgra's original source code, documentation, prompts, fixtures, configuration, and original screenshot content, including earlier revisions back to the initial commit. Third-party components and their attribution requirements are described in [Third-party licensing](docs/licensing.md).

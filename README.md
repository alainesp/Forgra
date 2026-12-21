# Forgra

Forgra is a Rust CLI and terminal workspace for AI coding with **Codex**, **Antigravity**, and **OpenCode**. Ask questions about a repository, chat with an agent, or take a change from a plan to a reviewed patch.

Each workflow task runs in its own [Git worktree](docs/worktrees.md#isolation). Inspect the diff, resume interrupted work, or have a different agent review the change. A delivery queue checks the patch before committing it or opening a GitHub pull request.

**v0.1.0 · Early beta** · Windows, Linux, and [macOS 26 on Apple silicon](docs/cli.md#apple-silicon-on-macos-26)

[Quick start](#quick-start) · [Workflows](#built-in-workflows) · [CLI](#cli-examples) · [Terminal workspace](#terminal-workspace) · [Permissions](#tool-approvals-and-trust) · [Guides](#documentation)

[![Forgra dashboard showing the file explorer, active and completed tasks, and the workflow from Plan through Git](docs/images/forgra.png)](docs/images/forgra.png)

## Quick start

### Install from source

You need **Rust 1.92+** with Cargo, **Git** (2.45+ recommended for conflict recovery), and at least one of these agent CLIs on your `PATH`.

| Agent | CLI setup | Chat command |
| --- | --- | --- |
| Codex | Run `codex login` or configure an OpenAI API key | `/codex` |
| Antigravity | Use an ACP-capable `agy` and sign in with a personal Google account via `agy` or `agy acp --login` | `/agy` |
| OpenCode 2 | Check `opencode acp --help`, then run `opencode auth login` if your provider requires it | `/opencode` |

```sh
git clone https://github.com/alainesp/Forgra.git
cd Forgra
cargo install --path . --locked --bin forgra
```

Make sure Cargo's `bin` directory is on your `PATH`. For a local build, run `cargo build --locked --release --bin forgra` and use the binary in `target/release`.

### Open your project

In a writable Git checkout with at least one commit, run `forgra doctor --verbose` to check which agents are ready.

> [!IMPORTANT]
> In an existing workspace, starting `forgra` can resume tasks and **commit or push queued changes** without another prompt. Inspect pending deliveries first with `forgra queue list`. A second window in the same checkout opens in inspection mode.

Run `forgra` to open the terminal UI (TUI). The [setup wizard](docs/tui.md#onboarding-and-validation) has two steps. If you imported [global defaults](docs/tui.md#global-defaults), you may start at step 2.

1. **Setup** — Choose a primary agent, a [model preset](docs/tui.md#model-presets), and an automation level. **Semi-auto** (default) enables pushes after delivery to the current branch. **Manual** asks you to approve tool requests and turns those pushes off. Review the project's OpenCode configuration and plugins before applying setup with OpenCode enabled, since this grants repository trust.
2. **Project Tests** — Review the suggested formatting, lint, build, and test commands. Choose **Run tests & save** to verify them locally, with one repair attempt if needed. Forgra saves passing commands for new TUI workflows and delivery. Saving an empty list clears both sets of checks.

On the Dashboard, select `ask`, type “Where does this project handle command-line arguments?” and press `Enter`.

## Built-in workflows

**`ask`** inspects committed code in one read-only step and saves the answer to `01-ask/output.md` in the task directory. Choose **Continue** for a read-only chat in the original checkout. Use `/plan` there to draft a change, then [send the proposal](docs/tui.md#reviewing-an-interactive-plan) to a new workflow task or a separate implementation chat.

**`plan_implement_review`** takes a request through five steps. By default, you approve Plan, Implement, and Review. You can automate individual checkpoints or the whole task.

```mermaid
flowchart LR
    accTitle: From plan to delivery
    accDescr: Tests and Review can send work back to Implement. Git sends the patch to the queue for a commit or pull request.
    subgraph work[Task worktree]
        Plan --> Implement --> Tests --> Review --> Git
        Tests -.-> Implement
        Review -.-> Implement
    end
    Git -->|Patch| Queue
    Queue --> Commit
    Queue --> PR
```

| Step | What happens |
| --- | --- |
| Plan | The agent clarifies your request and writes `plan.md`. Forgra rates the [plan's difficulty](docs/workflows.md#plan-difficulty). |
| Implement | The agent edits the task worktree. Forgra captures the cumulative diff. |
| Tests | Forgra runs the configured commands in order under one shared deadline. |
| Review | A fresh, read-only reviewer checks the changes against the plan. Medium and High findings block progress by default. |
| Git | Forgra replays the patch against the latest target `HEAD` and prepares a commit message. |

The dotted arrows show rework. Failed tests can trigger up to three automatic repairs per task. Review can trigger one automatic repair per review step. At a [Review checkpoint](docs/tui.md#review-checkpoint), select specific findings and add instructions for the next attempt.

### Delivery and recovery

**A completed task can still be waiting for delivery.** Inspect the changes in `.forgra/tasks/<task_id>/final.patch`. Run `forgra queue list` to check delivery status.

The first TUI window or an enabled automation worker processes the [delivery queue](docs/worktrees.md#delivery-phases). For each patch, Forgra follows three steps.

1. Sync with the remote when required and check that the target checkout is clean.
2. Rehearse the patch in a separate worktree, run `queue.tests`, and verify that only files in the patch changed.
3. Commit to the current branch or push a separate branch and open a GitHub pull request.

If the workflow's conflict resolver edits files outside the patch, [Review Extra Changes](docs/worktrees.md#reviewing-extra-conflict-changes) requires your approval even in Auto mode.

Resume and retry reuse the task's saved workflow, options, and prompts while preserving [earlier attempts](docs/workflows.md#artifacts-and-persistence). For a blocked task, check `worktree_recovery.folder` in `forgra task show <task_id>` to locate [recovery files](docs/worktrees.md#retention-and-cleanup).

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

## Terminal workspace

Use the Dashboard to track tasks, open diffs, and inspect earlier attempts. Type `/codex`, `/agy`, or `/opencode` in the composer to open a standalone chat.

| Where | What to try |
| --- | --- |
| [Repository views](docs/tui.md#repository-views) | `Ctrl+E` opens Explorer, `Ctrl+G` opens Git, and `Ctrl+B` toggles the sidebar. Files and diffs are read-only. Git actions and `/terminal` commands can change your checkout. |
| [Standalone chat](docs/tui.md#composer-workflows) | Switch modes with `/plan` or `/default`, inspect changes with `/review`, and adjust `/model` or `/effort`. |
| [Running chat](docs/tui.md#steering-and-recovering-chat-messages) | Press `Enter` to correct the current turn or `Ctrl+Enter` to queue a follow-up. With an empty draft, `Ctrl+R` restores an unsent or unconfirmed message. |
| [Agent questions](docs/tui.md#explain-a-question) | Press `E` for **Explain** (`Alt+E` while editing) to get repository context without losing your draft. |
| Failed or blocked work | Press `Shift+F` for **Fix** to investigate a task or delivery. Forgra can attempt and verify repairs for eligible failures in isolation. |
| [Usage](docs/tui.md#provider-quotas) | Click a footer quota to see reset times or redeem an eligible Codex reset credit. Open [Charts](docs/tui.md#charts-contract) to compare token usage, estimated costs, and code changes. |

### Run a workflow across many items

Select `ask` in the Dashboard composer. Use `/for-each` with an explicit list or let Forgra find items in the repository.

```text
/for-each --items [src, tests] --do 'Find gaps in test coverage for {{item}}'
/for-each --from-prompt 'List the main modules' --do 'Explain {{item}}'
```

Each item becomes a resumable task. Tasks run in parallel as capacity allows. Append `--serial` to run them in order. Both forms also work with `plan_implement_review`.

For a broader audit, `/audit-codebase` combines findings across modules. Use `/suggest-features` for ranked ideas. Send selected results to [Backlog](docs/tui.md#backlog) or open it with `/backlog`.

## Customize a workflow

- **Models** — Assign agents by role. Forgra selects separate Implement and Review profiles based on plan difficulty, from Low (1–3) through Medium (4–6), High (7–8), and xHigh (9–10). Click the badge to see the reasoning or override either profile in the composer.
- **Review** — Set `review.minimum_impact` to `low`, `medium`, `high`, or `disabled` in `.forgra/config.json`. Disabled skips Review. [Adaptive rework](docs/workflows.md#review-repair-effort) raises reasoning effort for multiple serious findings or a recurring High finding.
- **Prompts** — Open [Settings → Prompts](docs/tui.md#prompt-catalog-settings) to edit and preview templates. For example, edit `workflow.ask.ask` to request file paths and symbol names in answers. Keep `{{user_prompt}}` for the question. Edits apply to new tasks.
- **Skills** — Invoke project and user skills with `$skill` for Codex or `/skill` for Antigravity and OpenCode.

Forgra defines [workflows in Rust](docs/workflows.md#graph-contract). Each step must produce JSON that matches its schema or non-empty Markdown. Project settings, prompt overrides, tasks, and worktrees live under `.forgra/`, excluded locally through `.git/info/exclude`.

### Tool approvals and trust

Set [tool approvals](docs/cli.md#tool-approvals) per role in `.forgra/config.json`. Workflow checkpoints control when steps advance. Tool approvals control what an agent may do during a step.

| `approval_policy` | Who approves requests |
| --- | --- |
| `ask_user` | You review requests interactively. |
| `auto` | Forgra checks commands and paths locally and asks when unsure. |
| `provider_auto` | The provider reviews eligible requests. Codex and Antigravity can authorize actions outside the workspace. OpenCode's local permissions can allow actions without a prompt. |
| `full_access` | Forgra approves tool requests automatically. Codex and writable OpenCode require explicit profile trust. Antigravity skips permission checks without a repository trust prompt. |

Writable OpenCode runs require trust in the project's configuration and plugins. OpenCode **Continue** needs separate consent for Full Access because shell commands can change the original checkout. [Repository trust](docs/cli.md#trust-and-connectors) stays in `.git/info/` and never transfers through global defaults.

## Integrations and automation

[Sync Backlog](docs/connectors.md#configuration) with GitHub Issues, Linear, or Jira. Configure GitHub in **Settings → Git & GitHub** and other trackers in `.forgra/tui.json`. You can [publish GitHub pull requests](docs/connectors.md#github-publication) for work from any tracker.

Set up [automation rules](docs/automation.md#configuration) in `.forgra/config.json` to start workflows on a schedule or match issues by label. Run `forgra automation run --once` for one cycle or `forgra automation run` to keep polling. Enabled cycles recover interrupted launches and process the same delivery queue as the TUI.

## Documentation

- [Feature overview](docs/features.md) · [CLI reference](docs/cli.md) · [Terminal workspace](docs/tui.md)
- [Workflows](docs/workflows.md) · [Worktrees and delivery](docs/worktrees.md) · [Model pricing](docs/model-pricing.md)
- [Connectors](docs/connectors.md) · [Automation](docs/automation.md) · [Codex workflow harness](docs/codex-workflow-harness.md)

## Development

Tests use fake agents and APIs, so you can run them without provider credentials. Install [cargo-nextest](https://nexte.st/) and run these checks from the Forgra source directory.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo nextest run
```

[Cargo aliases](.cargo/config.toml) include `cargo test-tui`, `cargo test-cli`, `cargo clippy-full`, and `cargo test-full`. See the [maintainer guide](AGENTS.md) for validation rules and the guides to [simplification](docs/simplify.md) and [Windows profiling](docs/profiling.md).

## License

**Copyright © 2026 Alain Espinosa**

Forgra is licensed under the [Mozilla Public License, v. 2.0](LICENSE). The official Exhibit A notice is:

> This Source Code Form is subject to the terms of the Mozilla Public
> License, v. 2.0. If a copy of the MPL was not distributed with this
> file, You can obtain one at http://mozilla.org/MPL/2.0/.

This license covers Forgra's original source code, documentation, prompts, fixtures, configuration, and original screenshot content, including earlier revisions back to the initial commit. Third-party components and their attribution requirements are described in [Third-party licensing](docs/licensing.md).

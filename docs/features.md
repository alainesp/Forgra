# Forgra Capabilities

Forgra orchestrates typed Rust workflows over harness CLIs while keeping execution, review, and repository mutation separate. This page is the maintainer landing page, not an exhaustive feature inventory.

Start with [building Forgra and running Ask](cli.md#first-run). For a guided setup, see [TUI onboarding](tui.md#onboarding-and-validation).

## Capability map

| Capability | Contract | Guide |
| --- | --- | --- |
| Muse | Native MSP workflow steps, interactive chats and Ask continuations. CLI Doctor checks an isolated host, model discovery and available allowance windows. | [MSP baseline](muse.md) |
| Workflow orchestration | Compiled DAGs, typed artifacts, checkpoints, durable task state, dependencies, resume, and retry; `questions.auto_answer` recommended auto-answering, the `classification.enabled` toggle and automatic task labeling (`labeling.enabled`), and reproduction-only Tests Fix | [Workflows](workflows.md) |
| Repository isolation | One task worktree, patch capture, refresh/replay, pooling, queued delivery and retained failure state | [Worktrees](worktrees.md) |
| Harness integration | Codex app-server, Antigravity ACP, OpenCode ACP, [Copilot ACP](copilot.md), Claude Code embedded ACP v1, Muse native MSP, and deterministic fakes. Live workflow steering works on running Task/Artifacts tabs | [Workflows](workflows.md), [Codex workflow harness](codex-workflow-harness.md), [Muse Code](muse.md) |
| Terminal workspace | Restorable panes and tabs, bounded task scheduling, composer workflows, repository views, Backlog, Charts, TUI themes (Default, Dark, Light, High Contrast), and persistent OpenCode and Muse chat hosts | [TUI](tui.md) |
| Visual UI preview | `/preview-ui-changes` and `[ Preview UI ]` dialog buttons run a standalone `ui_preview` role job in disposable before/after worktrees and open side-by-side screenshot/mockup comparisons with clickable `file:line` sources | [TUI](tui.md#previewing-visual-ui-changes) |
| Interactive chats | In-memory drafts, live steering, queued follow-ups, grouped tool activity and interactive continuations of completed Ask answers | [Composer](tui.md#composer-workflows), [Steering](tui.md#steering-and-recovering-chat-messages) |
| Live progress | Turn-scoped checklist and context readings on cards and in open tabs, with inline Agent Progress in the Expanded progress Dashboard layout | [Agent Progress](tui.md#agent-progress) |
| Provider usage | Quota windows, live workflow estimates, recorded token costs and limits of the offline tables | [TUI costs](tui.md#api-equivalent-cost-estimates), [Pricing audit](model-pricing.md) |
| Editable prompt catalog | Project-scoped strict templates for workflow, lifecycle, queue, context, transport, automation, and TUI prompts, with independent fallback and reproducible snapshots | [TUI](tui.md), [Workflows](workflows.md) |
| Tracker and code-host integration | GitHub, Linear, and Jira issue sync; untrusted-issue prompt framing; GitHub branch and pull-request publication through the GitHub CLI (`gh`) | [Connectors](connectors.md) |
| Non-interactive operation | Schedule and tracker triggers with durable locks, state, recovery, concurrency, and queue draining | [Automation](automation.md) |
| Diagnostics and operations | Doctor checks, crash reports, cleanup, queue recovery, and profiling | [CLI](cli.md), [Profiling](profiling.md) |

## Durable system boundaries

- Workflow graphs come from Rust source; configuration selects harness/runtime policy without replacing the graph.
- All workflow tasks require a git repository and run away from the target checkout.
- Harness output becomes validated artifacts and, for mutating work, an inspectable root `final.patch`.
- Task records use the execution-v1 layout: required root metadata plus flat execution-ordered directories such as `01-plan/` and `02-implement/`. Execution, attachment, and history directories appear only when their first non-empty file is written; mutating executions normally retain cumulative `patch.patch` snapshots, except Refactor execution patches which store the delta against the accepted implementation while root `final.patch` stays cumulative.
- The task runner enqueues normal delivery; queue workers own normal target apply and branch or pull-request publication.
- A completed Ask can continue in the original target checkout, starting in writable Default mode with Settings chat approval or read-only Plan mode. Its conversation belongs to the selected answer execution and survives worktree release.
- Direct-target paths are explicit: TUI Git actions and target-rooted terminal sessions use the interaction safeguards described in [TUI](tui.md).
- OpenCode runs only through its ACP interface. Read-only roles pass `OPENCODE_CONFIG_CONTENT` defining the Forgra-managed `forgra-readonly` agent and confirm its ACP mode before submission. Configured `approval_policy` applies directly, without local repository trust stores.
- [Global defaults](tui.md#global-defaults) seed missing project settings in new workspaces. Project-local `.forgra/` contains runtime state and is excluded locally through `.git/info/exclude`, not tracked ignore files.
- Failed and waiting runs retain their checkouts. For blocked work, find the editable snapshot or retained checkout in [recovery guidance](worktrees.md#refresh-and-replay).
- Automation action templates and `/for-each` use the shared strict prompt renderer and require canonical `{{name}}` placeholders.

## Maintainer references

| Need | Start here |
| --- | --- |
| Find the owning module or choose validation | [Repository guide](../AGENTS.md) |
| Inspect every public command and its side effects | [CLI](cli.md) |
| Change task execution or artifact semantics | [Workflows](workflows.md) |
| Change git isolation, delivery, or cleanup | [Worktrees](worktrees.md) |
| Change workspace persistence or UI scheduling | [TUI](tui.md) |
| Change tracker sync, labels, or PR publication | [Connectors](connectors.md) |
| Change the automation operator | [Automation](automation.md) |
| Reproduce a Codex integration regression | [Codex workflow harness](codex-workflow-harness.md) |
| Change Copilot ACP behavior | [Copilot compatibility](copilot.md) |
| Change Muse MSP behavior | [Muse Code compatibility](muse.md) |
| Audit usage estimates and pricing gaps | [Model pricing](model-pricing.md) |
| Review third-party attribution | [Third-party licensing](licensing.md) |
| Plan a behavior-preserving simplification | [Simplification](simplify.md) |
| Investigate Windows TUI latency | [Profiling](profiling.md) |

Use `forgra --help` and subcommand help for routine flags. Use `forgra workflow list --json` for the current public workflow registry.

## GitHub Copilot CLI

Forgra uses the native CLI over ACP for workflows, chat and Ask follow-ups. Model selection comes from the CLI, so an enterprise or custom model can be selected by its exact ID. See [preview qualification and limitations](copilot.md) before enabling writes or unattended runs.

## OpenCode ACP

[OpenCode chat controls](tui.md#opencode-chat-controls) cover agent selection, provider commands, text snapshots and restricted session forks. [OpenCode selection and stalled turns](workflows.md#opencode-selection-and-stalled-turns) describes cancellation, retries, child sessions and manual recovery. The protocol references are [OpenCode ACP](https://opencode.ai/docs/cli/acp/) and [ACP additional directories](https://agentclientprotocol.com/rfds/additional-directories).

## Codex app-server

Forgra's Codex boundary, app-server invariants, and deterministic fixtures are covered in the [Codex workflow harness](codex-workflow-harness.md).

## Antigravity ACP

Antigravity runs through `agy acp`, including the shared [Plan interview](workflows.md#antigravity-plan-interview) and local transcript compaction fallback.

## Muse Code

Native MSP workflow steps, interactive chats, and Ask continuations are covered in [Muse Code compatibility](muse.md).

## Claude Code

Claude Code runs through the embedded ACP v1 adapter; see [Claude Code](cli.md#claude-code) for setup, restricted execution, and writable-run behavior.

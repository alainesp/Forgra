# CLI Reference

This page indexes the public command surface by purpose, side effects, and recovery behavior. `src/cli.rs` and the executable help are authoritative for routine arguments and flags; use `forgra --help` and `forgra <command> --help` for syntax.

## Side-effect classes

| Class | Meaning |
| --- | --- |
| Inspect | Reads repository, runtime, or remote state without intentional mutation. |
| Local | Writes `.forgra/` or repository-local trust under `.git/info/`. |
| Prepare | Creates durable queued task metadata without starting workflow execution. |
| Run | Executes workflow, harness, or tool work in task worktrees and writes runtime state. |
| Enqueue | Creates or changes queue items; it does not itself apply a patch. |
| Queue mutation | Drains queue work and may commit to the target, push a branch, or publish a pull request. |
| Direct target | Writes the target checkout without the normal delivery queue. This is intentionally rare. |
| Remote mutation | Creates or updates a remote service object. |

Commands discover the nearest git or Forgra state root from the current directory unless `--target` supplies the target. Every workflow execution still requires a git repository, including read-only workflows.

## Entry and diagnostics

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra` | Launches the TUI when stdin/stdout are interactive; otherwise prints help and fails. **Local / Run / Queue mutation / Direct target** through later TUI actions. | Startup acquires workspace ownership, restores durable launches, and recovers interrupted runtime state. Explicit Git and terminal actions may alter the target outside normal task delivery. |
| `forgra tui` | Explicit TUI launch. **Local / Run / Queue mutation / Direct target** through user actions. | Normal task delivery is queue-backed. Direct untracked-file deletion requires confirmation; target-rooted terminal commands are user-directed. See [TUI](tui.md). |
| `forgra doctor` | Reports command, harness, config, trust, and recent-crash diagnostics. **Inspect.** | `--json` is machine-readable; `--verbose` adds identity/config detail. |

## Workflows and tasks

For Antigravity, doctor checks that `agy acp --help` succeeds. Sign in using `agy acp --login` before launching a Gemini chat or workflow.

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra workflow list` | Lists public workflows and, with `--json`, their input schemas. **Inspect.** | Hidden support workflows are omitted. |
| `forgra task create <workflow_id>` | Prepares a workflow task. **Prepare.** | Persists input, dependencies, labels, and runtime options; `--jobs` defaults to `1`. |
| `forgra task run <workflow_id>` | Prepares and immediately runs a task. **Run**, then possibly **Enqueue**. | Mutating completion captures root `final.patch` and enters delivery; the runner does not apply it to the target. |
| `forgra task start <task_id>` | Starts an already prepared task. **Run.** | Restores the durable `TaskOptions` snapshot. |
| `forgra task status <task_id>` | Shows compact task status. **Inspect.** | JSON returns task metadata. |
| `forgra task show <task_id>` | Shows full task metadata. **Inspect.** | Output is JSON with or without the accepted `--json` flag. For a saved blocked worktree, `worktree_recovery.folder` points to the editable files. |
| `forgra task resume <task_id>` | Resumes incomplete, waiting, stopped, or actionable blocked work. **Run.** | Restores runtime options. A still-waiting resume does not refresh the retained worktree until executable work is reachable. |
| `forgra task answer <task_id> <step_id>` | Answers ask-user input or resolves a checkpoint/failure/conflict decision. **Local**, often followed by **Run**. | Accept resumes; reject/rework records feedback and resets the owning range; dismiss leaves the task blocked. Answers may be inline JSON, files, or the command-specific approval forms shown by help. |
| `forgra task retry-step <task_id> <step_id>` | Resets a step and the dependent incomplete range, then resumes. **Run.** | Freezes the earlier execution directory, records a later execution, and restores persisted runtime overrides. |
| `forgra task checks migrate --all-unfinished --from-queue-config --reset --requeue` | Audits unfinished workflow tasks and migrates their snapshotted check commands. **Inspect** by default, **Local** with `--apply`. | Refuses while a workflow task has an active execution owner (including dependency polling), reports stale `Running` metadata, or the TUI owns the workspace. Apply preserves implementation state, retains prior execution artifacts, resets check descendants, writes a durable resume launch, synchronizes subtask parents, requeues changed tasks, and appends old/new commands plus reset actions to task history. `--json` reports scanned, updated, reset, requeued, and skipped counts. |
| `forgra task label add|remove|set <task_id>` | Edits normalized task labels. **Local.** | Labels reject invalid characters and deduplicate case-insensitively while preserving the first spelling. |
| `forgra task label clear <task_id>` | Clears task labels. **Local.** | Uses the same metadata-preserving write path as other label edits. |
| `forgra task cleanup` | Use exactly one of `--task <task_id>` to remove a single record or `--older-than <duration>` to remove eligible older records. Durations are positive whole numbers ending in `s`, `m`, `h`, or `d`. **Local.** | Normal cleanup refuses running tasks and tasks with an active execution owner. Age cleanup skips both. Only `--task` accepts `--force`, which may remove an actively owned record but preserves its pooled lease. Worktree directories are retained. |
| `forgra task commit <task_id>` | Queues current-branch delivery of the task's root `final.patch`. **Enqueue.** | Adds required remote sync first, deduplicates in-flight delivery, and rejects missing, blocked, child-subtask, patchless, or already delivered work. |
| `forgra task pr create <task_id>` | Queues GitHub pull-request delivery of the task's root `final.patch`. **Enqueue.** | Uses tracker-aware branch naming when source metadata exists; pushing and PR creation happen only when a queue worker drains the item. |
| `forgra ask <prompt>` | Runs the public read-only `ask` workflow and prints the latest `ask` execution's `output.md`. **Run.** | Target defaults to the current directory but must resolve to git. JSON includes the task and artifact paths. |

New task records use the execution-v1 layout: required root `task.json`, optional root `final.patch` and launch metadata, and execution directories created only when their first non-empty file is written. Workflow execution, dependencies, answers, and retry semantics are canonical in [Workflows](workflows.md). Isolation and delivery are canonical in [Worktrees](worktrees.md).

## Queue and worktrees

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra queue list` | Lists queue items and phases. **Inspect.** | Does not drain work. |
| `forgra queue show <item_id>` | Shows persisted queue state. **Inspect.** | Text output includes blocked/conflict recovery guidance; JSON is the raw item. |
| `forgra queue logs <item_id>` | Prints retained queue logs. **Inspect.** | No JSON form. |
| `forgra queue retry <item_id>` | Returns an item to pending. **Local.** | Does not drain it; the TUI queue worker or automation operator performs execution. |
| `forgra queue confirm <item_id>` | Confirms a high-risk queued git operation, or supplies the built-in confirmation answer for an item in `WaitingForUser`, and returns it to pending. **Local.** | The confirmation or answer is durable; execution remains deferred. |
| `forgra queue answer [--json] <ITEM_ID> <ANSWER>...` | Answers a conflict-resolution intent question. **Local.** | Requires a non-empty answer and an item in `WaitingForUser`; stores the answer in conflict-resolution state, clears the pending question and error, and returns the item to pending without draining it. |
| `forgra queue cancel <item_id>` | Cancels a non-running item. **Local.** | Preserves audit metadata and performs the queue store's retained conflict-lease cleanup. |
| `forgra worktree list` | Inventories pooled and per-task worktrees. **Inspect.** | Reports active, retained, idle, and reclaimable idle state. |
| `forgra worktree prune` | Removes idle pooled slots. **Local.** | `--dry-run` only reports. Active, leased, retained, waiting, and per-task worktrees are never candidates. |

Queue execution is intentionally not exposed as a general manual drain command. The TUI and `automation run` own queue draining. See [Worktrees](worktrees.md).

## Trust and connectors

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra trust codex` | Acknowledges each dangerous Codex repository profile. **Local.** | Replaces `.git/info/forgra-codex-trust.json` with a `profiles` map of current dangerous profile fingerprints, removing stale entries. Safe configurations do nothing. Only matching fingerprints grant trust. Recognized legacy records can be replaced. Unknown or malformed records block updates and remain intact. CLI and TUI writers share a persistent `.git/info/forgra-codex-trust.lock` file and retry for up to 250 ms before reporting a busy writer. |
| `forgra trust jira-host <site_url>` | Trusts a custom Jira HTTPS origin for this repository. **Local.** | Atlassian Cloud tenant origins are pre-trusted. Custom origins are normalized and stored in `.git/info/forgra-jira-host-trust.json` before credentials are read. |
| `forgra github sync` | Syncs the configured GitHub tracker connector. **Inspect / Local / Prepare.** | A missing or disabled connector returns a disabled report without reading a token. Enabled sync can update Backlog state and prepare trusted auto-start tasks. TUI sync covers all enabled tracker providers. |
| `forgra github issue create --backlog-id <id>` | Creates or returns a GitHub issue for a local Backlog item. **Remote mutation / Local.** | Existing source links are reused; successful creation updates the task and connector state. |

Configuration, authentication, untrusted issue handling, and publication are canonical in [Connectors](connectors.md).

## Automation

| Command | Purpose and class | Safety or recovery semantics |
| --- | --- | --- |
| `forgra automation run` | Runs one automation cycle with `--once`, or polls while enabled. **Prepare / Run / Queue mutation.** | Acquires the operator lock, recovers prepared launches, evaluates triggers, executes within automation concurrency, reconciles delivery, and drains the queue. |
| `forgra automation status` | Reports config, rule state, and lock state. **Inspect.** | Lock state distinguishes unlocked, active, and stale with diagnostics. |
| `forgra automation reset --rule <id>` | Clears durable fire/error/due state for a rule, or one fire key. **Local.** | Acquires the operator lock and fails while an active operator owns it. |
| `forgra automation unlock --force` | Removes a stale operator lock. **Local.** | `--force` is required, active locks are refused, and no process is killed. |

Prompt-catalog load or fallback warnings captured while automation prepares a task are stored in `prompt_snapshot.warnings`; queue items expose the corresponding warnings in their normal status and JSON output.

See [Automation](automation.md) for trigger, recovery, concurrency, and failure semantics.

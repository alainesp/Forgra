# Worktrees and Delivery

In `plan_implement_review`, Forgra records the worktree HEAD after preflight and checks it when Implement or Rework returns. If the harness moves HEAD, Forgra blocks the task and preserves the checkout for recovery. Recover any committed edits before retrying.

A verified empty implementation records the worktree HEAD and execution number. Approval checks HEAD and the cumulative diff again, restoring saved recovery files when necessary. It uses a temporary index so a failed approval leaves new files untracked. If the worktree changed, retry Implement or restore the validated state before approving. Empty children leave sibling patches intact. When the last contributor becomes empty, Forgra cancels outstanding parent delivery before clearing the aggregate. A running delivery prevents the cleanup.

Forgra separates workflow execution from repository delivery. `src/git.rs` and `src/git/` own git isolation; `src/queue.rs` owns delivery. Public command behavior is indexed in [CLI](cli.md).

## Isolation

Every workflow task requires a git target, including read-only tasks. Preparation writes task metadata but does not acquire a worktree. The first runnable execution acquires one task-scoped worktree under `.forgra/worktrees/`, and all harness and tool steps for that task share it.

Read-only Ask, Plan, Tests, Review and commit-message steps therefore see the implementation state without touching the target checkout. A read-only executable step that changes tracked or non-ignored untracked files fails policy by default: Forgra records the before/after status, restores the pre-step baseline, and stops before retries, checkpoints, or delivery. A source step may set `allow_read_only_mutations = true` to keep the edits and emit a warning that follows the task into delivery validation. Violation and warning diagnostics use descriptive JSON names in the owning execution directory.

Before each strict read-only step, Forgra resets the task worktree to the target `HEAD` and replays the last durable root `final.patch`. Before handing off from, or resuming after, an attempted strict read-only step, it similarly resets to the retained worktree's captured `HEAD` and replays that durable patch; the next implementation or Git preflight remains responsible for target-`HEAD` movement and conflicts. Partial review, test, and build output is therefore discarded without losing captured implementation progress, including when a failed review is skipped before the Git step. Steps with `allow_read_only_mutations = true` keep their live edits eligible for later patch capture.

## Refresh and replay

At the start of an execution or resume, Forgra performs at most one lifecycle refresh immediately before the first runnable harness or non-git tool step. A resume that remains on a dependency, question, or checkpoint does not reset or clean the retained worktree.

Refresh is patch replay, not `git rebase`:

1. If prior mutating progress exists, capture the worktree's current git-visible binary diff.
2. Reset and clean the worktree to the target repository's current local `HEAD`.
3. Replay the captured patch with `git apply --3way`.
4. If needed, allow one configured conflict-resolution harness attempt, then require no unmerged files, the intended `HEAD`, and changes limited to the replayed paths plus any [explicitly reviewed edits](#reviewing-extra-conflict-changes).
5. Rewrite root `final.patch` from the refreshed result. Historical execution `patch.patch` snapshots are not rewritten.

Without prior mutating progress, dirty retained state is treated as accidental read-only dirt and discarded. A child subtask saves the parent aggregate it replays in `inherited.patch` under its task directory. An empty file records that it inherited no changes. The child uses this snapshot to restore its starting state after a read-only step, even if a sibling has since updated the parent aggregate. Progressed children replay their cumulative child diff.

Lifecycle refresh and conflict resolution use canonical `prompt.md` and `output.json` files in their dedicated resolver execution directory so they do not overwrite implementation, final git replay, or parent step outputs. Prefixed diagnostics such as `worktree_refresh_git_apply.log` remain in that execution, while historical `worktree_refresh_conflict_resolution_prompt.md` and `worktree_refresh_conflict_resolution_output.json` files stay readable. If target `HEAD` moves during refresh or conflict resolution, Forgra retries against the new head up to three times, then blocks the next runnable step. Inspect `forgra task show <task_id>`. Normally Forgra saves the editable files in `worktree_recovery.folder` under the task directory and releases the checkout. If capture fails, `worktree_recovery_error` explains why and the original checkout stays in place. Once the target settles, run `forgra task resume <task_id>` to restore as needed and retry against the latest HEAD.

Workflow implementation attempts and final workflow git steps keep their own replay preflights. Those later checks protect against target movement while the workflow itself is running.

Implement preflight skips capture, reset, and replay when the retained worktree is already at the target `HEAD` with no unmerged paths, no paused conflict replay, no delivery-rework or saved retry patch, and no conflict-review input. For a Plan subtask before its first mutation, the inherited initial patch must also be empty or already applied in the retained worktree; any check error falls back to the full replay preflight. The 24 KiB untracked-path capture budget still applies whenever capture or replay is performed, including final patch capture.

A preflight or lifecycle-refresh block, and a patch-capture budget block during final or subtask capture, records the redacted block message in the attempt's `stderr.log` and `transcript.md` before the step is marked blocked. The TUI task output also shows the blocked step error alongside any recovery folder.

Lifecycle refresh, Implement preflight, final Git replay, and queue delivery rehearsal normally use the result of `git apply --3way` directly. If Git aborts without recording any unmerged index entries, for example when the target deleted a file the patch modifies, Forgra checks that the isolated worktree is still clean at the captured target `HEAD`. It makes one recovery attempt using [Git's temporary ancestor index](https://git-scm.com/docs/git-apply) and [git merge-tree](https://git-scm.com/docs/git-merge-tree/2.45.0) with an explicit base. This requires Git 2.45 or newer and the original blobs.

Forgra combines the patch's original file versions with unrelated target files, applies the patch to the temporary index, and verifies the resulting blob IDs against the patch headers. This catches incomplete edits even when Git accepts the remaining hunks. Forgra checks the reconstructed changes, merged paths, and conflict stages against the original patch scope before updating the worktree.

A clean merge proceeds without a resolver call. Otherwise, the configured resolver receives the unmerged paths with Git's conflict stages intact, alongside the cleanly merged edits. If checkout or conflict staging fails, Forgra restores the affected files and index at the verified target `HEAD`. The apply log retains the original error and explains any recovery failure. Direct Git commands, application to the target checkout, and strict read-only restoration skip this recovery.

### Reviewing extra conflict changes

During a workflow refresh, Implement preflight or final Git replay, the resolver can propose extra text edits in the isolated checkout. Forgra compares the resulting changes with the input patch, checks for unmerged paths and verifies the worktree HEAD. If additional files changed, the workflow pauses for [Review Extra Changes](tui.md#review-extra-changes), even in Auto mode. A clarification in chat cannot grant this approval.

Each proposal records the resolver execution, interrupted phase, base commit, original patch and digest of the resolution. Forgra checks them again before continuing. A different target HEAD requires fresh replay. Changes to any part of the resolution, including the originally conflicted files, invalidate the decision. Forgra checks the full resolution again after post-conflict tests and commit-message generation. Additions, deletions and edits must be fully reviewable UTF-8 text up to 256 KiB per file. Renames appear as a deletion and an addition. Binary, special, unreadable, oversized or redaction-sensitive changes require manual recovery.

An accepted refresh updates the cumulative task patch before the next step. Implement preflight continues with the approved worktree. Final Git runs the required post-conflict tests. Only a manual Git step requests the separate resolution checkpoint. Manual settings on other steps do not pause automatic Git processing. Queue rehearsal, direct Git operations and strict read-only restoration keep their original path restrictions.

For an older block caused by extra paths, Resume can recover a completed resolution at the current HEAD before resetting the checkout. Use [the review-only CLI option](cli.md#answering-a-waiting-task) to stop if fresh replay would be required.

## Pooling

Pooling is enabled by default:

```json
{
  "worktrees": {
    "reuse": true
  }
}
```

`worktrees.reuse` in `.forgra/config.json` is the only accepted pool setting; other pool fields are rejected. `tasks.max_active` is a TUI scheduler limit and does not size or prune the pool.

Pooled slots live under `.forgra/worktrees/pool/`. Slot metadata and a lease identify the owning task and step. Acquisition prefers the most recently released idle slot for cache locality, resets it to target `HEAD`, and cleans non-ignored untracked files. Ignored caches may survive reuse. Release clears ownership and the lease, marks the slot idle, and leaves it available; normal acquisition, release, task cleanup, and queue rehearsal never prune by count.

Completed work releases a pooled slot after patch capture and clears task references to that reusable path. Failed, stopped, waiting, or interrupted work retains its lease for inspection and retry. A blocked workflow saves the captured HEAD, Git index (including conflict stages), and working files under its task directory. After the save, Forgra returns a pooled slot to idle or removes a dedicated worktree. A capture failure preserves the original checkout and records the error in task metadata.

The recovery snapshot pins its detached HEAD in the repository and packs staged objects missing from that tree. The editable folder preserves working files and empty uninitialized submodule directories. If capture fails, repair the retained checkout and choose a recovery action. At a reopened checkpoint, choosing **Stop** again retries the save. Ordinary dashboard refreshes leave a recorded failure available for inspection.

An interrupted restore keeps the snapshot. On discovery, the workspace checks the task and step that own the partial checkout before releasing it. If a pooled checkout fails its reset, it stays out of the idle inventory until a reset succeeds. If a cache obstructs a saved path or becomes visible under the restored ignore rules, Forgra retries in a fresh slot.

With reuse disabled, tasks use `.forgra/worktrees/<task_id>/run`. If interrupted removal leaves a directory without its Git registration file, Forgra leaves those files in place and restores into a new `run-<uuid>` checkout under the same task ID. Task metadata records the current path.

## Interactive leases and transfers

The [chat worktree switcher](tui.md#switching-chat-worktrees) uses pooled slots even when workflow reuse is off. A fresh slot starts detached at the checkout HEAD. The chat works in the corresponding subdirectory. Borrowing uses the task execution lock and an ownership marker in the task directory. A retained pool slot can be used directly. A dedicated checkout passes through task recovery, and saved files and index state are restored into the pool. Returning saves the task before releasing its slot. A changed task refreshes the final patch and resets checks following implementation for Resume.

The recovery snapshot selects the new patch and retires superseded questions together. A local commit in a borrowed worktree keeps the implementation relative to the task's original HEAD for Resume. The return dialog shows the recovery ref before release, and the operation journal records its name in `recovery-ref.json`.

The transfer compares separate Git trees for the index and working files against the source HEAD. It rehearses both merges before applying binary patches. Copying excludes commits, ignored untracked files and Forgra runtime data. A conflict leaves the chat in place. Resolve conflicting paths and inspect again. A move cleans the corresponding root changes only after destination verification. Queue delivery and transfers share the drain lock.

Bindings live under `.forgra/chat-worktrees/`. Operation directories under `operations/` hold intent, snapshots and recovery patches. If interrupted, keep the lease and both checkouts intact until the journal and Git status agree. Inspect the index with `git diff --cached` and working files with `git diff` in each checkout. Do not replay patches blindly or remove lease files. A changed detached HEAD is protected under `refs/forgra/chat/` before release. Use `git for-each-ref refs/forgra/chat/` to find saved commits.

## Explicit idle pruning

`forgra worktree list` and the TUI Worktrees footer inventory active, retained, idle, and reclaimable state. `forgra worktree prune --dry-run` reports candidates; prune without `--dry-run` attempts removal.

Only idle, unleased pooled slots are candidates. The prune operation rechecks ownership before deletion, skips a slot acquired after inventory, continues after per-slot failures, and preserves active, retained, waiting, and per-task worktrees. This explicit CLI/TUI path is the only idle-slot deletion mechanism.

## Patch capture

Patches are always captured from the task worktree. Before diffing, Forgra lists non-ignored untracked paths and measures their aggregate UTF-8 size, including one separator byte per path. A fixed, non-configurable 24 KiB limit bounds that path set before Forgra marks it with intent-to-add so new files appear in the binary diff. Tracked changes are not subject to this guard. Empty diffs create neither file.

An oversized set is rejected before any index mutation. The typed diagnostic reports the path count, measured bytes, 24 KiB limit, and first ten sorted repository-relative paths. The running step becomes technically blocked immediately without consuming an automatic retry; the diagnostic points to the editable recovery folder. Remove or ignore generated files there and resume the task to retry capture. Strict read-only recovery normally removes partial read-only output through durable-patch restoration before capture; edits allowed by `allow_read_only_mutations = true` remain live and can therefore hit the same limit.

Each mutating execution normally stores its cumulative snapshot as `<sequence>-<label>/patch.patch`. Refactor is the exception: its execution patch is the delta against the accepted implementation tree, while root `final.patch` stays cumulative. The same paired write updates the stable root `.forgra/tasks/<task_id>/final.patch` selector used by delivery. Parent directories are created only by the first non-empty write; later mutating progress replaces root `final.patch` while preserving historical execution snapshots. Binary patch capture, replay, merge-tree reconstruction, delivery rehearsal, and subtask archives preserve raw non-UTF-8 file bytes losslessly; UTF-8 requirements apply only to extra-changes review (≤ 256 KiB) and Refactor line-count statistics.

## Delivery phases

A completed mutating task with a deliverable patch uses a `TaskDelivery` queue item. The TUI composer, tracker auto-start and automation save delivery options at launch. A new CLI task without tracker metadata or a delivery override defaults to the current branch. The worker can [push after delivery](#follow-up-push).

For a new delivery, `task commit` requests the current branch and `task pr create` requests a GitHub pull request. [The queue](../src/queue.rs) deduplicates by task across destinations. If delivery is already in flight, both commands return the existing item ID and leave its destination unchanged. Use `forgra queue show <item_id> --json` to verify the destination.

A task awaiting enqueue can show `CompletedPendingDelivery`. An enqueue failure records `delivery_error` in task history. TUI startup and enabled automation cycles reconcile pending deliveries. After enqueue, `Completed` describes the workflow. Check `forgra queue list` and `forgra queue show <item_id>` for the actual delivery outcome.

| Phase | Contract |
| --- | --- |
| Enqueue | Require a deliverable final patch, reject child-subtask or blocked/already-delivered work, deduplicate in-flight delivery, and enqueue required remote sync first. |
| Target preflight | Require a clean target checkout and record its current `HEAD`. Queue-owned git is non-interactive and bounded. |
| Rehearsal | Reset a pooled resolver worktree to that `HEAD`, apply the patch three-way, resolve conflicts if configured, stage, run queue tests, prepare/reuse the commit message, and ensure post-test changes remain inside the original touched paths. |
| Destination | Replay and commit on the current target branch, or commit in the resolver worktree and publish a task/PR branch. |
| Completion | Record commit/publication state, update task delivery metadata, and release or retain the resolver lease according to the outcome. |

Queue tests come from `.forgra/config.json`:

```json
{
  "queue": {
    "tests": [["cargo", "test"]],
    "test_timeout_seconds": 1800
  }
}
```

Queue settings use `tests` and `test_timeout_seconds`. Invalid settings block delivery. Unsupported queue items pause processing across the workspace. Valid items remain inspectable. Pushes require persisted delivery and branch identities.

Workflow, queue, and onboarding tests run directly without cross-process slot locking. The Tests step streams each command's start and result into the step's semantic transcript, and waiting or running tests can be interrupted.

Queue tests stop at the first failure and run with non-interactive Git. The batch timeout covers command execution and defaults to `1800` seconds. Configure a positive value. For task delivery, a timeout, a command launch failure or missing nextest can block the queue item as an infrastructure failure. Fix the environment and retry the item. Code failures can send the task back for test rework. Direct queued Git work blocks with retained output.

For a task targeting a subdirectory, rehearsal tests and agents use the corresponding directory in the resolver checkout. Edits made by tests inside the patch's path set can become part of the rehearsed patch. Extra paths block delivery before target apply.

In `plan_implement_review`, each delivery send-back creates a numbered Rework step. Its replay pointer references the Tests execution that saved the submitted patch. Each round captures a cumulative snapshot in its own execution directory.

The queue snapshots `final.patch` before rehearsal. When delivery tests send a task back to Implement, the Tests execution saves that same snapshot as `delivery-rework.patch`. If another task attempt is active or has superseded the checked attempt, the queue blocks the stale rework request.

Implement replays the snapshot onto the current target `HEAD` in its isolated worktree, using its usual conflict resolver if needed. A missing rework reference blocks replay. Once replay succeeds, retries preserve the worktree's latest edits, including across an interruption between reset and apply. The original Git execution keeps its patch.

After a successful current-branch rehearsal, the queue verifies that the target is still clean and still at the rehearsed `HEAD`, applies the rehearsed patch, stages it, and runs `git commit` with normal hooks. Queue tests are not rerun in the target checkout. If the target head changes, Forgra rehearses once more against the new head; a second race blocks for retry or cancellation.

Task-branch and pull-request delivery do not replay onto the target checkout. They detach the resolver worktree, commit there, update a generated branch, and push with `--force-with-lease` when publication is required. Pull-request delivery always pushes its branch and then creates or updates the GitHub PR. Provider configuration, branch naming, API repository selection, and PR body rules are canonical in [Connectors](connectors.md).

Queued `/git`, selected-path commits, `RemoteSync`, and `RemotePush` operate directly on the target repository and do not use `TaskDelivery` rehearsal. High-risk queued git operations can pause for explicit confirmation.

Only a `/git` command submitted from the TUI composer joins a durable priority group with its required preceding `RemoteSync`. Priority groups run in submission order ahead of ordinary queue items, and a running item always finishes first. Priority work also runs while the queue is paused, including its prerequisite; ordinary work and automatic retries wait for an unpause. Git-panel actions and other queue producers keep ordinary ordering. A priority command waiting for high-risk confirmation stops the priority lane, and later priority commands wait behind it until it is confirmed; confirming and succeeding resumes the episode, while failure, blocking, or cancellation ends it.

When the worker chooses the next item, a runnable priority command may bypass an earlier item only when that item is exactly `Blocked`: an earlier priority group blocked at its first incomplete step, or the first incomplete ordinary item. It never bypasses `Failed`, `Conflict`, `ConfirmationRequired`, `WaitingForUser`, `Interrupted`, or an older pending priority command, and a dependent command never runs without its `RemoteSync` prerequisite. Once all runnable priority work finishes, each bypassed item gets at most one automatic retry in queue order (priority items first, then the ordinary head) through the same explicit retry transition as a manual retry. Retrying stops at the first item that blocks again. A priority failure, block, or cancellation discards pending retries; a later composer `/git` starts a new episode that may retry a still-blocked item once again.

### Conflict recovery

Inspect `forgra queue show <item_id>` and `forgra queue logs <item_id>` before editing anything. For `WaitingForUser`, answer the current question with `forgra queue answer <item_id> <answer>...`. Supply clarification text for an intent question. For a saved ACP permission request (Antigravity, OpenCode, Claude Code, or Copilot), supply an offered option ID. For a structured form, quote the JSON object for your shell and follow the requested schema. The `--json` flag controls command output.

In this state `queue confirm` submits fixed text confirming a retry. That text fails validation for permission requests and structured forms. A batch stays waiting until the last valid answer. The next worker drain supplies the collected answers to the resolver. For a native Muse permission, pass the current queue request token and one-based choice as JSON to `forgra queue answer <item_id> <json>`. Generic confirmation cannot authorize it. See [Muse recovery](muse.md#interrupted-work).

For a task delivery in `Conflict`, resolve and stage the original conflicts in the retained resolver checkout named in the log. Retry with `forgra queue retry <item_id>`. If the target HEAD has moved, Forgra can discard the stale rehearsal and rehearse again. A retry after target replay began can reuse the saved rehearsed patch.

For a direct queued Git operation, work in the **target** checkout. Resolve and stage only the conflicted paths and leave the operation in progress for Forgra to validate and continue on retry. Explicit retry of a retained direct conflict follows manual recovery and clears unanswered dialog state.

`queue confirm` also durably approves a high-risk operation in `ConfirmationRequired`. `queue retry` resets any non-running item to pending through the applicable rehearsal/conflict recovery path. `queue cancel` cancels a non-running item and cleans up its retained conflict lease. These commands do not drain work; the TUI queue worker or automation operator performs execution.

### Follow-up push

When `git.remote_push_after_task_delivery` is enabled in `.forgra/tui.json` (the default), the TUI or automation worker adds a `RemotePush` after eligible current-branch delivery unless a task snapshot overrides it. A push failure blocks only that push item; retry does not replay the completed delivery. Task-branch and PR destinations own their branch push and do not receive the follow-up item. After a successful current-branch `RemotePush` for a task linked to a GitHub issue, Forgra closes the originating GitHub issue non-blockingly (see [Connectors](connectors.md#github-publication)) and cleans up any matching pending Backlog entry.

## Retention and cleanup

| Outcome or action | Worktree and record behavior |
| --- | --- |
| Completed pooled task | Capture patches, release slot to idle, clear reusable path references. |
| Failed, stopped, waiting, interrupted | Retain task record and leased worktree. |
| Successful/ordinary failed rehearsal | Release resolver when recovery evidence is no longer needed. |
| Blocked workflow | Keep editable files at the path in `forgra task show <task_id>` under `worktree_recovery.folder`. On explicit recovery, restore the saved state when execution needs a checkout and apply the usual target refresh. |
| Blocked or conflicted rehearsal | Consult queue metadata for the retained resolver and lease. Use retry or cancel for cleanup. Workflow recovery folders belong to tasks. |
| Normal task cleanup | Refuse running tasks and tasks with an active execution owner; remove only `.forgra/tasks/<task_id>/`; release safe pooled ownership and the recovery HEAD pin when the repository is available, but keep worktree directories. |
| Forced task cleanup | Remove the task record even when it has an active execution owner, but preserve its pooled owner and lease so a surviving worker cannot race with reuse. |
| Age cleanup | Require both task `updated_at` and [Ask conversation activity](workflows.md#built-in-workflows) across executions to predate the cutoff. Skip running or actively owned tasks. Age cleanup excludes force. |
| Worktree prune | Remove only idle pooled directories through the explicit prune path. |

Copy needed recovery files elsewhere before task cleanup. Removing the task directory also removes its editable snapshot, histories and patches, even when cleanup leaves a physical worktree in place.

Cleanup never edits tracked ignore files. `.forgra/` remains excluded through `.git/info/exclude`. Retained logs and patches are inspectable recovery evidence; cleanup does not rewrite older output to apply newer redaction rules.

## Checkout delivery coordination

Forgra coordinates launches through a versioned `.forgra/delivery-gate.json` and a short-lived file lock under the canonical Git working-tree root. Subdirectories share ownership records across workspaces. Linked worktrees remain independent. Queue conflicts, approvals, interruptions and rework retain the pause. A recorded current-branch commit releases it before push. Task branch and pull request publication release it without waiting for integration, so the target checkout may still lack those changes.

A task registers ownership before final Git work or when handing off a nonempty patch without a Git step. Multiple tasks can own the same checkout. After normal dependency checks, Forgra compares owners with the task’s direct `depends_on` IDs and any serial predecessors supplied by the scheduler. It ignores the task itself, indirect dependencies and unrelated owners. Independent workflows, including Ask, can start while delivery is pending. Queue locks and claims still serialize delivery.

New [Queue investigations](tui.md#queue-investigations-and-workflow-recovery) only report on delivery and automatic push failures. Existing workflow investigations can still rehearse restoration from a saved blocked worktree in a separate detached checkout. Fix checks the saved HEAD and patch capture, and can rehearse clean replay against the current target HEAD. `verify_saved_tests` is reproduction-only: for a failed Tests checkpoint it reruns the recorded failed commands from either a saved `worktree_recovery` snapshot or a `Failed` task’s retained worktree when they match the saved configuration, never answers the Tests checkpoint or writes a replacement Tests artifact, and leaves the checkpoint decision to the user even when the checks pass without edits. Verification uses the project environment and rejects Git-visible changes from tests. If untracked files exceed the capture budget, Fix lists suspected generated paths: top-level `generated-*` entries and any untracked file under a directory component named `CMakeFiles`, `__pycache__`, `node_modules`, `target`, `build`, or `dist`, plus files under a `build-*` directory nested inside an `out` directory. Sibling source files are not listed. Clicking **Approve** in the cleanup review dialog immediately creates the cleaned snapshot copy, verifies capture, updates `worktree_recovery.folder` in `task.json` to the new snapshot, and keeps the original directory as a backup, so later Manual Resume restores the approved cleaned snapshot. Declining or closing the review dialog discards the rehearsal and leaves the original snapshot untouched; Manual Resume then still restores the original snapshot and runs the normal recovery checks.

A **Fix** diagnostic can pass its own source or recorded direct blocker after Forgra validates the diagnostic graph, source, workspace and target. A blocker must still be a direct dependency in a problem state. Other direct prerequisites still count. The runner rechecks admission under lock. An unreadable ownership record is an error.

Resume or rework can proceed past the task’s own record. Stopping an idle owner, cancelling delivery or releasing a verified orphan changes only that owner’s record. See [Resolving a Git wait](cli.md#resolving-a-git-wait) before intervening.

Commit generation uses the task worktree or its captured patch for workflow Git steps, the staged delivery paths for the queue and the selected commit scope for the Git panel. The default prompt treats the bounded, redacted evidence as untrusted. Custom templates and frozen snapshots retain their output contracts.

## Refactor recovery

Refactor runs in the implementation worktree. Forgra saves the accepted cumulative patch and HEAD before the request under the accepted Implement or numbered Rework execution; repeated Refactor attempts reuse that frozen baseline and preserve earlier execution artifacts. Its execution `patch.patch` shows only the Refactor delta, while Tests, Review, Git and delivery use the cumulative result in root `final.patch`. Refactor approvals and previews open the selected execution’s saved delta, including historical executions after later retries or repairs; renamed paths reuse aliases for both names.

Refactor statistics are captured from the accepted tree and the populated temporary index alongside the delta. Coverage is complete when every changed path has counts, partial for a unique subset of changed paths, empty when no changed path was countable, and `null` when unavailable or historical. Unchanged content, mode-only changes and pure renames record zero counts; edited renames attribute zero to the source and the comparison once to the destination. Binary, invalid UTF-8 and unreadable entries are omitted without fabricating zeros. An unchanged Refactor keeps the cumulative delivery patch with no Refactor execution patch reference.

Removing all changes requires confirmation even in Auto. Accept ends without delivery. Reject restores the accepted implementation and continues to Tests. On ordinary failure choose Retry, Stop or Continue. Continue restores the accepted patch. Restoration checks HEAD and the captured worktree diff before reversing edits. If they differ, inspect the retained worktree before proceeding.

## Plan subtask worktrees

Each assignment runs in its own isolated worktree. The first starts with an empty inherited patch. Subsequent worktrees replay the verified predecessor diff from a generation-specific cumulative patch. The original task retains the approved Plan and receives the combined implementation for integration. Only its verified final patch is eligible for queue delivery. Preserve the task directories until delivery succeeds or verification establishes an empty result. Resume a blocked preparation from the owning TUI after correcting the reported storage problem.

Normal cleanup waits for the original task to finish and for outstanding delivery items to clear. You can then clean the parent and children in either order. Cleaning the parent first leaves a receipt in each remaining child directory so later cleanup can verify the child result. Forced cleanup deletes only the selected record and leaves no receipt.

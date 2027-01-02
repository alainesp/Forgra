# Automation

Forgra's automation operator evaluates non-interactive triggers, prepares normal workflow tasks, recovers interrupted launches, and drains the shared queue. It uses the same task, artifact, worktree, and delivery contracts as interactive launches; `src/automation.rs` and `src/automation/` own operator-specific behavior.

[Tool approvals](cli.md#tool-approvals) apply to unattended runs too. Auto on a provider that resolves natively can authorize work outside the task directory, including Antigravity edits in other repositories. Writable OpenCode automation runs use OpenCode's configured primary agent and local permissions; the transcript warns that locally allowed actions can bypass Forgra dialogs. Read-only OpenCode roles pass `OPENCODE_CONFIG_CONTENT` defining the managed `forgra-readonly` agent and confirm its ACP mode before every prompt. All native Muse hosts use `--disable-sandbox`. Shell commands run as the local user with access outside the worktree and to the network. Review [Muse permissions](muse.md#permissions-and-sandbox-posture) before unattended runs. OpenCode cost displays prefer provider-reported USD per turn and otherwise may show marked API-equivalent estimates from reviewed vendor rates; those estimates never affect Go allowances or Console budgets. The TUI displays OpenCode Go allowances and Console budgets when OpenCode reports them; these limits are optional, remain authoritative in OpenCode, and do not block or alter unattended execution. Inspect launch warnings and effective settings in the task transcript. Replayable ACP requests pause for an answer. Live-only approvals require an interactive retry in the TUI. Inspect the retained worktree before retrying. Provider denials and timeouts never authorize another attempt. Queue delivery keeps its existing checks.

## Configuration

Automation lives in `.forgra/config.json`:

```json
{
  "automation": {
    "enabled": true,
    "poll_interval_seconds": 900,
    "max_active_tasks": 2,
    "rules": [
      {
        "id": "nightly",
        "trigger": { "type": "schedule", "daily_at": "03:30" },
        "action": {
          "workflow_id": "ask",
          "prompt_template": "Review maintenance risk at {{schedule.due_at}}",
          "labels": ["automation"],
          "serial": true,
          "automation": "auto",
          "jobs": 1
        }
      },
      {
        "id": "ready-issues",
        "trigger": {
          "type": "tracker_issue",
          "connector_id": "github",
          "labels_all": ["ready"],
          "labels_none": ["blocked"]
        },
        "action": {
          "workflow_id": "plan_implement_review",
          "prompt_template": "Handle {{tracker.provider}} {{issue.key}}: {{issue.title}}"
        }
      }
    ]
  }
}
```

Automation defaults to disabled. `poll_interval_seconds` defaults to `900`. `max_active_tasks` defaults to `max(1, available_parallelism / 2)` using integer division, with fallback `1`. The TUI scheduler and tracker auto-starts share this default. Onboarding changes only their `tasks.max_active` override. An explicit `automation.max_active_tasks` remains independent and can exceed the CPU count. Both the polling interval and the automation limit must be positive. Rule IDs must be unique and contain only ASCII letters, numbers, dots, hyphens, and underscores. The IDs `.` and `..` are reserved. Rules default to enabled. Action `jobs` defaults to `1`, `serial` to `false`, and checkpoint automation to its task default.

An action selects `workflow_id`, optional target, prompt template, labels, serial behavior, task checkpoint automation, and jobs. Relative targets resolve from the automation workspace. Actions prepare ordinary `TaskOptions`, including generic tracker source for tracker triggers. The action's `automation` value can inherit the graph's checkpoints (`default`), require them (`manual`) or advance automatically (`auto`). Launches snapshot delivery preferences and skip the TUI's [workflow Tests override](workflows.md#built-in-workflows).

## Triggers

### Schedule

A schedule rule must set exactly one of:

| Field | Meaning |
| --- | --- |
| `every: { "seconds": N }` | Positive interval in seconds. Integer seconds and duration strings such as `"15m"` also work. Forgra writes integer seconds. |
| `daily_at: "HH:MM"` | Next UTC occurrence of the clock time. |
| `weekly_at: "Mon HH:MM"` | Next UTC weekday/time. Object form `{ "weekday": "Mon", "time": "HH:MM" }` is also accepted. |

The only schedule placeholder is `{{schedule.due_at}}`.

Intervals start immediately. Duration strings accept seconds or a suffix of `s`, `m`, `h`, or `d`. Validation rejects intervals beyond the supported date range. If advancing an occurrence would overflow the calendar, the cycle reports a rule error.

Daily and weekly schedules start strictly after the first evaluation, even at the configured time. Editing the time or weekday replaces a pending occurrence that no longer matches. A matching occurrence stays pending even when overdue. An interval edit keeps the pending occurrence once and applies the new period from there.

Schedules initialize even when all slots are occupied. Overlap, capacity limits, and serial deferral leave a due occurrence pending. Recovery also preserves a different pending occurrence. After a fire, missed periods coalesce to the first future boundary. If the pending key was already consumed, the operator advances it without launching another task.

### Tracker issue

`tracker_issue` trims surrounding whitespace from `connector_id` and requires an enabled GitHub, Linear, or Jira tracker. `labels_any`, `labels_all`, and `labels_none` are case-insensitive filters over original provider labels. Unknown trigger types are rejected by the current schema.

Allowed placeholders are `{{issue.key}}`, `{{issue.id}}`, `{{issue.title}}`, `{{issue.body}}`, `{{issue.labels}}`, `{{issue.url}}`, `{{tracker.provider}}`, and `{{tracker.connector_id}}`. Issue-derived values remain untrusted quoted context in the rendered task prompt. Connector authentication and issue semantics are canonical in [Connectors](connectors.md).

Tracker rules query the provider separately from [Backlog synchronization](connectors.md#synchronization). The rule's fire keys and the connector's auto-start links are separate. Avoid overlapping triggers for the same issue unless both launches are intentional. Each matching remote issue has a stable fire key. A key already present in rule state is skipped until an explicit reset removes it.

Before preparing a local task for an unfired, non-serial-deferred tracker candidate whose connector has `claim_on_start` enabled (the default), Forgra runs the [live backlog and assignee verification](connectors.md#backlog-verification-and-claim-on-start). An ineligible issue (already started or assigned to someone else) is recorded as skipped without consuming its fire key, and evaluation continues to later candidates in the same rule. A provider or network error during verification records a rule error without consuming the fire key and stops that rule for the cycle. If local preparation is deferred by the checkout gate or fails, the remote issue is not mutated. Immediately after local preparation succeeds for an eligible candidate, Forgra claims the remote issue (In Progress + self-assign) and persists any non-blocking claim warnings in task metadata, task history, and connector state.

Define triggers in `automation.rules`. Unsupported fields block the worker. See [configuration parsing](../src/automation/types.rs) and [launch recovery](../src/automation/launch.rs).

## Cycle and concurrency

`forgra automation run --once` executes one cycle. Without `--once`, the operator reloads configuration and repeats at the configured poll interval until automation becomes disabled.

The [operator](../src/automation/operator.rs) acquires the workspace guard and publishes `.forgra/automation/operator.lock` once per invocation, including disabled runs. Loop mode holds it across sleeps.

Each cycle loads the validated configuration and `.forgra/automation/state.json`. When enabled it proceeds in this order.

1. Check task execution locks, reconcile idle pending deliveries, and assess automation capacity.
2. Recover prepared launches before evaluating new fires.
3. Evaluate configured rules in file order, respecting `max_active_tasks` and same-rule overlap.
4. Persist fire/due state before executing prepared manifests.
5. Execute non-serial prepared launches concurrently. A serial launch waits for the preceding concurrent batch, runs alone, and delays the following batch.
6. Persist launch outcomes, reconcile delivery again, and drain the shared queue with the configured remote-push behavior.

Disabled automation records the evaluation time and returns that exact disabled cycle report without evaluating rules or draining the queue. Loop mode forwards the report directly, including the configured poll interval and active-task limit; plain-text output remains `automation disabled`.

`max_active_tasks` bounds automation work across live tasks, other occupied slots, recovered launches, and new launches. Tasks without an automation source are outside this limit. A blocked task releases its slot and still prevents new work for its rule. Automation tasks in `WaitingForUser` or `CompletedPendingDelivery` still occupy capacity without a live worker. Each task's internal `jobs` setting is separate.

A live automation task with an execution lock can outlast a cycle. Its owner counts toward capacity even during a manual resume before the status changes or a manifest exists. Both delivery reconciliation passes leave live tasks untouched. A live serial task prevents all launches. When other automation owners are live, the operator defers a ready serial launch and all launches that follow it until a later cycle. This applies to recovered launches and new fires.

An enabled cycle can drain pending work from other launchers even if no rule fires. `automation: "auto"` controls workflow checkpoints. Saved harness questions still need [answers and resume](cli.md#answering-a-waiting-task), unless `questions.auto_answer: "recommended"` in `.forgra/config.json` automatically answers eligible recommended model questions during unattended runs before they pause as saved waiting questions. See [Muse recovery](muse.md#interrupted-work) for interrupted writable turns.

Queue draining uses the same clean checks, rehearsal, conflict, scope, and publication path described in [Worktrees](worktrees.md). Trigger evaluation itself never mutates the target checkout.

## State and prepared-launch recovery

`.forgra/automation/state.json` stores a version, last evaluation time, and per-rule fired keys, last fire, last error, and next due time. The supported version is `1`. Loading or saving another version fails. Writes are atomic and blocking.

The operator first creates a queued task with automation source metadata. It writes `.forgra/tasks/<task-id>/tui-launch.json` and records the fire key and schedule advancement before execution. If the process exits after task preparation, the next cycle scans automation-owned tasks for recoverable manifests in creation order.

When diagnosing a deferred launch, compare the saved fire key with the task manifest and check for a live owner before resetting a rule. [Prepared-launch recovery](../src/automation/launch.rs) can restore a consumed key from an existing task.

The operator tries to acquire each task's execution lock and re-reads the metadata before changing any recovery record. It keeps the lock through execution and manifest cleanup. A live owner's records remain untouched.

- For a repeated `(rule_id, fire_key)`, a live owner takes priority. Otherwise the earliest creation time wins, with the UUID breaking ties. The operator blocks idle duplicates and reports the task IDs.
- A malformed or unsupported manifest pauses launches for the affected rule and stays untouched. A queued task without a manifest is blocked for explicit recovery. Before blocking, the operator saves the fire key and appends a diagnostic to task history. Existing manifests and earlier history remain available.
- An unsupported task or manifest pauses its owning rule and reserves capacity. Unknown ownership pauses launches for the cycle. The worker leaves the record intact.
- The operator restores fire keys and schedule timing for live and deferred work before evaluating new fires. An existing last-fire key wins a timestamp tie between sibling tracker issues. Eligible `Running` and `Stopped` tasks get resume manifests when admitted for execution.
- When a stored task ID disagrees with its directory, the operator reports both IDs and skips the record. It leaves the files in place and continues with unrelated rules and the queue.

This boundary prevents a crash between preparation and state persistence from producing a duplicate remote-trigger launch while keeping the already-created task recoverable.

## Locking and status

The operator and reset command hold an exclusive OS lock on `.forgra/automation/operator.guard` for their entire lifetime. Administrative unlock takes the same guard. The guard file stays in place after release. Its presence alone says nothing about ownership.

The operator publishes `operator.lock` atomically without overwriting an existing file. This diagnostic record contains the PID, start time, executable, working directory, and owner token.

`automation status` is read-only and reports:

| State | Meaning |
| --- | --- |
| `unlocked` | No operator lock exists. |
| `active` | The recorded PID is live or cannot be verified, or the malformed or pidless record is less than one hour old. |
| `stale` | The process is confirmed dead, or a malformed or pidless record (including invalid UTF-8) has a modification time at least one hour old. |

Normal acquisition removes a confirmed stale lock and creates a new tokened lock. Release removes the file only if the token still matches, so an older owner cannot delete a replacement.

`forgra automation unlock --force` is an administrative stale-lock cleanup. `--force` is required; active locks are refused; no process is killed. If no lock exists it reports an unchanged unlocked state. With `--json`, the command returns an `AutomationLockStatus` directly: `unlocked` represents this no-op, while `stale` represents the lock that was removed.

## Reset and failure semantics

`forgra automation reset --rule <id>` acquires the operator lock and clears the rule's fired keys, last fire, last error, and next due time. Adding `--fire-key <key>` removes only that key and clears last-fire fields only when they refer to it. Resetting while an active operator owns the lock fails.

Failures are explicit:

- Config validation fails before trigger execution.
- A rule lookup, provider, rendering, target, or preparation error is recorded as that rule's `last_error` and in the cycle report; other rules continue.
- If preparing an issue fails, the report includes its fire key. Earlier prepared launches still run. The operator stops that rule for the cycle and continues with other rules and queue processing. An issue with no durable task remains eligible.
- The latest rule error survives successful sibling launches, skips, and idle evaluations. A later launch cycle without errors for that rule or a full rule reset clears it.
- A normal fire key is consumed when preparation succeeds, before task execution. A later task failure does not silently refire the same issue/schedule occurrence; use retry/resume for the task or reset the fire key intentionally.
- Prepared task execution failures are reported per launch and retained as normal task records.
- Queue item failures remain durable blocked/failed/conflicted queue state. A busy queue reports `busy` with zero items processed and lets the current owner continue. A queue-drain infrastructure error fails the cycle.
- A task metadata read failure stops the cycle because the operator cannot determine execution ownership. It leaves the file in place.
- Storage, coordination, and durable-write failures stop the cycle. If execution encounters one, the operator keeps the manifest for recovery, waits for already-started siblings, and skips all later batches and queue draining.

Use `automation status`, task metadata, queue state, and connector state together when diagnosing a missed or repeated launch. Public command side effects are summarized in [CLI](cli.md).

## Deferred Git launches

An unrelated delivery owner leaves new fires eligible. Before preparing a fire, Forgra checks that it can read the checkout ownership snapshot. Recovery checks prepared tasks against saved direct prerequisites and any diagnostic origin. The runner rechecks [admission](worktrees.md#checkout-delivery-coordination) under lock. Deferred launches retain their manifests and fire reservations while the operator drains the queue. Eligibility is checked again on the next cycle or `--once` invocation.

## Copilot automation

Configure an exact model ID before unattended writes. The CLI sandbox may be disabled. Provider-native Auto is unavailable; local Auto can still stop for a decision.

Resolve login and policy failures through the native CLI. Inspect pending submissions in the retained worktree and use explicit recovery before resuming automation. See [compatibility and recovery](copilot.md).

## OpenCode unattended recovery

A stalled OpenCode turn retains its worktree for manual recovery. Inspect the task before resuming or retrying. Provider retry waits can occupy a worker indefinitely. Built-in workflow harness steps do not expose a user-configurable step timeout in `.forgra/config.json` or `.forgra/tui.json` (only compiled Rust workflow step definitions set `timeout_seconds`, and the built-ins default to `0`); `queue.test_timeout_seconds` bounds queue test commands only.

## Plan subtask groups

Explicit execution of a suggested split belongs to the owning TUI. The original workflow retains trigger ownership and delivery settings. Automation skips launch recovery for group members and can reconcile the original task's verified delivery.

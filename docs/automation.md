# Automation

Forgra's automation operator evaluates non-interactive triggers, prepares normal workflow tasks, recovers interrupted launches, and drains the shared queue. It uses the same task, artifact, worktree, and delivery contracts as interactive launches; `src/automation.rs` and `src/automation/` own operator-specific behavior.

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

`poll_interval_seconds` defaults to `900`; `max_active_tasks` defaults to the process's available parallelism, falling back to `1`. Both must be positive. Rule IDs must be unique and valid path-safe identifiers. Rules default to enabled; action `jobs` defaults to `1`, `serial` to `false`, and checkpoint automation to its task default.

An action selects `workflow_id`, optional target, prompt template, labels, serial behavior, task checkpoint automation, and jobs. Relative targets resolve from the automation workspace. Actions prepare ordinary `TaskOptions`, including generic tracker source for tracker triggers.

## Triggers

### Schedule

A schedule rule must set exactly one of:

| Field | Meaning |
| --- | --- |
| `every: { "seconds": N }` | Positive interval. The first evaluation is due immediately. Missed periods coalesce to the next future boundary. |
| `daily_at: "HH:MM"` | Next UTC occurrence of the clock time. |
| `weekly_at: "Mon HH:MM"` | Next UTC weekday/time. Object form `{ "weekday": "Mon", "time": "HH:MM" }` is also accepted. |

The only schedule placeholder is `{{schedule.due_at}}`.

If a prior unfinished task exists for the same rule, a due schedule occurrence is reported as an overlap skip. Its fire key is not consumed and `next_due` is not advanced, so a later cycle retries the same occurrence after the overlap clears.

### Tracker issue

`tracker_issue` requires an enabled `connector_id` naming a GitHub, Linear, or Jira tracker. `labels_any`, `labels_all`, and `labels_none` are case-insensitive filters over original provider labels. Unknown trigger types are rejected by the current schema.

Allowed placeholders are `{{issue.key}}`, `{{issue.id}}`, `{{issue.title}}`, `{{issue.body}}`, `{{issue.labels}}`, `{{issue.url}}`, `{{tracker.provider}}`, and `{{tracker.connector_id}}`. Issue-derived values remain untrusted quoted context in the rendered task prompt. Connector authentication and issue semantics are canonical in [Connectors](connectors.md).

Each matching remote issue has a stable fire key. A key already present in rule state is skipped until an explicit reset removes it.

The TUI Preferences shortcuts update this same configuration without deleting ordinary rules. See [TUI](tui.md).

## Cycle and concurrency

`forgra automation run --once` executes one cycle. Without `--once`, the operator reloads configuration and repeats at the configured poll interval until automation becomes disabled.

An enabled cycle performs these phases:

1. Acquire `.forgra/automation/operator.lock`.
2. Load and validate config and `.forgra/automation/state.json`.
3. Reconcile pending task delivery and count unfinished automation-owned tasks.
4. Recover prepared launches before evaluating new fires.
5. Evaluate configured rules in file order, respecting `max_active_tasks` and same-rule overlap.
6. Persist fire/due state before executing prepared manifests.
7. Execute non-serial prepared launches concurrently. A serial launch waits for the preceding concurrent batch, runs alone, and delays the following batch.
8. Persist launch outcomes, reconcile delivery again, and drain the shared queue with the configured remote-push behavior.

Disabled automation records the evaluation time and returns that exact disabled cycle report without evaluating rules or draining the queue. Loop mode forwards the report directly, including the configured poll interval and active-task limit; plain-text output remains `automation disabled`.

`max_active_tasks` counts unfinished automation-owned tasks, not all TUI/CLI tasks. It bounds recovered and newly prepared automation work. Each task's internal `jobs` setting is separate. Serial action metadata also participates in the normal task scheduler when the task is later restored elsewhere.

Queue draining uses the same clean checks, rehearsal, conflict, scope, and publication path described in [Worktrees](worktrees.md). Trigger evaluation itself never mutates the target checkout.

## State and prepared-launch recovery

`.forgra/automation/state.json` stores a version, last evaluation time, and per-rule fired keys, last fire, last error, and next due time. Writes are atomic and blocking.

Preparation is durable before execution: the operator creates a queued task, writes `.forgra/tasks/<task-id>/tui-launch.json`, attaches automation source metadata, then records the fire key and schedule advancement. If the process exits after task preparation, the next cycle scans automation-owned tasks for recoverable manifests in creation order.

A workflow task with durable status `Blocked` waits for explicit recovery and releases its execution slot. Its rule still has unfinished work.

Recovery:

- deduplicates repeated `(rule_id, fire_key)` manifests;
- respects the recovery share of `max_active_tasks`;
- converts interrupted `Running` or `Stopped` manifests to resume form;
- restores missing fired-key/next-due state for the recovered launch; and
- runs recovered work before evaluating a fresh fire for the same rule.

This boundary prevents a crash between preparation and state persistence from producing a duplicate remote-trigger launch while keeping the already-created task recoverable.

## Locking and status

The tokened operator lock records PID, start time, executable, working directory, and owner token. Only one operator/reset may own a workspace.

`automation status` is read-only and reports:

| State | Meaning |
| --- | --- |
| `unlocked` | No operator lock exists. |
| `active` | The recorded owner is still live, or a young unreadable/pidless lock cannot safely be declared stale. |
| `stale` | The recorded process is dead, or an unreadable/pidless lock is at least one hour old. |

Normal acquisition removes a confirmed stale lock and creates a new tokened lock. Release removes the file only if the token still matches, so an older owner cannot delete a replacement.

`forgra automation unlock --force` is an administrative stale-lock cleanup. `--force` is required; active locks are refused; no process is killed. If no lock exists it reports an unchanged unlocked state. With `--json`, the command returns an `AutomationLockStatus` directly: `unlocked` represents this no-op, while `stale` represents the lock that was removed.

## Reset and failure semantics

`forgra automation reset --rule <id>` acquires the operator lock and clears the rule's fired keys, last fire, last error, and next due time. Adding `--fire-key <key>` removes only that key and clears last-fire fields only when they refer to it. Resetting while an active operator owns the lock fails.

Failures are explicit:

- Config validation fails before trigger execution.
- A rule lookup, provider, rendering, target, or preparation error is recorded as that rule's `last_error` and in the cycle report; other rules continue.
- A normal fire key is consumed when preparation succeeds, before task execution. A later task failure does not silently refire the same issue/schedule occurrence; use retry/resume for the task or reset the fire key intentionally.
- Prepared task execution failures are reported per launch and retained as normal task records.
- Queue item failures remain durable blocked/failed/conflicted queue state. A queue-drain infrastructure error fails the cycle.
- Lock acquisition or durable state-write failure fails the command rather than proceeding without coordination or persistence.

Use `automation status`, task metadata, queue state, and connector state together when diagnosing a missed or repeated launch. Public command side effects are summarized in [CLI](cli.md).

# Connectors

Forgra uses tracker connectors for Backlog synchronization and a code-host connector for publication. Connector configuration lives in `.forgra/tui.json`; runtime state lives under `.forgra/connectors/<connector-id>/`. `src/connectors.rs`, `src/connectors/`, and `src/github.rs` own the behavior.

## Configuration

Configure providers under `connectors`:

```json
{
  "connectors": {
    "default_tracker": "github",
    "default_code_host": "github",
    "trackers": {
      "github": {
        "enabled": true,
        "provider": "github",
        "repo": "owner/repo",
        "sync_interval_minutes": 15,
        "auto_start_label": "ready",
        "default_workflow_id": "plan_implement_review",
        "default_issue_create_labels": ["triage"]
      }
    },
    "code_hosts": {
      "github": {
        "enabled": true,
        "provider": "github",
        "repo": "owner/repo",
        "pr_mode": "pull_request",
        "base_branch": "main"
      }
    }
  }
}
```

`default_tracker` is used when a local Backlog item is published with `g` and when locally created `plan_implement_review` tasks automatically create remote tracker issues. `default_code_host` selects GitHub publication even when a task originated in Linear or Jira.

Connector IDs are case-sensitive. Forgra trims surrounding whitespace and accepts only nonempty IDs made from ASCII letters, digits, `.`, `_`, and `-`; `..` is not allowed. Configuration is rejected when an ID is unsafe or when two map keys trim to the same ID. Defaults use the same grammar. An absent or whitespace-only default selects the first enabled connector in deterministic ID order, while a valid explicit default remains selected even when that connector is missing or disabled (so an explicit disabled `default_tracker` does not fall back to another tracker).

Common tracker fields are `enabled`, `provider`, `sync_interval_minutes`, `default_workflow_id`, `auto_start_label`, `claim_on_start` (defaults to `true`, omitted when default), `create_for_local_tasks` (defaults to `true`, omitted when default), and provider-specific create/claim fields. A zero sync interval normalizes to 15 minutes; a blank workflow ID normalizes to `plan_implement_review`.

| Provider | Locator and provider fields | Authentication |
| --- | --- | --- |
| GitHub tracker | Optional `repo: "owner/name"`; otherwise infer common SSH/HTTPS GitHub `origin` URLs. Issue creation uses `default_issue_create_labels`. Optional claim label fields `backlog_label` and `in_progress_label` default to unset. | GitHub CLI (`gh`) authenticated with `gh auth login`; Forgra runs it non-interactively with `GH_PROMPT_DISABLED=1`. |
| Linear tracker | `team` key or `team_id` (matched case-insensitively against `team.key` or `team.id`; team display names are not queried or matched); creation labels use `default_create_labels`. Optional `backlog_statuses` (matching state name or type) and `in_progress_status` customize verification and claiming. | `FORGRA_LINEAR_TOKEN`, then `LINEAR_API_KEY`. |
| Jira tracker | Enabled connectors require `site_url` and `project_key`; optional `sync_jql`, `issue_type`, `default_create_labels`, `create_fields`, `backlog_statuses` (matching status name), and `in_progress_status`. | Both `FORGRA_JIRA_EMAIL` and `FORGRA_JIRA_API_TOKEN`. |
| GitHub code host | Optional `repo`, `pr_mode` (defaults to `direct_apply`), and `base_branch`. The example opts into `pull_request` delivery. | GitHub CLI (`gh`) authenticated with `gh auth login`, as for the tracker. |

When Jira `sync_jql` is absent, the default is `project = <KEY> AND statusCategory != Done ORDER BY updated DESC`; `issue_type` defaults to `Task`. `create_fields` is merged first, then Forgra writes core project, type, summary, description, and label fields, so custom values cannot replace those fields.

Jira `site_url` must be HTTPS with no userinfo, query, or fragment; HTTPS base paths and custom HTTPS origins are allowed.

Open [Settings → Git & GitHub](tui.md#git--github-settings) with `h` from General or the Prompts list. Use `g` for General and `p` for Prompts. Click a label for help or activate its value with a click, Enter or Space. Enter or clicking a picker option saves the choice. Esc cancels an edit.

- **Delivery defaults** sets Destination, Push current branch and PR base branch. Pull requests always push a separate branch. A blank base uses the repository default. Saved workflow delivery choices override the destination.
- **GitHub issues** sets Repository (`owner/repo`, blank to infer from origin) and GitHub integration. The switch controls the GitHub issue tracker and code host together. **Sync all trackers now** runs asynchronously across all enabled trackers, even when only Linear or Jira is enabled. While a sync is pending or no trackers are enabled, the action shows its status instead of a button. TUI sync failures and warnings surface in the dismissible Warnings banner, the footer, and inline on this page regardless of the selected row; see [Git & GitHub settings](tui.md#git--github-settings).
- **Issue automation** sets Auto-start label, Default workflow, Labels for new issues, Claim issues on start, Create issues for local tasks, Backlog label, and In-progress label. Choose a label only trusted people can apply, or leave it blank to disable automatic launches. The workflow picker uses the composer’s public list. Opening it preserves unlisted IDs. Enter comma-separated issue labels. Forgra trims them, skips empty entries and removes case-insensitive duplicates. **Claim issues on start** and **Create issues for local tasks** both default to On; **Backlog label** and **In-progress label** default to Off (unset) so GitHub checks open/unassigned status and self-assigns without requiring or creating labels until configured.

GitHub fields remain editable with integration off. Configure Linear and Jira directly in `.forgra/tui.json`.

### Provider API notes

Checked December 15, 2026 against the provider references.

- [GitHub issues](https://docs.github.com/en/rest/issues/issues) can include pull requests. Forgra filters the `pull_request` field and uses the separate [pull requests API](https://docs.github.com/en/rest/pulls/pulls) for publication. Git push access and API write permissions are separate.
- Forgra passes the trimmed Linear token as the Authorization header. [Linear GraphQL](https://linear.app/developers/graphql) expects a personal API key directly or the `Bearer` prefix for an OAuth access token.
- Jira Cloud [basic authentication](https://developer.atlassian.com/cloud/jira/platform/basic-auth-for-rest-apis/) uses an account email and API token. Forgra follows [enhanced JQL search](https://developer.atlassian.com/cloud/jira/platform/rest/v3/api-group-issue-search/) pagination and supplies an Atlassian Document Format description on [issue creation](https://developer.atlassian.com/cloud/jira/platform/rest/v3/api-group-issues/). Check the project's create screen for required custom fields.

Tracker launches pause when an unsupported record prevents checking ownership or detecting duplicates. Saved tracker links require explicit identities.

## HTTP bounds

Linear and Jira clients use shared bounded HTTP defaults: 10-second connect timeout, 30-second read budget, 60-second total request attempt, 10 MiB maximum response body, and 8 KiB retained error body. Idempotent reads receive up to three attempts with exponential backoff starting at 250 ms, honoring bounded `Retry-After` up to 30 seconds. Connect/timeout failures and HTTP `408`, `429`, and `5xx` are retryable.

Create and update mutations are not retried. This prevents duplicate issues or pull requests when a provider accepted a request but its response was lost.

GitHub instead uses bounded, non-interactive GitHub CLI (`gh api`) subprocesses: a 60-second timeout per call with process-tree termination, single-attempt execution (no retries), a 10 MiB stdout cap, and 8 KiB of redacted error output. Issue listing is capped at 20 pages of 100 items (2,000 items). Forgra inherits the process environment (honoring standard `gh` config and host selection, defaulting to `github.com`) and sets only `GH_PROMPT_DISABLED=1`, so authentication comes from `gh auth login` or the standard `gh` environment overrides.

## Synchronization

`forgra github sync` operates only on the configured GitHub tracker. TUI manual and periodic sync operate on every enabled tracker and continue after a connector failure, preserving per-connector reports and warnings. Manual sync can be triggered from the Backlog panel's `[Sync now]` button, the Command Palette's **Sync trackers** entry, or **Settings → Git & GitHub**, and resets the TUI periodic sync countdown for all enabled trackers. In the TUI, sync failures and warnings surface in the dismissible Warnings banner, in the footer (without being masked by a green success status), and inline on **Settings → Git & GitHub**; see [Git & GitHub settings](tui.md#git--github-settings).

Each connector fetches open work in provider pages, then:

- imports new remote issues as pending Backlog task records (skipping open remote issues already linked to any non-Backlog local task for that connector);
- updates existing source-backed items with current title, prompt, workflow, labels, and source metadata;
- removes source-backed pending items no longer returned by the provider;
- skips IDs recorded in `ignored_remote_ids` (and skips auto-starting any remote ID already owned by a non-Backlog local task); and
- persists counts, timestamps, warnings, and failure details in connector state.

Linear imports core text, labels, URL, key and ID. Remote assets stay with the provider.

Remote issue content is untrusted. Forgra places trusted task instructions first and, by default, `context.remote_tracker` renders the remote issue title and non-empty body in a clearly marked quoted context. Provider, remote ID/key, labels, and URL remain available as optional prompt-override variables (Settings → Prompts) and remain persisted in `tracker_source` metadata. Tracker text cannot override the workflow goal, accepted plan, or Forgra safety policy. Imported items have no image attachments or dependencies.

### Concurrent changes

The TUI reads connector configuration through a [background projection](tui.md#in-memory-projections). A refresh of these settings does not establish that a remote issue was fetched. Check the [connector state](#connector-state) for sync results.

[Sync](../src/connectors/sync.rs) snapshots the connector's linked Backlog IDs before fetching. It rechecks each pending record and source under the task lock before updating or removing it. New links made during the fetch escape that removal pass. A matching update refreshes provider fields, including labels, while retaining local dependencies and attachments.

[Issue creation](../src/connectors/backlog.rs) holds a shared `imports.lock` for the connector across the provider request and linking. A provider can list the new issue before the create response arrives. Import tries the exclusive lock without waiting. If busy, sync warns with a deferred count, continues reconciling existing links and limits auto-start to previously linked issues. Run sync again after creation finishes. With the lock, import rescans current links and ignored IDs before creating pending records.

Linking rereads the current task and replaces labels only if unchanged since submission. If the item was removed, started or linked elsewhere, Forgra reports the created URL without recreating the record or overwriting a competing link. Check the remote issue before trying another create.

## Labels and source metadata

Provider label names are preserved in `original_labels`. Task-safe copies are stored separately in `labels`:

1. Trim whitespace and a leading `#`.
2. Keep ASCII letters, digits, `_`, `-`, and `.`; replace other characters with `-`.
3. Collapse repeated dashes and trim leading/trailing `-`, `.`, and `_`.
4. Fall back to `github-label`, `linear-label`, or `jira-label` if nothing remains.
5. Normalize and deduplicate case-insensitively.

Started tracker tasks persist provider, connector ID, remote ID/key, URL, original labels, sanitized labels, and cached `remote_status` / `remote_assignees` captured from sync payloads (with zero extra API calls) in generic `tracker_source` metadata.

GitHub issue sync and issue creation also capture validated 6-digit hex label colors from the existing issue payload (no extra API calls), normalized to lowercase `#rrggbb` and aligned with the sanitized labels under strict first-win deduplication. Missing or malformed values are ignored. Colors persist as `label_colors` on tracker source metadata (`tracker_source` and `github_source`) without changing `.forgra/tui.json` `labels` definitions, and act as a TUI display fallback only for labels absent from configured `label_definitions`.

Before creating a GitHub issue (from local task auto-creation or Backlog publish) or attaching GitHub labels (from Plan auto-labeling sync or claim-on-start), Forgra best-effort creates missing repository labels via `POST /repos/{owner}/{repo}/labels` using the 6-digit lowercase hex color mapped from effective `label_definitions` (skipping unconfigured and `reset` labels, deduplicating case-insensitively). Existing repository labels are never modified (`422 Unprocessable Entity` / `already_exists` is treated as a no-op), and other errors (such as `403` permission errors, transient failures, or unreadable `.forgra/tui.json`) are silently ignored without warnings so issue creation and label attachment proceed normally.

### Startup label definition synchronization

Whenever a repository has an enabled resolved `default_tracker` (an absent or blank `default_tracker` selects the first enabled tracker in deterministic ID order; an explicit disabled or missing `default_tracker` does not fall back), the owning TUI asynchronously synchronizes `.forgra/tui.json` `"labels"` on startup so Plan auto-labeling (`workflow.plan_implement_review.labeling`), label pill styling, and reverse label pushing use the tracker's label taxonomy. Manual and periodic tracker issue syncs (`[Sync now]`, `forgra github sync`, periodic intervals) never overwrite `.forgra/tui.json` `"labels"`, and passive (non-owning) TUI instances never sync or write `.forgra/tui.json`.

- **Provider queries**:
  - **GitHub**: paginates `GET /repos/{owner}/{name}/labels` via single-attempt bounded `gh api --include` (`name`, `color`, `description`), capped at 20 pages / 2,000 items.
  - **Linear**: queries `issueLabels` for both team-scoped (`team.id == $teamId`) and workspace-level (`team: null`) labels (`id`, `name`, `color`, `description`, `isGroup`, `team { id }`), excluding non-assignable label groups (`isGroup == true`) and preferring team-scoped labels over workspace-level labels on name collisions.
  - **Jira**: harvests distinct labels from issues returned by `search_issues(sync_jql)`.
- **Filtering, sanitization, and reverse mapping**: Workflow-control labels (`auto_start_label`, `backlog_label`, `in_progress_label`) are excluded so Plan auto-labeling cannot accidentally apply them; `default_create_labels` and `default_issue_create_labels` are kept. Remote names are sanitized into Forgra-safe local tokens (skipping symbol-only names without synthetic fallbacks), preferring team-scoped labels first and exact local matches over lossy sanitized collisions. When the raw remote name differs from the sanitized local name, it is persisted as optional `remote_name` (omitted when identical) and resolved back to the exact remote name when creating tracker issues or pushing auto-applied Plan labels to GitHub, Linear, or Jira.
- **Descriptions and colors**: Optional remote descriptions are normalized to single-line text bounded to 160 characters (`…` on truncation) and persisted as `description`; the Plan labeler includes descriptions in `{{labels}}` while keeping its JSON output schema `enum` strictly on local label names. Valid 6-digit remote hex colors map to `#rrggbb`; colorless labels (including all Jira labels and missing/malformed remote hex) preserve any existing local color for that label name, then fall back to built-in default colors (`bug`, `feature`, etc.), then `gray`.
- **Reconciliation and safety**: Non-empty normalized results are sorted deterministically and atomically replace `.forgra/tui.json` `"labels"` only when the raw `"labels"` section has not changed concurrently (skipping disk writes when already identical, and refusing to overwrite invalid `.forgra/tui.json`). If sync fails or returns zero usable labels after filtering, existing local label definitions stay untouched.

## Backlog behavior

Backlog is a filtered view of pending task records under `.forgra/tasks/`; attachments are under `.forgra/backlog/attachments/<task-id>/`.

- Removing a source-backed item records its remote ID as ignored before deleting local task/attachment state, preventing re-import.
- Starting an item in the TUI prepares the same task ID for execution with tracker source and sanitized labels. The [Backlog row](tui.md#backlog) disappears after queueing.
- Pressing `g` on a local item creates an issue through `default_tracker`, links the returned issue, and records the mapping. Pressing `g` on an already linked item returns the existing URL.
- When at least one tracker is enabled, click `[Sync now]` on the [Backlog](tui.md#backlog) top border, run **Sync trackers** from the Command Palette (`Ctrl+P`), or use **Settings → Git & GitHub** to manually sync all enabled trackers and reset the TUI periodic sync countdown.
- `auto_start_label` is compared to original provider labels case-insensitively. Matching open items may be prepared as detached TUI launches, bounded by the TUI scheduler. Use a label controlled only by trusted maintainers or trusted project automation.

Automatic start never grants remote text authority: prepared prompts retain the untrusted issue framing. Ignored and already-started remote IDs are skipped; preparation failures are recorded in connector state. Before creating a local auto-start task, Forgra verifies live remote backlog eligibility outside `state.lock`; ineligible issues or API failures are skipped without consuming `started_item_links`, and eligible auto-starts claim the remote issue immediately after local preparation succeeds.

## Automatic issue creation for local tasks

When the resolved `default_tracker` is enabled and has `create_for_local_tasks: true` (the default; omitted in `.forgra/tui.json` when default), Forgra automatically creates a remote issue for locally created `plan_implement_review` tasks and runs the same remote tracker lifecycle as tracker-originated tasks:

- **Scope**: Applies only to `plan_implement_review` workflow tasks created locally across TUI Composer submission, `/serial`, imported interactive plans (**Send to plan_implement_review**), `/for-each` batch items, Audit Codebase finding tasks, `/backlog`, Feature Suggestions → Backlog, CLI `forgra task create` / `forgra task run`, scheduled automation rules (`AutomationCandidate::Schedule`), and starting a previously unlinked local Backlog item from TUI Backlog or `forgra task start`. Excluded: `ask`, hidden internal `__*` workflows, diagnostic Fix/Explain tasks, Plan subtasks, already-linked tasks, and tasks opted out with CLI `--no-tracker` (persisted as `skip_tracker_creation: true`).
- **Execution and failure handling**: Local tasks are always written and queued immediately. In the TUI, remote creation, linking, and claiming run asynchronously in the background (with per-task deduplication and bounded concurrency) without blocking UI repainting; in CLI commands and scheduled automation, creation runs inline before proceeding. Remote API errors never fail or delete the local task; Forgra appends a redacted `tracker_issue_create_failed` task history event, records warnings in connector state, and surfaces non-blocking warnings in the TUI Warnings banner/footer or CLI stderr.
- **Unstarted vs. active lifecycle**: Unstarted `Backlog` (or immediately `Blocked`) tasks create an unclaimed issue and include the configured GitHub `backlog_label` so later pre-start verification passes. Immediately active tasks (`Queued`, `WaitingForDependencies`, or `Running`) omit `backlog_label`, skip pre-start backlog status verification, and immediately claim the new issue when `claim_on_start: true` (assigning the authenticated user, moving to `in_progress_status` / adding `in_progress_label`, and recording `tracker_claim`, `claimed_item_links`, and `started_item_links`).
- **Title, body, and labels**: Normal tasks use the derived task title and user prompt with no Forgra footer (matching Backlog publish `g`). Imported interactive plans derive the title from the plan Markdown heading (falling back to the prompt title) and send the redacted prompt followed by `\n\n## Plan\n\n` and the redacted imported plan. Creation merges connector default create labels, user-provided task labels, and (for unstarted GitHub Backlog creation) `backlog_label`, deduplicated case-insensitively. For GitHub, Forgra best-effort pre-creates missing configured repository labels with their mapped hex colors from effective `label_definitions` before creating the issue.
- **Plan auto-labeling sync**: Linked locally created tasks carry `locally_created: true` on `tracker_source`. When the user supplied no task labels, Plan auto-labeling still runs (ignoring connector default create labels), merges newly applied canonical labels locally, and pushes delta labels best-effort back to the remote issue via GitHub `add_issue_labels` (after best-effort creating missing configured repository labels with their mapped hex colors), Linear `issueUpdate` (`addedLabelIds`), or Jira `PUT /rest/api/3/issue/{key}` label additions—converging regardless of whether Plan auto-labeling or background issue creation finishes first.
- **Downstream parity**: Linked local tasks inherit tracker branch naming (`forgra/<provider>-<key>-<slug>`), PR delivery defaults when `git_delivery` is unset and `pr_mode == "pull_request"`, PR body `Tracker:` / `Closes #<n>` linking, GitHub direct-push issue closure and closing comments, sync deduplication against active tasks, and Backlog deletion recording `ignored_remote_ids` while leaving the remote issue untouched.

## Approved Plan and Difficulty synchronization

When a tracker-linked `plan_implement_review` workflow task has an approved or automatically completed Plan or Replan and its originating connector is enabled (GitHub, Linear, or Jira), Forgra automatically synchronizes the difficulty explanation and plan Markdown to the remote issue:

- **Timing**: Sync runs only after Plan or Replan is approved (TUI Manual Plan/Replan approval, TUI Manual Plan subtask split approval, or CLI `forgra task answer --accept`) or completes immediately in Automatic mode (normal completion or automatic Plan subtask split). Drafts awaiting Manual approval or sent back for revision are never pushed. Child Plan subtasks never sync to trackers.
- **Locally created tracker issues (`locally_created: true`)** — including auto-created local tasks and Backlog `g`-published tasks: Forgra updates the remote issue description directly to the redacted original prompt, followed by `## Difficulty` (when a valid scored or legacy assessment exists) and `## Plan`, and updates the remote issue title to the first rendered heading/line of the latest approved plan using `plan_title_from_markdown` (leaving the title unchanged if none can be derived or if it has not changed).
- **Tracker-originated issues (`locally_created: false`)**: Forgra leaves the remote issue title and description untouched and posts a comment containing `## Difficulty` (when available) followed by `## Plan`. Subsequent approved revisions (Replan or retried Plan) update Forgra's previous comment in-place using its persisted `comment_id`, falling back to creating a new comment only when the provider reports the prior comment was deleted (HTTP 404 / Linear entity not found).
- **Content, formatting, and bounds**: `## Difficulty` includes the score, optional risk-floor adjustment, component breakdown, material risks, and reason (omitting subtask breakdowns/Mermaid graphs, and omitting `## Difficulty` entirely when classification is disabled, skipped, pending, or inconsistent). All text is secret-redacted and bounded to provider size limits (65,536 chars for GitHub/Linear and 30,000 chars of pre-ADF Markdown for Jira; titles capped at 256 chars for GitHub and 255 chars for Linear/Jira), preserving the prompt and `## Difficulty` when truncating oversized plans. Jira descriptions and comments convert Markdown to structured Atlassian Document Format (ADF) via `pulldown-cmark`, sanitizing link schemes to `http://`/`https://` and degrading unsupported constructs cleanly.
- **Convergence, idempotency, and warnings**: Sync is serialized per task via `.forgra/tasks/<task-id>/tracker-plan-sync.lock`, persisted in `TaskMetadata.tracker_plan_sync` (preserved across concurrent runner metadata writes), and skipped when `(provider, remote_id, step_id, sequence, content_digest)` already matches. If an approved Plan already exists when async local issue creation starts, creation embeds the plan title and body directly and records `tracker_plan_sync`; if Plan finishes mid-create, creation immediately converges via a post-link sync. All remote mutations are single-attempt (never retried) and non-blocking: failures append redacted warnings to step warnings / task history (`tracker_plan_sync_warning`), connector `state.json`, and the TUI dismissible Warnings banner and footer (`WarningSource::TrackerPlanSync`) or CLI stderr.

## Backlog verification and claim-on-start

When starting a tracker-linked workflow task (from TUI Backlog, CLI `forgra task start`, tracker sync `auto_start_label`, or `automation` `tracker_issue` rules) whose originating connector is enabled and has `claim_on_start: true` (the default), Forgra performs a live pre-start check and claims eligible issues on start:

1. **Pre-start verification** fetches the authenticated user identity and current remote issue state before creating or queueing a local task:
   - **GitHub** (`gh api` `GET user`, `GET repos/{owner}/{name}/issues/{n}`): requires `state == "open"`, not a pull request, assignees empty or containing only the authenticated user's login (case-insensitive), `in_progress_label` absent when configured, and `backlog_label` present when configured.
   - **Linear** (GraphQL `viewer` and `issue` with `HttpRetryPolicy::Idempotent`): requires `state.type` in `["backlog", "unstarted"]` (or `backlog_statuses` matching state name or type, case-insensitive) and `assignee` unset or matching `viewer.id`.
   - **Jira** (REST `GET /rest/api/3/myself` and `GET /rest/api/3/issue/{key}?fields=summary,description,labels,status,assignee` with `HttpRetryPolicy::Idempotent`): requires `status.statusCategory.key == "new"` (or `backlog_statuses` matching status name, case-insensitive) and `assignee` unset or matching `myself.accountId`.
2. **Claim on start** runs immediately after pre-check passes and local task preparation succeeds (so failed local preparation or checkout gates never mutate the remote tracker). Claim mutations use single-attempt execution (`HttpRetryPolicy::Mutation` / single-attempt `gh api`, never retried):
   - **GitHub**: assigns the authenticated user (`POST .../assignees`), adds `in_progress_label` if configured (`POST .../labels`), and removes `backlog_label` if configured, present, and distinct from `in_progress_label` (`DELETE .../labels/{label}`, treating HTTP 404 / missing label as already removed).
   - **Linear**: lists the issue team's workflow states (`team.states`, paginated, idempotent), picks `in_progress_status` (exact case-insensitive name) or a `started` state preferring `"In Progress"` then lowest `position`, and sends one `issueUpdate` setting `stateId` and `assigneeId`. If state lookup fails, Forgra records a warning and still assigns `viewer.id`.
   - **Jira**: lists available transitions (`GET .../transitions`, idempotent), picks `in_progress_status` (matching `to.name` then transition `name`) or defaults to `to.name == "In Progress"` then first `indeterminate` category then transition `name == "In Progress"`, runs `POST .../transitions` (`204 No Content`), and independently runs `PUT .../assignee` (`204 No Content`) if not already assigned to `myself.accountId`.
3. **Non-blocking warnings and persistence**: claim failures (missing transition, permissions, partial failure, or network errors) never fail the prepared local task. Forgra persists `TaskTrackerClaim` in `task.json` (`tracker_claim`), updates `tracker_source` status/assignees, appends a `tracker_claim` history event, records `claimed_item_links` (and redacted warnings) in connector state, and surfaces warnings in the TUI Warnings banner, footer, and sync reports.
4. **Lifecycle rules**: disabled originating connectors and connectors with `claim_on_start: false` skip verification and claiming. Resuming or retrying an already-started task never re-runs verification or claiming. Stopping, canceling, blocking, or failing a claimed task leaves the remote issue In Progress and assigned to the user without reverting it. In the CLI, `forgra task start <task_id>` refuses to start a tracker-linked Backlog item when verification reports `Ineligible` (updating the cached snapshot first) or errors, unless `--no-tracker` is passed to start locally without updating the remote tracker.

## Connector state

`.forgra/connectors/<connector-id>/state.json` contains:

| Field | Purpose |
| --- | --- |
| `ignored_remote_ids` | Source items removed locally and excluded from later sync. |
| `started_item_links` | Auto-started remote items and their task IDs or failures. |
| `created_item_links` | Local Backlog IDs mapped to created issues. |
| `created_pr_links` | Task IDs mapped to created or updated GitHub PRs. |
| `closed_issue_links` | Task IDs mapped to GitHub issues closed by a direct push, with commit SHA, branch, and closing comment URL when recorded. |
| `claimed_item_links` | Task IDs mapped to remote issues claimed on start, including status set, assignee, timestamp, and any redacted warnings. |
| `last_sync` | Last provider status, counts, timestamp, and error (`synced_at`, `provider`, `ok`, `error`, `imported`, `updated`, `removed`, `auto_started`); the state file also persists `version` (`1`). |
| `warnings` | Durable connector warnings. |

A separate per-connector `state.lock` serializes [state updates](../src/connectors/state.rs). Writers read the latest state under lock, change the relevant fields and persist atomically so sync, ignored IDs, launches and publication links can coexist. Provider requests run outside this state lock. Tokens and Jira credentials are never stored there.

## GitHub publication

`TaskDelivery` owns current-branch, task-branch, and pull-request destinations. All three share the isolation and rehearsal described in [Worktrees](worktrees.md); this section defines only code-host selection and publication.

With the default delivery settings, the queue commits issue-triggered changes to the target’s current branch and pushes after successful delivery. This also applies to tracker-only setups. Set `git.remote_push_after_task_delivery` to `false` to keep current-branch commits local, or set the default GitHub code host’s `pr_mode` to `pull_request` to publish PRs. An absent or blank `default_code_host` selects the first enabled code host in ID order; an explicit `default_code_host` is used directly, even when that connector is `enabled: false`. When the selected code host omits `repo`, Forgra infers it from `origin`, consulting `metadata.github_source` only when no `default_code_host` resolves. Tracker and automation launches save the effective workflow delivery settings in the task and its launch manifest.

The queue records the local branch before applying the patch. A separate push item resolves that branch’s Git push destination and saves the remote, destination ref, and delivered commit before pushing. If publication fails, the local delivery stays complete. Retry the push item after correcting the remote configuration or publishing any missing submodule commits.

- `forgra task pr create <task_id>` requests pull-request delivery with deferred branch naming. An [existing in-flight item](worktrees.md#delivery-phases) keeps its destination. Tracker-linked branches use `forgra/<provider>-<remote_key>-<title_slug>`; other tasks use `forgra/task-<short-id>-<title_slug>`. `<title_slug>` is derived from the finalized Git commit subject and is omitted when the slug is empty. The command reports the proposed branch only when a valid workflow commit message is already present.
- The PR API repository resolves through `default_code_host` first (see above): an absent or blank value selects the first enabled code host in ID order, while an explicit value is used directly even when disabled. When the selected code host omits `repo`, Forgra infers it from `origin`, consulting `metadata.github_source` only when no `default_code_host` resolves.
- Base branch precedence is the queued request, code-host `base_branch`, then the repository default branch from GitHub.
- Branch pushes always use git remote `origin`. If its effective GitHub push URL names a different repository from the selected PR API repository, publication blocks before pushing. Non-GitHub or unparseable push URLs remain allowed for local/fake/offline remotes.
- Pull-request delivery commits in the isolated resolver worktree, pushes with `--force-with-lease`, and creates or updates the open PR for that branch without mutating the target checkout.
- PR bodies include the workflow commit-message body when present, Forgra task ID, and tracker URL. `Closes #<issue>` is included only for a known GitHub source repository matching the PR target.
- With **PR UI preview** on (`git.pr_ui_preview`, default on), PR publication adds a structured `## UI Preview` section between the commit-message body and the `Forgra task:`/`Tracker:`/`Closes #` footer: the overall summary, then per change a heading, description, side-by-side Before/After images (screenshots and mockups badged with their capture kind and note), and clickable `file:line` source links targeting the pushed PR commit. Images are uploaded directly to GitHub's asset CDN with the GitHub CLI's native `--attach` flag (`gh pr create --attach` for new PRs, `gh pr edit --attach` for existing PRs) in the same mutation that creates or updates the PR: `gh` rewrites the inline `./<file>` Markdown references inside the Before/After table cells to CDN URLs in place, so initial PR notifications already include the images. Staged `.bmp` previews are transcoded to `.png` for upload without mutating the saved snapshot, and at most 50 unique images attach per PR (overflow slots render `_Image unavailable (PR attachment limit reached)_` with a queue warning). Previews are captured on the workflow `git` step and reused by the queue; the queue refreshes them when conflict resolution changed the rehearsed patch or when a non-PR task is first published via `forgra task pr create`. Failures are non-blocking: a failed preview, total attach failure (for example `gh` older than 2.99.0 lacking `--attach`, or missing upload permission), or partial attach failure still creates or updates the PR with a redacted queue warning — total failures fall back to the text-only preview via `gh api`, partial failures keep uploaded CDN images and clean up only un-rewritten local links via a follow-up `gh api` patch. A preview with no visual changes omits the section entirely and uses the plain `gh api` path, and the body is capped at GitHub's 65,536-character limit (accounting for CDN URL expansion) without truncating the footer. Model, cost, and token telemetry are never included in the PR body.
- A successful current-branch `RemotePush` for a task linked to a GitHub issue automatically closes the originating issue as completed (`PATCH` with `state_reason: completed`, followed by a brief comment referencing the pushed commit SHA, branch, and Forgra task ID). Closure is skipped, with an informational queue log entry, when the originating GitHub tracker connector is disabled, and skipped with a warning when the push remote's `github.com` URL names a different repository. Forgra records closure state on the task and in `closed_issue_links`, removes any matching pending local Backlog entry, and surfaces close or comment failures as non-blocking warnings on the queue item and in the TUI Warnings banner without failing the push. Task-branch pushes without a pull request and manual Git panel or command pushes do not close issues.

TUI workflow delivery settings snapshot branching, push, and PR choices into task metadata. PR implies task-branch delivery and push; selecting current-branch delivery or disabling push disables PR. The separate TUI remote-push setting affects eligible current-branch delivery only.

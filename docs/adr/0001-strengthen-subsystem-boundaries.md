# ADR 0001: Strengthen Subsystem Boundaries

## Status

Accepted on 2026-07-13. This record accepts Program 2 from the boundary assessment: enforce the
documented boundaries and selectively move misowned responsibilities into existing owners. The
migration instructions, baseline counts and validation plan below record the original work.

All five slices are complete. In the current checkout, automation owns placeholder vocabulary, runtime
configuration owns the shared TUI document, git isolation owns task working-directory mapping,
artifacts owns the neutral descendant reset, and task checks owns check-specific rework policy.

## Context

Forgra's documented architecture separates workflow execution, durable task state, git isolation,
queue delivery, protocol adapters, TUI lifecycle, connectors, and automation. A two-stage
assessment tested those intended boundaries against commit
`4a6922d308e4d74505dfd7db2f28df03aaf3f2c1`. The assessment preserved the intentional
`artifacts.rs`, `harness_adapters.rs`, and `workflows/types.rs` facades and treated named permission,
schema-validation, conflict, target-mutation, remote-trust, and process-interruption boundaries as
fixed safety policy.

Most observed flows matched their documented owners:

- `TaskRunner` executes workflow graphs in isolated worktrees, preserves recovery state, captures
  artifacts and patches, and hands completed work to normal delivery.
- `QueueExecutor` rehearses delivery, runs configured checks, validates changed-path scope through
  `GitRepo`, and then applies or publishes.
- Harness adapters persist live or durable questions without bypassing the artifact contract.
- The TUI owns scheduler and workspace lifecycle, including detach and explicit interruption
  confirmation.
- Connectors and automation prepare ordinary tasks and use the shared runner and queue.

Three production boundary problems met the assessment's source, contract/test, and graph evidence
threshold:

| Problem | Dependency at assessment | Intended direction | Baseline signal |
| --- | --- | --- | --- |
| Queue rehearsal borrows task-runner policy | `queue.rs` imports `existing_task_process_cwd`, `mirrored_task_process_cwd`, and `prepare_queue_check_rework` from `task_runner.rs` | Both runner and queue use git-isolation and task-check owners; queue never depends on the runner | 1 reverse import, 3 imported helper concepts, 5 queue call sites |
| Connector persistence calls a TUI-internal validator | `connectors/config.rs` calls `tui/config.rs` before reads and writes while TUI consumes connector types | TUI and connectors both depend on a neutral runtime-config document owner | 3 connector-to-TUI calls and 1 bidirectional owner cycle |
| Automation placeholder policy is duplicated | `AutomationTriggerConfig::supported_placeholders` and `prompt_catalog::automation_variables_for_rule` encode the same schedule/tracker lists | Automation owns the vocabulary; prompt catalog consumes it | 2 policy implementations |

The affected contracts are safety-sensitive. Nested targets must keep their repository-relative
working directory in task and rehearsal worktrees. Queue check failure must retain its artifact,
reset the correct implementation descendants, preserve `TaskOptions`, write a resumable launch
manifest, and leave the task durably queued. `.forgra/tui.json` must keep strict recursive schema
validation, normalization, refusal to overwrite invalid files, preservation of unrelated fields,
and atomic writes. Tracker-derived placeholders must remain bounded and untrusted.

The assessment also recorded lower-confidence gaps rather than turning them into work:
`task_delivery`/queue ownership intent, the documented TUI-lock gate in `task_checks`, harness
question presentation sharing, compatibility-only connector launch paths, broad Rust exports with
unknown external consumers, and noisy graph clusters. This ADR does not authorize changes to those
areas.

## Decision

Adopt the selective-move program, implemented as five independently deliverable slices:

1. Make automation the single owner of trigger placeholder vocabulary.
2. Move the complete `.forgra/tui.json` durable document contract under the existing runtime-config
   owner, with TUI, connectors, GitHub, and automation as consumers.
3. Move repository-relative task working-directory mapping under git isolation.
4. Move the policy-neutral descendant-reset primitive under the durable artifact-state owner and
   reroute its existing review and check callers without moving either policy family.
5. Move check-specific durable rework policy under the existing task-check owner; review rework
   remains runner-owned.

This is an ownership correction, not a redesign. No slice may change CLI behavior, durable JSON,
workflow schemas, prompt rendering, queue sequencing, task recovery, target mutation, or publication
semantics. Do not introduce a generic service, repository abstraction, callback registry, or trait
solely to hide these dependencies.

The migration may narrow or relocate crate-private Rust interfaces. Existing public paths such as
`forgra::connectors::ConnectorConfig` and `forgra::tui::tui_config_path` must remain available through
re-exports if their definitions move. No supported public Rust contract change is accepted by this
ADR; a required public change needs a separate decision and focused compatibility coverage.

## Dependency Rules

- `queue` may depend on `artifacts`, `git`, `task_checks`, `task_delivery`, harness facades, and
  connector publication policy. It must not import `task_runner`.
- Task execution and queue delivery must use the same git-owned mapping from an original repository
  target to the corresponding existing or mirrored working directory.
- Durable run-check rework selection, feedback construction, history append, `TaskOptions`
  restoration, and resume-manifest creation belong to `task_checks`. The inclusive descendant reset,
  pending-question removal, and runtime-metadata write form a policy-neutral durable-state primitive
  under `artifacts`; check and review rework both call it. Review-step selection, feedback, retry
  budget, and review-history append remain in `task_runner`. `queue` may invoke the high-level
  task-check operation but must not duplicate it or import `task_runner`.
- The strict wire shape, path, read/validate/update transaction, and atomic persistence for
  `.forgra/tui.json` belong to runtime configuration. TUI runtime interpretation remains in `tui`;
  connector normalization, defaults, trust, and provider behavior remain in `connectors`. The same
  document owner also provides the existing GitHub partial projection and automation best-effort
  projection without applying strict full-document validation to either compatibility path.
- `connectors` must not call into `tui`, and runtime configuration must not import `connectors`,
  `github`, or `tui`. The document-local connector wire types remain crate-private; the existing
  public connector and GitHub types remain defined at their current public paths.
- Automation trigger placeholder names belong to `AutomationTriggerConfig`. Prompt-catalog display
  and editing consume that vocabulary without restating it.
- The intentional `artifacts.rs`, `harness_adapters.rs`, and `workflows/types.rs` facades remain in
  place. The migration must not add bypass imports around them.

## Rejected Alternatives

### Visibility and rerouting only

Narrowing exports and rerouting callers without moving responsibility cannot remove the two
high-impact reverse dependencies. Queue still needs working-directory and check-rework policy, and
connector persistence still needs whole-document validation. Hiding either call behind another
misowned forwarding function would improve the graph without improving the architecture.

### New owner-facing service contracts

Dedicated rehearsal, configuration-editor, and automation-prompt service traits would create new
extension seams, concepts, and test surface. No alternate implementation or consumer was found.
Concrete crate-private functions in the existing owners are sufficient.

### No change

No change remains valid for evidence gaps, but not for the three confirmed findings. The queue
reverse dependency crosses the delivery safety path, the connector/TUI cycle makes non-UI
persistence depend on UI internals, and the duplicated placeholder lists can silently diverge.

## Consequences

The queue/task-runner owner pair becomes one-way, and TUI/connector configuration no longer forms a
cycle. Git isolation and task checks gain the policy already described by their ownership names.
Automation prompt validation and prompt-catalog presentation use one vocabulary.

The configuration slice is a broad source move even though behavior is unchanged. It must preserve
the durable shape, existing public paths, and both permissive read projections exactly. The
run-check slice touches recovery metadata and queue rework, so its risk is higher than its line count
and it is deliberately last. The neutral reset primitive also serves review rework and cannot become
check policy. More code may become crate-private after consumers are rerouted, but this ADR does not
justify removal of a compatibility path without separate source, documentation, and test evidence.

No data migration is required. Existing `.forgra/tui.json`, task metadata, check-rework histories,
launch manifests, queue items, and worktrees remain readable without rewriting.

## Evidence and Limitations

The assessment recorded its external evidence bundle at
`%LOCALAPPDATA%\codebase-memory-mcp\forgra-analysis\4a6922d308e4d74505dfd7db2f28df03aaf3f2c1\`.
Its manifest pins a no-hardlink detached clone at the assessed SHA and the binary SHA-256
`12375E6A39A31F003D776E54EF487640F9F59DB7DBEEE96973A9EE9EB18BC7BB`. The CLI reported version
`0.8.1`, while MCP `serverInfo` reported `0.10.0`; the discrepancy was recorded without upgrading.

The completed full index contains 256 files, 18,381 nodes, 130,895 edges, and zero extraction
errors. All 14 tool schemas, exact inputs, raw responses, timestamps, counts, and completeness flags
are retained. `get_graph_schema` preceded the single global architecture call. Exact symbol searches
completed without additional pages, and unbounded graph queries stayed below the installed
100,000-row ceiling. Only the high-degree ranking was intentionally limited to 200 results.

All six required flows were traced to depth five with tests excluded and then verified directly in
Rust: fresh execution/delivery, resume/retry, queue rehearsal/publication, Codex durable questions,
automation/connector ingress, and TUI close semantics. Graph omissions were treated as gaps, not as
proof of absence. Tests were used as behavior oracles, not as architectural findings.

Limitations remain: the repository had no useful co-change history beyond its initial commit;
external consumers of broad public Rust exports are unknown; graph dispatch and generic usage edges
were sometimes incomplete or noisy; and the evidence bundle is retained outside git on the
assessment machine. The tracked ADR is authoritative, not any codebase-memory state.

## Migration Slices

The following is the historical implementation plan. For current ownership, see the [maintainer guide](../../AGENTS.md#ownership-map).

Each slice must be one reviewable delivery with no unrelated cleanup. The stated counts are direct
source counts at the assessed SHA; a changed baseline must be remeasured before implementation.

### Slice 1: Consolidate automation placeholder ownership

Owner and contract family: `src/automation/types.rs` owns the vocabulary accepted by automation
validation, candidate rendering, and configured prompt-catalog entries.

- Change `AutomationTriggerConfig::supported_placeholders` from `pub(super)` to `pub(crate)`.
- In `src/prompt_catalog.rs`, call that method from `configured_automation_definitions` and delete
  `automation_variables_for_rule`.
- Add a prompt-catalog regression that checks both schedule and tracker configured definitions
  expose exactly the automation-owned variables. Retain the automation validation and rendering
  tests as oracles.
- Before/after: placeholder policy implementations `2 -> 1`; prompt-catalog copies `1 -> 0`;
  automation-owned implementations `1 -> 1`; public API changes `0 -> 0`.

This is the lowest-risk slice and must land first.

### Slice 2: Establish the shared TUI configuration document owner

Owner and contract family: `src/runtime_config.rs` with a focused
`src/runtime_config/tui_document.rs` module owns the durable `.forgra/tui.json` wire shape, complete
semantic acceptance contract, and update transaction. Connector and TUI runtime policy remain in
their current subsystems; GitHub concurrency and automation delivery policy remain with their
current callers.

- Move `RawTuiConfig` and every TUI-private persisted section DTO out of `src/tui/config.rs`. For the
  `connectors` section, add document-local neutral wire types that use only strings, numbers,
  booleans, maps, lists, and a local string-or-`{owner,name}` repository representation. Do not move
  or import `ConnectorConfig`, `TrackerConnectorConfig`, `CodeHostConnectorConfig`, `GitHubRepo`, or
  `GitHubPrMode` into runtime configuration: the five public connector configuration definitions
  remain in `src/connectors/config.rs`, the two shared GitHub definitions remain in `src/github.rs`,
  and their existing `forgra::connectors::*` and `forgra::github::*` paths remain unchanged.
- In `src/connectors/config.rs`, add explicit conversions between the private neutral connector wire
  types and the existing public connector types. Split rejection predicates from canonicalization:
  the document owner holds the single predicates used by strict document validation and by
  `ConnectorConfig::normalized`, while trimming, default selection, connector runtime projection,
  trust, and provider behavior remain connector-owned. The conversions must preserve the accepted
  string/object repository input forms and the current serialized output.
- The strict reader returns an already validated connector wire value. `load_connector_config`
  converts it and applies connector-owned canonicalization; the TUI obtains `GitHubSettings` through
  the existing connector/GitHub projection from that canonicalized value. Those conversions add no
  rejection after strict validation and create only `connectors -> runtime_config` and
  `github -> runtime_config` dependencies, never the reverse edges.
- Move the single file-name/path definition plus read, existing-document validation, candidate
  validation, unrelated-field preservation, parent creation, and atomic write transaction into the
  new module. Expose section-specific crate-private read and update operations rather than a generic
  callback or public document API.
- Replace `parse_tui_config` as the acceptance authority with one
  `tui_document::parse_and_validate_strict` operation returning a neutral `ValidatedTuiDocument`.
  Move every rejection currently reached through `parse_tui_config` into that operation: recursive
  unknown-field and JSON type rejection; footer, icon, theme, color-token, and color-value catalogs;
  composer mode, interactive harness, preset, and target IDs; pane and task bounds; label names and
  colors; connector IDs, defaults, provider-required fields, repository forms, and normalized
  constraints; workflow and step IDs, harness IDs, command arguments, automation modes, skill
  names, and workflow-delivery IDs. Defaults and normalization may be represented as neutral enums
  or validated scalar values, but the TUI conversion must be infallible and must not add a second
  acceptance policy.
- Make every strict section update execute the same transaction in this order: read the original
  bytes, parse and semantically validate the complete existing document, construct the candidate,
  parse and semantically validate the complete candidate, then atomically persist. A failure in
  either validation returns before the persist hook and leaves an existing file byte-identical.
  `save_connector_config` still validates its supplied connector value first, converts it to the
  neutral wire section, and then uses this full transaction; an unrelated invalid TUI field must
  therefore prevent the connector rewrite exactly as it does today.
- Make `tui/config.rs` infallibly convert the validated neutral document into runtime colors, panes,
  composer, scheduler, and onboarding behavior. Make `connectors/config.rs` read or replace only the
  `connectors` section and then apply connector-owned canonicalization. Preserve the current TUI
  fallback and warning when strict parsing fails.
- Route `github::read_tui_max_active_tasks` through a crate-private compatibility projection in the
  document owner while preserving that public function as a wrapper. Move its current
  `RawTuiConfig`/`RawTaskConfig` projection intact: a missing file, `tasks`, or `max_active` remains
  `None`; unknown top-level and `tasks` fields remain accepted; malformed JSON and wrong
  root/`tasks`/`max_active` types remain errors, and non-`NotFound` I/O failures remain errors, with
  the existing `reading {path}` or `parsing {path}` context. This projection must not call the strict
  full-document validator.
- Route `automation::tasks::read_remote_push_after_task_delivery` through a separate crate-private
  best-effort projection in the document owner. Preserve its current untyped `Value` semantics:
  missing, unreadable, or malformed files and absent or non-boolean target fields return `false`;
  unknown or invalid unrelated fields are ignored; and no warning or error is surfaced. This
  projection also must not call the strict full-document validator.
- Preserve `forgra::tui::tui_config_path` and `github::read_tui_max_active_tasks` by re-export or
  forwarding wrapper, and leave all connector and GitHub wire type definitions at their existing
  public paths. Do not change serialized field names, defaults, strict-reader unknown-field
  rejection, TUI warnings, or any existing read/parse error context.
- Move or add focused tests beside the document owner for strict nested rejection, invalid-existing
  file refusal, atomic write failure, unrelated-field preservation, GitHub's permissive unknown-field
  and typed-error behavior, and automation's silent-false behavior for malformed or mistyped input.
  Add a connector regression that writes an unknown theme, records the exact bytes, calls
  `save_connector_config`, and verifies both an error and byte-identical contents. Add a compile-time
  integration test in `tests/public_api.rs` that names the five public connector configuration
  types, `forgra::github::{GitHubRepo, GitHubPrMode, read_tui_max_active_tasks}`, and
  `forgra::tui::tui_config_path` through their existing paths. Keep
  `chat_connector_config_is_rejected_recursively`, `saving_composer_config_preserves_existing_fields`,
  `saving_run_config_preserves_existing_fields`, and
  `tui_config_fault_before_persist_preserves_existing_file` as behavioral oracles.
- Before/after: connector calls into `crate::tui::config` `3 -> 0`; connector/TUI owner cycles
  `1 -> 0`; runtime-config production imports from `github`, `connectors`, or `tui` `0 -> 0`;
  runtime-config/GitHub owner cycles `0 -> 0`; public connector definition locations
  `connectors 5 -> 5` and public GitHub wire definition locations `github 2 -> 2`; private neutral
  connector wire families in runtime config `0 -> 1`; production document-access owner locations
  `4 -> 1`; `.forgra/tui.json` production file-name/path spellings (three constants plus one literal)
  `4 -> 1`; strict full-document read/update families `2 -> 1`; strict semantic-validator families
  `1 -> 1`, with ownership `tui 1 -> 0` and `runtime_config 0 -> 1`; permissive projection behavior
  families `2 -> 2`, with their owner locations `2 -> 1`; public API changes `0 -> 0`.

This slice must not touch TUI state (`tui-state.json`), scheduler behavior, connector credentials,
or provider HTTP behavior.

### Slice 3: Move task working-directory mapping to git isolation

Owner and contract family: `src/git/` owns mapping a repository target into an existing checkout or
a task/rehearsal worktree.

- Move `mirrored_task_process_cwd`, `existing_task_process_cwd`, `task_target_relative_path`, and
  their directory validation/creation helper from `src/task_runner.rs` into a focused
  `src/git/task_cwd.rs`, re-exported crate-privately by `src/git.rs`.
- Route both `task_runner.rs` and all four queue call sites through the git facade. Preserve exact
  containment errors, creation behavior for a missing mirrored directory, and refusal when an
  existing target directory disappeared.
- Move the direct helper tests to git and retain
  `nested_git_target_records_worktree_root_but_runs_harness_from_mirrored_cwd`,
  `nested_git_target_check_commands_run_from_created_mirrored_cwd`,
  `task_delivery_nested_target_uses_mirrored_cwd_for_rehearsal_checks_and_agents`, and
  `task_delivery_nested_conflict_resolution_uses_mirrored_cwd_and_full_writable_root` as oracles.
- Before/after for this slice: queue imports of task-runner helper symbols `3 -> 1`; queue call sites
  to task-runner helpers `5 -> 1`; task-runner-owned working-directory policy families `1 -> 0`;
  git-owned families `0 -> 1`; global policy implementations `1 -> 1`.

Do not combine this move with worktree allocation, patch replay, conflict recovery, or path-scope
validation changes.

### Slice 4: Move the neutral descendant reset to artifact state

Owner and contract family: a focused `src/artifacts/rework.rs`, exported crate-privately through the
intentional `src/artifacts.rs` facade, owns the policy-neutral inclusive descendant reset used by
both review and check rework.

- Move only `reset_rework_steps` from `src/task_runner.rs` to `src/artifacts/rework.rs` as
  `reset_rework_descendants`. Preserve its exact transaction: compute the implementation step's
  inclusive descendants, call `reset_for_retry` and remove the pending question for each in graph
  order, then call `write_runtime_metadata_preserving_user_fields` once.
- Reroute all six existing production call sites through the artifacts facade without changing
  their order relative to review/check history append, queue manifest writes, status transitions,
  retry budgets, feedback construction, or runner disposition. Review and check selection and
  policy remain in `src/task_runner.rs` for this entire slice; `src/task_checks.rs` and `src/queue.rs`
  do not change.
- Add a focused artifact-state test for inclusive graph-order reset, pending-question removal, and
  user-field-preserving metadata persistence. Retain
  `review_automatic_reworks_once_then_continues`,
  `blocked_checkpoint_rejection_resets_the_right_step_range`,
  `workflow_implement_retry_context_preserves_checks_rework_feedback`, and
  `task_delivery_queue_check_failure_reworks_run_and_unblocks_later_items` as automatic review,
  manual review, ordinary check, and queue check preservation oracles.
- Before/after: neutral reset implementations `1 -> 1`, with ownership
  `task_runner 1 -> 0` and `artifacts 0 -> 1`; calls to a task-runner-owned reset implementation
  `6 -> 0`; calls through the artifacts facade `0 -> 6`; global neutral-reset call sites `6 -> 6`;
  review-policy moves `0 -> 0`; check-policy moves `0 -> 0`; public API changes `0 -> 0`.

Do not combine this slice with check/review policy moves, checkpoint behavior, retry selection, or
queue state changes.

### Slice 5: Move check-specific rework policy to task checks

Owner and contract family: `src/task_checks.rs` owns check-step selection and check-specific durable
transitions for ordinary and queue-induced failures. Review policy remains in `src/task_runner.rs`,
and the neutral descendant reset remains under the artifact-state owner established by Slice 4.

- Keep `review_rework_implement_step`, `review_rework_feedback`,
  `automatic_review_rework_budget_available`, automatic review-history append, and the Review arm of
  `reject_plan_approval` in `task_runner`. Both automatic and rejected manual review rework append
  their review record before calling the neutral artifact-state primitive; they never call into
  `task_checks`.
- Move `QueueCheckRework`, `prepare_queue_check_rework`, `queue_rework_check_step`,
  `check_rework_implement_step`, `checks_rework_feedback`,
  `automatic_check_rework_budget_available`, `prepare_retry_step_checks_rework`, and
  `failed_checks_checkpoint_implement_step` from `task_runner.rs` to `task_checks.rs`. Consolidate
  artifact append plus the neutral reset behind one private check transition.
- Expose two crate-private owner-facing operations: `prepare_task_check_rework` for ordinary
  automatic, explicit retry, and rejected manual-check paths, and `prepare_queue_check_rework` for
  queue rehearsal failures. The ordinary operation reports applied rework, no single mutating
  ancestor, or exhausted automatic budget so runner-owned checkpoint/failure orchestration retains
  its current branches. The queue operation additionally restores `TaskOptions`, writes the resume
  manifest, and sets `TaskStatus::Queued`. `queue` imports only the latter from `task_checks`.
- Preserve the transition order in both operations: append the check-rework artifact, invoke the
  neutral descendant reset (including pending-question removal and metadata persistence), then, for
  queue rework only, restore `TaskOptions`, write the resume manifest, and transition to
  `TaskStatus::Queued`.
- Preserve failure classification: missing `cargo nextest` and other infrastructure failures block
  without consuming the code-rework path. Preserve stop-after-rework and scheduler pickup behavior.
- Keep the existing task-check migration's TUI workspace-lock safety gate unchanged; it was an
  evidence gap with documented intent, not a finding authorized for refactoring.
- Retain `workflow_implement_retry_context_preserves_checks_rework_feedback`,
  `task_delivery_queue_check_failure_reworks_run_and_unblocks_later_items`,
  `task_delivery_missing_nextest_queue_check_blocks_without_rework`,
  `task_delivery_queue_check_failure_stops_after_rework_when_requested`, the automation queue-rework
  regression, and the TUI scheduler queue-rework regressions as oracles. Also retain
  `review_automatic_reworks_once_then_continues` and
  `blocked_checkpoint_rejection_resets_the_right_step_range` as the automatic and manual review
  preservation oracles.
- Before/after for this slice: remaining queue imports of task-runner helper symbols `1 -> 0`;
  remaining queue call sites to task-runner helpers `1 -> 0`; `use crate::task_runner` statements in
  queue `1 -> 0`; task-runner-owned check-rework policy families `1 -> 0`; task-check-owned families
  `0 -> 1`; runner-owned review-rework policy families `1 -> 1`; neutral reset implementations
  `1 -> 1` under artifacts; task-runner calls through the neutral-reset facade `6 -> 2`, task-check
  calls through that facade `0 -> 1`, and global neutral-reset call sites `6 -> 3`; public API
  changes `0 -> 0`.

At completion, the finding-level metric is queue-to-task-runner imported helper concepts `3 -> 0`
and queue-to-task-runner call sites `5 -> 0`, without a new reverse dependency.

## Rollback Boundaries

Each slice is source-only and has no durable-format migration, so it can be reverted independently.

- Slice 1 rollback restores the prompt-catalog copy and private automation visibility together.
- Slice 2 rollback restores the original document definitions and all four consumer routes together.
  Never roll back only the public forwarding paths, neutral connector conversions, one writer, or
  one permissive projection, because that could split schema or compatibility policy.
- Slice 3 rollback moves the complete working-directory helper family and both callers together.
- Slice 4 rollback moves only the neutral primitive and all six unchanged callers back to
  `task_runner`; it does not alter either policy family.
- Slice 5 rollback moves the complete check-specific family and its four entry paths back to
  `task_runner` while keeping the neutral primitive in artifacts and review policy in the runner.
  Do not leave a mixed implementation that can append check history under one owner and select or
  reset its implementation range under another.

If a slice changes serialized output, error ordering relied on by tests, queue state, worktree
contents, or target checkout state, stop and revert that slice rather than adding a compatibility
shim. A needed behavior change requires a new decision.

## Validation

These instructions applied to the original ADR and implementation slices. For subsequent work use [current validation guidance](../../AGENTS.md#validation). The external evidence location above is historical and its continued availability is unverified.

For this ADR-only change, run `git diff --check`, validate every relative link and referenced path,
and confirm the changed-file set is exactly this record, the ADR index, and the discoverability link
in `docs/features.md`.

For every Rust slice, run:

1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings`
3. The focused oracles named in that slice
4. `cargo nextest run`

Slice 2 also requires `cargo run --bin tui_status_probe -- --timeout 180`. Slices 3 through 5 touch the
queue/recovery safety path and additionally require `cargo clippy-full`, `cargo test-full`, and
`cargo run --bin tui_status_probe -- --all --timeout 300`.

After each delivered slice, update and fully re-index the retained detached clone, call
`detect_changes` with `since=<previous-delivered-sha>`, and rerun the affected complete boundary
queries. Verify the slice's targeted count decreases to the stated value and no new reverse owner
dependency appears. `detect_changes` is impact evidence, not a correctness oracle. Do not deliver a
slice if behavior tests fail, its boundary metric does not improve, or a safety-boundary bypass is
introduced.

Retain the external clone, cache, raw calls, and evidence manifest through all five slices. After
the final delivered slice passes source, test, graph, queue, and TUI checks, record the final SHA in
the evidence manifest and explicitly remove the external analysis root.

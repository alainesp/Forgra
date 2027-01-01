# Simplification Guide

Use this guide when reducing Forgra implementation complexity. It is a review method, not a cleanup backlog. Canonical behavior remains in [Workflows](workflows.md), [Worktrees](worktrees.md), [TUI](tui.md), [Connectors](connectors.md), [Automation](automation.md), the [Codex harness runbook](codex-workflow-harness.md), [Copilot](copilot.md), and [Muse Code](muse.md).

## Principles

A simplification reduces the number of concepts a maintainer must verify while keeping important behavior explicit. A concept may be a module, type, branch, helper, state field, schema, prompt fragment, or lifecycle path.

Good simplifications usually:

- delete unused or duplicate behavior;
- merge paths that intentionally implement the same contract;
- derive state instead of synchronizing redundant fields;
- narrow contracts to supported cases;
- validate malformed input at its first boundary; or
- make retry, resume, delivery, or UI lifecycle easier to reason about.

Line count is evidence only when fewer lines also mean fewer independent ideas. A short implementation that moves assumptions into tests, prompts, or distant state is not simpler.

Public-contract cleanup is allowed when it removes real maintenance cost. State the change explicitly and update focused coverage. Preserve resumable `.forgra/` records, stored graphs, frozen prompts, options and numbered histories. Check [artifact recovery](workflows.md#artifacts-and-persistence) before changing a reader or writer.

Facade modules such as `src/artifacts.rs`, `src/harness_adapters.rs`, and `src/workflows/types.rs` intentionally expose focused submodules with stable ownership. Keep test rework in `src/task_tests.rs`, review policy in `src/task_runner.rs` and their shared reset behind the artifacts facade.

## Focused targets

Use the owning entrypoint and canonical guide instead of restating subsystem rules in a simplification proposal.

| Area | Start at | Questions to reduce | Contract |
| --- | --- | --- | --- |
| Workflow graph/types | `src/workflows/types.rs`, `src/workflows/types/` | Are IDs, dependencies, modes, roles, outputs, and validation represented once? | [Workflows](workflows.md) |
| Task execution/recovery | `src/task_runner.rs`, `src/task_options.rs` | Can fresh/resumed paths share transitions without weakening retained evidence or runtime-option restore? | [Workflows](workflows.md) |
| Artifacts/metadata | `src/artifacts.rs`, `src/artifacts/` | Is validation at read/write boundaries? Are path construction and state updates centralized? | [Workflows](workflows.md) |
| Git and delivery | `src/git.rs`, `src/git/`, `src/queue.rs` | Can preflight, replay, status parsing, or path-scope checks share one auditable representation? | [Worktrees](worktrees.md) |
| Harness adapters | `src/harness_adapters.rs`, `src/harness_adapters/` | Are shared results/errors uniform while protocol-specific policy remains explicit? | [Workflows](workflows.md), [Codex harness](codex-workflow-harness.md) |
| Shared ACP layer | `src/acp.rs`, `src/acp/` | Can provider launch, dialog, and chat-host behavior stay shared without leaking provider quirks? | [Workflows](workflows.md) |
| Embedded Claude worker | `src/claude.rs` | Can scopes, permission help, and CLI checks stay inside the embedded worker boundary? | [Claude Code](cli.md#claude-code) |
| Muse MSP host | `src/muse.rs`, `src/muse/`, `src/harness_adapters/muse_workflow.rs` | Can discovery, policy, recovery, and usage stay inside the MSP boundary without leaking ACP or Codex assumptions? | [Muse Code](muse.md), [Workflows](workflows.md) |
| TUI lifecycle | `src/tui/app.rs`, `src/tui/scheduler.rs`, `src/tui/panes.rs`, `src/tui/tabs.rs` | Can tab lookup, close/detach, hit-testing, scheduling, or persisted state be derived/shared? | [TUI](tui.md) |
| Connectors/automation | `src/connectors.rs`, `src/automation.rs` | Can provider-neutral state and launch logic converge without erasing fire-key or provider boundaries? | [Connectors](connectors.md), [Automation](automation.md) |

High-risk areas deserve smaller patches. Task recovery, queue delivery, app-server protocol, and TUI scheduler work should remove one concept family at a time and retain a clear before/after test oracle.

Useful recurring targets include:

- duplicate status transitions or metadata writes;
- equivalent local enums or adapter result shapes;
- path construction repeated outside the artifact/git owner;
- branches where fresh and restored state perform the same validation separately;
- UI fields that always change together;
- repeated tab/action lookup and hit-testing;
- prompt fragments with identical contract language; and
- compatibility aliases with no current caller, test, or documented requirement.

Avoid hiding safety behavior behind a generic abstraction that makes it harder to audit. Permission decisions, schema validation, conflict recovery, target mutation, untrusted remote input handling, and process interruption should remain visibly named at their boundary.

## Concept-count evidence

Every simplification should include lightweight, reviewer-verifiable counts for the touched area. Count ideas, not lines or assertions.

```text
Task runner resume path
Before: 3 status-transition helpers, 2 metadata write paths, 2 retry branches.
After: 1 transition helper, 1 metadata write path, 1 retry branch.
Behavior: focused resume and malformed-output tests pass.
```

```text
TUI tab lifecycle
Before: 4 close branches, 3 dirty-state checks, 2 side-panel restore paths.
After: 2 close branches, 1 dirty-state helper, 1 restore path.
Behavior: close, detach, and kill-confirmation tests pass.
```

```text
Artifact contract
Before: 2 equivalent result schemas and 1 compatibility alias.
After: 1 result schema, no alias.
Behavior: schema rejection and repair tests pass.
```

Do not inflate evidence by counting every match arm, line, or test case. If the relevant concept count did not decrease, explain the other simplification benefit precisely.

## Work record template

Use this in a PR description, commit note, or handoff:

```text
Area:
Goal:
Public contract changed: yes/no

Concept count:
Before:
After:

Behavior preserved:
Intentional behavior change:

Focused verification:
Full verification:
Notes:
```

## Final report template

```text
Changed:
- <item>

Concept-count evidence:
- Before:
- After:

Verification:
- <check>

Contract notes:
- <note>
```

## Verification

Run focused tests after each coherent batch so failures identify the changed path. Match final validation to the risk table in [AGENTS.md](../AGENTS.md). Leave scheduled commands to the workflow Tests step. For documentation, check links, anchors, paths, tables and fenced JSON and run `git diff --check`.

Add measurement only when the change affects scanning, git traversal, streams/logs, or render/input hot paths. A repeatable command timing, event count, or small fixture is usually enough; ordinary control-flow cleanup does not justify benchmark infrastructure.

For repaint and ordinary typing, require [focused no-I/O tests](profiling.md#checking-for-ui-thread-io) even for a helper extraction. Follow the call through layout, cache keys, title generation and control availability. Keep loaders and persistence on workers, render cached or loading state and repaint on publication. Preserve generation checks, error handling and shutdown flushing. Test with a delayed worker and cold and warm caches. Latency measurements supplement these checks. OS tracing is optional.

## Review checklist

- The touched area has fewer independent concepts or a clearly narrower contract.
- Any intentional public change is documented and covered by focused tests.
- Saved tasks remain recoverable and any compatibility decisions have source, test or guide evidence.
- Ownership stayed in the correct facade/submodule boundary.
- Artifact validation, task recovery, and delivery safety remain explicit where touched.
- Harness-dependent tests use fakes; a Codex-specific behavioral fix was observed against real Codex first.
- TUI close/detach, persistence, scheduler, input, and process-confirmation rules remain intact where touched.
- Concept-count evidence is small and independently verifiable.
- Focused checks passed before the risk-appropriate final gate.

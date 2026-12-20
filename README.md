# Forgra

**Forgra** is a Rust CLI and terminal workspace for source-first, typed, resumable AI coding workflows and interactive multi-agent sessions across **Codex**, **Antigravity**, and **OpenCode**. It keeps planning, implementation, verification, independent review, and repository mutation strictly separated through isolated Git worktrees and a safe delivery queue.

> `v0.1.0` early beta — built from source (Rust 1.92+, Git; Git 2.45+ recommended). Supported on **Windows**, **Linux**, and **Apple Silicon on macOS 26** (`arm64`).

[![Forgra dashboard showing the file explorer, active and completed tasks, and the workflow from Plan through Git](docs/images/forgra.png)](docs/images/forgra.png)

## License

**Copyright © 2026 Alain Espinosa**

Forgra is licensed under the [Mozilla Public License, v. 2.0](LICENSE). The official Exhibit A notice is:

> This Source Code Form is subject to the terms of the Mozilla Public
> License, v. 2.0. If a copy of the MPL was not distributed with this
> file, You can obtain one at http://mozilla.org/MPL/2.0/.

This license covers Forgra's original source code, documentation, prompts, fixtures, configuration, and original screenshot content, including earlier revisions back to the initial commit. Third-party components and their attribution requirements are described in [Third-party licensing](docs/licensing.md).

---

## How Forgra Works

Ordinary agent wrappers let models edit your live working tree and hope for the best. Forgra runs every workflow task — even read-only questions — inside an isolated Git worktree, validates every step handoff against strict JSON schemas or non-empty Markdown contracts, captures mutating work as inspectable patches, and routes final changes through a clean-target delivery queue.

```mermaid
flowchart LR
    prompt["User Prompt"]
    subgraph wf["plan_implement_review (isolated worktree, resumable DAG)"]
        plan["Plan & Interview"] --> diff["Difficulty Rating (1-10)"]
        diff --> impl["Implement / Rework<br/>Low (1-3): implement_low<br/>Medium (4-6): implement_medium<br/>High (7-8): implement_high<br/>xHigh (9-10): implement_xhigh"]
        impl --> tests["Tests"]
        tests --> rev["Review (routed by difficulty)"]
        tests -.->|"Fail (up to 3 auto reworks)"| impl
        rev -.->|"Findings (rework, adaptive effort+)"| impl
        rev --> gitstep["Git Commit Message Generation"]
    end
    prompt --> plan
    gitstep --> patch["final.patch"]
    patch --> queue["Delivery Queue (Preflight, Rehearsal, Queue Tests, Scope Check)"]
    queue --> branch["Current Branch Commit / Push"]
    queue --> pr["GitHub Pull Request"]
```

### Built-in Workflows

Workflow graphs are compiled Rust modules in Forgra's built-in registry; project configuration selects harnesses, models, approvals, and runtime policy without replacing the graph. See [Workflows](docs/workflows.md#built-in-workflows).

- **`plan_implement_review`** (`plan -> implement -> tests -> review -> git`):
  - **Plan** runs a read-only planning interview (using Codex's native Plan collaboration mode or Antigravity/OpenCode ACP elicitation and structured Ask User question dialogs, with an inline **Explain** button when you need extra codebase context before answering) and writes `plan.md`.
  - **Implement** executes in the isolated task worktree against the approved plan and captures cumulative diffs directly from Git.
  - **Tests** runs your configured verification commands (formatting, linting, builds, tests) in order against a shared deadline. Failures can automatically route back to Implement with structured failure output (up to **3 automatic Tests reworks** per task).
  - **Review** performs a fresh read-only inspection of the worktree against the accepted plan and emits typed `ReviewResultV3` findings (`HIGH`, `MEDIUM`, `LOW`). Blocking findings can trigger scoped rework (automatically once per review step, or interactively through a finding checklist).
  - **Git** replays the cumulative patch onto the latest target `HEAD`, runs post-conflict tests if conflict resolution was needed, and generates a structured commit message (`subject` + `body`).
  - Plan, Implement, and Review pause at manual checkpoints by default, or advance automatically under per-step or task-wide Auto mode.
- **`ask`**: A single read-only Markdown step using the dedicated `ask` role in an isolated worktree, saving `01-ask/output.md`. Completed answers can be continued interactively in the TUI (**Continue**) as read-only follow-up chats — including read-only Plan mode whose approved proposal can be promoted directly into a fresh `plan_implement_review` task.

Every task uses Forgra's durable `execution_v1` layout: frozen graph, `TaskOptions`, and v2 prompt snapshots captured at task creation, flat execution-ordered directories (`01-plan/`, `02-implement/`, `03-tests/`, `04-rework-1/`, displayed as `04-rework` in the TUI Artifacts tree), and `readable_v3` transcripts. Failed, stopped, waiting, and interrupted tasks remain inspectable and resumable with exact step history intact. See [Artifacts and persistence](docs/workflows.md#artifacts-and-persistence).

### Smart Routing & Adaptive Quality

Forgra pairs structured workflows with automatic complexity assessment so hard, high-risk changes automatically receive stronger reasoning while routine edits stay fast and economical.

#### Plan Difficulty Ratings (1–10)

Immediately after `plan.md` is validated, Forgra runs a fresh read-only classifier against the saved plan. The classifier scores four integer dimensions — **architectural interactions** (0–3), **implementation complexity** (0–2), **defect risk** (0–2), and **verification difficulty** (0–2) — plus a baseline of 1 (for a 1–10 total) alongside a concise explanation, with one bounded schema-repair retry if formatting validation fails.

Material changes touching **permissions, sensitive information, data integrity, durable execution recovery, or Git isolation and delivery** automatically enforce a hard minimum score of **7 (High)** regardless of raw score. In the TUI, click a task card's difficulty badge on Dashboard or Archived Tasks — or click the difficulty toggle (or press `D`; `Alt+D` while editing feedback) inside a Plan approval or preview dialog — to inspect **Why this rating?** with its four component scores, material risks, and original model forecast. See [Plan difficulty](docs/workflows.md#plan-difficulty).

#### Difficulty-Based Model & Effort Selection

By default, `Implement` and `Review` independently resolve their role profiles from the accepted Plan's tier — letting you assign different models, reasoning efforts, or even different providers by complexity while keeping one-click manual overrides available per step in the composer:

| Plan Rating | Score | Implement Role | Review Role |
| --- | --- | --- | --- |
| **xHigh** | 9–10 | `implement_xhigh` | `review_xhigh` |
| **High** | 7–8 | `implement_high` | `review_high` |
| **Medium** | 4–6 | `implement_medium` | `review_medium` |
| **Low** | 1–3 | `implement_low` | `review_low` |

During TUI onboarding, choose between **Quality** (prioritizes correctness and scales reasoning smoothly with difficulty) and **Balance** (reserves your strongest models for planning, conflict resolution, and `xHigh` work) across all twelve workflow roles. See [Model presets](docs/tui.md#model-presets).

#### Adaptive Review Rework Effort & Review Controls

Forgra lets you tune both *when* Review blocks progression and *how hard* Implement reasons when repairing Review findings:

| Setting (`.forgra/config.json`) | Options | Behavior |
| --- | --- | --- |
| `review.rework_effort` | `same` (config default when omitted), **`adaptive`** (onboarding default), `always_higher` | In `adaptive` mode, Forgra automatically raises Implement's reasoning effort one supported level per repair round (up to `xhigh`) on **2+ High findings**, **5+ combined High and Medium findings**, or a **High finding recurring** after the previous repair — and returns to baseline for simple fixes. |
| `review.minimum_impact` | `low`, **`medium`** (default), `high`, `disabled` | Controls which `HIGH` / `MEDIUM` / `LOW` findings block progression. Setting `disabled` skips the built-in Review step cleanly so passing Tests proceed straight to Git. |

At interactive [Review checkpoints](docs/tui.md#review-checkpoint), findings are grouped by severity (`HIGH`, `MEDIUM`, `LOW`) with individual checkboxes so you can send back selected issues plus an operator note for tightly scoped rework, or override a blocking review with an explicit delivery warning. See [Review repair effort](docs/workflows.md#review-repair-effort).

---

## Worktree Isolation & Git Delivery Queue

Forgra treats repository integrity as a hard system boundary rather than a prompt instruction. See [Worktrees and Delivery](docs/worktrees.md).

### Isolated & Pooled Worktrees

Every workflow task — including read-only `ask` — requires a Git repository and acquires one task-scoped worktree under `.forgra/worktrees/`, keeping your working checkout untouched while agents run.

Worktree pooling (`worktrees.reuse: true` by default) reuses the most recently released idle slot for warm build-cache locality, resetting it to target `HEAD` and cleaning non-ignored untracked files on each acquisition while letting ignored build caches survive. Idle slots are removed only through the explicit `forgra worktree prune` path (with `--dry-run` preview). Strict read-only steps verify no git-visible files changed, restoring the baseline and stopping the task before checkpoints or delivery if a violation occurs.

### Patch Capture, Replay & Conflict Recovery

Each mutating execution saves a cumulative `patch.patch` snapshot and updates root `.forgra/tasks/<task_id>/final.patch` (guarded by a 24 KiB limit on non-ignored untracked path lists to catch accidental generated-file dumps before index mutation).

Lifecycle refresh and final Git replay apply patches onto current target `HEAD` using `git apply --3way`, falling back to Git 2.45+ `git merge-tree` recovery with an explicit ancestor index when target deletions or renames cause clean apply aborts, and invoking your configured conflict resolver when conflicts remain. If a conflict resolver edits files outside the original patch's touched paths, Forgra pauses for mandatory **[Review Extra Changes](docs/worktrees.md#reviewing-extra-conflict-changes)** approval — even in Auto mode. When a workflow becomes blocked, Forgra pins its `HEAD`, packs staged objects, and captures editable working files into a recovery folder (`worktree_recovery.folder`) before releasing pooled slots.

### Safe Delivery Queue

Completing a mutating workflow never writes directly to your target checkout; instead, the runner enqueues a `TaskDelivery` item processed by the owning TUI or `forgra automation run`:

| Delivery Phase | Contract |
| --- | --- |
| **Enqueue** | Requires a deliverable `final.patch`, deduplicates in-flight deliveries per task, and schedules required remote synchronization first. |
| **Target preflight** | Verifies a clean target checkout and captures its current `HEAD` using bounded, non-interactive Git commands. |
| **Isolated rehearsal** | Resets a pooled resolver worktree to `HEAD`, applies the patch three-way (with configured conflict resolution if needed), runs configured `queue.tests`, prepares or reuses the commit message, and confirms post-test edits remain inside the original touched paths. |
| **Destination** | Commits on the current target branch (with optional follow-up push) **or** commits in the resolver worktree, pushes a task branch, and opens a GitHub Pull Request. |
| **Completion** | Records commit/publication metadata on the task and releases or retains the resolver lease according to outcome. |

See [Delivery phases](docs/worktrees.md#delivery-phases) and [Checkout delivery coordination](docs/worktrees.md#checkout-delivery-coordination).

---

## Supported AI Harnesses

Forgra orchestrates multiple harness CLIs side by side under unified workflow, artifact, cost, and approval contracts. Automated tests run against deterministic fake harnesses with no live provider credentials required.

| Harness | Transport | Authentication | Discovery & Read-Only Posture | Skill Syntax |
| --- | --- | --- | --- | --- |
| **Codex** | `codex app-server --stdio` | `codex login` or OpenAI API key | Live app-server catalog & account readiness; native Plan collaboration; Codex speed tiers (`Fast` / `UltraFast`) | `$skill` |
| **Antigravity** | `agy acp` (`--sandbox` for read-only & Native Auto; `--dangerously-skip-permissions` for Full Access) | Interactive `agy` or `agy acp --login` (personal Google account) | ACP session modes (`plan`, `auto`, `default`) & `agy usage --json` quotas; local patch capture from Git | `/skill` |
| **OpenCode 2** | `opencode acp` | `opencode auth login` (provider-dependent) | `opencode models --standalone` + ephemeral ACP effort probe; read-only roles validate Forgra's managed `forgra-readonly` agent via `opencode debug agents --standalone` | `/skill` |

- **Cross-Provider Role Mixing**: Assign harnesses independently per role in `.forgra/config.json` — for example, planning and implementing with one provider, reviewing with another, and pointing `roles.explain` (used for question explanations and Fix diagnostics) at a dedicated read-only profile.
- **OpenCode Trust Separation**: Until a repository is explicitly trusted (`forgra trust opencode`, Settings, or onboarding), Forgra sets `OPENCODE_DISABLE_PROJECT_CONFIG=true` for discovery and read-only turns so project OpenCode config and plugins stay excluded. Writable runs require repository trust, while Full Access profiles additionally require separate explicit fingerprint acknowledgment.
- **Portable Skills**: Project (`.agents/skills`, `.gemini/antigravity-cli/skills`, `.opencode/skills`) and global (`~/.agents/skills`, `~/.codex/skills`, `~/.gemini/antigravity-cli/skills`, `~/.config/opencode/skills`) skills are discovered into one shared registry, validated, and rendered into each harness's native invocation syntax (`$skill` for Codex; `/skill` for Antigravity and OpenCode).

See [Harness and runtime resolution](docs/workflows.md#harness-and-runtime-resolution) and [Codex workflow harness](docs/codex-workflow-harness.md).

---

## Terminal Workspace (TUI) & Interactive Chats

Launch `forgra` (or `forgra tui`) for a restorable terminal workspace built on Ratatui. Repainting and ordinary typing never perform synchronous disk I/O on the UI thread — all views render from generation-tagged, in-memory background projections. See [TUI](docs/tui.md).

### Multi-Pane Workspace & Repository Views

- **Dashboard & Task Lifecycle**: Groups cards into **Queued**, **Active**, **Git** (active or blocked deliveries), **Favorite** (press `f` or click the star on any workflow or standalone chat card), and **Done**, plus **Archived Tasks** and an artifact browser with split-column execution history tables, per-attempt costs, and selection provenance.
- **Responsive Sidebar & Read-Only Tabs**: Show or hide the sidebar (`Ctrl+B`) and switch between **Explorer** (`Ctrl+E`; Unicode, Nerd Fonts 3.3, or ASCII icons), **Git** (`Ctrl+G`; conflicts, staged/unstaged/untracked groups, stashes, 50-commit history, staging/discarding, and AI-powered **Generate Commit** via `m`), and **Backlog** (`/backlog` or the activity rail). Files, Markdown previews, and context-aware **Split / Unified Git diffs** (with intra-line highlighting and collapsible unchanged regions) open in restorable split panes with single-click preview tabs and double-click/`Enter` permanent tabs.
- **Project Picker & Embedded Terminals**: Click the workspace name in the footer to open the **Projects** switcher (`~/.forgra/projects.json`) and launch another repository in a new OS terminal window (Windows Terminal/conhost, macOS Terminal, or Linux `xdg-terminal-exec`/`x-terminal-emulator`), or open target-rooted interactive shell tabs with `/terminal`.

### Interactive Chats, Live Steering & Plan Handoffs

Standalone interactive chats and Ask continuations live alongside workflows in the same tab strip, with full transcript persistence and live mid-turn controls:

| Command / Shortcut | Scope | Purpose |
| --- | --- | --- |
| `/codex`, `/agy` (`/antigravity`), `/opencode` | Dashboard / standalone chat | Open a focused standalone chat tab (also supports `-plan` and `-review` variants such as `/agy-plan` or `/codex-review`). |
| `/plan`, `/default`, `/review` | Standalone chat (`/plan`, `/default` also in Ask) | Switch chat modes or launch a read-only `/review` against current changes, a base branch, a specific commit, or custom instructions. |
| `/model`, `/effort`, `/compact`, `/fresh`, `/clear` | Standalone chat (`/model`, `/effort` also in Ask) | Adjust model or reasoning effort, trigger native context compaction, replay in a linked fresh session, or reset to a clean draft. |
| `/for-each --items`, `/for-each --from-prompt`, `/audit-codebase`, `/suggest-features`, `/terminal` | Dashboard / workflow composer | Fan out workflows over explicit or prompt-extracted item lists, run multi-module codebase audits, generate ranked feature proposals, or open an embedded local shell tab. |
| `Enter` / `Ctrl+Enter` (while running), `Ctrl+R` (empty composer) | Standalone chat & Ask | Steer the active turn mid-flight (`Enter`), explicitly queue a follow-up after durable completion (`Ctrl+Enter`), or restore an unconfirmed, unsent, or failed message while running, idle, or from a closed Codex transcript without duplicate auto-resends (`Ctrl+R`). |

- **Live Agent Progress**: An active header and Dashboard card border display running tool counts, provider checklists (`List 2/5`), tracked subagents, context-window occupancy (warning at 80%, critical at 95%), and confirmed `Context compacted` dividers.
- **Interactive Plan Handoff**: After a standalone chat or Ask continuation completes a Plan turn, Forgra presents **Implement this plan?**. Standalone chats let you execute in the current session, open a clean session (preselected automatically at 40%+ context usage), or **Send to `plan_implement_review`**. Ask continuations stay read-only, preselect **Send to `plan_implement_review`**, and open a separate Default chat for either interactive choice (**Implement with Ask context** or **Implement in a clear session**). Sending to `plan_implement_review` archives the proposal, redacted transcript, and attachments into an isolated workflow task.

### Smart Composer Commands & AI Helpers

Beyond single prompts, the workflow composer and TUI dialogs include built-in batch orchestration and in-context AI helpers (see [Composer workflows](docs/tui.md#composer-workflows) and [Explain a question](docs/tui.md#explain-a-question)):

- **Two `/for-each` Batch Fanout Commands**: Typing `/for-each` offers two syntax-highlighted composer templates that expand the selected workflow (`plan_implement_review` or `ask`) across multiple isolated tasks:
  - **`/for-each --items [a, b, ...] --do 'Do {{item}}'`**: Fans out directly over an explicit comma-separated bracket list (supporting spaces and escaped delimiters such as `\,` and `\]`).
  - **`/for-each --from-prompt '<prompt>' --do 'Do {{item}}'`**: Runs a read-only item extractor against your repository first to derive the item list dynamically from a natural-language prompt, then queues one task per extracted item.
  - Both templates render `--do` through Forgra's strict template engine with `{{item}}`, one-based `{{item_number}}`, `{{item_count}}`, and `{{source_prompt}}`; run items in parallel by default or ordered and exclusively with `--serial`; accept leading `--depends-on <task>` flags; and ask for confirmation above `--max-items` (default `50`) without truncating items.
- **Multi-Module Codebase Audits (`/audit-codebase`)**: Extracts repository modules (default cap `6`, configurable with `--max-modules`), fans out parallel read-only inventory and per-module/category Ask audits — or inserts per-pair prompt-refinement steps with `--deep` — and synthesizes a structured summary with optional `--min-severity` filtering. Keep findings in a dialog or send them straight to Backlog or queued fixes via `--findings-action dialog|backlog|queue-now`.
- **Ranked Feature Discovery (`/suggest-features [focus]`)**: Inspects the repository to generate up to 10 ranked feature proposals and lets you send selected items directly into your Backlog without closing the result dialog.
- **Explain Button on Ask User Question Dialogs (`[ E Explain ]`)**: Whenever Codex, Antigravity, or OpenCode opens an **Ask User** question dialog (during workflow steps, Plan interviews, or interactive chats), click the **[ E Explain ]** button on the top-right border (or press `E`; `Alt+E` while editing notes) to ask `roles.explain` for a separate read-only explanation backed by repository inspection — optionally using a different provider or model than the asking agent. Results open in a scrollable inline panel with estimated cost and stay cached while you keep your selection and draft intact.
- **Fix Diagnostics (`Shift+F`)**: On any failed or blocked task or delivery, press `Shift+F` (**Fix**) to run a read-only diagnostic investigation over redacted failure evidence — and, for eligible workflow failures, attempt verified isolated recovery (with explicit review for any proposed cleanup or extra changes) before leaving the card **Ready to resume**.

### Provider Limits, Codex Banked Resets & Charts

Forgra tracks live provider quotas in the background, shows relevant limits right in the footer, and lets you redeem Codex banked reset credits directly from the app (see [Provider quotas](docs/tui.md#provider-quotas)):

| Provider | Live Limits Shown | Source & Refresh |
| --- | --- | --- |
| **Codex** | 5-hour (`5h`) and weekly (`wk`) remaining allowances, plus banked reset credit availability and expiration dates | App-server account API (every 5 minutes); also feeds Charts allowance estimates, pre-launch quota warnings when projected active + candidate spend exceeds estimated remaining allowance, and live `↻ Rate limited` retry timers on cards during HTTP 429 retries |
| **Antigravity** | Quota groups by model family — `Agy` (Gemini: `Neon`, `Carbon`, `Hydrogen`, Gemini orchestrators) and `Agy 3P` (Claude & GPT) — with `5h` and `wk` remaining allowances | `agy usage --json` (every 5 minutes while relevant in the owning TUI) |
| **OpenCode** | OpenCode Go `5h`, `wk`, and `mo` remaining allowances plus the tightest eligible Console USD budget (`budget $X left`) | Native `opencode api` usage-limits endpoint (every 5 minutes while relevant, plus throttled post-turn refreshes; works in passive windows too) |

- **Context-Aware Footer & Unified Overview**: The footer shows only quota groups relevant to your selected workflow steps, open or draft chat, and running tasks/turns — updating immediately when you pick a provider or model before submitting. Remaining percentages are color-graded by consumption pace relative to elapsed window time (showing `<1%`, `0%`, `reset`, or `stale` as conditions change). Click any footer block to open its dedicated provider dialog (**Codex Harness Limits**, **Antigravity Harness Limits**, or **OpenCode Harness Limits**) with full breakdowns and relative reset times, or open **Harness Limits** from the command palette for a scrollable overview across all three providers.
- **Use Codex Banked Resets Directly from Forgra**: Inside **Codex Harness Limits** or the **Harness Limits** overview, Forgra lists your available Codex reset credits and expiry dates. When your Codex weekly allowance drops to **5% or less remaining** and an eligible credit is available, **[ Use banked reset ]** activates in the owning TUI — automatically targeting the earliest-expiring eligible credit first (with non-expiring credits last). Clicking the button (or pressing `Enter`) opens a confirmation displaying your remaining weekly percentage and the credit's expiry; confirming rechecks the credit live, redeems it directly through Codex, reports the provider's outcome, and refreshes your limits immediately.
- **Early Refill & Model-Change Banners**: Dashboard notification banners alert you when weekly or monthly quotas refill early ahead of schedule and when Codex, Antigravity, or OpenCode add or remove models.
- **Charts**: Switch across **1 Trends**, **2 Breakdown**, **3 Tasks**, and **4 Code** (`24h`, `7d`, `30d`, `90d`, `All time` with workflow, status, harness, and model filters) to analyze token totals, offline API-equivalent and live ACP USD cost estimates, changed LOC, cost per 1K LOC, defect density, and code churn. See [Charts contract](docs/tui.md#charts-contract) and [Model pricing](docs/model-pricing.md).

---

## Trackers, Publication & Unattended Automation

Forgra integrates issue trackers and unattended scheduling directly with its task runner and delivery queue without bypassing isolation or safety checks.

### Issue Trackers & GitHub Publication

Configure providers under `connectors` in `.forgra/tui.json` (or manage GitHub directly in **Settings → Git & GitHub**). See [Connectors](docs/connectors.md).

| Connector | Role | Authentication & Highlights |
| --- | --- | --- |
| **GitHub Issues** | Backlog sync & issue creation | `FORGRA_GITHUB_TOKEN` / `GITHUB_TOKEN`; infers `owner/repo` from `origin`; optional `auto_start_label` and issue creation (`g` in Backlog or `forgra github issue create`). |
| **Linear** | Backlog sync & issue creation | `FORGRA_LINEAR_TOKEN` / `LINEAR_API_KEY`; GraphQL team sync (`team` / `team_id`), labels, and Backlog linking. |
| **Jira** | Backlog sync & issue creation | `FORGRA_JIRA_EMAIL` + `FORGRA_JIRA_API_TOKEN`; custom JQL and Atlassian Document Format descriptions; custom HTTPS origins require `forgra trust jira-host <site_url>` before reading credentials. |
| **GitHub Code Host** | Branch & PR publication | `FORGRA_GITHUB_TOKEN` / `GITHUB_TOKEN`; supports `pr_mode: "pull_request"` or `"direct_apply"` with configurable `base_branch`, even for tasks originating in Linear or Jira. |

Remote issue titles, bodies, labels, and URLs are always rendered inside clearly quoted untrusted context blocks after trusted task instructions so tracker content cannot override workflow goals, accepted plans, or safety policy.

### Unattended Automation Operator

Configure rules under `automation` in `.forgra/config.json` and run `forgra automation run` (or `forgra automation run --once` for a single cycle). See [Automation](docs/automation.md).

- **Schedule Triggers**: Fire durable tasks on fixed intervals (`every`), UTC daily clock times (`daily_at: "HH:MM"`), or UTC weekly times (`weekly_at: "Mon HH:MM"`), using `{{schedule.due_at}}` in strict prompt templates.
- **Tracker Issue Triggers**: Query an enabled GitHub, Linear, or Jira connector using case-insensitive `labels_any`, `labels_all`, and `labels_none` filters, rendering remote issue fields (`{{issue.key}}`, `{{issue.id}}`, `{{issue.title}}`, `{{issue.body}}`, `{{issue.labels}}`, `{{issue.url}}`) inside quoted untrusted context alongside trusted local identifiers (`{{tracker.provider}}`, `{{tracker.connector_id}}`).
- **Locking, Recovery & Queue Draining**: One workspace operator lock (`.forgra/automation/operator.lock`) serializes cycles, recovers prepared launches before firing new rules, enforces `automation.max_active_tasks` and per-action `serial` isolation, and drains the shared delivery queue through the standard rehearsal and test safety path.

---

## Safety, Approvals & Workspace Layout

### Tool Approval Policies

Role profiles in `.forgra/config.json` select one of four explicit approval policies ([Tool approvals](docs/cli.md#tool-approvals)):

| Policy (`approval_policy`) | Label | Who Reviews Tool Requests |
| --- | --- | --- |
| `ask_user` | Ask the User | You approve every request interactively or via `task answer`. |
| `auto` | Auto (Conservative) | Forgra validates commands and workspace paths locally and asks on uncertain requests. |
| `provider_auto` | Auto (Native) | Codex and Antigravity review eligible requests and escalate uncertain ones (**note:** provider review may approve operations outside the workspace, and Antigravity can edit other repositories). Writable OpenCode runs require repository trust and use OpenCode's local permissions (which can allow local actions without asking while forwarding provider permission prompts to Forgra). Plan, Review, Ask, Git, and diagnostics fall back to Conservative Auto. |
| `full_access` | Full Access | Automatic approval. Codex and writable OpenCode profiles require explicit per-repository trust (`forgra trust codex` / `forgra trust opencode`) and matching profile fingerprints (OpenCode Ask overrides and Continue use separate TUI Ask consent in `.git/info/forgra-opencode-ask-trust.json`); Antigravity runs `agy acp --dangerously-skip-permissions` directly without a repository trust gate. |

### Trust & Local State Layout

Forgra keeps project runtime state, security trust grants, and portable user preferences strictly separated:

| Location | Contents | Persistence & Safety Contract |
| --- | --- | --- |
| `.forgra/` | `config.json`, `tui.json`, `tui-state.json`, `prompts.json`, `tasks/`, `worktrees/`, `connectors/`, `automation/`, `tui-owner.lock` | Project-local runtime state, excluded automatically via `.git/info/exclude` (Forgra never edits tracked `.gitignore` files). |
| `.git/info/` | `forgra-codex-trust.json`, `forgra-opencode-trust.json`, `forgra-opencode-ask-trust.json`, `forgra-jira-host-trust.json` | Explicit per-repository trust grants; never synced or transferred through global defaults. |
| `~/.forgra/` | `defaults.json`, `projects.json` | Portable [global defaults](docs/tui.md#global-defaults) (seeded into missing project files only by the owning TUI, stripping Full Access and unrestricted sandboxes) and the workspace switcher registry. |

One owning TUI holds `.forgra/tui-owner.lock`; any second TUI launched in the same checkout opens **passively** for read-only inspection. Retained logs and transcripts redact secrets automatically, and the editable **Prompt Catalog** (`.forgra/prompts.json`) lets you customize workflow, lifecycle, queue, and automation templates while freezing each task's snapshot at preparation so resumed runs stay reproducible.

---

## Prerequisites & Installation

### Prerequisites

- **Git** (Git 2.45+ recommended for `git merge-tree` conflict recovery)
- **Rust 1.92+** with Cargo
- **At least one supported harness CLI on `PATH`**:
  - **Codex**: install `codex` and sign in with `codex login` (or configure an OpenAI API key)
  - **Antigravity**: install an ACP-capable `agy` and sign in via an interactive `agy` session or `agy acp --login` with a personal Google account
  - **OpenCode 2**: install `opencode` (verify `opencode acp --help`) and run `opencode auth login` if your provider requires it

> On **Apple Silicon macOS 26**, ensure Apple's Command Line Tools (`xcode-select --install`) and native `aarch64-apple-darwin` Rust are installed. See [Apple silicon on macOS 26](docs/cli.md#apple-silicon-on-macos-26) for zsh setup details.

### Build from Source

Clone the repository and build the release binary:

```sh
git clone https://github.com/alainesp/Forgra.git
cd Forgra
cargo build --locked --release --bin forgra
```

Add the absolute path of `target/release` to your `PATH`, **or** install `forgra` directly into Cargo's `bin` directory:

```sh
cargo install --path . --locked --bin forgra
```

Verify the binary and check detected harnesses:

```sh
forgra --help
forgra doctor --verbose
```

---

## Quick Start

### 1. Launch the TUI & Complete Guided Onboarding

Change into any writable Git repository with at least one commit and run:

```sh
forgra
```

1. **1 Setup**: Forgra detects available harnesses via Doctor, selects your primary harness, lets you choose **Quality** or **Balance** role presets, and configures default automation, concurrency, minimum review impact, and adaptive review rework effort. *(Applying setup with OpenCode enabled grants repository trust for project OpenCode configuration and plugins — review them first.)*
2. **2 Project Tests**: Review, edit, and locally verify the test commands saved for both the `plan_implement_review` **Tests** step and delivery `queue.tests` (or save an empty list to configure later).
3. **Start Working**: Launch `plan_implement_review` or `ask` from the Dashboard composer, or type `/codex`, `/agy`, or `/opencode` to open an interactive chat tab.

> [!IMPORTANT]
> Opening the owning TUI (`forgra` / `forgra tui`) in a repository that already has `.forgra/` state automatically recovers eligible tasks and drains runnable delivery queue items — which can commit or push without further input. A second window opened on the same checkout runs passively in inspection-only mode.

### 2. Common CLI Commands

Prefer scripting or headless workflows? Every core operation is available via the CLI (see [CLI Reference](docs/cli.md)):

```sh
# Inspect environment, harness readiness, trust, and public workflows
forgra doctor --verbose
forgra workflow list --json

# Ask a read-only question in an isolated worktree
forgra ask "Where does this project define its entry points?" --target .

# Prepare and run a full Plan -> Implement -> Tests -> Review -> Git workflow
forgra task run plan_implement_review --user-prompt "Add rate-limit retry handling" --target .

# Inspect metadata, answer checkpoints, and monitor queued deliveries or worktrees
forgra task show <task_id>
forgra task answer <task_id> plan --accept
forgra queue list
forgra worktree list
```

---

## Documentation

| Topic | Guide |
| --- | --- |
| Capabilities overview and system boundaries | [docs/features.md](docs/features.md) |
| CLI commands, side-effect classes, macOS setup, and trust | [docs/cli.md](docs/cli.md) |
| Workflow DAGs, difficulty scoring, prompts, rework, and artifacts | [docs/workflows.md](docs/workflows.md) |
| Worktree isolation, pooling, patch replay, conflicts, and delivery queue | [docs/worktrees.md](docs/worktrees.md) |
| TUI workspace, interactive chats, steering, Backlog, Charts, and onboarding | [docs/tui.md](docs/tui.md) |
| GitHub, Linear, and Jira connectors and PR publication | [docs/connectors.md](docs/connectors.md) |
| Unattended schedule and tracker automation operator | [docs/automation.md](docs/automation.md) |
| Offline API-equivalent cost tables and pricing audit | [docs/model-pricing.md](docs/model-pricing.md) |
| Codex app-server invariants and regression harness | [docs/codex-workflow-harness.md](docs/codex-workflow-harness.md) |
| Source license, third-party notices, and compliance checklist | [docs/licensing.md](docs/licensing.md) |
| Windows TUI profiling and UI-thread no-I/O checks | [docs/profiling.md](docs/profiling.md) |
| Behavior-preserving simplification guide | [docs/simplify.md](docs/simplify.md) |
| Architecture Decision Records | [docs/adr/README.md](docs/adr/README.md) |
| Maintainer ownership map, invariants, and validation gates | [AGENTS.md](AGENTS.md) |

---

## Development & Validation

Automated tests run entirely against deterministic fake harnesses and mocked APIs — no live provider credentials are required. Forgra defines local Cargo aliases in [.cargo/config.toml](.cargo/config.toml) (using [`cargo-nextest`](https://nexte.st/) for test execution):

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo nextest run
```

For feature-gated and full-suite checks:

```sh
cargo test-tui       # TUI library and harness regression tests
cargo test-cli       # CLI and ACP integration tests
cargo clippy-full    # Clippy across all targets with full-test-suite
cargo test-full      # Complete test suite including long workflow & delivery scenarios
```

See [AGENTS.md](AGENTS.md) for subsystem entrypoints, repository invariants, and full validation rules, and [docs/adr/README.md](docs/adr/README.md) for recorded architectural decisions.

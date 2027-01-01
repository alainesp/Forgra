# Text inference pricing audit

**December 23, 2026** · Targeted review of documented rates, defaults, dates and gaps. The original three-catalog audit was **November 21, 2026**. Forgra added the GPT-6.3 Astra verification on **December 12, 2026**, the Gemini Helium and renamed-label pricing verification on **December 18–19, 2026**, the reviewed OpenCode Go vendor-rate catalog on **December 19, 2026**, the expanded OpenCode Go and Console feed catalog on **December 22, 2026**, and the OpenCode Go Kimi K3.2 Flash rates on **December 23, 2026**.

Rates are USD per million text tokens. Pairs give input/output. [Forgra’s estimator](../src/tui/task_cost.rs) uses bundled rates effective **when the estimate is displayed**, so even an old task can change price or become unpriced. It uses the observed provider, model, service tier, request input size and cache categories where available. Missing request boundaries imply short context. Missing or automatic OpenAI tiers use Standard with an uncertainty marker. Unknown tiers can leave a request unpriced.

See [TUI cost display](tui.md#api-equivalent-cost-estimates) for partial totals, live estimates, reported Antigravity charges, and OpenCode provider-reported and API-equivalent charges. A published API price does not establish harness access, subscription cost or quota. Tool fees, regional adjustments, non-text modalities and storage time are outside this estimate.

## Native Muse Code

The [native catalog](../src/tui/task_cost/muse.rs) uses [Meta standard pricing](https://dev.meta.ai/docs/pricing-rate-limits) verified December 23, 2026. It requires a confirmed model ID and the native `muse/meta` provider identity. OpenCode pricing stays separate. The [diagnostic probe](muse.md) produces no billable request records.

| Model | Uncached input | Cached input | Output |
| --- | ---: | ---: | ---: |
| Wonder 1.0 | 4.00 | 0.20 | 20.00 |
| Spark 1.1, 1.2, 1.3 | 1.25 | 0.15 | 4.25 |
| Ember 1.1 | 0.07 | 0.002 | 0.35 |
| Ember 1.0 through 200,000 input tokens | 0.10 | 0.004 | 0.50 |
| Ember 1.0 above 200,000 input tokens | 0.30 | 0.012 | 1.50 |

Ember 1.0 requires a known request boundary. Total input includes cached tokens and sets the tier for the whole request. A positive reported charge takes precedence. A reported zero remains zero spend alongside the API-equivalent estimate. When native Muse reports cache writes but no published cache-write rate is available, Forgra preserves the known input, cached-read and output subtotal with the partial `+` marker and counts the cache writes as unpriced tokens; a request whose tokens are entirely unpriced cache writes stays unpriced instead of displaying `$0.00+`. Allowance readings never set a price.

## Model selection

Plan and Classification can use different providers. Estimates match each outstanding request to historical invocations by purpose and provider. Repairs and revisions count once each. When both roles use one provider, their costs are combined within each historical run before computing the band. Imported proposals reserve only outstanding classification work.

The canonical [Quality, Balance and Cheap matrix](tui.md#model-presets) lists the exact stored model and effort for each of the seventeen managed roles across Codex, Antigravity, OpenCode Go and Muse. Preset resolution and onboarding also cover catalog-backed presets for Claude Code and Copilot alongside those four static matrices. Muse uses the fixed `muse-ember-1.1` with `max` effort for every role and preset, and new Settings assignments inherit the same pair; composer selection can save confirmed catalog values. Native Muse accounting above stays separate from OpenCode-hosted Muse models and from subscription allowances. Balance is the default for new projects, missing preferences, first-run Skip and Space reset. Quality prioritizes coding performance while scaling down for routine work; Balance matches Quality for planning, conflict resolution, refactoring and 9–10 work while conserving quota elsewhere; Cheap minimizes routine consumption and increases capability starting at 7+ difficulty. Each difficulty applies equally to Implement and Review. The 9–10 tier covers Plan, Classification, Replan, Refactor, Conflict Resolution, Implement 9–10 and Review 9–10. Existing explicit selections and historical records are not rewritten when a preset is selected. Full Apply updates all seventeen managed selections even when the local catalog is incomplete; launch validation still applies and never silently substitutes another model or clears a preset effort.

The **December 23, 2026** refresh uses the December 22, 2026 [AI Coding Daily leaderboard](https://aicodingdaily.com/leaderboard) and [subscription usage comparison](https://aicodingdaily.com/subscription-usage), reviewed December 23. Monthly and usage comparisons prioritize weekly subscription consumption first, then five-hour consumption, using the $20 plans and base OpenCode Go. Missing measurements are supplemented with provider guidance, published pricing and coding benchmarks. The published comparisons are not an independent Forgra benchmark, and they do not guarantee identical quality, latency or quota use in Forgra workflows.

The measured and published evidence supports the demanding Codex and efficient Antigravity assignments:

- **Astra High** scored 92.85 with measured weekly consumption of 12% on the $20 comparison. Its xHigh variant lacks a comparable published result. This supports Astra for demanding Codex work while using lower efforts for routine roles.
- **Hydrogen High** scored 84.14 while consuming 8% weekly. This supports Hydrogen for demanding Antigravity roles and Helium for routine ones.
- **Flash Max** scored 84.88 against Kimi K3.1 Pro Max's 84.26. Published base Go estimates give standard Flash approximately 43,300 requests per five hours against 588 for standard Kimi K3.1 Pro, assuming exclusive use. Actual consumption varies by workload. See [Go allowances](https://opencode.ai/console/go).

The evidence has explicit gaps. **Helium Medium** lacks a published quality score in the subscription usage comparison. **Helium Low** and **Flash Low** lack complete comparable measurements. **Flash High** has a published quality score of 79.48 but lacks comparable subscription-consumption measurements. Treat those assignments as informed estimates supported by [Antigravity guidance](https://antigravity.google/docs/models/), the [OpenCode Go model feed](https://opencode.ai/inference/go/v1/models) and [DeepSeek's benchmark report](https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214). Stored identifiers and exact effort casing are canonical in the [preset matrix](tui.md#model-presets): Astra `gpt-6.3-astra`, Luna `gpt-6-luna`, Neon `Gemini Neon`, Hydrogen `Gemini Hydrogen`, Helium `Gemini Helium`, Flash `opencode-go/deepseek-v4.1-flash` and Ember `muse-ember-1.1`. **DeepSeek Flash requires Global in the OpenCode workspace privacy region settings.** Forgra reports this requirement but leaves workspace privacy settings unchanged.

Subscription consumption is distinct from the API-equivalent cost tables on this page. The preset recommendation compares coding quality against subscription quota use, request allowances and provider access. The [estimator](../src/tui/task_cost.rs) prices token usage at published API-equivalent rates; that dollar value is **not** subscription spend, remaining Go allowance or quota consumption. OpenCode Go native limits, native usage-limit responses and Console budgets remain authoritative. Published API prices do not establish subscription access or quota, and lower API cost does not by itself determine the model preset ranking.

Maintenance procedure: before revising static assignments, compare contemporaneous coding benchmark results for every candidate, weekly and then five-hour subscription consumption, provider access, advertised effort availability in provider catalogs, and base OpenCode Go allowances. Re-fetch the [leaderboard](https://aicodingdaily.com/leaderboard), [usage comparison](https://aicodingdaily.com/subscription-usage), provider guidance, model feeds and Go allowance pages; record the review date and any evidence gaps. Update the canonical matrix, central selection code, regression tests, onboarding warnings and dated rationale together. Preserve stored identifiers, effort capitalization and historical explicit selections. Do not infer subscription consumption from API-equivalent rates, and do not treat static fallback entries or unprobed models as proof of provider access.

## Copilot

[Copilot ACP](copilot.md) reports session usage independently of subscription limits. Forgra keeps reported USD, AI credits, premium requests and estimated API equivalents separate. Credits use the difference between confirmed cumulative nano-AIU readings divided by one billion. Missing counters remain unknown. Replayed session history contributes no new usage. A confirmed `$0.00` `reported_turn_usd` is treated as subscription usage: the vendor-ID API estimate remains displayed while purchase spend stays `$0.00`, matching OpenCode Go and native Muse. For an unpriceable turn the amount stays unknown while the confirmed zero spend is still recorded. Copilot display shows AI credits and premium requests alongside the total without repeating a dollar amount already included.

Only confirmed model identities with reviewed vendor rates are eligible for API estimates. Copilot matches exact canonical vendor IDs across OpenAI, Anthropic and Google families, including normalized `default`/`auto` tiers; display names, Auto, mixed routing, user-configured prefixes, uppercase or dot-rewritten IDs, bare aliases, effort suffixes and a user-configured endpoint cannot establish that identity. No price or account quota is derived from the model multiplier. The Windows loopback qualification produced no billable evidence. Account windows and nonzero billing remain unqualified against GitHub.

## OpenCode

Forgra displays Go allowances and Console spend budgets that OpenCode itself reports through its native usage-limits API (see [Provider quotas](tui.md#provider-quotas)); it does not infer quotas from model names, read upstream credentials, or guess missing limits. These limits are optional, depend on OpenCode's native service and installed version, and can be unavailable or signed out. OpenCode reports token usage at prompt boundaries, while the live display counts observed text with the shared ACP character estimator until token counters cover it.

The bundled [OpenCode catalog](../src/tui/task_cost/opencode.rs) is a pair of hand-maintained Rust tables for every current chat model in the official feeds, verified **December 23, 2026**:

| Feed | Chat models | Free models | Context-dependent | Source | Verified |
| --- | ---: | ---: | ---: | --- | --- |
| OpenCode Go | 33 | 3 | 6 | [Go feed](https://opencode.ai/inference/go/v1/models), [Go pricing](https://opencode.ai/console/go#pricing) and [Go allowances](https://opencode.ai/docs/console/go) | 2026-12-23 |
| OpenCode Console | 94 | 10 | 17 | [Console feed](https://opencode.ai/inference/v1/models) and [Console pricing](https://opencode.ai/docs/console/models#pricing) | 2026-12-23 |
| **Total** | **127** | **13** | **23** |  |  |

Lookup is an exact match on the complete provider-qualified `opencode-go/` or `opencode/` identifier, independently per table. Explicitly listed `-fast` variants are separate entries; unlisted efforts, display labels, requested-only identities and historical Go Neon (`opencode-go/gemini-4-neon`, which left the Go feed) remain unpriced (`$--`). Console `opencode/gemini-4-neon` remains priced from the Console feed. All data stays in memory and offline: there are no runtime downloads, refresh commands, configuration changes, public APIs or storage migrations. Saved historical usage is repriced from its recorded token counts without modifying the records.

Only OpenCode's **Standard** text schema ([model list API](https://opencode.ai/docs/console/api/models)) prices are recorded: ordinary input, cached reads, cache writes and output, with reasoning tokens billed as output tokens. Third-party Console connections, embeddings, decision models and image, video, speech or transcription modalities are excluded, as are Batch, Flex, Priority, Ultrafast and other service-tier multipliers. The feeds' current effective prices are used, including undated promotions such as Console GLM 5.3 (60% off), Mistral Large 4 (50% off) and DeepSeek V4.1 Flash (60% off), and temporary `-fast` variants. Because those promotions carry no date in the feed, they must be reviewed manually against the feeds when updating the tables. The three Go DeepSeek models use fixed peak rates at all hours (twice the feed's off-peak base): `deepseek-v4.1-flash` $0.30 input/$0.006 cached/$1.20 output, `deepseek-v4-pro` $1.32/$0.044/$3.96 and `deepseek-v4.1-flash-fast` $0.60/$0.012/$2.40 per million tokens. Off-peak estimates may consequently be twice the applicable off-peak price. OpenCode Go `kimi-k3.2-flash` has a single pricing band at $0.30 input/$0.006 cached/$0.30 cache write/$1.20 output per million tokens, with no context or time multipliers. Console Gemini 3.6/3.7/3.8 Flash keep their published 50% promotion ($0.75/$0.075/$3.75 per million) through December 31, 2026 and double to $1.50/$0.15/$7.50 on January 1, 2027 through `PricingPeriod::JanuaryRates`, matching the [Console pricing](https://opencode.ai/docs/console/models); the promotion is not assumed to extend past its published date.

When an individual request size is known, the published long-context thresholds apply strictly above the boundary: 272,000 input tokens for OpenAI/GPT models, 100,000 for Claude Haiku 5.5, 200,000 for Grok and Muse Ember 1.0, 256,000 for Qwen3.7 Plus and 512,000 for MiniMax M3. Missing request boundaries use the published short-context or current effective band and retain the approximate marker. Qwen4 Max publishes 5-minute and 1-hour cache-write prices, and GPT models publish 30-minute and 12-hour prices; Forgra prices explicit durations separately and assumes the shorter duration when only a total cache-write count is available, marking that assumption. Models with a single published cache-write price use it for every duration. Missing cached-read or cache-write prices leave only those token categories unpriced and preserve the known subtotal with `+`.

OpenCode Go can report zero USD for subscription usage. For nonzero Go usage, Forgra displays the catalog estimate while keeping the reported zero for spend and quota forecasts. Positive final and partial provider charges take precedence per turn. A confirmed Console zero stays `$0.00`. Catalog-confirmed free models with no reported charge display `~$0.00`. The estimate is an API-equivalent token value, **not** OpenCode Go subscription cost, remaining allowance or quota usage: [Go subscription allowances](https://opencode.ai/docs/console/go), Console budgets and all provider-reported limits remain authoritative in OpenCode and are unchanged by local estimates.

To maintain the catalog, re-fetch both feeds and the linked pricing pages, update the Rust entries, thresholds, durations and dated/undated promotion assumptions, update the verification date, and run the deterministic catalog tests. The tests cover all 127 IDs, the 13 free models, all 23 threshold bands, cache-write durations, DeepSeek peak rates, promotional prices, dated Gemini increases, exact identities and provenance. No online access is needed at runtime.

## OpenAI

The [bundled OpenAI table](../src/tui/task_cost/openai/catalog.rs) includes currently served aliases, snapshots and fine-tuned bases. Expired promotional rates and retired IDs through December 15, 2026 have been removed. [Lookup rules](../src/tui/task_cost/openai.rs) use verified fine-tuned bases and mark estimates for unknown dated snapshots of recognized families as approximate. Explicit retirement exclusions take precedence.

The [OpenAI price sheet](https://developers.openai.com/api/docs/pricing.md) checked December 15 agrees with Standard pricing for both [Codex role preferences](codex-workflow-harness.md#overrides-and-resume). Long context starts **above** 272,000 input tokens per request.

| Model | Published Standard short | Published Standard long | Bundled behavior |
| --- | --- | --- | --- |
| GPT-6.3 Astra | $8/$40 | $16/$60 | General preference. Fast doubles Standard and Batch halves it. Flex, Ultrafast and Scale are unpriced. |
| GPT-6 Luna | $0.10/$0.50 | $0.20/$0.75 | Cheap Codex preset model. Also supports Fast, Batch, and Flex. |
| GPT-6.2 Sol | $2/$10 | $4/$15 | Offline Codex picker choice; not a preset default. Also supports Fast, Batch and Ultrafast estimates. |
| GPT-5.6 Sol | $5/$30 | $10/$45 | **Unknown** from December 1, 2026 at 08:00 UTC. |

**GPT-5.6 Sol discrepancy.** On December 15, 2026, the [model page](https://developers.openai.com/api/docs/models/gpt-5.6-sol.md) listed the short-context rates and the [price sheet](https://developers.openai.com/api/docs/pricing.md) listed both bands. The sheet lists cached reads at $0.50/$1, Fast at twice Standard and Batch and Flex at half Standard.

The bundled rates for `gpt-5.6-sol`, `gpt-5.6` and `gpt-daybreak-blue-latest` yield `promotion_rate_unconfirmed` for previously priced tiers. The exact effective date of the published rates and pricing of the aliases remain unverified.

[OpenAI’s promotion notes](https://developers.openai.com/api/docs/pricing.md) confirm GPT-6.2 Astra and Sol Ultrafast move from 3× to 6× Standard on March 1, 2027 Pacific time. GPT-6 Rosalind and GPT-6 and 6.2 Astra for Law have promotional rates **at least** through December 31, 2026. Later rates remain unresolved. Forgra conservatively stops pricing those configurations at midnight Pacific on January 1.

The [shutdown schedule](https://developers.openai.com/api/docs/deprecations.md) lists `gpt-4o-audio`, `gpt-4o-mini-audio`, `gpt-4o-realtime` and `gpt-4o-mini-realtime` for January 20, 2027. Direct text rates for those exact IDs remain unverified. The bundle also lacks usable rates for GPT-OSS, GPT-5.4 Cyber, Codex Spark, negotiated capacity and per-minute Live sessions.

## Anthropic

The November audit counted 19 active or deprecated entries. The [bundled Anthropic table](../src/tui/task_cost/anthropic.rs) maps the short Opus, Sonnet and Haiku aliases to 5.5, and prices `claude-opus-5-6` and `claude-sonnet-5-6` at the same Opus $4/$20 and Sonnet $2/$10 rates as their 5.5 predecessors. [Claude pricing](https://platform.claude.com/docs/en/about-claude/pricing) checked December 15 confirms Opus at $4/$20 and Sonnet at $2/$10. Haiku changes from $0.10/$0.50 to $0.50/$2.50 above 100,000 input tokens. Forgra distinguishes five-minute and one-hour writes, cache reads, Batch and selected Fast rates. It uses $25/$125 for [Mythos Preview participants](https://www.anthropic.com/glasswing). Separately billed cloud deployments require their own pricing.

The [Claude lifecycle table](https://platform.claude.com/docs/en/about-claude/model-deprecations) confirms Sonnet 4.5 retired November 30, 2026. Forgra now returns unknown for it. **Opus 4.5** was deprecated November 23 and is scheduled to retire January 22, 2027. The bundle still prices it at $5/$25 without a retirement cutoff. A “not sooner than” date alone does not trigger removal.

## Google Gemini Developer API

The [bundled Google table](../src/tui/task_cost/google.rs) covers 30 identifiers including redirects, with model-specific Standard, Batch, Flex, Priority, Contributor and free rates. [Google pricing](https://aistudio.google.com/docs/pricing) checked December 18–19 confirms Gemini Neon (listed as Gemini 4 Neon in the API table), the provider preview default when no role preset applies, at $3/$15 Standard with $0.15 cached reads. Carbon and Argon use $4/$20. Gemini Helium uses Google’s Developer API text rates: Standard $1.50/$7.50 with $0.075 cached reads; Batch and Flex $0.75/$3.75 with $0.0375 cached reads; Priority $2.70/$13.50 with $0.135 cached reads; and Free at $0. Gemini Helium is distinct from Gemini Hydrogen, which keeps its existing rates and Contributor eligibility; Forgra does not copy Hydrogen’s Contributor tier to Helium or infer Gemini 4 IDs from arbitrary unversioned names. Explicit aliases map the renamed labels `gemini-neon`, `gemini-carbon`, `gemini-hydrogen` and `gemini-argon` to their Gemini 4 IDs while preserving historical rates. Gemini 3.1 Pro Preview changes bands above 200,000 input tokens. Unpriced cache writes (or cached reads) on Antigravity preserve the known input/cached-read/output subtotal with the partial `+` marker, staying unpriced instead of `$0.00+` when nothing is priced. Exclusive-input normalization to inclusive totals applies to Antigravity and OpenCode and is used for display, Charts, and long-context thresholds without double-charging cache categories.

[Google’s lifecycle notices](https://aistudio.google.com/docs/deprecations) confirm Flash 3.5 routes to 3.6 and Flash 3.7 to 3.8. Since December 1, 2026, 2.5 Pro routes to 3.8 Flash and 2.5 Flash to 3.5 Flash-Lite. The redirect supersedes the old 2.5 Pro long-context band.

**Argon availability changed December 15, 2026.** [Google routes Argon to Carbon](https://aistudio.google.com/docs/pricing#gemini-4-argon) and removes it from AI Studio selection. Forgra still matches Argon separately. Standard prices agree, but Google says Contributor eligibility does not transfer automatically. Forgra cannot confirm eligibility from the model ID.

[Google’s schedule](https://aistudio.google.com/docs/pricing) and the bundle switch Standard 3.6 and 3.8 Flash to $1.50/$7.50 and Robotics ER 2 Preview to $2/$10 on January 1, 2027. Google also announces Gemini 4 cache writes at 1.25× tier input from January 12. The bundled table has no corresponding write rate. Storage billed per token-hour also remains outside the estimate.

## Effective dates

[Pricing periods](../src/tui/task_cost/openai.rs) use midnight UTC for date-only changes and separate Pacific cutoffs for OpenAI promotions. Dashboard, Charts and forecasts re-evaluate cached costs across boundaries. The bundle applies these [OpenAI shutdown dates](https://developers.openai.com/api/docs/deprecations.md) to the affected identifiers.

| Date | Coverage ending |
| --- | --- |
| December 11, 2026 | Original GPT-5 variants and o3 |
| January 14, 2027 | Affected GPT-4o and GPT-4.1 models |
| January 20, 2027 | Affected Realtime and Audio deployments |
| February 1, 2027 | GPT-5.5 Cyber Preview |
| April 1, 2027 | GPT-5.1, GPT-5.3 Codex and GPT-5.4 Nano |

Use the exact deployment ID when checking provider availability. A scheduled cutoff controls the offline estimate even if the provider later changes its schedule.

## Claude Code via ACP

[Claude Code adapter v0.23.0](https://github.com/adroit-app/acp-adapter/blob/v0.23.0/docs/spec/claude.md) exposes limited token data through ACP v1. Forgra records the reported context window and turn charge when available. Context occupancy is not billed input. Missing input or output counts remain incomplete in task and chat usage. Charts can use the reported charge or the existing Anthropic rates when the model and usage are attributable. Subscription windows in Harness Limits are independent of API-equivalent costs.

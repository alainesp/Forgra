# Text inference pricing audit

**December 20, 2026** · Targeted review of documented rates, defaults, dates and gaps. The original three-catalog audit was **November 21, 2026**. Forgra added the GPT-6.3 Astra verification on **December 12, 2026**, the Gemini Helium and renamed-label pricing verification on **December 18–19, 2026**, and the reviewed OpenCode Go vendor-rate catalog on **December 19, 2026**.

Rates are USD per million text tokens. Pairs give input/output. [Forgra’s estimator](../src/tui/task_cost.rs) uses bundled rates effective **when the estimate is displayed**, so even an old task can change price or become unpriced. It uses the observed provider, model, service tier, request input size and cache categories where available. Missing request boundaries imply short context. Missing or automatic OpenAI tiers use Standard with an uncertainty marker. Unknown tiers can leave a request unpriced.

See [TUI cost display](tui.md#api-equivalent-cost-estimates) for partial totals, live estimates, reported Antigravity charges, and OpenCode provider-reported and API-equivalent charges. A published API price does not establish harness access, subscription cost or quota. Tool fees, regional adjustments, non-text modalities and storage time are outside this estimate.

## Model selection

The [Quality and Balance matrices](tui.md#model-presets) list the exact effort for each role. Quality favors more reasoning on demanding work. Balance uses efficient models more often. Full Apply overwrites all twelve managed selections even if the local catalog is incomplete. Launch validation still applies.

The December 20, 2026 recommendations draw on [OpenAI model guidance](https://learn.chatgpt.com/docs/models), [Antigravity model selection](https://antigravity.google/docs/models/), published [Kimi K3.1 Pro](https://huggingface.co/moonshotai/Kimi-K3.1-Pro) and [DeepSeek Flash](https://huggingface.co/deepseek-ai/DeepSeek-V4.1-Flash-1214) coding benchmarks and [OpenCode Go allowances](https://opencode.ai/console/go). Kimi’s long-running coding results informed the demanding assignments. Flash’s larger Go allowance favors routine work. Forgra has no independent comparison of these presets.

## OpenCode

Forgra displays Go allowances and Console spend budgets that OpenCode itself reports through its native usage-limits API (see [Provider quotas](tui.md#provider-quotas)); it does not infer quotas from model names, read upstream credentials, or guess missing limits. These limits are optional, depend on OpenCode's native service and installed version, and can be unavailable or signed out. OpenCode reports token usage at prompt boundaries, while the live display counts observed text with the shared ACP character estimator until token counters cover it.

The bundled [OpenCode catalog](../src/tui/task_cost/opencode.rs) prices confirmed, exact provider-qualified IDs at first-party text API rates. OpenCode Go can report zero USD for subscription usage. For nonzero Go usage, Forgra displays the catalog estimate while keeping the reported zero for spend and quota forecasts. Positive final and partial USD charges take precedence per turn. A confirmed zero for free non-Go usage displays as `$0.00`.

| OpenCode Go ID | Vendor pricing | Verified |
| --- | --- | --- |
| `opencode-go/kimi-k3.1-pro` | [Kimi standard API](https://platform.kimi.ai/) per million tokens, $2.00 ordinary input, $0.20 cached input, $2.00 five-minute and $4.00 one-hour [cache writes](https://platform.kimi.ai/docs/guide/context-caching), $10.00 output | 2026-12-20 |
| `opencode-go/deepseek-v4.1-flash` | [DeepSeek Flash](https://api-docs.deepseek.com/quick_start/pricing/) fixed peak rates of $0.30 per million ordinary input tokens, $0.006 per million cache reads and $1.20 per million output tokens including reasoning | 2026-12-20 |
| `opencode-go/gpt-6-luna` | OpenAI standard text | 2026-12-15 |
| `opencode-go/claude-haiku-5-5` | Anthropic standard text | 2026-12-15 |
| `opencode-go/gemini-4-neon` | Google standard text with cache reads | 2026-12-19 |

Forgra uses the same DeepSeek peak rates at all hours. Neither DeepSeek nor Gemini has a cache-write price in this catalog. OpenCode reports ordinary input, cache reads and cache writes separately. Each contributes independently to the estimate. Unlisted models, display names, other namespaces and requested-only identities have no catalog price (`$--`).

Only standard text input, output, cached-read and explicitly published cache-write rates are used; Batch, Flex, Priority, effort-based, promotional and gateway rates are not inferred. Missing request boundaries use the vendor's standard short-context band and mark the estimate approximate. Live figures use `ceil(characters / 4)` only for input and output not covered by reported token deltas, so they can differ from final billing. These figures are cost-display estimates only and do not establish subscription spend, remaining allowance or access. Provider accounts, model access, and all reported limits remain authoritative in OpenCode.

## OpenAI

The [bundled OpenAI table](../src/tui/task_cost/openai/catalog.rs) includes currently served aliases, snapshots and fine-tuned bases. Expired promotional rates and retired IDs through December 15, 2026 have been removed. [Lookup rules](../src/tui/task_cost/openai.rs) use verified fine-tuned bases and mark estimates for unknown dated snapshots of recognized families as approximate. Explicit retirement exclusions take precedence.

The [OpenAI price sheet](https://developers.openai.com/api/docs/pricing.md) checked December 15 agrees with Standard pricing for both [Codex role preferences](codex-workflow-harness.md#overrides-and-resume). Long context starts **above** 272,000 input tokens per request.

| Model | Published Standard short | Published Standard long | Bundled behavior |
| --- | --- | --- | --- |
| GPT-6.3 Astra | $8/$40 | $16/$60 | General preference. Fast doubles Standard and Batch halves it. Flex, Ultrafast and Scale are unpriced. |
| GPT-6.2 Sol | $2/$10 | $4/$15 | Git and Implement Low preference. Also supports Fast, Batch and Ultrafast estimates. |
| GPT-5.6 Sol | $5/$30 | $10/$45 | **Unknown** from December 1, 2026 at 08:00 UTC. |

**GPT-5.6 Sol discrepancy.** On December 15, 2026, the [model page](https://developers.openai.com/api/docs/models/gpt-5.6-sol.md) listed the short-context rates and the [price sheet](https://developers.openai.com/api/docs/pricing.md) listed both bands. The sheet lists cached reads at $0.50/$1, Fast at twice Standard and Batch and Flex at half Standard.

The bundled rates for `gpt-5.6-sol`, `gpt-5.6` and `gpt-daybreak-blue-latest` yield `promotion_rate_unconfirmed` for previously priced tiers. The exact effective date of the published rates and pricing of the aliases remain unverified.

[OpenAI’s promotion notes](https://developers.openai.com/api/docs/pricing.md) confirm GPT-6.2 Astra and Sol Ultrafast move from 3× to 6× Standard on March 1, 2027 Pacific time. GPT-6 Rosalind and GPT-6 and 6.2 Astra for Law have promotional rates **at least** through December 31, 2026. Later rates remain unresolved. Forgra conservatively stops pricing those configurations at midnight Pacific on January 1.

The [shutdown schedule](https://developers.openai.com/api/docs/deprecations.md) lists `gpt-4o-audio`, `gpt-4o-mini-audio`, `gpt-4o-realtime` and `gpt-4o-mini-realtime` for January 20, 2027. Direct text rates for those exact IDs remain unverified. The bundle also lacks usable rates for GPT-OSS, GPT-5.4 Cyber, Codex Spark, negotiated capacity and per-minute Live sessions.

## Anthropic

The November audit counted 19 active or deprecated entries. The [bundled Anthropic table](../src/tui/task_cost/anthropic.rs) maps the short Opus, Sonnet and Haiku aliases to 5.5. [Claude pricing](https://platform.claude.com/docs/en/about-claude/pricing) checked December 15 confirms Opus at $4/$20 and Sonnet at $2/$10. Haiku changes from $0.10/$0.50 to $0.50/$2.50 above 100,000 input tokens. Forgra distinguishes five-minute and one-hour writes, cache reads, Batch and selected Fast rates. It uses $25/$125 for [Mythos Preview participants](https://www.anthropic.com/glasswing). Separately billed cloud deployments require their own pricing.

The [Claude lifecycle table](https://platform.claude.com/docs/en/about-claude/model-deprecations) confirms Sonnet 4.5 retired November 30, 2026. Forgra now returns unknown for it. **Opus 4.5** was deprecated November 23 and is scheduled to retire January 22, 2027. The bundle still prices it at $5/$25 without a retirement cutoff. A “not sooner than” date alone does not trigger removal.

## Google Gemini Developer API

The [bundled Google table](../src/tui/task_cost/google.rs) covers 30 identifiers including redirects, with model-specific Standard, Batch, Flex, Priority, Contributor and free rates. [Google pricing](https://aistudio.google.com/docs/pricing) checked December 18–19 confirms Gemini Neon (listed as Gemini 4 Neon in the API table), Forgra’s preferred Antigravity model when advertised, at $3/$15 Standard with $0.15 cached reads. Carbon and Argon use $4/$20. Gemini Helium uses Google’s Developer API text rates: Standard $1.50/$7.50 with $0.075 cached reads; Batch and Flex $0.75/$3.75 with $0.0375 cached reads; Priority $2.70/$13.50 with $0.135 cached reads; and Free at $0. Gemini Helium is distinct from Gemini Hydrogen, which keeps its existing rates and Contributor eligibility; Forgra does not copy Hydrogen’s Contributor tier to Helium or infer Gemini 4 IDs from arbitrary unversioned names. Explicit aliases map the renamed labels `gemini-neon`, `gemini-carbon`, `gemini-hydrogen` and `gemini-argon` to their Gemini 4 IDs while preserving historical rates. Gemini 3.1 Pro Preview changes bands above 200,000 input tokens.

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

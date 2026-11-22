# Text inference pricing audit

Forgra verified the four catalogs on **November 21, 2026**. Prices are USD per million text tokens. The estimator uses the observed billing provider, model, service tier, prompt size, and cache usage for each request. It reads the bundled tables offline. Storage time, tool calls, non-text modalities, regional surcharges, and subscription fees require additional billing information. [TUI cost display](tui.md#api-equivalent-cost-estimates)

## OpenAI

The direct catalog now has 81 explicit identifiers, including snapshots, aliases, and fine-tuned bases. The audit added 13 identifiers covering the text rates of nine Realtime and Audio models. It removed 87 retired identifiers, including legacy completions such as `text-davinci-003`, GPT-3.5, GPT-4 Turbo, the May 2024 GPT-4o snapshot, former Codex and o-series deployments, and their retired fine-tunes. The July 2026 shutdowns of the October 2025 Audio Mini and Realtime Mini snapshots also take precedence over family matching. Verified fine-tuned deployments use the fine-tuned base’s rate. Unknown dated snapshots of a served family carry an approximation marker. [Model inventory](https://developers.openai.com/api/docs/models/all.md) · [Pricing](https://developers.openai.com/api/docs/pricing.md) · [Retirement notices](https://developers.openai.com/api/docs/deprecations.md) · [Bundled OpenAI table](../src/tui/task_cost/openai/catalog.rs)

GPT-5.6 Sol’s successor price after November 30 and prices for GPT-6 Rosalind and Astra Law configurations after December 31 have yet to be confirmed. Estimates become unknown at the end of the verified pricing period. GPT-6.2 Astra and Sol Ultrafast move from 3× to 6× Standard on March 1, 2027. Those promotions use midnight Pacific. Open-weight GPT-OSS, GPT-5.4 Cyber, Codex Spark, negotiated capacity tiers, and per-minute Live sessions lack a verified public text-token rate. [Sol pricing period](https://developers.openai.com/api/docs/models/gpt-5.6-sol.md) · [OpenAI pricing](https://developers.openai.com/api/docs/pricing.md)

The OpenAI retirement schedule also lists `gpt-4o-audio`, `gpt-4o-mini-audio`, `gpt-4o-realtime`, and `gpt-4o-mini-realtime` through January 20, 2027. Their direct text rates could not be verified in the pricing table, so these IDs remain unpriced. [OpenAI pricing](https://developers.openai.com/api/docs/pricing.md) · [Retirement notices](https://developers.openai.com/api/docs/deprecations.md)

## Anthropic

The direct catalog covers all 19 active or deprecated entries in the lifecycle table. Additions include Sonnet 5 and 5.5, Opus 4.5, 4.6, 5 and 5.5, Haiku 5.5, Fable and Mythos 5.1 and 5.2, and Mythos Preview. Direct Opus 4.1 and Haiku 3.5 have retired. Sonnet 4.5 remains priced until its November 30 shutdown. “Not sooner than” dates do not trigger removal. Direct Sonnet 4.5 requests above 200,000 tokens lost support on April 30. Its OpenCode long-context price remains published. The short aliases select the current family model. [Claude release notes](https://platform.claude.com/docs/en/release-notes/overview) · [Model lifecycle](https://platform.claude.com/docs/en/about-claude/model-deprecations) · [Bundled Anthropic table](../src/tui/task_cost/anthropic.rs)

Haiku 5.5 moves from $0.10/$0.50 input/output to $0.50/$2.50 above 100,000 input tokens. The table distinguishes 5-minute writes, 1-hour writes, reads, Batch, and the models with published Fast pricing. Mythos Preview uses its published $25/$125 input/output. Tiers with no verified public rate and usage through a separately billed cloud provider stay unpriced. [Claude pricing](https://platform.claude.com/docs/en/about-claude/pricing) · [Mythos Preview](https://www.anthropic.com/glasswing)

Claude Code removes the `[1m]` selector before sending a model ID to the API. Forgra matches the result and transcript using that same ID and prices the observed request size. [Claude Code model configuration](https://code.claude.com/docs/en/model-config#select-1m-context-for-opus-4-6-or-sonnet-4-6)

## OpenCode Console

The public inventory supplied 87 chat and decision IDs. Of these, 34 had an exact alias in the previous table and 53 are additions. Removed groups include Mythos 5, Opus 4.1, GLM 5 through 5.2, Kimi K2.5 and K2.6, Qwen 3.7, DeepSeek V4 Flash, Gemini 3.1 Pro and Gemini 3 Flash. OpenCode retains its own prices and lifecycle, including Sonnet 4.5 and GPT-5. [Public inventory with machine-readable rates](https://opencode.ai/inference/v1/models) · [Console prices](https://opencode.ai/docs/console/models/#pricing) · [Bundled OpenCode table](../src/tui/task_cost/opencode.rs)

| OpenCode additions | Exact IDs |
| --- | --- |
| Claude | `claude-fable-5-1`, `claude-fable-5-2`, `claude-haiku-5-5`, `claude-opus-4-5`, `claude-opus-5`, `claude-opus-5-5`, `claude-sonnet-5`, `claude-sonnet-5-5` |
| Gemini | `gemini-3.5-flash-lite`, `gemini-3.6-flash`, `gemini-3.7-flash`, `gemini-3.8-flash`, `gemini-4-argon`, `gemini-4-carbon`, `gemini-4-hydrogen`, `gemini-4-neon`, `gemini-decision-1` |
| GPT | `gpt-6-astra`, `gpt-6-luna`, `gpt-6-luna-decision`, `gpt-6-sol`, `gpt-6.1-sol`, `gpt-6.2-astra`, `gpt-6.2-sol` |
| Other explicitly free endpoints | `beam-free`, `big-pickle`, `deepseek-v4.1-flash-free`, `flint-40b-free`, `hy4-flash-free`, `iceman-free`, `jev-1.13-free`, `longcat-2.5-free`, `mimo-v2.6-flash-free`, `nemotron-3.5-lightning-free`, `nemotron-3.5-super-vl-free`, `tidepool-alpha-free` |
| Other models | `deepseek-v4.1-flash`, `glm-5.3`, `glm-5.3-flash`, `grok-4.5`, `grok-4.6`, `grok-4.7`, `jev-1.13`, `kimi-k2.7-code`, `kimi-k3`, `minimax-m3`, `mistral-large-4`, `muse-ember-1.0`, `muse-spark-1.2`, `muse-spark-1.3`, `muse-wonder-1.0`, `qwen3.8-flash`, `qwen3.8-max` |

| Model | Input/output through 272,000 tokens | Cache read / 30-minute write / 12-hour write | Input/output above 272,000 | Long-context cache read / 30-minute write / 12-hour write |
| --- | --- | --- | --- | --- |
| GPT-5.6 Sol | $4 / $20 | $0.40 / $5 / $10 | $8 / $30 | $0.80 / $10 / $20 |
| GPT-5.6 Terra | $2 / $12 | $0.20 / $2.50 / $5 | $4 / $18 | $0.40 / $5 / $10 |
| GPT-5.6 Luna | $0.20 / $1.20 | $0.02 / $0.25 / $0.50 | $0.40 / $1.80 | $0.04 / $0.50 / $1 |

Every inventory entry publishes ordinary input and output prices. The table preserves explicit zeroes. A missing cache, retention, or tier rate stays unknown when a request needs it. Context thresholds and service-tier multipliers apply per model. [OpenCode inventory](https://opencode.ai/inference/v1/models)

## Google Gemini Developer API

This new direct catalog covers 25 text-capable model IDs and redirects, including Gemini 4 Carbon, Argon, Hydrogen and Neon, Gemini 3.x and 2.5 families, text tokens in Live sessions, Gemini Decision, Robotics ER, and the two hosted Gemma 4 models. It includes published Standard, Batch, Flex, Priority, Contributor, and free rates. Gemini 3.1 Pro Preview and 2.5 Pro have separate bands above 200,000 input tokens. A rolling alias without a verified target, an unpublished cache rate, and storage billed per token-hour have no inferred per-token price. [Model inventory](https://aistudio.google.com/docs/models) · [Google pricing](https://aistudio.google.com/docs/pricing) · [Bundled Google table](../src/tui/task_cost/google.rs)

Gemini 3.5 Flash routes to 3.6 Flash, and 3.7 Flash routes to 3.8 Flash. From December 1, 2.5 Pro and 2.5 Flash use the announced 3.8 Flash and 3.5 Flash-Lite redirects. Carbon and Argon change price that day. Flash 3.6, Flash 3.8, and Robotics ER 2 change price on January 1. An earliest possible shutdown date leaves the model available for estimates until Google confirms a change. [Google deprecations](https://aistudio.google.com/docs/deprecations) · [Google pricing](https://aistudio.google.com/docs/pricing)

## Effective dates

Date-only notices use midnight UTC. OpenCode’s dated multipliers use their own published dates. The direct OpenAI catalog removes GPT-5 and o3 families announced for December 11, 2026, the remaining GPT-4o and GPT-4.1 families announced for January 14, 2027, the affected Realtime and Audio deployments on January 20, GPT-5.5 Cyber Preview on February 1, and GPT-5.1, GPT-5.3 Codex, and GPT-5.4 Nano on April 1. Cached Dashboard, Charts, and forecast estimates re-evaluate at each pricing boundary. [OpenAI shutdown schedule](https://developers.openai.com/api/docs/deprecations.md)

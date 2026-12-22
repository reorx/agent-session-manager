---
created: 2026-11-26
source: https://ai.google.dev/gemini-api/docs/pricing
fetched: 2026-11-26
tags:
  - pricing
  - agy
  - antigravity
  - gemini
---

# Gemini API Standard 单价与 agy 的上下文窗口

`asm` 优先使用已保存且通过校验的目录价格，内置价格兜底，见[动态价格方案](../plans/2026-12-21-dynamic-pricing.md)。

2026-11-26 核对，金额单位 USD／百万 token，只记 Paid Tier 的 Standard 档。ASM 用这些单价估算 Antigravity CLI（agy）调用的 API 等价金额（`pricing::agy_price`），窗口另记（`pricing::agy_window`）。调研全文和原文摘录在 `tmp/2026-11-25-agy-integration/agy-p3-research/pricing.md`。官方页面更新后以页面为准，改单价要提升 `SCHEMA_VERSION`。 [Gemini API 价格](https://ai.google.dev/gemini-api/docs/pricing)

## ASM 登记的单价

| agy 里的名字 | 基础名 | 未缓存输入 | 读缓存 | 输出 | 来源 |
|---|---|---:|---:|---:|---|
| `gemini-4-neon-{low,medium,high,xhigh}` | `gemini-4-neon` | 3.00 | 0.15 | 15.00 | [价格页](https://ai.google.dev/gemini-api/docs/pricing) |
| `gemini-4-hydrogen-*` | `gemini-4-hydrogen` | 1.50 | 0.075 | 7.50 | 同上 |
| `gemini-4-carbon-*` | `gemini-4-carbon` | 4.00 | 0.20 | 20.00 | 同上，2026-12-01 起的价 |
| `gemini-4-argon-*` | `gemini-4-argon` | 4.00 | 0.20 | 20.00 | 同上，2026-12-01 起的价 |
| `gemini-3.8-flash-{low,medium,high}` | `gemini-3.8-flash` | 1.50 | 0.15 | 7.50 | 同上，2027-01-01 起的价 |
| `gemini-3.5-flash-lite` | `gemini-3.5-flash-lite` | 0.30 | 0.03 | 2.50 | 同上 |
| `claude-*`（如 `claude-opus-5-5-high`、`claude-sonnet-4-6-medium`） | `claude-…`，在 Claude 的价格表里的 | Claude 的价 | | | [claude-api-pricing.md](claude-api-pricing.md)，不只 5.5（决定 31） |

- 基础名：只对 agy 的模型名剥掉末尾一个努力档后缀（`-low` / `-medium` / `-high` / `-xhigh` / `-max`）。Codex 的型号名也有以 `-max` 结尾的，所以不全局剥（决定 24）。
- 价格按日期变：Carbon、Argon 在 2026-11-30 以前是 2.00 / 0.10 / 10.00，3.8 Flash 在 2026-12-31 以前是 0.75 / 0.075 / 3.75。ASM 不按日期选价，一律用上表的新价（决定 26，用户 2026-11-26 定），所以这些日期以前的调用估高一倍。
- 没有长 prompt 档：价格页对这几个模型只列一档。`claude-*` 按 Claude 的规则在 100,000 分档，价格变不变看 Claude 表（5.5 里只有 Haiku 5.5 的 prompt 超过 100,000 时整次调用按高档）。
- agy 的日志不记缓存写入，表里不登记写入价。Gemini 4 只支持隐式缓存；3.8 Flash 和 3.5 Flash-Lite 的显式缓存另收按时长的存储费，agy 的日志里没有这项。
- 不计价（`cost_usd` 为空，计入 `unpriced_models`，不算 $0）：
  - `gpt-oss-120b-*`：OpenAI 自己不卖这个型号的 API（[模型页](https://developers.openai.com/api/docs/models/gpt-oss-120b)，[价格页](https://developers.openai.com/api/docs/pricing) 没有它）。Google Cloud 的合作方模型价只有输入、输出，没有读缓存价（[合作方模型价格](https://cloud.google.com/model-garden/partner-models/pricing)），而 agy 的输入分未缓存和读缓存两部分，套不上。
  - `gemini-pro-orchestrator*`、`gemini-4-hydrogen-sonar`、`gemini-4-hydrogen-tiered-*`（剥后缀后是 `…-tiered`，不并入 Hydrogen）：价格页和模型列表里都没有。
  - Claude 的 thinking 型号（名字以 `-thinking` 结尾，剥不掉），基础名不在 Claude 价格表里的 `claude-*`（如 `claude-foo-high`），没有模型的调用，其他名字。

## 上下文窗口

| 基础名 | ASM 用的窗口 | 依据 |
|---|---:|---|
| `gemini-4-neon` | 512,000 | Antigravity 模型页写「Up to 512K」，agy 在 `conversations/*.db` 的 `gen_metadata` 字段 `1.9.10.4` 里记的也是 512000（冻结副本 424 条全是，决定 24）。API 的是 1,048,576 |
| `gemini-3.8-flash` | 256,000 | agy 的 `gen_metadata` 里给 Flash 记的数（冻结副本 29 条全是，决定 29）。API 的输入上限是 1,048,576 |
| `gemini-4-hydrogen` / `-carbon` / `-argon` | 1,048,576 | 各自的模型页（`https://ai.google.dev/gemini-api/docs/models/gemini-4-hydrogen` 等）。Antigravity 里可能另有上限，Ctx 因此可能偏低 |
| `gpt-oss-120b` | 131,072 | OpenAI 模型页，Google Cloud 的 [gpt-oss-120b](https://docs.cloud.google.com/vertex-ai/generative-ai/docs/maas/openai/gpt-oss-120b) 页（global） |
| `claude-…` | Claude 内置表里的（5.5 为 1M，Opus 4.5 为 200,000；表里没有的未知，决定 31） | [claude-api-pricing.md](claude-api-pricing.md)。agy 里 Claude 的窗口没有公开说明 |
| 其他（含 3.5 Flash-Lite） | 未知，Ctx 显示 `—` | |

窗口与价格分开：GPT-OSS 有窗口没有价，3.5 Flash-Lite 有价没有查到窗口。

## 原文摘录

### Gemini API 价格（Paid Tier, per 1M tokens in USD）

| 模型 | Input price | Output price (including thinking tokens) | Context caching price |
|---|---|---|---|
| Gemini 4 Neon | $3.00 | $15.00 | $0.15, Implicit caching only (explicit caching is not supported). |
| Gemini 4 Hydrogen | $1.50 | $7.50 | $0.075, Implicit caching only (explicit caching is not supported). |
| Gemini 4 Carbon | $2.00 through November 30, 2026. $4.00 starting December 1, 2026. | $10.00 through November 30, 2026. $20.00 starting December 1, 2026. | $0.10 through November 30, 2026. $0.20 starting December 1, 2026. Implicit caching only (explicit caching is not supported). |
| Gemini 4 Argon | $2.00 through November 30, 2026. $4.00 starting December 1, 2026. | $10.00 through November 30, 2026. $20.00 starting December 1, 2026. | $0.10 through November 30, 2026. $0.20 starting December 1, 2026. Implicit caching only (explicit caching is not supported). |
| Gemini 3.8 Flash | $0.75 through December 31, 2026. $1.50 starting January 1, 2027. | $3.75 through December 31, 2026. $7.50 starting January 1, 2027. | $0.075 through December 31, 2026. $0.15 starting January 1, 2027. $0.50 / 1,000,000 tokens per hour (storage price) through December 31, 2026. $1.00 / 1,000,000 tokens per hour (storage price) starting January 1, 2027. |
| Gemini 3.5 Flash-Lite | $0.30 (text / image / video / audio) | $2.50 | $0.03, $1.00 / 1,000,000 tokens per hour (storage price) |

### Gemini API 模型页

- Gemini 4 Neon / Hydrogen / Carbon / Argon：**Context window (unified input and output token limit)** 1,048,576；**Max output** 65,536 (default synchronous) / up to 1,048,576 (with long decode)
- Gemini 3.8 Flash：**Input token limit** 1,048,576；**Output token limit** 65,536

### Antigravity

[模型页](https://antigravity.google/docs/models/)，Gemini 4 Neon 一节：

> **Context window**: Up to 512K tokens.

> **Gemini 4 Argon**, **Gemini 3.8 Flash**, **GPT-OSS-120b**, and **Claude 4.6** models are leaving on November 30, 2026.

下架后历史调用仍按上表估价。

### Google Cloud（Gemini 4，Global）

[自家模型价格](https://cloud.google.com/model-garden/pricing)，与 Gemini API 一致：

| Model | Type | Price | Cache read |
|---|---|---|---|
| Gemini 4 Neon | Input / Text output | $3.00 / $15.00 | $0.15 |
| Gemini 4 Hydrogen | Input / Text output | $1.50 / $7.50 | $0.075 |
| Gemini 4 Carbon、Argon（through November 30, 2026） | Input / Text output | $2.00 / $10.00 | $0.10 |
| Gemini 4 Carbon、Argon（Starting December 1, 2026） | Input / Text output | $4.00 / $20.00 | $0.20 |

页脚：「Promotional pricing provided through 50% credits back on net spend on select models within a given period.」Cache write 价「effective January 12, 2027」，agy 用不上。

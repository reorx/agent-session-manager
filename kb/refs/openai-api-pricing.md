---
created: 2026-11-25
source: https://developers.openai.com/api/docs/pricing
fetched: 2026-12-21
tags:
  - pricing
  - codex
  - prompt-caching
---

# OpenAI Standard API 模型单价

`asm` 优先使用已保存且通过校验的目录价格，内置价格兜底，见[动态价格方案](../plans/2026-12-21-dynamic-pricing.md)。

共六个模型，`gpt-6.3-astra` 于 2026-12-21 核对，其余五个于 2026-11-25 核对，金额单位为 USD／百万 token。按模型页面记录短档单价及进入长档的输入阈值。总价格页和模型页更新后以官方显示为准。 [OpenAI API 价格](https://openai.com/api/pricing/) · [开发者价格表](https://developers.openai.com/api/docs/pricing)

| 模型 | 普通输入 | 读缓存 | 写缓存 30 分钟 | 写缓存 12 小时 | 输出 | 长档输入阈值 | 模型价格来源 |
|---|---:|---:|---:|---:|---:|---:|---|
| `gpt-6-astra` | 10 | 1 | 12.50 | 25 | 50 | > 272,000 | [官方模型页](https://developers.openai.com/api/docs/models/gpt-6-astra) |
| `gpt-6.1-sol` | 2 | 0.10 | 2.50 | 5 | 10 | > 272,000 | [官方模型页](https://developers.openai.com/api/docs/models/gpt-6.1-sol) |
| `gpt-6.2-astra` | 8 | 0.40 | 10 | 20 | 40 | > 272,000 | [官方模型页](https://developers.openai.com/api/docs/models/gpt-6.2-astra) |
| `gpt-6.3-astra` | 8 | 0.40 | 10 | 20 | 40 | > 272,000 | [官方模型页](https://developers.openai.com/api/docs/models/gpt-6.3-astra) |
| `gpt-6.2-sol` | 2 | 0.10 | 2.50 | 5 | 10 | > 272,000 | [官方模型页](https://developers.openai.com/api/docs/models/gpt-6.2-sol) |
| `gpt-6.1-terra` | 1 | 0.05 | 1.25 | 2.50 | 5 | > 272,000 | [官方模型页](https://developers.openai.com/api/docs/models/gpt-6.1-terra) |

进入长档后，整次请求的普通输入和缓存读写单价乘 2，输出单价乘 1.5。恰好 272,000 输入 token 使用标准短档。两类写缓存单价分别是同档普通输入的 1.25 倍和 2.5 倍，Responses API 分别返回两个 TTL 的写入计数。 [提示缓存及保留期](https://developers.openai.com/api/docs/guides/prompt-caching/#cache-lifetime)

ASM 用上述 Standard 价格估算 Codex 调用的 API 等价金额。当前 rollout 只保存合并的 `cache_write_input_tokens`，正值缺少 TTL 归属，只估其余有证据的分量。第三方同名模型、未公布的精确型号、没有供应方证据的调用记为价格未知。订阅实付金额和服务档也没有入账证据。

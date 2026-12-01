---
created: 2026-12-01
tags:
  - asm
  - cache
  - cost
  - agent-session-manager
---

# asm cache --sort cost

## 摘要

- **目的**：agent 问「最近一天哪个会话最贵」只能自己手算，因为 `asm cost --since` 按会话最后更新日期筛、给整个会话总价。`asm cache` 本来就按调用时间取范围，所以在它上面加 `--sort cost`。
- **口径**：范围内调用的 API 等价花费，复用 `asm cost` 的逐调用估价（Claude 读 `api_usage.cost_usd`，Codex 用 `codex_call_cost`，agy 用 `agy_call_cost`）。Claude 的 subagent 调用计入父会话；Codex、agy 每行只算自己的调用，和 cache 总览的归属一致（Codex 子线程行已删时，留存的子调用仍归父行，和现有统计一致）。`--model` 过滤调用、花费只算该模型。
- **上榜**：查清 Claude 不会漏。`query_cache` 的会话表由 `api_usage` 的每一行建立（含 subagent），范围内只有 subagent 调用的会话本来就在 `claude.sessions` 里，所以不用补。有行为测试钉住（`subonly`）。
- **不改 schema**：只在查询时多读 `api_usage.cost_usd` 一列，`SCHEMA_VERSION` 不变，用户索引不重建。实测 `-d 1` / `-d 30` 约 230 / 300 ms，与不带排序的基线一致（见下）。
- **输出**：不带 `--sort cost` 的文字和 JSON 与改动前逐字节相同。带时标题 `top sessions by cost:`，每条会话行末尾 `· cost in range $1.23`（无估价 `—`，部分估价 `$1.23*`）；JSON 每条 result 加 `estimated_usd`、`partial`（与 `asm cost --json` 同名），`meta.sort` 为 `"cost"`。

## 改动

- core：`CacheReport.costs`、`ReadDropReport.costs`（`model.rs`，`CostCoverage` 按会话累计）；`index/cache_query.rs` 读 `cost_usd`、agy 逐调用估价；`cost.rs::agy_call_coverage`、`CostCoverage::record` 对外可见。
- `asm`：`bin/asm/cache.rs` 的 `Sort::Cost` 与排名（无估价排最后，其余沿用更新时间降序、再按 ID）；`cache_codex.rs` 的 `CodexStats.cost`；`estimate_text` 与 `asm cost` 共用。
- 规范与文档：`skills/asm/references/cli.md`（先改）、`SKILL.md`、`references/cache-health.md`、`README.md`。
- 测试：`crates/core/tests/cli_cache_cost.rs`（范围决定排名、subagent 计入父会话且可单独上榜、无价排最后与 `*`、`--model`、其他排序输出不变）；`cli_usage_agy.rs::cache_sort_cost_ranks_three_sources_by_what_asm_cost_estimates`（三来源混排；每个来源各行相加等于 `asm cost` 的总额）。

## 验证

证据在 `tmp/2026-12-01-cache-sort-cost/`：`asm-base`（改前的二进制）、`asm-new`、索引副本 `dbA` / `dbB`、`compare.sh` 与 `cmp-result.txt`（15 组命令，文字与 `--json` 共 30 项逐字节相同，比对前去掉 `elapsed_ms` 行；`-d N` 的滚动窗口两次运行之间会移动，所以比对用固定日期，`-d 0` 另测）。真实数据演示在 `demo-d1.txt`、`demo-d7.txt`：`-d 1` 排第一的 Claude 会话 `e71a9eed` 整段都在范围内，范围花费 `$48.06` 与 `asm cost` 的 `$48.06` 一致。

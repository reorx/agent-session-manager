---
created: 2026-11-24
tags:
  - agy
  - antigravity
  - agent-session-manager
  - plan
---

# Antigravity CLI（agy）用量、估价与缓存诊断

## PRD

本期对应[总计划](index.md) P3，依赖[发现与恢复](sessions.md)、[搜索与阅读](conversation-search.md)以及 [Codex P3](../2026-11-23-codex-integration/usage-cache.md) 建立的多来源用量账本、多模型价格表与通用 Usage 模型槽。

### 看一次工作花了多少

会话表与详情 Metadata 展示每条 `agy` 会话可核实的输入总量（未缓存输入 + 缓存读取）、缓存命中（Hit / Hit%）、输出 token、上下文占用率（Ctx）与使用模型；Cost 列与详情 Cost tab 对有公开 API 价格的模型展示 API 等价估价，并支持在已知价格模型间做换模型费用对比。

- **未计价模型**：`agy` 覆盖的预览或内部代号模型若无公开 API 价格，仍完整记录并展示其输入、缓存命中、输出 token 与调用次数；费用位置标注未计价、不编造金额，汇总卡片与状态栏标明未计价调用数，不把未知金额显示为 `$0.00` 免费。
- **上下文占用（Ctx）**：使用最近一次主线模型调用的总输入量除以该模型已知上下文窗口；模型窗口未知时显示 `—` 并保留可读的绝对 token 数。
- **持久化与对账**：用量按每次模型响应持久入账，不受删除原记录、清理 `agy` 目录、收藏或重建索引影响，且重复扫描、续写、桌面与 CLI 并发刷新均不重复计费。若存在父子会话，子会话的用量合并计入父会话汇总且在全量统计（表格合计、Today、Usage）中只计一次。
- **Today 与 Usage 视图**：状态栏与常驻菜单栏的 Today（从本地 04:00 起算）自动纳入 `agy` 估算费用及未计价提示；Usage 视图支持在 Source 中筛选 `Antigravity` 或混看三来源，柱状图按实际出现的模型堆叠展示，点选费用最高会话在右侧抽屉打开，点抽屉标题或 `↗` 下钻回会话表并正确定位（原件已删但账本留存的会话仍可查用量并给出原件缺失提示）。

### 读懂缓存表现

在详情 Metadata、回合卡以及缓存检查视图中，展示 `agy` 会话可核实的每次调用输入量、缓存读取量与命中率。

- 对同一会话中连续的两次模型调用，当本次缓存读取量较上一次下降达到重建判定阈值时，标出缓存读取骤降的回合与少读量；若相邻两次调用明确切换了模型，将「换模型」作为可验证观察标出；其余缺乏请求级证据（例如缓存写入明细、请求设置变化或服务端 TTL）的情况标明原因未知，不从时间差做无依据猜测。
- 混合来源的缓存统计明确区分 Claude 的完整重建归因与 Codex / `agy` 的可诊断覆盖范围，零次与无数据分开展示。

### 验收标准

- **U1** 使用可手算的样例（含未缓存输入 + 缓存读取、混合已计价与未计价模型、跨 04:00 边界、父子会话与换模型），核对会话表、Metadata、Cost tab、Today、Usage 视图与缓存诊断的数字逐项一致。
- **U2** 删除 `agy` 原记录、重建索引、收藏快照后，历史用量与费用保留且只计一次；有未计价调用时清晰标明未计价范围，不误报为免费。
- **U3** 缓存命中率在所有入口口径一致；发生缓存读取骤降时能定位到对应回合，明确换模型时标出观察，缺少因果证据时如实显示未知。
- **U4** 在 Usage 视图切换 Source 到 `Antigravity` 及 All 时，指标卡、图表、模型/项目/会话榜单、抽屉预览与下钻回会话表均行为准确；原件已删的记录在 Usage 中仍可查看用量。

## Tech Design

### 现状

- `crates/core/src/codex/ledger_usage.sql`、`crates/core/src/codex/ledger.rs`、`crates/core/src/codex/usage.rs`、`crates/core/src/index/codex_usage.rs` 已经建立了分源用量账本（`usage-ledger-codex.sqlite` v2：`responses`、`owners`、`usage_hourly`）、父子会话归属（`sessions.usage_owner`）、索引副本表（`codex_calls`）及与 Claude v1 账本的隔离机制。
- `crates/core/src/pricing.rs` 提供模型标准化、单价表、上下文窗口和 `price_tokens`；Codex P3 正在将其扩展为多来源模型计价（含各模型独立的长 prompt 阈值、可空价格与通用 Usage 模型槽）。
- `crates/core/src/usage.rs` 与 `crates/app/src/{usage_view,usage_chart,usage_drawer,drilldown,cost_tab,resident}.rs` 负责 04:00 用量日聚合、Today 状态栏/菜单栏、多来源 Usage 视图与下钻抽屉。
- `crates/core/src/index/cache_query.rs` 聚合索引里的缓存调用与重建/骤降统计。

### 方案

复用 Codex P3 确立的分源账本、父子归属、估价与缓存观察架构，针对 `agy` 本机实测数据特点设计如下：

#### 1. 用量证据、口径与去重

实测本机 30 份 `transcript_full.jsonl` 共 357 条 `PLANNER_RESPONSE` 记录，逐条核对连续调用的 token 递推关系（如会话 `2354043a`：`20,378 + 3,829 = 24,207 ≈ 24,208`；`24,208 + 47,215 = 71,423 ≈ 71,424`；连续 15 步均相差 1 token）：

- **token 语义（关键事实，与 Codex 相反、与 Claude 相同）**：
  - `input_tokens` = **未缓存输入 token**（不含 `cache_read_tokens`）；
  - `cache_read_tokens` = **缓存读取 token**；
  - 单次调用总输入 = `input_tokens + cache_read_tokens`；
  - `output_tokens` = 输出 token（不单独拆分思考 token）；
  - `cache_write` = `None`（`agy` 日志未记录缓存写入明细，不强行填进 Claude 的 5m/1h 桶）。
- **唯一键与去重**：每条 `PLANNER_RESPONSE` 以 `(conversation_id, step_index)` 唯一标识一次模型响应，时间戳取 `created_at`（RFC 3339 转 unix ms）。实测每条对话内 `step_index` 严格唯一递增；重扫、增量追加、收藏快照重读或桌面/CLI 并发写入统一按 `(conversation_id, step_index)` upsert，绝不重复入账。
- **增量读取**：在 P2 的 `index/agy_transcript.rs` 同一次增量扫描中顺带提取新追加的 `PLANNER_RESPONSE` 用量记录（不二次读盘！），写入 `agy_calls` 与 `AgyLedger`；当原 `transcript_full.jsonl` 已删、索引重建时，从 `usage-ledger-agy.sqlite` 回填 `agy_calls`（与 `index/codex_usage.rs` 的 `restore` 路径一致）。
- **父子会话归属**：根据 `conversation_summaries.parent_conversation_id` 与 `conversation_parents` 解析根父会话（查环、防孤儿），写入 `owners` 表与 `sessions.usage_owner`。子会话行保留自身 token 供详情查看并标明已计入父会话，父会话行汇总含子会话的用量；表格合计、Today 与 Usage 按唯一 `owner_id` 聚合一次，不重复计算。

#### 2. 模型标准化、估价与上下文窗口

`agy models` 实测可用模型分为三类：
1. **带推理档位后缀的 Claude 模型**：`claude-opus-5-5-{low,medium,high}`、`claude-sonnet-5-5-{low,medium,high}`；
2. **Gemini 4 / 3.8 与编排器模型**：`gemini-4-neon-{low,medium,high,xhigh}`、`gemini-4-carbon-*`、`gemini-4-argon-*`、`gemini-4-hydrogen-*`、`gemini-3.8-flash-{low,medium,high}`、`gemini-pro-orchestrator*`；
3. **开源/其他模型**：`gpt-oss-120b-medium`。

处理规则：
- **模型标准化（`pricing::normalize` 扩展）**：对 `agy` 模型剥离末尾努力级别后缀（`-low` / `-medium` / `-high` / `-xhigh` / `-max`）用于分组展示与匹配基础模型（保留原始模型名在明细与 Metadata 中），使 `claude-opus-5-5-high` 直接命中现有 `claude-opus-5-5` 价格与窗口。
- **价格表**：仅登记实施时能在官方公开价格页核实的模型单价（带来源链接与核实日期）；对于无公开 API 价格的预览/内部代号模型（如 `gemini-4-neon` 等），`pricing::price` 返回 `None`，计入 `unpriced_models` 与 `unpriced_responses`，状态栏 / Today / Usage / Cost 均明确标明未计价调用数，绝不显示为 `$0.00`。
- **上下文窗口（Ctx）独立于价格**：`pricing::builtin_window` 与价格解耦——即便某模型没有公开价格，只要已知其公开上下文窗口（如 Claude 5.5 的 1M、已确认窗口的 Gemini 模型），仍可计算 `Ctx = (last_input_tokens + last_cache_read_tokens) / window`；窗口未确认时返回 `None`，表格显示 `—` 而 Metadata 仍展示末次/峰值绝对 token 数。
- **Cost tab 换模型对比**：对已知价格的 `agy` 模型和仅含 `input` / `cache_read` / `output` 的分组正常支持换模型估算；若存在无法映射的 bucket 或无公开价目标，按 Codex P3 的部分估价规则明示覆盖范围。

#### 3. 缓存诊断

与 Codex P3 的「可验证观察」模型保持同一套语义：
- 按 `step_index` 顺序遍历同一主会话（不含子会话）的 `agy_calls`；
- 每次调用记录总输入 `input + cache_read`、缓存读取 `cache_read` 与所属回合号 `turn`；
- 当相邻两次主线调用满足 `prev_cache_read >= curr_cache_read + 10_000`（复用 `10_000` 阈值，实测本机 `7e6e6741` step 83 即存在 `226,598 → 211,500` 的真实骤降）时，记为一次「缓存读取骤降」：
  - 若 `normalize(prev_model) != normalize(curr_model)`，标出明确观察 `model_switch`；
  - 否则标为 `unknown`（不从时间间隔猜测 TTL，因为 `agy` 日志不记录缓存 TTL 与服务端失效原因）；
- 回合卡与 `asm cache` 均标明来源与诊断能力边界：Claude 完整重建归因，Codex / `agy` 仅展示可核实的缓存读取量、命中率与骤降观察，零次骤降与无调用分开呈现。

### 数据变动

- `crates/core/src/agy/ledger_usage.sql`（`usage-ledger-agy.sqlite` 从 v1 迁移到 v2，沿用 `PRAGMA user_version` 事务内迁移，绝不删表重建）：
  - `responses (conversation_id TEXT NOT NULL, step_index INTEGER NOT NULL, ts INTEGER NOT NULL, model TEXT, input INTEGER NOT NULL, cache_read INTEGER NOT NULL, output INTEGER NOT NULL, seen_at INTEGER NOT NULL, PRIMARY KEY (conversation_id, step_index)) WITHOUT ROWID`
  - `owners (conversation_id TEXT PRIMARY KEY, owner_id TEXT NOT NULL, parent_id TEXT) WITHOUT ROWID` + `INDEX owners_by_owner(owner_id)`
  - `usage_hourly (owner_id TEXT NOT NULL, hour INTEGER NOT NULL, model TEXT NOT NULL, sub INTEGER NOT NULL, responses INTEGER NOT NULL, input INTEGER NOT NULL, cache_read INTEGER NOT NULL, output INTEGER NOT NULL, PRIMARY KEY (owner_id, hour, model, sub)) WITHOUT ROWID`
- `crates/core/src/index/schema.sql` 与 `db.rs`：
  - 新增 `agy_calls (session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, step_index INTEGER NOT NULL, turn INTEGER, ts INTEGER NOT NULL, model TEXT, input INTEGER NOT NULL, cache_read INTEGER NOT NULL, output INTEGER NOT NULL, PRIMARY KEY (session_id, step_index)) WITHOUT ROWID`；
  - 提升 `SCHEMA_VERSION`；
  - `Db::refresh_agy_usage` 成为唯一写入 `agy` 行 `sessions` token / cost / `context_tokens` / `context_peak` / `context_model` / `unpriced_models` / `session_model_usage` 的入口（与 `refresh_session_usage` / `refresh_codex_usage` 相同不变量）。
- `crates/core/src/ledger.rs` 与 `usage.rs`：
  - `UsageData` / `SessionUsage` 合并读入 Claude、Codex、`agy` 三个账本的小时汇总与会话元数据（依赖 Codex P3 建立的多来源 `SessionUsage` 结构）；
  - 事务顺序与 Codex P3 一致：先提交 `AgyLedger`，再提交可重建索引；遇锁返回 busy 跳过，损坏则隔离为 `usage-ledger-agy.corrupt-<ts>.sqlite` 并从索引回填。

### 逻辑变动

- 新增 `crates/core/src/agy/usage.rs`：解析 `PLANNER_RESPONSE` 用量记录、计算缓存读取骤降观察列表（供详情回合卡与索引共用）。
- 扩展 `crates/core/src/agy/ledger.rs`：实现 v1 → v2 迁移、`record_usage`（写入 `responses`、`owners` 并同事务重算受影响 `owner_id` 的 `usage_hourly`）、全量/增量读取为 `SessionUsage`。
- 新增 `crates/core/src/index/agy_usage.rs`：写入 `agy_calls`、解析父子 `usage_owner`、调 `Db::refresh_agy_usage` 与 `AgyLedger::record_usage`、在原件缺失或索引重建时从 `AgyLedger` 恢复调用。
- `crates/core/src/pricing.rs` 与 `cost.rs`：支持 `agy` 模型努力级别后缀标准化、已知公开价模型登记与独立窗口查找。
- `crates/core/src/index/cache_query.rs`：将 `agy_calls` 纳入 `Db::query_cache` 汇总，按来源区分完整重建与读取骤降覆盖数。
- `crates/app/src/{store,usage_view,usage_chart,usage_drawer,drilldown,cost_tab,turn_cards,detail,resident}.rs`：
  - `store.rs` 在 `Loaded` 与扫描后合并下发 `AgyLedger` 的 `Usage` 事件；
  - Usage 视图 Source 下拉启用 `Antigravity`，图表模型槽动态展示 `agy` 实际模型，抽屉与 `↗` 下钻携带 `SessionId::agy(...)` 正确跳转；
  - 详情回合卡渲染 `agy` 缓存读取骤降提示。

### 实施步骤

- [x] 核实当前 `agy` 模型列表（Claude 5.5、Gemini 4 / 3.8、GPT-OSS 120B）的公开 API 定价与上下文窗口，把可核实项写入 `pricing.rs`（附出处与核实日期），无公开价项保持返回 `None`。实施时：价格按日期变的模型（Carbon / Argon 2026-12-01 起、3.8 Flash 2027-01-01 起翻倍）只登记新价，之前的调用估高；Neon 窗口 512,000、3.8 Flash 256,000，取 agy 自己记的上限，不用 API 窗口（`kb/refs/gemini-api-pricing.md`）。
- [x] 先写 U1–U3 行为测试：手算未缓存 + 缓存读混合样本、已计价与未计价模型混用、跨 04:00 边界、父子会话去重、连续扫描/续写去重、删原件重建索引恢复、缓存读取骤降 ≥ 10k（换模型 vs 未知原因）。
- [x] 实现 `agy/ledger_usage.sql`（v1 → v2 迁移）、`agy/usage.rs`、`index/agy_usage.rs` 与 `Db::refresh_agy_usage`，并与 `index/agy_transcript.rs` 串接（单次读盘同时提取对话与用量）。
- [x] 接入 `index/cache_query.rs`、`usage.rs` 及桌面端 Usage / Today / 菜单栏 / Cost tab / 抽屉下钻 / 回合卡骤降显示。
- [x] 用独立 Python 只读脚本对冻结的本机 `transcript_full.jsonl` 全量核对每条会话的总输入、缓存命中、输出、模型分布及骤降点，并在隔离账本上完成 Usage 视图与抽屉截图验收（U1–U4）。

### 测试与验证

- **U1**：手算样例单元测试 + 集成测试，验证 `SessionSummary`、Metadata、Cost tab、`UsageData::totals`（04:00 边界）、Usage 视图与 `Db::query_cache` 数值逐项一致。
- **U2**：v1 → v2 账本升级测试；删除 `agy` 目录并 `Db::clear_all` 重建后，验证历史用量与费用保留且不重复；确认 Claude v1 账本与 Codex 账本完全不受影响。
- **U3**：冻结真实数据上用独立脚本对账 30 条对话、357 次调用，核对 `7e6e6741` step 83 骤降点；验证既有 Claude 缓存基准无变化。
- **U4**：`keyboard_tests.rs` 与逻辑测试覆盖 Source=`Antigravity` / All 切换、抽屉打开、抽屉标题与 `↗` 下钻、原件已删的账本行提示；隔离环境跑截图验收。

### 风险与待定

- 本机 30 条样本中只有 2 个模型出现（`gemini-4-neon-high` 313 次、`gemini-3.8-flash-low` 28 次、1 次 `model: null`），且暂未观测到 `agy` 里的 Claude 模型或子会话真实样本；需在 fixture 中补齐，并确认 `model: null` 时降级为未知模型但不丢弃 token。
- 本机 `agy` 样本暂无 `cache_write_tokens` 字段；若未来新版 `agy` 增加该字段，需按字段级兼容接入并区分其计价口径，再提升 `SCHEMA_VERSION`。
- `agy` 预览/内部模型若日后公布正式 API 价格，更新 `pricing.rs` 并提升 `SCHEMA_VERSION` 即可自动重算（账本按原始 token 存，Usage / Today 即时反映新价）。

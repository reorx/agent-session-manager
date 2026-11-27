---
created: 2026-11-24
tags:
  - agy
  - antigravity
  - agent-session-manager
  - plan
---

# Antigravity CLI（agy）本机会话接入

## PRD

### 使用场景与目标

开发者日常在 Claude Code、Codex 与 Antigravity CLI（`agy`）之间切换工作，经常只记得在哪个项目里解决过某个问题或说过某句话，却记不得当时用的是哪一个客户端。打开 ASM，按项目、时间和原话搜索，应能找到对应的 `agy` 对话、跳到命中回合、复制正确的恢复命令，并在会话表、详情、Today 和 Usage 视图中核对这次工作的 token、缓存命中与估算费用；在 Claude、Codex 或 `agy` 中让 agent 调用 `asm` 也能完成同一套查找、阅读和诊断。完成标准对齐 [Claude 已上线的产品功能](../../docs/product-prd.md) 以及 [Codex 接入计划](../2026-11-23-codex-integration/index.md)。

### 来源与项目

- 会话表与 Usage 视图默认同时展示所有已接入的来源，用户可在工具栏的 Source 下拉中选择 All、Claude、Codex 或 **Antigravity**（重启后保留）。
- 会话行、详情面板和命令行输出都能清晰辨认 Antigravity 来源：界面行徽章显示 **AGY**，命令行筛选参数使用 `--provider agy`。
- 来源与项目、Kind、模型过滤各自独立。同一工作目录下的 Claude、Codex 与 Antigravity 会话归并到同一个项目入口；隐藏项目对三种来源一起生效。
- 本机只安装了部分客户端或某个来源目录缺失时，其余来源照常工作，不报错阻塞。

### 功能对照与分期

本计划建立在 [Codex 接入计划](../2026-11-23-codex-integration/index.md) P0–P4 交付的多来源身份、项目归并、分源账本、通用 Usage 模型槽与多来源 CLI 底座之上，按四个可独立交付和验收的阶段推进：

| 阶段 | 对齐的工作流 | 独立验收成果 |
|---|---|---|
| P1 [发现与恢复](sessions.md) | 表格、预览、Source / Kind / 项目 / 时间过滤、排序、元数据、自动扫描与会话操作 | `agy` 与 Claude / Codex 同项目混排，来源可辨，可恢复行给出正确 `agy` 恢复命令 |
| P2 [搜索与阅读](conversation-search.md) | 全文与正则搜索、命中导航、回合卡、思考与工具步骤、导出 TXT 与收藏快照 | 从一句原话定位到 `agy` 对话回合；导出一致；原件清理后仍能搜索、阅读和导出收藏快照 |
| P3 [用量与缓存](usage-cache.md) | 用量列、上下文占比、Cost、Today、Usage 视图、抽屉下钻与缓存诊断 | 同一批 `agy` 调用在详情、Today、Usage 与缓存检查中可对账，删原件与重建索引后历史用量不丢不重 |
| P4 [CLI 与整体验收](cli-parity.md) | agent 命令、skill、来源筛选、自动排除当前 `agy` 会话、三来源混合数据与性能回归 | 从 Claude、Codex、`agy` 任一客户端都能跨三种来源完成查找、阅读与用量/缓存核对 |

### 数据边界与不做的事

有本机记录才展示其内容。`agy` 会话被清理后若只剩输入历史或 ASM 之前保存过的元数据，仍保留可见行与已入账用量，并保留之前见过的项目与标题；缺失正文、模型、上下文窗口、公开价格或缓存失效原因时，在对应位置如实说明可用信息与限制，不把未知金额显示为免费，也不把猜测当成事实。API 等价估价与账户订阅实付分开。

不在范围内：

- Antigravity IDE / Antigravity 2.0 客户端的数据接入（仅覆盖 Antigravity CLI `agy` 的本机数据；本机目前没有 IDE / 2.0 样本，后续有需要再另行规划）。
- 远程或云端会话的内容同步、启动新会话，以及 Claude M5 尚未交付的功能（实时文件监听、子会话缩进展开、设置页、终端内直接拉起恢复）。
- 为没有公开 API 价格的预览或内部代号模型编造单价。
- 为本机日志未记录的维度（例如缓存写入明细、请求级 TTL 或系统配置变化原因）做推断性归因。

### 整体验收

- [x] 在包含 Claude、Codex、`agy` 的三来源混合数据上，桌面端和 `asm` CLI 都能找出同一项目、同一原话的三条会话，正确区分来源、跳转命中位置并给出各自可用的恢复命令。
- [x] 普通、运行中、带自定义 agent、带子会话、无正文日志、仅历史、仅收藏及含未计价模型的 `agy` 会话按各期规格验收，可用信息始终可读，缺失部分有明确提示。
- [x] 三种来源的 token、缓存命中与估算费用可分开核对，混合汇总可解释且标明未计价覆盖范围；重扫、续写、收藏、重建索引与删除原件均不丢账也不重复计费。
- [x] 既有 Claude 与 Codex 的数据、操作、命令行兼容性及桌面响应速度在接入后无新增可复现回退。（2026-11-27 P4 验收：Claude 最大会话首帧多 11–21 ms 未定位，仍远低于目标，已接受；见 `kb/sessions/2026-11-27-agy-p4-verify.md`）

## Tech Design

### 本机依据与代码现状

2026-11-24 使用只读连接与只读脚本核查本机 Antigravity CLI 1.5.16（`~/.gemini/antigravity-cli/`）的存储结构（数量为采样时的本机观测值）：

| 载体 | 本机实测 |
|---|---|
| 状态库 `conversation_summaries.db`（WAL 模式） | `conversation_summaries` 表 37 行（`status` 有 `CASCADE_RUN_STATUS_IDLE` 36、`CASCADE_RUN_STATUS_RUNNING` 1；`agent_name` 有空、`chat`、`chatonly`、`mcponly`；含 `workspace_uris`、`title`、`preview`、`step_count`、`last_modified_time`、`last_user_input_time`、`parent_conversation_id`、`nesting_depth`、`raw_summary`）；另有 `conversation_parents` 表（当前 0 行）和 `conversations_fts` 虚表 |
| 完整对话日志 `brain/<id>/.system_generated/logs/transcript_full.jsonl` | 30 个目录有此文件（与精简版 `transcript.jsonl` 严格 1:1 共存，总计 5.48 MB，最大 1.22 MB，`truncated_fields` 为 0）；其余 7 个无日志的目录中 6 个为 `step_count = 0` 空会话、1 个为仅含 2 步的早期记录。共 5 种记录类型：`USER_INPUT`（40）、`PLANNER_RESPONSE`（357）、`GENERIC`（813，含 `DONE`/`ERROR`/`RUNNING` 与 `media`）、`SYSTEM_MESSAGE`（100）、`ERROR_MESSAGE`（4） |
| 用量字段（位于 `PLANNER_RESPONSE`） | 每条含 `step_index`、`created_at`、`model`、`input_tokens`、`cache_read_tokens`、`output_tokens`。连续调用递推校验（`prev_cache_read + prev_input ≈ next_cache_read`）证实 **`input_tokens` 为未缓存输入**、`cache_read_tokens` 为缓存读取，总输入为两者之和。本机共 357 次调用（`gemini-4-neon-high` 313、`gemini-3.8-flash-low` 28、`null` 1），观测到 1 次 ≥ 10k 的真实缓存读取骤降 |
| 工具调用配对 | 357 次 `PLANNER_RESPONSE` 中 355 次的 `tool_calls` 数量与紧随其后的 `GENERIC` 数量严格 1:1 对应；仅 2 次尾步未完成/运行中少 1 条。`edit_file` 与 `write_file` 参数含 `Path` 字段 |
| 会话库 `conversations/<id>.db` | 37 个文件（共 64.88 MB），与 `conversation_summaries.db` 严格 1:1；内部为 protobuf blob（`steps`、`gen_metadata`、`trajectory_metadata_blob` 等） |
| 侧文件与环境 | `history.jsonl` 21 行（含 `display`、`timestamp`、`workspace`，部分带 `conversationId`，3 行 `type: "slash_command"`）；`annotations/<id>.pbtxt` 16 个（`title:"..."`）；子进程环境变量提供 `ANTIGRAVITY_CONVERSATION_ID` 与 `ANTIGRAVITY_APP_DATA_DIR`；`agy` 原生发现工作区 `.agents/skills/*/SKILL.md` |

可复核的只读查询如下：

```sql
-- 在 ~/.gemini/antigravity-cli/conversation_summaries.db 只读执行
SELECT conversation_id, title, step_count, status, agent_name, parent_conversation_id, workspace_uris
FROM conversation_summaries;
SELECT conversation_id, parent_id FROM conversation_parents;
```

代码现状方面：Codex P0–P2 已完成（`Provider`、`SessionId`、项目真实路径归并、`Locator`、`index-multi.sqlite`、`Source` 过滤与分源收藏），Codex P3（`usage-ledger-codex.sqlite` v2、`codex_calls`、`sessions.usage_owner` 与多模型 Usage 改造）已在仓库推进中。本计划直接复用这套多来源底座，不再引入 P0 级别的结构性重构。

### 跨期决定

| 约定 | 理由与被否决的备选 |
|---|---|
| 身份为 `(Provider::Agy, native_id)`，行键 `agy:<conversation_id>` | 与 `codex:<thread_id>` 保持对称，避免污染既有 Claude 裸 ID 的账本与 `state.json`；对外展示和 `agy --resume` 均取原始 UUID。 |
| 每种事实只取一种主载体 | 会话列表与元数据取 `conversation_summaries.db`（缺失时降级扫 `brain/`），对话正文与逐次响应用量统一取 `transcript_full.jsonl`（单次增量读盘同时产出消息与用量），被清理后的输入历史取 `history.jsonl`。被否决的做法是解析 `conversations/<id>.db` 的私有 protobuf：格式未公开且易随版本变动，而 `transcript_full.jsonl` 是纯 JSONL、字段清晰且覆盖全部正常对话。 |
| 沿用 `messages.address = 'offset'` 与 mmap 正则扫描 | 与 Codex 的 SQLite 历史库不同，`transcript_full.jsonl` 是按行追加的明文 JSONL，直接复用 `byte_offset` 寻址、FTS5 索引与 `search/prefilter.rs` + `mmap` 并行正则扫描，结构更简单且 Tools 范围搜索远快于 SQLite 溢出页扫描。 |
| 独立持久账本 `usage-ledger-agy.sqlite` | 延续 Codex 方案，不触碰 Claude v1 的 `usage-ledger.sqlite`（保障旧版 1.0 共存无损）。P1 建 v1 存会话元数据（保被删会话的项目与标题），P3 迁移至 v2 存 `responses` / `owners` / `usage_hourly`。 |
| 只读读取 `agy` 状态库、不改客户端文件 | 采用与 Codex 相同的只读连接与 `immutable=1` 回退规则；遇到锁或目录不可达时只报告 `agy` 状态并保留既有索引行，不阻塞 Claude / Codex 扫描。 |
| 价格与上下文窗口解耦 | `agy` 覆盖 Claude 5.5、Gemini 4 / 3.8 预览版与 GPT-OSS。剥离努力级别后缀后，有公开 API 价的模型照常估价，无公开价的模型保留 token / 命中率与已知上下文窗口、费用标未计价，不编造单价。 |
| 沿用现有三条工作线程 | `asm-store` 独占可重建索引与账本写事务，`asm-search` 独立只读连接 + mmap 正则扫描，`asm-reader` 按 `ReadLane` / `seq` 直读 `transcript_full.jsonl` 或快照，UI 线程只消费预格式化视图模型。 |

### 实施顺序与文档

本计划在 [Codex 接入计划](../2026-11-23-codex-integration/index.md) P3、P4 合并落地之后依次实施：

- [x] [P1 发现与恢复](sessions.md)（2026-11-25，`kb/sessions/2026-11-25-agy-p1-*.md`）：新增 `Provider::Agy`、`AgyDir`、`agy_sessions`、`usage-ledger-agy.sqlite` v1、Source `Antigravity` / 徽章 `AGY`、Metadata 与 `agy --resume`。同步新增 `kb/docs/agy-session-data-format.md`（参照 `kb/docs/codex-session-data-format.md`）。
- [x] [P2 搜索与阅读](conversation-search.md)（2026-11-26，`kb/sessions/2026-11-2*-agy-p2-*.md`）：接入 `transcript_full.jsonl` 解析、增量消息索引、正则扫描（读进内存，不 mmap：agy 是否只追加没核实）、回合卡、TXT 导出与 `favorites/agy/<id>/` 自包含快照。更新搜索与导出说明。
- [x] [P3 用量与缓存](usage-cache.md)（2026-11-26，`kb/sessions/2026-11-26-agy-p3-*.md`）：`usage-ledger-agy.sqlite` 迁至 v2、接入 `agy_calls` 与父子归属、扩展模型标准化/价格/窗口、打通 Today / Usage / 抽屉下钻与缓存读取骤降观察。更新费用与缓存口径文档。
- [x] [P4 CLI 与整体验收](cli-parity.md)：先改 `skills/asm/references/cli.md`，再扩展 `asm`（`--agy-dir`、`--provider agy`、`ANTIGRAVITY_CONVERSATION_ID` 排除、直接路径阅读）、更新 `skills/asm/` 与 `README.md`，完成三来源混合数据与性能回归验收。每期完成后更新 `kb/docs/product-prd.md` 与 `AGENTS.md`。

### 跨期风险与待定

- `agy` 仍处于高频迭代期，`conversation_summaries.db`、`transcript_full.jsonl` 的记录类型和字段可能随版本演进；解析层须全部采用字段级容错降级，并像 Codex 一样在扫描报告中保留降级与不可读计数。
- 本机样本规模目前较小（37 条会话、5.48 MB 日志），缺少真实子会话（`parent_conversation_id != ''`）、`agy` 经 Claude 模型调用及大规模日志（数百 MB）样本；各期行为须靠可控 fixture 完整覆盖，性能需在合成大语料与未来增长后的真实语料上复测。
- `agy --resume` 的实际目录行为、`ANTIGRAVITY_APP_DATA_DIR` 覆盖生效与否，以及是否依赖 `conversations/<id>.db`，须在 P1 开工第一步用隔离目录实证，如与假设不符先更新 P1 PRD 再编码。
- 私有真实样本只在本机冻结副本上对账，不提交进仓库；提交进版本库的 fixture 全部由脚本生成并带可手算预期值。

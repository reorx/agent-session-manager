---
created: 2026-11-23
tags:
  - codex
  - agent-session-manager
  - plan
---

# Codex 本机会话接入

## PRD

### 使用场景与目标

开发者记得在哪个项目解决过问题，却记不得当时用的是 Claude Code 还是 Codex。打开 ASM，按项目和原话搜索，应能找到那次对话、跳到相应回合、复制正确的恢复命令，再查看这次工作的用量。通过桌面或让 agent 使用 `asm` 都能完成。完成标准取自 [Claude 已上线的产品功能](../../docs/product-prd.md)。

### 来源与项目

会话表和 Usage 默认展示两种来源，可单选 Claude 或 Codex。来源与项目、Kind、模型各自独立；同一工作目录下两种来源的会话可一起查。会话详情和命令行结果能辨认来源。支持当前 Codex 客户端写下的本机记录，包括被压缩和已归档的记录；某来源缺失时，另一种仍可用。

### 功能对照与分期

| 阶段 | 对齐的工作流 | 独立验收成果 |
|---|---|---|
| P0 [来源身份与项目键](provider-identity.md) | 不新增功能，为双来源准备会话身份、项目归并和存储 | 只有 Claude 数据时，界面、命令行、费用与速度和改动前一致 |
| P1 [发现与恢复](sessions.md) | 表格、预览、过滤、排序、元数据、自动扫描和会话操作 | 同项目混排，来源可辨，可恢复的行给出正确命令 |
| P2 [搜索与阅读](conversation-search.md) | 全文与正则、命中导航、回合、工具、导出和收藏 | 从一句原话定位到回合；原件清理后仍能读快照 |
| P3 [用量与缓存](usage-cache.md) | 用量列、上下文、Cost、Today、Usage、缓存诊断及下钻 | 同一批调用在各视图可对账，删除原件后账本仍在 |
| P4 [CLI 与整体验收](cli-parity.md) | agent 命令、skill、来源选择、混合数据与性能 | 从两个客户端都能完成查找、阅读和核对用量 |

### 数据边界

有本地记录才展示其内容。会话被客户端删除后只剩输入历史时，显示可读的历史，并保留 ASM 之前见过的项目、标题和用量；缺正文、模型、窗口、价格或缓存原因时，在对应位置说明可用信息。API 等价估价与账户订阅实付分开。范围限于本机记录的发现、阅读、分析、收藏与恢复命令。

不在范围内：

- 旧版 Codex 的记录格式（没有会话历史库、没有逐响应用量记录的版本）。本机没有这类样本；遇到时显示能读到的元数据并说明内容不可读，另行规划。
- 云端独有会话同步、启动新会话及 Claude M5 尚未交付的功能。

### 整体验收

- [ ] 一份混合数据上，桌面和 CLI 能找出同项目同一原话的两条会话，正确区分来源、跳转目标和恢复命令。
- [ ] 普通、压缩、归档、仅历史、仅收藏、子会话和缺用量的案例分别按各期规格验收；可用信息始终可读。
- [ ] 两种来源的 token 与费用能分开核对，混合汇总可解释；重扫、续写、压缩、归档、收藏、重建和删除原件均不会重复计费。
- [ ] 既有 Claude 数据、操作、命令行兼容性及桌面响应速度在 P0 结束时回归一次，P4 再回归一次。

## Tech Design

### 本机依据与代码现状

2026-11-23 用只读连接交叉核对 Codex CLI 0.171.0 的状态库、历史库和记录文件，统计只取结构与计数。数量只是观测样本。

| 载体 | 实测 |
|---|---|
| 状态库 `state_5.sqlite` 的 `threads` | 687 条线程，全部 `history_mode = paginated`，无归档；`thread_spawn_edges` 22 条 |
| 历史库 `thread_history_1.sqlite` | 687 条线程全部有 `thread_turns` 和 `thread_items`；194 个明文 rollout 的 `thread_history_projection_state.next_rollout_byte_offset` 都等于文件大小，投影没有滞后。条目 JSON 共 486 MB，其中命令输出 449 MB |
| rollout 文件 | 194 个明文 `rollout-*.jsonl`（1.5 GB），490 个压缩的 `rollout-*.jsonl.zst`（750 MB），3 条线程两者都没有。本机快照里 `threads.rollout_path` 都写 `.jsonl` 路径，压缩后的文件是它加 `.zst` 后缀；但归档压缩线程、回填、取消归档之后它可以以 `.jsonl.zst` 结尾（隔离目录实测，`kb/sessions/2026-11-23-cdx-p1-probe.md` a、d）。分界是创建日期：7 天没用的被压缩。Codex 自己能读压缩文件 |
| 用量 | 194 个明文文件共 31,314 条 `token_usage_record`、31,463 条 `event_msg.token_count`；抽查的压缩文件里同样有逐响应记录。`response_id` 全局无重复；4 个 fork 文件带 `history_base`，累计计数继承父线程 |
| `history.jsonl` | 1009 个 `session_id`，其中 386 个已不在状态库（推测是被 `codex delete` 删掉的线程，未逐条证实）；只有 `session_id/text/ts`，没有工作目录 |

压缩和删除来自本机的定时清理 `mac-dev-cleanup` 的 codex 步骤（7 天不用压缩，30 天不用执行 `codex delete --force`），不是 Codex 的默认行为，但 Codex 自己也带压缩功能，所以压缩文件是必须支持的载体。删除一步 2026-11-23 起暂停，2026-11-25 真实数据入账、待删线程逐响应核对通过后恢复（`tmp/2026-11-23-codex-integration/cdx-p3-cleanup-restore/summary.md`）。此批没有已归档线程，须另用隔离目录实证。可复核的只读查询如下：

```sql
-- 在 Codex 状态库运行；由宿主检查 rollout_path 与 rollout_path || '.zst' 是否存在。
SELECT id, rollout_path, history_mode, archived, source, originator, thread_source FROM threads;
SELECT parent_thread_id, child_thread_id FROM thread_spawn_edges;
-- 在 Codex 历史库运行。
SELECT DISTINCT thread_id FROM thread_turns;
SELECT thread_id, next_rollout_byte_offset FROM thread_history_projection_state;
```

[原始设计](../2026-09-08-agent-session-manager-prd.md)预留了来源扩展位，当前实现中 `projects.agent` 仍是项目级默认值，`sessions.id` 是裸 ID，文件发现、详情读取、正则扫描、收藏和 resume 都直接使用 Claude 类型。计划把来源放到会话身份及读写边界。两种来源继续共用同一个表格、搜索协议、应用索引和 Usage 视图；只在真实格式有差异的读取、计价与动作能力上分发。

### 跨期决定

| 约定 | 理由和兼容处理 |
|---|---|
| 身份为 (provider, native_id) | 在 core 传递类型化身份。现有索引、应用状态及 Claude 账本可继续用原有 Claude 行键，Codex 新键使用保留前缀 `codex:<thread-id>`。对外 ID 为原样，另带来源。所有 SQL 外键、FTS 结果、收藏、搜索候选、Active、选中与抽屉都携带同一身份；只有操作外部客户端时取原始 ID。 |
| 每种事实只取一种载体 | Codex 的会话列表和元数据取状态库，对话正文取历史库，逐响应用量取 rollout（明文或压缩）。被否决的做法是让历史库、rollout 的完成事件和 `response_item` 三种表示互相对齐去重：本机 687 条线程都在历史库里且投影无滞后，对齐解决的是没有观测到的问题。某个载体读不到时才降级到下一个，降级后的行说明少了什么。 |
| 内容定位独立于身份 | 一条线程可同时有历史库条目、rollout、收藏、自带输入历史。每个消费者询问定位器能否读对话、导出、定位原件或恢复，避免在各入口重复按「有没有文件」猜。可读性与可恢复性分别验收。 |
| 改可重建索引，保留持久账本 | 升级 `SCHEMA_VERSION`、`SESSION_COLUMNS`、`row_to_session`，解析结果变化同步升版本。默认双源 app/CLI 索引各自使用新文件名（拟 `index-multi.sqlite`、`index-cli-multi.sqlite`），与已安装的 1.0 交错启动时不会互拆。沿用同一父目录的 state、收藏配置和 Claude 账本；首次建新索引前按现有 salvage 逻辑从旧索引只读抢救尚未入账的 Claude 用量，原件已删也能留住。显式 ASM_DB / --db 仍指指定文件，原地重建前按旧 schema 做 salvage。旧的 `index.sqlite`、`index-cli.sqlite` 在开发期间保留（已安装的版本还在用），随双来源版本发布时由新版在首次建好新索引后删除。Codex 持久账本的隔离方式见 [P3](usage-cache.md)。 |
| 读 Codex 的库不改它的内容 | 只开只读连接、只跑短事务。历史库是 WAL 模式，Codex 空闲时没有 `-shm` / `-wal`；这时只读连接会在 Codex 目录里创建这两个文件，关闭后留下（实测，标准 SQLite 3.50）。接受这个副作用，Codex 下次打开会照常使用它们。目录不可写时先试普通只读连接（已有可读的 `-wal` / `-shm` 时它能工作）；它失败且没有 `-wal` 文件时才改用 `immutable=1`；有 `-wal` 又打不开，就报告该来源不可读（`kb/sessions/2026-11-23-cdx-p1-probe.md` 规则清单）。 |
| 保留原有工作线程 | store 负责写索引，search 用独立的只读连接，reader 读选中会话并用 ReadLane/seq 淘汰过时请求。来源库的只读连接在线程内创建，查询窗口尽量短；UI 线程只接收已整理的结果。对话正文、工具输出和聚合均按需读取，首屏先显示既有索引。 |
| 各阶段可单独交付 | P0 只做重构，行为不变；P1 交付列表、元数据与恢复，尚未接入的动作按能力显示；P2 做对话及收藏并为 P4 留出 core 接口；P3 做用量可信度与持久化；P4 完成对外 CLI、skill 与整体验收。各期先写数据行为测试，再改实现。涉及已公开 CLI 契约时当期先改规范，P4 汇总验证。 |

### 实施顺序与文档

- [x] [P0 来源身份与项目键](provider-identity.md)。只在 Claude 数据上引入来源身份、项目真实路径键、新索引文件名和按来源隔离的账本批次；用现有测试、`make parity` 和真实索引前后对比把关。同步 `kb/docs/app-architecture.md`。
- [x] [P1 发现与恢复](sessions.md)。完成 Codex 根配置、扫描与 UI 表格；补双来源数据说明。
- [x] [P2 搜索与阅读](conversation-search.md)。接通历史库对话及自包含收藏。更新搜索和导出说明、GPUI 验收入口。
- [x] [P3 用量与缓存](usage-cache.md)。按响应对账，通过新旧账本共存验证。更新费用、缓存与 Usage 口径。入账验证通过后恢复 `mac-dev-cleanup` 的 codex 删除（`kb/next-up.md`）。
- [ ] [P4 CLI 与整体验收](cli-parity.md)。更新 CLI 规范、skill 和 README，按矩阵核对双来源结果与 Claude 回归。每期通过后更新产品状态表与 AGENTS.md。

### 风险与验收边界

- Codex 本机存储是随版本变化的客户端格式。读取前查库文件名、表列与记录类型；不认识的结构只影响用到它的那种事实，并报告该来源的覆盖。保留每条线程的正文、用量各来自哪种载体的诊断计数。
- 对话只依赖历史库这一张投影。Codex 改掉它时，正文暂时不可读，列表和用量不受影响；到时再决定是否加 rollout 正文解析。
- 用量证据只在 rollout 里，线程被 `codex delete` 后就没有了。P3 之前被删的线程，用量无法补回。
- 私有样本仅用于本机核对。行为 fixture 自行生成，提交结构和可手算的预期值。对账在冻结的副本上完成，SQLite 使用在线备份取得含 WAL 的一致内容，采样期间变化的线程另行列出。
- 各期以单独可复现的用户操作验收。没有逐调用记录、公开价格、缓存原因或可恢复依据时，展示实际可验证的内容；这些数据缺口不会提升为虚假的数字或可点击动作。

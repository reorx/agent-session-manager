---
created: 2026-11-24
tags:
  - agy
  - antigravity
  - agent-session-manager
  - plan
---

# 发现、辨认与恢复 Antigravity CLI（agy）会话

## PRD

本期对应[总计划](index.md) P1，前置依赖 [Codex 接入计划](../2026-11-23-codex-integration/index.md) 已完成的多来源身份、项目归并、Source 过滤与分源持久元数据底座。

### 用户如何找到会话

打开应用即可在同一张会话表中看到本机 Claude、Codex 与 Antigravity（`agy`）会话。用户可通过工具栏的 Source 下拉切换 All / Claude / Codex / **Antigravity**（重启后保留），并与项目、时间、Kind、模型、收藏和空会话开关组合筛选，照常按列排序、切换 Preview 模式及隐藏项目。

- 来源回答「哪个客户端产生」，行内以 **AGY** 徽章与 Kind 分开展示；Kind 回答「怎么发起或还剩什么记录」（如普通 CLI、子会话、仅历史等），无法判定时归为未知或通用类型。
- 同一工作目录下的 Claude、Codex、`agy` 会话共享同一个项目入口；目录已删除时保留记录中的路径，同名不同路径不强行合并；完全未知路径归入未知项目。
- 没有真实用户输入的空会话（例如刚创建尚未发消息的会话）默认受 View 菜单「显示空会话」开关控制，与 Claude / Codex 口径一致。
- 本机未安装 `agy` 或数据目录不存在时，应用安静跳过，其余来源正常展示；数据目录暂不可读或被占用时，保留已有索引行并在状态提示中指出受影响来源。

### 行、元数据与操作

用户在表格中可直接辨认每条 `agy` 会话的项目、标题（优先取用户或客户端已命名标题，否则回退首条用户输入）、Preview、开始与最近活动时间、Prompts 数、大小、来源徽章、运行状态与 Kind。未到 P3 前，费用与 token 等用量列显示 `—`。

- **详情 Metadata**：呈现可得的项目、工作目录、分支（若可读）、原始会话 ID、起止时间、步数/Prompts、大小、模型、Kind、自定义 agent 名称、父子会话关系、运行状态、恢复命令（不可恢复时灰字写原因），以及首末输入与末条回复预览。
- **被清理后的会话**：ASM 扫描过的 `agy` 会话从客户端状态库中消失后，保留为已删除的仅历史行，继续显示持久库记下的项目、标题与时间，`history.jsonl` 里有其后续提示时补上输入；ASM 从没见过且 `history.jsonl` 里有可关联记录的同样建为仅历史行（无工作区路径时归入未知项目），两处都没有的不建行。
- **操作入口**：表格右键菜单、详情标题栏按钮与快捷键（`⌘C` / `⇧⌘C`）提供与 Claude / Codex 一致的一组动作：
  - 复制原始 ID；
  - 复制恢复命令：单个工作区且目录存在时格式为 `cd '<工作目录>' && agy --resume <原始 ID>`（路径含空格或单引号时正确转义），工作目录缺失或多工作区时省略 `cd` 直接给 `agy --resume <原始 ID>`；`agy` 没有换数据目录的环境变量（`ANTIGRAVITY_APP_DATA_DIR` 仅是注入给子进程的输出），数据目录不是默认 `~/.gemini/antigravity-cli`、缺少 `conversations/<id>.db`、ID 非 UUID 或仅历史/已删除时置灰并给出原因（否则 `agy --resume` 会静默新开一个会话）；
  - 在 Finder 中定位该会话的本地记录文件（仅在存在可读的独立会话记录文件或收藏副本时可用，不把全局共用数据库冒充单条会话文件）；
  - 打开项目目录（目录不存在时置灰并说明原因）。
- **增量刷新**：启动、手动刷新、后台定时自动扫描与重建索引均产出一致的行；正在进行的 `agy` 会话追加新消息时，更新时间与摘要自动更新，且不抢走用户当前选中行。

### 验收标准

- **S1** 同一项目下的 Claude、Codex、`agy` 会话混排展示，可在 Source 下拉中单选 `Antigravity` 且重启后保持；隐藏项目对三种来源一致生效。
- **S2** 普通会话、正在运行的会话、带自定义 agent 的会话、空会话（0 步）、无正文日志的会话、仅历史会话、工作目录已删除的会话，以及仅安装部分客户端的场景均可正常展示且互不影响。
- **S3** 对可恢复的 `agy` 行复制出的恢复命令（含带空格和单引号的路径）在终端执行能正确回到对应会话；不可恢复行（非默认数据目录、缺 `conversations/<id>.db`、仅历史/已删除、非 UUID）按钮置灰并明确说明原因；缺工作目录或多工作区时不带 `cd`；Finder 与打开项目按实际文件/目录存在性准确启用或置灰。
- **S4** 冷启动、热启动、手动扫描、后台增量扫描和重建索引产出一致的 `agy` 会话列表；新增或更新记录不打断当前选中与滚动位置。
- **S5** 已被 ASM 扫描过的 `agy` 会话在客户端被清理后（无论在 `history.jsonl` 里有无后续提示，含只发过首条提示的会话），均转为已删除的仅历史行并保留原先的项目与标题，重建索引后依然保留；从没见过且 `history.jsonl` 里也没有的不出现。

## Tech Design

### 现状

- `crates/core/src/model.rs`：`Provider` 目前只有 `Claude`、`Codex`；`SessionId` 对 Codex 使用 `codex:<native>` 行键，Claude 保持裸 ID；`Locator` 根据 `provider`、`carrier`、`file`、`codex` 决定 `Reader`、`ExportSource`、`reveal_path` 和 `Resumable`；`SessionSummary` 携带 `codex: Option<CodexThread>`。
- `crates/core/src/index/schema.sql` 与 `crates/core/src/index/db.rs`：`sessions.provider` 有 `CHECK (provider IN ('claude', 'codex'))`；Codex 的扩展事实存在 `codex_threads`，版本由 `CODEX_VERSION` 防止双扫描交错覆盖，`Db::clear_all` 保留 `codex_threads` 以便重建期间 Codex 不可读时不清空旧行。
- `crates/core/src/index/indexer.rs`：`Indexer` 在 `scan_streaming` 写事务前调用 `super::codex::prepare`，事务内调用 `super::codex::write`，`check_roots` 按来源记录数据目录根。
- `crates/core/src/codex/ledger.rs` 与 `ledger.sql`：`usage-ledger-codex.sqlite` v1 保存被删除线程的元数据（项目、标题、时间、facts），用 `meta.observed` 单调递增计数协调多进程写入。
- `crates/core/src/session.rs`：`resume_command` 处理 Claude，`codex_resume_command` 处理 Codex；`SessionKind::of` 决定 Kind。
- `crates/app/src/{model,settings,actions,toolbar,table,detail,store,main}.rs`：`Source` 枚举目前有 `All` / `Claude` / `Codex`；`actions::check` 分发 Claude 与 Codex；`SessionRow` 预格式化表格与 Metadata 显示。

### 方案

新增 `crates/core/src/agy/` 模块和 `crates/core/src/index/agy.rs`，与 Codex P1 对称实现发现、元数据提取、降级和持久元数据保存：

| 本机载体 | 采用的事实 | 不可读/缺失时 |
|---|---|---|
| `conversation_summaries.db`（表 `conversation_summaries`、`conversation_parents`） | 会话列表的主来源：`conversation_id`、`title`、`preview`、`step_count`、`last_modified_time`、`last_user_input_time`、`last_user_input_step_index`、`workspace_uris`（JSON 数组，百分号编码的 `file://` URI，解码后首项为 `cwd` / `project_path`，多项时按字母序）、`status`（照记录显示 `CASCADE_RUN_STATUS_IDLE` / `CASCADE_RUN_STATUS_RUNNING` 等，不探测 `presence/*.lock`；被强杀后可能残留 `RUNNING`）、`source`、`project_id`、`agent_name`、`parent_conversation_id`、`nesting_depth`、`killed`、`not_fully_idle`、`group_id`、`app_data_dir`、`battle_id`、`winning_conversation_id`、`raw_summary`（提取创建时间 `7`、分支 `9.4`、子 agent 角色 `17.8.2`） | 降级为扫描 `brain/<id>/.system_generated/logs/transcript_full.jsonl`（存在则建行，从持久库或 `history.jsonl` 补齐；`cache/conversation_metadata.json` 字段更少且滞后，不读） |
| `annotations/<id>.pbtxt` | 标题补充（解析 `title:"..."`），当 `conversation_summaries.title` 为空时兜底 | 忽略，回退 `preview` 或首条用户输入 |
| `brain/<id>/.system_generated/logs/transcript_full.jsonl`（备选 `transcript.jsonl`） | 确认正文文件存在性、文件大小（`file_size`）与 mtime，供定位器回答可读/可定位/可导出；正文解析在 P2 | 标记 `transcript_path = None`，行照常展示，说明正文不可读 |
| `conversations/<id>.db` | 仅探测文件存在性（确认 `agy --resume` 本地会话状态仍在），不把内部 protobuf 库当成正文主来源 | 标记 `has_conv_db = false`，置灰恢复并说明原因 |
| `history.jsonl`（`display`、`timestamp`（毫秒）、`workspace`（普通路径）、可选 `conversationId`、可选 `type`） | 会话的首条提示没有 `conversationId`，带 ID 的行是后续提示；过滤掉 `type == "slash_command"` 和无 `conversationId` 的行。从状态库消失的会话：凡在 `usage-ledger-agy.sqlite` 或 `history.jsonl` 中出现的均建为已删除的仅历史行，项目/标题/时间优先取持久库、`history.jsonl` 补输入 | 不补输入；持久库里见过的已删会话仍保留 |

关键决定：

- **行键前缀 `agy:<conversation_id>`**：与 `codex:<thread_id>` 一致，扩充 `SessionId::is_claude_native` 排除 `agy:` 前缀；对外 ID 始终用原始 UUID。
- **根目录解析顺序**：显式参数（`--agy-dir`）> `ASM_AGY_DIR` > `ANTIGRAVITY_APP_DATA_DIR` > `~/.gemini/antigravity-cli`（封装为 `agy::paths::AgyDir`）。`ANTIGRAVITY_APP_DATA_DIR` 仅是 `agy` 注入给子进程的输出变量，不能作为 `agy` 的输入；`is_default()` 规范化比较当前根与 `~/.gemini/antigravity-cli`，用于判断恢复命令是否可用。
- **只读连接 `conversation_summaries.db`**：复用与 Codex 相同的只读连接策略（先普通只读模式，失败且不是锁、目录不可写、无 `-wal` 且无待回滚 `-journal` 时才回退 `immutable=1`，有 `-wal` 时绝不用 `immutable=1`；不可读则报 `AgyState::Degraded` / `Locked`，绝不修改客户端数据，也不阻塞 Claude / Codex 扫描）。目录可写时只读打开会新建 `-shm` / `-wal`，是 SQLite 的已知且接受的副作用。
- **`raw_summary` 采用轻量无依赖 protobuf wire 读取**：字段 `7`（秒 + 纳秒）作为 `started_at`，字段 `9.4`（`17.1.4` 是副本）作为 `git_branch`（字段 `9` 重复即多工作区时返回 `None`），字段 `17.8.2` 作为可选的 `agent_role`（供 Metadata 展示）。解析失败或结构变化时静默返回 `None`，不引入额外重依赖，也不让整行失败。
- **Kind 映射**：仅历史/已删除行 → `SessionKind::History`；`parent_conversation_id` 非空或 `nesting_depth > 0` → `SessionKind::Subagent`（不依赖实测为空的 `conversation_parents`）；其余 `agy` CLI 会话 → `SessionKind::Cli`（`agent_name` 与 `agent_role` 作为 Metadata 字段展示，不强造新 Kind 污染过滤器）。
- **可恢复性判定（`session::agy_resume_command`）**：
  - 条件：非仅历史/已删除、本机存在 `conversations/<id>.db`、原始 ID 是合法 UUID、且数据根目录是默认的 `~/.gemini/antigravity-cli`（规范化后相等）。必须拦截缺失 `conversations/<id>.db` 与非默认目录，因为 `agy --resume` 对找不到的 ID 不报错而是静默新开一个会话。
  - 命令：单工作区且 `cwd` 存在时给 `cd '<cwd>' && agy --resume <id>`（复用 `shell_quote`），`cwd` 缺失或多工作区（`workspace_uris` ≥ 2，按字母序排列无法确定启动目录）时省略 `cd` 直接给 `agy --resume <id>`。
  - 无法恢复时返回 `ResumeBlocker`：`Deleted`、`NoRecord`（说明 `conversations/<id>.db` 缺失且 `agy` 会静默新开会话）、`NotAThreadId`、`NotDefaultRoot`（说明不在默认数据目录，原因按 `Provider` 生成，不用 `NoDirectory` / `DirectoryGone`）。
- **Finder 定位文件**：收藏行指向快照目录（P2），普通行优先指向 `brain/<id>/.system_generated/logs/transcript_full.jsonl`，其次 `transcript.jsonl`，绝不指向全局共享的 `conversation_summaries.db`。
- **标题、时间与计数**：标题优先级 `conversation_summaries.title` > `annotations/<id>.pbtxt` > `preview` 首行 > 首条真实用户输入（P2 更新）。`last_modified_time` / `last_user_input_time` 格式为 `YYYY-MM-DD HH:MM:SS.ffffff+00:00`（UTC），`0001-01-01` 零值视为无，`updated_at` 依次回退 `last_user_input_time`、`raw_summary` 字段 `7`、`brain/<id>` 的 mtime。`step_count` 不当 Prompts 数（实测与 transcript 行数不一致，单存 `AgySession::step_count`）；P1 起 `user_msg_count` 取 `transcript_full.jsonl`（备选 `transcript.jsonl`）中 `type == "USER_INPUT"` 的行数（只解 `type` 字段，按大小 + `mtime_ns` 增量缓存），无 transcript 时退回 `history.jsonl` 计数并在持久库保留上次的数（决定 15；P2 改为与回合规则同一套解析得出）；空会话（无输入且 `step_count == 0`）受 `show_empty` 控制。

### 数据变动

- `crates/core/src/model.rs`：
  - `Provider` 新增 `Agy`（`as_str() => "agy"`，`parse("agy") => Some(Provider::Agy)`）。
  - `SessionId` 新增 `AGY_PREFIX = "agy:"`、`SessionId::agy(...)`，更新 `from_row_key`、`native`、`is_claude_native`。
  - 新增 `AgySession` 结构体（JSON 存于 `agy_sessions` 表）：`snapshot: Option<SnapshotRef>`、`status: Option<String>`、`agent_name: Option<String>`、`project_id: Option<String>`、`parent_id: Option<String>`、`nesting_depth: u32`、`group_id: Option<String>`、`killed: bool`、`not_fully_idle: bool`、`step_count: u32`、`has_conv_db: bool`、`transcript_path: Option<PathBuf>`、`input_history: bool`、`facts_from: AgySource`（`SummaryDb` / `Transcript` / `Ledger` / `History`）、`resume_blocker: Option<ResumeBlocker>`。
  - `SessionSummary` 新增 `#[serde(default)] pub agy: Option<AgySession>` 与 `SessionSummary::agy(...)` 构造器；`Locator` 携带 `agy: Option<&'a AgySession>`，P1 中 `Reader` 对 `Provider::Agy` 暂返回 `Unsupported`（P2 切为 `Reader::AgyTranscript`），`Unreadable` 文案按来源区分。
- `crates/core/src/index/schema.sql` 与 `db.rs`：
  - `sessions.provider` 约束改为 `CHECK (provider IN ('claude', 'codex', 'agy'))`。
  - 新增表 `agy_sessions (session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE, fingerprint TEXT NOT NULL, data TEXT NOT NULL, transcript_path TEXT, transcript_size INTEGER, transcript_mtime_ns INTEGER, transcript_prompts INTEGER) WITHOUT ROWID`。
  - `meta` 新增 `AGY_VERSION = "agy_version"` 与 `AGY_ROOT_BEFORE_REBUILD = "agy_root_before_rebuild"`；提升 `SCHEMA_VERSION`（在 Codex P3/P4 之后的版本号上递增）。
  - `Db` 新增 `agy_ledger: RefCell<AgyLedgerSlot>`（同 `codex_ledger` 延迟打开模式）。
- 新增 `crates/core/src/agy/ledger.sql`（独立持久库 `usage-ledger-agy.sqlite`，位于索引同目录，`PRAGMA user_version = 1`）：
  - `conversations (source_root TEXT NOT NULL, id TEXT NOT NULL, project_path TEXT, cwd TEXT, title TEXT, first_prompt TEXT NOT NULL DEFAULT '', started_at INTEGER, updated_at INTEGER NOT NULL DEFAULT 0, model TEXT, git_branch TEXT, user_msg_count INTEGER NOT NULL DEFAULT 0, facts TEXT NOT NULL, facts_from TEXT NOT NULL, seen_at INTEGER NOT NULL, PRIMARY KEY (source_root, id)) WITHOUT ROWID`
  - `meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)`（含 `observed` 单调计数）。
- `crates/app/src/model.rs` 与 `settings.rs`：
  - `Source` 新增 `Agy`（`label() => "Antigravity"`，serde 序列化 `"Agy"`，旧 `state.json` 不受影响）。
  - `SessionRow` 承载 `agy: Option<Arc<SessionSummary>>`（或通用 `provider_meta`），表格徽章对 `Provider::Agy` 渲染 `AGY`。

### 逻辑变动

- 新增 `crates/core/src/agy/`：
  - `mod.rs`、`paths.rs`（`AgyDir`、默认路径、transcript/conv_db/annotation/history 定位）、`store.rs`（只读查 `conversation_summaries.db` 与 `conversation_parents`、URI 解码与 `raw_summary` 分支提取）、`side.rs`（读 `history.jsonl` 与 `annotations/*.pbtxt`）、`ledger.rs`（`AgyLedger` v1 读写与 `observed` 乐观并发）。
- 新增 `crates/core/src/index/agy.rs`：`prepare`（指纹比对、增量规划、降级扫 `brain/`、读取 `AgyLedger` 补被删会话元数据）与 `write`（写 `sessions` + `agy_sessions`、按 `AGY_VERSION` 防覆盖、记录到 `AgyLedger`），产出 `AgyScanReport`。
- `crates/core/src/index/indexer.rs`：`Indexer` 新增 `agy: Option<AgyDir>`、`agy_favorites: Option<PathBuf>` 及 `with_agy` / `with_agy_favorites`；`ScanReport` 新增 `agy: Option<AgyScanReport>`；`check_roots` 记录 `agy_root`。
- `crates/core/src/claude/paths.rs`：新增 `agy_ledger_path(db_path)` 返回同目录 `usage-ledger-agy.sqlite`。
- `crates/core/src/session.rs`：新增 `agy_resume_command`；更新 `SessionKind::of` 处理 `s.agy`；更新 `ResumeBlocker::reason` 支持按 `Provider` 生成来源名称。
- `crates/app/src/{store,actions,model,table,toolbar,detail,main}.rs`：
  - `store.rs` 初始化 `AgyDir::from_env()` 传给 `Indexer`；
  - `actions.rs` 新增 `available_agy` 并在 `actions::check` 按 `Provider::Agy` 分发；
  - `toolbar.rs` / `table.rs` / `detail.rs`：Source 下拉加入 `Antigravity`，行徽章渲染 `AGY`，Metadata tab 展示 `agy` 专属字段（Status、Agent、Parent、Steps 等），用量列在 P3 前显示 `—`。

### 实施步骤

- [ ] 在隔离目录实测验证 `agy --resume <id>` 的精确前置条件（删除 `conversations/<id>.db`、删除 `brain/<id>`、使用自定义 `ANTIGRAVITY_APP_DATA_DIR`、路径含空格与单引号），固化 `agy_resume_command` 与 `ResumeBlocker` 规则。
- [ ] 扩展 core fixture 生成器，构造含 `conversation_summaries.db`、`conversation_parents`、`annotations/*.pbtxt`、`history.jsonl`、`brain/`、`conversations/*.db` 的测试目录，覆盖普通、运行中、带 `agent_name`、0 步空会话、无 transcript、仅历史、已删后从账本恢复、同名不同路径、与 Claude/Codex 同原始 ID 碰撞、库锁住与库缺失降级场景，先写失败测试（S1–S5）。
- [ ] 实现 `crates/core/src/agy/{paths,store,side,ledger}.rs`、`index/agy.rs` 与 `Provider::Agy`、`SessionId::agy`、`AgySession`、`schema.sql` 变动，打通 `Indexer` 扫描与 `AgyLedger` v1。
- [ ] 接入 `crates/app` 的 `Source::Agy`、`AGY` 徽章、Metadata 展示、`actions::available_agy` 与 `store.rs`；补齐 `keyboard_tests.rs` 覆盖右键/快捷键/Source 持久化。
- [ ] 在本机 `~/.gemini/antigravity-cli` 的只读冻结副本上运行对账测试（逐条核对 `conversation_summaries.db` 与索引行）并完成桌面端截图验收（隔离 `ASM_DB` / `ASM_STATE`）。

### 测试与验证

- **S1**：单元 + 集成测试验证同工作目录三来源归并同一 `project_key`、`Source::Agy` 过滤与 `state.json` 往返、隐藏项目对三来源生效。
- **S2**：fixture 测试覆盖 7 种 `agy` 会话形态与缺失 `agy` 根目录的安静跳过、库锁/不可读降级不破坏 Claude/Codex。
- **S3**：`session::agy_resume_command` 与 `actions::available_agy` 单元测试（空格、单引号、自定义根、缺目录、缺 `conversations/<id>.db`、仅历史）；隔离目录实机验证恢复命令。
- **S4**：两次连续扫描（无变化 0 重写）、WAL 追加更新、双扫描交错（`AGY_VERSION` 与 `observed`）、`Db::clear_all` 重建后行集合一致。
- **S5**：端到端测试「扫描 → 从 `conversation_summaries.db` 删除会话但保留 `history.jsonl` → 再扫描 → 重建索引」，断言行转为 `History` 且保留原项目与标题。

### 风险与待定

- `conversation_summaries.db` 中 `raw_summary` 的 protobuf 字段号无公开 schema，仅作为 `git_branch` 的尽力提取，字段变更时静默降级为 `None`；实施前先在本机多条样本核对字段号。
- `agy --resume` 是否支持指定工作目录参数或必须前置 `cd '<cwd>' &&`，以及 `ANTIGRAVITY_APP_DATA_DIR` 是否被 `agy` 二进制识别，需在第一步隔离目录实测确认。
- `history.jsonl` 中旧行或斜杠命令没有 `conversationId`，不参与构造仅历史行；若未来 `agy` 改变 `history.jsonl` 字段名，需字段级降级。

---
created: 2026-11-24
tags:
  - agy
  - antigravity
  - agent-session-manager
  - plan
---

# 搜索、阅读、导出与收藏 Antigravity CLI（agy）对话

## PRD

本期对应[总计划](index.md) P2，依赖 [发现与恢复](sessions.md)。

### 找到原话并阅读上下文

沿用会话表中的文本搜索、正则搜索、Scope（User / Assistant / Tools）、大小写和标签过滤。搜索结果呈现命中数与高亮片段，选中会话后详情自动停在第一个命中位置；按 `n` / `⇧n` 或 `⌘G` / `⇧⌘G` 可在用户原话、回复、思考内容与工具输入输出之间逐个跳转（以当前搜索模式支持的范围为准）。

- **回合卡阅读**：与 Claude / Codex 共用同一套回合卡界面。每条真实用户输入开启一个编号回合（`TURN n`），自动剥离客户端附加在用户输入外层的系统元数据包装，只展示用户实际说的话；每回合按顺序呈现思考内容、中间过程文字、工具调用（含参数摘要、耗时/状态、输入与完整或截断后的输出、报错高亮、图片等媒体附件提示）与最终回复。
- **特殊事件**：非用户发起的系统通知与后台任务/子代理消息显示为不编号的 AUTO 卡；API 报错以错误框呈现；运行中尚未完成的步骤或回合保留当前可见内容并标出运行中状态；代码块与行内代码、长文本折叠、鼠标拖选复制及 `[` / `]` 按回合跳转与 Claude / Codex 一致。
- **降级展示**：
  - 仅有元数据但缺少本地对话日志的会话（例如尚未写入正文或只剩无法直接阅读的内部状态），在详情 Conversation 区域清晰说明正文不可读，不报错崩溃；
  - 仅剩输入历史的会话，显示来自历史记录的 prompt 卡片，不参与正文搜索，与现有 History 会话体验一致。

### 导出与收藏

- **导出 TXT**：详情标题栏、右键菜单与 CLI 共用同一套精简导出逻辑，导出顺序与回合卡阅读顺序一致，仅保留用户输入、最终回复与工具调用统计，不包含思考与工具输出原文，也不包含中间进度文本。
- **收藏与自包含快照**：`agy` 会话支持 `⌘D`、星标按钮与右键菜单收藏和取消收藏。收藏时把该会话的元数据与完整对话日志（以及 P3 用量所需原始记录）保存为独立自包含快照；原 `agy` 记录被清理后，收藏行仍可被全文和正则搜索、打开完整对话、跳转命中并导出 TXT；迁移收藏目录、取消最后一份副本时的二次确认以及移至废纸篓与现有来源保持一致。不同来源即便出现相同原始 ID，收藏与取消收藏也只作用于选中来源。

### 验收标准

- **R1** 对包含多轮用户输入、思考、并行工具调用、工具报错、系统消息、图片附件与最终回复的 `agy` 会话，表格的 Prompts、首末预览、详情回合卡、搜索命中跳转与导出 TXT 指向同一份一致的对话内容。
- **R2** 中英文关键词、正则、大小写、Tools 范围及多次同名工具调用的命中都能在详情内高亮并正确跳转；用户消息不再露出外层元数据标签；无对话日志与仅历史会话均按降级规则清晰展示。
- **R3** 收藏 `agy` 会话、迁移收藏目录、删除客户端原始记录、重启应用后，仍可搜索、打开详情并导出；取消最后一份副本弹出确认框；与 Claude / Codex 发生原始 ID 碰撞时互不串扰。
- **R4** 接入 `agy` 对话与搜索后，Claude-only 与既有 Codex 的搜索和详情打开耗时无明显回退；实测并记录 `agy` 文本搜索、正则搜索（含/不含 Tools）与最大样本首帧耗时。

## Tech Design

### 现状

- `crates/core/src/claude/conversation.rs`、`crates/core/src/codex/conversation.rs` 分别输出共享的 `model::Conversation`（`Turn` / `Step` / `Reply` / `TurnStatus` / `Attachment`）；`crates/core/src/transcript.rs::read_transcript` 与 `ExportSource` 驱动 TXT 导出。
- `crates/core/src/index/schema.sql`：`messages` 表支持 `address IN ('offset', 'item')`，`messages_fts` 为 trigram FTS5，`messages_ai` / `messages_ad` 触发器自动维护 FTS；`sessions` 的 `user_msg_count`、`first_prompt`、`last_prompt`、`last_message`、`tool_counts`、`files_touched` 在扫描正文时写入。
- `crates/core/src/search/regex.rs`：`scan_targets` 并行扫描 `ScanTarget::Claude`（mmap + 字节预过滤）与 `ScanTarget::Codex`（通过 `search/codex.rs` 查索引或历史库）；`crates/app/src/search.rs` 定义了 `LABELS` 与 `SearchOptions`；`crates/app/src/store.rs` 的 `asm-reader` 线程按 `ReadLane` 与 `seq` 读对话并构建 `ConversationView`。
- `crates/core/src/favorites.rs` 与 `crates/core/src/codex/snapshot.rs`：收藏目录分 `favorites/claude/` 与 `favorites/codex/<thread-id>/`，均采用 staging + 原子发布、`migrate_with_commit` 统一迁移、取消收藏移至废纸篓。

### 方案

`agy` 每条有正文的对话都有一份独立的明文 JSONL 文件：`brain/<id>/.system_generated/logs/transcript_full.jsonl`（全量未截断；仅在其缺失时回退读 `transcript.jsonl`）。这比 Codex 的 SQLite + zstd rollout 更轻，因此采用「单读取器 + 增量字节偏移索引 + mmap 正则扫描 + 自包含快照目录」方案：

#### 1. `transcript_full.jsonl` 解释规则（单一真相，索引 / 阅读 / 导出 / 扫描共用）

实测本机 30 份完整日志（共 5.48 MB，最大 1.22 MB，357 次 `PLANNER_RESPONSE`，5 种记录类型）：

| 记录 `type` | 可读字段 | 映射到 `Conversation` / `messages` |
|---|---|---|
| `USER_INPUT` | `step_index`、`created_at`、`content`、`source` | 剥离 `<USER_REQUEST>…</USER_REQUEST>` 外层标签并丢弃尾随 `<ADDITIONAL_METADATA>`、`<USER_SETTINGS_CHANGE>` 等系统包装；若无标签则按原文清理。每条记录（包括剥离后为空的输入，与 Claude / Codex 的回合口径一致）开启一个编号回合（`TURN n`），进 `messages` 为 `role = 'user', kind = 'prompt'` |
| `PLANNER_RESPONSE` | `step_index`、`created_at`、`model`、`thinking`、`content`、`tool_calls`（`[{name, args}]`）、`status` | 若有 `thinking`：生成 thinking 步骤，进 `messages` 为 `role = 'assistant', kind = 'thinking'`；若有 `content` 且后面还有工具调用：作为中间进展文本（`Step`），若为回合末尾回复：作为 `Reply`，两者均进 `messages` 为 `role = 'assistant', kind = 'reply'`；`tool_calls` 与紧随的 `GENERIC` 配对成工具调用步骤（见下文） |
| `GENERIC` | `step_index`、`created_at`、`content`、`error`、`media`（`[{mime_type, uri}]`）、`status`（`DONE`/`ERROR`/`RUNNING`） | 按顺序与前一条 `PLANNER_RESPONSE.tool_calls` 一一配对为工具输出；`status == "ERROR"` 或 `error` 非空标为错误步骤；`status == "RUNNING"` 标为进行中；`media` 渲染为图片/媒体附件标签。若出现孤立的 `GENERIC`（无前置 `tool_call`），降级为通用工具步骤不丢弃。工具输入/输出不进 `messages`，只在正则 Tools 模式与详情读取 |
| `SYSTEM_MESSAGE` | `step_index`、`created_at`、`content` | 剥离标准前缀 `The following is a <SYSTEM_MESSAGE>…` 与外层标签；若出现在两回合之间或首条 `USER_INPUT` 之前，生成不编号 AUTO 卡；若出现在回合执行中途（如工作流提醒），作为步骤提示保留，不增加用户回合数；进 `messages` 为 `role = 'user', kind = 'other'` |
| `ERROR_MESSAGE` | `step_index`、`created_at`、`error` | 标在当前回合末尾的 API 错误框（回合状态置为错误）；若不在回合内则生成错误 AUTO 卡 |
| 其他未知 `type` | `step_index`、`created_at`、`content` | 降级保留类型名与可读文本，不让整份对话解析失败 |

- **工具调用配对与 `files_touched`**：本机 357 次 `PLANNER_RESPONSE` 中 355 次与后续 `GENERIC` 精确 1:1 对齐，仅 2 次为中断或正在执行中的尾步（工具调用数 > 已返回的 `GENERIC` 数）。按顺序配对，多余未返回的 `tool_calls` 标记为未完成/运行中；中间穿插的 `SYSTEM_MESSAGE` / `ERROR_MESSAGE` 跳过不打断配对。`files_touched` 只从成功的 `edit_file`（`args.Path`）和 `write_file`（`args.Path`）中提取，不从 `run_command` 文本猜路径；工具参数摘要针对 `read_file`（Path + 行范围）、`edit_file` / `write_file`（Path）、`run_command`（`toolSummary` 或 `CommandLine`）、`search_web`（`query`）和 `mcp_*`（去掉 `mcp_<server>_` 前缀显示短名，展开看完整名）做友好格式化。
- **仅历史与无正文降级**：`Locator::reader()` 对有 `transcript_full.jsonl`（或快照）的 `agy` 行返回 `Reader::AgyTranscript`；对仅剩 `history.jsonl` 的行返回 `Reader::AgyHistory`（复用 `conversation_from_history` 展示 prompt 卡片，不参与搜索）；对 `step_count == 0` 或缺失 JSONL 的会话返回 `Reader::Unsupported`，`Unreadable` 返回明确提示（如「此 Antigravity 会话尚无可读的本地对话日志」）。

#### 2. 增量索引与消息寻址

- **为什么用 `address = 'offset'` 而不是 `item`**：`transcript_full.jsonl` 是纯追加明文 JSONL，每行有精确的 `(byte_offset, byte_len)` 与递增的 `step_index`。沿用 `address = 'offset'`（`uuid = format!("agy:{step_index}:{sub}")`）：
  1. `messages` 表、`messages_fts`、`messages_counted` 索引与 `search/fts.rs` 零 schema 变更直接复用；
  2. 增量扫描只需记录 `(path, size, mtime_ns, inode, indexed_offset, last_step_index)` 到新表 `agy_transcripts`（或复用 `index_state` 并按 `provider` 过滤——**选独立表 `agy_transcripts`**，原因：不干扰 Claude 现有的 `index_state` 逻辑与 `Gone::find` 假设，且需存 `agy` 专用的行尾校验/续读摘要）；
  3. 仅当文件变长且前缀未变时从 `indexed_offset` 追加解析，截断/改 inode/替换时整份重读。
- **被否决的备选**：读取 `conversations/<id>.db` 的 protobuf `steps` 表。理由：protobuf schema 未公开且随 `agy` 版本频繁变化，而 `transcript_full.jsonl` 是官方内置的稳定 JSONL 日志（`agy` 自己的 system prompt 也直接指导 agent 读它），且本机 30 条非空正常对话 100% 都有 `transcript_full.jsonl`。

#### 3. 正则搜索与详情跳转

- 在 `crates/core/src/search/regex.rs` 新增 `ScanTarget::Agy { session_id, path }`，走 `crates/core/src/search/agy.rs`：
  - 使用 `memmap2` 映射 `transcript_full.jsonl` + `search/prefilter.rs` 字节预过滤 + rayon 分批并行，与 Claude 相同路径；
  - 将每行 JSON 拆分为与 Claude 一致的 piece（`prompt`、`reply`、`thinking`、`tool_use:<name>`、`tool_result`），受 `RoleSet`、`labels`、`case_sensitive` 过滤；
  - `app/src/search.rs::LABELS` 增补 `agy` 高频工具标签（`tool_use:run_command`、`tool_use:read_file`、`tool_use:edit_file`、`tool_use:write_file`），`tool_use` 与 `tool_result`、`thinking` 通用标签自动覆盖三来源；
  - 详情面板跳转复用现有 `Matcher` 定位与卡片/步骤自动展开。

#### 4. 导出与自包含收藏快照

- **导出 TXT**：`ExportSource` 新增 `Agy(PathBuf)`；`transcript::read_transcript` 分发到 `agy::conversation::read_transcript`，产出相同 `TranscriptExport`（用户输入 + 最终回复 + 工具计数，不含思考、中间进展文本与工具输出）。
- **收藏快照 `favorites/agy/<conversation_id>/`**：
  - 沿用 `codex/snapshot.rs` 的 staging + 原子发布模式（`favorites/agy/.staging/<generation>` → `rename` 至 `favorites/agy/<id>`）；
  - 包内包含：`manifest.json`（`version = 1`、`generation`、`summary: SessionSummary`、`log` 相对名、`media` 列表、`media_missing`；字段名以实现为准，2026-11-26 按 agy-p2-fav 更正）、`transcript_full.jsonl` 副本（拷贝时用 `favorites::copy_file` 截到最后一个换行，保证末行完整，同时服务 P2 阅读与 P3 用量）、`media/` 下引用的本地图片（拒绝符号链接，跳过已消失的媒体文件并记入 manifest）；
  - `favorites::migrate_with_commit` 纳入 `Provider::Agy`，支持重复检查、跨卷回退与事务性回滚；
  - 取消收藏：走 `favorites::trash_paths`，若本机原 `transcript_full.jsonl` 已不在（最后一份副本），弹确认框（将 `StoreEvent::ConfirmCodexUnfavorite` 泛化为 `StoreEvent::ConfirmUnfavorite { id, generation }`）。

### 数据变动

- `crates/core/src/model.rs`：
  - `Reader` 新增 `AgyTranscript`、`AgyHistory`；
  - `ExportSource` 新增 `Agy(PathBuf)`；
  - `Unreadable` 新增 `AgyNoTranscript`、`AgySnapshot(String)`、`AgyReadError(String)`（或将 `Unreadable` 泛化为带来源的变体）。
- `crates/core/src/index/schema.sql` 与 `db.rs`：
  - 新增 `agy_transcripts (session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE, path TEXT NOT NULL, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, inode INTEGER, indexed_offset INTEGER NOT NULL DEFAULT 0, carry TEXT NOT NULL DEFAULT '{}') WITHOUT ROWID`（`carry` 保存增量续读所需的累计摘要：首末输入/回复、工具计数、改过的文件、模型集合与回合计数）；
  - 提升 `SCHEMA_VERSION`。
- 收藏目录结构：`favorites/agy/<conversation_id>/{manifest.json, transcript_full.jsonl, media/...}`。

### 逻辑变动

- 新增 `crates/core/src/agy/transcript.rs`：解析 `transcript_full.jsonl` 的单行结构与 `USER_INPUT` / `SYSTEM_MESSAGE` 包装剥离（全部可选字段字段级降级，不因未知字段失败）。
- 新增 `crates/core/src/agy/conversation.rs`：`read_conversation`（输出 `Conversation`）、`conversation_from_history`（读 `agy` `history.jsonl`）、`read_transcript`（输出 `TranscriptExport`）。
- 新增 `crates/core/src/agy/snapshot.rs`：`save`、`remove`、`discover`、`discover_for_migration`、`validate_duplicate`、`move_package`、`original_exists`。
- 新增 `crates/core/src/index/agy_transcript.rs`：增量读 `transcript_full.jsonl`，产出 `messages` 行、更新 `sessions` 的 `first_prompt` / `last_prompt` / `last_message` / `user_msg_count` / `assistant_msg_count` / `tool_use_count` / `session_tool_counts` / `session_files` / `models` 与 `agy_transcripts`；接入 `index/agy.rs`。
- 新增 `crates/core/src/search/agy.rs`：基于 mmap + prefilter 的 `agy` 正则扫描，接入 `search/regex.rs::scan_targets` 与 `crates/app/src/search.rs`。
- `crates/core/src/favorites.rs`：`migrate_with_commit`、`move_favorite` 支持 `Provider::Agy`。
- `crates/app/src/{store,actions,favorites,main,detail}.rs`：`asm-reader` 接入 `Reader::AgyTranscript` / `Reader::AgyHistory` 与 `ExportSource::Agy`；收藏/取消收藏/最后副本确认分发 `Provider::Agy`。

### 实施步骤

- [x] 扩展 fixture 生成器，构造含多轮 `USER_INPUT`（含 `<USER_REQUEST>` + `<ADDITIONAL_METADATA>`）、`PLANNER_RESPONSE`（thinking + 中间进展 + 并行 `tool_calls` + 最终回复）、`GENERIC`（成功 / ERROR / RUNNING / media）、`SYSTEM_MESSAGE`、`ERROR_MESSAGE`、未返回尾步工具调用及未知 `type` 的 `transcript_full.jsonl`，先写行为测试断言回合数、首末预览、阅读、搜索命中与导出逐项一致（R1、R2）。
- [x] 实现 `agy/{transcript,conversation}.rs` 与 `index/agy_transcript.rs`，打通 `messages` / FTS 增量索引与 `asm-reader` 双通道读取。
- [x] 实现 `search/agy.rs` 并接入 `search/regex.rs` 与 `app/src/search.rs`（含 `LABELS` 更新）；在冻结副本上测量文本、正则（含/不含 Tools）及最大样本首帧耗时，并对比 Claude-only / Codex 回归（R4）。
- [x] 实现 `agy/snapshot.rs` 并接入 `favorites.rs`、`store.rs`、`actions.rs`；先写收藏失败回滚、跨卷迁移、同 ID 三来源不串扰、删原件后仅用快照搜索/阅读/导出及最后副本确认测试（R3）。

### 测试与验证

- **R1**：用含全部 5 种记录类型的 fixture，断言索引 `user_msg_count` == 回合卡编号数 == 导出 TXT 回合数；`first_prompt` / `last_prompt` / `last_message` 与回合卡一致；`files_touched` 仅含成功的 `edit_file` / `write_file`。
- **R2**：中英文 FTS、两字 CJK `LIKE`、正则大小写与 `Tools` / `Labels` 过滤、多次同名工具调用命中跳转；验证 `<USER_REQUEST>` 与 `<ADDITIONAL_METADATA>` 不出现在正文；验证无日志与仅历史会话的降级卡片。
- **R3**：完整走通收藏 → 迁移收藏目录 → 删除 `agy` 原始目录 → 重启加载 → FTS & 正则搜索 → 打开详情 & 导出 TXT → 取消最后副本触发确认框并移至 `ASM_TRASH_DIR`。
- **R4**：release 构建在冻结数据上记录 `agy` 搜索与首帧耗时，同机对比接入前后的 Claude-only / Codex 搜索基准，确认无回退。

### 风险与待定

- `transcript_full.jsonl` 中的 `USER_INPUT` 除了 `<USER_REQUEST>` 外，未来可能出现其他包装标签（如图片粘贴或斜杠命令展开）；剥离规则需保守（仅剥离已明确识别的外层标签，无法识别时保留原文并记录测试样例）。
- 若某条 `agy` 会话正在运行且正在往 `transcript_full.jsonl` 追加未完整的一行，解析器必须忽略末尾无换行或不完整的 JSON 行，且不推进 `indexed_offset` 越过未完整行（避免漏读或报错）。
- `GENERIC` 中 `media[].uri` 指向 `brain/<id>/.system_generated/logs/media/...`，大图片在收藏快照时应限制异常体积或防止符号链接逃逸。

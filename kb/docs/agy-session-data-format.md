---
created: 2026-11-25
tags:
  - agy
  - antigravity
  - data-format
  - sqlite
---

# Antigravity CLI（agy）会话数据格式与 ASM 的读取规则

本文记录 Antigravity CLI（`agy`，cli-1.5.16）在本机保存会话的位置、ASM 读哪些字段、怎么把它们变成会话表的一行。Claude 和 Codex 的对应文档分别是 [Claude 数据格式](claude-session-data-format.md) 和 [Codex 数据格式](codex-session-data-format.md)。依据：`agy-p1-probe` 的隔离实测（`../sessions/2026-11-25-agy-p1-probe.md`）、`agy-p1-core` 在冻结副本上的对账（`../sessions/2026-11-25-agy-p1-core.md`）；方案见 `../plans/2026-11-24-agy-integration/sessions.md`。代码在 core `agy/`（读取与持久库；对话日志的逐行规则在 `agy/transcript.rs`，回合卡与导出在 `agy/conversation.rs`）、`index/agy.rs`（建行、增量与降级）、`index/agy_transcript.rs`（对话日志进 `messages` 与行的事实），行为测试是 `crates/core/tests/agy_sessions.rs`（P1）和 `crates/core/tests/agy_conversation.rs`（P2 读取器，fixture `fixtures/agy_conv/`）。

P1 接入会话发现、元数据与恢复命令。P2 接入 `transcript_full.jsonl` 对话阅读、搜索、导出与收藏快照（core 的读取器、导出与增量消息索引已完成，见 §6；界面的文本与正则搜索已完成，见 §6.4；界面的阅读、命中跳转与导出已完成，见 §6.5；收藏快照已完成，见 §6.6）；P3 接入用量入账与缓存观察（core 入账已完成，见 §7；价格与 Ctx 见 §7.6；缓存读取下降的判定与回合卡见 §8；会话表、Usage 等界面显示见 §7.7）；P4 接入 CLI 参数与 skill。

## 1. 数据源

agy 根的解析顺序：`ASM_AGY_DIR` > `ANTIGRAVITY_APP_DATA_DIR` > `~/.gemini/antigravity-cli`（`agy::paths::AgyDir::from_env`）。注意 `ANTIGRAVITY_APP_DATA_DIR` 只是 `agy` 注入给子进程的输出变量，对 `agy` 本身不是输入（换目录只能改 `HOME`）；它仅帮助在 `agy` 子进程内运行的工具定位当前目录。

| 位置 | 内容 | ASM 怎么用 |
|---|---|---|
| `<根>/conversation_summaries.db` | WAL 模式 SQLite：`conversation_summaries`（一会话一行）、`conversation_parents`（当前实测为空）、`conversations_fts`（虚表，不碰） | 会话清单与元数据的主来源 |
| `<根>/annotations/<id>.pbtxt` | 单行 protobuf text format：`title:"<标题>"` | `conversation_summaries.title` 为空时的标题兜底 |
| `<根>/brain/<id>/.system_generated/logs/transcript_full.jsonl`（备选 `transcript.jsonl`） | 完整对话 JSONL（P2 解析正文、P3 解析用量） | 回合卡、导出、`messages` 行与行的回合数、首末 prompt、末条回复、工具与改动文件、模型（§6，按读取位置增量）；Finder 定位；状态库读不了时降级扫描此路径建行 |
| `<根>/conversations/<id>.db` | 单会话内部 protobuf 状态库 | 仅探测文件存在性（`agy --resume` 的必要条件），不解析内部 protobuf |
| `<根>/history.jsonl` | `{display, timestamp（毫秒）, workspace（普通路径）, conversationId?, type?}` | 过滤 `type == "slash_command"` 和无 `conversationId` 的行，补后续提示与输入历史行 |
| `<根>/presence/<id>.lock` | 运行时进程持有的 flock 文件（退出后残留 0 字节） | **不探测**（决定 13：取 flock 可能干扰正在启动的 `agy`） |
| `<根>/cache/conversation_metadata.json` | 滞后的元数据缓存（缺最新会话、无创建时间与分支） | 不读 |

规模（冻结副本 `agy-base/fz/agy/`，2026-11-25 15:14）：`conversation_summaries` 38 行（0 步空会话 6 行、无日志 7 行、有 `transcript_full.jsonl` 31 行、有 `annotations/*.pbtxt` 17 个）；`conversations/*.db` 38 个；`history.jsonl` 31 行（其中带 `conversationId` 且非斜杠命令的 16 行，覆盖 9 个会话，全部都在状态库里）。31 份日志共 1704 条记录：`USER_INPUT` 47、`PLANNER_RESPONSE` 453、`GENERIC` 1058、`SYSTEM_MESSAGE` 141、`ERROR_MESSAGE` 5，没有坏行和写了一半的末行；最大的一份 1.28 MB。

### 1.1 `conversation_summaries` 用到的列

`conversation_id`、`title`、`preview`、`step_count`、`last_modified_time`、`last_user_input_time`、`workspace_uris`、`status`、`source`、`project_id`、`agent_name`、`parent_conversation_id`、`nesting_depth`、`killed`、`not_fully_idle`、`group_id`、`raw_summary`。

列通过 `pragma_table_info('conversation_summaries')` 动态探测，缺列按 `NULL` 读（`agy/store.rs::read_summaries`），只有缺 `conversation_summaries` 表或 `conversation_id` 列才算该库不可用。每格通过 `rusqlite::Row::get_ref` 逐格读取：TEXT 含非法 UTF-8、BLOB 落入文本列或数值/时间/JSON/protobuf 解析失败都只降级该字段为空/默认值并计入 `AgyScanReport::degraded_fields`，绝不让整行或整次扫描失败。`conversation_parents` 同样按列探测并逐格降级，缺失时忽略。

- **`workspace_uris`**：JSON 字符串数组，形如 `["file:///Users/me/My%20Code/O%27Brien"]`。每项剥离 `file://`（或 `file://localhost`）后做 UTF-8 百分号解码（`%20`、`%27` 等）；无效 `%` 序列保留原文。多工作区（`--add-dir`）时 `agy` 按字母序存储，无法区分哪个是启动目录。
- **时间列**：`last_modified_time` / `last_user_input_time` 格式为 `YYYY-MM-DD HH:MM:SS.ffffff+00:00`（UTC，小数位 0–6 位不等）。Go 的零值 `0001-01-01 00:00:00+00:00`（实测出现在全部 0 步空会话上）及超出 `1..=9999-12-31` 的毫秒值视为无。

### 1.2 `raw_summary` 的 protobuf 读取

`agy/store.rs::parse_raw_summary` 用无额外依赖的 wire format 解码器只提取已知字段，结构变化或字节损坏时静默降级为 `None`：

| 路径 | 类型 | 用途 |
|---|---|---|
| `7.{1,2}` | Timestamp（秒 + 纳秒） | 会话创建时间 `started_at`（表里没有创建时间列；冻结副本 38/38 全有） |
| `9.4` | UTF-8 字符串 | `git_branch`；仅在字段 `9` 只出现 1 次（单工作区）时采用，多工作区返回 `None`（冻结副本 34/38 有值，另 4 行为非 git 目录或无提交的嵌套目录） |
| `17.5` | UTF-8 字符串 | `parent_id` 兜底（当 `parent_conversation_id` 列缺失或为空时） |
| `17.8.2` | UTF-8 字符串 | 子 agent 角色名 `agent_role`（如 `Shell Command Runner`），供 Metadata 展示 |

### 1.3 侧文件

- **`history.jsonl`**（`agy/side.rs::read_history`）：会话的首条提示没有 `conversationId`，带 `conversationId` 的行是后续提示。过滤 `type == "slash_command"` 与无 `conversationId` 的行；`timestamp` 为 Unix 毫秒，经 `&RawValue` 单独降级，非 `i64` 或越界只让该行时间未知，不丢弃该条输入；`workspace` 是普通路径（不编码）。按时间升序排列，无时间的排在最后并保持文件顺序。
- **`annotations/*.pbtxt`**（`agy/side.rs::read_annotations`）：解析 `title:"..."`，支持 protobuf text format 转义（`\"`、`\\`、`\n`、`\r`、`\t`、`\xHH`、八进制 UTF-8 `\OOO` 及原始 UTF-8）。单文件损坏只跳过该文件。

## 2. 只读连接

`agy/store.rs::open` 复用 `codex/store.rs::open` 的规则：先用 `SQLITE_OPEN_READ_ONLY | URI`、`busy_timeout = 500 ms` 打开并执行探测查询。仅当普通只读失败且同时满足四条时才回退 `file:…?immutable=1`：

1. 错误不是锁（`SQLITE_BUSY` / `SQLITE_LOCKED`）；
2. 库所在目录本进程不可写（`access(W_OK)`）；
3. 旁边没有 `-wal`（有 `-wal` 时绝不用 `immutable=1`，实测会漏读 WAL 中的新行）；
4. 旁边没有带 SQLite 日志魔数的待回滚 `-journal`。

已知副作用：目录可写且 `agy` 干净关闭（无 `-shm`/`-wal`）时，rusqlite 0.40（SQLite 3.53）只读打开会新建 `-shm`/`-wal`，由 `agy` 下次关闭时清理；这是计划接受的副作用。手工核对不要用系统 `sqlite3`（3.51）或 Python `sqlite3` 的 `mode=ro`，它们在无 `-shm` 时会报错，不同于 ASM。

## 3. 建行规则（`index/agy.rs`）

- **身份与行键**：`Provider::Agy`，行键 `agy:<conversation_id>`，对外展示和恢复命令只用原始 UUID。`SessionId::is_claude_native` 排除 `agy:` 前缀。扩展事实存为 `model::AgySession`（JSON 存于 `agy_sessions.data`）。
- **项目**：取 `workspace_uris` 首项解码路径，通过 `ProjectResolver` 解析符号链接后与同路径的 Claude / Codex 归并到同一项目；同名不同路径不合并；路径为空归入 `model::UNKNOWN_PROJECT`（`(unknown project)`）。`encoded_dir` 恒为 `None`。
- **标题与输入**：标题优先 `conversation_summaries.title` > `annotations/<id>.pbtxt`；两者皆空时 `title = None`，界面由 `display_title()` 回退到 `first_prompt` 首行。有对话日志时（§6）：`user_msg_count`（决定 15）是日志里 `USER_INPUT` 的条数，和回合卡的编号数、导出的回合数、`messages` 的 `prompt` 行数出自同一次解析；`first_prompt` / `last_prompt` 是日志里第一条 / 最后一条有文字的输入（`preview` 常是 agy 起的标题，如 `Paris Weather Using MCP Tool`，冻结副本 31 个有日志的会话里 9 个如此，不再当首条 prompt）；`last_message`、`assistant_msg_count`、`tool_use_count`、工具计数、`files_touched`、`models` 也来自日志。日志里还没有输入（空文件、只有系统消息的子会话）时回合数为 0，`first_prompt` / `last_prompt` 按下面无日志的规则取。没有日志时：`first_prompt` 取 `preview`，为空时回退 `history.jsonl` 首条；`last_prompt` 来自 `history.jsonl` 末条；`user_msg_count` 是 `history.jsonl` 关联行数（只是后续提示：`preview` 不空、即知道首条提示时再加一，schema 25，复核 C11）与持久库上次记下的数取大（`step_count` 单存于 `AgySession::step_count`）。
- **时间**：`started_at` 依次取 `raw_summary.7`、`last_user_input_time`、`last_modified_time`、`history.jsonl` 首条有效时间；`updated_at` 依次取 `last_modified_time`、`last_user_input_time`、`raw_summary.7`、transcript mtime、`brain/<id>` mtime，皆无为 `0`。
- **Kind**（`session::SessionKind::of`）：已删除/仅历史行 → `History`；`parent_id` 非空或 `nesting_depth > 0` → `Subagent`（不依赖空的 `conversation_parents`）；其余 → `Cli`。`agent_name` 与 `agent_role` 留在 `AgySession` 供 Metadata 展示。父会话的 `subagent_count` 为指向它的子会话数。
- **运行状态**：照 `conversation_summaries.status`（`CASCADE_RUN_STATUS_IDLE` / `CASCADE_RUN_STATUS_RUNNING`）与 `not_fully_idle` 原样保存，不探测 `presence/*.lock`（`agy` 被强杀后可能残留 `RUNNING`）。
- **定位与阅读**：`Locator::reader()` 对扫描时找到日志的行（含 agy 已删掉摘要行、日志还在的已删除行，复核 C8）和收藏快照返回 `Reader::AgyTranscript`（`Locator::agy_log()` 是要读的日志，`export_source()` 是 `ExportSource::Agy(日志)`）；没有日志、但 `history.jsonl` 里有它的后续提示时返回 `Reader::AgyHistory`（`agy::conversation::conversation_from_history`，只有后续提示：agy 写首条时不带会话 ID）；其余 `Reader::Unsupported`。`Locator::unreadable()` 对 `AgyTranscript` 为 `None`；其余对已删除行返回 `Unreadable::Deleted`、对其他行返回 `Unreadable::NoTranscript`（`AgyHistory` 也有：说明为什么只剩提示）。调用方统一走 `Locator::unreadable_reason()` 或 `Unreadable::reason_for(Provider::Agy)`（`.reason()` / `Display` 保持 Codex 默认文案）。`Locator::record_file()` 只给 Claude 的记录文件，agy 行为 `None`。`Locator::reveal_path()` 指向 `transcript_full.jsonl`（备选 `transcript.jsonl`），收藏行指向收藏包目录，绝不指向全局的 `conversation_summaries.db`。收藏行的 `transcript_path` 是收藏包里的日志副本（§6.6），所以 `agy_log()` 和 `export_source()` 给的都是副本，agy 清理原件后也一样。
- **恢复命令**（`session::agy_resume_command` 与 `Locator::resumable` 共用同一套判定）：
  - 必要条件：非 `History` 行、`conversations/<id>.db` 存在、原始 ID 是标准 8-4-4-4-12 UUID、且当前 `AgyDir::is_default()` 为真（规范化比较等于 `~/.gemini/antigravity-cli`）。扫描时已把 `resume_blocker` 写入行，`Locator::resumable()` 与 `agy_resume_command` 始终一致；缺少任一条件都会被拦截，因为 `agy --resume` 找不到会话时不报错而是静默新开一个会话。
  - 格式：单工作区（`workspaces.len() <= 1`）且 `cwd` 存在时给 `cd '<cwd>' && agy --resume <id>`（经 `shell_quote` 转义空格与单引号）；工作目录缺失或多工作区时省略 `cd`，直接给 `agy --resume <id>`。
  - 不可恢复时返回 `ResumeBlocker`：`Deleted`、`NoRecord`、`NotAThreadId`、`NotDefaultRoot`（agy 一律走 `ResumeBlocker::reason_for(Provider::Agy)`，`.reason()` 保持 Codex 默认文案；agy 不用 `NoDirectory` / `DirectoryGone`）。

## 4. 增量、并发与降级

- **指纹增量**：`prepare` 在写事务外读 agy 文件，`write` 在同一写事务内用 FNV-1a 64 对比整行 JSON 指纹（`agy_sessions.fingerprint`），无变化时零重写、不发 `ScanEvent::Session`。
- **计数并发**：索引 `meta.agy_version` 与持久库 `meta.observed` 各自单调递增，不依赖墙钟。`prepare` 读文件前先读两个计数，写入时比对：索引计数变了则 `superseded = true`（不写索引也不记持久库）；持久库计数变了则 `ledger_superseded = true`（索引照写、持久库不记）。每次成功记持久库都把 `observed` 加一（哪怕没有行变化）。
- **缺失、不可达与被锁**：
  - agy 根不存在：`AgyState::NoRoot`，安静跳过，不打开也不创建 `usage-ledger-agy.sqlite`。
  - agy 根存在但一份 agy 记录都没有（决定 40，`index/agy.rs::holds_no_records`）：没有 `conversation_summaries.db`（及其 `-wal`）、没有 `history.jsonl`、`brain/` 下没有会话目录、`conversations/` 和 `annotations/` 里没有非点开头的条目（`presence/`、`cache/` 之类不算），按根不存在处理，也是 `NoRoot`：界面状态栏不提示，`asm index` / `stats` 与没有根时逐字相同；已有 agy 行时行不动，`asm index` 的 agy 行说 `its folder holds no agy records`。看不了的位置按「有东西」算，交给后面的读取报原因。还有部分记录（brain 日志、`history.jsonl` 等）而缺状态库时照旧是 `Degraded`。
  - agy 根无法解析（上层目录无权限）：`AgyState::Unreachable(原因)`，保留既有 agy 行与 `agy_root`，Claude 和 Codex 照常扫描。
  - 状态库或 agy 持久库被锁：读阶段被锁记 `AgyState::Locked`、既有 agy 行不动；写阶段记持久库被锁时索引照写并记 `ledger_locked = true`；两种情况 Claude 和 Codex 均照常提交。
- **状态库降级**：`conversation_summaries.db` 缺失或损坏时记 `AgyState::Degraded(原因)`，扫描 `brain/<id>/.system_generated/logs/transcript[_full].jsonl` 补充索引里尚不存在的行（`AgySource::Transcript`），不修改也不删除既有行；收藏行的原件例外，也从日志读回，这样此刻取消收藏不会把它删掉（§6.6）。
- **侧文件暂缺**：索引或持久库已有来自 `annotations/` 的标题或来自 `history.jsonl` 的输入时，对应文件/目录暂时消失或不可读会保留既有标题/输入，不覆盖持久库标题，也不删除任何行。
- **重建与换根**：`Db::clear_all` 保留 agy 行及所在项目，将 `agy_root` 转存为 `agy_root_before_rebuild` 并把 `agy_version` 加一；它清掉 `messages`、`session_files`、工具计数和 `agy_transcripts`，并清空 agy 行的指纹，下次读到 agy 的扫描从头读每份日志、重写每一行。下次扫描收尾时同根复用、换根清旧行。非重建扫描遇到不同 `agy_root` 报 `RootsChanged`。
- **被清理的会话（决定 14）**：因为 `agy` 首条提示不带 `conversationId`，绝大多数会话在 `history.jsonl` 里没有可关联行。因此凡 ASM 见过（`usage-ledger-agy.sqlite` 里有、且 `source_root` 属于当前根）的会话从 `conversation_summaries.db` 消失后，都转为已删除的 `History` 行（`AgySource::Ledger`、`ResumeBlocker::Deleted`），保留持久库记下的项目、标题、首条提示与时间；`history.jsonl` 里有其后续提示时补上输入；从未见过且 `history.jsonl` 里也没有的不建行。日志还在的已删除行仍指向日志、照常读出对话和事实（复核 C8）；日志也没了才只剩持久库的事实，它的 `messages` 行随之清掉。

## 5. ASM 的 agy 持久库

`usage-ledger-agy.sqlite` 位于索引同目录（`claude::paths::agy_ledger_path`），app 与 `asm` 的索引共用，结构在 `crates/core/src/agy/ledger.sql`（版本 1：会话元数据）和 `ledger_usage.sql`（版本 2 加的用量，§7.3），`PRAGMA user_version = 2`，`AGY_LEDGER_VERSION = 2`。版本 1 的持久库在一个事务里补建用量的三张表，`conversations` 和 `meta` 原样保留，不删表重建。

- `conversations` 表主键为 `(source_root, id)`（规范化 agy 根 + 原始 ID，防止多根共用持久库时互相覆盖），存：`project_path`、`cwd`、`title`、`first_prompt`、`started_at`、`updated_at`、`model`、`git_branch`、`user_msg_count`（上次记下的 Prompts 数）、`facts`（`AgySession` JSON）、`facts_from`（`summary_db` / `transcript`）、`seen_at`。
- 写入规则：`summary_db` 覆盖已有行，`transcript` 仅在缺失时插入，只增改不删。被收藏的会话照样记原件（这次扫描读到的原件，不是收藏包里的副本，§6.6）。遇到比本版本更高的 `user_version` 时不打开也不修改（`NewerAgyLedger`）；文件损坏时隔离改名为 `usage-ledger-agy.corrupt-<时间>.sqlite` 并重建。

## 6. 对话日志（`transcript_full.jsonl`，P2）

一行一条 JSON 记录（agy 1.x 实测字段：`step_index`、`source`、`type`、`status`、`created_at`（RFC 3339）、`content`，以及各类型自己的字段）。四个读者用同一套逐行规则（`agy/transcript.rs`）：回合卡（`agy::conversation::read_conversation`）、导出（`agy::conversation::read_transcript`）、索引（`index/agy_transcript.rs`）、正则扫描（`search::agy`，用回合卡的组装，见 §6.4）。所以索引的 `prompt` 行就是编号回合，首末 prompt 与回合卡一致（R1，`tests/agy_conversation.rs`；冻结副本 31/31 一致，见 `../sessions/2026-11-25-agy-p2-reader.md`）。

### 6.1 逐行读取

- 只读以 `\n` 结尾的完整行；agy 可能正在写最后一行，写了一半的末行不算坏行、不推进读取位置，写完后下次扫描再读。空白行跳过。
- 不是 JSON 对象的行跳过并计数（`Conversation::skipped_lines`；索引记在读取位置里）。
- 每个字段单独读：类型不符只让该字段未知（例如 `created_at` 是数字时时间未知），整条记录照读。`type` 未知或缺失的记录按「未知类型」处理（不丢）。

### 6.2 各类记录

| `type` | 回合卡 | 索引（`messages`，`address = 'offset'`） |
|---|---|---|
| `USER_INPUT` | 开一个编号回合（文字为空也开）。文字取 `<USER_REQUEST>…</USER_REQUEST>` 里的内容，去掉其后的 `<ADDITIONAL_METADATA>`（含其中的 `<SKILL>`）与 `<USER_SETTINGS_CHANGE>` 块；不认识的其余内容保留在后面；没有 `<USER_REQUEST>` 时去掉这两种块后整段 | 一行 `user / prompt`（空文字也写） |
| `PLANNER_RESPONSE` | 先 `thinking` 步骤，再 `content`：带 `tool_calls` 时是进度文字步骤，不带且之后本卡没有别的步骤时是回合的回复；每个 `tool_calls` 一个工具步骤 | `thinking` 一行 `assistant / thinking`，`content` 一行 `assistant / reply`（带 `model`、`input_tokens`、`output_tokens`） |
| `GENERIC` | 最近一次 `PLANNER_RESPONSE` 里最早还没有结果的调用的结果（`SYSTEM_MESSAGE` / `ERROR_MESSAGE` 夹在中间不打断配对；新的 `PLANNER_RESPONSE` 换掉还在等的调用，没等到结果的保持无结果）。`status = ERROR` 或有 `error` 为失败；`RUNNING` 是后台任务（结束通知随后作为系统消息到达）；`media[]` 在结果后各加一行 `[<mime>: <文件名>]`。没有调用在等时是一个 `tool result` 步骤 | 不写 |
| `SYSTEM_MESSAGE` | 去掉 agy 的前言（`The following is a <SYSTEM_MESSAGE> …` 到第一个空行）和外层 `<SYSTEM_MESSAGE>` 标签。agent 正在干活时（本卡刚开或最近一次回复带调用）是 `system message` 步骤；否则（第一条输入之前、回合回复之后，如后台任务完成通知）开一张来源为 `system message` 的自动卡片，文字是卡片的提示 | 有文字时一行 `user / other` |
| `ERROR_MESSAGE` | `API error` 步骤（失败）；卡片在它之后再没有记录时变成卡片的结尾（API 错误框，`TurnEnd::ApiError`）。agy 一般随后重试，错误留作步骤；重试的回复只有文字（不带 thinking 和调用）时也一样，回复照常是卡片的回复（先判断是不是以错误结尾，再把回复从步骤里摘出来；agy-p2-search-r2 之前顺序反了，回复被错误框顶掉，冻结副本 31 份日志里有 3 份）。agent 没在干活时开一张自动卡片放它 | 不写 |
| 其他（未知类型） | 以类型名为名的步骤，内容是 `content`（无则 `error`） | 不写 |

- 卡片结尾：有回复为完成；最后一张卡片在日志结束时 agent 还在干活（调用之后没有回复）为进行中（`TurnEnd::InProgress`）；其余为无回复。
- 工具步骤：名字是日志里的工具名原样；一行预览按工具取：`read_file` 为 `Path` + `L<起>-<止>`，`edit_file` / `write_file` 为 `Path`，`run_command` 为 `toolSummary`（无则 `CommandLine`），`search_web` 为 `query`，其余为 `toolSummary` 或第一个文字参数（单行、最多 300 字符）；输入依次是 `toolSummary`、`CommandLine`、其余参数（agy 写的顺序）。
- 导出：每个编号回合写 `<user>`（空的也写），每张卡片写它调用的工具（只数真实调用，不数系统消息、错误、未知记录和孤立结果）和回复；自动卡片不写提示，agent 在里面什么都没做的（只有系统消息）不写。格式与 Claude、Codex 相同。
- 只剩 `history.jsonl` 的会话：每条后续提示一张编号卡片（`history_only`），时间无效的卡片没有时间。

### 6.3 行的事实与增量

- 回合数 = `USER_INPUT` 条数；首末 prompt = 第一条 / 最后一条有文字的输入；工具计数 = 调用按名字计；`files_touched` = 成功的 `edit_file` / `write_file` 的 `args.Path`（失败、还在后台跑、没等到结果的不算，不从命令文本猜路径）；`models` = `PLANNER_RESPONSE` 的 `model`。
- `last_message` = 最后一条有文字的 `PLANNER_RESPONSE` 的 `content`，**包括带调用的进度文字**；`assistant_msg_count` = 有文字的 `PLANNER_RESPONSE` 条数（回复和进度文字都算）。回合卡里这段文字是回合的回复还是一个进度步骤，要看它带不带调用、之后还有没有别的步骤；`last_message` 不分这两种。所以一个停在「进度文字 + 调用」的回合（agent 还在干活，或日志到此为止），`last_message` 是那段进度文字，回合卡却没有回复。这和 Claude 的 `last_message`（最后一条 assistant 文字）口径一致。冻结副本 31 份日志里两者都相同。
- 行的事实由 `LogFacts::line` 逐条累加，不从回合卡推出：回合卡不在两次扫描之间保存，而行的事实要能从读取位置接着读。两边按同样的规则各算一遍，由差分测试保证一致（`index/agy_transcript.rs` 的测试）：每份 fixture 日志，以及用固定种子从 fixture 记录随机拼成的日志，在随机位置（含行中间）切开、接着读。每读一段，回合数、首末 prompt、`last_message`、`assistant_msg_count`、工具计数、`files_touched` 都要等于这一刻文件内容读成的回合卡算出的值。改其中一边的规则，另一边要一起改。
- 用量在同一遍读取里取出（§7.1）：读取位置的 `carry` 还带着已读出的调用数和不算调用的响应数，接着读得到的调用等于整份读时读取位置之后的那些（同一个差分测试）。
- 读取位置存在 `agy_transcripts`（`session_id`、`path`、`size`、`mtime_ns`、`inode`、`indexed_offset`、`carry`）。`carry` 是读取位置前 4 KB 的 FNV-1a 和到此为止的事实（含还在等结果的调用及其要写的文件），所以分几次读完与一次读完得到同样的行和事实（测试在每个行尾与每行中间切开比较）。
- 大小和修改时间都没变的日志不打开。变了：同一个文件（inode 相同）、不短于读取位置、读取位置前 4 KB 也没变，就从读取位置接着读、追加行；否则（被截短、改写、换成另一个文件）从头读、整份替换。没有新的完整行时只更新读取位置。
- 行的事实在指纹之前写入，日志变了的行才重写；`messages` 行在同一写事务里、会话行之后写。行没有日志了（被删除）就清掉它的 `messages` 行和读取位置。
- 日志这次读不了（如权限）：索引已有的事实和行不动；从没读过的按无日志的规则。
- `asm` 的输出在 P1–P3 期间不含 agy（决定 8）：`asm stats` 的 Claude 消息数是 `offset` 地址的行减去 agy 的行。

实测（冻结副本，release）：只有 agy 数据的整次冷扫描（含状态库与侧文件、31 份日志全量读和写库）约 0.14 s，写出 615 行；最大一份（1.28 MB）读成回合卡中位 3.6 ms、读成导出 2.2 ms（文件已在页缓存）。

### 6.4 搜索（界面，agy-p2-search）

- 文本模式：FTS5 查索引里 agy 行的 `messages`（`user / prompt`、`user / other`、`assistant / reply`；thinking 不进文本搜索，与 Claude、Codex 相同），一两个字的词走 LIKE。命中的是提示、系统消息、进度文字和回复，命中数等于回合卡在文本模式下标出的位置数（`tests/agy_search.rs`）。agy 的包装（`<USER_REQUEST>`、`<ADDITIONAL_METADATA>`、系统消息的前言和标签）不进索引，搜不到。
- 正则模式：整份读日志（读进内存，与回合卡用同一个 `read_log`；不用 mmap：没核实过 agy 只追加写，被原地截短的映射文件会让 app 因 SIGBUS 退出），按回合卡的组装逐段匹配（`agy::conversation::search_pieces`）：每张卡片的提示，各步骤（进度文字、thinking、调用的输入、调用或步骤的结果），回复。每段最多一个命中，按卡片的阅读顺序排（并行调用是输入 1、结果 1、输入 2、结果 2，不是文件里的顺序）。所以命中数、第一个命中、它的角色和标签都和回合卡标出的一致（R2）。空文字不算一段。
- 调用的输入按 `toolSummary`、`CommandLine`、其余参数逐字段匹配，任一字段命中就算一个命中，片段是这次调用的各行，命中处都标出（命令照 agy 写的原样，不经 `shfmt`）。同一工具的多次调用各算一个命中。
- 角色与标签：提示、系统消息是 user，标签为空；进度文字、回复是 assistant，thinking 是 assistant + `thinking`；调用的输入是 `tool_use:<工具名>`，各种结果是 `tool_result`（调用的结果、孤立结果、`API error` 步骤、未知类型的步骤），这两种要 Tools 范围。卡片以 API 错误结尾时（`TurnEnd::ApiError`，本卡里错误之后再没有记录，用户随后直接发新提示也算），那段错误文字不搜：回合卡在那里不标命中。被重试过的错误（之后还有回复、thinking 或调用）是卡内的 `API error` 步骤，按 `tool_result` 搜。
- Labels 不分大小写、按子串匹配：Claude 的 `tool_use:Read` / `Edit` / `Write` 也会选中 agy 的 `read_file` / `edit_file` / `write_file`。界面另列 agy 的 `run_command`、`read_file`、`edit_file`、`write_file`。
- 字节预过滤：先在整个文件的原始字节里找查询必有的片段，找不到就不解析（与 `asm search` 的扫描用同一个 `Prefilter`）。agy 和 Claude Code 一样写原始 UTF-8，只转义 `"`、`\` 和控制字符（冻结副本 1704 行核实）。带 Tools 时片段另在 `:`、`,`、`[`、`]` 处切开：参数的值单独成行，嵌套值写成带 `: ` / `, ` 的 JSON，媒体行是 `[<mime>: <文件名>]`。以下两种情况，这份日志不做预过滤、整份读：日志里出现片段没考虑到的转义（可打印字符的 `\uXXXX`、`\/`）；提示的包装块（`<ADDITIONAL_METADATA>`、`<USER_SETTINGS_CHANGE>`）两边都是普通字符，去掉它会把原始行里分开的文字接在一起（`foo<…>…</…>bar` 在卡片上是 `foobar`）。冻结副本的 81 个包装块都至少有一边是引号或转义，所以这两条都不影响实际速度。
- 没有日志的行（只有 `history.jsonl`、没有日志、已被 agy 删除）不是正则扫描的目标，在索引里也没有消息行，所以两种模式都搜不到，也不报错、不计入「读不了」。扫描时日志不见了，算没有命中。
- 命中没有逻辑地址（`RowHit::at` 为空，与 Claude 相同）：第一个命中就是回合卡里的第一个命中位置。
- 三种来源的结果按各自的 ID 分开；原始 ID 相同的 Claude 会话和 agy 会话各算各的。
- `asm search` 仍不输出 agy（决定 8，P4 改 `cli.md` 后再跨来源），两种模式、带工具文本都有测试（`tests/agy_sessions.rs::cli_output_is_identical_with_or_without_agy_data`）。

### 6.5 阅读与导出（界面，agy-p2-app）

- **读哪个**：行的读取器就是 core 定位器给的（`SessionRow::reader`，P1 的挡板已拆）。有日志：`AgyTranscript`，读扫描时找到的路径（`SessionRow::agy_log`），agy 删了会话但日志还在（C8）也一样；没有日志、agy 的 `history.jsonl` 里有它的后续提示：`AgyHistory`，每条提示一张卡；两样都没有：`Unsupported`。表格的详情面板和 Usage 抽屉走同一套请求（`store.rs` 的 `ReadRequest::Agy` / `AgyPrompts`），扫描后读取器或日志路径变了就重读。
- **命中**：用搜索的选项读（`read_conversation_scoped` + `SearchOptions::codex_scope`），一段一处命中位置：调用的输入一处（停在第一个有命中的字段），输出另一处。位置由 core 的 `agy::conversation::hit_places` 给出（和 `search_pieces` 放在一起，app 的 `build_agy` 只调用它）。所以位置数等于该行的 `RowHit.count`，第一处就是行上显示的那个命中；`n` / `⇧N` 依次走，`[` / `]` 按卡片跳，与 Claude、Codex 相同。`Conversation::hit_places()` 是 Claude 的规则（一个工具步骤一处），输入和输出都命中的调用会少算一处，agy 不能直接用它。逐个日志、两种模式、各种范围、标签和大小写的比对：core 的 `tests/agy_search.rs`（`a_scan_finds_the_pieces_the_cards_mark_in_their_order` 断言 `hit_places` 的个数等于搜索的计数，文本模式同样）和 app 的 `search.rs::an_agy_conversation_s_cards_have_a_place_for_every_hit_its_row_counts`。
- **扫描后**：搜索开着时扫描刷新了结果，选中的 agy 行（`AgyTranscript`）的计数和详情里的位置数不同，就重读，停在用户刚才到的那个序号上（`toolbar.rs::on_refresh_events`、`DetailState::restore_hit`）：agy 只往日志末尾追加，原有位置的序号不变。计数没变不重读。Claude 行不随扫描重读（既有问题）。
- **顶栏**：`N turns · N auto · N tool calls` 的工具数只数真实调用（与导出、索引一致），不数显示成步骤的系统消息、`API error`、未知类型的记录和孤立结果。是不是调用由 core 定（`ToolStep::call`，带到卡片上是 `ToolCall::record`；Claude、Codex 恒为 false），不按名字猜：没有名字的调用（`?`）算一次，小写的未知记录不算。
- **说明**（都是 Antigravity 的措辞）：
  - 日志里还没有记录：卡片区写 `Antigravity has written no messages to this conversation's transcript log yet.`；有记录但一行也读不了时，冒号后写 `N lines could not be read`。
  - 只有后续提示：卡片上方的说明写行的原因（Deleted 或 NoTranscript）和 `Only its follow-up prompts in agy's history.jsonl are shown: agy writes a conversation's first prompt there without its id (it is in the Metadata tab).`
  - 什么都没有：`<原因>. The first and last prompts are in the Metadata tab.`
  - 日志在扫描后被删或读不了：同样的样式写 `Gone` / `Unavailable` 的原因，不显示成读取失败，另在 app 日志写一行（`detail: …` / `drawer: …`；行的事实本来就读不了的 `Unsupported` 不写）。
  - 读后续提示时 `history.jsonl` 读不了：`Unreadable::HistoryUnavailable`，写 `Antigravity's input history (history.jsonl) cannot be read now: …`，不说成日志读不了。
- **导出 TXT**：标题行按钮、右键菜单、菜单项都可用，条件是行有日志（`Locator::export_source` 是 `ExportSource::Agy`），并且日志此刻还在（`AgyDir::locate_transcript`；收藏行看收藏包里的副本。否则置灰，原因 `Gone`）。内容是 `agy::conversation::read_transcript(日志, 原始 ID)`，格式见 §6.2；`asm transcript` 到 P4 才接 agy，会用同一个入口。
- **收藏**：`⌘D`、标题行的星标、右键菜单都可用。已是收藏的总能取消；其余与导出同条件（从此刻的日志存）。见 §6.6。

### 6.6 收藏快照（agy-p2-fav）

- **包里有什么**：`<收藏根>/agy/<会话 ID>/`。
  - `manifest.json`：版本 1、`generation`、保存时的行数据（去掉文件路径）、日志名，以及存下的媒体和没存的媒体（带原因）。
  - 日志副本：`transcript_full.jsonl`，没有它时是 `transcript.jsonl`，文件名与原件相同。副本截到最后一个完整行，保留原件的修改时间。P3 用量要读的 `PLANNER_RESPONSE` 记录就在这份副本里。
  - `media/`：日志里 `media[].uri` 指向本会话 `brain/<id>/.system_generated/logs/media/` 的普通文件，原样复制。指向别处的、符号链接、已经不在的不复制，只在 `media_missing` 里记一条原因。读取器只显示 `[mime: 文件名]`，不读媒体本身。
- **写**：`agy::snapshot::save` 先在 `agy/.staging/<generation>` 里写全，再用 `renamex_np(RENAME_EXCL)` 一次发布。收藏根建不了、日志读不了、目标已存在、两个写者同时保存时都会失败；失败时删掉 staging，不留半个包。agy 的文件只读不写。发布、跨卷移动、原样复制这几个函数在 `favorites.rs`，Codex 的包也用它们。
- **扫描**：
  - `index::agy::prepare` 先列 `favorites/agy/`。这一步不依赖 agy 根，根不在也会列。
  - 收藏包替换同 ID 的原件行。行数据来自 manifest；日志读收藏包里的副本（`transcript_path` / `file_path` 指向它），消息行和 FTS 跟着副本增量。从原件换到副本时整份重写一次，内容相同。
  - 能不能恢复、状态、有没有会话库，取原件这次扫描时的样子；agy 读不了时取索引里的旧值。没有原件就当作 agy 删掉了（`ResumeBlocker::Deleted`）。
  - agy 持久库照常记原件（与 Codex 相同）：被收藏的会话，持久库记的是这次扫描读到的原件（`favorite_originals`），不是副本；行显示的仍是副本。原件的日志有自己的读取位置（`agy_original_marks`，行自己的读取位置记的是副本），从那里接着读，扫描报告 `originals_read`（从头读）和 `originals_appended`（接着读）。降级扫描和别的行一样，只记索引里还没有的会话。agy 清理原件后，持久库留着原件最后的标题、提示数和时间。
  - 收藏的用量（§7.4）：agy 还有原件时读原件的日志（同 Codex 收藏行沿用原件 rollout），没有原件时读收藏包里的副本。
  - 收藏目录列不出来时，收藏行和消息原样保留，扫描报告 `favorites_unread`。能列出来时，包没了的行回到原件，原件也没了就回到持久库里的已删除行；两样都没有就从索引删掉。
  - agy 读不了时取消收藏，原件还在的行不会在这次扫描里被删（与 Codex 降级扫描的规则相同）：降级（状态库坏了）时从日志读回原件；被锁或根不可达时，行用索引里的那一行改回原件（不再是收藏、没有包，日志是这次找得到的 agy 日志，根不可达时为空），等 agy 读得了再按 agy 的样子更新。没有 agy 根时（`NoRoot`）没有原件，行照删。Codex 被锁和不可达时仍会删掉这样的行，已交给协调者。
- **取消收藏**：只动选中那一行的来源，原始 ID 相同的 Claude 会话和 Codex 线程不受影响。agy 还有收藏时那份日志时直接移到废纸篓（`original_exists`：要同名文件，`transcript.jsonl` 不能顶替 `transcript_full.jsonl`）。没有那份日志时，store 发 `ConfirmUnfavorite`，确认框写 `Antigravity 已不再保存这段对话的日志。取消收藏会把快照移到废纸篓。`，确认绑定 `generation`。
- **迁移**：换收藏目录时，`favorites::migrate_with_commit` 一并移动 `agy/` 下的包；跨卷时先复制、整包发布，再撤下旧包。目标已有同 ID 的完整包就跳过；包不完整时整个迁移失败，什么都不动。旧根里名为 `agy` 的普通文件原样留下。`asm favorites-dir` 也移动 agy 的包，但输出的计数不含 agy（决定 8）。
- **测试**：core 在 `tests/agy_favorites.rs`，跨卷实测是其中 ignored 的 `migrating_to_another_volume_moves_the_packages_whole`（设 `ASM_XVOL_DIR`），注入 EXDEV 的单元测试在 `favorites.rs`；app 在 `store.rs`、`actions.rs` 和 `keyboard_tests.rs::command_d_keeps_an_agy_favorite_readable_after_agy_cleans_it_up_and_confirms_trashing_it`。

## 7. 用量（P3，agy-p3-ingest）

### 7.1 一次调用

- 一条带用量的 `PLANNER_RESPONSE` 是一次调用（`agy/usage.rs`，`model::AgyCall`）：`input_tokens` 是没读缓存的输入，`cache_read_tokens` 是缓存读，`output_tokens` 是输出；agy 不报缓存写，恒为 0。总输入 = 两种输入之和（冻结副本 423 对相邻调用里 280 对满足「下一次的缓存读 = 上一次的总输入」，见 `../sessions/2026-11-26-agy-p3-ref.md` §二）。
- 三个 token 字段都没有的 `PLANNER_RESPONSE`（包括三个都超过下面的上限的）不是调用：不进 `agy_calls`、持久库和任何合计，只计入 `CallCounts.without_usage`，照 Codex「只按用量记录入账」（决定 30，ref 同一口径）。没有 `step_index` 的也不是调用（没有键，没法去重），计入 `unkeyed`。两种计数都记在读取位置的 `carry.calls` 里。有字段、缺一个字段的按 0。测试：`agy::usage` 的单元测试，以及 `tests/agy_usage.rs` 第一个测试里 u_main 的 step 8。
- token 数的上限照 Codex（`codex/usage.rs::count`）：超过 `1 << 40` 的当作没有这个字段（不截到上限），在 `agy/transcript.rs::Line::parse` 读入时就去掉，所以 `messages` 的 token 列和回合卡也看不到它；三个都超过的响应不是调用。没有上限时，一条接近 i64 上限的数会让持久库小时表的 `sum()` 溢出，之后每次扫描都失败，连 Claude、Codex 的新会话也写不进索引（agy-p3-review I1）。
- `model` 为 null 或没有这个键：token 照记，模型未知（表里存 NULL，账本的小时表和分组存 `''`）。
- `turn` 是这次调用之前日志里 `USER_INPUT` 的条数，第一条输入之前为空（与参考脚本相同）。
- 调用与 `messages` 行在同一遍读取里得到（`index/agy_transcript.rs::read_lines`），不为用量再读一次日志。

### 7.2 索引

- `agy_calls` 一次调用一行，主键 `(session_id, step_index)`，按这个键增改、**不删**（与 Codex 的 `codex_calls` 不同）：日志被截短、改写、换成收藏副本、会话被 agy 清理，之前读到的调用都留着；同一 step 再读到时以这次为准，没时间的不抹掉已知时间。
- 行的用量列（`tokens_*`、`cost_usd`、`unpriced_models`、`context_*`）和 `session_model_usage` 只由 `Db::refresh_agy_usage` 写（`index/agy_usage.rs`），算的是这行计入的调用：自己的，加上 `usage_owner` 指向它的行的。
  - 分组用 Claude 的格式：一个模型一组，按 agy 写的原始名（未知为 `''`），`fast` 恒为 0；总输入超过这个模型自己的长 prompt 门槛的单独一组（`pricing::agy_long_prompt`：Claude 的模型照 Claude 的规则是 `LONG_PROMPT` = 100,000，Gemini 和其他模型没有长档、从不单独成组）。持久库读出的小时行（`AgyLedger::usage`）用同一条规则。
  - 价格（7.6）：每次调用经 `cost::agy_call_cost` 计价，行的 `cost_usd` 和每组的 `cost_usd` 是有价调用的和；没有价的模型按原始名进 `unpriced_models`（没有模型记 `""`，决定 29），一行全没有价时 `cost_usd` 为空，不是 $0。
  - Ctx 只看这行自己的调用：`context_tokens` 是最后一次（按 step）的总输入，`context_peak` 是最大的，`context_model` 是最后一次的模型（原始名）。比例 = `context_tokens` / `pricing::agy_window(context_model)`（`SessionSummary::context_ratio`），显示时算，不存表；窗口未知时为空。
  - 行被写过（`upsert_session` 会覆盖 context 列）就重算一次，事件在重算后只发一次。
- 归属（决定 25，照 Codex）：从行的父会话往上走，下一个是已知会话而且还没走过才继续，停下的那个就是 owner，写进 `sessions.usage_owner`（自己时为空）。
  - 父会话：agy 还有的会话用行的 `parent_id`（状态库的列、`conversation_parents`、`raw_summary` 17.5；收藏行是包里的）。agy 已经没有的会话（已删除的行、原件被清理的收藏）先用持久库 `owners` 记下的 owner，没有再用索引里存的 owner，都没有（或是自己）才用行记的 `parent_id`（持久库的元数据、收藏包）。所以持久库损坏、会话元数据丢了之后，它们仍归原来的 owner，不会被下一次扫描改归自己、再用 `Record::Read` 覆盖 `owners`（agy-p3-review I6）。
  - 已知会话：索引里有行，agy 持久库这个根下有它，或者持久库的 `owners`、索引的 `usage_owner` 把用量记在它名下。持久库的 `owners` 不带根，所以一份持久库见过两个根时（换过 `ASM_AGY_DIR`、测试根没换 `ASM_DB`），另一个根的会话也算已知，这个根的子会话可能归到它名下。ref 只认这个根下会建行的会话，单根时两边相同（agy-p3-review I10）。
  - 父会话不认识的是孤儿，算自己；之后 agy 有了这个父会话，下次扫描就改归它（`AgyUsageScan::regrouped`）。两个会话互指时互为 owner，每次调用在账本里仍只算一次；表里两行各显示自己加对方的。
- 恢复：一行的调用比 agy 持久库少（agy 清理了会话、索引重建、另一个索引读得更多），扫描前就从持久库取出这行的全部调用，写事务里先写它们、再写这次日志读到的（日志为准），报告 `restored`。读了 agy 根的扫描这样做；没读到根（agy 被卸载，只剩收藏）时，持久库已经存在也这样做（agy-p3-review I2），没有就不新建。补回的 token 也按上限过滤（`AgyLedger::calls`）：27 版开发版照原值记进持久库的超大数，日志没了以后补回时记为 0，和现在读日志的结果相同。三个都超过的响应仍是一次调用，因为持久库算它，索引的调用数要和持久库一样，不然每次扫描都会再补一次（agy-p3-review I11）。持久库里的原值不改。
- 索引重建（版本不符、`clear_index`）前先把 `agy_calls` 抢救进持久库（`salvage_agy_usage`，同 Codex）。

### 7.3 持久库的用量（版本 2）

- `responses`：一次调用一行，主键 `(conversation_id, step_index)`，不带 `source_root`（同一会话复制到另一个根，调用相同），存 `turn`、`ts`、`model`、三种 token、`seen_at`。只增改不删。
  - 分叉的副本：同一会话在两个根（两个 `HOME`）里各自续写，分叉后两边的 step 号从同一处往下编，同号的调用不同。这时后读到的覆盖先读的，账本只留一份；一边比另一边多出来的 step 也记在这个会话名下，所以合起来既不是哪一边的，也不是两边之和。只有用户在两个 `HOME` 里恢复同一会话才会这样，不处理。一个索引一次只装一个 agy 根，换根走 `RootsChanged` 和重建；Codex 的 `responses` 也只按 `(thread_id, response_id)` 存。
- `owners`：会话 → owner 和它名下的父会话，以最后一次记录的索引为准。
- `usage_hourly`：按 owner、UTC 小时、模型（未知为 `''`）、是否子会话汇总；某个 owner 的调用或名下会话变了，就在同一事务里从 `responses` 重算这个 owner 的行。
- 写入顺序同 Codex：`Db::transaction` 先写 Claude 的账本、再 Codex 的、再 agy 的，最后提交索引。agy 持久库被别的进程锁住时整次扫描按 busy 失败，索引不动，下次扫描重读这些调用；没有要记的调用时不碰持久库。损坏时改名为 `usage-ledger-agy.corrupt-<时间>.sqlite`、新建一份，用量从索引补回（每次打开索引后第一次读 agy 时也补一次 `reconcile_agy_ledger_once`）；会话元数据由下次扫描补回，已被 agy 清理的会话的元数据补不回来（P1 起就是这样），但它们的 owner 随用量从索引补回，之后照它归属（7.2）。
- 读出：`Db::agy_ledger_usage(ids)` 给 Claude 格式的 `SessionUsage`（id 是行键 `agy:<owner>`），小时、模型、`sub`、`long_prompt` 从 `responses` 现算，元数据取各根里最新的那条会话记录。它的小时行要用 `pricing::agy_price` 计价（`usage::hour_totals(h, &pricing::agy_price)`、`UsageData::totals_with`），用 Claude 的 `pricing::price` 会全算成未计价。界面怎么用它见 §7.7。

### 7.4 收藏

- 收藏行的调用 = 收藏包副本里的调用 ∪ 原件日志里的调用，都记在这行的 ID 下。副本是原件的前缀，step 相同的调用相同，所以 agy 还有原件时等于原件的，原件没了时是副本的，加上之前读到的、持久库里有的。
- 原件日志从 `agy_original_marks` 接着读；不再是收藏的行，原件的读取位置删掉。

### 7.5 验证

- 行为测试：`tests/agy_usage.rs`（fixture `agy_usage/`，`gen_fixtures.py::agy_usage_main`，数字都在生成脚本里手算过）、`tests/agy_pricing.rs`（计价、窗口与换模型，fixture `agy_pricing/`，`gen_fixtures.py::agy_pricing_main`）；差分测试在 `index/agy_transcript.rs`（分几次读的调用 = 整份读的）。
- 参考实现：`scripts/agy-usage/expected_usage.py`，`--ledger` / `--index` 逐调用比对账本和索引（用法在 `../sessions/2026-11-26-agy-p3-ref.md` 文末）。冻结副本上 453 次调用 0 差异，会话行的合计、Ctx 分子和模型分组也一致（`../sessions/2026-11-26-agy-p3-ingest.md`）。改入账规则时两边一起改。
- `asm` 在 P1–P3 期间不输出 agy 的用量（决定 8，`tests/agy_usage.rs::asm_output_is_the_same_with_or_without_agy_s_usage`）。

### 7.6 估价与窗口（agy-p3-price）

- **基础名**：`pricing::agy_base_model` 只对 agy 的名字剥掉末尾一个努力档后缀（`-low` / `-medium` / `-high` / `-xhigh` / `-max`；剥完为空的不剥，`-highest` 这类不剥）。Codex 也有以 `-max` 结尾的型号，Claude 的 `pricing::normalize` 和 Usage 视图的模型名照旧（决定 24）。表里、分组、`unpriced_models`、`context_model` 存原始名；价格、长档、窗口和换模型的主模型按基础名。
- **单价**（`pricing::agy_price`，出处与核实日期见 `../refs/gemini-api-pricing.md`）：Gemini 4 Neon / Hydrogen / Carbon / Argon、3.8 Flash、3.5 Flash-Lite 用 Gemini API 的 Standard 价；Carbon、Argon、3.8 Flash 一律用翻倍后的新价，不按调用日期选（决定 26）；Gemini 没有长 prompt 档。`claude-*` 的基础名查 Claude 的价格表（`claude-opus-5-5-high` 就是 Opus 5.5 的价，Haiku 5.5 超过 100,000 按高档）。GPT-OSS 120B、orchestrator、Hydrogen 的 sonar / tiered、Claude 的 thinking 型号、没有模型的调用都没有价。agy 不记缓存写入、没有 fast，一次调用要么三项都按价算，要么整次没有价，没有「部分估价」的调用。
- **窗口**（`pricing::agy_window`，和价格分开）：Neon 512,000、3.8 Flash 256,000，用 agy 自己在 `gen_metadata` 里记的数（决定 24、29），不用 API 的 1,048,576；Hydrogen / Carbon / Argon 1,048,576，GPT-OSS 120B 131,072（有窗口没有价）；Claude 的查 Claude 的表；其他（含有价的 3.5 Flash-Lite）未知。不读 Claude Code 的模型目录：那是 Claude Code 的窗口。窗口在显示时查，改窗口不用重建索引；改单价、模型名映射或长档门槛要提升 `SCHEMA_VERSION`（金额存在索引里）。
- **覆盖与换模型**：`cost::agy_coverage(&row.model_usage)` 给一行的估价、有价调用数和没有价的调用数（`complete_usd` 只在全部有价时有值，同 Codex 的「部分估价」写法）。`cost::compare_agy(&Db::agy_counted_calls(..), target)` 逐调用换算：主模型是已知金额最高的基础名（同一模型的各努力档算一个），这些调用按目标的价和目标自己的长档重算（Neon 一次 120,100 的 prompt 换成 Haiku 5.5 时按高档），其他调用保持原价或保持未知，两边都带覆盖数；目标没有价时换过去的调用为未知；没有任何有价调用时返回空。不用 Claude 的 `cost::compare`：它把没有价的其他模型当 $0，长档标记也是按原模型而不是目标算的。
- **对账**：`scripts/agy-usage/expected_usage.py --index` 的 `index.sessions.cost_usd`、`index.sessions.unpriced_models`、`index.session_model_usage.cost_usd` 三项比这里的金额（容差 1e-9）。

### 7.7 界面（agy-p3-app）

金额的写法同 Codex：全部有价时照显示，只有正的已估金额带 `*`，其余（没有有价调用）是 `—`，从不把没有价的调用算成 $0。

- **会话表**（`model.rs::from_summary`）：Cost 来自 `cost::agy_coverage(&row.model_usage)`；Tokens 同 Claude 的写法（`in` 是未读缓存的输入），没有缓存写入那一项；In / Hit / Hit% 的总输入 = 未读缓存 + 缓存读（`AgyCall::input_total`），算的是这行计入的调用（含子会话的，所以和回合卡上只算自己调用的命中率在父会话行上不同）；Ctx 用 §7.6 的窗口；主模型是已知金额最高的基础名（同金额取调用多的），Model 过滤和 Usage 一样按基础名。没有调用的行（没有日志、日志里没有用量）各列是 `—`。
- **合计**（`table.rs::recompute`）：`usage_owner` 指向另一行、而那一行也显示着时跳过（同 Codex）；两行互为 owner（决定 25 的环，每行都含对方的调用）时只跳一行，所以只算一次（Codex 的规则在这里两行都会跳）：保留计入调用多的那行，一样多时保留 key 小的（决定 33）。环上再挂子会话时（core 的 `owner_of`：a↔b，c 归 b），只有 b 含 c 的调用，按 key 取会漏掉 c。环的两边都挂子会话时（a↔b，c 归 b，d 归 a），两行各计 3 次调用、一共 4 次，保留哪一行都会少算一个子会话的调用，这条规则修不了；Usage 视图按持久库的 owner 每次调用只算一次，不受影响。agy 写不出这种数据（复核 B2），不处理。显示着的 agy 行有一行金额不全（`*` 或 `—`）就给合计带 `*`；有 agy 或 Codex 的估价时，Claude 的未计价调用也让合计带 `*`。
- **Metadata**（`detail.rs::agy_usage_lines`）：API 估价（带「estimated subtotal · N calls unpriced」）、子会话写「Counted under <父会话>」、Tokens、Context（带模型）、每个原始模型一行（调用数和金额，没有价写 `no price`）；有调用但已经没有日志时写「Its log is gone: this usage is what ASM recorded from it before」（agy 删掉的会话、日志文件被删的会话）。
- **Cost tab**（`cost_tab.rs::render_agy_cost`）：store 线程取 `Db::agy_counted_calls`（`StoreRequest::AgyCost`），按原始模型列调用、token 和覆盖，子会话的调用数单列一句；比较用 `cost::compare_agy`，目标列表是 `pricing::GEMINI_MODELS` 加 Claude 的 `CURRENT_MODELS`，单价提示用 `pricing::agy_price`，默认比 `gemini-3.8-flash`（`DEFAULT_AGY_COMPARE_MODEL`）。
- **Usage、Today、菜单栏**（`usage_data.rs`）：store 在 `Loaded` 后发 agy 持久库的全部用量、每次扫描后发写过的 agy 行和它们 owner 的用量（`StoreEvent::Usage` 的 `agy`）；只有持久库文件已经存在才在启动时读，没有 agy 的机器不会多出这个文件。小时行用 `usage::hour_totals(h, &pricing::agy_price)` 计价，进 `UsageTotals.agy`（Claude 格式的 `Totals`，未计价调用数在 `unpriced_responses`）。Source 可选 Antigravity，也可三来源混看；有 Codex 或 agy 的调用时卡片、模型表、项目和会话榜单、图表、Today 与菜单栏都按「估价 + 覆盖」显示（`UsageTotals::estimated`），只有 Claude 时和以前一样。Share 的口径三个来源共用一条规则（决定 32，`UsageTotals::shares`）：没有缺口时占总额（`Whole`）；缺口全是整次没价的调用时（`Priced`），模型表、钱花在哪、项目表的 Share 都占已计价小计，没有一次有价调用的那项写 `—`，这三块标题旁写「shares of priced calls」，钱花在哪的脚注写「the calls without a price are left out」，Cost 卡的涨跌比两段的已计价小计、后面写「on priced calls」，Calls 卡写「$x per priced call」（已计价小计 ÷ 有价调用数）；有部分估价的调用时（`Unknown`，只有 Codex 缺输入拆分会这样）Share 全写 `—`、Cost 卡不比涨跌、Calls 卡不写金额。上一段时间有部分估价时同样不比涨跌。调用数是 1 时写「1 call」（`usage_data::count_calls`，Codex 和 agy 共用）。模型按基础名分组（显示名用 `pricing::display_name`，`claude-opus-5-5-high` 显示为 Opus 5.5），图表按实际出现的模型堆叠。agy 的 owner 算 CLI 会话，项目按路径。
- **抽屉与下钻**：Usage 里点 agy 会话在抽屉打开（行键 `agy:<id>`），标题和 `↗` 回会话表（`active_ids_in` 的 agy 分支按基础名比模型）。agy 删掉的会话还有行（History），用量照常；只有持久库有、表里没有的 owner 在抽屉里显示账本里的用量（同 Codex 的 ledger-only）。

## 8. 缓存读取下降（P3，agy-p3-cache）

agy 的日志只记缓存读（没有缓存写、TTL、请求设置、压缩、回滚），所以和 Codex 一样只报「读取下降」这个观察，不说「重建」，也不像 Claude 那样给原因归因。

- **判定**（`agy/cache.rs::diagnose`，详情面板和缓存报告共用这一处）：一个会话自己的调用（`Db::agy_calls`，没有用量的响应不是调用，决定 30）按 `step_index` 排序，每次调用和它前一次比；前一次的缓存读比这一次多 `MIN_DROP`（10,000）或以上就是一次下降，记少读了多少。两次都有模型、基础名（`pricing::agy_base_model`，不是 `normalize`）不同时记「换了模型」：同一模型的不同努力档不算换。下降紧跟换模型时原因是 `model_switch`，其他都是 `unknown`，不按时间间隔猜（agy 没有 TTL 记录）。
- **子会话不比**（决定 25，同 Codex 只比主线程）：有父会话（父会话不在的孤儿也算）、`nesting_depth > 0`、或用量记在别的行名下（`usage_owner` 不为空）的会话不比，`AgyCache.main = false`；它的调用照样列出、算命中率。三个条件各自挡得住，也各有测试：fixture 的孤儿 0x73 只有父会话、0x74 只有嵌套；只剩 owner 的是 agy 清理过、持久库又丢了元数据的子会话（行上没有父会话、不嵌套，用量仍归父会话，`tests/agy_usage.rs::a_subagent_only_history_names_keeps_its_owner_after_a_damaged_ledger_and_a_new_index`）。
- **不存表**：结果只由调用决定，每次要用时现算（`Db::agy_cache` 在一个读事务里取主会话标记和调用），`SCHEMA_VERSION` 不变。agy 清理日志后从持久库补回的调用（7.2）也照样判定；参考脚本读不到已删的日志，那部分不比。
- **回合卡**（app `conversation.rs::add_agy_cache`，读取线程在 `Built::Agy` 后调用，两条读取通道一样）：调用按 step 放到它那条 `PLANNER_RESPONSE` 所在的卡上（`Conversation.agy` = `AgyReading::response_cards`，读日志时记下），不按回合号：系统消息、错误开的 AUTO 卡上的调用回合号是前面的输入数。每张卡一行 `Cache hit 95.5% · 149k read / 156k input`，下降一行 `Cache read drop · call 2 · 10000 fewer tokens · cause unknown`（`call N` 是卡内第几次调用），换模型另起一行 `Before call 1 · model changed from A to B`；换模型后的下降行末写 `· after a model change`（下一行就是换模型这个观察），其他下降写 `· cause unknown`。卡片上方一条说明：有下降时「N cache read drops … across M comparable call pairs」加 agy 只记缓存读的范围说明；没有下降、没有可比的调用对、没有调用、子会话各有一句；日志为空时不加（空日志的说明已经够了）。日志里找不到卡的调用（收藏副本早于这次调用）列在上方，带回合号和会话内第几次调用。字段 `cache_read_stats` / `cache_read_notes` 与 Codex 共用（原名 `codex_cache_*`）。
- **缓存报告**（`Db::query_cache`）：Claude 的调用和重建照旧在 `totals` / `sessions` / `groups`，agy 的读取下降另放在 `CacheReport.agy`（`ReadDropReport`：调用数、总输入、缓存读、命中率、可比对数、下降数、换模型的下降数；没有可比对时下降数为空，表示「没有数据」而不是 0）。每行只算自己的调用，按调用时间过滤（没有时间的调用只在不限时间时算），`--model` 按基础名比，按天 / 项目 / 基础名分组。Codex 的读取下降仍由 `asm cache` 自己汇总（`bin/asm/cache_codex.rs`）。`asm cache` 在 P4 前把 agy 行挡在外面，输出与有没有 agy 数据无关（决定 8，`tests/agy_cache.rs::asm_cache_is_the_same_with_or_without_agy_s_drops`）。
- **验证**：行为测试 `tests/agy_cache.rs`（fixture `agy_cache/`，`gen_fixtures.py::agy_cache_main`，带固定种子的性质测试）和 app 的 `conversation.rs` / `store.rs` 测试。冻结副本上与 `expected_usage.py` 的 `drops.tsv` 逐条相同（2 次，都是 unknown），38 行的可比对数和下降数也相同（共 423 对），用 ignored 测试 `real_index_drops` 导出比对（`../sessions/2026-11-26-agy-p3-cache.md`）。冻结副本没有换模型的会话，换模型只在 fixture 上验证。
- **已知差异**：Rust 的 `AgyCall` 分不出缺字段和 0（缺的按 0，7.1），ref 遇到缓存读未知的一对就不比。agy 实际总是写齐三个字段，冻结副本上两边相同。

## 9. CLI 查找与阅读（P4，agy-p4-find）

`asm` 的 `search`、`projects`、`session`、`transcript` 跨三来源工作（契约在 `skills/asm/references/cli.md`）：

- **全局参数与排除**：`--agy-dir DIR` 覆盖 `AgyDir::from_env()` 的根；`--provider claude|codex|agy` 在 ID 查找、计数、截断之前过滤；`ANTIGRAVITY_CONVERSATION_ID` 在 `search` 和 `projects` 中自动排除当前 agy 会话（多个环境变量同时存在时各自按来源排除，`--include-self` 恢复，显式 `session` / `transcript` 忽略）。
- **搜索**：文本模式走索引（与界面同源）；含工具类或 `--regex` 时由 `search/agy_sessions.rs` 并行把可用日志整份读入内存（不 mmap，决定 20 S3），使用 `Prefilter::for_agy_cli` 预过滤并走 `agy::conversation::session_items`（与回合卡、详情 `hit_places` 共用组装），行上命中数与界面详情一致。
- **会话卡与项目**：`projects` 按真实路径归并三来源；`session` 给出 agy 的 `agy --resume` 或置灰原因、按基础名取的主模型（`cost::agy_primary_model`）、不含空名的模型列表、agy 窗口、工具计数（无日志为 `null` / `—`，有日志无调用为 `{}` / `0 calls`）、估算费用覆盖与 `*` 标记、以及无日志 / 仅 `history.jsonl` 后续提示的说明。
- **无索引导出与阅读**：`transcript` 按内容识别 agy 日志（`agy::transcript::is_agy_log`）和收藏包（`agy::snapshot::transcript_at`），不建 ASM 索引；ID / 前缀解析由 `index::agy_transcript_candidates` 合并收藏包、状态库、`brain/`、`history.jsonl` 和索引同目录的 agy 持久库（`AgyLedger::read_existing`：文件在才读、只读连接，不建、不迁移、不隔离；更新版本或损坏的当作没有；按规范化根取行，agy 根整个不在时也读，所以决定 14 保留的已删除行和 `session` 一样参与解析，选中后报删除原因），收藏包对完整 ID 和前缀都优先于原件，跨来源碰撞时报歧义；候选跨来源且有 agy 数据时，文本末行提示 `--provider`（`LookupError::Ambiguous.source_hint`，`session` 按 `SourceScope.show_agy`，`transcript` 按有没有 agy 身份；只有 Claude + Codex 时报错文字与 `92e8312` 相同）；完整导出与界面「导出 TXT」逐字相同，`--outline` / `--turns` / `--grep` / `--thinking` / `--tools` 由 `agy::conversation::read_transcript_with` 复用 `transcript::reading::Reader`（首个编号回合之前的自动内容进 `<automatic>`）。
- **兼容**：不含 agy 数据且未指定 `--provider agy` 时，不输出 agy 拆分字段（`sessions_by_provider.agy`、`meta.scan.agy_files`），与 `92e8312` 保持逐字一致。`cost` / `cache` / 收藏 / `index` / `stats` 见 §10。

## 10. CLI 用量、缓存与管理（P4，agy-p4-usage）

`cost`、`cache`、`favorite` / `unfavorite`、`favorites-dir`、`index`、`stats` 也跨三来源（契约在 `cli.md`）：

- **范围**：agy 的部分（行、合计、JSON 的 agy 字段）只在 agy 在范围内时输出：索引里有 agy 会话或 `--provider agy`，且没有选别的来源（`SourceScope::agy_in_scope`）。所以 `--provider claude|codex` 的输出与有没有 agy 数据无关；只有 Claude + Codex 时与 `92e8312` 逐字相同（compare.sh a 遍）。Codex 的部分（`cache` 的统计行、`stats` / `index` 的 `codex:` 行）同理只在索引里有 Codex 会话或 `--provider codex` 时出现（`SourceScope::show_codex`）。
- **cost**：agy 行的金额是 `sessions.cost_usd`（P3 的 `refresh_agy_usage`，含它拥有的子代理调用），覆盖由 `cost::agy_coverage(model_usage)` 按调用数算；没有公开价的模型按名字和调用数列出（无名为 `unknown model`），全部未计价显示 `—`、部分计价带 `*`。主模型（行上的模型列、`--as` 换掉的那个）是 `cost::session_model`：有用量时是 `agy_primary_model`（已计价金额最高的基础模型，并列时有价的优先、再比调用数，与 `compare_agy` 的源一致），没有可计的用量时退回 `s.models` 里第一个非空名字的基础名；界面 `SessionRow.primary_model` 调同一个函数。`--as` 用 `compare_agy`：Gemini 目标只在 agy 在范围内接受，并让 Claude / Codex 的假设金额不可用；OpenAI 目标反过来让 agy 的不可用。`--compare` 里 agy 没有客户端金额，算 missing record；`--windows` 跳过 agy 并计数，Codex 不在范围（索引里没有 Codex 行，或 `--provider` 选了别的来源）时不写 Codex 那半句（`SourceScope::codex_in_scope`，同 `cache` / `stats`）。子代理行列出自己的调用，但 `included_in_totals` 为 false，合计里只在父行算一次。
- **cache**：总览由 `Db::query_cache` 的 `CacheReport.agy` 给出（`index/cache_query.rs::visit_agy`：每次调用按自己的时间归入范围和本地日，配对按后一次调用；`--model` 按基础名比，Claude 模型带不带 `claude-` 都认）；每个会话只算自己的调用（子代理不并入父会话，与 `cost` 不同），子代理不比较、`read_drops` 为 null。ID 模式读 `Db::agy_cache`（与回合卡同一份诊断），`conversation call N` 是整段对话里的序号；界面回合卡上的 `call k` 是卡内序号，按回合和 step 对应。下降的原因只有换模型与未知，没有重建、重建花费和缓存时长。没有一次调用时（比如 `--model` 选了 agy 没跑过的模型），文字里的读与输入写 `—`（同 Codex），JSON 仍是 0、命中率 null。
- **收藏**：`favorite` / `unfavorite` 三来源解析 ID（跨来源碰撞报歧义，有 agy 数据时末行提示 `--provider`）；agy 用 `agy::snapshot::save` / `remove_generation`，原件已不在时最后一份副本要 `--yes`（`agy::snapshot::original_exists`）。`favorites-dir` 一起迁移 `claude/`、`codex/`、`agy/` 三个命名空间，`moved` / `skipped` 计入 agy 包。
- **index / stats**：每来源一行，agy 的 files 是已索引的对话日志数（`Db::agy_log_count`），missing records 含仅 `history.jsonl` 和 agy 已删除的行。`index` 在这次扫描没读全 agy 时，`agy:` 行末尾带状态说明（锁、只读到日志、目录读不了；括号里的原因与状态栏同词，都出自 core `AgyState::unread_reason`，锁的说法是 `its database or the agy ledger is locked`），没有 agy 行也出现；目录不在或一份 agy 记录都没有（决定 40）时只在有 agy 行时说明（`its folder is missing` / `its folder holds no agy records`），没有 agy 行就与无根逐字相同。

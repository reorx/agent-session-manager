---
created: 2026-11-25
tags:
  - agy
  - antigravity
  - data-format
  - sqlite
---

# Antigravity CLI（agy）会话数据格式与 ASM 的读取规则

本文记录 Antigravity CLI（`agy`，cli-1.5.16）在本机保存会话的位置、ASM 读哪些字段、怎么把它们变成会话表的一行。Claude 和 Codex 的对应文档分别是 [Claude 数据格式](claude-session-data-format.md) 和 [Codex 数据格式](codex-session-data-format.md)。依据：`agy-p1-probe` 的隔离实测（`../sessions/2026-11-25-agy-p1-probe.md`）、`agy-p1-core` 在冻结副本上的对账（`../sessions/2026-11-25-agy-p1-core.md`）；方案见 `../plans/2026-11-24-agy-integration/sessions.md`。代码在 core `agy/`（读取与持久库）、`index/agy.rs`（建行、增量与降级），行为测试是 `crates/core/tests/agy_sessions.rs`。

P1 接入会话发现、元数据与恢复命令。P2 接入 `transcript_full.jsonl` 对话阅读、搜索、导出与收藏快照；P3 接入用量入账与缓存观察；P4 接入 CLI 参数与 skill。

## 1. 数据源

agy 根的解析顺序：`ASM_AGY_DIR` > `ANTIGRAVITY_APP_DATA_DIR` > `~/.gemini/antigravity-cli`（`agy::paths::AgyDir::from_env`）。注意 `ANTIGRAVITY_APP_DATA_DIR` 只是 `agy` 注入给子进程的输出变量，对 `agy` 本身不是输入（换目录只能改 `HOME`）；它仅帮助在 `agy` 子进程内运行的工具定位当前目录。

| 位置 | 内容 | ASM 怎么用 |
|---|---|---|
| `<根>/conversation_summaries.db` | WAL 模式 SQLite：`conversation_summaries`（一会话一行）、`conversation_parents`（当前实测为空）、`conversations_fts`（虚表，不碰） | 会话清单与元数据的主来源 |
| `<根>/annotations/<id>.pbtxt` | 单行 protobuf text format：`title:"<标题>"` | `conversation_summaries.title` 为空时的标题兜底 |
| `<根>/brain/<id>/.system_generated/logs/transcript_full.jsonl`（备选 `transcript.jsonl`） | 完整对话 JSONL（P2 解析正文、P3 解析用量） | P1 探测存在性、文件大小、mtime、Finder 定位，并流式计数 `type == "USER_INPUT"` 行作为 Prompts 数（按大小 + mtime 缓存，文件未变不重读）；状态库读不了时降级扫描此路径建行 |
| `<根>/conversations/<id>.db` | 单会话内部 protobuf 状态库 | 仅探测文件存在性（`agy --resume` 的必要条件），不解析内部 protobuf |
| `<根>/history.jsonl` | `{display, timestamp（毫秒）, workspace（普通路径）, conversationId?, type?}` | 过滤 `type == "slash_command"` 和无 `conversationId` 的行，补后续提示与输入历史行 |
| `<根>/presence/<id>.lock` | 运行时进程持有的 flock 文件（退出后残留 0 字节） | **不探测**（决定 13：取 flock 可能干扰正在启动的 `agy`） |
| `<根>/cache/conversation_metadata.json` | 滞后的元数据缓存（缺最新会话、无创建时间与分支） | 不读 |

规模（冻结副本 `agy-base/fz/agy/`，2026-11-25 15:14）：`conversation_summaries` 38 行（0 步空会话 6 行、无日志 7 行、有 `transcript_full.jsonl` 31 行、有 `annotations/*.pbtxt` 17 个）；`conversations/*.db` 38 个；`history.jsonl` 31 行（其中带 `conversationId` 且非斜杠命令的 16 行，覆盖 9 个会话，全部都在状态库里）。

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
- **标题与输入**：标题优先 `conversation_summaries.title` > `annotations/<id>.pbtxt`；两者皆空时 `title = None`，界面由 `display_title()` 回退到 `first_prompt` 首行。`first_prompt` 取 `preview`，为空时回退 `history.jsonl` 首条。`last_prompt` 来自 `history.jsonl` 末条。P1 的 `user_msg_count`（决定 15）优先取 `transcript_full.jsonl`（备选 `transcript.jsonl`）中 `type == "USER_INPUT"` 的行数（经 `memchr` 预过滤、只解 `type` 字段，按 `agy_sessions` 中的路径 + 大小 + `mtime_ns` 增量缓存，文件未变不重读）；无 transcript 时退回 `history.jsonl` 关联行计数（只是后续提示：`preview` 不空、即知道首条提示时再加一，schema 25，复核 C11），并在持久库保留上次记下的数（`step_count` 单存于 `AgySession::step_count`；P2 改为与正文回合规则同一套解析得出）。
- **时间**：`started_at` 依次取 `raw_summary.7`、`last_user_input_time`、`last_modified_time`、`history.jsonl` 首条有效时间；`updated_at` 依次取 `last_modified_time`、`last_user_input_time`、`raw_summary.7`、transcript mtime、`brain/<id>` mtime，皆无为 `0`。
- **Kind**（`session::SessionKind::of`）：已删除/仅历史行 → `History`；`parent_id` 非空或 `nesting_depth > 0` → `Subagent`（不依赖空的 `conversation_parents`）；其余 → `Cli`。`agent_name` 与 `agent_role` 留在 `AgySession` 供 Metadata 展示。父会话的 `subagent_count` 为指向它的子会话数。
- **运行状态**：照 `conversation_summaries.status`（`CASCADE_RUN_STATUS_IDLE` / `CASCADE_RUN_STATUS_RUNNING`）与 `not_fully_idle` 原样保存，不探测 `presence/*.lock`（`agy` 被强杀后可能残留 `RUNNING`）。
- **定位与阅读**：P1 中 `Locator::reader()` 返回 `Reader::Unsupported`；`Locator::unreadable()` 对历史行返回 `Unreadable::Deleted`，对无 transcript 日志的行返回 `Unreadable::NoTranscript`，调用方统一走 `Locator::unreadable_reason()` 或 `Unreadable::reason_for(Provider::Agy)`（`.reason()` / `Display` 保持 Codex 默认文案）。`Locator::reveal_path()` 指向 `transcript_full.jsonl`（备选 `transcript.jsonl`），绝不指向全局的 `conversation_summaries.db`。
- **恢复命令**（`session::agy_resume_command` 与 `Locator::resumable` 共用同一套判定）：
  - 必要条件：非 `History` 行、`conversations/<id>.db` 存在、原始 ID 是标准 8-4-4-4-12 UUID、且当前 `AgyDir::is_default()` 为真（规范化比较等于 `~/.gemini/antigravity-cli`）。扫描时已把 `resume_blocker` 写入行，`Locator::resumable()` 与 `agy_resume_command` 始终一致；缺少任一条件都会被拦截，因为 `agy --resume` 找不到会话时不报错而是静默新开一个会话。
  - 格式：单工作区（`workspaces.len() <= 1`）且 `cwd` 存在时给 `cd '<cwd>' && agy --resume <id>`（经 `shell_quote` 转义空格与单引号）；工作目录缺失或多工作区时省略 `cd`，直接给 `agy --resume <id>`。
  - 不可恢复时返回 `ResumeBlocker`：`Deleted`、`NoRecord`、`NotAThreadId`、`NotDefaultRoot`（agy 一律走 `ResumeBlocker::reason_for(Provider::Agy)`，`.reason()` 保持 Codex 默认文案；agy 不用 `NoDirectory` / `DirectoryGone`）。

## 4. 增量、并发与降级

- **指纹增量**：`prepare` 在写事务外读 agy 文件，`write` 在同一写事务内用 FNV-1a 64 对比整行 JSON 指纹（`agy_sessions.fingerprint`），无变化时零重写、不发 `ScanEvent::Session`。
- **计数并发**：索引 `meta.agy_version` 与持久库 `meta.observed` 各自单调递增，不依赖墙钟。`prepare` 读文件前先读两个计数，写入时比对：索引计数变了则 `superseded = true`（不写索引也不记持久库）；持久库计数变了则 `ledger_superseded = true`（索引照写、持久库不记）。每次成功记持久库都把 `observed` 加一（哪怕没有行变化）。
- **缺失、不可达与被锁**：
  - agy 根不存在：`AgyState::NoRoot`，安静跳过，不打开也不创建 `usage-ledger-agy.sqlite`。
  - agy 根无法解析（上层目录无权限）：`AgyState::Unreachable(原因)`，保留既有 agy 行与 `agy_root`，Claude 和 Codex 照常扫描。
  - 状态库或 agy 持久库被锁：读阶段被锁记 `AgyState::Locked`、既有 agy 行不动；写阶段记持久库被锁时索引照写并记 `ledger_locked = true`；两种情况 Claude 和 Codex 均照常提交。
- **状态库降级**：`conversation_summaries.db` 缺失或损坏时记 `AgyState::Degraded(原因)`，扫描 `brain/<id>/.system_generated/logs/transcript[_full].jsonl` 补充索引里尚不存在的行（`AgySource::Transcript`），不修改也不删除既有行。
- **侧文件暂缺**：索引或持久库已有来自 `annotations/` 的标题或来自 `history.jsonl` 的输入时，对应文件/目录暂时消失或不可读会保留既有标题/输入，不覆盖持久库标题，也不删除任何行。
- **重建与换根**：`Db::clear_all` 保留 agy 行及所在项目，将 `agy_root` 转存为 `agy_root_before_rebuild` 并把 `agy_version` 加一；下次扫描收尾时同根复用、换根清旧行。非重建扫描遇到不同 `agy_root` 报 `RootsChanged`。
- **被清理的会话（决定 14）**：因为 `agy` 首条提示不带 `conversationId`，绝大多数会话在 `history.jsonl` 里没有可关联行。因此凡 ASM 见过（`usage-ledger-agy.sqlite` 里有、且 `source_root` 属于当前根）的会话从 `conversation_summaries.db` 消失后，都转为已删除的 `History` 行（`AgySource::Ledger`、`ResumeBlocker::Deleted`），保留持久库记下的项目、标题、首条提示与时间；`history.jsonl` 里有其后续提示时补上输入；从未见过且 `history.jsonl` 里也没有的不建行。

## 5. ASM 的 agy 持久库

`usage-ledger-agy.sqlite` 位于索引同目录（`claude::paths::agy_ledger_path`），app 与 `asm` 的索引共用，结构在 `crates/core/src/agy/ledger.sql`（`PRAGMA user_version = 1`，`AGY_LEDGER_VERSION = 1`）。

- `conversations` 表主键为 `(source_root, id)`（规范化 agy 根 + 原始 ID，防止多根共用持久库时互相覆盖），存：`project_path`、`cwd`、`title`、`first_prompt`、`started_at`、`updated_at`、`model`、`git_branch`、`user_msg_count`（上次记下的 Prompts 数）、`facts`（`AgySession` JSON）、`facts_from`（`summary_db` / `transcript`）、`seen_at`。
- 写入规则：`summary_db` 覆盖已有行，`transcript` 仅在缺失时插入，只增改不删。遇到比本版本更高的 `user_version` 时不打开也不修改（`NewerAgyLedger`）；文件损坏时隔离改名为 `usage-ledger-agy.corrupt-<时间>.sqlite` 并重建。

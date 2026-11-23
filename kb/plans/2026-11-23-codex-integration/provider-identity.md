---
created: 2026-11-23
tags:
  - codex
  - agent-session-manager
  - plan
  - refactor
---

# 来源身份与项目键：为双来源做的重构

## PRD

本期对应[总计划](index.md) P0，是后面四期的前提。

### 为什么单独做

接入 Codex 要改三处地基：会话靠什么区分、项目靠什么归并、索引和账本怎么存。这些改动会碰到所有已有功能。把它们和 Codex 的新功能放在同一期，出了回归分不清是重构造成的还是新来源造成的。所以先在只有 Claude 数据的情况下改完，确认什么都没变，再接 Codex。

### 做完以后

用户看不到任何变化。界面里没有来源过滤，也没有 Codex 的行。

必须保持不变的：

- 会话表的行、列、排序、过滤、搜索结果、详情、费用、Usage、Today、缓存检查的数字。
- 已保存的界面状态：选中的会话、隐藏的项目、过滤条件、列开关。
- 已有的收藏及其目录。
- `asm` 各命令的输出，包括与 Python 脚本逐字比对的旧命令。
- 已安装的 1.0 仍能正常使用它自己的索引和共用的用量账本。

### 验收标准

- I1 同一份真实数据上，改动前后的会话列表、每条会话的费用与 token、缓存重建记录逐条相同。
- I2 用改动前保存的界面状态启动，选中的会话、隐藏的项目和过滤条件都还在。
- I3 `asm` 的输出与改动前逐字相同，旧命令与 Python 脚本的比对通过。
- I4 热启动、过滤与排序、搜索的耗时没有可复现的变慢。
- I5 新旧版本交替启动，互不重建对方的索引，用量账本里的 Claude 调用不多不少。

## Tech Design

### 现状

- `crates/core/src/index/schema.sql`：`sessions.id` 是裸 ID 主键，被 `session_tool_counts`、`session_files`、`messages`、`cache_calls`、`cache_breaks` 外键引用，`api_usage`、`session_model_usage`、`index_state`、`messages_fts` 按值引用。`projects` 以 `encoded_dir` 为唯一键，`path` 可空，`agent` 是没人读的项目级默认值。`sessions.source` 表示 transcript / history，`file_path IS NULL` 等价于 History。
- `crates/core/src/model.rs`：`Source` 枚举（Transcript / History），`SessionSummary` 带 `id`、`project_key`（即 `encoded_dir`）、`project_path`、`file_path`、`source`。
- `crates/core/src/claude/paths.rs`：`default_db_path`（`index.sqlite`）、`default_cli_db_path`（`index-cli.sqlite`）、`ledger_path`（索引同目录的 `usage-ledger.sqlite`）。
- `crates/core/src/ledger.rs`：`LedgerBatch` 的响应、项目、会话都不带来源；`sessions.project_key` 存 `encoded_dir`。
- `crates/core/src/session.rs::resume_command` 直接拼 `claude --resume`；`SessionKind::of` 只认 Claude 的种类。
- `crates/core/src/index/indexer.rs::check_roots` 记录 Claude 根与收藏根。
- `crates/app/src/settings.rs::ViewState`：`hidden_projects` 存 `encoded_dir`，`selected_id` 存裸 ID；`crates/app/src/model.rs` 的过滤和 `drilldown.rs` 按 `row.project_key` 比较。

### 方案

引入来源和定位两个类型，把它们一路传到现有的每个读写入口，但这一期只有 Claude 一种取值。存储上 Claude 的行键、账本键、界面状态里的键都不变，所以旧数据不用迁移，只有可重建的索引换 schema。

关键决定：

- **Claude 的行键保持裸 ID。** 被否决的做法是所有来源都加前缀（`claude:<id>`）：它更对称，但 Claude 账本的主键、界面状态里的选中项、收藏目录都要迁移，而账本不能重建。
- **项目键改为真实路径，`encoded_dir` 降为别名。** Codex 只有工作目录，没有 Claude 的编码目录名。项目按绝对路径归并；路径未知的 Claude 项目继续用 `encoded_dir` 作键。界面状态和账本里已存的 `encoded_dir` 通过别名表找到项目。被否决的做法是给 Codex 的路径也算一个编码目录名：编码有损（`/`、`.`、`_` 都变成 `-`），不同路径会撞到一起。
- **这一期就换索引文件名。** 换名和身份重构都会让已安装的 1.0 与开发版互相重建索引，一次做完，后面四期不再动默认路径。

### 数据变动

- `schema.sql`：
  - `sessions` 增加 `provider`（这一期恒为 `claude`）、`native_id`，加 `(provider, native_id)` 唯一约束和按 `native_id` 前缀查找的索引。
  - `projects` 增加真实路径键列并以它为唯一键；新增项目别名表（别名 → 项目），存 `encoded_dir`。去掉 `projects.agent`。
  - `sessions` 增加可用载体的标志列，取代「`file_path IS NULL` 即 History」的判断。这一期的取值只有记录文件、仅输入历史、收藏快照。
- 提升 `SCHEMA_VERSION`，同步 `db.rs` 的 `SESSION_COLUMNS` 与 `row_to_session` 列序。
- 默认索引文件名改为 `index-multi.sqlite`、`index-cli-multi.sqlite`（`paths.rs` 的两个默认路径函数）。`ledger_path` 不变。首次建新索引前，对同目录的旧索引文件只读执行一次 `salvage_into_ledger`；旧文件不删。
- `usage-ledger.sqlite` 的 schema 和版本号不变。
- `state.json` 格式不变；这一期不新增字段。

### 逻辑变动

- `model.rs`：新增来源类型（Claude、Codex 两个取值，Codex 这一期没有产生者）、会话身份类型（来源 + 原始 ID，提供到行键的互转）、内容定位类型（能否读对话、导出、定位原件、恢复）。`Source` 改名为不与「来源」混淆的名字，含义不变。`SessionSummary` 携带身份和定位。
- `index/db.rs`：upsert、按前缀查找（`find_by_prefix`）、文件消失处理、项目的插入与查找改用新键；`refresh_session_usage` 的逻辑不变。
- `index/indexer.rs`：`check_roots` 改为按来源记录根，Claude 发现结果带上来源；Claude 的 append 路径不变。
- `ledger.rs`：`LedgerBatch`、`read_responses`、`read_sessions`、`salvage_into_ledger` 按来源分批，这一期只写 Claude 批次；为 P3 的 Codex 账本留出入口但不实现。项目键写入账本时仍用 `encoded_dir`（经别名取回），保证与旧版写入的行一致。
- `session.rs`：`resume_command` 按来源和可恢复性分发，Claude 分支的输出不变；`SessionKind::of` 改为读定位类型。
- `favorites.rs`：入口参数带上来源，仍只有 `FavoritesDir::claude` 一个命名空间。
- `crates/app`：`SessionRow::from_summary` 带上身份；`settings.rs` 读入 `hidden_projects`、`selected_id` 时经别名和身份解析，写出时保持原格式；过滤、`drilldown.rs`、Active 集合、搜索候选、`ReadLane` 请求改传身份。界面不新增控件。
- `bin/asm/`：各命令内部改用身份，输出不变。

### 实施步骤

- [ ] 先写会失败的行为测试：身份与行键互转、项目按路径归并与别名查找（同名不同路径不合并、路径未知时退回 `encoded_dir`）、旧 `state.json` 的隐藏与选中能还原、新旧索引文件并存时的 salvage 只入账一次。
- [ ] 在冻结的真实数据副本上，用改动前的二进制导出基线：会话列表、每条会话的费用与 token、`cache_calls` / `cache_breaks` 全表、`asm` 各命令的输出。
- [ ] 改 schema、`model.rs`、`db.rs`、`indexer.rs`，让现有测试通过。
- [ ] 改账本批次、`session.rs`、`favorites.rs`、app 与 `asm` 的调用点。
- [ ] 对照基线逐条比较（I1、I3），跑 `make test`、`make parity`、`asm cost --compare`。
- [ ] 量热启动、过滤与排序、搜索（`real_index_timings`），与改动前同机对比（I4）。
- [ ] 用隔离的数据目录交替启动已安装的 1.0 和新版，核对两个索引文件和账本（I5）。

### 测试与验证

| 验收标准 | 怎么验 |
|---|---|
| I1 | 同一份冻结副本，改动前后各冷建一次索引，导出会话列表、用量列和缓存结果表，逐行 diff 为空 |
| I2 | `keyboard_tests.rs` 加用例：用旧格式的 `state.json` 启动，断言选中、隐藏项目、过滤条件 |
| I3 | 基线输出与新输出逐字比较；`make parity` |
| I4 | `ASM_BENCH_DB=<副本> cargo test -p agent-session-manager real_index_timings -- --ignored --nocapture`，release，同机，各跑三次取中位数 |
| I5 | `ASM_DB` 指到 `tmp/` 下的目录，先后启动两个版本各两轮，检查索引文件没有被对方重建、账本的响应数不变 |

### 风险与待定

- 外键列改动会让几乎所有 SQL 都要过一遍，漏改的查询在只有 Claude 数据时可能照样通过。fixture 里加一条 Codex 来源的假行（原始 ID 与某条 Claude 会话相同），断言每个查询入口都不会把它当成 Claude 的。
- 项目按路径归并后，同一路径下原先被 `encoded_dir` 分开的行会并到一起（例如路径相同、编码不同的历史记录）。对照基线时把项目数的变化单独列出，逐个确认是应有的合并。
- 换名后两个版本各有自己的索引，却写同一份账本。两边对同一次响应用同一个主键 upsert，所以不会重复；I5 要专门核对这一点。

---
created: 2026-11-23
tags:
  - codex
  - agent-session-manager
  - plan
---

# 发现、辨认与恢复 Codex 会话

## PRD

本期对应[总计划](index.md) P1。

### 用户如何找到会话

打开应用就能看见本地 Codex 与 Claude 会话。用户按项目、时间、来源、Kind、模型和已有过滤条件缩小结果，可按列排序、切换预览、隐藏项目。来源回答「哪个客户端家族产生」，Kind 回答「怎么发起或还剩什么记录」；无法判定时显示未知。相同项目的会话共享项目入口，用户能区分同名的不同目录。

### 行与操作

用户能辨认标题、首末输入、最近活动、项目、来源和记录状态。查看详情时呈现记录中可得的时间、工作目录、分支、版本、模型和工具等元数据。归档与活动记录可区分；只有历史输入时仍能找到这条会话。仅有 ID 而无法定位项目的历史归入未知项目。来源、会话种类与归档状态分别呈现。

在表格右键、详情标题栏或快捷键复制原始 ID、恢复命令、定位文件或打开项目。是否可恢复取决于本机客户端能否打开对应会话；缺必要信息时说明原因。运行中追加、移动到归档、退出后重开都能得到一致的行。使用者只有一种来源时也能工作。

### 验收标准

- S1 同项目两种来源混排且可分别过滤，重启后保留用户的来源选择；隐藏项目对两者一致生效。
- S2 普通、归档、仅历史、缺项目和仅安装一种客户端均可展示；同一会话从活动转归档仍是一行。
- S3 在正确的目录恢复选中会话，带空格的路径也能复制使用。无法恢复的行显示原因；其他行的操作仍可用。
- S4 启动、手动刷新、后台增量扫描和重建得到一致的会话列表；新增记录不会抢走当前选中。

## Tech Design

### 数据来源与取舍

本机 Codex CLI 0.171.0（2026-11-23）有两套可读的对话载体。只读查询 `state_5.sqlite.threads` 得 687 个 ID，其中 194 个 `rollout_path` 仍存在。其余 **493 个全部仍在 `thread_history_1.sqlite.thread_items` 有条目**。区分以下层次，来源可按本机可用字段降级。版本号和这些数量只是观测样本。

| 本地资料 | 采用的事实 | 当它是仅存资料时 |
|---|---|---|
| `sessions/YYYY/MM/DD/rollout-*.jsonl`、`archived_sessions/` 内的 rollout | `session_meta.id` 为线程 ID；取 cwd、git、版本、来源、消息、工具、用量，目录/状态库给归档标志 | 扫文件仍能出表；按 ID 合并同一线程的多个载体 |
| `state_*.sqlite` 的 `threads` 与 `thread_spawn_edges` | 名称、时间、cwd、模型、归档、真实路径和父子边。只按检测到的表列读取 | 元数据行，有多少显示多少；不把 `tokens_used` 拆成输入、输出或费用 |
| `thread_history_*.sqlite` 的 `thread_turns`、`thread_items` | 有序回合、正文、工具、终止状态；与有 rollout 的线程按 ID 对读 | 有内容的普通会话，显示内容可读、原文件缺失；可搜索和收藏，见 P2 |
| `session_index.jsonl`、`history.jsonl` | 分别观察到 `id/thread_name/updated_at` 与 `session_id/text/ts`。前者补名称，后者补已输入的 prompt | 只有输入时按 session_id 聚成 History；只有名称时保留元数据。项目未知时不借用当前目录 |

新增 core `codex/` 负责发现、轻量元数据和只读数据库适配。根解析优先级定为显式参数、`ASM_CODEX_DIR`、`CODEX_HOME`、`~/.codex`。索引两种来源时各自发现，`index/indexer.rs::check_roots` 记录两根与收藏根；查询过滤不改变根配置。候选路径先识别受支持的 schema 与所在根，避免碰到无关库；WAL 模式用正常只读短事务，让已提交的 WAL 可见。没有目录可跳过，权限不足、锁、无法识别的新结构只报告受影响的来源。扫描未完整枚举成功时保留已索引行，避免一次暂时不可读就清掉整批历史。

### 身份、项目与状态

- 在 `model.rs` 新增来源标识和记录定位类型，传给 `SessionSummary` 与 `SessionRow::from_summary`。现有 `Source` 表示 transcript/history，`api_usage.agent` 表示子记录归属，都已有不同含义。显示和复制用原始 ID，内部持久化键按[总计划](index.md)区分来源。Codex 用 `session_meta.id` / `threads.id`，父子关联另存。样本中的子线程可与父共享 `session_id`。
- `schema.sql` 给会话增加 provider、native_id、归档、可用载体及子线程关系。把路径和历史库线程定位分开保存；`file_path IS NULL` 不能再等价于 History。索引增加 `(provider,native_id)` 唯一约束和查前缀的索引。更新 `index/db.rs` 的列序、前缀查询、session upsert 和文件消失处理。提供 Active rollout、Archived rollout、SQL 历史、快照、仅输入或元数据等能力标志给 UI。扫描时识别子线程和 fork 两种关系，保留可读线程身份，费用归属在 P3 确定。
- 项目按已知的绝对工作目录聚合；保留独立的原始 cwd 与 Claude encoded_dir 别名供旧命令使用。先精确匹配路径，再考虑能解析到同一路径的符号链接。目录已删时保留记录中的完整路径；同 basename、编码后碰撞、未知路径不强行合并。旧 `state.json` 的隐藏和选中项目键要能通过别名继续还原；旧 Claude 收藏路径不用搬家。
- Kind 保留 Claude 的 CLI / SDK / BG / History。Codex 样本的 state.source 有 cli、vscode、exec、结构化子线程；CLI、编辑器、非交互执行、子线程按实际语义映射或单列，保留原始值用于 Metadata。未来值落入 Other；不把编辑器归为 SDK。自定义标题优先，其次客户端标题、首个真实用户输入。更新时使用客户端活动时间/最后有效事件，复制或迁移快照的时间不应把老会话顶到首行。

### 刷新与操作

沿用 `Indexer::scan` 的后台发现、并行解析、单写事务和 `asm-store` 通知。新增文件或发生变化的线程在 P1 可从头重放该线程；不改 Claude 的 append 路径。JSONL 只消费换行完整的记录，同长替换、截断、改 inode 则重读。数据库游标按线程及历史投影状态跟踪，包含 `next_rollout_ordinal`、条目更新序号与状态库元数据；历史库重建、游标回退或格式变化重算受影响线程。SQLite 变化即使只写入 WAL 也要触发检查；无变化时只核对轻量水位。原件归档或重复路径出现时先选好新载体再处理消失的旧路径。性能按 P4 的无变化扫描和单个大文件续写分别验收。

`session.rs::resume_command` 现在直接拼 Claude 命令。增加按来源及可恢复性分发，复用 `shell_quote`；Codex 用 `codex resume <原始 UUID>`，有可用目录时用 `-C` 指定，自定义 Codex 根要传给子进程。已核对本机 `codex resume --help`。普通、归档、DB-only、仅副本的实际可恢复条件用隔离目录验证。只有已验证的组合才启用按钮。Finder 只定位具体的记录或快照文件，SQL 共用库不能冒充某条会话文件。更新 `app/src/{model,settings,table,toolbar,main,actions,store}.rs` 及 Usage 抽屉共用的动作可用性；Source 过滤参与计数、搜索重跑和状态恢复。

### 实施与验证

- [ ] 先扩展 fixture 生成器，构造相同 ID 的双来源、同项目、同名不同路径、仅一来源、缺表列、归档换位、仅 SQL 条目和输入历史。写失败的索引、项目和可用性测试（S1–S3）。
- [ ] 引入来源键与定位器，接入发现/重扫和表格过滤。对完整文件、分段写入、两次扫描、数据库 WAL 追加、暂时锁住和恢复执行比对（S2、S4）。
- [ ] 用 `keyboard_tests.rs` 检查右键/快捷键/详情来源一致；真实目录的冻结副本按状态库 ID 与可读条目对账。用带空格与单引号的 cwd 验证恢复到目标 ID，保留屏幕或 CLI 验收证据（S1、S3、S4）。

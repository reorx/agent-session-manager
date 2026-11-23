---
created: 2026-11-23
tags:
  - codex
  - agent-session-manager
  - plan
---

# 发现、辨认与恢复 Codex 会话

## PRD

本期对应[总计划](index.md) P1，依赖[来源身份与项目键](provider-identity.md)。

### 用户如何找到会话

打开应用就能看见本地 Codex 与 Claude 会话。用户按项目、时间、来源、Kind、模型和已有过滤条件缩小结果，可按列排序、切换预览、隐藏项目。来源回答「哪个客户端家族产生」，Kind 回答「怎么发起或还剩什么记录」；无法判定时显示未知。相同项目的会话共享项目入口，用户能区分同名的不同目录。

### 行与操作

用户能辨认标题、首末输入、最近活动、项目、来源和记录状态。查看详情时呈现记录中可得的时间、工作目录、分支、版本、模型和工具等元数据。归档与活动记录可区分。来源、会话种类与归档状态分别呈现。

会话被 Codex 删除后只剩输入历史，这时仍能找到这条会话；ASM 在它被删之前见过它，就继续显示当时的项目和标题。从没见过、也查不到项目的历史归入未知项目。

在表格右键、详情标题栏或快捷键复制原始 ID、恢复命令、定位文件或打开项目。是否可恢复取决于本机客户端能否打开对应会话；缺必要信息时说明原因。运行中追加、被压缩、移动到归档、退出后重开都能得到一致的行。使用者只有一种来源时也能工作。

### 验收标准

- S1 同项目两种来源混排且可分别过滤，重启后保留用户的来源选择；隐藏项目对两者一致生效。
- S2 普通、压缩、归档、仅历史、缺项目和仅安装一种客户端均可展示；同一会话从明文变压缩、从活动转归档仍是一行。
- S3 在正确的目录恢复选中会话，带空格的路径也能复制使用。无法恢复的行显示原因；其他行的操作仍可用。
- S4 启动、手动刷新、后台增量扫描和重建得到一致的会话列表；新增记录不会抢走当前选中。
- S5 会话被 Codex 删除后，它的行变成仅历史，项目和标题不变。

## Tech Design

### 数据来源与取舍

实测数字见[总计划](index.md)「本机依据」。按「每种事实只取一种载体」，本期只用到状态库和输入历史，rollout 只确认它在不在、是哪种形态，并读首行取 fork 关系。

| 本地资料 | 采用的事实 | 读不到时 |
|---|---|---|
| `state_*.sqlite` 的 `threads` 与 `thread_spawn_edges` | 线程列表的唯一来源：ID、名称与标题、时间、cwd、git、版本、模型、`source` / `originator` / `thread_source`、归档、`rollout_path` 和父子边。只按检测到的表列读取 | 降级为扫 rollout 目录，读每个文件首行的 `session_meta`（压缩文件解到第一行为止），有多少显示多少 |
| `sessions/YYYY/MM/DD/` 与 `archived_sessions/` 下的 `rollout-*.jsonl`、`rollout-*.jsonl.zst` | 存在性和形态：依次看 `rollout_path`、`rollout_path + ".zst"`、（以 `.zst` 结尾时）去掉后缀，再按文件名里的 UUID 在 `sessions/**`、`archived_sessions/` 里找；每次使用前重新探测，不缓存形态（规则见 `kb/sessions/2026-11-23-cdx-p1-probe.md`「给 P1 的规则清单」），供定位器回答能否定位原件、P3 从哪里读用量。另读首行 `session_meta` 的 `forked_from_id` 与 `history_base`（压缩文件解到第一行为止）：fork 关系只记在这里，状态库没有 | 行照常显示，定位原件不可用，fork 关系未知 |
| `thread_history_*.sqlite` | 本期只查线程在不在历史库，供定位器回答能否读对话；正文在 P2 读 | 行照常显示，标明内容不可读 |
| `history.jsonl`（`session_id/text/ts`）、`session_index.jsonl`（`id/thread_name/updated_at`） | 状态库里已没有的 `session_id` 聚成仅历史的行，prompt 来自前者；后者补名称 | 没有仅历史的行 |

不把 `threads.tokens_used` 拆成输入、输出或费用。

新增 core `codex/` 负责发现、轻量元数据和只读数据库适配。Codex 根的解析优先级定为显式参数、`ASM_CODEX_DIR`、`CODEX_HOME`、`~/.codex`；数据库目录另外先看 `CODEX_SQLITE_HOME`（二进制里有这个变量，库可以不在 Codex 根下，语义在隔离目录里验证）。索引两种来源时各自发现，`index/indexer.rs::check_roots` 记录两根与收藏根；查询过滤不改变根配置。候选库先认文件名和 schema，避免碰到无关库。连接方式按总计划「读 Codex 的库不改它的内容」；`codex migrate-nfs-db` 会把库改成 DELETE 模式，两种日志模式都要能读。没有目录可跳过，权限不足、锁、无法识别的新结构只报告受影响的来源。扫描未完整枚举成功时保留已索引行，避免一次暂时不可读就清掉整批历史。

### 被删除的会话

本机的清理任务对 30 天不用的线程执行 `codex delete`，之后状态库和历史库里都没有它，只剩 `history.jsonl` 里的输入，而那里没有工作目录。直接按现状做，这些行会全部落进未知项目，而且每天增加。

做法是把会话的元数据（项目路径、标题、起止时间、Kind、模型）存进 Codex 的持久库，和 Claude 账本的 `sessions` 表同一个用途。这个库在 P3 才写入用量，表结构和文件在本期建好（见 [P3](usage-cache.md)「存储与界面」），本期只写元数据。枚举时线程从状态库消失、`history.jsonl` 里还有它，就用持久库里的元数据生成仅历史的行；持久库里也没有，归入未知项目。索引重建不影响这份元数据。

### 身份、项目与状态

- 来源、身份和定位类型已在 P0 引入。Codex 用 `threads.id`，行键是 `codex:<thread-id>`。父子关联另存：子线程的 `session_meta.session_id` 和它的用量记录里的 `session_id` 都是父线程的 ID，状态库有 `thread_spawn_edges`。
- 定位器给 UI 的能力标志：明文 rollout、压缩 rollout、归档 rollout、历史库条目、收藏快照、仅输入历史、仅元数据。扫描时识别子线程和 fork 两种关系（fork 的 `session_meta` 带 `forked_from_id` 和 `history_base`，`source` 是普通字符串；子线程的 `source` 是结构化的 `subagent`），保留可读线程身份，费用归属在 P3 确定。
- 项目按 `threads.cwd` 的绝对路径归并到 P0 的项目键；先精确匹配路径，再考虑能解析到同一路径的符号链接。目录已删时保留记录中的完整路径；同 basename、未知路径不强行合并。
- Kind 保留 Claude 的 CLI / SDK / BG / History。Codex 的 Kind 不能只看 `source`：本机 `source = vscode` 的 262 条里，221 条的 `originator` 是 `codex-tui`、`thread_source` 是 `user`，是终端里的交互会话。判定顺序：
  1. `thread_source = subagent` 或 `source` 是结构化的 `subagent`：子线程。`thread_source` 可以为空（本机 41 条，都是 `originator = vibench_dispatcher`），空值不算匹配，继续往下判定。子线程和 fork 两种关系可以同时成立（本机 18 个文件），不互斥建模。
  2. `originator = codex_exec` 或 `source = exec`：非交互执行。
  3. `originator = codex-tui`：CLI。
  4. 其他 `originator`（本机有 `vibench_dispatcher`、`probe`）：经 app-server 接入的客户端，单列一种 Kind，原始值进 Metadata。
  5. 认不出的落入 Other。

  三个原始字段都保留用于 Metadata。
- 标题取用户起的名称（`threads.name`、`session_index.jsonl`），其次客户端标题，再次首个真实用户输入。更新时间用客户端活动时间；压缩、复制或迁移快照的时间不应把老会话顶到首行。

### 刷新与操作

沿用 `Indexer::scan` 的后台发现、单写事务和 `asm-store` 通知；不改 Claude 的 append 路径。Codex 的增量靠状态库：每次扫描读一遍 `threads` 的轻量列（687 行，毫秒级），和索引里存的每条线程的更新时间、归档标志、rollout 形态比较，只重写变了的行。SQLite 变化即使只写入 WAL 也要触发检查。明文变压缩、移动到归档都只是同一线程的定位变了，行键不变，不删行重建。归档、取消归档、resume 都会把 `threads.updated_at` 刷成当时（隔离目录实测），所以增量比较会把这些线程重写一次，表格的「更新时间」不能直接取 `threads.updated_at`，要用客户端的活动时间。性能按 P4 的无变化扫描验收。

`session.rs::resume_command` 在 P0 已按来源分发。Codex 分支用 `codex resume <原始 UUID>`，有可用目录时用 `-C` 指定（已核对本机 `codex resume --help`），复用 `shell_quote`；自定义 Codex 根要传给子进程。普通、压缩、归档、仅历史的实际可恢复条件已在隔离目录实测（`kb/sessions/2026-11-23-cdx-p1-probe.md` b、e）：压缩行可恢复（Codex 就地解压），归档行可恢复（Codex 会弹确认），工作目录不存在时不可恢复，fork 线程要整条祖先链的 rollout 都在才可恢复（缺祖先时不可恢复，要有行为测试）。数据库目录的优先级是 `config.toml` 的 `sqlite_home`、`CODEX_SQLITE_HOME`、Codex 根。Finder 只定位具体的 rollout 或快照文件，共用的数据库不能冒充某条会话的文件。更新 `app/src/{model,settings,table,toolbar,main,actions,store}.rs` 及 Usage 抽屉共用的动作可用性；新增 Source 过滤，参与计数、搜索重跑和状态恢复（`state.json` 新增字段，旧版读到会忽略）。

### 实施与验证

- [ ] 先扩展 fixture 生成器：构造状态库、历史库和 rollout 目录，覆盖相同原始 ID 的双来源、同项目、同名不同路径、仅一来源、缺表列、明文与压缩、归档换位、状态库里已删但有输入历史、子线程与 fork、几种 `source` × `originator` 组合。写失败的索引、项目、Kind 和可用性测试（S1–S3、S5）。
- [ ] 接入发现、重扫和表格过滤。对两次扫描、状态库 WAL 追加、暂时锁住和恢复、目录不可写、状态库不可读时降级扫目录执行比对（S2、S4）。
- [ ] 建 Codex 持久库并写会话元数据；用「先扫描、再从状态库删掉线程、再扫描、再重建索引」的顺序验证 S5。
- [ ] 用 `keyboard_tests.rs` 检查右键、快捷键、详情来源一致；真实目录的冻结副本按状态库 ID 逐条对账。用带空格与单引号的 cwd 验证恢复到目标 ID；在隔离的 Codex 根里用 `codex archive` 造归档样本。保留屏幕或 CLI 验收证据（S1、S3、S4）。

### 风险与待定

- ~~压缩过的线程被 `codex resume` 后的文件形态；归档后 `rollout_path` 与文件位置~~：已在隔离目录实测，结论见 `kb/sessions/2026-11-23-cdx-p1-probe.md` a、b。
- 第 4 类 Kind 的名称和徽章要在界面上定；在此之前按原始 `originator` 显示。

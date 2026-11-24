---
created: 2026-11-24
updated: 2026-11-24
tags:
  - codex
  - data-format
  - sqlite
---

# Codex 会话数据格式与 ASM 的读取规则

本文记录 Codex（codex-cli 0.171）在本机保存线程的位置、ASM 读哪些字段、怎么把它们变成会话表的一行。Claude 的对应文档是 [Claude 数据格式](claude-session-data-format.md)。依据：`cdx-p1-probe` 的隔离实验（`../sessions/2026-11-23-cdx-p1-probe.md`）、`cdx-p1-core` 在冻结副本上的实测（`../sessions/2026-11-24-cdx-p1-core.md`）；方案见 `../plans/2026-11-23-codex-integration/sessions.md`。代码在 core `codex/`（读取）和 `index/codex.rs`（建行、增量），行为测试是 `crates/core/tests/codex_sessions.rs`。

这一期（P1）只做发现与恢复：列出线程、归项目、判 Kind、给恢复命令。对话内容（历史库的回合、rollout 正文）和用量都不读，Codex 行的阅读、导出一律 `Unsupported`。

## 1. 数据源

Codex 根：`ASM_CODEX_DIR` > `CODEX_HOME` > `~/.codex`（`codex::CodexDir::from_env`）。数据库目录另算：根下 `config.toml` 的 `sqlite_home`（`~` 展开，相对路径按根）> `CODEX_SQLITE_HOME` > 根。实测两者同时设时配置文件优先；设了 `CODEX_SQLITE_HOME` 后 Codex 不再读根里的旧库，而是在新目录建库、从 rollout 回填线程，所以「库在哪」只按这个优先级找，不要因为根里也有库就去读它。

| 位置 | 内容 | ASM 怎么用 |
|---|---|---|
| `<库目录>/state_<n>.sqlite` | `threads` 一线程一行；`thread_spawn_edges(parent, child)` 子线程关系 | 线程清单与元数据的主来源 |
| `<库目录>/thread_history_<n>.sqlite` | `thread_turns`、`thread_items` 等，对话的分页历史 | 这一期只看某线程在不在（`thread_turns` 里有没有它的行），不读内容 |
| `<根>/sessions/YYYY/MM/DD/rollout-<时间>-<uuid>.jsonl[.zst]` | 线程的完整记录，首行 `session_meta` | 定位记录在哪、以什么形态；状态库读不了时从首行建行 |
| `<根>/archived_sessions/rollout-…` | 归档线程的 rollout，**平铺**，不按日期分目录 | 同上 |
| `<根>/history.jsonl` | 输入历史，一行一条 `{session_id, ts（秒）, text}`；Codex 删线程时**不删**这里的行 | 每线程的首末输入与条数；状态库里没有的线程 = 被 Codex 删掉的线程 |
| `<根>/session_index.jsonl` | `{id, thread_name, updated_at}`，用户给线程起的名字，同一 id 后写的为准，空名字等于清除 | 标题的第二来源 |
| `<库目录>/state_5.sqlite_wal_migration_backup/` 等 | `codex migrate-nfs-db` 留下的整库备份 | 不读：库文件只认库目录**顶层**的普通文件 `state_<n>.sqlite` / `thread_history_<n>.sqlite`，`n` 最大的优先，不递归、不用前缀通配 |

规模（冻结副本，2026-11-24 00:42）：状态库 689 个线程；rollout 686 个（明文 196、`.zst` 490），3 个线程没有 rollout；`history.jsonl` 涉及 1011 个线程，其中 625 个在状态库里，386 个只剩输入历史；没有归档线程。

### 1.1 `threads` 表用到的列

`id`、`rollout_path`、`created_at(_ms)`、`updated_at(_ms)`、`recency_at(_ms)`、`source`、`model_provider`、`cwd`、`title`、`tokens_used`、`archived`、`git_sha`、`git_branch`、`git_origin_url`、`cli_version`、`first_user_message`、`agent_nickname`、`agent_role`、`agent_path`、`model`、`reasoning_effort`、`thread_source`、`name`、`originator`。

列按 `pragma_table_info('threads')` 探测，缺的列按 NULL 读（`codex/store.rs::read_state`），只有没有 `threads` 表或没有 `id` 列才算这个库不可用。毫秒列缺失时退回秒列。缺 `originator` / `thread_source` / `agent_*` 时从 rollout 首行补（这几项决定 Kind 和昵称）；其余缺的列不补，免得两次扫描在「补了 / 没补」之间来回变。

实测取值：`source` 是字符串（`cli`、`vscode`、`exec`）或 JSON（子线程是 `{"subagent":{"thread_spawn":{parent_thread_id, agent_nickname, agent_path, agent_role, depth}}}`）；`originator` 有 `codex-tui`、`codex_exec`、`vibench_dispatcher`、`probe`；`thread_source` 有 `user`、`subagent` 和空值（41 个，都来自 `vibench_dispatcher`）。689 个线程的 `title` 全部等于 `first_user_message`，621 个有 `name`。

### 1.2 rollout 首行 `session_meta`

`payload` 里 ASM 读：`id`、`timestamp`、`cwd`、`originator`、`cli_version`、`source`、`model_provider`、`thread_source`、`parent_thread_id`（或结构化 `source` 里的 `parent_thread_id`）、`agent_nickname` / `agent_role` / `agent_path`、`forked_from_id`、`git.{branch, commit_hash, repository_url}`（`codex/rollout.rs`）。`.zst` 用 zstd 流式解压，只读到第一个换行，首行上限 8 MiB。

首行按对象成员读（`rollout.rs::members`）。每个成员先原样取成 JSON 文本，再把用到的字段一个个单独解析。所以：
- 一个字段坏了（类型不对，或者数字大到读不了，如 310 位整数、`1e400`），只有这个字段算未知；
- 没用到的成员里的数字不会被转换；
- 同一个键写了两次，取最后一个值，和整行读成 `serde_json::Value` 的结果一样，其他字段照常。

`type` 是 `session_meta`、但 `payload` 不是对象（缺失、`null`、数字、字符串、数组）的首行，算什么都没读到。扫描不会把它记成「首行已读」，下次扫描会再读。空对象 `{}` 算读到了。（返工 r1 的 C22、r2 的 C23 / C24，测试在 `rollout.rs` 和 `tests/codex_sessions.rs`。）

fork 还带 `forked_from_ordinal_exclusive`、`history_base`。子线程与 fork 不互斥：冻结副本里 fork 7 个、子线程 22 个，其中 3 个两者都是（都在 `.zst` 里；probe 说有 18 个压缩文件同时是两者，按首行逐个核对只有 3 个带 `forked_from_id`，18 是压缩子线程文件的总数）。

## 2. 会变的东西

| 操作 | 文件 | 状态库 |
|---|---|---|
| 压缩（Codex 自己做） | `.jsonl` → 同目录 `.jsonl.zst` | `rollout_path` 不变，仍以 `.jsonl` 结尾 |
| resume 压缩线程 | `.zst` 就地解压回 `.jsonl`，末尾追加一条记录 | `updated_at` 变成现在 |
| 归档 / 取消归档 | 移到 `archived_sessions/`（平铺，不解压）/ 移回日期目录 | `archived`、`archived_at`、`rollout_path` 改写（压缩线程归档后路径以 `.jsonl.zst` 结尾），`updated_at` 变成现在 |
| `codex delete` | rollout 删除 | `threads` 行、历史库的行、`session_index.jsonl` 的行都删；`history.jsonl` 不动 |

所以：

- 定位 rollout 每次都重新探测，顺序是记录的路径 → 加或去 `.zst` → 按文件名里的 uuid 在 `sessions/**` 和 `archived_sessions/` 里找（`CodexDir::locate_rollout`）。形态和位置变了只改定位，行键（`codex:<uuid>`）不变。
- 会话的「更新时间」用 `recency_at_ms`。实测归档、取消归档只推 `updated_at`，`recency_at_ms` 不动（`tmp/2026-11-23-codex-integration/cdx-p1-core/probe/recency-evidence.txt`）；`updated_at` 另存为 `state_updated_at` 供显示。
- 线程被删后，标题、项目、工作目录只能来自 ASM 自己的 Codex 账本（§4），而且必须在线程还在时就记下。

## 3. 只读连接

`codex/store.rs::open`：先开普通只读连接，`SQLITE_OPEN_READ_ONLY | URI`，`busy_timeout` 500 ms，开完先跑一条查询确认能读。目录不可写、但旁边已有可读的 `-wal` / `-shm` 时，它照样能读，WAL 里还没写回的数据也读得到。它失败时，只有同时满足四条才改用 `file:…?immutable=1` 再开：

- 不是「忙」；
- 库所在目录本进程不可写（`access(W_OK)`）：这种目录里 WAL 库建不了 `-shm`，也就没人能通过 SQLite 写它；
- 旁边没有 `-wal`；
- 旁边没有待回滚的 `-journal`（`store::rollback_pending`：文件头是 SQLite 的日志魔数）。

只读目录里没有 `-shm` 的 WAL 库，只有这样能读。

另外三种情况不用 `immutable`，直接报告这个库读不了（`CodexState::Degraded`），已有的行和 Codex 账本都不动：

- 有 `-wal`：`immutable` 会漏掉 WAL 里的数据。
- 有待回滚的 `-journal`，目录可写不可写都一样：回滚日志模式下 Codex 中途停下，库文件里已有没提交的页，只读连接回滚不了，报 `SQLITE_READONLY_ROLLBACK`。`immutable` 会忽略日志，把没写完的页当真读进来。提交过的日志不算：`DELETE` 模式删掉，`TRUNCATE` 清空，`PERSIST` 把文件头清零。SQLite 在改库文件前同步日志时才写魔数，所以还没动到库文件的写入也不算。读不了日志文件时按待回滚处理。
- 目录可写：普通连接在这里失败，可能是写到一半。

已知副作用：WAL 库没有 `-shm` / `-wal`、目录可写时，只读连接会创建这两个文件并留下（SQLite 的行为，probe 已接受）。不要用系统 `sqlite3`（3.51）验证 ASM 的读取行为，它对同一个库的结果和 rusqlite 捆绑的 3.53 不同。

## 4. 建行规则（`index/codex.rs`）

**行**：状态库每个线程一行；`history.jsonl` 里有、状态库里没有的线程一行历史行（`origin = history`，Kind `history`）。行键 `codex:<uuid>`，`provider = codex`，没有 `encoded_dir`。行上的 Codex 事实是 `SessionSummary::codex`（`model::CodexThread`），存在 `codex_threads.data`。

**项目**：按 `cwd` 归项目。精确路径已有项目就并进去，否则按真实路径（解析符号链接）找已有项目，再否则新建路径项目；`cwd` 为空和不知道项目的历史行进 `(unknown project)`（`model::UNKNOWN_PROJECT`，`path` 为空）。冻结副本：689 个线程里 680 个落在 Claude 已有的 44 个项目里，9 个在 6 个只有 Codex 的新项目里；386 个历史行都在未知项目里（ASM 第一次见到它们时线程已被删，账本里没有）。

**标题**：`threads.name` > `session_index.jsonl` 的名字 > 客户端标题（只在它不等于首条消息时）；都没有时界面按首条输入显示；连首条输入都没有的子线程用昵称。标题是 `session_index.jsonl` 给的名字时，`CodexThread::named_in_index` 为真，用来判断这个家目录是否有过名字（§5）。冻结副本里这样的行是 0 个：有名字的线程，名字都已在 `threads.name` 里。首条输入取 `first_user_message`，没有时取 `history.jsonl` 的第一条。末条输入和输入条数来自 `history.jsonl`。

**时间**：开始 = `created_at_ms`；更新 = `recency_at_ms`（没有时 `updated_at`）。不是日期的值按不知道处理：0、负数、9999 年以后，以及乘 1000 会溢出的秒数（`codex::date_ms`）。毫秒列不是日期时退回秒列。`history.jsonl` 里时间不是日期的行照样算它线程的一条输入，只是时间不知道：排在已知时间的输入之后，不参与开始、更新时间。时间字段单独降级：越界的整数、超出 i64 的整数、小数、字符串、没有这个字段，都算不知道（`side::HistoryLine::ts` 按任意 JSON 读）。所以输入全都没有日期的线程照样有行。只有解析不了的行（不是 JSON 对象，`session_id` 缺失、为空或不是字符串，`text` 不是字符串）才跳过。降级行（只有 rollout）的更新时间取线程活动的证据：最后一条输入、首行的创建时间，两者取较晚。两者都没有就是不知道（`updated_at = 0`），不用文件修改时间，因为压缩、复制、迁移 rollout 都会改它。历史行取账本记下的时间与最后一条输入的较晚者。

**Kind**（`session::codex_kind`，按序第一个成立的）：

1. `subagent`：`thread_source = subagent`，或 `source` 是结构化的 `subagent`；空的 `thread_source` 不算
2. `exec`：`originator = codex_exec` 或 `source = exec`
3. `cli`：`originator = codex-tui`
4. `app-server`：其他非空 `originator`
5. `other`

历史行一律 `history`。冻结副本：cli 625、subagent 22、app-server 41、exec 1、history 386。

**关系**：`parent_id` 依次取 `thread_spawn_edges`、结构化 `source` 里的 `parent_thread_id`、首行的 `parent_thread_id`；父线程的 `subagent_count` 是指向它的子线程数。`forked_from` 来自首行。`thread_spawn_edges` 的两列单独探测，缺表或缺列时没有这部分关系，线程照常读。

**内容在哪**（`Locator::codex_holdings`）：rollout 在不在、什么形态（`Plain` / `Compressed`）、是否在 `archived_sessions/`、历史库有没有它、`history.jsonl` 有没有它的输入、是否收藏（Codex 这一期没有收藏）。`Locator::original_file` 是 rollout 路径（Finder 里显示用）。

**恢复**（`session::codex_resume_command`）：`[CODEX_HOME=<q(根)>] [CODEX_SQLITE_HOME=<q(库目录)>] codex resume -C <q(cwd)> <uuid>`。只有根不是默认的 `~/.codex` 时带 `CODEX_HOME`；只有库目录是从 `CODEX_SQLITE_HOME` 环境变量得来时带它（来自 `config.toml` 的 Codex 自己会读）。归档和压缩的线程可以恢复（Codex 会先问是否取消归档 / 自己解压）。不能恢复时 `ResumeBlocker` 给出原因：

| 原因 | 条件 |
|---|---|
| `Deleted` | 历史行：线程已被 Codex 删除 |
| `NoRecord` | 状态库有这行，但找不到 rollout（冻结副本 3 个） |
| `ForkAncestorMissing` | fork 链上有祖先没有 rollout（实测 Codex 会报 `missing source rollout`） |
| `NoDirectory` | `cwd` 为空 |
| `DirectoryGone` | `cwd` 已不存在（恢复时现查，不存表） |
| `NotAThreadId` | 原始 ID 不是 UUID（防止拼进命令） |

## 5. 增量与降级

一次扫描先在写事务外读 Codex（`prepare`），再在 Claude 之后、同一个事务里写（`write`）。

- 指纹：行按这次建出的样子（`SessionSummary` 的 JSON）算 FNV-1a 64，存 `codex_threads.fingerprint`。指纹不变、读首行的 rollout 也不变的行不写、不发事件。在事务里和索引当时的行比，不和 `prepare` 读到的比，因为中间可能有别的扫描写过。指纹含 rollout 大小，所以正在写的线程每次扫描都会重写一次。
- rollout 首行：`codex_threads.meta_path` 记首行事实读自哪个 rollout。它与这次定位到的相同就不重读；读失败（文件刚建、首行还没写完、文件损坏）时为空，下次扫描再读，直到读到为止。所以增量扫描和重建得到的 fork 关系一样。
- 状态库被锁（busy），或 Codex 根解析不了（上层目录不可进入，`CodexState::Unreachable`）：Codex 行这次一律不动（`CodexState::Locked` / `Unreachable`）。根解析不了时 Claude 照常扫描，索引里记的 `codex_root` 也不动；等根能解析了照常比对，换了根仍然拒绝。
- Codex 根不存在（`NoRoot`）或解析不了时，不打开 Codex 账本：只有 Claude 的扫描不会因为别的进程锁着这个账本而失败。
- Codex 账本被别的进程锁住，等满 5 s 还拿不到：
  - 读计数或读账本时（扫描开始读 Codex 前；一个进程第一次打开账本时，要拿一次写锁核对版本、建表）：和状态库被锁一样记 `Locked`，Codex 行一律不动。
  - 只在记账本时（长期开着账本的进程，读得到、写不进）：这次读到的 Codex 行照写进索引，账本这次不记（`CodexScanReport::ledger_locked`）。下一次扫描把账本与它读到的比，差的照样记上。
  - 两种情况 Claude 部分都照常提交。
- 状态库缺失或读不了：只从 rollout 首行补索引里还没有的线程（`CodexState::Degraded`），已有的行不改不删。
- 名字分三种情况：
  - 读到了名字。
  - 读到了文件，但这个线程没有名字（从没起过，或空名字清掉了）。
  - 没读到证据：`session_index.jsonl` 读失败，或它不在了、而索引或 Codex 账本里有标题来自它的行（`named_in_index`）。

  只有前两种算这次的观测。第三种情况下，这个文件给的名字取 Codex 账本记的（各索引最后记下的），账本里没有这个线程时取这一行原来的；这样的标题不写进账本，账本保留它自己的。从没有过这个文件、也没有来自它的名字时（首次安装），文件不存在就算没有名字，Codex 第一次改名才建它。
- `history.jsonl` 读失败，或者索引里已有来自它的输入、它却不在了：每行保留原来的首末输入与条数，这次不建历史行，也不删任何行。首次扫描、或索引里没有来自它的输入时，文件不存在就算没有输入，照常建状态库的行。
- 删除：只有读到了状态库、而且确实读到了 `history.jsonl` 的扫描（见上一条），才删两边都没有的线程的行；删后没有会话、也没有 Claude 目录名的项目一起删。
- 重建（`Db::clear_all`）保留 Codex 行和它们所在的项目，清空 `meta_path`，把 `codex_root` 转存为 `codex_root_before_rebuild`，并把 `codex_version` 加一。来源被锁、读不了或 `history.jsonl` 不在时，重建不会先清空再写进零行。下一次读 Codex 的扫描收尾：同一个根就在保留的行上照常增量，首行全部重读；根解析不了就保留这些行并恢复 `codex_root`；换成另一个根就先删掉保留的行，哪怕新根这次读不了。
- 两次扫描同时读 Codex（app 和 `asm`，或两个 `asm`）时，按计数判断，不比较时钟。所以时钟回拨后串行扫描照常推进，同一毫秒的两次扫描也分得开。
  - 索引：`meta.codex_version` 记 Codex 行写过几次，只增，重建也保留并加一。`prepare` 在读 Codex 的任何文件之前读它，写的时候在事务里再读一次。变了就说明别的扫描（或一次重建）在这之后写过，这次 Codex 部分整个不写（`CodexScanReport::superseded`），Claude 部分照常；没变就写，并把它加一。
  - Codex 账本：同样的计数在账本的 `meta.observed`（§6）。它变了，这次的行照写进索引，账本这次不记（`ledger_superseded`）。
  - 结果是先提交的为准，后提交的这次不写 Codex，不管谁读得晚。读得早的先提交时，索引和账本暂时停在较早读到的值，下一次扫描更正。前提是线程还在状态库里：线程恰在下一次扫描前被删，历史行就带着较早的值（协调者认可的残留）。
- 0f929a4 记的 `meta.codex_observed_at` 不再使用。
- 索引 `meta` 记 `codex_root`；换了 Codex 根要换索引或重建。不读 Codex 的扫描（app 这一期）不碰 Codex 行，它的重建也保留 Codex 行。

冻结副本上只扫 Codex：冷扫 0.23 s（1075 行，读 686 个 rollout 首行），无变化重扫 0.05–0.08 s。

## 6. ASM 的 Codex 账本

`usage-ledger-codex.sqlite`，在索引同目录（`claude::paths::codex_ledger_path`），表结构在 `crates/core/src/codex/ledger.sql`，版本 `CODEX_LEDGER_VERSION`（1），比本版本新的库不打开（这一期不写它，Codex 行照常建）。`threads` 一线程一行：项目路径、工作目录、标题、首条输入、开始与更新时间、模型、CLI 版本、分支、完整的 `CodexThread`（`facts`），以及事实来自状态库还是 rollout。

app 和 `asm` 的索引共用这份账本。`meta.observed` 记有几次扫描在这里记过（`CodexLedger::observed`）。扫描在读 Codex 的文件之前读它，记的时候在账本的写事务里再比一次（`CodexLedger::write`）：

- 变了：别的扫描（任一个索引的）在这之后记过，它读到的可能更晚，这次一行不写。
- 没变：写入与读到的账本内容不同的行，并把计数加一。行一行没变也要加，所以读得晚、内容与账本相同的扫描，也挡得住读得早、内容不同的扫描。

写入规则：

- 来自状态库的事实覆盖任何旧值；来自 rollout 的只在没有时插入；只增改不删。
- 标题不是这次读到的时（§5 名字的第三种情况），保留账本已有的标题。
- `seen_at` 是写入时刻，只供查看，不参与比较。
- 写在索引事务提交前。

损坏时改名为 `usage-ledger-codex.corrupt-<时间>.sqlite` 再新建，计数从零开始。

用途：线程被删后的历史行、索引重建后，都从这里恢复项目、标题和元数据（S5）。它不存对话内容，也还不存用量（P3 的事）。

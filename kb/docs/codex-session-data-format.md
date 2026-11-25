---
created: 2026-11-24
updated: 2026-11-25
tags:
  - codex
  - data-format
  - sqlite
---

# Codex 会话数据格式与 ASM 的读取规则

本文记录 Codex（codex-cli 0.171）在本机保存线程的位置、ASM 读哪些字段、怎么把它们变成会话表的一行、对话从哪里读。Claude 的对应文档是 [Claude 数据格式](claude-session-data-format.md)。依据：`cdx-p1-probe` 的隔离实验（`../sessions/2026-11-23-cdx-p1-probe.md`）、`cdx-p1-core` 在冻结副本上的实测（`../sessions/2026-11-24-cdx-p1-core.md`）、`cdx-p2-reader` 的读取器与消息索引（`../sessions/2026-11-24-cdx-p2-reader.md`）、`cdx-p3-ingest` 的用量入账（`../sessions/2026-11-24-cdx-p3-ingest.md`）；方案见 `../plans/2026-11-23-codex-integration/sessions.md`、`conversation-search.md`、`usage-cache.md`。代码在 core `codex/`（读取）、`index/codex.rs`（建行、增量）、`index/codex_history.rs`（消息行）和 `index/codex_usage.rs`（用量），行为测试是 `crates/core/tests/codex_sessions.rs`、`codex_history.rs`、`codex_usage.rs`。

P1 接入线程发现和恢复。P2 的 core 从历史库读对话、建消息行和生成 TXT（§7）。文本搜索查索引，正则搜索不带 Tools 时读索引和之后投影的新条目，带 Tools 时按页读历史库（§8）。收藏可独立提供同一套历史条目给阅读、搜索与导出（§9）。只有输入历史的行从 `history.jsonl` 读卡片。P3 从 rollout 读每次调用的用量，记进 Codex 账本和索引（§10）；rollout 的其余正文不读。

## 1. 数据源

Codex 根：`ASM_CODEX_DIR` > `CODEX_HOME` > `~/.codex`（`codex::CodexDir::from_env`）。CLI 的全局 `--codex-dir DIR` 优先于环境变量。数据库目录另算：根下 `config.toml` 的 `sqlite_home`（`~` 展开，相对路径按根）> `CODEX_SQLITE_HOME` > 根。实测两者同时设时配置文件优先；设了 `CODEX_SQLITE_HOME` 后 Codex 不再读根里的旧库，而是在新目录建库、从 rollout 回填线程，所以「库在哪」只按这个优先级找，不要因为根里也有库就去读它。

| 位置 | 内容 | ASM 怎么用 |
|---|---|---|
| `<库目录>/state_<n>.sqlite` | `threads` 一线程一行；`thread_spawn_edges(parent, child)` 子线程关系 | 线程清单与元数据的主来源 |
| `<库目录>/thread_history_<n>.sqlite` | `thread_turns`、`thread_items`、`thread_history_projection_state`，对话的分页历史 | 查询线程是否存在并提供对话、消息行与导出所需的条目（§7），收藏时固化这些条目（§9） |
| `<收藏根>/codex/<thread-id>/` | 线程的独立收藏包，含历史条目、元数据及已有 rollout | 收藏行的详情、搜索、导出和 Finder 定位（§9） |
| `<根>/sessions/YYYY/MM/DD/rollout-<时间>-<uuid>.jsonl[.zst]` | 线程的完整记录，首行 `session_meta` | 定位记录在哪、以什么形态；状态库读不了时从首行建行；用量的唯一来源（§10） |
| `<根>/archived_sessions/rollout-…` | 归档线程的 rollout，**平铺**，不按日期分目录 | 同上 |
| `<根>/history.jsonl` | 输入历史，一行一条 `{session_id, ts（秒）, text}`；Codex 删线程时**不删**这里的行 | 每线程的首末输入与条数；状态库里没有的线程 = 被 Codex 删掉的线程 |
| `<根>/session_index.jsonl` | `{id, thread_name, updated_at}`，用户给线程起的名字，同一 id 后写的为准，空名字等于清除 | 标题的第二来源 |
| `<根>/models_cache.json` | 模型目录，包含 `slug`、`context_window`、`effective_context_window_percent` | 仅在最新调用没有窗口值时计算 Ctx 的有效窗口（§10.5） |
| `<库目录>/state_5.sqlite_wal_migration_backup/` 等 | `codex migrate-nfs-db` 留下的整库备份 | 不读：库文件只认库目录**顶层**的普通文件 `state_<n>.sqlite` / `thread_history_<n>.sqlite`，`n` 最大的优先，不递归、不用前缀通配 |

规模（冻结副本，2026-11-24 00:42）：状态库 689 个线程；rollout 686 个（明文 196、`.zst` 490），3 个线程没有 rollout；`history.jsonl` 涉及 1011 个线程，其中 625 个在状态库里，386 个只剩输入历史；没有归档线程。

### 1.1 `threads` 表用到的列

`id`、`rollout_path`、`created_at(_ms)`、`updated_at(_ms)`、`recency_at(_ms)`、`source`、`model_provider`、`cwd`、`title`、`tokens_used`、`archived`、`git_sha`、`git_branch`、`git_origin_url`、`cli_version`、`first_user_message`、`agent_nickname`、`agent_role`、`agent_path`、`model`、`reasoning_effort`、`thread_source`、`name`、`originator`。

列按 `pragma_table_info('threads')` 探测，缺的列按 NULL 读（`codex/store.rs::read_state`），只有没有 `threads` 表或没有 `id` 列才算这个库不可用。毫秒列缺失时退回秒列。缺 `originator` / `thread_source` / `agent_*` 时从 rollout 首行补，这几项决定 Kind 和昵称。`model_provider` 优先取状态库，缺值时也从首行补，用于计价和 Metadata 的 Provider。其余缺列按各字段的读取规则处理。

实测取值：`source` 是字符串（`cli`、`vscode`、`exec`）或 JSON（子线程是 `{"subagent":{"thread_spawn":{parent_thread_id, agent_nickname, agent_path, agent_role, depth}}}`）；`originator` 有 `codex-tui`、`codex_exec`、`vibench_dispatcher`、`probe`；`thread_source` 有 `user`、`subagent` 和空值（41 个，都来自 `vibench_dispatcher`）。689 个线程的 `title` 全部等于 `first_user_message`，621 个有 `name`。

### 1.2 rollout 首行 `session_meta`

`payload` 里 ASM 读：`id`、`timestamp`、`cwd`、`originator`、`cli_version`、`source`、`model_provider`、`thread_source`、`parent_thread_id`（或结构化 `source` 里的 `parent_thread_id`）、`agent_nickname` / `agent_role` / `agent_path`、`forked_from_id`、`git.{branch, commit_hash, repository_url}`（`codex/rollout.rs`）。`.zst` 用 zstd 流式解压，只读到第一个换行，首行上限 8 MiB。

首行按对象成员读（`rollout.rs::members`）。每个成员先原样取成 JSON 文本，再把用到的字段一个个单独解析。所以：
- 一个字段坏了（类型不对，或者数字大到读不了，如 310 位整数、`1e400`），只有这个字段算未知；
- 没用到的成员里的数字不会被转换；
- 同一个键写了两次，取最后一个值，和整行读成 `serde_json::Value` 的结果一样，其他字段照常。

`type` 是 `session_meta`、但 `payload` 不是对象（缺失、`null`、数字、字符串、数组）的首行，算什么都没读到。扫描不会把它记成「首行已读」，下次扫描会再读。空对象 `{}` 算读到了。（返工 r1 的 C22、r2 的 C23 / C24，测试在 `rollout.rs` 和 `tests/codex_sessions.rs`。）

fork 还带 `forked_from_ordinal_exclusive`、`history_base`。ASM 读 `history_base.end_ordinal_exclusive`（没有时 `forked_from_ordinal_exclusive`）作为 fork 的基点 `CodexThread::fork_base`：fork 的对话是祖先在这个序号之前的部分，再接它自己的（§7）。带父线程上下文生成的子线程也写 `forked_from_id`，但没有基点。子线程与 fork 不互斥：冻结副本里 fork 7 个、子线程 22 个，其中 3 个两者都是（都在 `.zst` 里；probe 说有 18 个压缩文件同时是两者，按首行逐个核对只有 3 个带 `forked_from_id`，18 是压缩子线程文件的总数）。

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

**标题**：`threads.name` > `session_index.jsonl` 的名字 > 客户端标题（只在它不等于首条消息时）；都没有时界面按首条输入显示；连首条输入都没有的子线程用昵称。标题是 `session_index.jsonl` 给的名字时，`CodexThread::named_in_index` 为真，用来判断这个家目录是否有过名字（§5）。冻结副本里这样的行是 0 个：有名字的线程，名字都已在 `threads.name` 里。首条输入取 `first_user_message`，没有时取 `history.jsonl` 的第一条。末条输入和输入条数来自 `history.jsonl`。历史库读过的线程（§7）改用对话：输入条数 = 它的 `prompt` 行数（fork 含祖先部分），首条输入 = 它自己的第一条有文字的输入（不取祖先的，与 Codex 的 `first_user_message` 一致），末条输入 = 最后一条有文字的输入；改过的文件 = 它自己已完成的 `fileChange` 的路径（含改名的目标路径），不从命令文字里猜。

**时间**：开始 = `created_at_ms`；更新 = `recency_at_ms`（没有时 `updated_at`）。不是日期的值按不知道处理：0、负数、9999 年以后，以及乘 1000 会溢出的秒数（`codex::date_ms`）。毫秒列不是日期时退回秒列。`history.jsonl` 里时间不是日期的行照样算它线程的一条输入，只是时间不知道：排在已知时间的输入之后，不参与开始、更新时间。时间字段单独降级：越界的整数、超出 i64 的整数、小数、字符串、没有这个字段，都算不知道（`side::HistoryLine::ts` 按任意 JSON 读）。所以输入全都没有日期的线程照样有行。只有解析不了的行（不是 JSON 对象，`session_id` 缺失、为空或不是字符串，`text` 不是字符串）才跳过。降级行（只有 rollout）的更新时间取线程活动的证据：最后一条输入、首行的创建时间，两者取较晚。两者都没有就是不知道（`updated_at = 0`），不用文件修改时间，因为压缩、复制、迁移 rollout 都会改它。历史行取账本记下的时间与最后一条输入的较晚者。

**Kind**（`session::codex_kind`，按序第一个成立的）：

1. `subagent`：`thread_source = subagent`，或 `source` 是结构化的 `subagent`；空的 `thread_source` 不算
2. `exec`：`originator = codex_exec` 或 `source = exec`
3. `cli`：`originator = codex-tui`
4. `app-server`：其他非空 `originator`
5. `other`

历史行一律 `history`。冻结副本：cli 625、subagent 22、app-server 41、exec 1、history 386。

**关系**：`parent_id` 依次取 `thread_spawn_edges`、结构化 `source` 里的 `parent_thread_id`、首行的 `parent_thread_id`；父线程的 `subagent_count` 是指向它的子线程数。`forked_from` 来自首行。`thread_spawn_edges` 的两列单独探测，缺表或缺列时没有这部分关系，线程照常读。

**内容在哪**（`Locator::codex_holdings`）记录 rollout 是否存在、形态（`Plain` / `Compressed`）、是否归档、历史库里是否有该线程、`history.jsonl` 是否有输入，以及有没有收藏。`Locator::original_file` 是原 rollout 路径，`Locator::reveal_path` 优先给出收藏包目录。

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
  - 例外是这次有用量要记（§10.4）：用量在索引提交前写进账本，写不进就整次扫描回滚，Claude 部分也不提交，和 Claude 账本被锁一样（app 发 `ScanSkipped`，`asm` 报忙）。
- 状态库缺失或读不了：只从 rollout 首行补索引里还没有的线程（`CodexState::Degraded`），已有的行不改不删。
- 名字分三种情况：
  - 读到了名字。
  - 读到了文件，但这个线程没有名字（从没起过，或空名字清掉了）。
  - 没读到证据：`session_index.jsonl` 读失败，或它不在了、而索引或 Codex 账本里有标题来自它的行（`named_in_index`）。

  只有前两种算这次的观测。第三种情况下，这个文件给的名字取 Codex 账本记的（各索引最后记下的），账本里没有这个线程时取这一行原来的；这样的标题不写进账本，账本保留它自己的。从没有过这个文件、也没有来自它的名字时（首次安装），文件不存在就算没有名字，Codex 第一次改名才建它。
- `history.jsonl` 读失败，或者索引里已有来自它的输入、它却不在了：每行保留原来的首末输入与条数，这次不建历史行，也不删任何行。首次扫描、或索引里没有来自它的输入时，文件不存在就算没有输入，照常建状态库的行。
- 删除：只有读到了状态库、而且确实读到了 `history.jsonl` 的扫描（见上一条），才删两边都没有的线程的行；删后没有会话、也没有 Claude 目录名的项目一起删。
- 重建（`Db::clear_all`）保留 Codex 行和它们所在的项目，清空 `meta_path`，把 `codex_root` 转存为 `codex_root_before_rebuild`，并把 `codex_version` 加一。来源被锁、读不了或 `history.jsonl` 不在时，重建不会先清空再写进零行。下一次读 Codex 的扫描收尾：同一个根就在保留的行上照常增量，首行全部重读；根解析不了就保留这些行并恢复 `codex_root`；换根时清理旧根的行。共享收藏目录不可枚举时，来自当前收藏根的行会保留到目录可读后再更新。
- 两次扫描同时读 Codex（app 和 `asm`，或两个 `asm`）时，按计数判断，不比较时钟。所以时钟回拨后串行扫描照常推进，同一毫秒的两次扫描也分得开。
  - 索引：`meta.codex_version` 记 Codex 行写过几次，只增，重建也保留并加一。`prepare` 在读 Codex 的任何文件之前读它，写的时候在事务里再读一次。变了就说明别的扫描（或一次重建）在这之后写过，这次 Codex 部分整个不写（`CodexScanReport::superseded`），Claude 部分照常；没变就写，并把它加一。
  - Codex 账本：同样的计数在账本的 `meta.observed`（§6）。它变了，这次的行照写进索引，账本这次不记（`ledger_superseded`）。
  - 结果是先提交的为准，后提交的这次不写 Codex，不管谁读得晚。读得早的先提交时，索引和账本暂时停在较早读到的值，下一次扫描更正。前提是线程还在状态库里：线程恰在下一次扫描前被删，历史行就带着较早的值（协调者认可的残留）。
- 0f929a4 记的 `meta.codex_observed_at` 不再使用。
- 索引 `meta` 记 `codex_root`；换了 Codex 根要换索引或重建。不读 Codex 的扫描（app 这一期）不碰 Codex 行，它的重建也保留 Codex 行。

冻结副本上只扫 Codex：冷扫 0.23 s（1075 行，读 686 个 rollout 首行），无变化重扫 0.05–0.08 s。P2 起冷扫还要读对话（§7）。

`CodexScanReport` 的耗时只算 Codex 自己：`read`（`prepare`，事务外读文件）+ `write`（事务里写它的行）= `elapsed`，中间 Claude 的解析和写入不算进去。

## 6. ASM 的 Codex 账本

`usage-ledger-codex.sqlite`，在索引同目录（`claude::paths::codex_ledger_path`），表结构在 `crates/core/src/codex/ledger.sql`（v1：`meta`、`threads`）和 `ledger_usage.sql`（v2 加的用量三张表，§10.4），版本 `CODEX_LEDGER_VERSION`（2）。迁移按自己的版本号走（`CodexLedger::migrate`），1 → 2 只加表，不动 v1 的行。比本版本新的库不打开（这一期不写它，Codex 行照常建）：P2 的二进制遇到 v2 只提示，不删不改。`threads` 一线程一行：项目路径、工作目录、标题、首条输入、开始与更新时间、模型、CLI 版本、分支、完整的 `CodexThread`（`facts`），以及事实来自状态库还是 rollout。

app 和 `asm` 的索引共用这份账本。`meta.observed` 记有几次扫描在这里记过（`CodexLedger::observed`）。扫描在读 Codex 的文件之前读它，记的时候在账本的写事务里再比一次（`CodexLedger::write`）：

- 变了：别的扫描（任一个索引的）在这之后记过，它读到的可能更晚，这次一行不写。
- 没变：写入与读到的账本内容不同的行，并把计数加一。行一行没变也要加，所以读得晚、内容与账本相同的扫描，也挡得住读得早、内容不同的扫描。

写入规则：

- 来自状态库的事实覆盖任何旧值；来自 rollout 的只在没有时插入；只增改不删。
- 标题不是这次读到的时（§5 名字的第三种情况），保留账本已有的标题。
- `seen_at` 是写入时刻，只供查看，不参与比较。
- 写在索引事务提交前。

损坏时改名为 `usage-ledger-codex.corrupt-<时间>.sqlite` 再新建，计数从零开始。

用途：线程被删后的历史行、索引重建后，都从这里恢复项目、标题和元数据（S5），以及用量（§10.4）。它不存对话内容。

## 7. 历史库与对话

代码在 `codex/history.rs`（读表）、`codex/items.rs`（条目怎么读）、`codex/conversation.rs`（卡片与导出）和 `index/codex_history.rs`（消息行与增量）。对话数据由历史库提供，收藏包保留可独立读取的副本（§9）。

### 7.1 读哪些表

| 表 | 列 |
|---|---|
| `thread_turns` | `thread_id`、`turn_id`、`rollout_ordinal`、`status`、`error_json`、`started_at` / `completed_at`（秒）、`duration_ms` |
| `thread_items` | `thread_id`、`turn_id`、`item_id`、`rollout_ordinal`、`created_at_ms`、`item_json`、`item_type`、`updated_at_ordinal` |
| `thread_history_projection_state` | `thread_id`、`next_rollout_ordinal`：Codex 已把 rollout 投影到哪一行 |

- 连接同 §3。读之前用 `PRAGMA table_info` 核对这些列（`HistoryDb::missing_layout`），缺了就不读：阅读返回 `Unrecognized(缺的列)`，扫描保留各行原有的消息。
- **每列单独读**：值的类型和 schema 不符（时间戳是文字、状态是 blob、`next_rollout_ordinal` 不是数），只有这个字段算未知，整条记录照读，一条坏记录不会让整批读取失败。不是数的 `next_rollout_ordinal` 当作线程不在投影表。不是整数的 `rollout_ordinal`（文字、blob、null，或 INTEGER 列照原样存下的 2.5 这类小数）在阅读顺序里没有位置：条目和回合的每次读、每页、每个计数都只取 `typeof(rollout_ordinal) = 'integer'` 的行（`history.rs` 的 `WHOLE`），所以这样的行既不读也不计，分页的游标也总能往前走（返工 r2，D7）。
- 一条线程（连同 fork 的祖先部分）在一个读事务里读完（`HistoryDb::read_view`），回合、条目和投影进度来自同一个快照。
- 自己的条目只读到投影的 `next_rollout_ordinal` 之前，之后的等 Codex 投影完、下次扫描再读。
- 要一页一页读的调用方用 `HistoryDb::items(thread, ItemFilter { after, below, changed_since, types }, limit)`，按序号升序，下一页的 `after` 是这一页最后一条的序号。`types` 同时取类型列为空串的条目，由 JSON 的 `type` 决定它是什么（§7.3）。`changed_since` 取这个序号起新增（`rollout_ordinal`）或被改（`updated_at_ordinal`）的条目，两部分各走自己的索引（§7.7）。

冻结副本（`cdx-p1-verify/codex-fz`）：
- 库 723 MB，693 个线程有回合。
- 回合状态：`completed` 1526、`interrupted` 30、`failed` 22、`inProgress` 1。
- 条目类型：`commandExecution` 69732、`reasoning` 42715、`agentMessage` 10129、`fileChange` 8652、`userMessage` 2691、`imageView` 2241、`sleep` 1225、`contextCompaction` 423、`subAgentActivity` 151、`webSearch` 85、`collabAgentToolCall` 52、`mcpToolCall` 41、`plan` 3。
- `reasoning` 的 `summary` 全是空的，所以没有 thinking 行。
- 所有条目都有类型列，时间戳都是整数；类型列为空串（schema 默认值）、文字时间戳的情况是返工 r1 照审阅造的数据验证的。
- `item_type` 列在 `item_json` 之后。按类型过滤时，SQLite 要沿着命令输出的溢出页走到这一列，页缓存是冷的时候等于把库读一遍（§7.8 的冷扫 4.3 s 里读占 2.7 s）。

### 7.2 阅读顺序与卡片

- **顺序**：回合按 `rollout_ordinal`，序号相同时补出的回合在前（它从第一条条目处就开始了），再按回合 ID（`HistoryTurn::order`；表上没有 Codex 的唯一索引时也会有两行同序号）。回合内的条目按各自的 `rollout_ordinal`。索引、阅读、导出、扫描都用这一个顺序（`history::sort_turns`，`turns()`、`place_missing`、`conversation::turns_of` 都按它排），所以并列的两个回合各自的条目挨在一起（返工 D9，schema 16：原来阅读器按回合的第一条条目排、索引按回合序号拼键，两个回合的行在索引里交错）。条目归它 `turn_id` 的回合，所以下一回合开始后才写完的命令结果仍留在原回合。条目的回合不在表里时（没有这一行，或它的序号不是整数，§7.1），`HistoryDb::read_view` 补一个回合（`HistoryTurn::placed`）。补出的回合放在这个回合序号最小的有效条目处，条目是什么类型都算（`place_missing`）。这个位置只从回合索引 `(thread_id, turn_id, rollout_ordinal)` 里读，不读正文；只有某段读到了找不到回合的条目时才查。这样索引只读可索引类型、阅读器读全部类型，补出的位置仍然一样，消息顺序、卡片编号、末条输入和导出都一致（返工 r3，D8：原来取的是这次读到的第一条，索引会跳过前面的工具条目，排到后面去）。
- **卡片**：
  - 每条 `userMessage` 开一张编号卡，文字为空也开：编号卡数 = 输入条数。
  - 没有 `userMessage` 的 Codex 回合是 AUTO 卡（`automatic`）。
  - `contextCompaction` 收起当前卡，放一个压缩标记，同一回合剩下的条目进 AUTO 卡（`continued`）。
  - 什么都没显示的回合（没有条目，或条目都是空的）是一张空 AUTO 卡。只有压缩的回合只显示压缩标记；它不是 `completed` 时，标记后再放一张空的 `continued` 卡写结束状态（冻结副本里只有压缩、`completed` 的回合 3 个）。
- **回复**：
  - `agentMessage` 的 `phase` 是 `final_answer`（或没写 phase）、并且后面再没有步骤时，是回复。
  - 其余的 `agentMessage`（`commentary`）是文字步骤，非空的 `reasoning` 摘要是思考步骤，空的不显示。
- **结束状态**放在这个 Codex 回合的最后一张卡上：
  - `failed` → `ApiError`，文字取 `error_json.message`；
  - `interrupted` → `Interrupted`；
  - `inProgress` → `TurnEnd::InProgress`（P2 新增）；
  - 这三种都不把最后一条回答提为回复。
  - `completed` 和不认识的状态：有回复是 `Completed`，否则 `NoReply`。

### 7.3 条目类型

每个字段单独读（同 §1.2 的做法）：类型不对、或者是读不了的数（`1e400`），只有这个字段算未知。`item_json` 不是对象时，这条按 `item_type` 显示，原文放进 `item_json` 字段，计入 `skipped_lines`。

类型以 `item_type` 列为准；列是空串（它的默认值）时用 JSON 的 `type`（`Item::parse`）。阅读、导出、索引都经 `Item::parse`，索引的按类型过滤也取空串的条目（`coalesce(CAST(item_type AS TEXT), '') IN ('', …)`，与读取器读这一列的方式相同），所以三处认的是同一个类型。

| `item_type` | 卡片里 | 进索引 |
|---|---|---|
| `userMessage` | 编号卡的输入：`content` 里 `text` 段用空行连起来；`skill` / `image` / `localImage` 和其他段记为附件 | `prompt` |
| `agentMessage` | 回复或文字步骤（`text` 去掉首尾空白） | 非空时 `reply`（含 commentary） |
| `reasoning` | 思考步骤（`summary` 的各段） | 非空时 `thinking` |
| `contextCompaction` | 压缩标记 | 无 |
| `commandExecution` | 工具 `commandExecution`。参数是去掉 `/bin/zsh -lc '…'` 外壳的命令，字段有 Command、`cwd`，结果是 `aggregatedOutput`。`exitCode` ≠ 0 或状态 `failed` / `declined` 时算出错 | 无 |
| `fileChange` | 参数是路径，用 `, ` 连；字段 `changes` 是「类型 路径」，改名写成 `→ 新路径`；结果是各段 diff | 无（只给「改过的文件」，只算 `completed` 的） |
| `mcpToolCall` | 工具名用 `tool`。字段有 `server` 和 `arguments` 的各键，参数取第一个非空值。结果是 `result.content[].text`，没有时用 `error.message` 并算出错 | 无 |
| `webSearch` | 参数是 `query`，结果是各条的 title、url、snippet | 无 |
| `collabAgentToolCall` | 参数是 `tool`，字段有 `tool`、`receiverThreadIds`、`prompt` | 无 |
| `subAgentActivity` | 参数是「`kind` `agentPath`」，字段有 `kind`、`agentThreadId`、`agentPath` | 无 |
| `plan` | 参数是第一行，结果是全文 | 无 |
| `imageView` | 参数是 `path` | 无 |
| `sleep` | 参数是「`durationMs` ms」 | 无 |
| 其他（不认识的） | 工具名是类型名。字段是它里面所有的字符串，按写入顺序，键用 `.` 连，跳过 `id`、`type`；参数是第一个 | 无 |

### 7.4 fork 的前缀

- **扫描时算**（`index/codex.rs::history_prefix`）：沿 `forked_from` + `fork_base` 往上走。
  - `below` 取一路上最小的基点。
  - 前缀按从老到新存进 `CodexThread::history_prefix`（`HistorySegment { thread, below }`），是行指纹的一部分。
  - 停下来的三种情况：
    - 祖先没有行或不在历史库里：`history_gap = Missing { thread }`。
    - 回到走过的线程：`Cycle { thread }`，只绕一圈。
    - 祖先没有基点：停，不算缺。
  - 没有基点的 fork（带父线程上下文生成的子线程）没有前缀：它拿到的上下文只在它的 rollout 里。
- **读时**：`SessionSummary::history_view()` 给出 `HistoryView { thread, prefix, gap }`。每个祖先读 `below` 之前的回合和条目，再读自己的。读的时候祖先已没有回合，就记 `Missing`，丢掉它和更老的部分。
- **祖先部分的状态**（`history::PartState`，读时在同一个读事务里记下）：祖先当时的投影 `next`（整条线程的，不截到基点）、基点前的条目数和回合数。增量怎么用它见 §7.7。
- 冻结副本：fork 7 个。4 个有基点，前缀长 1–4（一条连续 fork 的链）；3 个是没有基点的子线程。没有缺段。

### 7.5 读不了的原因（`model::Unreadable`）

| 原因 | 何时 |
|---|---|
| `Deleted` | 历史行：Codex 删了线程（行上就能判断，`Locator::unreadable`） |
| `NotInHistory` | 状态库有这个线程，历史库没有它的回合（行上判断） |
| `NoDatabase` | Codex 家目录没有历史库 |
| `Gone` | 行说在，读时历史库已没有它的回合 |
| `Unavailable(原因)` | 打不开、被锁（`Codex holds it locked`）等 |
| `Unrecognized(缺的列)` | 表结构不是这个版本认识的 |

扫描时同样的情况不删任何行，原因写进 `CodexScanReport::conversations.unread`：打不开（被锁、不是数据库）时是 `HistoryDb::open` 的错误链（含库的路径），缺列时是「路径 lacks 列」，读的过程中 SQLite 出错时是那条错误。

`Locator::reader()` 为有历史库条目的 Codex 行（`in_history_db`）或可读收藏快照给出 `Reader::CodexHistory`。只有输入历史的行使用 `Reader::History`。无法读取对话的行由 `Locator::unreadable()` 给出原因。

### 7.6 消息行与逻辑地址

- **哪些条目有行**：每条 `userMessage` 一行 `prompt`（空文字也写，所以 `prompt` 行数 = 编号卡数）；非空 `agentMessage` 一行 `reply`；非空 `reasoning` 摘要一行 `thinking`。工具条目没有行，命令输出不进 FTS。fork 的行含祖先部分的条目。
- **行上的字段**：
  - `address = 'item'`，`turn_id`、`item_id`、`part` 是逻辑地址（`model::ItemAddress`，`MessageRow::at`）。Claude 的行是 `address = 'offset'`，字节偏移照旧。
  - `byte_offset` 存阅读顺序键（`items::reading_key`）：`(视图里的部分 << 56) | (回合在这一部分里的位次 << 28) | 条目序号`，部分是前缀下标，自己的排在最后；位次是这一部分的回合按 §7.2 的顺序排好后的下标（schema 16 起，原来是回合序号）。所以按 `byte_offset` 排序就是阅读顺序，并列的回合的行也不会交错。
  - `byte_len = 0`；`uuid` 是 `item_id`；`ts` 是 `created_at_ms`。
- **part**：`userMessage` / `agentMessage` / `reasoning` 都是 0；工具条目依次是它的字段（`Tool::fields` 的下标）、再是输出（下标 = 字段数），空的文字跳过但不重新编号（`Item::texts`）。正则扫描的命中用同一套编号（`Item::search_texts`，§8）。
- **命中对到卡片**：`Conversation::codex.anchors` 是每条读到的条目的 `ItemAnchor { turn_id, item_id, place }`，`place` 是卡片下标加 `Part::Prompt` / `Reply` / `Step(i)` / `Summary`（压缩）。空的 reasoning 是 `None`。按 `item_id` 查就能从行或扫描命中找到卡片的位置。
- **计数**：`Db::stats_for(Some(provider))` 只数那个来源的消息（`messages_counted` 索引加了 `address` 列）；`asm` 和 app 的状态栏都只数 Claude 的。

### 7.7 增量

`codex_history` 每线程一行 `HistoryMark`（JSON）：读的视图、当时投影的 `next`、前缀各祖先部分当时的状态（`prefix: Vec<PartState>`，§7.4）、自己条目总数、最大阅读键、`prompt` 行数、首末输入、改过的文件、自己的部分有没有补出的回合（`placed`）、`next` 之前自己的回合按顺序的摘要（`turns`，FNV-1a，schema 16）。扫描在写事务外读（`prepare`），在事务里写，和 Codex 行受同一个 `codex_version` 守卫。

| 情况 | 做法 |
|---|---|
| 视图、`next` 没变，祖先的投影也都没动 | 不读 |
| `next` 变大 | 只读这个序号起的可索引条目（`userMessage`、`agentMessage`、`reasoning`、`fileChange`，加类型列为空串的）：`rollout_ordinal ≥ 旧 next` 的是新增，`updated_at_ordinal ≥ 旧 next` 且序号更早的是被改。新增的用 `rollout_ordinal` 选，也用它计数，所以用默认更新序号 0 写入的新条目也会选到。追加新行 |
| 追加时：条目总数对不上（`现在 ≠ 记的 + 新增`，即旧条目没了）、读到被改的旧条目、读到的条目里有补出的回合、上次读时就有补出的回合（记号的 `placed`：回合行后来补上，旧行的阅读键要跟着改）、旧 `next` 之前的回合和记号的 `turns` 对不上（那之前多了或少了回合行，位次变了）、新行的阅读键不大于已有的最大键（较早回合迟到的回复） | 整条重读 |
| `next` 变小、线程不在投影表、视图变了（fork 链变了） | 整条重读 |
| fork 的祖先投影往前走了（`HistoryDb::check_prefix`）：基点前的条目数或回合数变了，或基点前有条目的 `updated_at_ordinal ≥ 记号里祖先的 next` | 整条重读（多层 fork 的每个祖先都查） |
| fork 的祖先投影往回退了（恢复了备份）、从投影表消失或新出现 | 整条重读：读时依据的内容可能已不在，被撤回的条目的更新序号还会比记号里的小（返工 r2，D6） |
| fork 的祖先投影往前走了，但基点前什么都没变 | 不读，只把记号里的祖先状态改成现在的（`HistoryUpdate::Mark`），下次从这里比 |
| 行不再是 `CodexHistory`（历史库没了这个线程） | 删掉它的消息和记号 |
| 历史库这次打不开、读不了，或状态库降级 | 什么都不动（`HistoryScan::unread` 记原因，§7.5） |

恢复备份后，如果 Codex 在下次扫描之前又把投影推回同一个 `next`，内容却不同，这个变化看不出来；线程自己的 `next` 也有同样的限制。祖先投影没动时不查祖先部分：条目只会随 Codex 投影的新 rollout 行而改，改它的那一行的序号就是新的 `updated_at_ordinal`，所以它一定不小于读时的祖先 `next`。查的时候按 `updated_at_ordinal` 的索引找候选（SQL 里写 `+rollout_ordinal`，免得 SQLite 改走序号索引、把基点前每条的 JSON 都读一遍）。

增量读的两部分各走自己的索引：新增按 `(thread_id, rollout_ordinal)`，被改按 `(thread_id, updated_at_ordinal)`，用 `UNION ALL` 合起来按序号排。e0261be 的写法只有一个条件，SQLite 会走序号索引、把线程在 `next` 之前的每条都读一遍（`updated_at_ordinal` 在 `item_json` 之后）。

整条重读替换这个线程的全部行。追加只插新行，不重排、不改旧行，所以结果与重读一致：`codex_history.rs` 的 `full_and_incremental_reads_agree_at_every_cut` 逐个序号验证，`appends_and_changes_in_place_are_read_as_a_new_index_reads_them` 做普通追加、默认更新序号的追加、原位修改三种的差分，`an_ancestor_s_item_changed_before_the_base_reads_its_forks_again` 验证两层 fork。行上的输入条数等事实在算指纹前从记号写上（§4），没有记号时用 P1 的 `history.jsonl` 规则。`Db::clear_all` 连消息一起清空 `codex_history`，重建后整条重读。

### 7.8 实测

冻结副本，只有 Codex、Claude 目录为空（`codex_history.rs::real_codex_conversations`，release）：

- 页缓存冷时冷扫 4.3 s（读 2.7 s、写 1.6 s），热时 1.8 s（读 0.5 s、写 1.3 s）；写主要是 FTS。
- 无变化重扫 0.025–0.07 s。
- 14652 行（`prompt` 3948、`reply` 10704），693 个记号，索引 33 MB。
- 逐线程对账：`prompt` 行 = `user_msg_count` = 编号卡 = 导出的 `<user>` = SQL 直接数的 `userMessage`（含前缀），693 个线程 0 处不符；每行都在卡片上找得到位置。
- 读全部 693 个线程的对话热缓存 1.8 s，最慢一条 0.04–0.11 s。
- 返工 r1（schema 13）重跑：冷扫 3.6 s（读 2.3 s、写 1.2 s），无变化重扫 0.025 s，行数、记号数、对账结果与上面相同。

加上冻结的 Claude 副本时，索引从 343.9 MiB 增到 371.9 MiB。

审阅的四个反例（`real_codex_counterexamples`，在冻结副本的克隆上依次造出）每步之后增量索引与新建索引逐行相同，改过的文字 FTS 命中数也相同：D1 改祖先基点前的回答，祖先和 4 个 fork 整条重读（0.53 s）；D2 让基点前的输入类型列为空，同样 5 条；D3 文字的 `created_at_ms`，那条线程照常整读；D4 用默认更新序号追加一条回答，追加 1 行。改完的克隆再做逐线程对账仍是 0 处不符。

返工 r2（schema 14）在新的克隆上再跑：D1–D4 结果同上。D6 取最长的 fork 链（一条 4 层的链，4 个 fork 都在上面），先备份最老的两个祖先，再改它们基点前的回答。之后增量与新建索引一致，命中 5 条线程。把备份放回后第一次扫描整读 5 条，命中 0 / 0；下一次扫描什么都不读，命中仍是 0 / 0。冻结副本上的逐线程对账仍是 0 处不符：冷扫 3.8 s，无变化重扫 0.03 s。

返工 r3（schema 15）又在一份新克隆上跑，D1–D6 的结果和上面一样。D8 的做法：给第四条线程加回合 A 和回合 B。A 的序号是 `next + 0.5`，先有一条命令，然后是一条输入；B 在中间，也有一条输入。这条线程整读，增量与新建索引一致。索引和导出的末两条输入都是 A、B，末条输入是 B。改完的克隆做逐线程对账 0 处不符，共 14655 行。冻结副本上也是 0 处不符；冷扫 4.6 s，比 r2 慢的部分在页缓存，无变化重扫 0.03 s。真实数据里没有找不到回合的条目，补位查询一次都没跑。

## 8. 搜索

### 8.1 文本模式

查索引的全文表（§7.6 的行），和 Claude 的行一起，按搜索对象（界面传来的会话）限定，不再按来源过滤。命中会话的第一个命中按 `byte_offset`（阅读顺序键）取最小的那一行，`SessionHit::first_at` 是它的逻辑地址。app 的文本模式不含 `thinking`（和 Claude 一样）。

### 8.2 正则模式（`search::codex`）

- **不带 Tools 范围：读索引里的行**（决定 19，`search_rows`）。搜索请求带每个 Codex 行的 `HistoryView` 和会话 ID。先在索引的一个读事务里取这条线程的记号和 `messages` 行（§7.6，fork 含前缀，按 `byte_offset` 即阅读顺序），再到历史库核对这些行是不是「现在读历史库会得到的」（`index::codex_history::current_rows`）：
  - 记号的视图与请求的相同，没有补出的回合（`placed`），有 `turns` 摘要和 `next`；
  - fork 的祖先部分没变（`check_prefix` 不是 `Changed`）；
  - 记号的 `next`（下称 since）之前，自己的条目数等于记号的 `items`，没有条目在 since 之后改过（`ItemFilter::changed_since`，类型同 §7.6），回合摘要相同；
  - 投影的 `next` 不小于 since。
  
  都成立时，在行上匹配，再从历史库按序号分页补读 since 到投影 `next` 之间、本范围类型的条目，补读的命中按回合顺序排在所有行之后；补读到属于 since 之前某个回合的迟到条目（它的位置在行中间），或上面任何一条不成立、索引没有这条线程、查索引出错，整条线程改读历史库（下一条）。结果与读历史库逐条相同（`codex_search.rs` 的决定 19 测试；真实数据 693 条线程 7 个查询逐条相同，全部走索引行）。
- **带 Tools 范围，或索引行不能用：读历史库**（`scan_view`）。按 `HistoryDb::view_parts` 给出的部分（祖先在基点之前的、自己在投影 `next` 之前的，祖先缺了就丢掉它和更老的，同阅读器）逐页读 `thread_items`：每页 512 条（`CodexSearch::page`），按 `rollout_ordinal` 接着上一页的最后一条，每页一条短查询。页与页之间看一次是否被新搜索取代。类型：不带 Tools 范围时 SQL 只取 `userMessage`、`agentMessage`、`reasoning`（加类型列为空串的，同 §7.3），按范围再减（只要用户的只取 `userMessage`）；带 Tools 取全部类型。
- **匹配**：每条用 `Item::parse` 解析，在 `Item::search_texts` 的每段文字上匹配，文字是 JSON 解码后的（转义符不是文字），空的文字不搜（同 Claude 的扫描）。不用 Claude 的字节预过滤（列里的文字是转义过的）。每段最多算一个命中，命中带逻辑地址（回合、条目、段）。段的角色与标签：`userMessage` 是 user、无标签；`agentMessage` 是 assistant、无标签；`reasoning` 是 assistant、`thinking`；工具的字段是 tool、`tool_use:<名字>`（名字同卡片：条目类型，MCP 调用用它自己的工具名），输出是 `tool_result`；损坏的条目（JSON 不是对象）按卡片的样子，原文是 `tool_use:<类型>` 的 `item_json` 字段；不认识的类型按能读出的字符串搜（§7.3）。
- **片段**：文字段同 Claude（命中前后各若干字）；工具字段给整个调用的各字段（命中的那段标出，过长的非命令字段截到命中附近），表格的预览取标出的那一行，前缀 `$ ` / `key: ` 同 Claude。
- **顺序与计数**：一条线程的命中全部计数，按阅读顺序排（部分、回合位次 §7.2、条目序号、段），只留第一个给表格；所以第一个命中就是对话里最先能看到的那个，也是索引给的第一个命中（`codex_search.rs` 的 R1 测试逐条比对）。片段只给排进前几名的命中现做（`Ranked`），其余只计数。
- **卡片上的标记**：扫描在整段文字上匹配，卡片只保留前若干字（同 Claude：正文 2 万字，工具字段 2000 字，工具输出 3000 字）。卡片按整段文字的匹配选窗口（core `Marked::new`，Claude 和 Codex 共用）：第一个匹配不完整地落在开头的窗口里时，窗口移到它前面：前面最多留 200 字，匹配长时少留，留到窗口刚好放下整个匹配为止，所以放得进窗口的匹配（跨过截断处的、长到接近窗口的）都整段显示；比窗口还长的匹配从窗口开头标到窗口末尾。字数按字符算，不按字节；窗口边上的匹配标出窗口里的那部分；整段只有空匹配（`^`、`$`、`x*`）时标出第一个空匹配处的一个字符（在文末时是前一个字符）。所以扫描数到的每段文字，卡片上都有标记。
- **读不了**：库不存在、打不开（被锁超过 500ms、不是数据库）或表结构不认得时，这次扫描的 Codex 线程都跳过并计数（`SessionScan::unread`），打开失败一次后不再重试；某条线程读到一半出错只跳过它；请求发出后历史库里已经没有的线程也计数（不算没命中）。Claude 的 transcript 照常扫。没有历史库视图的行（被删的线程、读 rollout 的行）不扫。索引打不开或查询出错（如重建前后缺表）时，不带 Tools 的线程改读历史库，不计入读不了；只有历史库本身读不了才计。投影序号是 SQLite 整数的极值（如 `i64::MIN`）时照常扫，不会溢出。
- **并行**：和 Claude 的 transcript 一起按会话分批（32 个一批）交给 rayon，每个工作线程从池里取一组只读连接（历史库，加上索引；`Threads`，用完放回，扫描结束全部关闭）。本机默认池 10 个线程，一次扫描开 10 组（`SessionScan::codex_connections`）。

### 8.3 实测（R4，`codex-fz`，release，3 次中位数）

693 条有对话的线程，历史库 723 MB（条目 JSON 486 MB，其中 `commandExecution` 452 MB；`userMessage` + `agentMessage` + `reasoning` 9.1 MB）。完整的表和测法见 `../sessions/2026-11-24-cdx-p2-search.md`。

| 模式 | 热缓存：首个结果 / 全部 | 第一次读：首个结果 / 全部（磁盘实读） |
|---|---|---|
| 文本 | 0.1–3.3 ms | 13 ms（2.2 MB） |
| 正则，不带 Tools，读索引行（决定 19，档 2） | 18–27 ms / 43–46 ms | 44–56 ms / 101–105 ms（约 52 MB） |
| 正则，不带 Tools，读历史库（决定 19 之前） | 116–155 ms / 218–233 ms | 0.51 s / 0.78 s（603 MB） |
| 正则，带 Tools（档 1 + 档 2） | 30–31 ms / 385–422 ms | 67 ms / 1.04 s（720 MB） |

热缓存是 4 个查询各自的中位数的范围；第一次读是新的 APFS 克隆上（系统按文件缓存页，克隆的页不在缓存里；读索引行时索引也换成克隆），读索引行是 3 个查询的中位数，其余是 `解析器`。「首个结果」是扫描交出第一批结果的时刻，之后还有 app 的事件通道和一帧绘制，没有量。

读历史库时按类型过滤省不了多少读：`item_type` 存在 `item_json` 之后，要读到这一列 SQLite 就得顺着大条目的溢出页链走（链不连续，指针图猜不中），全表按类型过滤时 SQLite 要读 9.1 万页（375 MB），系统预读再放大到 600 MB 上下。它省的是解析和匹配：热缓存下不带 Tools 只要带 Tools 的一半时间。所以不带 Tools 改读索引的行。带 Tools 第一次读仍要 1 s 左右，留到 P4 的性能验收。

### 8.4 CLI 按会话搜索与读取

`asm search` 在两种来源的候选会话上使用同一套 TERM、计数、片段排序和限额。Codex 的文字由 §8.1 的消息行提供。走扫描时，`search/codex_sessions.rs` 复用 §8.2 的索引校验和历史库分页，并按 CLI 的规则把工具字段合成一个输入项，输出算另一项。收藏从快照读历史条目。搜索片段的回合号按读序中已出现的 `userMessage` 计算，压缩或自动续跑不会另编号。

`asm transcript` 直接查状态库、历史库、rollout 首行与收藏目录定位线程。传入明文或 zstd rollout 时取首行 ID。传入快照时按 manifest 确认身份，目录改名后也能读。按 ID 跨来源解析时，Claude 只剩输入历史的会话也参与判断歧义，选中后才检查能否导出。

全文继续用原导出格式。阅读选项把原有回合卡里的条目交给 Claude 共用的格式化器。工具输入的格式也与 CLI 搜索共用。首个编号回合之前的自动内容放在 `<automatic>` 段，可用 `--grep` 读取 `turn: null` 的命中，工具命中需加 `--tools`。`--turns` 仍从 1 开始。

`asm session` 从线程自己的历史库条目或快照统计工具，用名与 CLI 搜索一致。会话卡的模型列表包含计入该会话的各响应模型。用量总数从 `Db::codex_counted_calls` 读逐响应字段，缺字段时对应总数为 `null`（文本为 `—`）。每条响应的输入都能拆分时，显示未缓存输入及缓存读写，否则仅显示已知的总输入。

## 9. 收藏快照

`codex/snapshot.rs` 在共享收藏根下发布 `codex/<原始线程 ID>/`。包里的 `manifest.json` 记录格式版本（目前是 1）、快照标识、线程身份与冻结的元数据、fork 视图、rollout 形态和子线程 ID。索引使用包路径和快照标识判断是否需要重建消息行。无效的版本或身份会被报告，其他线程继续扫描。

| 包内路径 | 内容 |
|---|---|
| `conversation.json` | `ThreadRead` 的回合位置、状态与条目原始 JSON。fork 按阅读顺序保存可见的祖先前缀，再保存线程自己的条目，同时保留已有的前缀缺段信息。 |
| `rollout.jsonl` 或 `rollout.jsonl.zst` | 当时存在的 rollout 字节。明文和压缩形态各自保留。搜索和详情使用上面的历史条目。用量入账不读这份：原件删掉后，用量从 Codex 账本恢复（§10.4）。 |
| `children/<子线程 ID>/` | 按索引里的父子关系和已保存条目里的协作工具引用收集子线程。子线程的原历史视图已清理时，从它已有的收藏复制正文、rollout 和已保存的后代。所有依赖按身份平铺，每条线程各有 manifest，索引只发现顶层收藏。 |

保存时独立读取线程及所需子线程，完整写入 `codex/.staging/` 下的目录后独占发布。保存失败会清理临时目录，两个保存操作同时到达时只发布一个。迁移遇到同 ID 的完整包时跳过并保留两份。同代包需要保有源包已有的子线程正文，子线程只有 rollout 的合法包也可跳过。目标位置存在空目录、普通文件或损坏的包时，返回该位置的冲突，保留源包、目标内容和原配置。旧根的 `codex` 若是普通文件，迁移保留该文件并继续处理 Claude 收藏。目录无法读取时迁移报错。跨卷迁移先复制并发布到新目录，失败时回滚。

收藏目录独立于 Codex 根。即使原状态库、历史库、rollout 和输入历史都消失，冷建索引也会从快照重建会话行和 FTS。阅读、正则搜索和 TXT 导出继续使用 `Item::parse` 与相同的回合和条目标识。Finder 显示收藏包。恢复仍检查原 rollout 和 P1 的约束。移除收藏时如果原历史视图已无法读取，应用会先确认再移到废纸篓。

无法枚举 `codex/` 时，扫描报告保存错误原因，Claude 扫描照常完成。增量扫描保留当前收藏根已有的 Codex 收藏行和消息索引。索引记录包所在收藏根解析后的路径。换收藏根时，旧根的快照退出索引，对应线程回到可读的原件或从索引移除。下一次成功枚举后，按当前目录里的实际包更新索引。

## 10. 用量与计价（P3）

`codex/usage.rs` 读 rollout，`codex/ledger.rs` 与 `ledger_usage.sql` 管理账本 v2，`index/codex_usage.rs` 处理增量、归属和会话行汇总。`pricing.rs` 按模型和供应方查价，`cost.rs` 算估价及换模型比较，`codex/model_catalog.rs` 读有效窗口，`usage.rs` 提供按来源的聚合。行为测试在 `crates/core/tests/codex_usage.rs` 和 `codex_pricing.rs`。`scripts/codex-usage/expected_usage.py` 和 `expected_price.py` 分别独立核对调用入账和计价、Ctx，用法见各自的 docstring。

会话表和详情显示 Codex 的调用用量、费用估价与覆盖、Ctx 和执行模型。Cost 从索引与账本取计入会话的调用来比较 OpenAI 模型。Usage、Today 和菜单栏从账本的小时桶汇总两种来源。回合卡的缓存诊断见 §10.9。

`asm cost` 使用相同的逐响应估价与覆盖数。总览按用量归属汇总，点名子线程时显示该线程的用量。`asm cache` 分别报告 Claude 重建和按 §10.9 判定的 Codex 读取下降，时间范围按后一次调用的时间过滤，`--by day` 取本地自然日。只有共享配置里的收藏根变化时，CLI 下次扫描在同一事务里重建自己的索引。完整契约见 [CLI 规范](../../skills/asm/references/cli.md)。

### 10.1 读哪些记录

| 记录 | 读什么 | 用途 |
|---|---|---|
| `token_usage_record` | payload 的 `thread_id`、`response_id`、`turn_id`、`root_turn_id`、`session_id`、`usage`、`thread_token_usage`；记录顶层的 `ordinal`、`timestamp` | 一次调用，入账的唯一依据 |
| `turn_context` | `turn_id`、`model` | 调用的模型 |
| `event_msg` / `task_started` | 记录顶层的 `timestamp` | 给缺时间戳的 `token_usage_record` 提供前序时间 |
| `event_msg` / `token_count` | `info.model_context_window`、`info.last_token_usage` | 前一次调用的窗口；核对它的 token，不入账 |

- 一次调用 = 一个 `(thread_id, response_id)`。同一个 `response_id` 再出现只算一次（`repeated`）；token 完全相同、`response_id` 不同是两次。没有 `response_id` 的记录不算（`unkeyed`）。
- `thread_id` 与文件所属线程不同的记录跳过，计 `foreign`（冻结样本为 0）。该记录和随后的用量通知不参与本线程的归属、序号、窗口或累计核对。
- 字段逐个读（同 §1.2）：缺失、类型不对、负数、超过 2^40 的计数都是「不知道」，存 NULL，不是 0。超过 2^40 也算不知道，是为了让 SQLite 的 `sum()` 不溢出。
- 只读以换行结尾的行，正在写的末行留给下次。

**拆分**（`model::CodexTokens`）：Codex 的 `input_tokens` 含缓存读写，`output_tokens` 含 reasoning。普通输入 = input − cached − cache_write，只在三项都知道、且 cached + cache_write ≤ input 时拆。拆不开的调用把整个 input 算普通输入，不进缓存读写，`unsplit` 计一次。原始的 6 个计数照原样存，拆分在汇总时现算。

**模型**依次取：调用所在回合在它之前最后一条 `turn_context`（`turn`）；之前任何回合的最后一条（`previous`）；状态库 `threads.model`（`state`）；不知道（`unknown`）。来源存 `model_from`。冻结副本：61736 / 6 / 1 / 0。

**位置**：`seq` 是调用在线程里的序号，`turn_seq` 是在回合里的序号，都从 0 开始；没有 `turn_id` 时 `turn_seq` 为空。`ordinal` 是记录自己的 `ordinal`，`ts` 是这一行的 `timestamp`（毫秒）。

**窗口**取调用之后第一条带 `info` 的 `token_count` 中大于零的 `info.model_context_window`，存 `window`。同一条 `token_count` 的 `last_token_usage` 与调用的 token 逐项相同时 `matched = 1`。窗口值和 token 核对分别判断。冻结副本有 61320 次 token 相同，423 次不同，均有可核对的记录。

**线程核对**（`codex::usage::UsageCheck`，存在 `codex_rollouts.carry` 里，`Db::codex_usage_checks` 读）：fork 和带上下文的子线程，`thread_token_usage` 从父线程的累计开始。所以继承值 = 第一条记录的 `thread_token_usage` − 它自己的 `usage`。核对条件：最后一条的 `thread_token_usage` − 继承值 = 各调用之和。冻结副本 687 个有调用的线程全部一致。另有 6 个线程只有状态库的 `tokens_used`（含 3 个显式零），单独作为 `ClientTotal` 给出，不并进调用的汇总。

### 10.2 子线程的用量归属

- 关系：rollout 记录里与本线程不同的 `session_id`（`claimed`，冻结副本里都等于 spawn 边的父线程），否则 §4 的 `parent_id`。来源存 `relation_from`（`record` / `thread`）。
- 归属（owner）：沿关系往上走，上一级是已知线程才继续。已知是指索引里有它的 Codex 行，或 Codex 账本 `threads` 里有它。遇到环就停。关系指向不认识的线程时，用量独立，owner 是自己。
- owner 存在 `sessions.usage_owner`（行键，自己是 owner 时为空），变了才发给账本的 `owners`。父线程晚到只改归属和受影响的小时汇总，调用行不动。
- 已有归属的子线程追加或重读调用时，同时重算子行和当前 owner 行。改归属时还会重算原 owner。增量的 `Db::codex_ledger_usage(Some(ids))` 应收新旧 owner。无小时和标量的请求键也返回空条目，`CodexUsageData::apply` 用它移除内存中的旧桶。
- store 调用 `Db::codex_ledger_usage_update` 时，首次读取或同一本账本的其他连接提交后取全量。其余读取只返回本连接已提交且受影响的 owner（含旧 owner 的空条目），避免扫描一个线程就重算整个账本的估价。费用明细按执行线程的供应方逐调用计价后进入小时桶。
- 会话行汇总自己和 `usage_owner` 指向自己的子线程，子线程行也保留自己的调用。子行消失后，仍有会话行的 owner 从账本补回该子线程的响应。跨会话按时间合计使用 `CodexLedger::usage`，每次调用只归到一个 owner。计价用执行线程的 `model_provider`。

### 10.3 增量（`index/codex_usage.rs::plan`）

索引的 `codex_rollouts` 每线程一行，记下次接着读需要的东西：
- 读到哪：`read_to`，以及末行起点 `tail_start`；
- 已读部分的前缀哈希和末行哈希；
- 文件的大小、mtime、inode 和形态；
- `carry`：调用计数、各回合的模型和调用数、待核对的调用、是否遇到外线程记录、累计核对。

| 情况 | 怎么读 |
|---|---|
| 没有记录，或记录的路径为空（调用是从账本恢复的） | 从头读 |
| 形态、大小、mtime、inode 都没变 | 不读；路径变了只改路径 |
| 明文、同一个 inode、变长了 | 核对末行哈希（`Check::Tail`），对得上就从 `read_to` 接着读 |
| 明文变短了，或大小相同而 mtime 变了（等长替换） | 从头读 |
| 同一形态换了 inode | 从头读 |
| 形态变了（压缩、解压），或压缩文件变了 | 解压到 `read_to`，核对前缀哈希（`Check::Prefix`），对得上就接着读。所以明文压缩成 `.zst` 后进度保留 |
| 核对不过，或 `carry` 解析不了 | 从头读，清空解析序号、累计和去重集合 |
| stat 或读失败 | 这次不动它，原因记在 `UsageScan::unread` |

相同内容从头读与接着读的结果必须相同。测试在每个行边界切开，明文、压缩各验一遍。接着读时，索引已有的 `response_id` 不再计。从头重读时，索引移除当前 rollout 里消失的键，对仍有的键合并证据。账本保留完整的键集。

### 10.4 账本（`usage-ledger-codex.sqlite` v2）

三张表（`ledger_usage.sql`）：
- `responses`：主键 `(thread_id, response_id)`。一次调用的全部事实：6 个原始计数（缺的为 NULL）、记录里的 `session_id`、`turn_id` / `root_turn_id`、`seq` / `turn_seq` / `ordinal`、`ts`、模型与 `model_from`、`window`、`matched`、`seen_at`。
- `owners`：`thread_id → owner_id`，加 `parent_id`、`relation_from`。
- `usage_hourly`：按 `(owner_id, hour, model, sub)` 汇总，`sub = 1` 是子线程的调用，模型不知道时 `model = ''`。列有 responses、input（含拆不开的整个 input）、cache_read、cache_write、output、reasoning、unsplit。

写入（`CodexLedger::record_usage`）在一个 IMMEDIATE 事务里：
- 同键重读（`Record::Read`）按字段合并。少了任何已有 token 字段的观测只补空位，覆盖范围相同或更全的观测可以更正计数。显式零是有效值。模型按 `turn` → `previous` → `state` → `unknown` 的可信度更新，同为 `turn` 时以当前 rollout 的直接观测为准（G8）。窗口随本次读取结果更新，缺失的核对值保留旧值。
- 从索引抢救（`Record::Missing`）补响应、缺失证据和缺失归属。保留已有归属、位置、计数、同级模型证据和已知执行供应方。已删子线程的供应方缺失时，从保留调用补到该线程的 `threads.facts`，与响应和归属一并提交。
- 归属的变化、受影响 owner 的小时汇总（先删，再按 `responses` 现算）在同一个事务里。所以两次扫描交错，或提交一半后重试，每次调用都只算一次。
- 只增不删：删原件、重建索引、收藏、压缩、归档都不会少掉账本的行。
- 供应方沿用最近一次明确观测：状态行优先用当前状态库的非空值，其次用可读 rollout 的首行。两处都没有供应方时沿用账本或旧索引的已知值，账本也保留已有值。从未观测到的供应方继续为空。

和索引的先后：`Db::transaction` 提交时，先写 Claude 账本，再写 Codex 账本（`flush_codex_usage`），最后提交索引。Codex 账本写不进（包括被锁），整次扫描回滚，Claude 部分也不提交：app 发 `ScanSkipped`，`asm` 报忙。这和 §5 里元数据「账本这次不记、Claude 照常提交」的做法不同。原因是调用按增量读，索引已经提交、账本却没记上的调用，下次扫描不会再读到。真正的错误带「Codex ledger」的来源说明，不会被当成索引损坏去删索引。

恢复：
- 对账在每个索引连接首次扫描 Codex 时执行。`codex_calls` 的线程在索引有更多调用时补进账本，供应方一起从索引恢复。`codex_retained_children` 按响应键补齐，即使账本的调用总数一样，也会恢复缺失的响应、归属或供应方。若写入期间发现账本损坏，隔离后用新账本重新比较调用数，然后重算恢复批次。对当前账本成功恢复后才标记对账完成并刷新子线程投影。
- 显式重建（`clear_all`）和 schema 换版（`build_schema`）都在持有索引写锁时从 `codex_calls` 和 `codex_retained_children` 抢救，再清空索引。只有保留子线程调用时也会抢救，同时补回 `sessions.usage_owner` 中的归属，让重读仍有会话行的子线程时，小时桶接着算到原 owner。账本写入失败时保留原索引。
- 原件已删、索引里也没有调用的线程，从账本恢复调用，`codex_rollouts.path` 置空，归属照常算。
- 账本损坏时按 §6 隔离改名再新建，新建后对账，把索引的调用补回去。
- 账本维持 v2。`CodexLedger::usage` 从 `responses` 按 owner、UTC 小时、执行线程的供应方及原始模型、价格档、是否子线程分组，再计算金额和覆盖数。每个费用分量也保留已估金额和缺价调用数，合并小时桶时两者分别相加。`usage_hourly` 继续随写入更新，保留原有按 token 汇总的口径。账本只存调用事实和 token，价格表更新后小时金额随查询重算。

### 10.5 索引里的用量

- `codex_calls`：主键 `(session_id, response_id)`，`session_id` 是行键。列与账本的 `responses` 相同（记录里的 `session_id` 叫 `record_session`），行随会话删除。
- `codex_retained_children`：只有子行消失且 owner 仍有会话行时，才保存账本里该子线程的响应和执行供应方。owner 的费用和 `Db::codex_counted_calls` 都读这份索引快照，子行重新出现时使用子行的调用。子线程自己的查询 `Db::codex_calls` 仍只读 `codex_calls`。
- `codex_rollouts`：§10.3 的读进度。
- `sessions.usage_owner`：§10.2。
- 取会话行时按 `codex_calls.session_id` 查本线程是否有自己的调用。只有子线程调用的父线程仍在 Metadata 单列其 `tokens_used` 客户端标量；API 估价与用量注明来自子线程，Usage 和 Today 均按账本归属计入子响应。
- `Db::refresh_codex_usage` 统一重算 Codex 会话行的用量和 Ctx：
  - `tokens_in` = 普通输入，`tokens_cache_read` / `tokens_cache_write` 只算拆得开的调用，`tokens_out` = output（含 reasoning）；
  - `cost_usd` 是有依据的已估金额，完全未知时为空。`codex_usage` 保存完整、部分、未知的调用数和按执行供应方、原始模型、价格档分组的用量。已知金额最高的模型为主模型，金额全未知时仍可显示实际使用过的模型。
  - `context_tokens` / `context_model` 取自己最后一次调用（按 `seq`）的整个 input 和模型，`context_peak` 取自己调用里最大的 input。`codex_context_window` 优先取该调用配对 `token_count` 的正窗口值；缺值时按原始模型查 `models_cache.json`，取 `context_window × effective_context_window_percent / 100` 的整数部分。有效百分比须在 1 到 100。分子或分母未知时 `context_ratio` 返回空，其余已知值仍保留。父线程的 Ctx 排除子线程；`session_meta.context_window` 是窗口身份字段。
  - 与 Claude 一样，最后一次调用的输入和峰值存进会话行。Codex 多存来自调用的分母，避免读表时查询逐调用数据。扫描时也检查用到目录回退的行，目录变化可更新窗口而无需重读 rollout。写会话行或更改归属后，同一索引事务内重算相关行。
- 重建（`clear_all`）清空 `codex_calls`、`codex_rollouts` 和 `codex_retained_children`，保留 `usage_owner`。重建后的扫描从头读 rollout，原件已不在的，从账本恢复。

### 10.6 估价与换模型

- 以公开的 OpenAI Standard API 单价估算，仅为已核实的 `openai` 供应方及确切模型名计价。长档按每次调用的总输入判断，阈值由各模型记录。已核实的五个模型都在输入超过 272,000 时整请求的输入、缓存读写乘 2，输出乘 1.5。改价后提升索引 `SCHEMA_VERSION`。 [核实的单价和来源](../refs/openai-api-pricing.md)
- 普通输入、读取缓存、写入缓存和输出分别估价。命中率的分母是包括缓存的总输入。推理是已计价输出的一部分。未拆开的输入只有可独立确认的缓存读量参与估价。Rollout 只给总写入量，缺少用于选择 30 分钟或 12 小时单价的证据，正写入的金额未知。显式零仍可计零。
- `CostCoverage` 区分完整、部分、未知。`estimated_usd` 加总有依据的金额，`complete_usd()` 在任何调用估价不全时返回空。空时段与存在未知费用的时段可由调用数区分。
- `Db::codex_counted_calls` 取该会话计入的调用，`cost::compare_codex` 只把主模型及其供应方的调用换到目标模型，逐次按目标阈值重算；其他调用维持原估价。目标可以是已核实的 OpenAI 模型或 core 已知的 Claude 模型。Claude 目标只映射普通输入、缓存读和输出；Codex 正写入无对应 Claude TTL。缺模型价或缺可映射桶时，比较结论同样带覆盖情况。

### 10.7 入账实测（`codex-fz`，release）

- 690 个 rollout（526 个压缩），61743 次调用，分布在 687 个线程，22 个子线程归到父线程。
- 与独立脚本逐调用比对 0 处不同，线程核对 687 个全部一致。只有客户端总量的线程 6 个，含 3 个显式零，与账本的键、来源和值逐条相同。
- 只扫 Codex，交替各 3 轮：
  - 热缓存冷建：P2 1.6–1.9 s，P3 2.35–2.63 s。读多 0.2–0.4 s，写多约 0.35 s。
  - 冷缓存第一次：P2 4.0 s，P3 4.8 s。
  - 无变化重扫：0.03 s，与 P2 相同。
- 单线程逐个读：526 个压缩文件解压出 1.83 GB，用 1.87 s；164 个明文文件 0.77 GB，用 0.50 s。
- 大小：只有 Codex 的索引从 33.3 MB 到 54.5 MB，Codex 账本从 3.4 MB 到 21.8 MB。

### 10.8 计价实测（`codex-fz`，release）

独立 Python 用 `Decimal` 从冻结 rollout 重算费用和 Ctx，和索引按线程比较。1,079 个线程全部一致，其中 687 个有调用及 Ctx 比例。61,743 次原始调用都可完整估价。各会话行按自身归属合计 62,260 次调用，含子线程在自身行和 owner 行各出现一次的 517 次调用。冻结样本没有超长档或正缓存写入，这两类边界由行为测试覆盖。 [核对记录](../sessions/2026-11-25-cdx-p3-price.md)

### 10.9 缓存诊断

- `Db::codex_cache` 按 `seq` 取当前线程自己的调用，相邻两条都有完整输入拆分、模型由 rollout 明确给出或承接、模型名称相同、调用位置连续且中间没有已知上下文断点时才比较。读缓存比前次少至少 10,000 token 时记录准确的下降量，原因显示为未知。首条调用、输入拆分不全的相邻调用和子线程调用不参与比较。
- 顶层 `compacted`、`turn_context.model` 的明确变化和 `event_msg.payload.type = "thread_rolled_back"`（`num_turns` 为正整数）都是上下文断点，观察记在随后的调用处。该调用仍参与命中统计，并作为再下一次连续调用的比较基准。断点只说明上下文发生了变化。缓存失效原因和缓存时长仍未知。[Codex 的 rollout 回放](https://github.com/openai/codex/blob/main/codex-rs/core/src/session/rollout_reconstruction.rs)
- 用量扫描沿用原来的 rollout 读进度。`codex_rollouts.carry` 仅保存等待后续调用的观察和有上下文变化的调用序号，索引版本为 22。查询时在同一 SQLite 快照中组合这些观察与已有调用数据，避免重复读 rollout 或为每次调用另存诊断。若重建后只有账本恢复的调用，仍可显示有证据的命中统计，缺少 rollout 观察时无法核对上下文连续性。
- 详情用对话历史的回合 ID 与记录位置把调用放到当前线程的回合卡，压缩后的同一回合可能有多张卡。卡片列读、总输入、写入和命中率。若输入拆分有缺失，显示向下取整的已知读取量下界、完整调用数和未知百分比。缺少 ordinal 的调用在原始回合只有一张卡时仍归入该卡，有多张卡时在详情顶部按原始回合 ID 和调用序号显示观察。父线程的 fork 前缀和子线程用量均不加入本线程的卡片统计。


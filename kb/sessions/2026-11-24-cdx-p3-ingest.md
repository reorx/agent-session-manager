---
created: 2026-11-24
tags:
  - codex
  - agent-session-manager
  - usage
  - ledger
  - index
---

# cdx-p3-ingest：Codex 用量入账（Codex 接入 P3 第一个任务）

## 协调者摘要（cdx-p3-ingest）

- **结果**：Codex 的每次调用从 rollout 的 `token_usage_record` 入账，明文和 `.zst` 都流式读。调用写进 Codex 账本 v2（`responses` / `owners` / `usage_hourly`）和索引 schema 17（`codex_calls`、`codex_rollouts`、`sessions.usage_owner`）。子线程归到父会话，fork 按累计值的差核对，增量只读换行完整的行。app 与 `asm` 行为不变。
- **提交**：本总结所在的提交（`git log -1 -- kb/sessions/2026-11-24-cdx-p3-ingest.md`）。
- **测试**：24 个新行为测试先在 HEAD 上编译失败（46 处错误，`$E/01-red-compile.log`），实现后全部通过，名字见「一」。`make test` 29 组，985 通过，0 失败，18 忽略（`$E/make-test.txt`）。对账脚本的 8 个测试通过。
- **对账**：codex-fz 上 690 个 rollout、61743 次调用、687 个线程。独立脚本逐调用比对 0 处不同，687 个线程的总量核对全部一致，只有客户端总量的线程 3 个（`$E/real-225452/script/`）。
- **U2**：从真实 Claude 账本 v1 和两个旧索引的快照升级（`u2-225620/`）。
  - Claude 账本与 P2 二进制走同一流程的结果逐字节相同。快照的 183448 条响应全在、值不变，日用量只有冻结副本带来的 2026-11-23 那一天变了。
  - 3a243a9 能打开升级后的账本，用它重建旧索引后账本不变。P2 二进制遇到 Codex 账本 v2 只提示「较新」，不改不删。
- **Claude 不变**：
  - 和 HEAD 二进制的自查导出比，命令输出只差 `favorites-dir` 和 `stats` 的大小；`asm cost --compare` 也相同。
  - Claude 行和 Claude 的各张表逐行相同。parity 21/21（`$E/parity-230916/`）。
- **测量**：只扫 Codex，热缓存冷建 P2 1.6–1.9 s，P3 2.35–2.63 s；冷缓存 4.0 → 4.8 s。无变化重扫（进程内）0.03 s，不变；整个 `asm index` 0.090–0.105 → 0.116 s。b 索引 371.9M → 391.3M，Codex 账本 3.4 → 21.8 MB。
- **自己的决定**（「四」）：用量写不进 Codex 账本时整次扫描回滚；父行的 token 列含子线程，子行保留自己的；归属只沿已知线程走；会话行 `cost_usd` 为空。
- **未验证**：没在正在写的真实 `~/.codex` 上跑；界面没实机走；Codex 账本被锁时 app 发 `ScanSkipped`，是从 core 的 busy 测试推出来的，app 没单独测。
- **交给协调者**：见文末，共 9 条。

证据目录 `$E` = `tmp/2026-11-23-codex-integration/cdx-p3-ingest/evidence/`。脚本在上一级：`u2.sh`、`u2-control.sh`、`selfcheck.sh`、`cleanup.sh`。数据克隆和索引副本已按字面路径删掉（`cleanup.sh`）。

## 协调者摘要（cdx-p3-ingest-r1）

- G1 显式重建先抢救调用，账本缺失或损坏时恢复，遇锁保留原索引。测试 `an_explicit_rebuild_salvages_calls_before_clearing_the_index`、`an_explicit_rebuild_keeps_the_index_when_ledger_salvage_is_locked`。
- G2 末行或前缀校验失败后，从零重算调用、序号、累计和会话汇总。测试 `a_failed_resume_check_restarts_without_the_previous_response_keys`。
- G3 子线程追加调用时重算现有父行。测试 `a_child_append_refreshes_its_existing_parent`。
- G4 重读按字段合并，弱观测保留已知分量和高质量模型。测试 `a_weaker_rollout_preserves_known_usage_on_reread_and_in_the_shared_ledger`。
- G5 归属变化后用空条目移除旧 owner 桶，增量聚合与全量一致。测试 `an_incremental_usage_update_removes_an_owner_that_lost_its_last_hour`。
- G6 跳过外线程记录，不占本地响应键。测试 `a_foreign_record_cannot_claim_usage_or_consume_a_local_response_key`、`test_a_foreign_record_does_not_consume_the_local_response_key`。
- G7 仅标量按 NULL 与显式零分别处理。测试 `test_threads_with_only_the_client_s_total_are_listed_apart`。
- `make test` 992 通过、18 忽略，Python 9 通过。冻结 Codex 的 61,743 条响应和 687 条线程累计都一致，6 个仅标量线程的键、来源、值全部一致。
- U2 保留快照中全部 183,448 条 Claude 响应。实时和冻结 Claude 的 Python 比对各 21 项通过。Claude-only 与 a51b7ac 的隔离输出仅收藏路径有差异。P0 原始差分另有既存的索引文件大小差异和已确认的命中修正。
- 提交与本总结同一笔。证据在 `tmp/2026-11-23-codex-integration/cdx-p3-ingest-r1/`。索引升到 18，Codex 账本仍为 v2。实机验收由协调者另派。

## 一、先写的行为测试（红 → 绿）

fixture 在 `crates/core/tests/fixtures/codex_usage/`，由 `gen_fixtures.py` 的 `codex_usage_main` 生成（`uv run gen_fixtures.py`）。账本 v1 的建表语句存在 `fixtures/codex_ledger_v1.sql`，供迁移测试用。线程如下：

| 线程 | 覆盖什么 |
|---|---|
| `U_MAIN` | 手算向量、token 相同的两次调用、跨 04:00、回合内换模型、缺字段和自相矛盾的拆分 |
| `U_STATE` / `U_UNKNOWN` | 模型取状态库的；模型不知道 |
| `U_PARENT` / `U_CHILD` | 父子线程，子线程是 `.zst`，记录里的 `session_id` 是父线程 |
| `U_WAITS` / `U_LATE` | 父线程后到：`U_LATE` 先只有 rollout，测试里再加进状态库 |
| `U_EDGELESS` | 关系后出现：一开始哪里都没写它是子线程 |
| `U_FORK` / `U_FORK2` | fork 从 `U_MAIN` 的累计值开始；`U_FORK2` 的第一次调用与 `U_FORK` 的 token 完全相同 |
| `U_SCALAR` / `U_NOFILE` | 没有逐响应记录、没有 rollout，只有客户端总量 |

`crates/core/tests/codex_usage.rs`，24 个（另有 1 个忽略的真实数据测试 `real_codex_usage`）：

1. `each_call_is_split_as_the_plan_counts_it_and_missing_parts_stay_missing`
2. `each_call_keeps_its_place_in_the_turn_its_window_and_its_check`
3. `two_calls_with_the_same_tokens_are_both_counted_and_a_response_read_again_once`
4. `calls_either_side_of_four_count_on_their_own_usage_day_and_hour`
5. `a_call_takes_its_turn_s_model_then_the_previous_turn_s_then_the_state_database_s`
6. `a_subagent_s_calls_count_under_its_parent_once_and_its_row_keeps_its_own`
7. `a_parent_seen_late_moves_only_its_subagent_s_calls_and_hours`
8. `a_relation_that_turns_up_later_regroups_the_calls`
9. `a_fork_counts_its_own_usage_and_agrees_with_the_difference_of_codex_s_totals`
10. `only_newline_complete_records_are_read_and_the_rest_waits`
11. `a_replaced_truncated_or_recreated_rollout_is_read_again`
12. `a_rollout_compressed_after_a_partial_read_goes_on_from_its_offset`
13. `reading_a_rollout_in_two_pieces_gives_the_calls_of_one_read`：在每个行边界切开，明文、压缩各一遍，结果和一次读完的相同
14. `a_thread_without_per_response_records_has_the_client_s_total_apart`
15. `usage_totals_come_by_source`
16. `two_entrances_at_once_and_a_retry_after_a_partial_commit_count_each_call_once`
17. `favorites_compression_archiving_deletion_and_rebuilds_leave_the_ledger_s_calls_alone`
18. `the_codex_ledger_schema_is_what_its_migrations_build`：v1 → v2 迁移与新建的结构相同
19. `a_corrupt_codex_ledger_is_moved_aside_and_refilled_from_the_index`：损坏隔离
20. `calls_the_codex_ledger_lacks_are_copied_from_the_index`
21. `an_index_of_another_version_hands_its_codex_calls_to_the_ledger_before_it_is_rebuilt`：重建前抢救
22. `a_read_only_index_backup_s_codex_calls_can_be_imported`：从只读备份补入
23. `a_codex_ledger_held_when_calls_are_recorded_fails_the_scan_as_busy`：被锁时报 busy、索引不变；真正的错误带「Codex ledger」来源
24. `asm_answers_usage_and_cost_from_claude_alone`：有没有 Codex 数据，`asm` 的用量和费用输出逐字相同

`codex/usage.rs` 的单元测试：`a_field_of_any_value_loses_only_itself`、`a_line_without_its_newline_is_left_for_later`。app 的 `a_codex_row_shows_missing_usage_as_dashes_not_zeros` 加了「Codex 行已有 token 时仍显示 `—`」。

红：把 HEAD 导出到 `red/`、放进新测试和 fixture，用单独的 `CARGO_TARGET_DIR` 编译。`codex_usage` 测试有 46 处编译错误：缺 `CodexScanReport::usage`、`SessionSummary::usage_owner`、`Db::codex_ledger_usage` 等（`$E/01-red-compile.log`）。

## 二、实现与数据流

1. **读**（`codex/usage.rs::read_calls`）：
   - 逐行读 rollout，只读以换行结尾的行。读到的行先用 aho-corasick 按类型筛一遍，字段逐个解析（同 `rollout::members`）。
   - 输出调用（`model::CodexCall`）、对上一次读出的调用补的窗口（`WindowUpdate`），以及继续读需要的 `Resume`（读到哪、前缀与末行哈希、`Carry`）。
   - 规则见 `kb/docs/codex-session-data-format.md` §10.1。
2. **计划**（`index/codex_usage.rs::prepare`，在写事务外）：
   - 并行 stat 每个 rollout，按 `plan()` 的表（§10.3）决定不读、接着读或从头读。
   - 串行取出接续状态和已入账的 `response_id`，再用 rayon 并行读。
   - 没有 rollout、没有读进度、索引里也没有调用的线程，从 Codex 账本取调用来恢复；账本被锁时这次不恢复。
3. **写**（`codex_usage::write`，在 `index/codex.rs::write_rows` 的同一个事务里）：
   - 从头读的先删这个线程的调用，再写调用、补窗口、写读进度；恢复的调用写进来，读进度的路径置空。
   - 按关系算归属（`usage_owner`），变了才发归属边。
   - 刷新变化的会话行，发行事件；本次的调用、窗口、归属攒进 `Db::codex_usage`。
4. **提交**（`Db::transaction` → `flush_ledger`）：
   - 先写 Claude 账本，再写 Codex 账本（`flush_codex_usage` → `CodexLedger::record_usage`，一个 IMMEDIATE 事务，重算受影响 owner 的小时汇总），最后提交索引。
   - 每个进程第一次写时还要对账一次。
5. **会话行**：`Db::refresh_codex_usage` 是 Codex 行 token 列的唯一写入处。`write_rows` 在 `upsert_codex_session` 之后马上调它，因为 `upsert_session` 会覆盖 context 列。
6. **聚合**（`usage.rs`）：`CodexUsageData` 装账本给出的按 owner、按小时的用量和客户端总量。`source_totals` 把 Claude 和 Codex 分开给。

## 三、给后续任务的接口

- **Codex 调用存在哪**：
  - 账本 `usage-ledger-codex.sqlite` 的 `responses`，主键 `(thread_id, response_id)`，持久。
  - 索引 `codex_calls`，主键 `(session_id 行键, response_id)`，可重建。
  - 两边的列相同：`input`、`cached`、`cache_write`、`output`、`reasoning`、`total`（原始计数，缺的为 NULL）；`session_id`（记录里的，索引里叫 `record_session`）；`turn_id`、`root_turn_id`；`seq`、`turn_seq`、`ordinal`；`ts`（毫秒）；`model`、`model_from`；`window`、`matched`；账本另有 `seen_at`。
  - Rust 类型是 `model::CodexCall`、`model::CodexTokens`（`input_splits()`、`splits()`、`normal_input()`）、`model::ModelSource`。
- **归属**：
  - 账本 `owners(thread_id, owner_id, parent_id, relation_from)`，索引 `sessions.usage_owner`（行键，自己是 owner 时为空），`SessionSummary::usage_owner`。
  - 小时汇总在账本 `usage_hourly(owner_id, hour, model, sub, responses, input, cache_read, cache_write, output, reasoning, unsplit)`，`model = ''` 是不知道，`sub = 1` 是子线程的调用。没有价格，计价时按模型现算。
- **按来源取用量**：
  - `Db::codex_ledger_usage(ids)` → `Vec<usage::CodexSessionUsage>`（每个 owner 的小时行、线程事实 `LedgerThread`、客户端总量 `ClientTotal`），没有 Codex 账本时是 `None`。
  - 归属改变后，增量查询传入旧 owner 和新 owner，包含没有索引行的 owner。传了 `ids` 就返回每个请求的 Codex 键，无小时与标量的键返回空条目。全量查询只返回有小时或标量的条目。
  - `usage::CodexUsageData`（`replace_all`、`apply`、`totals(span)`、`client_totals()`）。`apply` 用空条目移除旧 owner 的内存数据，标量 `Some(0)` 仍保留。
  - `usage::source_totals(&UsageData, &CodexUsageData, span)` → `SourceTotals { claude, codex }`。
  - Claude 的 `UsageData` 和 `StoreEvent::Usage` 没动。
- **逐调用**：
  - `Db::codex_calls(id)` 是线程自己的调用，按 `seq` 排；`Db::codex_counted_calls(id)` 是这一行算进来的调用（自己的加归到它的子线程的），按 `ts` 排。
  - `Db::codex_usage_checks()` 是每个线程的核对（`codex::usage::UsageCheck`：总量是否一致、`token_count` 对上 / 对不上 / 缺的次数、重复、无键、外来、坏行）。
- **调用在回合里的位置**（缓存诊断用）：`turn_seq` 是这次调用在它回合里的序号，从 0 开始，按 rollout 里出现的顺序，只算这个线程自己的。回合的第一次调用是 `turn_seq = 0`。没有 `turn_id` 时为空。`seq` 是在线程里的序号。
- **窗口**（Ctx 用）：`window` 列（索引和账本都有）。取自调用之后第一条 `token_count` 的 `info.model_context_window`，没有时取回合 `task_started` 的。`matched` 表示那条 `token_count` 的 `last_token_usage` 与调用是否逐项相同。会话行的 `context_tokens` / `context_model` 是自己最后一次调用的整个 input 和模型，`context_peak` 是最大 input，Ctx 比例还没算。
- **会话行的 token 列**：
  - `tokens_in` 是普通输入，拆不开时是整个 input；`tokens_cache_read` / `tokens_cache_write` 只算拆得开的调用；`tokens_out` 含 reasoning。
  - `cost_usd` 为 NULL，`unpriced_models` 列出模型。
  - 父行含子线程，不能把各行加总，按时间的汇总用 `usage_hourly`。
- **store 事件**：没有变化。app 只改了 `crates/app/src/model.rs::SessionRow::from_summary`：Codex 行的用量单元格从去掉用量的副本（`without_usage`）算，所以仍显示 `—`。

## 四、自己的决定

1. **用量写不进 Codex 账本就整次扫描回滚**，Claude 部分也不提交（app `ScanSkipped`，`asm` 报忙）。这与 P1 元数据「账本这次不记、Claude 照常」不同：调用是增量读的，索引已提交、账本没记上的调用，下次扫描读不到了。没有用量要记时不碰账本，P1 的行为不变。
2. **归属**：关系先取记录里与本线程不同的 `session_id`，再取线程事实里的 `parent_id`。沿关系往上，只要上一级是已知线程（索引里有它的 Codex 行，或账本 `threads` 里有）就继续走，遇到环就停。关系指向不认识的线程时用量独立。
3. **父行的 token 列含子线程，子行保留自己的**，满足「合计只算一次，子行能查自身明细」。只有 `usage_hourly`（按 owner）是可以加总的汇总。
4. **拆不开的调用**（缺字段或 cached + cache_write > input）：整个 input 算普通输入，不进缓存读写，`unsplit` 计数。
5. **计数超过 2^40 算不知道**，让 SQLite 的 `sum()` 不溢出。
6. **「上一个 `turn_context`」取之前任何回合的最后一条**，不限于上一个回合。
7. **外线程记录**：a51b7ac 曾挂到文件所属线程下。返工 G6 改为跳过并计 `foreign`（冻结样本为 0）。
8. **对账每个进程只做一次**（第一次读 Codex 时，账本重建后再一次），不是每次扫描都做。
9. **原件已删的线程从账本恢复调用**，读进度的路径置空。原件再出现时从头读，同主键覆盖。
10. **收藏包里的 rollout 不读**：原件删掉后，用量的来源是账本。
11. **`SCHEMA_VERSION` 16 → 17**；Codex 账本版本 1 → 2，按自己的版本号迁移。

## 五、自查与证据

### 对账（U3 的入账部分）

- 独立脚本 `scripts/codex-usage/expected_usage.py`：只用标准库（Python 3.14 的 `compression.zstd`），状态库用 `immutable` 只读连接打开，不 import 生产代码。行为测试 `test_expected_usage.py` 8 个。
- 入账端是忽略测试 `real_codex_usage`：只扫 Codex 冷建，再无变化重扫 3 次，打印耗时、大小、核对结果，账本留在输出目录给脚本比。
- codex-fz（本任务的 APFS 克隆）上，`$E/real-225452/`：
  - 690 个 rollout（526 个压缩），61743 次调用，687 个线程，22 个子线程归到父线程。
  - 脚本与账本逐调用比 token、`seq`、回合、模型、来源、时间：0 处不同。
  - 线程总量核对：687 个全部一致，0 个不一致。只有客户端总量的线程 3 个（`scalar.tsv`）。
  - 模型来源 turn 61736 / previous 6 / state 1 / unknown 0。`matched = 0` 有 423 次，与调研时 `token_count` 和记录不同的数量一致。

### U2 升级比对（`u2-225620/`）

快照用 SQLite backup 从真实目录复制：`index-cli.sqlite` 关着、没有 `-shm`，用 `immutable=1` 读，真实目录没有写入。

1. 本版本在快照旁建 `index-cli-multi.sqlite` 和 `index-multi.sqlite`，读冻结 Claude 副本和本任务的 Codex 克隆。
   - Claude 账本：183448 → 184227 条响应，只增不减。快照的每条响应都在、值不变（`before-not-in-final.tsv` 为空）。
   - 只留在旧账本里、新索引没有的响应 14356 条，全部保留。
   - Codex 账本 v2 有 61743 条。
2. 对照：P2 二进制在另一份快照克隆上走同一流程，得到的 Claude 账本与本版本逐字节相同（responses、hourly、sessions、按用量日的金额）。所以多出的 779 条响应来自冻结副本比真实账本新的记录，与本次改动无关。按日只有 2026-11-23 变了。
3. 3a243a9：
   - 直接扫描时因根目录不同报 `RootsChanged`（预期内）。`--no-scan` 读费用正常。
   - `index --rebuild` 重建旧索引（重建前抢救进账本，再写账本）后，Claude 账本四张表与之前逐字节相同。
4. P2 二进制（c33e428）：打开升级后的目录，提示「Codex ledger version 2 is newer than 1」，不使用、不删除 Codex 账本，Claude 账本不变。之后本版本再扫，从 rollout 读回全部 61743 次调用。

### Claude 不变

- `selfcheck.sh` 用本版本（`$E/selfcheck-230444/`）和 HEAD 二进制（`$E/selfcheck-head-230657/`，`LABEL=head ASM_BIN=…`）各跑一遍。a 是只有 Claude，b 是加上 Codex。
- 本版本与 HEAD 比（`$E/p3-vs-head-{a,b}.diff`）：
  - a 只差 `cmd/favorites-dir.out`（导出目录路径）。
  - b 的命令输出只差 `favorites-dir` 和 `stats` 的大小（371.9M → 391.3M）。`cost-compare.out` 等其余命令输出逐字节相同。
  - 两张表导出的差都在 Codex 行：`session_usage.tsv` 692 行，`sessions.tsv` 的 context 三列。
- b 索引的 Claude 行（全部 44 个共有列）以及 Claude 的 `api_usage`、`cache_calls`、`cache_breaks`、`session_model_usage`、`messages`、`session_files`，在 HEAD 和 P3 之间哈希相同。
- 与 P0 基线和 P2 reader 自查比，还多一处 `session-old-conv-match.out`（AUTO 卡命中 24 → 25）。HEAD b1655e7 的输出与本版本相同（`$E/head-conv-230627/`），所以这处差别在 P2 reader 自查之后就有了，不是本次带来的（交给协调者 5）。
- parity：`cargo build --release -p agent-session-core --bin asm` 后跑 `scripts/compare-with-python.sh`，`ASM_DB` 在 scratch，21/21（`$E/parity-230916/parity.log`）。

### 测量

只扫 Codex，`real_codex_conversations`（c33e428）与 `real_codex_usage` 交替跑 3 轮（`$E/alt-*`）：

| | P2（c33e428） | P3 |
|---|---|---|
| 冷建，热缓存 | 1.62–1.92 s（读 0.30–0.62，写 1.30–1.34） | 2.35–2.63 s（读 0.71–0.94，写 1.63–1.69） |
| 冷建，冷缓存的第一次 | 4.03 s（读 2.70） | 4.83 s（读 3.18），不是同一时刻 |
| 无变化重扫 | 0.027–0.029 s | 0.031–0.034 s |
| 只有 Codex 的索引 | 33.3 MB | 54.5 MB |
| Codex 账本 | 3.4 MB | 21.8 MB |

整个 `asm index`（a/b 自查，冻结 Claude + Codex）：
- 无变化重扫：HEAD 0.090–0.105 s，P3 0.116–0.117 s。
- b 索引 389947392 → 410263552 字节；Claude 账本两边都是 23658496 字节。
- 冷建只跑了一次（a 23.4 / 24.1 s，b 23.4 / 28.4 s），噪声很大：U2 里同样的工作量从 25 s 到 38 s 都有，不作结论。

单线程逐个读：526 个压缩 rollout 解压出 1.83 GB 文本，用 1.87 s；164 个明文 0.77 GB，用 0.50 s。冷建多出来的读时间主要是解压。

对账脚本跑完 codex-fz 用 13.5 s。

## 六、文档

- `kb/docs/codex-session-data-format.md`：
  - 新增 §10「用量入账」：读哪些记录、拆分、模型、位置、窗口、线程核对、归属、增量表、账本、索引、实测；
  - 开头的说明、§1 rollout 一行、§5 账本被锁的例外、§6 账本版本与用途、§9 包内 rollout 一行。
- `kb/docs/data-layer-design.md`：schema 17 一段。

## 交接

- **关键文件**：读 `codex/usage.rs`；计划、写入、会话行、对账 `index/codex_usage.rs`；账本 `codex/ledger.rs` 和 `ledger_usage.sql`；接入点 `index/codex.rs`（`prepare_live`、`write_rows`）、`index/db.rs`（`transaction`、`flush_ledger`、`build_schema`、`clear_all`、`with_codex_ledger`）；聚合在 `usage.rs` 末尾；测试 `tests/codex_usage.rs`，参考实现 `scripts/codex-usage/`。
- **数据流**：`prepare_live` → 对账一次 → `codex_usage::prepare`（stat → `plan` → rayon `read_calls`）→ 写事务里 `write_rows`（upsert → `refresh_codex_usage`）→ `codex_usage::write`（调用、读进度、恢复、归属、刷新、`queue_codex_usage`）→ 提交时 Claude 账本 → Codex 账本 `record_usage` → 索引。
- **定下的做法**：
  - 只有 `token_usage_record` 入账，按 `(thread_id, response_id)` 去重；原始计数原样存，缺的为 NULL，拆分在汇总时算。
  - 归属只沿已知线程走；父行含子线程，可加总的只有 `usage_hourly`。
  - 用量写不进账本就整次回滚。账本只增不删，`Read` 合并证据，`Missing` 补缺，详见返工 r1。
- **踩过的坑**：
  - `upsert_session` 会覆盖 context 列，refresh 必须跟在它后面。
  - `token_count` 可能落在下一次读里，所以有 `WindowUpdate`；索引和账本都要「新值为空就保留旧值」。
  - 新开的 `Db` 在 `CodexLedger::open` 的迁移里撞锁，走的是 P1 的 `Locked`，不是 busy，所以 busy 测试用已经打开账本的 `Db`。`read_on` 从偏移 0 开始时不能做末行核对。
  - 系统 `sqlite3` 只读打不开没有 `-shm` 的 WAL 库，复制快照用 `immutable=1`。cc-format hook 会改写 Python 文件。
- **最容易破「全量 = 增量」的地方**：`Carry` 的字段（新加的每线程状态必须进 `Carry` 并能序列化）、`Scan::record` / `token_count` 的顺序、`seq` / `turn_seq` 计数、`known` 去重、`plan()` 的表。改了跑 `reading_a_rollout_in_two_pieces_gives_the_calls_of_one_read`。
- **最容易破账本的地方**：
  - `record_usage` 的 `Read` / `Missing` 语义、`window` / `matched` 的 coalesce、受影响 owner 要包括旧 owner；`owner_of` 和「已知线程」的集合；`clear_all` / `salvage_codex_usage` / 恢复这条路。
  - `refresh_codex_usage` 必须是 Codex token 列的唯一写入处。改了跑测试 16–23 和 U2 的 `u2.sh` / `u2-control.sh`。

## 交给协调者

1. **冷建变慢**：Codex 部分热缓存多 0.5–0.7 s（约 +35%），冷缓存约多 0.8 s，主要是解压 1.83 GB 的 `.zst`。建议按规格「风险与待定」第 3 条，把第一次读用量放到列表出来之后的后台阶段。另一个办法（推测）：账本里存每个线程 rollout 的读进度和文件戳，索引重建时从账本恢复，不再解压没变的压缩文件。都没做。
2. **整个 `asm index` 的无变化重扫多 0.015–0.025 s**（进程内只多 0.004 s），原因没定位。量过对账的两条 GROUP BY，都不到 10 ms。属于决定 17 的建议，不阻断。
3. **行为变化**：Codex 账本在记用量时被锁，Claude 部分也不提交（§5 已写）。某个进程长时间锁着 Codex 账本时，app 的安静扫描会一直 `ScanSkipped`，和 Claude 账本被锁一样。
4. **P2 及更早的开发版遇到 Codex 账本 v2 时不写 Codex 元数据**（只提示）。如果有人在升级后又跑旧开发版，那段时间的线程元数据不会进账本。
5. **既有差别**：P0 基线、P2 reader 自查的 `session-old-conv-match.out` 与 HEAD 不同（AUTO 卡命中 24 → 25，合计 381 → 382），HEAD b1655e7 就是这样。大概是 P2 搜索返工（76fd6bf / 821d510）改了截断处命中的显示，基线可能该更新。另外 `cdx-p1-core/selfcheck-092615/claude-only/sessions.sql` 在 HEAD 上也对不上基线的 `sessions.tsv`，这份自查 SQL 过时了。
6. **AGENTS.md**：「结构」应提到 `codex/usage.rs`、`index/codex_usage.rs`、Codex 账本 v2 和 `scripts/codex-usage/`；「当前状态」写 P3 入账完成。
7. **给 cdx-p3-app**：子行的 `usage_owner` 可能指向只在账本里、索引里没有行的线程（父线程已被删且不在 `history.jsonl`）。界面要能处理这种归属。
8. **收藏的已删线程**：用量只在账本里。原件和账本都没了（例如换机器只带着收藏目录），用量就没了。以后可以退回读收藏包里的 rollout。
9. **小的性能点**：`ledger::index_calls` 读出全部调用再在 Rust 里按线程过滤，61743 行时没问题。P1 的 `CodexLedger::migrate` 每次打开都拿一次写锁，新进程在别人锁着账本时只能 `Locked`。

## 返工 r1（Codex）

证据根目录为 `tmp/2026-11-23-codex-integration/cdx-p3-ingest-r1/`。原报告中的数字属于 a51b7ac，以下是返工验证。

### 修复与复核

| 项目 | 行为与验证 |
|---|---|
| G1 | `Db::clear_all` 和换版共用 `salvage_codex_usage`。清理持有索引写锁，等账本事务提交才清索引。测试移走 rollout 并分别移走、损坏或锁住账本。前两种恢复原调用与小时桶，遇锁保留索引和根记录，解锁重试恢复调用。 |
| G2 | `read_calls` 只在接续成功时用旧响应键。测试同 inode 增长但末行被改、换为前缀有变化的压缩文件。两种回退的调用、位置、累计核对和 token 列都等于干净全读，后续无变化重扫也一致。 |
| G3 | 已归属的子线程追加输出 203 的调用，子行、父行、父归属明细和小时桶都增加 203。仅子 rollout 变化，归属保持原值。 |
| G4 | 索引全读保留同键行直到合并，移除当前 rollout 已消失的键。索引和账本共用证据合并。少任一已有 token 字段的重复观测只补空位，字段齐全的重读允许更正计数。相同等级的模型保留已存值，更可靠的来源可升级。抢救补空字段和缺失键。用缺缓存与输出、输入改为 0、仅有状态库模型的重读，核对同一索引明细、共享账本和小时桶。第二个索引单独扫弱来源后，账本明细和小时桶仍等于强观测。 |
| G5 | 父线程晚到后，旧子 owner 的小时桶消失。测试同时移除旧 owner 的索引行，限定新旧两键的增量查询仍返回清除旧桶所需的空条目，应用后和全量的 owner 集合、小时行与合计相同。 |
| G6 | 先验证响应声明的线程，再更新去重键、累计、序号、归属或调用时间。外线程响应计入 `foreign`，它的后续用量通知不占本线程的核对。Rust 和独立脚本都验证相同响应 ID 的合法本地响应随后仍可入账。 |
| G7 | `scalar.tsv` 现在导出线程、来源、标量三列。测试覆盖有响应的线程、正数、显式零和 NULL。 |

Rust 回归在 a51b7ac 上先红，日志为 `red-rust.log` 和 `red-an.log`（G4 早期测试名 `a_weaker_rollout_cannot_erase_tokens_or_a_better_model_in_either_index`）。独立脚本的 G6、G7 在 `red-python.log` 失败。最终 `make-test.log` 中 28 组、992 通过、0 失败、18 忽略，包含任意行边界分段的明文和压缩全读等价测试。独立脚本在 `green-python.log` 中 9 通过。

### 冻结副本对账

- `real-234820/script/comparison.tsv` 无差异。690 个 rollout 含 526 个压缩文件，61,743 条响应、687 个有调用线程、22 个子线程归属均与 a51b7ac 相同。累计核对逐线程比对 `thread-checks.diff` 为空。账本原始 input 合计 7,297,472,497，output 合计 26,624,733。
- `scalar.diff` 为空，6 个键的来源都为 `state_database`。值为 0（3 个）、24,611、43,625、114,596。原报告的标量列表漏掉 3 个显式零，逐响应和累计校验的数量与原报告相同。
- 本轮 Codex 冷建 4.689 s（读 3.087 s、写 1.602 s，整次 4.910 s），同进程无变化重扫 0.031–0.034 s。a51b7ac 记录的冷缓存首建约 4.8 s，无变化重扫约 0.03 s。本轮只记录一次首建，缓存状态未单独控制。索引 55,861,248 字节，Codex 账本 21,811,200 字节。证据在 `real-234820/ingest.log`。
- 对审阅的 G1 线程 `01a1fb98-dd8e-7bd3-94e6-1c4d70619db2`，在同一克隆里移走 rollout 和 Codex 账本，再用 release `asm index --rebuild`。新账本和索引各有原来的 14 条调用，账本逐响应字段差分为空。见 `real-rebuild.log`、`real-234820/rebuild.diff`。

### U2 升级比对

- 真实 Claude v1 账本与两个旧索引以只读方式备份到 scratch。升级保留了快照中全部 183,448 条响应的键和值，14,356 条调用只在账本里。冻结 Claude 数据带来 779 条追加调用，共 184,227 条。P2 对照组与升级组的逐响应、小时、会话和按使用日的 token 导出逐字节相同。原始快照与升级组的按日 token 只差 2026-11-23。见 `u2/run.log`、`u2/control.log` 和 `u2/out/`。
- 用生产 `UsageData` 把 Claude 账本按 Asia/Singapore 04:00 分日计价。P2 对照组与升级组的 86 日金额导出逐字节相同。相对原始快照，仅 2026-11-23 因 779 条新增调用从 327.1027589 USD 增至 392.1112199 USD。见 `u2/out/control-vs-final-usd.diff`、`u2/out/before-vs-final-usd.diff` 和 `u2-daily.rs`。
- 3a243a9 读出费用，以该版本显式重建旧索引后仍能读出费用，Claude 账本的各组导出逐字节相同。P2 打开 Codex v2 账本时提示账本较新，前后账本文件逐字节相同。再用当前二进制重扫，恢复 61,743 条索引调用。

### Claude-only 与 Python 比对

- 冻结 Claude 文件用 `export.sh` 导出后，与 P0 基线的 Claude 会话表、调用、缓存诊断、消息、文件和账本导出相同。`asm cost --compare` 逐字节相同。命令原始差分在 `claude-only/p0-raw.diff`。`conv-match` 的 AUTO 24 → 25、总计 381 → 382 按 brief 算一致，基线文件保持原样。
- P0 原始差分还有收藏路径和 `stats` 的索引文件大小（341.9M → 343.9M）。收藏路径指向本次隔离目录，索引体积与 a51b7ac 的 Claude-only 输出相同。这两项保留为原始差异。与 a51b7ac 的完整导出比，只差本次收藏目录路径，详见 `claude-only/a51b7ac.diff`。
- `cargo build --release -p agent-session-core --bin asm` 后，用仓库原版 `scripts/compare-with-python.sh` 对只读的本机 Claude 数据比对，21 通过、0 失败。脚本第二参数和 `ASM_DB` 均指 scratch。见 `parity-235600/run.log`。冻结 Claude 额外比对也为 21 通过、0 失败，脚本的 scratch 副本只调整了数据根和脚本位置。见 `parity-235225/run.log`。
- 验证后的数据克隆和索引副本由 scratch 中的 `cleanup.sh` 按字面路径清理，保留日志和差分。

### 交给协调者

- 索引换版到 18 会让 rollout 用量重投影。Codex 账本仍是 v2，已存在的响应照常保留。账本旧行没有记录原 payload 的独立线程字段，无法从旧账本反推某条记录曾被错误挂靠。冻结样本没有这样的记录。
- App 接入增量聚合时须传新旧 owner 键。归属仍可指向仅在账本、没有会话行的线程。实机、计价、Ctx、缓存诊断和 CLI 跨来源契约由各自后续任务验证。

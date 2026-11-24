---
created: 2026-11-24
tags:
  - codex
  - agent-session-manager
  - index
  - conversation
  - export
---

# cdx-p2-reader：Codex 对话读取器、消息索引与导出（Codex 接入 P2 第一个任务）

## 协调者摘要（cdx-p2-reader）

- **结果**：完成。core 能从 Codex 历史库读出对话（`codex::conversation::read_conversation`）和导出（`read_transcript`）。prompt / reply / thinking 带逻辑地址进 `messages` 和 FTS，按投影序号增量，schema 12。app 行为不变：编译修补之外，搜索和状态栏消息数限定为 Claude。
- **提交**：本总结所在的提交（`git log -1 -- kb/sessions/2026-11-24-cdx-p2-reader.md`）。
- **测试**：`crates/core/tests/codex_history.rs` 的 26 个先红（编译不过，`evidence/01-red-compile.txt`）后绿；其中 2 个第一次能编译时仍失败，一个是真 bug，见「一」。后来先红再修的有 `a_history_database_of_another_layout_is_not_read` 和单元测试 `a_turn_that_only_compacted_is_a_marker_without_an_empty_card`。`make test` 891 通过（core 566、app 325），0 失败，14 ignored（`evidence/make-test.txt`）。
- **真实数据**（冻结副本 693 个线程，`evidence/real-final-142330/run.txt`）：逐线程比了五个数——prompt 行、`user_msg_count`、编号卡、导出的 `<user>`、SQL 直接数的 `userMessage`（含 fork 前缀），0 处不符；每行都在卡片上找得到位置。
- **耗时与大小**：只扫 Codex 冷扫 1.8–3.2 s（冷缓存 4.3 s；P1 0.23 s，多出来的是读对话和写 FTS），无变化重扫 0.025 s（P1 0.05–0.08 s），索引 33 MB；加上 Claude 冷建 22 s（只有 Claude 26 s，差是页缓存），索引 343.9M → 371.9M（P1 r2 342.6M / 346.0M）。
- **自查**（`evidence/selfcheck-141018/`）：只有 Claude 时 `export.sh` 与基线只差已知的两处，9 个 `transcript` 命令逐字相同；加上 Codex 后 `asm` 输出只差索引大小和收藏目录路径，Claude 行与基线 `sessions.tsv` 逐字节相同；`make parity` 21/21（`evidence/parity-141223/`）。
- **自己的决定**（详见「四」）：fork 前缀在扫描时算好存进行上；空文字的输入也算 prompt 行，进度消息算 reply；fork 的首条输入取它自己的、输入条数含前缀；只有压缩的完成回合不加空卡；app 的搜索和状态栏先只算 Claude。
- **未验证**：没在正在写的真实 `~/.codex` 上跑（并发写入只在 fixture 里模拟）；历史库被锁时返回 `Unavailable` 这条路径没有测试；冷缓存的耗时只量了一次；界面没有实机走过（按任务不变，只跑了 app 测试）。
- **交给协调者**：见文末，共 6 条。其中我把 P1 留在 `tmp/2026-11-24-python-parity/` 的 parity 输出覆盖了；以及后续任务要撤掉的 app 限制。

证据目录 `$E` = `tmp/2026-11-23-codex-integration/cdx-p2-reader/evidence/`。

## 一、先写的行为测试（红 → 绿）

fixture 是 `crates/core/tests/fixtures/codex_history/`，由 `gen_fixtures.py` 的 `codex_history_main` 生成。主线程 `R_MAIN` 有 8 个回合，覆盖：

- 13 种条目，外加一种不认识的类型 `futureThing`、一条坏 JSON、一个 `exitCode: 1e400`；
- 缺最后回答的回合，`inProgress` / `failed` / `interrupted` 三种状态，一个没有条目的回合；
- 同一句输入出现两次（在 fork 的导出里），并行命令的结果逆序写入；
- 一个回合里有两条 `userMessage`，没有 `userMessage` 的回合（AUTO）；
- 回合中间的 `contextCompaction`；
- 下一回合开始后才写完、仍属上一回合的命令。

其他线程：

- fork `R_FORK`（基点 22），fork 的 fork `R_FORK2`（基点 26）；
- 父线程不在的 `R_ORPHAN`，互为父的 `R_LOOP_A` / `R_LOOP_B`；
- 没有基点的子线程 fork `R_SPAWN`；
- 只在状态库里的 `R_NOHIST`，正在写的 `R_LIVE`。

**红**：`$E/01-red-compile.txt`，26 个测试引用的接口都还不存在，38 处编译错误。第一次能编译时有两个仍失败：

- `full_and_incremental_reads_agree_at_every_cut`：真 bug。父线程的投影追上来时，fork 的前缀行没有重读。修法是记号里加上各祖先当时的投影进度 `prefix_next`，变了就整条重读。
- `full_text_search_finds_codex_text_and_claude_s_queries_do_not`：测试写错了。FTS 按词匹配，不按短语，Claude 的 fixture 也含这三个词。改成按 Codex 来源查，顺带测了 `FtsQuery::provider`。

**绿**：`$E/02-green-codex-history.txt`；最终 `$E/make-test.txt`。

| 测试 | 断言 |
|---|---|
| `turns_are_numbered_by_user_input_and_a_turn_without_one_is_an_automatic_card` | 12 张卡的形状：编号、AUTO、各步骤类型、回复、结束状态、压缩标记、附件、坏条目计数 |
| `tool_items_keep_their_fields_and_parallel_results_stay_with_their_calls` | 每种工具条目的参数、字段、结果、出错；逆序的结果各归各的调用；迟到的命令仍在原回合 |
| `unknown_types_and_damaged_items_degrade_to_their_type_and_readable_text` | 不认识的类型、读不了的数、坏 JSON |
| `hits_and_item_addresses_resolve_to_cards_and_parts` | 命中位置；每个条目的 anchor 对到卡片和段 |
| `a_fork_reads_its_ancestors_items_before_its_base_then_its_own` | fork、fork 的 fork 的前缀与 `own_from` |
| `a_missing_parent_or_a_loop_of_forks_is_a_gap_before_the_own_turns` | 缺父 `Missing`、环 `Cycle`（两边各绕一圈） |
| `a_subagent_spawned_with_its_parent_s_context_has_no_prefix` | 没有基点的 fork 没有前缀和缺段 |
| `codex_rows_in_the_history_database_get_the_codex_reader_and_the_others_a_reason` | `Reader::CodexHistory` / `Unsupported` + `NotInHistory` / `Deleted` |
| `reading_what_is_not_there_gives_the_reason` | `Gone`、`NoDatabase` |
| `a_history_database_of_another_layout_is_not_read` | 缺列 → `Unrecognized(列)`；扫描保留各行、报告原因（后加，先红） |
| `the_reader_and_the_index_leave_codex_s_files_as_they_are` | 读和索引不改 Codex 的文件 |
| `codex_text_is_indexed_by_logical_address_in_reading_order` | 行的 kind、逻辑地址、阅读顺序；fork 的行含前缀；Claude 行仍是 `Offset` |
| `full_text_search_finds_codex_text_and_claude_s_queries_do_not` | FTS 查得到 Codex 文字，查不到命令输出；按 Claude 查不到；Claude 的消息数不变 |
| `a_row_s_prompts_come_from_its_conversation` | 输入条数、首末输入来自对话，读不到时回退 `history.jsonl` |
| `changed_files_come_from_completed_file_changes_only` | 只算已完成的 `fileChange` |
| `the_index_the_reading_and_the_export_point_to_the_same_content` | R1：五条线程的 prompt 行 = 编号卡 = 导出 `<user>` = `user_msg_count`，回复一一对应，每行都能经 anchor 找到显示它的地方 |
| `a_codex_export_is_the_cards_as_compact_text` | fork 的完整导出逐字；坏条目计数 |
| `a_rescan_with_nothing_new_reads_no_item` | 无变化重扫什么都不读 |
| `items_added_to_the_projection_are_appended` | 投影追加，结果等于新建 |
| `items_past_the_projection_wait_until_codex_records_them` | 投影之后的条目不读 |
| `an_ordinal_moving_back_reads_the_thread_again_in_full` | 序号回退整条重读 |
| `items_gone_below_the_ordinal_read_the_thread_again_in_full` | 旧条目少了整条重读 |
| `a_thread_gone_from_the_projection_is_read_again_in_full` | 线程离开投影表整条重读 |
| `a_thread_the_history_database_lost_keeps_no_rows` | 历史库没了这个线程：删行，原因 `NotInHistory` |
| `a_late_reply_of_an_earlier_turn_keeps_reading_order` | 较早回合迟到的条目落在它的位置 |
| `full_and_incremental_reads_agree_at_every_cut` | 主线程逐个序号放回，每步增量结果 = 新建（含 fork 的行） |
| `the_codex_time_is_its_own_reads_and_writes` | `elapsed = read + write` ≤ 整次扫描 |

另有单元测试：

- `codex::items`：`a_shell_command_is_shown_as_typed`、`a_field_of_another_type_is_that_field_unknown`、`the_reading_key_orders_by_part_then_turn_then_item`；
- `codex::conversation`：`a_turn_that_only_compacted_is_a_marker_without_an_empty_card`（先红）。

真实数据用 ignored 测试 `real_codex_conversations`，命令在它的 doc comment。

改动的旧测试：

- `codex_sessions.rs` 的标题测试：exec 线程的 `user_msg_count` 从 0 改成 1。历史库有它的输入，`history.jsonl` 没有；断言信息和 doc comment 都改了。
- `db.rs` 的计数计划测试：`COUNT_MESSAGES` 多了一个参数，两种取值都断言仍只读索引。
- `provider_identity.rs`、`search_fts.rs` 的字面量补了新字段。

## 二、改了什么

core：

- `codex/history.rs`（新）：`HistoryDb`，用只读连接核对表结构（`missing_layout`）。`projections()`；`read_view` 在一个读事务里读完一条线程和它的前缀；`items` / `turns` 用来分页。
- `codex/items.rs`（新）：`Item::parse` 逐字段读 13 种条目，再加不认识的类型和坏 JSON；`texts()` 给出各段文字；`message_rows`、`reading_key`；改过的文件。
- `codex/conversation.rs`（新）：组卡（编号、AUTO、压缩、状态、回复候选），`Conversation::codex` 记 anchors；导出与组卡用同一个结果。
- `index/codex_history.rs`（新）：`HistoryMark`（存进 `codex_history`），每线程算出读取计划（不读 / 追加 / 整读 / 清除），在事务里写入。
- `index/codex.rs`：
  - fork 基点与前缀（`history_prefix`，和其他关系一起算）；
  - `prepare` 里打开历史库，按读到的计划写 `messages`；
  - 算指纹前从记号写上行的事实；
  - 耗时拆成 `read` + `write`。
- `index/db.rs`、`schema.sql`：
  - `messages` 加 `address`、`turn_id`、`item_id`、`part`；
  - 新表 `codex_history`；
  - `messages_counted` 加 `address` 列，`stats_for` 按来源数消息；
  - `clear_all` 清空 `codex_history`；
  - `SCHEMA_VERSION` 12。`sessions` 没加列，所以 `SESSION_COLUMNS` / `row_to_session` 不用改。
- `model.rs`：
  - 新类型：`Reader::CodexHistory`、`Unreadable`、`HistoryView` / `HistorySegment` / `HistoryGap`、`MessageAt` / `ItemAddress`、`CodexReading` / `ItemAnchor`；
  - `TurnEnd::InProgress`；
  - `CodexThread` 加 `fork_base`、`history_prefix`、`history_gap`；
  - 新方法：`Locator::unreadable()`、`SessionSummary::history_view()`。
- `codex/rollout.rs`：首行的 fork 基点（`history_base.end_ordinal_exclusive`，没有时 `forked_from_ordinal_exclusive`）；`int` 和逐字段读取的辅助函数改为 `pub(crate)`。
- `transcript.rs`：回合结尾（工具统计 + 回答或「没有回答」）抽成 `write_turn_end`，Claude 和 Codex 共用。Claude 的输出逐字不变：`transcript_cli` 测试和 9 个基线 `transcript` 命令都是这样。
- `search/fts.rs`：`FtsQuery::provider`。
- `asm`：`old.rs` 的 `search-old --index` 只搜 Claude；`manage.rs`、`old.rs` 补上新枚举值的分支，输出不变。

app，只有这四处：

1. `model.rs`：`Reader::CodexHistory` 映射成 `Unsupported`，Conversation tab 仍显示「以后的版本」。
2. `conversation.rs`：`TurnEnd::InProgress` 按 `NoReply` 显示；三个测试里的 `Conversation` 字面量补 `codex: None`。
3. `search.rs`：`FtsQuery` 补 `provider: Some(Provider::Claude)`。不限定的话，Codex 行会出现命中，详情面板却读不了。
4. `store.rs`：`ScanDone` 的统计改用 `stats_for(Some(Claude))`，状态栏的「N messages」仍只数 Claude。app 只用这个字段和库大小。

3、4 超出「编译通过」的最低限度，是为了守住「行为不变」。

## 三、给后续任务的接口

**读取器**（cdx-p2-app）：

- `SessionSummary::history_view() -> Option<HistoryView>`：只有 `locator().reader() == Reader::CodexHistory` 的行有。
- `codex::conversation::read_conversation(dir: &CodexDir, view: &HistoryView, matcher: Option<&Matcher>) -> Result<Conversation, Unreadable>`。
- 返回的 `Conversation` 和 Claude 的是同一个类型：`items` 是 `ConvItem::Turn` / `Compact`，文字按 `Marked::new` 截断并标出命中。另外 `codex: Some(CodexReading { anchors, own_from, gap })`：
  - `own_from`：`items[..own_from]` 来自祖先；
  - `gap`：前缀缺在哪里（界面的缺段提示）。
- 已经自己读过一遍的调用方用 `conversation_of(&ThreadRead, matcher)`。
- 结束状态多了 `TurnEnd::InProgress`。

**逻辑地址与命中定位**（cdx-p2-search、cdx-p2-app）：

- 类型：`model::MessageAt::{Offset, Item(ItemAddress { turn_id, item_id, part })}`，在 `MessageRow::at` 上。`messages` 表的列是 `address`、`turn_id`、`item_id`、`part`。
- Codex 行的 `byte_offset` 是阅读顺序键（`codex::items::reading_key(部分, 回合序号, 条目序号)`），`uuid` = `item_id`。
- 命中 → 卡片：在 `CodexReading::anchors` 里按 `item_id` 找到 `ItemAnchor`，它的 `place: Option<HitPlace { item, part }>` 是卡片下标加 `Part::Prompt` / `Reply` / `Step(i)` / `Summary`。空的 reasoning 是 `None`。
- `part`：
  - `userMessage` / `agentMessage` / `reasoning` 是 0；
  - 工具条目按 `Item::texts()` 的顺序：先是各字段，最后是输出。命令条目通常是 0 = 命令、1 = `cwd`、2 = 输出；字段为空时不占位，所以以 `texts()` 为准。
- 卡片内的命中仍由 `Marked` 和 `Turn::hit_places` 给出，和 Claude 一样。

**按线程分页读条目**（cdx-p2-search 的扫描搜索）：

- `codex::history::HistoryDb::open(&CodexDir) -> Result<Option<HistoryDb>>`，然后 `missing_layout()`。
- `items(thread, ItemFilter { after, below, updated_since, types }, limit) -> Vec<HistoryItem>`：按 `rollout_ordinal` 升序，下一页的 `after` 是这一页最后一条的 `ordinal`。`turns(thread, below)` 给回合。
- fork 的前缀：对 `view.prefix` 的每个 `HistorySegment` 用 `below: Some(segment.below)` 读祖先，再读自己的，自己的以 `projections()[thread]` 为上限。
- 条目文字：`codex::items::Item::parse(&item).texts()` → `(part, Option<TextKind>, &str)`。`None` 是索引不收的工具文字（字段、命令输出），扫描搜索可以搜。
- 按阅读顺序归回合：`codex::conversation::turns_of`（`pub(crate)`）。
- 一次读完一条线程：`read_view(view, ItemFilter::default(), true)`。

**导出**（cdx-p2-app）：`codex::conversation::read_transcript(dir, view) -> Result<TranscriptExport, Unreadable>`；已经读过的用 `transcript_of(thread, &ThreadRead)`。格式与 Claude 的不带选项导出相同（`<user>`、`<turn-summary>`、`<agent>` / `<agent status="missing">`）。AUTO 卡不写 `<user>`，空 AUTO 卡和压缩不导出，缺段不导出。`asm transcript` 仍只答 Claude。`actions.rs` 的导出可用性仍按记录文件算，app 任务要改。

**不可读的原因**（`model::Unreadable`，`reason()` 给英文说明）：

- `Deleted`：历史行；
- `NotInHistory`：历史库没有它；
- `NoDatabase`：没有历史库；
- `Gone`：读时已没有回合；
- `Unavailable(String)`：打不开或被锁；
- `Unrecognized(String)`：缺的列。

行上就能判断的前两种由 `Locator::unreadable()` 给出。

**store 事件**：没有变化。`ScanReport::codex`（`CodexScanReport`）多了几个字段：

- `conversations: HistoryScan { full, appended, cleared, rows, unread }`；
- `read`、`write`，`elapsed = read + write`。

app 的 `codex_changed` 仍按 `written + removed` 判断。只追加了回复、输入条数没变的线程不算「行变了」，app 现在也不显示 Codex 的消息，所以没有影响。

**其他新入口**：

- `FtsQuery::provider`；
- `Db::stats_for(Some(provider)).messages` 按来源数；
- `index::HistoryScan` 的导出。

## 四、自己的决定

1. **fork 前缀在扫描时算**（`index/codex.rs::history_prefix`），存进 `CodexThread::history_prefix` / `history_gap`，是指纹的一部分。阅读、索引、导出都用这同一个视图，链变了就整条重读。祖先部分以基点为界，不再以祖先的投影进度为界；祖先的投影追上来时，靠 `prefix_next` 重读 fork。
2. **每条 `userMessage` 都是 prompt 行**，文字为空也算。这样 prompt 行数 = 编号卡数，守住「`kind = 'prompt'` 的行数就是回合数」。
3. **进度消息（commentary）算 reply 行**，能被搜到；卡片上它们是文字步骤，最后的回答才是回复。
4. **fork 的首条输入是它自己的**（与 Codex 的 `first_user_message` 一致），输入条数含祖先部分（与卡片编号一致）。
5. **failed / interrupted / inProgress 的回合不把最后的回答提为回复**，留作步骤，结束状态写清楚。
6. **只有压缩的完成回合只显示压缩标记**，不加空卡；没有完成时加一张空的 `continued` 卡写结束状态。真实数据有 3 个这样的完成回合。
7. **状态库降级时不读对话**：这时只补新行；历史库读不了或表结构不对时保留各行，在 `HistoryScan::unread` 说明原因。
8. **app 的搜索和状态栏先只算 Claude**，理由见「二」。
9. **增量的保守判断**：可索引类型（`userMessage`、`agentMessage`、`reasoning`、`fileChange`）中有旧序号的条目被改，就整条重读，所以 `fileChange` 状态从进行中变为完成能被看到。真实数据里 `updated_at_ordinal` 都等于 `rollout_ordinal`，还没见过这种改动。

## 五、自查与证据

- **真实数据对账**：`$E/real-140840/`（第一次，冷缓存）、`$E/real-140933/`（热缓存）、`$E/real-final-142330/`（最终代码）。
  - 读：693 个 `CodexHistory`，386 个 `Deleted`；fork 有前缀 4 个，缺段 0 个；坏条目 0 个；没有位置的行 0 条。
  - 消息 14652 行（`prompt` 3948、`reply` 10704、`thinking` 0：`reasoning` 的 `summary` 全是空的），记号 693 个。
  - 0 处不符。
  - 冷扫：Codex 部分 4.3 / 1.8 / 3.2 s，其中读 2.7 / 0.5 / 1.9 s，写约 1.3–1.6 s。无变化重扫 0.025–0.07 s。
  - 读全部对话 1.8–3.7 s，最慢一条 0.04–0.11 s；导出全部 1.3–2.2 s。
- **冷缓存为什么慢**：真实库的 `item_type` 列在 `item_json` 之后，按类型过滤要沿着命令输出的溢出页走，冷缓存时等于把 723 MB 的库读一遍。只在第一次冷建时出现，增量读按 `updated_at_ordinal` 索引，几乎不碰。
- **export.sh 与 asm**（`$E/selfcheck-141018/`，脚本 `../selfcheck.sh`）：
  - a（只有 Claude）与基线只差 `favorites-dir`、`stats`（大小 341.9M → 343.9M，新列和新索引）。
  - a 与 b 的命令输出只差这两处（大小 343.9M → 371.9M）；账本没有差别。
  - b 的表导出与基线的差都是新增的 Codex 行：`counts`、`sessions`、`session_usage`，以及项目下的会话数（如 agent-session-manager 79 → 111）。`session_usage` 去掉 Codex 行后相同；Claude 行归一化路径后与基线 `sessions.tsv` 逐字节相同。
  - `session_files` 10600 → 16795，多出来的是 Codex 改过的文件。
  - b 无变化重扫 0.085–0.096 s（整个 `asm index` 进程）。
- **parity**：`$E/parity-141223/parity.log`，21/21。`ASM_DB` 在其中，`ASM_CODEX_DIR` 指本任务的冻结克隆；比对输出复制在 `outputs/`。
- **Codex 数据**：只读本任务的 APFS 克隆 `tmp/2026-11-23-codex-integration/cdx-p2-reader/codex-fz/`（克隆自 `cdx-p1-verify/codex-fz/`，原件没有打开过），真实 `~/.codex` 没碰。克隆旁有只读连接留下的 `-shm`。

## 六、文档

- `kb/docs/codex-session-data-format.md`：
  - 新增 §7「历史库与对话」：读哪些表、阅读顺序与卡片、条目类型表、fork 前缀、不可读原因、消息行与逻辑地址、增量、实测；
  - §1 的 fork 基点；
  - §4 的输入条数和改过的文件来自对话；
  - §5 的耗时口径；
  - 开头的阶段说明。
- `kb/docs/data-layer-design.md`：加 schema 12 一段。

## 交给协调者

1. **我覆盖了 P1 的 parity 输出**：`scripts/compare-with-python.sh` 不带第二个参数时写到 `tmp/<今天>-python-parity/`。cdx-p1-core 总结引用的 `tmp/2026-11-24-python-parity/`（r1 的比对输出、r2 第三轮的 diff）被这次同名覆盖了，没法恢复；两轮的 `parity.log` 还在它们自己的目录里。建议以后跑 parity 都带第二个参数，或者让脚本默认写到 `ASM_DB` 所在目录。
2. **后续任务要撤掉的 app 限制**：
   - cdx-p2-search：去掉 app `search.rs` 的 `provider: Some(Provider::Claude)`。
   - cdx-p2-app：
     - 去掉 app `model.rs` 里 `CodexHistory` → `Unsupported` 的映射；
     - 决定状态栏要不要数 Codex 的消息（`store.rs` 的 `stats_for`）；
     - 把 `actions.rs` 的导出、Finder 可用性改成认 `CodexHistory`。
3. **冷建慢**：真实库第一次冷建读对话时，冷缓存要把整个历史库读一遍（2.7 s / 723 MB），原因见「五」。要不要记进 `known-issues.md` 由你定。可能的优化是按 `thread_turns.first_user_item_id` / `final_agent_item_id` 或 `idx_thread_items_user_messages` 先挑 ID，没做。
4. **子线程 fork 没有前缀**：真实数据 3 个。它们拿到的父线程上下文只在 rollout 里，历史库没有；P3 读 rollout 时可以补。
5. **推理内容读不到**：真实数据的 `reasoning` 摘要全空，所以没有 thinking 行。这是数据如此，不是读漏了。
6. **`Db::stats()`（不按来源）现在包含 Codex 的消息**：`asm` 一直用 `stats_for(Claude)`，不受影响。

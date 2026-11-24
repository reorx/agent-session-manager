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

- **结果**：返工 r3 完成，复核新提的阻断项 D8 已修（95c04f8 之后）。D1–D5 在 r1 修好，D6、D7 在 r2 修好，都已复核通过。core 能从 Codex 历史库读出对话（`codex::conversation::read_conversation`）和导出（`read_transcript`），prompt / reply / thinking 带逻辑地址进 `messages` 和 FTS，按投影序号增量，schema 15。app 行为不变。
- **提交**：本总结所在的提交（`git log -1 -- kb/sessions/2026-11-24-cdx-p2-reader.md`）。首轮 e0261be，r1 23b8676，r2 95c04f8。
- **r3 测试**：两个新测试在 95c04f8 上失败（`evidence/r3/01-red-on-95c04f8.txt`，索引给出 B → A），改后通过（`02-green.txt`）：
  - `a_turn_whose_ordinal_is_no_whole_number_takes_its_first_item_s_place_for_every_reader`
  - `a_turn_missing_from_the_turns_table_takes_its_first_item_s_place_for_every_reader`
- **全量测试**：`make test` 900 通过（core 575、app 325），0 失败，15 ignored（`evidence/r3/make-test.txt`）。
- **真实数据上的 D8**（`evidence/r3/cases-153834/run.txt`）：在新克隆上按复核的交错顺序加回合。增量与新建索引逐行相同；索引和导出的顺序都是 A → B，末条输入是 B。D1–D6 的结果与 r2 相同。
- **对账**：五个数的逐线程对账都是 0 处不符：codex-fz 上 693 个线程（`evidence/r3/real-153823/`），改过的克隆上也是（`real-cases-153906/`）。
- **Python 比对**：r1–r3 都没改 Claude 的代码路径，只提升了 `SCHEMA_VERSION`，所以没重跑；首轮 21/21（`evidence/parity-141223/`）。
- **自己的决定**（详见「七」「八」「九」）：
  - fork 的记号存各祖先部分的投影和基点前的条目数、回合数；祖先投影往前走才按更新序号查，往回退、消失或新出现就整条重读；
  - 序号不是整数的条目和回合一律不读不计；
  - 找不到的回合补在它序号最小的有效条目处，只读索引里的序号；记号记下补过，下次整条重读；
  - schema 提到 15。
- **未验证**：
  - 没在正在写的真实 `~/.codex` 上跑；
  - 冷缓存耗时没有重量；
  - 界面没有实机走过；
  - 投影回退后，如果扫描前又被推回同一个 `next`，看不出来（线程自己的 `next` 也一样）。
- **交给协调者**：见「交给协调者」一节（在「七」之前），共 7 条，r2、r3 都没有新增。

证据目录 `$E` = `tmp/2026-11-23-codex-integration/cdx-p2-reader/evidence/`。本节以下的「一」到「六」写的是首轮（e0261be）；r1 改了的地方在「七」，r2 在「八」，r3 在「九」；「三」的接口已按 r3 改过。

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
- `items(thread, ItemFilter { after, below, changed_since, types }, limit) -> Vec<HistoryItem>`：按 `rollout_ordinal` 升序，下一页的 `after` 是这一页最后一条的 `ordinal`。`turns(thread, below)` 给回合。
  - `types` 同时取类型列为空串的条目，这些条目是什么由 `Item::parse` 按 JSON 判断；
  - `changed_since` 取这个序号起新增或被改的条目（r1 前叫 `updated_since`，只按更新序号）；
  - 不是整数的序号（含 2.5 这类小数）不会读到，也不计数，所以拿上一页最后一条的 `ordinal` 当游标总能往前走、最后读到空页（r2）；读不了的可选列（时间戳、状态等）是 `None` 或空串，不报错。
- fork 的前缀：对 `view.prefix` 的每个 `HistorySegment` 用 `below: Some(segment.below)` 读祖先，再读自己的，自己的以 `projections()[thread]` 为上限。
- 条目文字：`codex::items::Item::parse(&item).texts()` → `(part, Option<TextKind>, &str)`。`None` 是索引不收的工具文字（字段、命令输出），扫描搜索可以搜。
- 按阅读顺序归回合：`codex::conversation::turns_of`（`pub(crate)`）。分页读的条目要先放进 `PartRead`，用 `place_missing(&mut part, below)` 给表里找不到的回合补位（`below` 与读回合的上限相同），否则只读部分类型时位置会和索引、阅读器不一样（r3，D8）。
- 一次读完一条线程：`read_view(view, ItemFilter::default(), true)`，补位已做好。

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

- `conversations: HistoryScan { full, appended, cleared, rows, unread }`。`unread` 是这次历史库没读的原因：打不开（被锁、不是数据库，r1 起才报）、缺列、读时出错。只改记号的 fork 不计入 full / appended；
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
- **冷缓存为什么慢**：真实库的 `item_type` 列在 `item_json` 之后，按类型过滤要沿着命令输出的溢出页走，冷缓存时等于把 723 MB 的库读一遍。只在第一次冷建时出现，增量读按 `updated_at_ordinal` 索引，几乎不碰。（r1 更正：e0261be 的增量读其实走的是序号索引，会读这条线程 `next` 之前的每一条；r1 拆成两路后才按索引只读候选，见「七」。）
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
7. **（r1）同一进程里的锁挡不住 WAL 的读者**：测试副本和真实 Codex 库都是 WAL。普通的 `BEGIN EXCLUSIVE` 不挡读者，要 `locking_mode = EXCLUSIVE` 才挡得住。rusqlite 打开连接时默认 busy timeout 是 5 s，探针要自己设成 0。后面写锁相关测试的任务可以照 `codex_history.rs` 的 `Locked` 写。

## 七、返工 r1

审阅报告：`tmp/2026-11-23-codex-integration/cdx-p2-review/review-reader.md`，任务：`tasks/cdx-p2-reader-r1.md`。证据在 `$E/r1/`。

### 先写的测试（在 e0261be 上失败 → 改后通过）

先在没改代码的工作区（HEAD = e0261be）跑了一次，`$E/r1/01-red-on-e0261be.txt`。之后 D5 的锁和 D1 的第 0 步都改过测试，所以又把最终版的测试文件放进 `git archive e0261be` 导出的源码树，用独立的 `CARGO_TARGET_DIR` 跑，`$E/r1/02-final-tests-on-e0261be.txt`。结果：旧的 27 个通过，新的 5 个失败，失败处都是该失败的断言。导出树已删。

| 测试 | 对应 | 在 e0261be 上 |
|---|---|---|
| `an_ancestor_s_item_changed_before_the_base_reads_its_forks_again` | D1：先让父线程只在基点后追加（只读父线程，fork 不读），再改主线程基点前的回答（影响 fork 和 fork 的 fork），最后改 fork 基点前的回答（影响 fork 的 fork）。每步比对三条线程的行、事实和 FTS 命中，并检查下一次扫描什么都不读 | fork 还是旧行 |
| `an_item_with_an_empty_type_column_is_what_its_json_says_everywhere` | D2：输入的类型列为空，全量读时 R1 五方一致，FTS 命中主线程和两个 fork；再追加一条类型列为空的回答，走追加 | 没有这条 prompt 行 |
| `a_column_of_another_type_leaves_that_field_unknown` | D3：条目的 `created_at_ms` 是文字，回合的 `started_at` 是文字、`completed_at` 是 blob、`duration_ms` 是文字。各线程的行和事实与原数据相同，卡片形状不变，`unread` 为空 | `Invalid column type Text … started_at`，整个计划变空 |
| `appends_and_changes_in_place_are_read_as_a_new_index_reads_them` | D4 差分：普通追加、默认更新序号的追加、原位修改，三种各与新建索引比对，再扫一次什么都不读 | 默认值那种少一行 |
| `a_history_database_that_cannot_be_opened_keeps_the_rows_and_says_why` | D5：库被锁、库不是数据库时保留各行、读取器不变、`unread` 带库的路径；恢复后什么都不读 | `unread: None` |

另加 ignored 测试 `real_codex_counterexamples`（命令在它的 doc comment）。`real_codex_conversations` 用 SQL 数输入时，类型列为空、JSON 是 `userMessage` 的也算进去。

### 怎么改的

- **D1**：
  - 记号的 `prefix_next` 换成 `prefix: Vec<PartState>`，每个祖先部分记三样：祖先当时的投影 `next`（整条线程的）、基点前的条目数、基点前的回合数，在读视图的同一个读事务里记下。
  - 扫描时用 `HistoryDb::check_prefix` 比：
    - 祖先的投影都没动：不查（`Same`）；
    - 动了：同一个读事务里重算三样，再查基点前有没有 `updated_at_ordinal ≥ 记号里的 next` 的条目。查这一步走 `idx_thread_items_updated_page`，SQL 写 `+rollout_ordinal`，免得 SQLite 改走序号索引、把基点前每条的 JSON 都读一遍；
    - 有变化：fork 整条重读（`Changed`）；
    - 没变化：只改记号（新的 `HistoryUpdate::Mark`，`Moved`），下次从现在的位置比。
  - 依据：条目只会随 Codex 投影的新 rollout 行而改，改它的那一行的序号就是新的 `updated_at_ordinal`，所以一定不小于读时祖先的 `next`。多层 fork 的每个祖先都单独比。
- **D2**：
  - 按类型过滤时写成 `coalesce(CAST(item_type AS TEXT), '') IN ('', …)`，类型列为空串的条目也读进来。这和读取器读这一列的方式相同（`text_of`），全量读、增量读都经过这里。
  - 读进来之后由 `Item::parse` 按 JSON 的 `type` 判断，所以它是什么和阅读、导出认的一样。
- **D3**：
  - `history.rs` 的每一列都经 `ValueRef` 读：`int_of` 只认整数（和没有小数的实数），`text_of` / `text_opt` 什么类型都转成文字。读不了的可选字段是 `None` 或空串，不会再报错。
  - 序号列靠查询里的上限 `rollout_ordinal < ?` 挡掉文字、blob 和 null：`items` 在没有 `below` 时也带上 `< i64::MAX`，和计数用的条件一样。
  - `projections` / `next_ordinal` 里不是数的投影当作线程不在投影表。
  - 顺带查了同类问题，又改了一处：`store::history_threads` 原来用 `r.get::<String>`，一个 blob 的 `thread_id` 会让整个集合读不出来，所有行的 `in_history_db` 都只能退回索引里存的值；改成转文字。
  - 状态库的线程行（P1）本来就按 `Value` 逐列读，Codex 账本是本应用自己写的，`marks()` 读不懂的记号会当作没有。现在扫描计划只会因为 SQLite 自身的错误（锁、I/O）整体放弃，这时各行保留，原因写进 `unread`。
- **D4**：
  - `ItemFilter::updated_since` 改为 `changed_since`，SQL 拆成 `UNION ALL` 的两路：
    - 新增：`rollout_ordinal >= since`，走序号索引；
    - 被改：`updated_at_ordinal >= since AND +rollout_ordinal < since`，走更新序号索引。
  - 新增的条目用 `rollout_ordinal >= since` 选，`ThreadRead::added`（原来叫 `new_items`）也用这个条件计数，两者用的是同一个条件。
  - 实测查询计划：e0261be 的单条件写法在真实库上走 `idx_thread_items_page (thread_id=? AND rollout_ordinal<?)`，会读这条线程 `next` 之前的每一条（`updated_at_ordinal` 在 `item_json` 之后）。现在两路各是一次索引范围查询。
- **D5**：`index/codex.rs::prepare` 直接调 `HistoryDb::open`。打开失败时历史库当作没有，各行保留；错误链（含路径，例如 `read …/thread_history_1.sqlite: database is locked`）写进 `unread`。原来的 `codex_history::open` 删掉了。
- **`SCHEMA_VERSION` 12 → 13**：D2 让同样的数据多出行，记号的格式也变了。按 AGENTS.md 的规则要提升。

### 实测（`$E/r1/`）

- `real-150423/run.txt`，codex-fz：
  - 冷扫 3.6 s（读 2.3 s、写 1.2 s），无变化重扫 0.025–0.028 s；
  - 14652 行，693 个记号，索引 33.3 MB；
  - 逐线程五方对账 0 处不符。
- `cases-150438/run.txt`，codex-fz 的克隆 `cdx-p2-reader/r1-cases/codex/` 上依次做：

  | 反例 | 结果 |
  |---|---|
  | D1：改祖先 `01a1f815…` 基点 13976 前的回答 | 祖先和 4 个 fork 整条重读，0.53 s，命中 5 |
  | D2：同一祖先基点前一条输入的类型列改空、改文字 | 5 条重读，命中 5 |
  | D3：另一线程一条回答的 `created_at_ms` 改为 `'unknown'` | 那条线程整读，0.026 s，`unread` 为空，总行数不变 |
  | D4：第三个线程用默认更新序号追加一条回答 | 追加 1 行，0.027 s |

  每步之后和新建索引逐行相同（各 Codex 行的消息行与事实、总行数、FTS 命中）。
- `real-cases-150458/run.txt`：改过的克隆再做五方对账，0 处不符，共 14653 行（多的是 D4 那一行）。
- 克隆和各步的索引都留在原处，审阅可以直接复查。审阅目录 `cdx-p2-review/` 和 codex-fz 都没有改动。

### 文档

- `codex-session-data-format.md`：
  - §7.1：每列单独读，`ItemFilter` 的新字段；
  - §7.3：类型列为空时怎么认；
  - §7.4：`PartState`；
  - §7.5：扫描时的 `unread`；
  - §7.7：增量表、祖先检查、两路读；
  - §7.8：r1 实测与反例。
- `data-layer-design.md`：schema 13 一段。

### 没改的、没测的

- Python 比对：这轮没改 Claude 的代码路径（只动了 `codex/`、`index/codex*.rs` 和 `db.rs` 的版本号），按任务说明不重跑。
- 同一线程在正在写的真实 `~/.codex` 上的行为仍只在 fixture 和克隆上模拟。
- 冷缓存下 `check_prefix` 的耗时没有量。真实数据只有 4 个 fork，祖先没动时不查。

## 八、返工 r2

复核报告：`tmp/2026-11-23-codex-integration/cdx-p2-review/review-reader-r1.md`，任务：`tasks/cdx-p2-reader-r2.md`。证据在 `$E/r2/`。

### 先写的测试（在 23b8676 上失败 → 改后通过）

两个新测试在没改代码的工作区（HEAD = 23b8676）先跑，`$E/r2/01-red-on-23b8676.txt`：旧的 32 个通过，新的 2 个失败。改后 34 个全过，`$E/r2/02-green.txt`。

| 测试 | 对应 | 在 23b8676 上 |
|---|---|---|
| `a_history_database_restored_from_a_backup_reads_the_forks_again` | D6：<br>1. 用 `VACUUM INTO` 备份历史库；<br>2. 改主线程和 fork 在各自基点前的回答（推进投影、设更新序号），扫描，三条线程都命中；<br>3. 用 `ATTACH` 把这两个线程的回合、条目、投影从备份放回；<br>4. 连续两次扫描，每次都和新建索引比行、比事实、比 FTS 命中，第一次应整读 3 条，第二次什么都不读；<br>5. 删掉主线程的投影行，三条线程都应整读，并和新建索引相同 | 放回备份后 fork 的 fork（`…0043`）仍命中被撤回的文字 |
| `an_ordinal_that_is_no_whole_number_is_left_out_everywhere` | D7：<br>1. 插入一条 `rollout_ordinal = 2.5` 的回答，再正常追加一条；<br>2. 用 `items(…, Some(1))` 一条一页地读，应读到 2.5 后面的正常条目，最后是空页；<br>3. 增量与新建索引相同，那条坏记录不进行、不进 FTS、不上卡片、不进导出，R1 五方一致 | 分页停在 `l-half`，一直重复 |

`real_codex_counterexamples` 加了 D6 的三步（备份后改、放回、再扫）。

### 怎么改的

- **D6**：`HistoryDb::check_prefix` 里，祖先投影只在往前走（`now > then`）时才去查基点前被改的条目。往回退、从有值变成缺失、从缺失变成有值，都直接算作 `Changed`，fork 整条重读。原来只要投影值不同就查 `updated_at_ordinal ≥ 记号里的 next`；放回备份后，旧条目的更新序号都比这个小，计数又没变，于是走了 `Plan::Mark`，把回退后的状态记成已处理。
- **D7**：
  - `history.rs` 新增常量 `WHOLE = "typeof(rollout_ordinal) = 'integer'"`，用在下面每一处，所以分页游标、两路增量选取和相关计数用的是同一个条件：
    - `items` 的两路；
    - `turns`；
    - `count`（自己的条目总数、新增数、基点前的条目数）；
    - 基点前的回合数；
    - `changed_below`。
  - `ordinal_of` 不再把小数截成整数。
  - 原来的约定只靠 `rollout_ordinal < 上限` 挡掉文字、blob、null，挡不住 2.5 这类小数：SQLite 按 2.5 排序和比较游标，读出来却成了 2，于是下一页又从 2 之后开始。
  - 查询计划在真实库上没变：两路仍各走自己的索引，计数仍只读索引（covering index）。
- **`SCHEMA_VERSION` 13 → 14**：D7 改变了含小数序号的数据全量读出的结果，按 AGENTS.md 的规则要提升。D6 只改增量判断，全量结果不变。

### 实测（`$E/r2/`）

- `real-152059/run.txt`，codex-fz：
  - 冷扫 3.8 s，无变化重扫 0.03 s；
  - 14652 行，693 个记号；
  - 逐线程五方对账 0 处不符。
- `cases-152107/run.txt`，新克隆 `cdx-p2-reader/r2-cases/` 上依次做：

  | 步骤 | 结果 |
  |---|---|
  | D1–D4 | 结果同 r1 |
  | 备份前两个祖先后，改它们基点前的回答 | 整读 5 条，命中 5 / 5 |
  | 放回备份 | 整读 5 条，命中 0 / 0 |
  | 再扫一次 | 什么都不读，命中 0 / 0 |

  - D6 用的是真实数据最长的 fork 链：`01a1f815…`（基点 13976）→ `01a1feca…`（13993）→ `01a1fed9…`（14442）→ … → `01a20602…`，4 个 fork 都在这条链上。
  - 每步之后各 Codex 行的消息行、事实、总行数、FTS 命中都和新建索引相同。
- 克隆和各步的索引都留在原处。审阅目录和 codex-fz 没有改动。

### 没改的、没测的

- Python 比对：这轮没改 Claude 的代码路径（只动了 `codex/history.rs` 和 `db.rs` 的版本号），按任务说明不重跑。
- 投影回退后，如果在下次扫描之前又被推回到同一个 `next`、内容却不同，这个变化看不出来，线程自己的 `next` 也是这样，写进了 `codex-session-data-format.md` §7.7。
- 只有一个回合的序号是小数时，它的条目会成为没有回合的条目，读取器按 §7.2 在第一条的位置补一个回合。这条路径的代码共用，但没有单独写测试。

### 文档

- `codex-session-data-format.md`：
  - §7.1：不是整数的序号；
  - §7.7：祖先投影回退那一行，以及看不出来的情况；
  - §7.8：r2 实测。
- `data-layer-design.md`：schema 14 一段。

## 九、返工 r3

复核报告：`tmp/2026-11-23-codex-integration/cdx-p2-review/review-reader-r2.md` 的 D8，任务：`tasks/cdx-p2-reader-r3.md`。证据在 `$E/r3/`。

### 先写的测试（在 95c04f8 上失败 → 改后通过）

两个测试共用一个辅助函数 `a_turn_placed_by_its_first_item`，按复核的交错顺序造数据。在 live 线程里加两个回合：

- 回合 A：回合行由参数给出，有一条序号 10 的命令和一条序号 14 的输入 `zqxturna`；
- 回合 B：序号 12，有一条序号 13 的输入 `zqxturnb`；
- 投影推到 15。

扫描后要满足：

- 增量索引和新建索引的末两条 `prompt` 行都是 A、B，末条输入都是 B；
- 两个索引逐行相同，事实相同；
- 卡片是 #3 A、#4 B，导出 `<user>` 的末两条是 A、B；
- 两个索引都过 R1 五方（`agree`）；
- 这次扫描整读 1 条。

接着模拟 A 的回合行后来补上：删掉 A 的行，在序号 9 插一行整数的，投影推到 16。再扫一次，要整读 1 条，并且和新建索引逐行相同。

| 测试 | A 的回合行 | 在 95c04f8 上 |
|---|---|---|
| `a_turn_whose_ordinal_is_no_whole_number_takes_its_first_item_s_place_for_every_reader` | 序号 9.5 | 索引的末两条是 `["zqxturnb", "zqxturna"]` |
| `a_turn_missing_from_the_turns_table_takes_its_first_item_s_place_for_every_reader` | 没有这一行 | 同上 |

95c04f8 上的红：`$E/r3/01-red-on-95c04f8.txt`，旧的 34 个通过，新的 2 个失败。改后 36 个全过：`02-green.txt`。

回合行补上那一步也单独验证过。把下面说的记号 `had.placed` 从追加判断里去掉，两个测试都停在「after A's row came」的逐行比较上（`03-without-had-placed.txt`），所以这一步确实在测记号。

### 怎么改的

- **补位不再看这次读了哪些类型**：
  - `HistoryDb::read_view` 的每一段都经新的 `part()` 读。读完回合和条目后调用 `place_missing`：对这段条目里那些找不到回合的回合 id，补一个回合（`HistoryTurn::placed = true`）。
  - 补出的位置是这个回合在本段上限以下序号最小的有效条目，条目是什么类型都算。查询是 `SELECT turn_id, min(rollout_ordinal) … GROUP BY turn_id`，查询计划只读回合索引（`idx_thread_items_by_turn_page`），不碰正文。
  - 开始时间取那一条的 `created_at_ms`，按 `(thread_id, rollout_ordinal)` 的唯一索引查一行。
  - 只在某段读到了找不到回合的条目时才查。真实数据里这样的条目是 0 条，所以冷扫和重扫都不多花时间。
  - 存法不同、读出来是同一个文字的回合 id，按读出来的文字合并，和条目归回合的规则一样。
- **原来的问题**：`turns_of` 用的是这次读到的第一条。阅读器读全部类型，A 落在 10；索引只读可索引类型，跳过了命令，A 落在 14，于是排到 B（12）后面。
- **其他入口**：`turns_of` 自己的补位留着，给不经数据库、直接传条目进来的调用（单元测试）。`place_missing` 改成 `pub`，给分页读的 cdx-p2-search 用（见「三」）。
- **增量**：
  - `HistoryMark` 加 `placed`（`serde(default)`），记自己的部分上次整读时有没有补出的回合。
  - 追加时，记号的 `placed` 为真，或这次读到的条目里有补出的回合，就整条重读。原因：回合行后来补上（或序号被改成整数）时，旧行的阅读键要跟着改，而只读新增条目看不到这个变化。
  - 原来「条目的回合不在表里就整读」的判断保留了。
- **`SCHEMA_VERSION` 14 → 15**：表里缺回合、或回合序号不是整数的数据，整读的结果变了。

### 实测（`$E/r3/`）

- `real-153823/run.txt`，codex-fz：
  - 冷扫 4.6 s，比 r2 的 3.8 s 慢，按 7.8 节的说明是页缓存的差别；补位查询在真实数据上一次都没跑。
  - 无变化重扫 0.03 s。
  - 14652 行，693 个记号。
  - 逐线程五方对账 0 处不符。
- `cases-153834/run.txt`，新克隆 `cdx-p2-reader/r3-cases/` 上依次做 D1–D6，结果与 r2 相同。
- 同一次运行又给第四条线程 `01a20b45…` 加了 D8：
  - 回合 A 的序号是 `next + 0.5`，里面先是 `next + 1` 的命令，然后是 `next + 5` 的输入；
  - 回合 B 的序号是 `next + 3`，输入在 `next + 4`；
  - 这条线程整读，增量与新建索引逐行相同，命中 1 / 1；
  - 索引的末两条输入是 A、B，导出也是 A、B，末条输入是 B；整条的 `prompt` 行和导出的 `<user>` 完全相同。
- `real-cases-153906/run.txt`：改过的克隆做逐线程五方对账，14655 行，0 处不符。
- `make test`（`make-test.txt`）：900 通过（core 575、app 325），0 失败，15 ignored。之后 `place_missing` 从私有改成 `pub`，只改了可见性，所以没有重跑全量，只重跑了历史库的 36 个测试（`04-after-pub.txt`），并编译了 app。
- 克隆和各步的索引都留在原处。审阅目录和 codex-fz 没有改动。

### 没改的、没测的

- Python 比对：这轮没改 Claude 的代码路径（只动了 `codex/history.rs`、`codex/conversation.rs`、`index/codex_history.rs` 和 `db.rs` 的版本号），按任务说明不重跑。
- 补出的回合序号若恰好等于另一个表里回合的序号，两者在索引里按条目序号交错，在阅读器里按回合排。这需要回合序号与条目序号相撞；真实数据里回合序号和条目序号没有一处相同，没处理。
- 只改了回合行而投影没动时，增量看不出来，和其他原位改写一样（§7.7）。

### 文档

- `codex-session-data-format.md`：
  - §7.2：补位的规则和原因；
  - §7.7：记号的 `placed`，以及追加时整读的条件；
  - §7.8：r3 实测。
- `data-layer-design.md`：schema 15 一段。

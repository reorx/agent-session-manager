---
created: 2026-11-24
tags:
  - codex
  - agent-session-manager
  - search
  - index
---

# cdx-p2-search：Codex 的正则扫描与搜索接入（Codex 接入 P2 第二个任务）

## 协调者摘要（cdx-p2-search）

- **结果**：完成。core 新增 `search/codex.rs`，按线程、每页 512 条从历史库读条目做正则扫描，带 Tools 范围时也读工具文字；页与页之间可取消，命中带逻辑地址（回合、条目、段）。`regex::scan_targets` 把两种来源放在一起扫；app 的文本、正则两种模式都会搜到 Codex 行。D9 已修，schema 16。
- **提交**：本总结所在的提交（`git log -1 -- kb/sessions/2026-11-24-cdx-p2-search.md`）。
- **证据**：`$E` = `tmp/2026-11-23-codex-integration/cdx-p2-search/evidence/`：红 `01`–`04`，R4 `06`、`07`，自检 `08`，Claude-only 对比 `09`，`make test` `10`；Python 比对在 `../parity-*`。
- **测试**：`make test` 919 通过（core 590、app 329），0 失败，17 ignored。先写的测试名见「一」。Python 比对的 21 组每组都至少通过一次，失败的几次都是正在写入的会话造成的，冻结副本上单独核过（「九」）。
- **R4**：选档 1 加档 2（按类型过滤，每个 rayon 线程一个只读连接）。热缓存全部低于 500 ms：不带 Tools 218–233 ms，带 Tools 417–471 ms，文本 ≤ 4 ms。第一次读超过 500 ms：不带 Tools 0.78 s、带 Tools 1.0 s，因为按 `item_type` 过滤仍要从磁盘读 603 MB（「四」）。Claude-only 没有变慢：正则 324 → 329 ms，文本各查询差 ≤ 2 ms。
- **自己的决定**：
  - 回合顺序是（序号、补出的在前、回合 ID）；阅读键改用回合位次，记号存回合摘要；
  - 打开失败一次后，这次扫描不再重试；
  - 修了一个漏洞：扫描只改了 Codex 对话行时，表格不重读、搜索不重跑（`CodexScanReport::changed`）。
- **未验证**：界面没有实机走过，详情面板仍是 `Unsupported`（归 cdx-p2-app）；没在正在写的真实 `~/.codex` 上跑；第一次读只量了 `解析器` 一个查询。
- **交给协调者**：见文末，共 6 条。第 1 条要问用户：第一次读超过 500 ms 怎么处理。

## 一、先写的行为测试（红 → 绿）

测试先写，对着设计好的接口编译失败（`$E/01-red-compile.txt`：`search::codex`、`ScanTarget`、`scan_targets`、`Match::at`、`SessionHit::first_at` 都不存在），实现后通过。fixture 用 reader 的 `codex_history`，没有改 `gen_fixtures.py`；需要的变化由测试直接写进副本的历史库。

core `crates/core/tests/codex_search.rs`（11 个，另有 2 个 ignored 的实测）：

| 测试 | 管什么 |
|---|---|
| `a_scan_finds_what_the_index_finds_at_the_same_addresses` | R1。8 个单词查询 × 8 条线程：扫描的命中地址（不含 thinking）与索引里匹配的行逐条相同、顺序相同；FTS 的命中数与第一个命中的 `first_at` 与扫描相同；fork 的前缀命中是祖先的条目 |
| `every_scan_hit_leads_to_the_card_and_part_that_show_it` | R1。10 个查询、带 Tools：每个命中经 `anchors` 找到卡片和段，那段文字有标记；prompt 对上导出的第 n 个 `<user>`，回复对上 `<agent>`，工具对上导出里这个回合的调用计数；fork 的前缀命中在它自己的卡片之前 |
| `both_scripts_escapes_the_same_tool_twice_and_both_sides_of_a_compaction_are_found_and_placed` | R2。中英文、大小写；带 `"` 和 `\` 的文字按 JSON 解码后的样子匹配，转义符本身不算文字；同一回合两次 `cat`，两次调用、两段输出各有地址；压缩前的输入和压缩后的进度在同一个 Codex 回合，分别在卡片 4 和 6 |
| `tool_text_is_searched_with_the_tools_scope_only_command_fields_and_output_each_at_its_part` | R2。不带 Tools 时工具文字不命中；带了，命令（段 0）、字段（`cwd` 段 1、MCP 参数）、输出各在自己的段；标签按工具，过滤后只剩那个标签 |
| `unknown_types_and_damaged_items_are_searched_by_their_readable_text` | 不认识的类型按读得出的文字搜，坏 JSON 按原文搜 |
| `a_scan_finds_what_codex_added_once_its_projection_has_it` | 投影之后的条目要等投影推进到它才搜得到 |
| `a_thread_that_is_not_there_says_why` | 历史库没有这条线程时给 `Unreadable::Gone` |
| `a_scan_of_both_sources_keeps_their_order_and_the_cap` | 两种来源按给定顺序，200 的上限照样生效；Codex 线程的第一个命中带地址，Claude 的没有 |
| `a_superseded_scan_stops_between_the_pages_of_a_thread` | 每页 1 条时在线程中间停下，什么都不发；一页读完时照常完成 |
| `threads_the_history_database_cannot_give_are_skipped_and_counted` | 库被锁或不是数据库时 Codex 线程计入 `unread`，Claude 照常出结果；恢复后 `unread = 0` |
| `asm_search_answers_as_without_codex_threads_in_the_index` | 决定 16：索引里有 Codex 行时，`asm search` / `search-old` 的 7 种调用输出逐字节相同（耗时数字规范化）。变异检查：把 `CLI_PROVIDER` 改成 `None` 后它失败（`$E/04-red-asm-guard-mutation.txt`） |

core `crates/core/tests/codex_history.rs`（D9）：

- `a_turn_placed_at_another_turn_s_ordinal_comes_first_with_its_items_together_for_every_reader`：用复核给的序号，分「回合行序号不是整数」和「没有回合行」两种。追加的索引和新建的索引都是 A 的行在前、B 的行在后，挨在一起。末条输入是 B，卡片 #3、#4，导出、扫描也是 A → B。A 的回合行后来补上（序号 19）时整条重读，结果仍一致。
- `a_turn_row_added_below_where_a_thread_was_read_reads_it_again_in_full`：旧 `next` 之前多出一个回合行时整条重读。
- 两个测试在 HEAD（25aabe0）上都失败（`$E/02-red-d9-on-head.txt`）：
  - D9 那个：索引给出 `l-b-u` 在 `l-a-u` 之前；
  - 第二个：HEAD 是追加（appended 1）。这在 HEAD 上不算错（那时键里是回合序号），但换成位次后必须整条重读。
  - HEAD 上跑时，测试里调扫描的三行先删掉了（HEAD 没有 `search_thread`）。

core 单元测试 `search::codex::tests`：没有 Tools 范围时只读文本类型；过长的字段只在命中的那段截到命中附近。

app `crates/app/src/search.rs`：

- `codex_threads_are_searched_in_both_modes_and_their_hits_carry_the_first_match_s_address`
- `the_codex_tool_labels_pick_codex_calls`
- `codex_threads_a_scan_cannot_read_are_counted_and_the_rest_is_found`

app `crates/app/src/keyboard_tests.rs`：

- 新增 `codex_items_added_after_a_scan_show_up_when_the_search_runs_again`：Codex 往线程里追加一条回复，扫描后文本模式的静默重搜（`refresh_search`）列出它，命中带它的地址；切到正则也列出它。
- 改了 `picking_a_source_runs_the_search_again`：原来断言 `parse` 搜不到 Codex 行，现在两种来源都有命中。选 Codex 只剩 Codex 的命中，选 Claude 只剩 Claude 的。

app 的测试是接线之后写的，所以用变异检查补红（`$E/03-red-app-mutation.txt`）：把 FTS 改回只搜 Claude、正则不扫 Codex、store 的重读改回只看线程行之后，这 5 个测试都失败，其余 13 个通过；改回后全部通过。

新增的 keyboard 测试一开始就失败，揭出一个真漏洞：扫描只追加了 Codex 的对话行、线程行没变时，store 不发最后的 `Loaded`，搜索不重跑，状态栏也写「index up to date」。现在 core 的 `CodexScanReport::changed()` 把整条重读、追加、清空也算作有变化，store 的重读和 `scan_changed_nothing` 都用它。

## 二、core 的扫描（`search/codex.rs`）

扫描放在 `search/`。读库用 `codex::history`，打开库和判断读不了的原因用 `codex::conversation::open_history` / `unavailable`，后两者是从 `read_all` 拆出来的，阅读器和扫描共用。

- **读哪些部分**：`HistoryDb::view_parts(view, ancestors)` 给出视图的各部分：在、而且读得到的祖先段（基点之前），加上自己的段（投影 `next` 之前）。`read_view` 也改成用它，只有一处算法。
- **分页**：每部分用 `HistoryDb::items(thread, ItemFilter { after, below, types }, Some(page))` 一页一页读，`after` 是上一页最后一条的序号，每页是一条独立的短查询。每页之前看一次 `cancelled`。
- **类型**：
  - 不带 Tools：`userMessage`、`agentMessage`、`reasoning`；
  - 只要用户的：只取 `userMessage`；
  - 带 Tools：全部类型。
- **文字与段**：`Item::search_texts()` 由 `Item::texts()` 派生，段号与索引的 `part` 完全相同。

  | 条目 | 角色 | 标签 |
  |---|---|---|
  | `userMessage` | user | 无 |
  | `agentMessage` | assistant | 无 |
  | `reasoning` | assistant | `thinking` |
  | 工具的字段 | tool | `tool_use:<Tool.name>` |
  | 工具的输出 | tool | `tool_result` |
  | 坏条目 | tool | `tool_use:<类型>`（字段 `item_json`） |

  每段最多一个命中。
- **片段**：工具字段给出这个调用的全部字段，只标出命中的那段；过长的非命令字段截到命中附近，与 Claude 的 `render_tool_use` 规则相同。文字段用 `make_snippet`。
- **顺序**：读完一部分，用这部分的回合表加上命中条目的 `place_missing` 补回合，再按（部分、回合位次、条目序号、段）排序。全部命中都计数，只保留前 `keep` 个（app 取 1）。
- **并行与连接**：`Threads` 是一次扫描的连接池。rayon 的工作线程各取一个连接，用完放回，扫描结束一起关掉。
  - 第一次打开失败（库不存在、被锁超过 500 ms、表结构不认得）后，这次扫描的其余 Codex 线程直接计入 `unread`，不再尝试：每次尝试都可能等 500 ms 的锁。
  - 某条线程读到一半出错，只跳过它。
- **混合扫描**：
  - `ScanTarget::{Transcript, Codex { session_id, view, updated_at }}`，用 `scan_targets(query, targets, codex: Option<&CodexSearch>, …)` 扫。
  - 32 个一批，保持给定的顺序，200 的上限不变。
  - `scan_sessions` 保留，是只扫 transcript 的包装。
  - `SessionScan` 多了 `unread`。
  - Codex 的 `FileMatches` 里 `encoded_dir` 为空，`path` 是历史库，`mtime_ms` 取行的更新时间。
- **FTS**：`SessionHit::first_at`。`count_per_session` 多选了 `address, turn_id, item_id, part` 这几个裸列，它们和 `min(byte_offset)` 来自同一行。`db.rs::message_at` 由 `messages()` 和 FTS 共用。

## 三、app 的接线

- `Searcher::spawn(db, codex: CodexDir)`，`main.rs` 传 `paths.codex`。
- 文本模式 `provider: None`，`RowHit::at` 取自 `first_at`。
- 正则模式把每个目标转成 `ScanTarget`：
  - Claude 行有记录文件的，扫记录文件；
  - Codex 行有 `history` 的（`SearchTarget::history`，由 `table.rs::search_targets` 从 `SessionRow.codex` 的 `history_view()` 填），扫历史库；
  - 其余的（History 行、被删的线程、读 rollout 的行）不扫。
- `SearchSummary::unread` 大于 0 时，状态栏加一句 `· N Codex threads not readable now`。
- `LABELS` 从 8 个扩到 11 个，见「六」的标签对照。
- `real_index_timings` 多了两个变量：`ASM_BENCH_SOURCE=claude|codex` 只测一种来源，`ASM_BENCH_CODEX` 给 Codex 家目录。

## 四、R4：测量与选档

测法如下：

- **数据**：`cdx-p2-search/codex-fz` 是 `cdx-p1-verify/codex-fz/` 的 APFS 克隆，693 条线程有对话。历史库 723 MB，条目 JSON 486 MB，其中 `commandExecution` 452 MB。
- **索引**：由冻结的 Claude 副本加 codex-fz 建成（`idx/index-mine-162403.sqlite`，Codex 消息行 14652 条）。
- **测试程序**：`real_codex_scan_timings`（release，`codex_search.rs`），按 app 的方式扫：从新到旧，留第一个命中，最多 200 个会话，前后文 120 字。
- **档位**：档 1 是一个连接、一条线程；档 2 是默认的 rayon 池，每个工作线程一个连接。
- **磁盘实读**：用 `proc_pid_rusage` 的 `ri_diskio_bytesread`。
- **第一次读**：每次读一个新的 APFS 克隆。系统按文件缓存页，克隆的页不在缓存里；实测热缓存时读 0 MB，克隆时读 600 MB 以上，可以印证。
- **样本**：热缓存每个查询跑 4 次，去掉第 1 次热身后取中位数；第一次读跑 3 次取中位数。
- **清理**：第一次读用的克隆（`cold/`）、两棵导出源码树的构建目录（`target-head/`、`target-e0261be/`）测完已删；脚本 `r4-cold.sh` 留着，可以重跑。`codex-fz/`、`idx/` 留作证据。

热缓存（`$E/06-r4-warm.txt`，中位数，单位 ms，格式为「首个结果 / 全部结束」）：

| 查询 | 文本 | 正则 档 1 | 正则 档 2 | Tools 档 1 | Tools 档 2 |
|---|---|---|---|---|---|
| `解析器`（6 / 196 个会话） | 0.1 | 129 / 191 | 155 / 231 | 74 / 1324 | 29 / 417 |
| `session table`（1 / 15） | 3.9 | 99 / 194 | 117 / 233 | 77 / 1360 | 30 / 471 |
| `cargo test`（6 / 42） | 0.4 | 111 / 193 | 126 / 232 | 79 / 1490 | 30 / 432 |
| `zqxnothing`（0） | 0.1 | – / 187 | – / 218 | – / 1368 | – / 459 |

第一次读（`$E/07-r4-cold-zh.txt`，`解析器`，3 次中位数，括号里是磁盘实读）：

| 模式 | 档 1 | 档 2 |
|---|---|---|
| 文本 | 13 ms（2.2 MB） | – |
| 正则，不带 Tools | 1715 / 2538 ms（610 MB） | 507 / 784 ms（603 MB） |
| 正则，带 Tools | 244 / 3867 ms（720 MB） | 60 / 1009 ms（720 MB） |

取消：带 Tools 的扫描开始 100 ms 后被取代，4–11 ms 内返回（`cancelled = true`）。

**按 `item_type` 过滤实际读了多少**（档 1 要量的数）：

- 不带 Tools 时，第一次读从磁盘读了 603–610 MB，占全库的 84%。三种文本条目的 JSON 只有 9.1 MB。
- 用 sqlite3 的 `.stats` 在新克隆上做一次全表按类型过滤：SQLite 自己读了 91,493 页（375 MB，全库 176,553 页）。
- 原因是 `item_type` 列存在 `item_json` 之后。要读到它，SQLite 得顺着大条目的溢出页链走：库是 `auto_vacuum = 2`，链连续时可以靠指针图跳过，但这里多数链不连续，只能一页页读。系统预读再把 375 MB 放大到 600 MB。
- 历史库里按类型的索引只有 `userMessage` 的部分索引，`agentMessage` 和 `reasoning` 没有。
- 所以档 1 省下的是解析和匹配（热缓存下不带 Tools 是带 Tools 的一半时间），省不下读盘。

**选档**：档 1 加档 2，app 就是这样跑的。理由：

- 热缓存下三种模式都低于 500 ms，带 Tools 是 417–471 ms。
- 第一次读时，档 2 比档 1 快 3–4 倍。
- 热缓存下不带 Tools，档 2 比档 1 慢约 40 ms。原因是 32 个一批同步等待，最慢的线程决定这一批的时间。但第一次读时档 2 快得多，所以不分情况，统一用档 2。

**带 Tools 的实际耗时**：

- 热缓存 417–471 ms，第一次读 1.0 s。
- 首个结果在热缓存 29–30 ms、第一次读 60 ms 就上屏。

**两种来源混排**（debug 构建，`$E/09-both-sources-mine-debug.txt`，仅供参考）：Claude 的 3686 个会话加 Codex 的 693 条线程，`worktree` 正则 404–472 ms，带 Tools 643–797 ms。

## 五、Claude-only 前后对比

做法如下：

- e0261be 用 `git archive` 导出到 `cdx-p2-search/base-e0261be`，用自己的 `CARGO_TARGET_DIR`（`target-e0261be`）构建，用自己的 `asm` 建索引（`idx/index-e0261be-163254.sqlite`），数据与本版相同：冻结的 Claude 加 codex-fz。
- 两边都跑 app 的 `real_index_timings`（debug，每项 5 次）。
- e0261be 用全部目标、FTS 只搜 Claude（它当时就是这样）；本版用 `ASM_BENCH_SOURCE=claude`，只给 Claude 的目标。

结果（`$E/09-claude-only-*.txt`，中位数，单位 ms）：

| 查询 | e0261be | 本版 |
|---|---|---|
| `session table` | 10.7 | 9.8 |
| `搜索` | 48.3 | 49.7 |
| `ab` | 36.2 | 38.1 |
| `罕见` | 46.0 | 46.0 |
| `的` | 35.0 | 35.8 |
| `worktree` 正则 | 324 | 329 |
| `worktree` 正则带 Tools | 341 | 340 |

正则第一轮的中位数是 316 vs 349。所以又交替跑了两轮（`09-claude-only-regex-alternating.txt`），合起来 e0261be 13 次、本版 15 次，表里是合并后的中位数，单轮之间的波动有 ±10%。结论是没有变慢。

## 六、给后续任务的接口

**搜索事件里 Codex 命中带什么**：

- `SearchEvent::Hits` 里的 `RowHit` 有 `count`、`label`、`snippet`、`ranges`，另加 `at: Option<ItemAddress>`：第一个命中的逻辑地址 `{ turn_id, item_id, part }`。Claude 的命中是 `None`。两种模式都填。
- `at` 指的命中，就是读取器用同一个 `Matcher` 标出的第一个命中（R1 测试逐条比过）。
- `SearchSummary::unread` 是这次正则扫描读不了的 Codex 线程数。
- core 一层：`Match::at`、`SessionHit::first_at`（`MessageAt`）、`SessionScan::unread`，以及 `search::codex::search_thread(dir, view, query, opts)`，它给出一条线程的全部命中，按阅读顺序排。

**cdx-p2-app 怎么从命中跳到回合、条目、段**：

1. 对 `SessionRow.codex` 的 `history_view()` 调 core `codex::conversation::read_conversation(dir, &view, Some(&matcher))`，得到卡片和 `Conversation::codex`。
2. 在 `codex.anchors` 里按 `item_id`（加上 `turn_id`）找到 `ItemAnchor`，它的 `place: Option<HitPlace { item, part }>` 中：
   - `item` 是卡片下标；
   - `part` 是 `Part::Prompt` / `Reply` / `Step(i)` / `Summary`。
3. 落到工具步骤（`StepKind::Tool(call)`）时，用 `ItemAddress::part` 选具体那段：
   - 小于 `call.input.len()` 时是第 `part` 行输入（与 `Tool::fields` 同序）；
   - 否则是 `call.result.output`。
4. 卡片里的标记由读取器的 matcher 打上，命中导航可以和 Claude 一样，沿卡片里的标记走；`RowHit::at` 用来核对，或者直接定位到第一个命中。
5. 前提：app 的 `model.rs` 现在还把 `Reader::CodexHistory` 当作 `Unsupported`，要由 cdx-p2-app 接上。

**工具标签对照**（`Item::search_texts`，app 的 `LABELS`）：

| 来源 | 标签 |
|---|---|
| Claude | `tool_use:Bash` / `Read` / `Edit` / `Write` / `Grep`（按工具名） |
| Codex `commandExecution` | `tool_use:commandExecution` |
| Codex `fileChange` | `tool_use:fileChange` |
| Codex `webSearch` | `tool_use:webSearch` |
| Codex `mcpToolCall` | `tool_use:<MCP 的 tool 名>`，只有 `tool_use` 能一起选中 |
| Codex `collabAgentToolCall` / `subAgentActivity` / `plan` / `imageView` / `sleep` / 不认识的类型 | `tool_use:<条目类型>`（不在固定列表里，`tool_use` 能选中） |
| 坏条目（JSON 不是对象） | `tool_use:<item_type>`，原文是 `item_json` 字段 |
| 两边的推理 | `thinking` |
| 两边的工具输出 | `tool_result` |

## 七、D9：回合的并列顺序

- **规则**：一部分的回合按（序号、补出的在前、回合 ID）排，即 `HistoryTurn::order` / `history::sort_turns`。补出的在前，是因为它从第一条条目处就开始了，而那条条目的序号就是这个序号。
  - `turns()` 读出后按它排；
  - `place_missing` 补完按它排；
  - `conversation::turns_of` 去掉了「按第一条条目」的次级排序，也按它排；
  - 扫描的回合位次也取自它。
- **阅读键**：`reading_key(part, turn_rank, ordinal)`，中段从回合序号换成回合在这一部分里的位次。
  - 原因：两个回合同序号时，按序号拼出的键会让两边的条目交错，这正是复核的 D9。
  - 位次也是 28 位，超出时共用最后一位。
- **增量**：`append` 用这次读到的、`next` 之前的回合算位次。旧 `next` 之前的回合必须与上次读时相同，否则旧行的位次已经变了。记号多存 `turns`：自己在 `next` 之前的回合，按顺序取（ID、序号、是否补出）的 FNV-1a 摘要。旧记号没有它（`serde(default)` 为 `None`），下次就整条重读。新回合都从旧 `next` 起，排在旧回合之后，位次不影响旧行。
- **schema**：提到 16，`db.rs` 有注释，`data-layer-design.md` 记了一段。
- **代价**：在 Codex 的真实库上（唯一索引在 `(thread_id, rollout_ordinal)`），只有补出的回合会与别的回合并列，所以这条规则几乎只在补出回合时起作用；补出回合本来就走整条重读（`placed`）。

## 八、自检：扫描与索引找到的会话

在 codex-fz 和冻结的 Claude 副本上跑 5 个单词查询（`real_scan_and_index_find_the_same_sessions`，`$E/08-selfcheck*.txt`）。`Compiling` 只出现在工具输出里。

**Codex**（不带 Tools，扫描对 FTS）：5 个查询的会话集合和每个会话的命中数完全相同，没有只在 thinking 里命中的会话，0 条读不了。

| 查询 | 会话 | 命中 |
|---|---|---|
| `解析器` | 6 | 6 |
| `搜索` | 30 | 83 |
| `parser` | 4 | 4 |
| `worktree` | 44 | 110 |
| `Compiling` | 0 | 0 |

`Compiling` 不带 Tools 时 0 命中，带 Tools 后 110 个会话、381 个命中（追加在 `08-selfcheck-compiling.txt` 末尾），说明工具输出只在 Tools 范围里搜。

**Claude**（不带 Tools，扫描对 FTS）：

| 查询 | 索引：会话 / 命中 | 扫描：会话 / 命中 |
|---|---|---|
| `解析器` | 49 / 82 | 57 / 105 |
| `搜索` | 157 / 341 | 171 / 421 |
| `parser` | 80 / 109 | 114 / 160 |
| `worktree` | 527 / 1277 | 713 / 1682 |
| `Compiling` | 10 / 10 | 17 / 18 |

- 没有只在索引里命中的会话。
- 只在扫描里命中的，抽样逐条看过（`why-scan-only.py`），原因只有两类：
  - `isMeta` 的用户记录，例如 skill 被调用时注入的正文；
  - thinking。
- 这两类索引的文本模式都不收（`m.is_meta = 0`、FTS 不含 thinking），正则扫描按 Python 脚本的口径全读。这是 M3 起就有的既有差异，与本任务无关。

## 九、Python 比对与全量测试

- **第一轮**（`../parity-20261124-163515/`）：19 通过、2 失败。
  - 失败的是 `list-code-30d` 和 `search-regex`。差异只在另一个项目里两个正在写入的会话的 `updated` 时间：16:34 对 16:36、16:39 对 16:40，正文相同。这属于 AGENTS.md 说的「比对期间有 session 正在写入」。
  - `ASM_CODEX_DIR` 指向 codex-fz 克隆，所以这一轮同时证明：索引里有 Codex 行时，旧命令的输出也不变。
- **第二轮**（`../parity-20261124-164126/`）：20 通过、1 失败。
  - 第一轮失败的 `search-regex` 这次通过。
  - `list-code-30d` 又失败了，这次是本会话自己的记录文件在两次读取之间从 5.6M 涨到 5.7M。
- **冻结副本上单独核**：两轮都因为活跃会话失败的 `list-code-30d`，在冻结的 Claude 副本上单独比了一次（`../parity-frozen/`：Python 用指向副本的 `HOME`，`asm` 用 `ASM_CLAUDE_DIR`），4498 行逐字一致。
- **结论**：21 组每组都至少通过一次，差异只来自比对期间正在写入的会话。
- **`make test`**（最终版本跑一次，`$E/10-make-test.txt`）：919 通过（core 590、app 329），0 失败，17 ignored。

## 交给协调者

1. **R4 第一次读超过 500 ms，要问用户怎么处理。** 档 1 加档 2 在热缓存下达标，第一次读时不带 Tools 0.78 s、带 Tools 1.0 s。按类型过滤省不下读盘，原因见「四」。两个可选做法，都没做：
   - **A（不带 Tools，代价小，我推荐先做）**：不带 Tools 时，Codex 的正则不读历史库，改读索引里这条线程的 `messages` 行。这些行就是 prompt、回复和 thinking，地址和顺序已由 R1 测试证明与扫描一致。投影 `next` 之后还没进索引的条目，再从历史库按序号补读，这一段很短，走 `(thread_id, rollout_ordinal)` 索引。预计第一次读和热缓存都在几十毫秒，索引不变大。它改的是 `conversation-search.md` 写的「正则从历史库读」，所以没有自己定。
   - **B（带 Tools，即档 3）**：把工具文字存进索引旁文件，第一次读也能到 500 ms 以内，代价是索引明显变大（工具 JSON 有 452 MB，去掉 JSON 外壳后多少要再量）。
2. **漏洞已修，供复核留意**：扫描只改了 Codex 对话行时，表格不重读、搜索不重跑，状态栏写「index up to date」。这个漏洞 cdx-p2-reader 起就有，接上搜索后才看得出来。现在用 `CodexScanReport::changed()` 判断。
3. **界面上的过渡状态**：现在 Codex 行能出现在搜索结果里，但选中后详情面板仍是 `Unsupported`，命中导航也没有，要等 cdx-p2-app。状态栏的消息数仍只数 Claude（`store.rs` 的注释写着由 cdx-p2-app 改）。
4. **根 `AGENTS.md` 要更新**：
   - 「当前状态」里写 P2 的搜索已接上，正则按页扫历史库，schema 16；
   - 「结构」里 `search/` 加上 `codex.rs`；
   - 「各功能要先知道的事」里关于搜索的说法。
5. **`kb/docs/product-prd.md`**：搜索功能的描述（标签列表、Codex 也被搜索）和状态表。`kb/plans/2026-11-23-codex-integration/conversation-search.md` 的「量正则搜索并定方案」可以勾上，选档结果写在本文「四」。
6. **`kb/known-issues.md` 候选**：Codex 的正则搜索第一次读要 0.8–1.0 s（历史库的页不在系统缓存里时）。是否记入由你定，它和第 1 条是同一件事。

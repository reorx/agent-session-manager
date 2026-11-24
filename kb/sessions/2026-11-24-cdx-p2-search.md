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

- **结果**：完成，含返工 r1（「十」）和 r2（「十一」）。core `search/codex.rs` 做 Codex 正则扫描，命中带逻辑地址，页间可取消。不带 Tools 时读本索引里这条线程的 `messages` 行，索引之后的条目从历史库补读；行与历史库对不上、或查索引出错，就整条读历史库（决定 19）。带 Tools 按页读历史库。app 的文本、正则两种模式都搜到 Codex 行。D9 已修，schema 16（r1、r2 没改 schema）。
- **Claude 卡片的行为变化（「十」10.2、「十一」11.3 单列）**：卡片按整段原文的匹配选窗口。跨截断处的命中整段显示并标出；放得进窗口的长命中少留前文，也整段显示；比窗口长的从窗口开头标起；只有空匹配的标一个字符。Claude 的导出、`asm` 输出、Matches 列不变：r1、r2 各比一次，138 条命令两版逐字节相同；r1 时 Python 比对在冻结副本上 21 组一轮全过。
- **r2**：S6（投影序号 `i64::MIN` 时 panic）、S7（查索引出错把健康线程计为读不了）、S5（放得进窗口的匹配被截尾）都修了，各有在 76fd6bf 上失败的测试。
- **提交**：本总结所在的提交（`git log -1 -- kb/sessions/2026-11-24-cdx-p2-search.md`）。
- **证据**：`$E` = `tmp/2026-11-23-codex-integration/cdx-p2-search/evidence/`，第一轮 `01`–`10`，r1 `11`–`21`，r2 `22`–`26`。Python 比对在 `../parity-*`，r1 的在 `../parity-r1-*`。
- **测试**：`make test` 937 通过（core 608、app 329），0 失败，17 ignored。r1、r2 新增和改过的测试见 10.5、11.4；r1、r2 共 9 处变异各有测试抓到。
- **R4（r1 后，`codex-fz`）**：
  - 不带 Tools：热缓存 43–46 ms，第一次读 96–119 ms，磁盘实读约 52 MB。第一轮是 218–233 ms、0.78 s。
  - 带 Tools：热缓存 385–422 ms，第一次读 1.04 s，按决定 19 留到 P4。
  - 文本 ≤ 3.3 ms。Claude-only 索引上前后没有可测的变化。
- **未验证**：界面没有实机走过（详情面板归 cdx-p2-app）；没在正在写的真实 `~/.codex` 上跑；「首个结果」是批次回调，上屏时间没量。
- **交给协调者**：见文末，共 6 条，都不用问用户。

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

## 十、返工 r1

审阅报告是 `../cdx-p2-review/review-search.md`：S1 阻断，S2–S4 是建议。用户对上一轮「交给协调者」第 1 条选了做法 A（brief 决定 19）。r1 的证据是 `$E/11`–`21`。

### 10.1 决定 19：不带 Tools 的正则读索引的行

- **入口**：`CodexSearch::with_index(path)`。app 的搜索线程用 `CodexSearch::new(codex).with_index(db_path)`。连接池里每一组是历史库加索引（`Db::open_read_only`），索引打不开时这组只有历史库，不带 Tools 的线程也读历史库。
- **怎么读**（`search::codex::search_rows`）：
  1. `index::codex_history::current_rows` 在索引的一个读事务里取记号和这条线程的 `messages` 行（fork 含前缀），再到历史库核对这些行是否仍是「现在读历史库会得到的」。要满足的条件有：记号的视图与请求相同；没有补出的回合；fork 的祖先部分没变（`check_prefix`）。在记号的 `next`（since）之前，自己的条目数、有没有条目改过（`updated_at_ordinal >= since`）、回合摘要，都要与记号相同。
  2. Codex 投影的 `next` 不能小于 since，否则说明投影退回去了，行里有读历史库看不到的条目。
  3. 在行上匹配。`kind` 定角色和标签：prompt 是 user；reply 是 assistant；thinking 是 assistant，标签 `thinking`。`ts = 0` 当作没有时间。
  4. 从历史库按序号分页补读 since 到投影 `next` 之间、本范围类型的条目，命中排在行之后。补读到旧回合的迟到条目时，它的位置在行中间，所以整条改读历史库。
  5. 任何一条不成立，或索引里没有这条线程，就整条线程读历史库（`scan_view`），结果相同，只是慢。
- **为什么这样核对**：行是上次索引扫描时的样子。索引的增量扫描本来就靠记号里的这几个量判断要不要重读（`items`、`turns`、`next`、更新序号、fork 的 `PartState`），这里复用同一组判断，没有另立规则。
- **真实数据**：
  - `codex-fz` 的 693 条线程全部走了索引行。这是临时加打点数出来的（`$E/14-r1-real-fallbacks.txt`），打点已删。
  - 7 个查询（`解析器`、`搜索`、`parser`、`worktree`、`Compiling`、`^`、`e`）逐线程比对索引行和读历史库的结果，0 处不同（`$E/13-r1-real-rows-vs-history.txt`）。这项比对已加进自检测试 `real_scan_and_index_find_the_same_sessions`。
- **改的文件**：
  - `search/codex.rs`：`Conn`、`search_rows`、`offer_row`；
  - `index/codex_history.rs`：`current_rows`，模块改为 `pub(crate)`；
  - `codex/history.rs`：`count` 改为 `pub(crate)`；
  - app 的 `search.rs`。
- **Codex 的空文字不再搜**，和 Claude 一样。这只影响能匹配空串的正则（如 `^`）在 Codex 线程上的计数。Codex 的搜索还没发布。

### 10.2 S1：截断处的命中（Claude 卡片的行为变化，单列）

规则在 core 的 `Marked::new`，Claude 和 Codex 的卡片共用：

- 先在**整段原文**上找第一个匹配：取第一个非空匹配，没有非空的就取第一个空匹配。它没有完整落在开头的窗口里时，窗口从它前 200 字开始。「没有完整落在」指它在截断之后，或者跨过截断处。
- 标记是整段原文上的全部非空匹配，裁到窗口里。跨过窗口边的匹配标出窗口里那部分；比窗口还长的从开头标到窗口末尾。
- 整段只有空匹配（`^`、`$`、`x*`）时，标出第一个空匹配处的一个字符；空匹配在文末时标前一个字符。
- 空的文字不标。扫描也不搜空的文字，所以扫描数到的每段文字，卡片上都有标记。

**Claude 卡片的行为变化。** 下面几处问题 Claude 原来也有，这次一起改了：

| 情况 | 原来（ef0c056，与 1.0 相同） | 现在 |
|---|---|---|
| 命中跨过截断处，如工具输出第 2992–3009 字的短语，截在 3000 字 | 窗口不动，命中被截掉一半，没有标记 | 窗口移到命中前 200 字，命中整段显示并标出 |
| 命中比窗口还长 | 没有标记 | 从开头标到窗口末尾 |
| 正则只能空匹配（`^`） | 没有标记 | 标一个字符 |
| 标记怎么算 | 在截断后的文字上重新匹配，截断处可能凑出原文没有的匹配（如 `foo$`） | 在整段原文上匹配，再裁到窗口 |

下面这些没变，各有证据：

- **Claude 的导出和 `asm` 输出**：用 ef0c056 和本版的 `asm`，在冻结的 Claude 副本上跑同样的 138 条命令（`claude-diff-r1.py`）。stdout、stderr、退出码都逐字节相同（`$E/19-r1-claude-asm-diff.txt`）。卡片不在导出里。这 138 条包括：
  - 30 个会话，各跑 `transcript`、`--outline`、`--grep` 和 `session-old`；
  - 6 个模式的 `search-old`，文本和 `--index` 各一次；
  - 3 组 `search`，文本和 `--json` 各一次。
- **Matches 列**：扫描的计数没有动。
  - 守护测试 `a_tool_output_across_the_cut_is_counted_once_and_exported_as_before` 在 ef0c056 和本版都通过。
  - 在只有 Claude 数据的索引上，两版 app 搜索的 7 组查询命中数相同（`$E/16-*`）。
- **Python 比对**：
  - 真实 `~/.claude`：16 组通过，5 组失败（`../parity-r1-20261124-174013/`）。差异全在比对期间正在写入的会话，它们的更新时间在 17:41–17:43。
  - 冻结副本：21 组一轮全部通过（`../parity-r1-frozen21-175127/`，`parity-frozen-r1.sh`）。Python 读指向副本的 `HOME`，`asm` 读 `ASM_CLAUDE_DIR`。
  - 上一轮被指出「并非同一轮 21 组全绿」，这次补上了。

### 10.3 S2–S4

- **S2 做了**：`Ranked` 收集器对每个命中计数，但只给排进前 `keep` 名的命中做片段（工具字段或正文片段），其余只留位置。交互路径的 `keep` 是 1。单元测试是 `search::codex::tests::only_the_first_matches_by_place_are_built`。峰值内存没量。
- **S3 做了**：请求发出后已从历史库消失的线程（`Unreadable::Gone`），批量扫描现在计入 `unread`，不再当成零命中。测试是 `a_thread_codex_lost_after_the_request_is_counted_unread`。
- **S4 做了**：
  - `SessionScan::codex_connections` 记这次扫描开了几组连接。池只在借不到时才开新的，所以这个数就是同时借出的峰值。
  - 本机 10 核，rayon 默认池 10 个线程：档 1 是 1 组，档 2 是 10 组。R4 输出里打印成 `conns N`。
  - 测量的文档注释和数据格式 §8.3 都写明：「首个结果」是扫描交出第一批的回调时刻。之后的 app 事件通道和一帧绘制没有量；上屏时间要在 app 里打点，没做。

### 10.4 R4 新表

条件：`codex-fz`，693 条线程，release，取中位数。

| 模式 | 热缓存：首个 / 全部 | 第一次读：首个 / 全部（磁盘实读） |
|---|---|---|
| 文本 | 0.1–3.3 ms | 没重量（第一轮 13 ms） |
| 正则不带 Tools，读索引行，档 2（新） | 18–27 / 43–46 ms | 44–56 / 101–105 ms（51–53 MB） |
| 正则不带 Tools，读索引行，档 1 | 14–23 / 39–41 ms | 166–222 / 386–391 ms |
| 正则不带 Tools，读历史库，档 2（第一轮） | 116–155 / 218–233 ms | 0.51 s / 0.78 s（603 MB） |
| 正则带 Tools，档 2（没变） | 30–31 / 385–422 ms | 67 ms / 1.04 s（720 MB） |
| 正则带 Tools，档 1 | 73–80 / 1278–1398 ms | 233 ms / 3.75 s |

- **热缓存**：4 个查询（`解析器`、`session table`、`cargo test`、`zqxnothing`）各跑 3 次（去掉第 0 次），表里是各查询中位数的范围（`$E/11-r1-r4-warm.txt`，汇总在 `$E/21-r1-r4-medians.txt`）。
- **第一次读**：每次都读索引和历史库的新 APFS 克隆（`r4-cold-r1.sh`）。读索引行的量了 3 个查询（`解析器`、`cargo test`、`zqxnothing`），各 3 次，9 次全部落在 96–119 ms。带 Tools 只量了 `解析器`（`$E/12-r1-r4-cold-*.txt`）。
- **取消**：带 Tools 的扫描被取代后 3.4–6.4 ms 返回。
- 带 Tools 第一次读 1.04 s，超过 500 ms。按决定 19 记入 known-issues，留到 P4（交给协调者第 1 条）。

**Claude-only 前后对比。** 两版的 `asm` 各在冻结 Claude 副本上建一份只有 Claude 的索引（`ASM_CODEX_DIR` 指向不存在的目录）：3686 个会话，57495 条消息，大小都是 343.9M（`$E/15`）。然后用 app 的 `real_index_timings`（debug 构建，和 app 相同）两版交替跑，每项 5 次（`$E/16-*`）。

| 查询 | 本期前（e0261be） | 本期 |
|---|---|---|
| `session table` | 9.1 ms | 9.2 ms |
| `搜索` | 45.3 ms | 43.5 ms |
| `ab` | 35.5 ms | 32.5 ms |
| `罕见` | 43.8 ms | 41.8 ms |
| `的` | 32.2 ms | 30.5 ms |
| 正则 `worktree` | 297 ms（第一组 316） | 309 ms（第一组 319） |
| 正则 `worktree`，带 Tools | 325 ms（第一组 337） | 328 ms（第一组 394） |

- 第一组是 3 轮，每项 14 次。之后又只跑正则，交替 4 轮，本版先跑，每项 20 次。表里正则两行的主数字取第二组。
- 第一组带 Tools 的 394 ms 来自本版的几次离群值（444、520、533 ms）。第二组同样交替跑，结果是 328 对 325 ms。两版的命中数在每个查询上都相同。

### 10.5 测试（先写，红 → 绿）

| 测试 | 管什么 | 在 ef0c056 上 |
|---|---|---|
| `conversation.rs` `a_hit_across_the_cut_moves_the_cut_and_is_shown_whole` | 正文里跨截断处的短语：窗口移动，整段标出 | 失败（没有标记） |
| `conversation.rs` `a_match_longer_than_the_window_is_marked_as_far_as_it_is_shown` | 比窗口长的匹配标到窗口末尾 | 失败 |
| `conversation.rs` `a_text_matched_only_with_empty_matches_is_marked_at_the_first_of_them` | `^`、`$`、`q*` 只有空匹配时标一个字符；`$` 在文末时标最后一个字符，长文字的窗口随之移到末尾；`x*` 有非空匹配时只标那一段；空文字不标 | 失败 |
| `conversation.rs` `a_tool_output_phrase_across_the_cut_is_on_the_card_whole_and_marked` | S1 的最小例：Claude Bash 输出第 2992–3009 字的短语，在卡片上整段标出 | 失败 |
| `conversation.rs` `a_tool_output_across_the_cut_is_counted_once_and_exported_as_before` | 守护：扫描数到一次，片段含整句，导出与原来相同 | 通过（应当通过） |
| `codex_search.rs` `a_phrase_across_a_card_s_cut_is_found_and_shown_whole_and_marked` | Codex 命令输出里跨截断处的短语：扫描给的地址（t9 / cmd-big / 段 2）在卡片上整段标出 | 失败 |
| `codex_search.rs` `long_and_empty_matches_are_counted_where_a_card_marks_them` | `(?s)^.{3100}`、`^`、`$`：扫描数到的每段文字卡片上都有标记，只有图片的输入不数 | 失败 |
| `codex_search.rs` `a_thread_codex_lost_after_the_request_is_counted_unread` | S3 | 失败 |
| `codex_search.rs` `without_the_tools_scope_a_thread_is_searched_in_the_index_rows_as_in_the_history_database` | 11 个查询 × 4 个范围 × 8 条线程：索引行与读历史库的命中（地址、片段、时间、顺序）相同；整次扫描发出的批次相同 | 编译不过（没有 `with_index`） |
| `codex_search.rs` `without_the_tools_scope_the_index_rows_are_searched_not_the_items` | 证明读的是行：历史库里被原地改写的条目，仍按索引里的样子命中；带 Tools 读历史库 | 编译不过 |
| `codex_search.rs` `items_codex_added_after_the_index_read_are_read_from_the_history_database` | 索引落后时尾部补读，排在行之后。迟到条目、旧条目改动、多出回合行、条目消失，这四种改读历史库。迟到条目排在它的回合的位置 | 编译不过 |
| `codex_search.rs` `a_thread_the_index_lacks_is_read_from_the_history_database_and_one_codex_lost_is_unread` | 索引里没有这条线程就读历史库；历史库里也没有了就计入 `unread` | 编译不过 |
| `codex_search.rs` `a_fork_whose_ancestor_changed_before_its_base_is_read_from_the_history_database` | fork 前缀：祖先在基点之前的条目被改写，fork 改读历史库 | 编译不过 |
| `codex_search.rs` `a_projection_behind_the_index_is_read_from_the_history_database` | 投影退到索引读到的序号之前 | 编译不过 |
| `search::codex::tests::only_the_first_matches_by_place_are_built` | S2 | 新类型，ef0c056 上没有 |

- **在 ef0c056 上跑的方法**：把 ef0c056 用 `git archive` 导出，放进新的测试文件，用单独的 `CARGO_TARGET_DIR` 构建。
  - `$E/17-r1-red-on-ef0c056.txt`：`codex_search` 的 S1、S3 共 3 个失败，其余 11 个通过。跑之前去掉了决定 19 那一段，那一段在 ef0c056 上编译不过。
  - `$E/17-r1-red-on-ef0c056-conversation.txt`：4 个失败，守护测试通过。
  - `$E/17-r1-red-d19-compile-on-ef0c056.txt`：编译错误。
- **变异检查**（`mutate-r1.py`，`$E/18-r1-mutations.txt`）：每次只放松一条规则，跑 `codex_search`，跑完还原。7 处变异各至少让一个测试失败：
  - 不用索引；
  - 不查 fork 前缀；
  - 不查条目数；
  - 不查回合摘要；
  - 不查改过的条目；
  - 不认迟到条目；
  - 不认投影退回。
- **说明**：第一次跑变异检查时，「不查 fork 前缀」「不认投影退回」两处没有任何测试失败。表里最后两个 Codex 测试是这时补的，补完再跑，7 处都能抓到。这两个测试写在实现之后，它们的红只有变异检查这一个证据。

### 10.6 文档与清理

- **文档**：
  - `kb/docs/codex-session-data-format.md`：§8.2 写两条路、核对条件、卡片标记、读不了的计数；§8.3 换新表。
  - `kb/docs/app-architecture.md`：「两种来源」「新搜索取代旧搜索」两节。
  - `kb/docs/data-layer-design.md`：Codex 的消息行也是正则扫描的数据源。
  - `kb/docs/product-prd.md`：「搜索命中」一条。这是功能描述，不是状态表。
- **规格** `conversation-search.md`：按实现改写了「接到现有入口」第 3 条和「正则搜索的速度」两处正文，勾选没动。
- **清理**：按字面路径删掉了这次建的冷读克隆 `cold-r1/`、两个导出树的 target、`red-ef0c056/`、Claude-only 索引，以及 r1 比对目录里的索引。冻结副本没动。

## 十一、返工 r2

复核报告是 `../cdx-p2-review/review-search-r1.md`，复现材料在同目录 `search-r1/`。S1–S4 与决定 19 的路径复核通过。S6 阻断；S5、S7 由协调者降为建议。三项都做了，代价都小。r2 的证据是 `$E/22`–`26`。

### 11.1 S6：投影序号取极值时不 panic（决定 18）

- **原因**：补读尾部时，排他下界写成了 `current.since - 1`。记号的 since 是 `i64::MIN` 时：
  - debug 构建溢出 panic，panic 从 rayon 的线程扫描里冒出，整次扫描中断；
  - release 构建回绕成 `i64::MAX`，尾部一条都读不到，但行照样用。
- **改法**：用 `checked_sub(1)`。since 是最小值时下界为「没有」，从头读；since 之前本来就没有条目可排除，所以语义不变。没选「无效水位交回历史库」：`i64::MIN` 是合法整数，历史库路径对它也给出结果（复核实测 `Ok(0)`），两条路结果相同，不需要特殊情况。
- **测试** `a_projection_at_an_extreme_ordinal_neither_stops_the_scan_nor_hides_the_next_thread`：把 live 线程的投影设为 `i64::MIN`、`i64::MAX`，再建索引。
  - 4 个不带 Tools 的范围下，结果与读历史库相同；
  - 同一批的 main 线程照常找到，整批结果与不带索引的扫描相同，`unread` 为 0。
- Codex 的搜索、索引记号、历史库读取里，没有别的对序号做加减的地方（grep 过）。

### 11.2 S7：查索引出错时改读历史库

- **原因**：`current_rows` 把查索引和查历史库放在一个函数里。查索引的 SQL 错误（如缺 `codex_history` 表）经 `?` 冒出，和历史库读不了混在一起计入 `unread`。
- **改法**：拆成两个函数。
  - `index::codex_history::indexed_rows` 只读索引：一个读事务里取记号和消息行。
  - `current_rows` 只读历史库，做 r1 的那几项核对。
  - `search_rows` 里 `indexed_rows` 出错，就当作「索引没有可信的行」，整条线程读历史库。`current_rows` 和之后补读的错误仍是历史库的错误，照旧计 `unread`。
- **测试** `an_index_that_cannot_be_queried_is_passed_over_for_the_history_database`：
  - 三种坏索引（缺 `codex_history`、缺 `messages`、空库文件）各扫一遍 8 条线程。批次、命中地址、片段、计数都与不带索引的扫描相同，`unread` 为 0；
  - 逐线程调 `CodexSearch::thread`，结果与读历史库相同；
  - 历史库被锁时，带着索引也是 8 条都计 `unread`。
- **没做**：一次扫描里索引出错一次后不再试。缺表时每条线程的查询立刻失败，代价很小；索引是 WAL，读不用等写，锁也不是问题。

### 11.3 S5：放得进窗口的匹配整段显示

- **原因**：窗口移动时固定留 200 字前文。复核的反例是 500 字之后接一个 2900 字的匹配：200 + 2900 超过 3000，匹配的末尾 100 字被截掉。
- **改法**（`Marked::new`）：前文留 `min(200, 窗口 − 匹配长度)` 字，按字符数算，不按字节。
  - 放得进窗口的匹配都整段显示；
  - 比窗口长的匹配，窗口从它的开头开始（r1 是前面留 200 字），标到窗口末尾；
  - 短匹配和原来一样留 200 字。
- **测试**：
  - 新增 `a_match_that_fits_the_window_is_shown_whole_wherever_it_starts`：复核的反例显示 100 字前文和整个匹配；恰好 3000 字的匹配前面不留字；中文再测一组；短匹配仍留 200 字。
  - 改了 `a_match_longer_than_the_window_is_marked_as_far_as_it_is_shown`：比窗口长的匹配，窗口从匹配开头开始；加了中文一组，查范围落在字符边界上。
- **又一处 Claude 卡片的显示变化**，接在 r1 的 10.2 之后：
  - 比窗口长的命中，原来前面有 200 字上下文，现在没有，命中占满窗口；
  - 长到留不下 200 字前文的命中，原来被截尾，现在整段显示。
- **Claude 不变的证据**：
  - 用 76fd6bf 和本版的 `asm` 跑 r1 证据 19 的那 138 条命令，stdout、stderr、退出码逐字节相同（`$E/25-r2-claude-asm-diff.txt`）。脚本 `claude-diff-r1.py` 改成了从参数取两版的 `asm` 和索引，命令没变。
  - 扫描的计数和片段不走 `Marked::new`，守护测试 `a_tool_output_across_the_cut_is_counted_once_and_exported_as_before` 照常通过。
  - Python 比对这轮没重跑。任务卡对卡片窗口的改动只要求 19 那套命令；导出和 `asm` 已逐字节相同。

### 11.4 测试（红 → 绿）

| 测试 | 管什么 | 在 76fd6bf 上 |
|---|---|---|
| `codex_search.rs` `a_projection_at_an_extreme_ordinal_neither_stops_the_scan_nor_hides_the_next_thread` | S6 | panic：`attempt to subtract with overflow`（`search/codex.rs:356`） |
| `codex_search.rs` `an_index_that_cannot_be_queried_is_passed_over_for_the_history_database` | S7 | 失败：缺 `codex_history` 时 8 条线程全计 `unread`，结果是 `([], 0, 8)` |
| `conversation.rs` `a_match_that_fits_the_window_is_shown_whole_wherever_it_starts` | S5 | 失败：前文 200 字，匹配缺末尾 |
| `conversation.rs` `a_match_longer_than_the_window_is_marked_as_far_as_it_is_shown`（改） | S5 | 失败：窗口前面留了 200 字 |

- **红**：在 76fd6bf 的源码上（只改了测试文件）跑这四个测试，`$E/22-r2-red-on-76fd6bf.txt`。**绿**：改后 `$E/23-r2-green.txt`。
- **变异检查**（`$E/24-r2-mutations.txt`）：r1 的 7 处，加上 r2 的 2 处（S6 改回 `since - 1`，S7 改回 `?`）。9 处各至少让一个测试失败，跑完都还原了。拆分 `current_rows` 之后，r1 的 7 处仍各有测试抓到。
- **`make test`**（`$E/26-r2-make-test.txt`）：937 通过（core 608、app 329），0 失败，17 ignored。
- **R4 没重量**：这轮没改搜索路径的读法，任务卡也说不用。

### 11.5 文档与清理

- `kb/docs/codex-session-data-format.md` §8.2：卡片标记的窗口规则；查索引出错时改读历史库、不计读不了；极值序号。
- `kb/docs/app-architecture.md`「两种来源」和 `kb/docs/data-layer-design.md`：查索引出错也改读历史库。
- `kb/docs/product-prd.md`「搜索命中」一条：窗口规则。这是功能描述，不是状态表。
- 规格 `conversation-search.md`「接到现有入口」第 3 条加上「查索引出错」，勾选没动。
- 清理：按字面路径删了这轮的 Claude-only 索引和 76fd6bf 的 `asm` 副本。

## 交给协调者

1. **`kb/known-issues.md`**：按决定 19 记入「带 Tools 范围的 Codex 正则第一次读约 1.0 s」，即历史库的页不在系统缓存里时，`解析器` 要 1.04 s（「十」10.4）。P4 的性能验收再看。档 3 不做。
2. **漏洞已修，供复核留意**：扫描只改了 Codex 对话行时，原来表格不重读、搜索不重跑，状态栏写「index up to date」。这个漏洞从 cdx-p2-reader 起就有，接上搜索后才看得出来。现在用 `CodexScanReport::changed()` 判断。
3. **界面上的过渡状态**：Codex 行能出现在搜索结果里，但选中后详情面板仍是 `Unsupported`，也没有命中导航，要等 cdx-p2-app。状态栏的消息数仍只数 Claude，`store.rs` 的注释写着由 cdx-p2-app 改。
4. **根 `AGENTS.md` 要更新**：
   - 「当前状态」：P2 的搜索已接上。文本查索引；正则不带 Tools 读索引里的 Codex 行，尾部从历史库补读，对不上就读历史库；带 Tools 按页读历史库。schema 16。
   - 「结构」：`search/` 加上 `codex.rs`。
   - 「各功能要先知道的事」：更新关于搜索的说法。可以加一句：卡片按整段原文的匹配选截断窗口（S1）。
5. **`kb/docs/product-prd.md` 的状态表**，以及 `conversation-search.md` 的勾选：「量正则搜索并定方案」可以勾上，结果写在规格正文和本文「四」「十」。
6. **Claude 卡片的行为变化**（S1，「十」10.2；S5，「十一」11.3）：是否写进下次发版说明由你定。Claude 的导出、`asm` 输出、Matches 列都没变。

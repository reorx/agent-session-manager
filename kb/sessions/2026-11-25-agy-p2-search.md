---
created: 2026-11-25
tags:
  - agy
  - agent-session-manager
  - search
---

# agy-p2-search：agy 对话的文本与正则搜索（agy 接入 P2）

## 协调者摘要（agy-p2-search）

- **结果**：界面两种模式都搜 agy。文本模式拆掉了 reader 留的 FTS 挡板。正则模式整份读 `transcript_full.jsonl`，按回合卡的组装逐段匹配（core `search/agy.rs`，`ScanTarget::Agy`，接进 `regex::scan_targets`）。所以命中数、第一个命中、角色和标签都与回合卡标出的一致（R2）。`LABELS` 加了 agy 的 4 个工具。`asm search` 仍不输出 agy（决定 8，补了正则和带工具的 CLI 用例）。
- **测试**：先写后实现。红灯记录在 `$S/red-core-compile.txt`、`$S/red-app-search.txt`、`$S/red-wrapper-join.txt`。core 新增 `tests/agy_search.rs`（11 个）。其中差分测试共 9000 次搜索：6 份日志 × 30 个查询 × 5 种范围 × 5 种标签 × 大小写，逐段比对扫描与回合卡；无标签、不分大小写的组合另走带预过滤的真实扫描路径。app 新增 5 个。变异检查 6/6 被测试抓到（`$S/mutations-2.txt`）。
- **R4**：release 构建，冻结副本，与 `2fbf666` 交替跑。Claude-only 与 Codex 的文本、正则（含 / 不含 Tools）中位数都在 ±2% 内，两轮之间方向不一致，命中数相同，没有可复现的回退。三来源一起时，正则多出约 4–5 ms，即 agy 31 份日志的扫描（只搜 agy 时 4 ms）。详见第四节。
- **核对**：`agy-base/compare.sh` 两遍各 378 文件 0 差异（`$S/compare-220631.log`）。parity 在实机上 19/21，2 处差异都来自比对期间正在写入的会话；在冻结快照上 21/21（`$S/parity-frozen-222055.log`）。`make test` 全过：core 780，app 386，0 败（`$S/make-test.txt`）。
- **自己做的决定**（第二节）：扫描复用回合卡的组装，不另写逐行解释；卡片的 API 错误结尾不搜；命中不带地址；字节预过滤加了两条保护（少见的转义、会把文字接起来的包装块）。
- **交给协调者**：第六节，共 7 条。要紧的是：fixture 加了第 7 个会话，`agy_conversation.rs` 的计数从 5 改成 6；Labels 菜单变成 15 项，没截图看过；根 `AGENTS.md` 和 PRD 状态表要补。
- **清理**：第八节。`$S = tmp/2026-11-25-agy-integration/agy-p2-search/` 只留文字证据和脚本，共 332 KB。

## 一、实现落点

### core

- `agy/conversation.rs`：新增 `search_pieces(bytes, each)`，按回合卡的组装（`assemble`）、按阅读顺序给出每段文字（`SearchPiece { role, label, ts, text }`）：每张卡片的提示，各步骤（进度文字、thinking、调用的输入 `PieceText::Input`、调用或步骤的输出），回复。空文字不算一段；卡片的 API 错误结尾不给（见第二节）。标签由 `input_label` / `output_label` / `THINKING_LABEL` 给出，回合卡的标记也改用这三个，两边写在同一处。
- `search/agy.rs`（新）：
  - `search_log(path, query, opts) -> Result<LogMatches, Unreadable>`：整份读，不经预过滤，给出全部命中。测试和 agy-p2-app 用它。
  - `LogScan`：给 `scan_targets` 用，带预过滤，只构建前 `keep` 个命中。
  - 每段最多一个命中。调用的输入逐字段匹配，有一个非空字段命中就算；片段是这次调用的各行，命中处都标出（`input_lines`，规则同 Claude 的 `render_tool_use`，但不经 `shfmt`）。
  - 日志读不了：扫描里算没有命中，`search_log` 给出原因（`Gone` / `Unavailable`）。
- `search/regex.rs`：`ScanTarget::Agy { session_id, path, updated_at }`，`scan_targets` 有 agy 目标时才建一次 `LogScan`；`FileMatches` 的 `encoded_dir` 为空，`path` 是日志，`mtime_ms` 是会话的更新时间。
- `search/prefilter.rs`：`needle` / `regex_needles` 的第二个参数从 `tool_input: bool` 改成切分字符表。Claude 照旧（`Prefilter::new`，带 Tools 时是 `: , $ #`），逐字不变。新增 `Prefilter::for_agy`（带 Tools 时 `: , [ ]`）。
- `search/codex.rs`：`labelled` 改为 `pub(super)`，agy 复用同一条 Labels 规则。

### app

- `search.rs`：拆掉 `text_search` 里排除 agy 的过滤；`scan_target` 给 agy 行建 `ScanTarget::Agy`（没有日志的不建）；`LABELS` 从 11 项加到 15 项（`tool_use:run_command` / `read_file` / `edit_file` / `write_file`）；`SearchTarget.path` 的注释写明 agy 是日志；`real_index_timings` 的 `ASM_BENCH_SOURCE` 多了 `agy`。
- `table.rs::search_targets`：agy 行的 `path` 取 `Locator::agy_log()`（Claude 行仍是 `transcript_path`）。

### 文档

- `kb/docs/agy-session-data-format.md`：开头的 P2 状态，§6 的「四个读者」，新增 §6.4 搜索（两种模式、角色与标签、预过滤和两条保护、没有日志的行、命中地址、`asm`）。删掉 §6.3 末尾「agy-p2-search 之前不搜 agy 行」。
- `kb/docs/app-architecture.md`「搜索」：「两种来源」改为「三种来源」，加 agy 一条，并补上标签的子串重叠。
- 模块注释：`search/mod.rs`、`search/regex.rs`、app `search.rs` 的头部。

### fixture 与已有测试

- `gen_fixtures.py` 的 `agy_conv` 加了第 7 个会话 `c_cjk`（`a1000038-…`，标题「解析器重构」）：中文提示（带 `<ADDITIONAL_METADATA>`），thinking，带两个 `run_command` 调用的进度文字（`rg 解析器 src`、`rg 嵌套数组 src`），两个结果，中文回复。重新生成后改动的是 `conversation_summaries.db`，新增 `brain/a1000038-…/` 和 `conversations/a1000038-….db`。格式化钩子顺手把 `agy_conv_rich_lines` 里一处已有的 `edit_file` 参数字典拆成多行，内容不变。
- `tests/agy_conversation.rs`：「每份日志全量读一次」的计数 `(5, 0)` → `(6, 0)`，因为多了一份日志。
- `tests/agy_sessions.rs::cli_output_is_identical_with_or_without_agy_data`：加了 `search pars.r --regex` 和 `search parser --in all --json` 两条，证明 `asm` 的扫描路径和工具文本也不含 agy。

## 二、自己做的决定

1. **扫描复用回合卡的组装，不另写逐行解释。** 结果配给哪个调用、错误是不是卡片的结尾、系统消息是步骤还是自动卡片，都要看前后几行。另写一套就得两边同步。并行调用在卡片上是「输入 1、结果 1、输入 2、结果 2」，文件里却是两个输入在前，所以逐行扫描给出的第一个命中会和卡片不同。代价是整份解析，只有过了预过滤的日志才付：只搜 agy 时 31 份日志共 4 ms。
2. **卡片以 API 错误结尾时，那段错误文字不搜。** `TurnEnd::ApiError { text }` 不带标记（Claude 也一样），回合卡没地方标，命中就会对不上。不在结尾的 `API error` 步骤照常算 `tool_result`。
3. **命中不带逻辑地址**（`Match::at = None`，同 Claude）。第一个命中就是卡片的第一个命中位置，差分测试逐段核对了这一点。
4. **扫描时日志不见了算没有命中**，不计入 `SessionScan::unread`。「读不了」是 Codex 历史库的说法（状态栏 `N Codex threads not readable now`），Claude 的 transcript 不见了也是算没命中。
5. **字节预过滤**用 `asm search` 的整文件检查，片段在 agy 工具文字新加的字符处另外切开。另有两条保护，碰上时整份读：
   - 片段没考虑到的转义：可打印字符的 `\uXXXX`，以及 `\/`。agy 今天不写这些（冻结副本 1704 行核实，`$S/escapes-frozen.txt`）。
   - 包装块两边都是普通字符（`foo<ADDITIONAL_METADATA>…</ADDITIONAL_METADATA>bar` 在卡片上是 `foobar`）。这是实现中发现的漏洞，先写了失败的测试（`$S/red-wrapper-join.txt`）。冻结副本的 81 个包装块都至少有一边是引号或转义（`$S/wrapper-joins-frozen.txt`），所以实际不触发。
6. **空字段不算命中**：回合卡对空文字不标记。所以只匹配空文字的模式（`^`、`x*`），在参数全空的调用上不算命中（`a_pattern_matching_empty_text_finds_only_what_the_cards_mark`）。片段对空匹配的高亮和 Claude、Codex 一样是空区间，回合卡标一个字符，这一点三种来源相同，没改。
7. **Labels 保持子串规则。** Claude 的 `tool_use:Read` / `Edit` / `Write` 会选中 agy 的 `read_file` / `edit_file` / `write_file`。改成精确匹配会改变 Claude 和 Codex 现有的行为，所以只写进文档、交给协调者。

## 三、测试（先写，红 → 绿）

core `tests/agy_search.rs`（11 个）：

| 测试 | 管什么 | 实现前 |
|---|---|---|
| `a_scan_finds_the_pieces_the_cards_mark_in_their_order` | 差分：6 份日志 × 30 个查询 × 5 种范围 × 5 种标签 × 大小写，共 9000 次。`search_log` 的命中数和逐段（角色、标签、第一处高亮）都等于回合卡标出的；无标签、不分大小写的组合另走带预过滤的 `scan_targets` | 编译不过 |
| `agy_s_wrappers_are_never_found` | 包装标签两种模式都搜不到 | 同上 |
| `tool_input_needs_the_tools_scope_and_each_call_of_a_tool_is_its_own_match` | 调用输入要 Tools；同一工具的多次调用各算一个命中；只标命中的那一行 | 同上 |
| `case_matters_only_when_asked_for_and_chinese_is_found` | 大小写；中文在提示、thinking、进度文字、回复、命令里 | 同上 |
| `a_label_filter_keeps_only_its_pieces` | thinking / tool_result / 媒体行 | 同上 |
| `a_text_search_finds_the_pieces_the_cards_mark_for_it` | 文本模式：每个会话的 FTS 命中数等于回合卡按 `CodexScope::Text` 的规则标出的位置数，第一个命中的角色一致；两字中文走 LIKE；thinking 和调用输入搜不到 | 同上 |
| `conversations_without_a_log_are_not_searched_and_fail_nothing` | 没有日志的、只有 history 的会话不报错；日志不见了算没命中 | 同上 |
| `a_scan_counts_every_match_and_keeps_the_first` | 扫描数全部命中、只留第一个 | 同上 |
| `a_pattern_matching_empty_text_finds_only_what_the_cards_mark` | 空匹配模式不数全空参数的调用 | 补测（变异检查时发现没人管） |
| `the_byte_prefilter_lets_through_whatever_the_cards_show` | 拼出来的文字、`\uXXXX` 和 `\/`、包装块接起来的文字都能通过预过滤；没有查询词的日志被跳过 | 编译不过；包装块的用例后补，红灯在 `$S/red-wrapper-join.txt` |
| `claude_and_agy_sessions_with_one_id_are_found_apart` | 原始 ID 相同的 Claude 会话和 agy 会话，FTS 与扫描都分开计 | 编译不过 |

core lib：`search::agy` 的 3 个单元测试（少见的转义、包装块接字、长参数的截断），以及 `prefilter` 的 `agy_tool_texts_cut_at_what_their_text_adds`。

app（`$S/red-app-search.txt`：临时恢复挡板和 `Provider::Agy => None`，3 败 1 过；过的那个是守护用例）：

- `search::tests::agy_conversations_are_searched_in_both_modes`：两种模式都能搜到；Tools 范围；中文；两字 LIKE；命中没有地址。
- `search::tests::agy_conversations_without_a_log_are_left_out_of_a_search`
- `search::tests::the_agy_tool_labels_pick_agy_calls`：含 `tool_use:Read` 选中 `read_file` 的重叠。
- `search::tests::three_sources_with_the_same_words_are_found_apart`：Claude、Codex、agy 都有「解析器」，三种模式下合起来搜和分来源搜的结果相同。
- `table::tests::an_agy_conversation_s_target_is_its_log`

变异检查（`$S/mutate.py`，结果在 `$S/mutations-2.txt`）：每次只改一条规则，跑覆盖它的测试，再还原，6/6 被抓到。六条是：去掉 agy 的切分字符；去掉转义保护；去掉包装块保护；把输出排到输入前；空字段也算命中；把系统消息标成 `tool_result`。

## 四、R4 实测

方法：

- 两份索引都由本版 `asm` 在冻结副本上建（`$S/build-index.sh`）。只有 Claude 的一份：3775 个会话，61530 条消息，367.7M。三来源的一份另有 Codex 1112 个会话，agy 38 个会话、615 条消息，430.5M。
- `2fbf666` 与本版的 schema 都是 26，r1 只加了测试，所以两版读同一份索引，数据完全相同。
- `2fbf666` 用 `git archive` 导出，用自己的 `CARGO_TARGET_DIR` 做 release 构建（1.8G，量完已删）。
- app 的 `real_index_timings`（release 测试二进制，已拷到 `$S/bin/`）两版交替跑。每项 5 次，取第 2–5 次的中位数，因为第 1 次是冷的。Claude-only 和三来源一起各 4 轮，只搜 Codex 3 轮，只搜 agy 本版 3 轮。
- 正则查询沿用 Codex 那次的 `worktree`。表里是加了包装块保护之后的第二次完整运行（`$S/bench/summary.md`）；加保护之前的第一次运行在 `$S/bench/run1/`，结论相同。

Claude-only（agy 根和 Codex 根都不存在）：

| 查询 | 本版 | 2fbf666 | 命中 |
|---|---|---|---|
| `session table` | 5.3 ms | 5.6 ms | 相同 |
| `搜索` | 41.6 | 43.0 | 相同 |
| `ab` | 28.0 | 28.2 | 相同 |
| `罕见` | 40.5 | 40.8 | 相同 |
| `的` | 26.1 | 26.5 | 相同 |
| 正则 `worktree` | 275.2 | 273.0（第一次运行 271.6 对 281.4） | 相同 |
| 正则 `worktree`，带 Tools | 198.8 | 199.7 | 相同 |

只搜 Codex（三来源索引，`ASM_BENCH_SOURCE=codex`）：文本各项相差 ≤1.2 ms；正则 43.5 对 43.8 ms，带 Tools 225.2 对 221.6 ms（第一次运行 223.4 对 223.1）。命中都相同。

三来源一起：文本各项相差 ≤0.5 ms，本版多出 agy 的命中（如 `搜索` 536 对 533 条）。正则 303.9 对 298.4 ms，带 Tools 289.1 对 289.6 ms；本版扫的 agy 会话占去 200 个结果位里的几个，所以总命中略有不同。

只搜 agy（本版，31 份日志，最大 1.28 MB）：

| 查询 | 中位 | 命中 |
|---|---|---|
| 正则 `worktree` | 4.0 ms | 1 个会话 5 处 |
| 正则 `worktree`，带 Tools | 4.1 ms | 8 个会话 33 处 |
| 正则 `error\|失败` | 3.6 ms | 8 个会话 118 处 |
| 正则 `error\|失败`，带 Tools | 3.6 ms | 10 个会话 522 处 |
| 文本 `的` / `解析` | 31.6 / 46.6 ms | 9 个会话 57 处 / 2 个会话 3 处 |

文本模式的耗时主要是全索引的 FTS，与来源无关：只搜 Claude 时同一查询也是 26–41 ms。

## 五、核对

- `agy-base/compare.sh`（本版 release `asm`）：a 遍、b 遍各 378 文件 0 差异，见 `$S/compare-220631.log`。
- parity：在实机 `~/.claude` 上 19/21（`$S/parity-221231.log`）。2 处差异都来自比对期间正在写入的会话，见 `$S/parity-221231-*.diff`：一处是本会话和一个 cw_edge 会话的大小、更新时间在 Python 和 `asm` 两次读之间变了；另一处是一个 cw_edge 会话的更新时间变了，结果换了顺序。在冻结快照上 21/21（`$S/parity-frozen-222055.log`）。做法是用临时 HOME：`.claude` 链到 `fz/claude`，`Code/scripts` 链到真实的脚本目录（`compare-with-python.sh` 用 `~/Code/scripts/…` 找 Python 脚本，第一次没链它，Python 一侧全空，那次输出已删）。agy 和 Codex 根都指向冻结副本。
- `make test`：最终版本跑了一次，全过。core 780 过、19 ignored，app 386 过、2 ignored，0 败（`$S/make-test.txt`）。此后只改了总结。

## 六、交给协调者

1. **fixture 加了第 7 个会话**（`agy_conv` 的 `a1000038-…`）。`tests/agy_conversation.rs` 里数日志的断言已从 `(5, 0)` 改成 `(6, 0)`。agy-p2-app / agy-p2-fav 的测试如果数 `agy_conv` 的会话或日志，要算上它。另外，格式化钩子把 `gen_fixtures.py` 里一处已有的字典拆成了多行，内容不变。
2. **卡片以 API 错误结尾时，那段文字不搜**（第二节第 2 条）。要能搜，得让 `TurnEnd::ApiError` 带标记，这是 Claude 与 agy 共用的模型，要协调者决定。
3. **Labels 的子串重叠**：Claude 的 `tool_use:Read` / `Edit` / `Write` 也选中 agy 的同名工具。已写进文档，没改规则。
4. **Labels 菜单从 11 项变成 15 项**，没有截图看过。菜单不滚动（`PopupMenu` 没开 `scrollable`），窗口很矮时可能被截断。Codex 加 3 项时也是这样，可以在 agy-p2-app 的截图验收里一起看。
5. 根 `AGENTS.md`「当前状态」和 `kb/docs/product-prd.md` 状态表要补上「P2 搜索已完成」。计划 `conversation-search.md` 的任务勾选（搜索那一条里的首帧耗时归 agy-p2-app）也是协调者的。
6. reader 留的三处挡板里，搜索这一处已拆（`a_text_search_leaves_agy_conversations_out_until_the_detail_reads_them` 改写成 `agy_conversations_are_searched_in_both_modes`）。详情和收藏的两处仍在。
7. 拆掉挡板以后，在 agy-p2-app 接上详情之前，搜索结果里已经有 agy 行：点开后 Conversation tab 仍是 P1 的说明，看不到命中。这个中间状态只存在于开发分支，不该单独发布。

## 七、遗留

- 嵌套参数里的数字在卡片上是重新渲染的。如果 agy 写出指数形式（如 `1e+21`），卡片上的写法可能和原始字节不同，预过滤会漏掉这份日志。冻结副本的工具调用行里 568 个数字都是普通写法（`$S/arg-numbers-frozen.txt`），所以没加保护。
- 没有起桌面应用，界面上的搜索结果没截图（详情与命中跳转归 agy-p2-app）。

## 八、清理

已删掉以下内容，合计约 5.1 GB：

- `2fbf666` 的导出树（8.1 MB）和它的 target（1.8 GB）
- 两份索引（870 MB）
- `compare.sh` 的输出目录（956 MB）
- 三次 parity 的输出目录（各约 490 MB）
- 拷出来的两个测试二进制（74 MB）
- 临时 HOME（只有符号链接）
- 格式化钩子留下的 `.ruff_cache`

没有动 `agy-base/`。共享 cargo-target 里本次多了 release 的 app 测试二进制，没有清。

`$S` 现在 332 KB，内容是：

- 红灯记录、测试与 `make test` 输出
- compare / parity 的日志和两个差异文件
- 计时日志与汇总（`bench/`）
- 冻结副本的统计（转义、包装块、参数数字）
- 脚本：`build-index.sh`、`bench.sh`、`summarize.py`、`mutate.py`、`wrapper-joins.py`、`arg-numbers.py`、`escapes.py`

## 给 agy-p2-app 的接口

按实际代码写。

- **搜索结果**：agy 行的 `RowHit` 与 Claude 的一样，`at` 为 `None`；`count` 是这个会话的命中数，`label` 是第一个命中的角色或标签（文本模式下提示是 `user`，正则下如 `tool_use:run_command`）。行键是 `agy:<uuid>`（`SessionId::agy`）。
- **详情里标出同样的命中**：用 `agy::conversation::read_conversation_scoped(path, &matcher, &|role, label, text| scope.accepts(role, label, text))` 读。其中：
  - `matcher = SearchOptions::matcher(query)`；
  - `scope = SearchOptions::codex_scope(query)`。名字带 Codex，但规则和来源无关：文本模式按 FTS 的种类，正则模式按 Scope 和 Labels。
  - 这样读出的会话交给 `agy::conversation::hit_places(&conv)`，它给出的位置个数，两种模式下都等于该行的 `RowHit.count`（`conv.hit_places()` 是 Claude 的规则，一个工具步骤一处，输入和输出都命中的调用会少算一处）。第一个命中位置就是表格里那个命中，按阅读顺序。r1（agy-p2-app）更正：原文写的是 `conv.hit_places()` 的个数。测试是 `a_scan_finds_the_pieces_the_cards_mark_in_their_order`（正则）和 `a_text_search_finds_the_pieces_the_cards_mark_for_it`（文本）。
  - 命中跳转按 Claude 的做法：没有地址时选第一个命中位置。
- **日志路径**：`SessionSummary::locator().agy_log()`。app 行用 `SessionRow.agy`（`Option<Arc<SessionSummary>>`）的 `locator().agy_log()`，`table.rs::search_targets` 就是这样取的。为 `None` 的行没有日志，搜索也不会选中它。
- **core 入口**：
  - `search::agy::search_log(path, query, &RegexOptions) -> Result<LogMatches, Unreadable>`：整份读，给出全部命中（`LogMatches { count, matches: Vec<Match> }`，`Match.detail` 是标签，调用输入的 `snippet` 是 `Snippet::ToolUse`），读不了时给出原因。
  - `agy::conversation::search_pieces(bytes, &mut |SearchPiece| …)`：段的枚举，扫描与回合卡共用。
  - `search::regex::ScanTarget::Agy { session_id, path, updated_at }`。
- **不会有命中的地方**：卡片以 API 错误结尾的那段文字；包装标签；文本模式下的 thinking、调用输入和结果（与 Claude、Codex 相同）。

## 返工 r1（S3）

- **改了什么**：`search/agy.rs` 不再用 mmap 读 agy 日志。`search_log` 和扫描（`LogScan::scan`）都改用 reader 的 `agy::conversation::read_log`（`std::fs::read`，改为 `pub(crate)`），删掉了 `map`。原因：没核实过 agy 只追加写，日志被原地截短时，映射读会让 app 因 SIGBUS 退出。日志最大 1.28 MB，本来就要整份解析，读进内存几乎没有代价。Claude、Codex 的扫描路径没动（Claude 仍走 `regex.rs` 的 `map_file`）。模块注释、`read_log` 的注释和 `kb/docs/agy-session-data-format.md` §6.4 同步改了。S1、S2、S4 按决定 20 不改。
- **测试**：`cargo test -p agent-session-core` 780 过、19 ignored、0 败（`$S/r1-core-tests.txt`）；`cargo test -p agent-session-manager search` 47 过、1 ignored、0 败（`$S/r1-app-search-tests.txt`）。只改了读取方式，按返工卡没有重跑 `compare.sh`、parity 和 `make test`。

## 返工 r2（P2 验收阻断：重试后的纯文字回复不显示）

证据目录 `tmp/2026-11-25-agy-integration/agy-p2-search/r2/`（下称 `$R`）。缺陷见 `kb/sessions/2026-11-26-agy-p2-verify.md`「缺陷」。

- **原因，已核实**：验收说的没错。`agy/conversation.rs::Builder::close` 先用 `candidate.take()` 把回复从步骤里摘走，再看最后一步是不是 `API error`。形态是「错误 → 纯文字重试回复」时，摘走回复后错误成了最后一步，卡片就成了 `end = ApiError` 且 `reply = Some`。app 的 `turn_card` 对 `(ApiError, _)` 只画错误框，所以回复不显示。core 的标记一直是对的：回复带标记，扫描也把它算成一段。所以之前 core 层的差分测试全过，只有卡片层能抓到。
- **修法**：判断是不是以错误结尾，挪到摘回复之前。重试回复带 thinking 时本来就不出这个问题，因为错误不在末尾。挪动不会误伤别的形态：有候选回复时，它一定是卡片的最后一步（之后任何 `push` 都会清掉候选），所以「以错误结尾」只会在没有回复时成立。模块注释和 `kb/docs/agy-session-data-format.md` 的 `ERROR_MESSAGE` 一行、§6.4 的搜索口径也改了。导出和索引不受影响：`last_message` 和 `<agent>pong</agent>` 本来就对，`compare.sh` 也确认了。
- **S1 的口径**（决定 20）：原来写的是「卡片以 API 错误结尾时，那段错误文字不搜」。实际执行时，被重试过、后面只跟一段纯文字回复的错误也被当成了结尾，所以也搜不到。现在只有本卡里错误之后再没有记录时（用户随后直接发了新提示也算，如 fixture 的 `quota exceeded`），它才是卡片的结尾（`TurnEnd::ApiError`），这一种不搜。被重试过的错误，后面不管跟的是回复、thinking 还是调用，都是卡内的 `API error` 步骤，按 `tool_result` 搜（要 Tools 范围），卡片在那里标命中。冻结副本里 5 个 `ERROR_MESSAGE` 全都被重试过，现在都能搜到；以错误结尾的卡片一张也没有，S1 只剩 fixture 里 `quota exceeded` 那种形态。这 3 份日志的卡片从红灯「API error」变成绿灯，多出一步 `1 error`。用 Tools 范围搜错误文字时，每份日志多 1 个命中。
- **fixture**：`gen_fixtures.py` 新增对话 `aid(0x39)`（`c_retry`）。它照 `0f6c4843` 的三行写：`USER_INPUT` 是 `Reply with exactly: pong`，接着是 `ERROR_MESSAGE` `API error (attempt 1): request failed: EOF`，最后是只有 `content = "pong"` 的 `PLANNER_RESPONSE`。重新生成后只有 `agy_conv/` 变了。因为多了一份日志，两处计数由 6 改成 7：`agy_conversation.rs` 的整读次数，app `search.rs` 的日志数。
- **测试（先红后绿）**：
  - 红（`$R/red.txt`、`$R/red-search.txt`）：
    - core 的 `a_plain_reply_after_a_retried_api_error_is_the_card_s_reply`：卡片没有步骤，`end` 是 `ApiError`。
    - core 的 `an_api_error_retried_with_a_plain_reply_is_a_step_and_the_reply_is_found_on_the_reply`：`EOF` 0 命中。回复那半边修之前就过，正说明 core 的标记一直对。
    - app 的 `an_agy_reply_after_a_retried_api_error_is_shown_with_its_mark`：tail 是 `ApiError`。
  - 新测试断言的内容：
    - 卡片：回复是 `pong`，`end = Completed`，错误留作唯一一步。行的 `last_message` 和导出都是 `pong`。
    - 搜索：`^pong$` 只停在回复，`EOF` 是第 0 步的 `tool_result`，`quota` 仍然 0 命中。
    - app：tail 是带 `0..4` 标记的 `Reply`，绿灯，`1 hit`，唯一一步是标成错误的 `API error`；命中所在的行是 `Row::Tail(0)`。
  - 差分测试继续全过，并加了查询：core 的扫描与卡片差分 `QUERIES` 加了 `pong`、`EOF`；app 的 `an_agy_conversation_s_cards_have_a_place_for_every_hit_its_row_counts` 文本加 `pong`、正则加 `pong`、`EOF`。`hit_places` 的计数断言也在这两处里，同样全过。
  - ignored 的 `real_agy_logs_agree_with_their_rows` 加了两条：带回复的卡片不能以 API 错误结尾；导出的回复数等于卡片的回复数。
  - 绿：`agy_conversation` 16 过、1 ignored；`agy_search` 13 过；app 的 `agy` 43 过（`$R/green*.txt`）。
- **冻结副本**：
  - 用 ignored 测试跑冻结副本的 `cp -c` 克隆：31 份有日志的行全部一致，打印出来的「回复接在被重试的错误后面」的卡片正好是 `0f6c4843`、`81f9b896`、`a73790f7`，各 1 张（`$R/real-agy-logs.txt`）。
  - 导览：`AGY_TOUR=read` 后台模式，`ASM_AGY_DIR` 是克隆，Claude 是空目录，Codex 不存在，`$R/tour-read.log`。查询用的是 `pong$|request failed: Post`，不是光秃的 `pong`。原因：导览打开命中最多的那一行，搜 `pong` 时 `0f6c4843` 和 `ea47fc9c`（另一份没出错的 pong 测试）都是 2 个，打平时选表里靠后的 `ea47fc9c`。换成这个查询后，`0f6c4843` 有 3 个命中（提示、错误步骤、回复），别的行最多 2 个（`$R/estimate_hits.py` 粗估）。
  - 截图：`$R/tour-read/1-read-search.png` 停在 1 / 3（提示），卡片绿灯，`1 step · 5s · 1 error · 3 hits`，`ASST 10:51 pong` 显示并高亮。`$R/tour-read/2-read-next-hit.png` 停在 2 / 3：展开的 `API error` 步骤里 `request failed: Post` 高亮，下面是回复 `pong`。两张都用 Read 打开看过。
- **Claude / Codex 的核对（只读，没改）**：两者都产生不了 `(ApiError, Some(reply))`，app 的 `(ApiError, _)` 分支丢回复只会发生在 agy 上，这次的修法也只动了 agy 专用的 `close()`。
  - Claude：`claude/conversation.rs` 只在 `finish()` 里设回复，而且结尾是 `ApiError` / `Interrupted` 时不设。API 错误记录会清掉候选；之后来了文字、thinking 或调用，结尾会被改回 `NoReply`，于是重试后的回复照常显示。这时被重试的那条错误不会留在卡片里，这是既有行为，和这次无关。
  - Codex：`codex/conversation.rs::close` 只在 `keeps_reply` 为真时设回复，`Failed` / `Interrupted` 时为假，所以失败的回合没有回复。
- **其余完成标准**：
  - `agy-base/compare.sh`（release `asm`）：a、b 两遍各 378 个文件，0 差异（`$R/compare.log`，两遍的 export 日志在 `$R/compare-20261126-073329/`）。
  - `make test` 跑了两次。第一次只挂了 `keyboard_tests::a_saved_directory_name_covers_both_paths_whether_their_sessions_come_together_or_apart`，它在 `kb/known-issues.md` 第 14 行记着：全量时偶发，测的是 Claude 目录名归并，原因没查。单跑 5 遍全过，代码没改，重跑一次全过：1219 过（core 804、app 415），0 败，22 ignored（`$R/make-test.txt`；第一次的输出是 `$R/make-test-1-flaky.txt`）。
  - 两者都是一次只跑一个。
- **交给协调者**：S1 + S4 合成 known-issues 那一条时，S1 的范围要按上面缩小：只剩「卡片停在一个没被重试的 API 错误上」这一种，冻结副本里没有。
- **清理**：克隆、空 Claude 目录、导览索引与账本、`compare.sh` 两遍的输出目录（只留 export 日志）、和本次无关的 4 张导览截图与 state 文件都删了。留下的是测试输出、日志、两张截图和估算脚本，共 1.2 MB，都在 `$R/`。没有我启动的 app 进程。

## 返工 r3（只改测试：命中真的画出来了）

证据在 `tmp/2026-11-25-agy-integration/agy-p2-search/r3/`。来源是 `agy-p2-review/review-search-r2.md` 摘要的最后一条。

- **改了什么**：app `search.rs` 的 `an_agy_conversation_s_cards_have_a_place_for_every_hit_its_row_counts` 原来只数 `view.hits`。现在它比对的每个日志、每组查询，都经 `agy_places` 走一遍新的 `assert_drawn`。做法是把每张卡片都展开（跳到命中时本来就会展开所在的卡），对每个命中位置用 `row_of` 找到它落在哪一行，再看那一行上确实带标记：
  - 落在提示上：`prompt.hits` 非空；
  - 落在步骤上：调用按 `tool_part` 看停的那一个输入字段，或者输出（`input.len()`）；进度文字和 thinking 看正文；
  - 落在回复上：`Tail::Reply` 的 `text.hits` 非空；
  - 落到别的行（比如回复位置落到了错误框），就算失败。
- **只改了测试，行为没动**。`cargo test -p agent-session-manager agy`：43 过，0 败（`green-final.txt`）。
- **变异核对**：每次只改一处，只跑这一个测试，跑完原样改回。最后确认 `git diff` 里的代码改动只剩 `search.rs`。
  - M1：撤掉 r2 的修复，判断以错误结尾挪回摘回复之后。新断言抓到了：`a1000039` 的 `pong`，位置 `Reply` 落到 `Tail(0)`，那里没有标记（`m1-undo-r2-fix.txt`）。同一变异下临时关掉新断言，测试照样通过（`m1-without-new-assertion.txt`），说明只数位置确实抓不到这个缺陷。
  - M2：让 `tail` 丢掉回复，`(_, Some(reply))` 改成 `Tail::Empty`。抓到了：rich 日志的 `parser`，`Reply` 落到 `Tail(1)`，那里没有标记（`m2-tail-drops-reply.txt`）。
  - M3：让调用的输入行丢掉标记，`input_line` 的 `hits` 清空。抓到了：`cargo` 加 `tool_use:run_command`，位置 `Step(3)` 的第 1 个字段没有标记（`m3-input-loses-marks.txt`）。
- **措辞更正**（审阅的 nit）：r2 一节说 S1 是「错误之后再没有任何记录」，不准确，应为「本卡里错误之后再没有记录」，用户随后直接发新提示也算（fixture 的 `quota exceeded`）。上面已改。交给协调者：`kb/docs/agy-session-data-format.md` §6.4 也写着「错误之后再没有记录」，应改成「本卡里错误之后再没有记录」。这次只许提交两个文件，所以那里没改。

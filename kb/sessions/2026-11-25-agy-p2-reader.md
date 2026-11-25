---
created: 2026-11-25
tags:
  - agy
  - agent-session-manager
  - index
  - transcript
---

# agy-p2-reader：agy 对话日志的读取器、导出与增量消息索引（agy 接入 P2，core）

## 协调者摘要（agy-p2-reader）

- **结果**：core 读 `transcript_full.jsonl`（备选 `transcript.jsonl`），读成和 Claude / Codex 同一套的 `Conversation`，并按同一格式导出 TXT（`agy::conversation`）。扫描按读取位置增量，把 prompt / reply / thinking / 系统消息写进 `messages` 和 FTS（`index/agy_transcript.rs`；新表 `agy_transcripts`；SCHEMA_VERSION 26）。行的回合数、首末 prompt、工具、改动文件与回合卡出自同一次解析（决定 15；P1 的计数缓存已删）。
- **附带修正**：C8，日志还在的已删除行照常可读；P1 验收 ①，首末 prompt 改取日志里的真实输入，不再用 agy 的自动标题；P1 验收 ②，置灰原因与事实一致。`asm` 仍不输出 agy（决定 8），app 只做了最小改动。
- **提交**：本文件所在提交（`git log -1 -- kb/sessions/2026-11-25-agy-p2-reader.md`）。证据都在 `$S = tmp/2026-11-25-agy-integration/agy-p2-reader/`。
- **先红后绿**：`$S/red-agy_conversation.txt`（5 过 8 败）、`$S/red-app-search.txt`。
- **冻结副本对账**：独立脚本 `$S/reconcile.py` 的结果在 `$S/reconcile-20261125-201645.txt`：31 份日志的回合数与首末输入 31/31 一致，没有不符要解释。回合卡、导出、prompt 行三方对照（`$S/real-logs-20261125-201725.txt`）同样 31/31 一致。最大日志 1.28 MB，读成回合卡中位 3.6 ms，读成导出中位 2.2 ms。
- **基线与 parity**：`agy-base/compare.sh` 见 `$S/compare-20261125-202028.log`，a、b 两遍各 378 文件 0 差异；parity 在冻结快照上（临时 HOME 指向 `fz/claude`）21/21 通过，见 `$S/parity-frozen-20261125-203041.log`。在实机 `~/.claude` 上是 19/21（`$S/parity-20261125-202404.log`），2 处差异都来自比对期间正在写入的 cw_edge 会话：一处 `updated` 从 20:23 变成 20:25，一处同样的结果行换了顺序（`$S/parity-20261125-202404-*.diff`）。
- **`make test`**：`$S/make-test.txt`：core 762 过、19 ignored；app 381 过、1 败、2 ignored。败的是 `kb/known-issues.md` 已记的偶发用例 `a_saved_directory_name_covers_both_paths…`（Claude 目录名归并，和本任务无关），单独重跑 6/6 通过（`$S/collided-rerun.txt`）。之后代码没改，没有重跑全量。
- **自己做的决定**（详见第三节）：空的 `USER_INPUT` 也算一个回合；系统消息在回合之间是自动卡片、在干活中途是步骤；`ERROR_MESSAGE` 只有落在卡片最后一步时才算 API 错误结尾；`files_touched` 只算成功的 `edit_file` / `write_file`；能否接着读，凭读取位置前 4 KB 的哈希判断；app 的全文搜索暂不搜 agy。
- **未验证**：没有起桌面应用（不在范围）。大小不变、而改动落在末尾 4 KB 之外的改写发现不了；agy 只追加写，这种改写没实测到。
- **交给协调者**：见第四节（7 条）。其中三处临时挡板要在 agy-p2-search / agy-p2-app / agy-p2-fav 里拆掉；根 `AGENTS.md`「当前状态」要补上 P2 reader。
- **清理**：已删掉索引副本、compare / parity 的输出目录（约 1.9 GB）和临时 HOME。没有建自己的 target（用的是共享 cargo-target），也没有导出树。`$S` 只留日志、对账结果、差异文件和脚本，共 208 KB

## 一、实现落点

### 新增文件

- `crates/core/src/agy/transcript.rs`：逐行规则，三个读者共用。
  - `Line::parse` 读完整的一行，每个字段单独读。
  - `user_request` 剥掉 `<USER_REQUEST>` 以及其后的 `<ADDITIONAL_METADATA>` / `<USER_SETTINGS_CHANGE>`；`system_message` 去掉 agy 的前言和标签。
  - `tool_arg` 生成一行预览，`written_file` 取出改动的文件。
  - `Pending` 负责把调用和结果配对。
  - `Line::message_rows` 生成要写进索引的行。
- `crates/core/src/agy/conversation.rs`：
  - 回合卡：`read_conversation` / `read_conversation_scoped`。
  - 导出：`read_transcript`。
  - 只剩 `history.jsonl` 时的卡片：`conversation_from_history`。
  - 工具输入的分行：`tool_input`。
- `crates/core/src/index/agy_transcript.rs`：日志的读取位置（`LogMark`，存在 `agy_transcripts`）、行的事实（`LogFacts`）、增量读（`read`），以及写事务里的 `apply`（Replace / Append / Mark / Clear）。
- `crates/core/tests/agy_conversation.rs`：13 个行为测试，外加 1 个 ignored 的真实数据测试 `real_agy_logs_agree_with_their_rows`。
- fixture `crates/core/tests/fixtures/agy_conv/`：由 `gen_fixtures.py::agy_conv_main` 生成。原有的 `agy/` fixture 逐字节没变。

### 修改文件

- core `model.rs`：
  - 新增 `Reader::AgyTranscript` / `Reader::AgyHistory`、`ExportSource::Agy`、`Locator::agy_log()`。
  - agy 的 `unreadable()` 按读取器来算。
- core `index/agy.rs`：
  - `prepare` 读出各日志的更新，`write_rows` 在行之后写消息。
  - 已删除行带上日志路径（C8）。
  - 删掉了 P1 的 `count_user_inputs`、计数缓存和 `resolve_transcript_prompts`。
  - `AgyScanReport` 增加 `transcripts_full` / `transcripts_appended` / `transcript_rows`。
- core `index/schema.sql`、`db.rs`：
  - `agy_sessions` 去掉缓存列，新增 `agy_transcripts`。
  - `clear_index` 清空读取位置和 agy 指纹。
  - 新增 `message_count(provider)`：agy 和 Claude 共用 `offset` 地址，Claude 的数要减去 agy 的行。
- core `agy/side.rs`：删掉 `count_user_inputs`。
- core `bin/asm/manage.rs`：收藏 / 取消收藏遇到新读取器时报错拦下（决定 8）。
- core `tests/agy_sessions.rs`：有日志的行现在期望 `Reader::AgyTranscript`。
- app `model.rs`：
  - 两个新读取器暂时映射成 `Unsupported`。
  - P1 验收 ② 的断言：日志还在的已删除行显示 `AGY_UNREADABLE`，不说日志没了。
- app `search.rs`：FTS 的目标里去掉 agy 行，新增测试 `a_text_search_leaves_agy_conversations_out_until_the_detail_reads_them`。
- `kb/docs/agy-session-data-format.md`：新增 §6「对话日志」；§1、§3、§4 按 P2 的实际情况改写。

## 二、验证

- **红灯**：
  - 回合卡与导出先实现后，`agy_conversation` 是 5 过 8 败，失败的都是索引部分（`$S/red-agy_conversation.txt`）。
  - app 搜索测试在去掉过滤后失败（`$S/red-app-search.txt`）。
- **增量等价**：
  - 在每个行尾和每行中间切开，「从切点接着读」和「一次读完」得到相同的行与事实。
  - 三次读完等于一次读完。
  - 日志被截短、改写、换成另一个文件时整份重读。
  - 重建后写出同样的行和改动文件。
- **冻结副本**（`agy-base/fz/agy/`，31 份日志，1704 条记录）：
  - 独立 Python 脚本自己实现了 `USER_INPUT` 计数和包装剥离，不复用 Rust 代码。它比对了回合数、首末输入和 prompt 行，31/31 一致，没有需要解释的不符。
  - 脚本还列出 agy 的 `preview` 与真实首条输入不同的 11 个会话：9 个是 agy 起的标题（如 `Paris Weather Using MCP Tool`，即 P1 验收 ① 的 9 条），2 个是截在 322 字的首条输入。现在首末 prompt 取自日志。
  - 索引里的 agy 行：prompt 47、reply 81、thinking 346、系统消息 141。prompt 和系统消息的行数分别等于 `USER_INPUT` 和 `SYSTEM_MESSAGE` 的记录数（31 份日志共 1704 条记录，没有坏行）；没有残留 `<USER_REQUEST>`、`<ADDITIONAL_METADATA>`、`<USER_SETTINGS_CHANGE>`、`<SYSTEM_MESSAGE>`（`$S/recon-wrappers-20261125-201645.txt`）。
  - R1 三方一致：`user_msg_count`、回合卡编号数、导出里的 `<user>` 数、prompt 行逐条相同，31/31（`$S/real-logs-20261125-201725.txt`）。
  - 耗时（release，文件已在页缓存）：
    - 只有 agy 数据的整次冷扫描约 0.14 s，写出 615 行。
    - 最大一份 `a73790f7…`（1,280,821 B，4 个回合、11 张卡片）读成回合卡最快 3.58 ms、中位 3.59 ms，读成导出中位 2.18 ms，单纯读文件 39 µs。
- **基线**：`compare.sh` 的 a 遍（没有 agy 根，索引大小也逐字比）和 b 遍（冻结 agy，只归一索引大小）各 378 个文件 0 差异：agy 行有了消息之后，`asm` 的输出仍不含 agy（决定 8）。
- **parity / make test**：见摘要。

## 三、自己做的决定

1. **回合**：
   - 每条 `USER_INPUT` 开一个编号回合，文字为空也开（空的 prompt 行同样写进索引）。这样回合数就是 `USER_INPUT` 条数，三方不会因为空输入对不上。
   - 首末 prompt 取第一条 / 最后一条有文字的输入。
2. **系统消息**：
   - agent 正在干活时（本卡刚开，或最近一次回复带调用），系统消息是卡片里的 `system message` 步骤。
   - 否则开一张来源为 `system message` 的自动卡片。冻结副本里，这类大多是后台任务结束通知 `[Message] … finished with result` 和 `Reminder: work efficiently`。
   - 有文字的系统消息写成 `user / other`：可以搜到，但不计入回合。
3. **错误与异常记录**：
   - `ERROR_MESSAGE` 是失败的 `API error` 步骤；它是卡片最后一步时才变成 `TurnEnd::ApiError`，因为 agy 一般会随后重试。
   - 未知类型以类型名作为步骤名。
   - 没有调用在等的 `GENERIC` 是一个 `tool result` 步骤。
   - `media[]` 在结果后面写成 `[mime: 文件名]`。
4. **调用配对**：一个结果配给最近一次 `PLANNER_RESPONSE` 里最早还没有结果的调用。新的 `PLANNER_RESPONSE` 会换掉还在等结果的调用；中间夹着的系统消息和错误不打断配对。
5. **改动的文件**：`files_touched` 只算成功的 `edit_file` / `write_file` 的 `args.Path`。还在跑（`RUNNING`）、失败、没等到结果的都不算，也不从命令文本里猜路径。
6. **无日志时的回退**：日志里还没有任何输入（空日志、只有系统消息的子会话）时，回合数为 0，首末 prompt 沿用 P1 的规则（`preview` / `history.jsonl`）。
7. **读取位置**：
   - 记下路径、大小、`mtime_ns`、inode、读到的偏移，以及偏移前 4 KB 的 FNV-1a 哈希和到此为止的事实。
   - 大小和修改时间都没变时不打开文件。
   - 同一个 inode、文件不短于读取位置、哈希也对得上时接着读，否则整份重读。
   - 写了一半的末行留到下次再读。
8. **C8**：已删除行只要扫描时还找得到日志，就带上日志路径，读取器为 `AgyTranscript`。日志也没了才只剩持久库里的事实，并清掉它的消息行。
9. **只剩历史的行**：有 `history.jsonl` 后续提示、但没有日志的行用 `Reader::AgyHistory`；它的 `unreadable()` 仍然给出原因（Deleted / NoTranscript），说明为什么只剩提示。
10. **决定 8 的落实**：
    - `asm stats` 的 Claude 消息数要减去 agy 的行，否则 b 遍会从 18 变成 38。
    - `asm favorite` 遇到 agy 的读取器照旧报错拦下。
    - app 状态栏的总消息数包含 agy 行：那是全部来源的总和，算正常。
11. **app 的临时挡板**：两个新读取器映射成 `Unsupported`，FTS 目标去掉 agy，详情面板就不会打开它读不了的会话。

## 四、交给协调者

1. **app `search.rs::text_search`**：FTS 目标里过滤掉了 agy 行。agy-p2-search 接入后要去掉这个过滤，并把测试 `a_text_search_leaves_agy_conversations_out_until_the_detail_reads_them` 改成「能搜到」。
2. **app `model.rs::SessionRow::from_summary`**：`AgyTranscript | AgyHistory → Unsupported` 是临时映射，agy-p2-app 要删掉。`an_agy_row_says_why_it_cannot_be_read_in_antigravity_s_words` 里断言 `AGY_UNREADABLE` 的两处届时也要改。
3. **收藏快照（agy-p2-fav）**：`Carrier::Favorite` 且带 `snapshot` 的行，`reader()` 已经返回 `AgyTranscript`，但 `agy_log()` 只给扫描时找到的 `transcript_path`。快照里的日志路径和 `export_source()` 要由 agy-p2-fav 补上。
4. **SCHEMA_VERSION 升到 26**：app 和 `asm` 的索引第一次打开时会整库重建。这是预期行为，账本不受影响。
5. **P1 fixture 的连带变化**：`a_sub` 的 `first_prompt` 现在来自它的日志（`hello`），没有测试断言旧值。
6. **根 `AGENTS.md`「当前状态」**还没写 P2 reader 完成，`kb/docs/product-prd.md` 的状态表也没动，都是协调者的文件。
7. **`kb/known-issues.md` 第 14 行的偶发用例**在这次全量 `make test` 里又挂了一次（`apart=true`，流式送来的两行没显示出来），单独重跑 6/6 通过。原因没查，也不在本任务范围内。

## 五、给 agy-p2-search / agy-p2-app 的接口

以下逐项照代码核对过。

### `agy::conversation`

- `read_conversation(path, Option<&Matcher>) -> Result<Conversation, Unreadable>`：
  - 读 `path` 这份日志，按 `matcher` 标出命中。
  - 文件不存在返回 `Unreadable::Gone`，其他 IO 错误返回 `Unreadable::Unavailable(原因)`。
- `read_conversation_scoped(path, &Matcher, &dyn Fn(MatchRole, &str, &str) -> bool)`：
  - 只在回调认可的文字上标出命中。回调收到的参数是 role、label、全文。
  - label 的取值：

    | 文字 | role | label |
    |---|---|---|
    | prompt、自动卡片的提示、`system message` 步骤的文字 | `User` | `""` |
    | 回复和进度文字 | `Assistant` | `""` |
    | 思考 | `Assistant` | `thinking` |
    | 调用输入 | `Tool` | `tool_use:<工具名>` |
    | 调用结果，以及 `tool result` / `API error` / 未知类型步骤的文字 | `Tool` | `tool_result` |
    | API 错误结尾 | `Tool` | `error` |
- `read_transcript(path, id) -> Result<TranscriptExport, Unreadable>`：
  - 精简导出，和 `transcript::read_transcript` 同一格式。
  - 每个编号回合写 `<user>`，空的也写。
  - 自动卡片不写提示；卡片里 agent 什么都没做时整张不写。
  - 工具计数只算真实调用。
- `conversation_from_history(&AgyDir, id, Option<&Matcher>)`：
  - 用 `history.jsonl` 里这个会话的后续提示，每条一张编号卡片。
  - 时间无效的卡片 `ts` / `last_ts` 为 `None`。
  - `history.jsonl` 读不了时返回 `Unreadable::Unavailable`。
- `tool_input(&ToolCallRecord) -> Vec<(ToolLineKind, String)>`：调用输入按卡片的显示方式分行，供扫描搜索用。
  - 顺序：`toolSummary` 作为 `Description`，`CommandLine` 作为 `Command`，其余参数按 agy 写的顺序作为 `Field(名字)`。
  - 值经 `search::regex::stringify` 转成文字。
- 常量（步骤名 / 自动卡片来源）：
  - `SYSTEM_STEP = "system message"`
  - `ERROR_STEP = "API error"`
  - `RESULT_STEP = "tool result"`
  - `SYSTEM_ORIGIN = "system message"`
  - `AUTO_ORIGIN = "automatic"`
- 卡片的形状：
  - 编号卡片的 `number` 从 1 起；自动卡片 `number = None`，有 `origin`，文字放在 `prompt`（和 Claude 一样）。
  - 每一步都是 `StepKind::Text` / `Thinking` / `Tool(ToolCall { name, arg, input, result })`；工具名是日志里的原名，`arg` 来自 `transcript::tool_arg`，`input` 来自 `tool_input`。系统消息、错误、孤立结果、未知记录也是 `Tool` 步骤，名字是上面的常量或类型名，没有 `input`，文字在 `result`。
  - 结尾是 `Completed`、`NoReply`、`InProgress`（最后一张卡片调用之后没有回复）或 `ApiError { ts, text }`。
  - `Conversation::skipped_lines` 是跳过的坏行数；`attachments` 为空；`duration_ms` 为 `None`。

### `agy::transcript`

- `complete_lines(&[u8]) -> (Vec<(offset, &[u8])>, rest_start)`：
  - 返回每个完整行的偏移和字节，不含 `\n`，去掉行尾的 `\r`，跳过空白行。
  - `rest_start` 是最后一个 `\n` 之后的位置。
- `Line::parse(&[u8]) -> Option<Line>`：不是 JSON 对象时返回 `None`。
  - 公开字段：`kind: LineKind {UserInput, Planner, Generic, System, Error, Other(String)}`、`step`、`ts`（ms）、`content`、`thinking`、`model`、`tool_calls: Vec<ToolCallRecord { name, args: Map }>`、`status`、`error`、`media: Vec<Media { mime_type, uri }>`、`input_tokens` / `cache_read_tokens` / `output_tokens`。
  - 文字方法：`prompt()` 去掉包装，`system_text()`，`reply()` / `thought()` 是去空白后的非空文字，`result_text()` 是结果加上 media 行，`other_text()`。
  - 状态方法：`failed()`、`running()`。
  - `message_rows(offset, len)` 生成索引行。
- 其他函数：
  - `user_request(&str)`、`system_message(&str)` 是 `prompt()` / `system_text()` 背后的剥离规则，可以单独调用。
  - `tool_arg(&ToolCallRecord)` 生成一行预览（规则见 data-format §6.2）。
  - `written_file(&ToolCallRecord)` 返回 `edit_file` / `write_file` 的 `Path`。
- `Pending<T>`：`planner(calls)` 换掉还在等结果的调用，`result()` 取出最早的一个，`is_empty()`。扫描搜索要和回合卡配得一样，就用它来配对。

### 索引里的 agy 消息行

- `address = 'offset'`：`byte_offset` / `byte_len` 是这一行在日志里的起点和长度（不含 `\n`）。
- `uuid = agy:<step_index>:<p|s|t|r>`：`step_index` 缺失时用 `@<偏移>`；`p` 是 prompt，`s` 是系统消息，`t` 是思考，`r` 是回复。表里 `uuid` 没有唯一约束。
- 各类行的 role / kind：

  | 行 | role / kind |
  |---|---|
  | prompt（每条 `USER_INPUT` 一行，空文字也写） | `user / prompt` |
  | 有文字的系统消息 | `user / other` |
  | 思考 | `assistant / thinking` |
  | 回复（含带调用的进度文字） | `assistant / reply` |

- 回复和思考行带 `model`、`input_tokens`、`output_tokens`。`ts` 来自 `created_at`，缺失时为 0。
- 调用、结果、错误、未知记录不进索引，扫描搜索要从日志里读。
- `Db::message_count(Some(Provider::Agy))` 是 agy 行的数目；`Some(Provider::Claude)` 已经去掉 agy 的行。

### `model` 与扫描报告

- `Locator::reader()`：
  - 有日志（含 C8）或收藏快照：`Reader::AgyTranscript`。
  - 没有日志但有 `history.jsonl` 后续提示：`Reader::AgyHistory`。
  - 其余：`Reader::Unsupported`。
- `Locator::agy_log() -> Option<&Path>`：`AgyTranscript` 时返回扫描找到的日志；只有收藏快照时为 `None`（见第四节第 3 条）。
- `Locator::export_source()`：有日志时返回 `ExportSource::Agy(日志路径)`。
- `Locator::unreadable()`：`AgyTranscript` 时为 `None`；其余已删除行为 `Deleted`，其他行为 `NoTranscript`。文案走 `unreadable_reason()` / `reason_for(Provider::Agy)`。
- `Locator::record_file()` 对 agy 行为 `None`，Claude 的读取器不会误读 agy 日志。
- `AgyScanReport` 的日志计数：
  - `transcripts_full` 是从头读的份数。
  - `transcripts_appended` 是接着读的份数。
  - `transcripts_counted` = 前两者之和；大小和修改时间都没变的日志不打开，不计入。
  - `transcript_rows` 是写出的消息行数。

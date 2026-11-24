---
created: 2026-11-23
tags:
  - codex
  - agent-session-manager
  - plan
---

# 搜索、阅读、导出和收藏 Codex 对话

## PRD

本期对应[总计划](index.md) P2，依赖[发现与恢复](sessions.md)。

### 找到原话并阅读上下文

沿用会话表中的文本、正则、角色、标签和大小写选项。结果呈现命中片段，选中后跳到对应回合；切换命中可定位到用户原话、回复、可读推理摘要或工具输入输出，以各搜索模式支持的范围为准。详情能区分中间进展、最终回复、工具结果、压缩和中断。仅剩历史时显示保存的输入。

### 导出与收藏

详情与导出按相同的对话顺序阅读。收藏后在收藏列表中可找到，原件被清理后仍可搜索、定位和导出；取消最后一份副本沿用应用的确认流程。恢复能力由 P1 的规则决定。

### 验收标准

- R1 对含用户输入、进展、工具、最终回复的会话，回合数、首末输入、命中片段、跳转卡片和导出指向同一份内容。
- R2 中英文、转义字符、多次同名工具调用和压缩前后的搜索都能定位；推理仅显示本地可读摘要。仅存输入历史时可打开历史卡。
- R3 收藏、迁移收藏目录、原件消失、重启、取消最后副本都能按原有操作完成。来源同名或 ID 碰撞时操作只作用于选中记录。
- R4 Codex 的搜索和打开详情不让 Claude 的搜索变慢；Codex 自己的耗时在本期量出并记录，超出产品目标的场景写明原因。

## Tech Design

### 对话只读历史库

当前 `claude/conversation.rs::read_conversation`、`transcript.rs::read_transcript_with`、`search/regex.rs::scan_sessions` 和 `search/scan.rs` 都直接解释 Claude 记录。Codex 在 core 新增一个按线程顺序产生回合及条目的读取器，供索引、扫描搜索、详情、导出和收藏共用。它只读历史库的 `thread_turns` 与 `thread_items`，不解析 rollout 里的对话记录（理由见总计划「每种事实只取一种载体」）。输出用 `model.rs` 的 Conversation、Turn、Step、Reply 等现有展示类型，新增字段只承载目前表示不了的来源或锚点。Claude 的记录过滤和输出保留原路径。

线程不在历史库里时（本机 687 条里没有这种情况），对话不可读，详情显示元数据并说明原因。

读取规则：

- 回合：`thread_turns` 按 `rollout_ordinal` 排序；`status` 实测有 `completed`、`failed`、`interrupted`、`inProgress`，后三种保留并标出状态，`error_json` 作失败说明。
- 历史库的回合和 ASM 的回合不是一一对应：1563 个回合里，191 个含不止一条 `userMessage`（回合进行中追加的输入），40 个一条也没有。ASM 沿用自己的规则，每条 `userMessage` 开一个编号回合，保持「`kind = 'prompt'` 的行数就是回合数」；没有用户输入的 Codex 回合显示成 AUTO 卡，不占编号（[M4 总 plan](../2026-10-26-m4-detail-panel.md) 的概念）。Codex 回合的状态标在它最后一个 ASM 回合上。
- 条目：`thread_items` 按 `rollout_ordinal` 排序，用 `turn_id` 归到回合；`item_json` 按 `item_type` 解释。保留未结束的回合和缺部分条目的回合。
- fork：历史库没有物化父线程的前缀，fork 线程的条目从 `history_base.end_ordinal_exclusive` 之后开始（实测 4 个 fork 都是这样）。读 fork 时先取父线程里序号小于这个值的条目，再接自己的；父线程本身是 fork 时递归，查环。缺父线程时提示历史缺段，继续显示自身记录。fork 关系来自 P1 存下的 `history_base`。
- 压缩：`contextCompaction` 是独立条目，显示为压缩标记；用户输入数不因它增加。

条目类型（实测 13 种）与展示：

| `item_type` | 可读字段 | 展示 |
|---|---|---|
| `userMessage` | `content` 的分段，类型有 `text`、`skill`、`localImage` | 开回合的用户输入；`skill`、`localImage` 显示为附带项，不算正文 |
| `agentMessage` | `text`、`phase`（`commentary` / `final_answer`） | 中间进展或最终回复 |
| `reasoning` | `summary`、`content` | 只显示可读摘要 |
| `commandExecution` | `command`、`cwd`、`aggregatedOutput`、`exitCode`、`status` | 工具调用与输出 |
| `fileChange` | `changes`、`status` | 文件改动；「改过的文件」只从这里和成功的结构化结果取，不从命令文本推断 |
| `mcpToolCall` | `server`、`tool`、`arguments`、`result`、`error` | 工具调用，保留真实工具名 |
| `webSearch` | `query`、`results` | 工具调用 |
| `collabAgentToolCall`、`subAgentActivity` | `prompt`、`receiverThreadIds`、`agentThreadId` | 子线程调用，可跳到对应会话 |
| `plan` | `text` | 计划卡 |
| `imageView`、`sleep`、`contextCompaction` | `path`、`durationMs` | 一行标记 |
| 其他 | 无 | 保留类型名和能读出的文字，不让整条线程读取失败 |

历史库的 `userMessage` 只含用户实际输入，注入的项目指令、开发者消息和环境上下文不在其中（实测 2675 段文本没有一段以标签开头），所以不需要按包装标签去识别。

### 接到现有入口

1. `messages.kind` 继续用 prompt / reply / thinking / other：`userMessage` 是 prompt，`agentMessage` 是 reply，`reasoning` 的摘要是 thinking，真实用户回合、首末预览与搜索共用这个判定。Codex 的锚点是逻辑地址（回合 ID、条目 ID、条目内的段序号），和 Claude 的字节偏移显式区分；`messages` 表为此加地址类型和逻辑地址列。FTS 使用 ASM 的 `messages.id`，点击命中由线程、回合、条目、段解析；重扫使位置失效时重新匹配。
2. 索引的增量：历史库每条线程有 `thread_history_projection_state.next_rollout_ordinal`，条目有 `updated_at_ordinal`。索引存下每条线程上次读到的序号，只读之后新增或更新过的条目；序号回退或线程在投影表里消失时，整条线程重读。
3. UI 文本搜索走 `search/fts.rs`，不变。正则走 `app/src/search.rs` 的会话流（core `regex::scan_targets`，两种来源按会话分批并行），CLI 的 `search/sessions.rs` 与 `search/scan.rs` 仍分别处理索引与工具扫描（这一期只答 Claude）。搜索请求带 Codex 行的历史库视图，Codex 线程在 core `search/codex.rs` 里按范围分两条路（决定 19）：
   - **不带 Tools 范围**：读 ASM 索引里这条线程的 `messages` 行（prompt、reply、thinking，fork 含前缀），行之后、Codex 投影里还没进索引的条目从历史库按序号分页补读，接在行后面。行只在它们仍是「现在读历史库会得到的结果」时才用：索引读的是同一个视图、没有补出的回合、fork 的祖先部分没变，索引读到的序号之前自己的条目数相同、没有条目在那之后改过、回合也相同（`index::codex_history::current_rows`），Codex 的投影也没有退到这个序号之前；补读时遇到属于旧回合的迟到条目也算不成立。不成立、索引里没有这条线程、或查索引出错（如重建前后缺表）时，整条线程改读历史库，结果不变，只是慢。真实数据上 693 条线程全部走索引行，7 个查询的结果与读历史库逐条相同。
   - **带 Tools 范围**：工具条目不进索引，仍按线程从历史库分页读 `item_json` 再匹配。
   
   两条路都在页与页之间看取消，命中带逻辑地址，顺序是阅读顺序。读不了历史库、或历史库已没有这条线程的计入「读不了」。Claude 的字节预过滤不用于 Codex。app 的固定工具标签加上 Codex 的条目类型。
4. `app/src/store.rs` 的 reader 接受会话定位器，表格和 Usage 继续使用独立 ReadLane、seq 与 Matcher；`conversation.rs`、`turn_cards.rs` 维持回合行表、文本选择与命中切换。导出和范围阅读从同一条目流生成 `TranscriptExport`，保持 Claude 的无选项逐字输出。纯 history 输入保留现有 History 的搜索范围与卡片行为。
5. `favorites.rs` 现有路径及迁移依赖 `FavoritesDir::claude`。保留已有 `favorites/claude/`；新增 `favorites/codex/<thread-id>/`，以 staging 原子发布带版本的 manifest 和自包含内容：该线程在历史库里的回合与条目（fork 固化可见前缀，需要的子线程按身份保存）、元数据、rollout 文件的副本（明文或压缩原样复制，留作 P3 的用量依据）。禁止复制整个历史库。快照供阅读，读取器对快照和历史库用同一套条目解释。迁移、冲突处理、失败回滚、最后副本提示、移到废纸篓按来源和原始 ID 工作，复用现有入口。

### 正则搜索的速度

Claude 的正则靠 mmap、字节预过滤和并行，2 GB 记录文件 260–530ms。Codex 的条目在 SQLite 里：本机 486 MB 条目 JSON，单连接顺序读一遍 2.3 秒（实测，大半是磁盘读），其中 449 MB 是 `commandExecution` 的输出。照搬「全读一遍」达不到 500ms。

候选做法按代价从低到高是：(1) 不带 Tools 范围只读 `userMessage`、`agentMessage`、`reasoning`；(2) 多个只读连接按线程分片并行读；(3) 把工具条目的文本存进 ASM 自己的索引旁文件。实测（`codex-fz`，693 条有对话的线程，历史库 723 MB，release，详见 `kb/sessions/2026-11-24-cdx-p2-search.md`「四」「十」）：

- (1) 省不下读盘：`item_type` 存在 `item_json` 之后，按类型过滤时 SQLite 仍要顺着大条目的溢出页走，第一次读（页不在系统缓存里）磁盘实读 603 MB。(1) + (2) 热缓存 218–233 ms，第一次读 0.78 s，超过 500 ms。
- 所以不带 Tools 范围改读 ASM 索引的消息行（决定 19，见上一节第 3 条），第一次读的磁盘实读降到约 52 MB：热缓存 43–46 ms（4 个查询的中位数），第一次读 96–119 ms（3 个查询各 3 次，每次是索引和历史库的新克隆），都在 500 ms 内。
- 带 Tools 范围仍是 (1) + (2)（每个 rayon 工作线程一组只读连接，本机 10 组）：热缓存 385–422 ms（4 个查询的中位数），第一次读 1.04 s（`解析器`，首个结果 67 ms 就交给界面）。第一次读超过 500 ms 记入 known-issues，留到 P4 的性能验收再看；(3) 不做。
- Claude-only 的搜索耗时在本期前后没有可测的变化：在只有 Claude 数据的索引上，两版交替量（app 的 debug 构建，中位数，本期对本期前的 e0261be），文本 5 个查询 9–44 ms 对 9–45 ms，正则 309 ms 对 297 ms、带 Tools 328 ms 对 325 ms，差别在两版各自的波动之内，命中数相同。

### 实施与验证

- [x] 先做 R1、R2 行为样例：fixture 历史库含全部 13 种条目、缺末条的回合、同句两次的用户输入、并行工具结果逆序、失败与中断的回合、fork 与缺父、不认识的条目类型。给出预期回合及命中位置，断言索引、直接扫描、阅读、导出一致。
- [x] 接入读取器、索引增量、两条搜索路径、两条读取通道与导出；测试扫描中切行、改词和新内容追加后跳转（R1、R2）。
- [x] 量正则搜索并定方案；同一查询下量 Claude-only 的搜索耗时，确认没有变慢（R4）。
- [x] 先写收藏失败、重试及同 ID 双来源测试，再接桌面、CLI 共用的收藏操作。删除状态库和历史库里的线程后，只用快照搜索、打开、按回合导出及迁移，核对内容（R3）。

### 风险与待定

- 历史库的条目格式没有公开说明，`item_json` 的字段随 Codex 版本变化。每种类型只取上表列出的字段，缺字段时降级为显示类型名。
- 投影滞后在本机没有观测到，但正在写入的线程可能有瞬时滞后。下一次扫描会补上；详情打开时如果线程正在运行，标明内容可能不是最新。
- 导出口径（2026-11-24 验收时定）：R1 的「导出指向同一份内容」指同一回合的输入与最终回复。精简导出和 Claude 一样不含中间进度文本（`kb/notes/2026-10-10-transcript-reader.md` 第 3 条），而进展能被搜到；要看搜到的进展用阅读选项，CLI 的 `transcript --grep` 在 [P4](cli-parity.md) 接上 Codex。

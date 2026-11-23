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

沿用会话表中的文本、正则、角色、标签和大小写选项。结果呈现命中片段，选中后跳到对应回合；切换命中可定位到用户原话、回复、可读推理摘要或工具输入输出，以各搜索模式支持的范围为准。项目指令和环境说明与用户实际输入分开。详情能区分中间进展、最终回复、工具结果、压缩和中断。仅剩历史时显示保存的输入。

### 导出与收藏

详情与导出按相同的对话顺序阅读。收藏后在收藏列表中可找到，原件被清理后仍可搜索、定位和导出；取消最后一份副本沿用应用的确认流程。恢复能力由 P1 的规则决定。

### 验收标准

- R1 对含用户输入、指令、进展、工具、最终回复的会话，回合数、首末输入、命中片段、跳转卡片和导出指向同一份内容。多份事件描述同一条消息时只显示一次。
- R2 中英文、转义字符、多次同名工具调用和压缩前后的搜索都能定位；推理仅显示本地可读摘要。仅存输入历史时可打开历史卡。
- R3 收藏、迁移收藏目录、原件消失、重启、取消最后副本都能按原有操作完成。来源同名或 ID 碰撞时操作只作用于选中记录。

## Tech Design

### 一份阅读模型，两种原始载体

当前 `claude/conversation.rs::read_conversation`、`transcript.rs::read_transcript_with`、`search/regex.rs::scan_sessions` 和 `search/scan.rs` 都直接解释 Claude 记录。Codex 在 core 新增一个按线程顺序产生回合及条目的读取器，供索引、扫描搜索、详情、导出和收藏共用。适配器输出线程/回合/条目身份、顺序、种类、文本、工具调用 ID 和可选原始位置。用 `model.rs` 的 Conversation、Turn、Step、Reply 等现有展示类型，新增字段只承载目前表示不了的来源或锚点。Claude 的记录过滤和输出保留原路径。

| 投影 | 条目选择及边界 |
|---|---|
| SQL 历史 | 读 `thread_turns` 与 `thread_items` 按 rollout_ordinal 排序，按 turn_id 关联，对同 item_id 采用当前版本。保留未结束的回合和缺部分条目的回合。取 userMessage、agentMessage 的 phase、reasoning 的可见摘要、commandExecution、fileChange、mcpToolCall、协作和 compaction。新增 item 类型保留类型及可读文字，二进制附件显示摘要。 |
| 当前 rollout | `event_msg.item_completed.item` 在本机用 UserMessage / AgentMessage / CommandExecution 等命名，字段与 SQL 的 camelCase 不同；两者转成同一种条目。`turn_context`、task_started/complete/aborted 决定边界和结束状态。相同 item 在 SQL、完成事件与 response_item 中只取一次。同一回合中 SQL 已投影部分以稳定 ID 对齐，剩余未投影尾部再从 rollout 补齐。 |
| 旧式或缺项 rollout | 回退到 `response_item.message` 的 role、phase、content，reasoning.summary，以及 function/custom tool call 与 output；有 user_message/agent_message 镜像时按整回合选择表示。按 call_id 配对调用和结果。没有跨格式 ID 时选该回合一种权威表示，避免按文本去重误删两次真实的相同输入。旧格式靠单独的版本样本验收。 |
| fork / 压缩 | 本机观测到 `history_base.thread_id/end_ordinal_exclusive/end_byte_offset`。优先使用已物化的回合；引用型 fork 仅读取父线程的有界前缀，再接自己的新条目，查环并阻止重复前缀。缺父来源时提示历史缺段，继续显示自身记录。压缩是独立事件，用户输入数不因摘要重放增加。 |

注入的项目指令、开发者消息和环境上下文归为辅助文本。优先用结构化 UserMessage 和 turn 关联识别实际输入。旧格式依靠可验证的包装和位置判断；用户亲自引用相同标签或连续发相同的文字应各自保留。工具保留真实工具名；文件改动优先解析结构化 changes 或成功的 patch 结果，仅有命令文本时不推断已经改过文件。

### 接到现有入口

1. `messages.kind` 继续用 prompt / reply / thinking / other；真实用户回合、首末预览与搜索共用判定。rollout 有 byte offset；SQL-only 用逻辑条目顺序作锚点，显式区分地址类型。为一条记录内多个可搜部分保留子序号。FTS 使用 ASM 的 `messages.id`，点击命中由线程、回合、条目、部分解析；压缩或重扫使位置失效时重新匹配。
2. UI 文本走 `search/fts.rs`；正则走 `app/src/search.rs` 的会话流；CLI 的 `search/sessions.rs` 与 `search/scan.rs` 仍分别处理索引与工具扫描。搜索请求携带来源定位器，允许扫描 SQL-only 与收藏；SQL 短事务按线程/页读取，支持取消。预过滤只在能证明无漏报的编码上启用；SQL 的转义、工具参数的嵌套字符串、Unicode 和短词必须有对照用例。扩展 app 的固定工具标签以支持 Codex 实际工具名。
3. `app/src/store.rs` 的 reader 接受会话定位器，表格和 Usage 继续使用独立 ReadLane、seq 与 Matcher；`conversation.rs`、`turn_cards.rs` 维持回合行表、文本选择与命中切换。导出和范围阅读从同一条目流生成 `TranscriptExport`，保持 Claude 的无选项逐字输出。SQL-only 走只读连接；纯 history 输入保留现有 History 的搜索范围与卡片行为。
4. `favorites.rs` 现有路径及迁移依赖 `FavoritesDir::claude`。保留已有 `favorites/claude/`；新增 `favorites/codex/<thread-id>/`，以 staging 原子发布带版本的 manifest 和自包含内容。保存所选线程的完整可读内容、元数据和可得用量及归属；SQL-only 导出该线程的投影，引用型 fork 固化可见前缀。需要的子调用按身份保存，禁止复制整个共享历史库。快照优先供阅读；原件路径单独保留作恢复/更新用量依据。迁移、冲突处理、失败回滚、最后副本提示、移到废纸篓按来源和原始 ID 工作，复用现有入口。

### 实施与验证

- [ ] 先做 R1、R2 行为样例，三种表示同一段对话，另加缺末条、同句两次、并行工具结果逆序、SQL-only、fork 与缺父。给出预期回合及命中位置，断言索引、直接扫描、阅读、导出一致。
- [ ] 接入两条搜索路径、两条读取通道与导出；对同一查询比对预过滤开/关的结果，测试扫描中切行、改词和新内容追加后跳转（R1、R2）。
- [ ] 先写收藏失败/重试及同 ID 双来源测试，再接桌面、CLI 共用的收藏操作。删除原件和两份外部库后，只用快照搜索、打开、按回合导出及迁移，核对内容和用量归属（R3）。

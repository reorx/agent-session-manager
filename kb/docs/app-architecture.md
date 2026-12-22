---
created: 2026-09-28
updated: 2026-12-22
tags:
  - architecture
  - threads
  - store
  - search
  - persistence
  - agent-session-manager
---

# 运行时架构

写给要改数据流的人：索引扫描、用量与自动扫描、搜索、详情数据的读取、视图状态的保存。回答三个问题：什么工作跑在哪条线程上，事件按什么顺序到达界面，改动时哪些规则必须保持以及原因。

本文只描述现状。界面组件的做法在 [gpui-kit 开发指南](gpui-kit-guide.md)，表结构与存储选型在 [数据层设计](data-layer-design.md)，各里程碑当时的实测与取舍在 `kb/notes/`。

## 线程

| 线程 | 持有 | 工作 |
|---|---|---|
| 主线程 | 全部行、过滤排序后的顺序、选中、视图状态、内存里的用量（`UsageData`）、菜单栏项（`resident::Resident`，GPUI 全局） | 渲染；过滤与排序；应用后台事件；算今天的费用；定时发起自动扫描；更新菜单栏项、执行它的菜单命令 |
| `asm-store` | 索引的读写连接（`Db` 自带用量账本的连接）、模型目录 | 读索引、扫描并写索引（同时记账）、读账本、读取模型窗口、收藏与目录迁移 |
| `asm-prices` | 价格目录请求队列 | 读配置和价格文件，判断是否应取价，用 curl 下载、合并并保存目录。只把结果和价格簿交回主线程，不开索引 |
| `asm-search` | 索引的只读连接 | 文本搜索查全文索引（Claude 和 Codex 的行一起）；正则搜索扫 transcript 文件；Codex 线程不带 Tools 时读本索引里的行（加上 Codex 之后新加的条目），带 Tools 时按页读 Codex 的历史库（每次扫描在 rayon 线程上各开一组只读连接：历史库和索引，扫完即关） |
| `asm-reader` | 读取 Codex 原线程详情或导出时开的历史库只读连接，构建 Codex 和 agy 回合卡时开的索引只读连接，生成周报时三份账本和索引的只读连接 | 读 Claude 记录文件、Codex 历史库或收藏包、agy 对话日志，以及相应来源的 `history.jsonl`，转换成回合卡并写导出的 TXT；生成并写出周报 HTML |
| `asm-live` | `LiveTracker`（各运行中会话记录文件末尾的状态）、herdr 的路径 | 每 15 秒读 Claude 的 pid 文件和记录末尾，装了 herdr 再跑 `agent list`；收到请求时切 herdr 的 pane。不碰索引和账本 |
| rayon 线程池 | 无 | 扫描时并行解析文件，正则搜索时并行扫文件和 Codex 线程 |

界面向后台线程发请求，后台线程用事件回应。两个方向都是无界队列，发送方不等待接收方。主线程给每条后台线程配一个接收任务。

这样划分的原因：

- **一个连接只在一条线程上用，写索引的只有 store 线程。** 写者唯一就不需要锁，也不会出现两个写者互相等待。解析是并行的，写库在 store 线程的单个事务里完成。
- **搜索有自己的线程和连接。** store 线程一次只做一件事，一次冷扫描要 3–4 秒，搜索排在它后面的话输入时会卡住。索引是 WAL 模式，读和写可以同时进行。
- **读详情也有自己的线程。** 冷启动或 Rebuild 期间选中一行，对话可以立即读取。Codex 历史库在一次读取或导出期间单独只读打开，读取线程不依赖 ASM 的索引。线程由 `Store::spawn` 一起启动，事件走 store 的同一条通道。
- **两个来源在同一张表里。** Claude 的 session 和 Codex 的线程（行键 `codex:<uuid>`）都来自同一个索引，store 线程的 `Indexer` 带着 `CodexDir::from_env()`（`ASM_CODEX_DIR` > `CODEX_HOME` > `~/.codex`）。Source 过滤（All / Claude / Codex）是 `Filter.source`，两个视图共用；工具栏的 Source 下拉带三个计数（`AppRoot.source_counts`，不受 Source 本身影响），Kind 的计数只算选中的来源。Kind 下拉总是列出 Claude 的四种，Codex 的四种（Subagent / Exec / App server / Other）只在有这种线程或它被关掉时列出，所以只有 Claude 数据时界面和以前一样，只多一个 Source 下拉。Codex 的 `history.jsonl` 只记 TUI 的 prompt，exec / app-server / subagent 的 prompt 数常是 0：「没有 prompt」按 `SessionRow.has_input`（prompt 数 > 0，或 Codex 线程有首条 prompt）算，Codex 行 prompt 数为 0 时显示 `—`；最近活动时间未知（core 记成 `updated_at = 0`）时，表格的 Updated 和详情都显示 `—`，不显示 1970 年，排序仍把它当最旧的。没有工作目录的线程和 history-only 的行归进 `(unknown project)`，显示名是 `Unknown project`，不隐藏
- **agy（Antigravity CLI）是第三个来源（P1）。** 行键 `agy:<uuid>`，同一个索引；store 的 `Indexer` 带 `AgyDir::from_env()`（`ASM_AGY_DIR` > `ANTIGRAVITY_APP_DATA_DIR` > `~/.gemini/antigravity-cli`，`AppPaths.agy`），扫描报告的 `agy.written + agy.removed > 0` 同样算「有改动」。Source 下拉多一项 Antigravity（`Source::Agy`，`state.json` 存 `"Agy"`；不认识的 source 值按 All 读，其余视图状态照旧，`settings.rs::lenient_source`），它只在有 agy 行或它正被选中时列出（`model.rs::offered_sources`），所以没有 agy 数据时界面和以前一样。Kind 与来源分开：agy 子代理是 Subagent，agy 删掉、只剩 `history.jsonl` 的是 History，其余 CLI。agy 行带 AGY 徽章。P3 起（agy-p3-app）用量照 Codex 显示：金额全部有价时照显示，只有正的已估金额带 `*`，其余 `—`；Ctx 按 agy 的窗口；状态栏合计跳过 owner 也显示着的子会话（互为 owner 的两行只跳一行：保留计入调用多的，一样多保留 key 小的），金额不全时带 `*`；Cost tab、Usage、Today 和菜单栏的规则见 [agy 数据格式](agy-session-data-format.md) §7.7。「没有 prompt」对 agy 行和 Codex 一样看首条 prompt（复核 C4）。项目别名只给非 Claude 行用，所以按目录名隐藏或选中的项目对 Codex 和 agy 的行一样生效。Conversation tab 只放一段说明（读不了或还不支持阅读的原因，都由定位器按 agy 的措辞给出：`Locator::unreadable_reason`），Metadata 列 agy 的事实（`SessionRow.agy_meta`：来源、事实从哪来、Kind、状态、Agent、子代理角色、父会话、深度、步数、工作区、日志路径、有没有会话库和输入历史）和恢复命令或原因
- **过滤和排序留在主线程。** 5488 行过滤加排序 0–1ms，10k 行排序 7ms，送到后台再传回来更慢，还多出一套同步问题。后台只做 SQLite 查询和文件扫描。

## 启动与扫描

store 线程启动后先自己走完一遍固定流程，然后才开始处理请求：

```text
读取模型窗口并打开索引 → 安装本地价格并按需重算 → 读出全部行 → 读出账本的全部用量 → 增量扫描 → 重读模型目录 → 记录或窗口有改动则再读一次全部行
```

它发给界面的事件：

| 事件 | 内容 | 界面的处理 |
|---|---|---|
| `Loaded` | 索引里的全部行 | 整表替换 |
| `Usage { full: true, codex, agy }` | Claude 账本的完整小时汇总，紧跟第一个 `Loaded`；可附 Codex 账本的独立更新，以及 agy 持久库的全部用量（`AgyUsageUpdate { full: true }`，只在持久库文件已经存在时读：读会新建它） | 替换 Claude 快照，按 Codex、agy 更新的标记合并（agy 存在 `AppRoot.agy_usage`，Claude 格式、以行键为键），再算今天的费用 |
| `Unpriced` | 初次读取用量后、每轮成功扫描后索引中无价的模型名 | 更新待查集合，在扫描结束后发 `Lookup` |
| `PricesApplied` | 重算结果或错误 | 刷新相关视图，按触发方式提示结果，允许下一次取价 |
| `UsageUnavailable` | Claude 账本读不到（例如账本版本比应用新），Codex 的更新可独立送达 | 没有可用的 Codex 用量时显示 `Today —` |
| `Progress` | 已处理与总文件数；安静的扫描不发 | 状态栏进度 |
| `Session` | 扫描刚写入的一行（新增或有变化）；安静的扫描等事务提交后才一起发 | 按 session id 新增或替换 |
| `Usage { full: false, codex, agy }` | 这次扫描写过的 Claude session 以及 Codex 的新旧 owner 或完整快照；agy 是这次写过的 agy 行和它们的 owner（不再是 owner 的给空条目），在 `ScanDone` 之前 | 按来源合并小时桶，刷新 Today、Usage、Active 和 Codex / agy 的 Cost |
| `CodexCost` | store 为 Cost 面板查询的计入调用，带 `lane`、`seq`、会话键 | 只更新还匹配的面板，在主线程计算换模型比较 |
| `AgyCost` | 同上，agy 行计入的调用（`Db::agy_counted_calls`：自己的加子会话的），由 `StoreRequest::AgyCost` 请求 | 只更新还匹配的面板，在主线程用 `cost::compare_agy` 算比较 |
| `ScanDone` | 扫描报告、消息数、索引大小、是不是安静的扫描（`quiet`） | 状态栏摘要（安静的扫描什么都没变时不改）；结束扫描计时 |
| `ScanSkipped` | 安静的扫描等不到索引或账本的锁，回滚了；在它之前这次扫描什么都没发 | 只结束扫描计时，界面没有反应 |
| `Conversation` | 读取线程读好的回合卡（`ConversationView`）或出错信息，带 `seq` 和读取 / 转换耗时 | 见下文"详情的读取" |
| `WeeklyReport` | 读取线程写好的周报（周、路径、一行摘要）或出错信息 | 用默认浏览器打开，或在看得见的地方说失败原因，见下文"详情的读取"表后的「周报的结果」 |
| `FavoriteChanged` | 收藏 / 取消收藏完成 | 通知提示；行沿 Session / Loaded 更新 |
| `ConfirmUnfavorite` | Codex 的原历史视图读不到，或 agy 已不再有收藏时那份日志，需要确认才移除快照 | 按来源写说明，弹原生确认框，确认后用本次快照标识发送 `UnfavoriteConfirmed` |
| `FavoritesDirChanged` | 新目录、迁移与跳过数 | 更新路径并通知 |
| `RebuildingRoots` | 配置的根目录变化 | 通知自动重建原因 |
| `Failed` | 出错信息 | 状态栏显示 |

不同情形下的顺序：

```text
热启动，文件没有变化
  Loaded(全部行) → Usage(全部) → Progress → ScanDone

热启动，有文件变化
  Loaded(全部行) → Usage(全部) → Progress / Session … → Usage(写过的) → ScanDone → Loaded(全部行)

冷启动（索引为空）
  Loaded(0 行) → Usage(全部) → Progress / Session … → Usage(写过的) → ScanDone → Loaded(全部行)

Rebuild
  Loaded(0 行) → Progress / Session … → Usage(写过的) → ScanDone → Loaded(全部行)
```

- 热启动在第一个 `Loaded` 到达时表格就可用，之后的扫描只是核对。本机 5488 个 session，从界面创建到行上屏 187–254ms，随后的增量扫描 0.07–0.66s
- 冷启动靠 `Session` 事件填表，首批行约 1.0s 出现，全部完成 3.6–4.0s，期间表格可以滚动和操作
- Index 菜单的 Rebuild 先清空索引，之后与冷启动相同，只是不重读账本（账本不随索引清空）；Scan for Changes 从"增量扫描"那一步开始，没有开头的 `Loaded`
- session 没有变化的扫描不发任何 `Session`；模型目录窗口也没变时，不触发最后的 `Loaded`，所以热启动时表格不会闪，搜索也不会重跑。Codex 线程的对话行变了（整条重读、追加、清空，`CodexScanReport::changed`）也算有变化：线程行没变，但索引里能搜到的内容变了，要靠这次 `Loaded` 让搜索重跑
- 启动时读取 Claude 数据目录下的模型缓存，每次扫描发完 `ScanDone` 后重读。只比较归一化后的窗口表，获取时间或无关字段变化不刷新；窗口变化（含文件损坏或删除导致回退）即使没有 session 改动也补发 `Loaded`。不监听缓存文件
- `Loaded { sessions, catalog, elapsed }` 把 `Arc<ModelCatalog>` 与整表一起交给主线程，主线程先替换目录再构造行；流式 `Session` 使用最近一次 `Loaded` 的目录。Claude 的 Ctx 比例、排序与 Metadata 都从目录窗口计算，目录变化无需重建索引。Codex 使用索引中最近一次主线调用的输入和有效窗口。

### subagent 的记录文件

扫描也看 subagent 的记录文件（`<session>/subagents/*.jsonl`），和 session 的记录文件走同一套增量记账，但只读其中每次 API 调用的 token 用量，算进它所属 session 的费用。进度条只数 session 的记录文件。

- **先写 subagent 的用量，再写 session 行。** 这样每个 `Session` 事件里的费用已经包含 subagent，一个 session 在一次扫描里只发一次
- **只有 subagent 变了的 session 也会发 `Session`。** 它自己的记录文件没变，扫描在最后重算它的费用再发出；这种扫描不触发最后的 `Loaded`（流出的行已经是准确的）
- **subagent 文件消失**：session 自己的记录文件还在，说明是单独删掉的，它的用量一起删掉、费用下降；记录文件也不在了，说明整个 session 被 Claude Code 清理，用量保留，和 session 自己的用量一样（钱已经花了）
- 冷启动多读约 200MB，耗时从 3.45–3.53s 变成 3.62–3.77s

### 事件成批应用

主线程的接收任务每次醒来先取一条事件，再把队列里积压的全部取走，整批只重算一次表格、只重绘一次。冷启动会流进几千条 `Session`，逐条重算会卡住界面；成批处理后只重算几十次。

### 扫描之后为什么要整表重读

扫描发现记录或模型窗口有改动时，`ScanDone` 之后会再发一次 `Loaded`，用索引里的最终结果与当前窗口替换整张表。记录改动需要重读的原因有三个：

1. **流出的行是写入那一刻的快照，可能不完整。** 已知的情况是项目路径滞后：一个没有工作目录记录的空 session 先于同项目的其他 session 写入时，它的项目路径还是未知的，界面只能显示编码后的目录名。同项目后面的 session 写入后索引里的项目路径才确定，但已经流出去的那一行不会再发一次
2. **它是搜索重跑的信号。** 扫描的全部写入在一个事务里，搜索线程的连接在事务提交前看不到新内容。重读发生在提交之后，界面收到它就知道可以重新搜索了
3. **代价很小。** 5488 行读出来约 25ms

流式事件只会新增或替换行，从不删除行。重读是表格里的行与索引重新完全一致的唯一时机。

Codex 的线程也走这条路：扫描报告的 `codex.written + codex.removed > 0` 和 Claude 的记录改动一样算「有改动」（`store.rs` 的 `changed`、`main.rs` 的 `scan_changed_nothing`）。Codex 删掉的线程（状态库里没了，`history.jsonl` 也没有它的 prompt）只有经过这次重读才会从表格里消失；Claude 那边什么都没变时也一样（`keyboard_tests.rs` 的 `a_thread_codex_deleted_leaves_the_table_after_a_scan`，去掉这条规则它就失败）。

## 用量与今天的费用

两份用量账本都在索引旁（Claude 为 `usage-ledger.sqlite`，Codex 为 `usage-ledger-codex.sqlite`）。store 在扫描时记账，主线程保留两份内存快照。

- Claude 在启动时发全量，扫描后按写过的 session 替换。Rebuild 后界面继续保留账本中的用量（`a_rebuild_does_not_drop_usage_the_ui_already_has`）。
- Codex 第一次读和账本有外部提交时发全量，其余竞争已由账本处理，store 只发本连接提交影响的新旧 owner。旧 owner 失去所有小时和客户端标量时收到空条目，界面清掉它的旧桶。同一次调用始终只进入一个 owner 的小时桶。
- 会话表状态栏按可见行合计。Codex 父子同时可见时，已归入父行的调用只计一次。子线程独有且无法计价的客户端标量仍使合计标为不完整。
- `roll_day` → `refresh_today` 在主线程合计两种来源的 `[今天 4:00, 下一个 UTC 整点)`。小时桶以 UTC 整点存放。全局的状态栏与菜单栏共用金额和覆盖口径。有 Codex 调用时，部分估价加 `*`，全部无法估价时显示 `—`。只有 Claude 调用时，显示原费用和未计价次数。
- **用量日**（`AppRoot::usage_day`，4:00 起）是会话表时间预设、日期选择器快捷项和今天的唯一依据。它不在 render 里算：`roll_day` 在收到用量或扫描结束、窗口激活、定时器醒来时检查，换了日就重新应用时间过滤（`set_range`），再重算今天。所以跨过 4:00 后，最迟到下一次检查（不超过 10 分钟）才换日
- `UsageUnavailable` 时状态栏显示 `Today —`。任一来源可读时继续显示能取得的汇总，开机等待账本时先隐藏 Today。

## Usage 视图

主窗口有两个视图（`AppRoot::view`，`model.rs` 的 `MainView`）：会话表和 Usage。切换只有一个入口 `AppRoot::set_view`（`⌃1` / `⌃2`、View 菜单、工具栏左端的 `Sessions | Usage`、状态栏的 `Today $…`、菜单栏菜单的 Open Sessions / Open Usage 都走它）。

- **Usage 的界面数据来自一份快照**（`usage_view.rs` 的 `UsageSnapshot`），由 `UsageSnapshot::build_mixed` 根据两个账本、查询、当前时间和时区生成。切到 Usage、`roll_day`、Project / Kind / Model / Source 变化、范围或指标变化时会调用 `refresh_usage`。会话表可见时直接返回；快照内容和上一份相同则复用。
- **过滤与会话表共用**。Project 和 Kind 按会话（Codex 按 owner），Model 按实际调用，Source 决定读哪份快照。Claude 模型名仍用 `pricing::normalize`；Codex 保留执行模型名。会话表在未启用 Active 时按主模型，Codex 缺少调用模型时用线程报告的模型。可用来源、项目和模型还可来自只有用量而没有会话行的 owner。会话表的 Updated、隐藏项目、空会话和收藏设置独立于 Usage 的统计范围。
- 混合来源和 Codex 的堆叠图按范围内已估金额选取最多六个模型，其余合计为 Other。仅 Claude 时沿用原模型家族分组。含 Codex 调用的合计显示计价覆盖，各费用桶还检查自身能否拆分。仅含 Claude 调用的合计沿用原格式，包括 By model 有已计价调用时的 `$0.00`。零调用的范围和有调用但全部无法估价的范围分别显示。
- **Usage 显示时不搜索**：扫描后的整表重读在 Usage 下只记下 `search_stale = Refresh`，在 Usage 里改过滤只记下 `Rerun`（取较重的那个）；回到会话表时 `set_view` 按记下的跑 `refresh_search` 或 `run_search`。原因是 Usage 每分钟扫一次，正则搜索一次可能要几秒，看不见的结果没必要跟着重跑
- **只属于会话表的动作在 Usage 下直接返回**：收藏（快捷键；抽屉头部的 ★ 是按钮）、Preview 1–4、隐藏项目、显示空 session、命中 / 回合跳转、正则 / 大小写开关。`⌘F` 先切回会话表再聚焦搜索框；Escape 在 Usage 下是 `usage_escape`（抽屉开着先关抽屉，否则 `leave_day` 退出点进去的那一天）；`⌘\` 在 Usage 下开关抽屉（`toggle_drawer`），没打开过 session 时不响应
- **点选某一天**（`drill_into_day`）只在多天的图上、那天有调用时生效，`range` 变成 `Day`，记下来的 `back` 是点之前的范围；Escape 或小标签的 ✕ 调 `leave_day` 回去。保存视图状态时 `Day` 存成 `back`

### 从 Usage 回到会话表

`drilldown.rs` 有三个入口（spec 在 `kb/plans/2026-11-16-usage-stats/usage-drilldown.md`）：

- **`reveal_session(id)`**：点 Usage 抽屉（见下节「Usage 抽屉」）里的标题；点「Most expensive sessions」的一行只在抽屉里打开它，不跳转。表格的全部行里没有它（`row_by_id`，记录和历史都没了）或它的项目被隐藏，就留在 Usage 弹通知。否则只放宽挡住它的：过滤由纯函数 `Filter::relaxed_for` 逐项算（Updated、Project、Kind、Model、Favorites、Empty sessions、Active；Active 开着时还要知道它在那些天里调用了什么，`CallsInRange`：一次都没有放宽 Active，只调用过别的模型放宽 Model）。搜索只在 `keeps_search` 说屏幕上的结果确定不会再变、而且有它时保留：搜索框里的词就是搜过的 `query`、`!search_pending`（这次搜索的第一批结果已经上屏；它不是「全部结果已返回」，正则扫描之后还会来，但只会添加命中，200 个的上限在搜索线程里，已上屏的命中不会被拿掉）、它在命中里，并且没有任何搜索要重跑：`search_stale` 为空（在 Usage 里改过 Project / Kind / Model 是 `Rerun`，扫描重读了表格是 `Refresh`，回到会话表都会重搜），这次跳转也没有放宽过滤。重搜的对象变多或数据变新，只留最新 200 个有命中的 session，旧结果完整不完整都保证不了它还在（usage-p4-rv R1.1）。否则清空搜索框并结束搜索（名字记作 `Search`），旧 `seq` 作废，迟到的结果被丢掉。表格在新搜索的第一批结果到达前一直留着旧命中，只看 `hit(id)` 会被旧命中骗过（R1）。放宽了什么就通知什么。先把 `wanted_id` 设成它，过滤变化途中选中别的行、或启动时还在等的选中，都让给它。然后切到会话表、选中、`scroll_to_row`（已经选中的行 `select_row` 不滚）、焦点给表格
- **`show_active_sessions(project)`**：项目行的 `↗`（`Some(key)`）或 Sessions 卡的 `↗`（`None`，Project / Kind / Model 不动）。把 Usage 当前范围换成具体的起止用量日（`ActiveRange`）存进 `Filter.active`，Updated 改成 Any time，清空搜索，切到会话表，焦点给表格。Usage 按同样的 Project / Kind / Model 算到、表格却没列出的 session 数大于 0 就通知，并分开说多少个记录已被清理（没有行）、多少个被会话表的其他过滤挡住
- **`clear_active`**：工具栏 `Active … ✕` 标签，只清 `active`，焦点给表格
- **Active 下的 Model 按调用比**。活动集合由两个账本按 Source 和调用模型计算，使用完整行键（Codex 为 `codex:<thread-id>`）。更换范围、Source、Model 或收到用量更新会刷新集合；清掉 Active 后回到主模型。通知会说明记录已清理、被其他过滤挡住、项目被隐藏。

活动集合（`Arc<HashSet<SharedString>>`）由 `AppRoot` 交给表格 delegate（`set_active_ids`）。`Filter` 持久状态只含范围相关条件，`passes_filters` 检查行键是否在临时集合里。`apply_filter` 先给集合再设置过滤；`on_store_events` 收到用量后经 `sync_active_ids` 更新，集合变化时按扫描刷新规则选中和重搜。行内的 `↗` 自己处理点击并调用 `cx.stop_propagation()`。

### Usage 抽屉

点「Most expensive sessions」的一行不离开 Usage：右侧开一个抽屉，里面是和会话表详情面板同一个组件（`detail.rs` 的头部加 Metadata / Conversation / Cost 三个 tab）。点抽屉的**标题文字**才走 `reveal_session` 回会话表。状态在 `usage_drawer.rs` 的 `UsageDrawer`（`AppRoot.usage_drawer`）：`session`（关了也留着，`⌘\` 再开）、自己的 `DetailState`、`seq`、`open`、自己的 `ResizableState`（宽度单独记，默认 `DETAIL_W`，可拖 360–1200）。不写进 `state.json`，重启不恢复；两个视图来回切时保留。

- **按视图取面板，不另写一套绘制。** 两个视图不会在同一帧渲染，监听器也只在看得见的元素上触发，所以渲染代码用 `AppRoot::shown_session()` / `shown_detail()` / `shown_detail_mut()`：`Sessions` 返回 `selected` 和 `detail`，`Usage` 返回抽屉的 `session` 和 `detail`。`render_detail`、头部和按钮、`render_metadata` / `render_files` / `resume_value`、`turn_cards.rs` 的全部绘制函数和它们的监听器、`set_detail_tab` 都走这组访问器。
- **跟会话表选中绑定的逻辑继续直接用 `self.detail` / `self.selected`**：`select_row`、`relocate_selection`、`show_conversation`、`sync_projection`（状态栏的换模型预估只看会话表面板）、`step_hit` / `step_turn`、`first_frame_probe`（Usage 下不画）/ `detail_timing`、各 autoplay。抽屉里没有搜索，读对话不传 matcher：没有命中标记、命中导航，`[` / `]` 的提示不显示。
- **读取走 `ReadLane::Usage`**（见「详情的读取」）。先用完整行键找会话行。有行时共享详情读取、可用操作和 Cost；只有 Codex 账本 owner 时打开其用量摘要，点标题时留在 Usage 并提示记录已清理。Claude 缺行继续用原有提示。焦点保留在 Usage。对话按读取序号与行键投递。
- **数据变化时更新抽屉**。`on_store_events` 的 `data_changed`（扫描、收藏）里 `refresh_drawer_row` 用 `row_by_id` 换掉抽屉的 `Arc<SessionRow>` 并重新调用 `actions::check`。Codex 的读取方式或历史视图变化时重读。行消失后保留原内容。
- **Codex Cost** 由 store 读取 `Db::codex_counted_calls`。每个面板以行键和独立的请求序号收结果；换目标模型用已有调用重算。新的 Codex 用量使比较结果失效，正在显示的面板会重读。
- **头部按钮作用于本面板的行**：都显式传 `Some(row.id)`（★ 走 `favorite_session(&row.id)`），不靠 `action_target(None)`（那是会话表选中的行）。抽屉里的提示不写快捷键，`⌘C` / `⇧⌘C` 只在 `DataTable` 的上下文里生效。Copy resume 在两个视图里都只有图标。抽屉头部多一个 ✕（`close_drawer`），标题是链接（悬停 accent 色加下划线，提示 `Show in session table`）。
- **键盘**：Usage 下 Escape 先关抽屉再退出点开的那一天（`usage_escape`），`⌘\` 开关抽屉；焦点始终在 `usage_view.focus`，关抽屉、开抽屉都调 `focus_view`。
- **布局**：抽屉挤占内容宽度，不做浮层（宽布局下 session 列表在右栏，浮层会盖住它，用户没法再点别的 session）。`usage-view` 的 div 里放 `h_resizable("usage-main")`，key context 和焦点不变。Usage 内容是否堆叠（`NARROW_W`）按内容区宽度判断（`usage_content_width`：抽屉开着时取 resizable 的第一块尺寸，还没排过版就用窗口宽减 `DETAIL_W`），所以 1440 宽的窗口打开抽屉后内容区 860，会变成堆叠布局。`AppRoot` 观察抽屉的 `ResizableState`，拖动时重新判断。

## 价格目录

1. `asm-store` 打开索引后安装同目录的 `model-prices.json`，先 `Db::reprice` 再发第一批行，离线启动也能读到 CLI 更新过的价格。扫描结束的 `Unpriced` 在 `ScanDone` 和可能的 `Loaded` 之后发送，即使没有写行也能检查 24 小时间隔。
2. 主线程把模型集合和是否手动触发交给 `asm-prices`。后者调用 core 的 `should_fetch`，有需要才下载、合并、保存。测试默认不起线程，autoplay 或用户关闭自动更新时只允许手动取价。一次只处理一个请求，期间合并新的模型集合和手动请求。窗口释放后请求发送端随之释放，后台线程结束。
3. 请求成功后，主线程发 `ApplyPrices`。store 比较本机使用模型在两份价格簿中的生效价格，安装新价格簿并在一个索引事务中重算，失败则还原内存价格。提交后按顺序发受影响的 `Session`、完整 `Usage` 和 `PricesApplied`。价格变更不写账本，也不推进 Codex 账本的增量游标，因此这次单独读完整 Codex 用量。只有来源或日期变化时只发最后一个事件。
4. 主线程按会话键替换行，保留滚动位置，刷新 Today、Usage、菜单栏和已打开的 Cost。搜索结果走 `refresh_search`，在 Usage 视图则等切回再刷新。自动更新只提示本机模型新增或改价。手动更新还提示已是最新、仍无公开价或失败原因。目录来源和本地日期见 Cost 底部。

## 自动扫描

应用开着时自己做增量扫描（`AppRoot::auto_scan`），触发有四个：窗口变为激活（`observe_window_activation`），窗口从菜单栏重新显示（`show_window`，日志 `auto-scan: window shown`），切到 Usage 视图（`set_view`，日志 `auto-scan: usage shown`），和一个循环任务（`_auto_scan`，`spawn_auto_scan`）：每次睡之前读 `auto_scan_interval`，Usage 显示且窗口没有隐藏时是 `USAGE_SCAN_IDLE`（60 秒），否则 `AUTO_SCAN_IDLE`（600 秒）。切换视图、窗口隐藏和重新显示时换一个新任务（旧任务 drop 即取消），等待从头算，所以切回会话表后不会再在一分钟内扫一次。菜单的 Scan for Changes / Rebuild Index 和菜单栏菜单的 Scan Now 照旧是手动扫描（`rescan`）。

| 规则 | 原因 |
|---|---|
| 上一次扫描（任何来源，包括启动时那次和菜单发起的）还没结束，或结束不到 `AUTO_SCAN_MIN_GAP`（30 秒），就跳过 | 切窗口很频繁；扫描排在 store 线程上，叠在一起会让收藏等请求排队 |
| 发的是 `Scan { quiet: true }`，不把状态栏改成 `loading index…` | 没有变化时界面不应有任何反应 |
| 安静的扫描什么都没变时，`ScanDone` 不改状态栏中间的摘要 | 同上；菜单发起的扫描照旧写「index up to date」 |
| 安静的扫描不发 `Progress`，写过的行先攒在 store 线程，事务提交后再发 | 等锁的那几秒状态栏不变成 `indexing n/m`；等不到锁时整个事务回滚，回滚掉的行不能进表格。账本也会被锁：索引写完、提交前写账本时等不到，同样回滚 |
| 安静的扫描遇到索引或账本被锁（`is_busy`），store 线程只发 `ScanSkipped`，不发 `Failed` | `asm` 正好在扫描时不报错，等下一次 |
| 有变化时和手动扫描一样整表重读、搜索重跑 | 规则只有一套；重搜是静默的，见「搜索」 |

计时用 `cx.background_executor().now()`，不用 `Instant::now()`：测试里 `advance_clock` 能推进它，30 秒和 10 分钟的用例不用真等（`keyboard_tests.rs` 的 `scans_triggered_within_thirty_seconds_run_once`、`ten_minutes_later_…`）。`scan_in_flight` 在 `AppRoot::new` 里就是 true（store 线程打开索引后马上扫描），由 `ScanDone` / `ScanSkipped` / `Failed` 清掉；所以启动时窗口第一次激活不会多扫一次。

日志：发起时打 `auto-scan: <触发>`，结束打 `scan (automatic): <报告>`，今天的费用变了打 `today: …`，换日打 `usage day: <旧> → <新>`。

## 缓存快过期提醒（`asm-live`）

数据来自 `<claude>/sessions/<pid>.json` 和记录文件末尾，不读索引（索引只在扫描时更新，读它还要和 store 线程抢锁）。判断都在 core：`live/tail.rs`（增量读末尾得缓存窗口）、`live/procs.rs`（pid 文件、进程是否活着、本机终端）、`live/policy.rs`（哪些缓存还热、何时提醒）、`live/herdr.rs`。界面状态在主线程的 `LiveState`（`live_ui.rs`），文字在 `reminder.rs`。

请求与事件（`live.rs`）：

| 请求 | 何时 | 回应事件 |
|---|---|---|
| （无，超时） | 每 `poll_interval`，启动后立即一次 | `Snapshot { at_ms, sessions, in_herdr }` |
| `PollNow` | 窗口变为激活 | `Snapshot` |
| `Focus(id)` | 点 Warm Caches 的行或单个会话的通知 | `Focused { id, terminal }`、`NotInHerdr { id, gone }` 或 `FocusFailed { id, error }`；不附带 `Snapshot` |

主线程收到 `Snapshot`：算 `warm` 和到点的提醒（`Reminders::due`，每个缓存周期一次，只在内存里），第一次出现 1 小时 TTL 的热会话时请求通知授权，之后每分钟最多读回一次授权状态，发系统通知，再 `sync_resident`（菜单的 Warm Caches 段和标题的 `⏳N`）。

- **`LiveConfig` 决定跑什么**（`AppPaths.live`）：默认 `enabled: false`、`herdr: Off`，只有 `AppPaths::from_env` 打开线程并读 `ASM_HERDR`、`ASM_LIVE_CLOCK_OFFSET_MS`。所以测试里不起线程，也不会执行真实的 herdr（`a_test_app_starts_no_live_thread_and_never_runs_herdr`）。
- **点通知引起的重开不显示窗口**。点通知会激活应用，窗口不在屏幕上时 macOS 还会在约 0.25 秒后让应用重开（`on_reopen`）。点击处理时设一个全局标记（`NotificationClick`，2 秒后失效）：这期间的第一次重开既不 `bring_forward` 也不 `show_window`，否则会话在 herdr 里时我们的窗口会盖住终端。之后的重开照常。
- **点通知后窗口仍隐藏，Dock 图标收回去**（`AppRoot::keep_dock_icon_off`）。周报二期验收（M5）：窗口隐藏时点「周报生成失败」通知，窗口没出来，Dock 图标却回来了，而日志里本应用两处切 Regular 的路径（`bring_forward`、`show_window`）都没走到，GPUI 也只在启动时设一次策略，所以是系统处理通知点击、激活应用时带回来的（推断，没在实机上单独证实）。现在点击后的那次重开和点击后 2 秒（不管重开来没来）各检查一次：窗口还隐藏、菜单没开着，就把策略压回 Accessory，并打日志 `dock icon: … · app <应用自己的策略> · system <NSRunningApplication 的策略>`。只有系统那边变了时，先切一次 Regular 再切回（设成已有的值 AppKit 不理）。各种通知点击的去向：缓存提醒单个会话在 herdr 里（切终端）、合并通知（弹菜单）、周五提醒（浏览器）、失败通知（什么都不做）都应留在菜单栏，会收 Dock 图标；会话不在 herdr 里时打开会话表，窗口显示，Dock 图标本来就该在，不动。实机上要看的：点通知后 Dock 图标是否闪一下又消失，日志里两个策略各是什么。
- **合并通知的菜单推迟打开**：点击后 800ms，期间来了重开就改为重开后 300ms；马上弹的菜单会被激活关掉。
- **通知被关掉只在授权请求回来之后认**：授权框还没回答时系统就可能读出 `Denied`，所以要 `AuthEvent::Answered` 之后的 `Denied` 才显示 `Notifications Off…`；回来时立刻再读一次。
- **`NotInHerdr`**：显示窗口、切到会话表。表里有行就 `reveal_session`；没有行且会话还活着，记 `pending_reveal` 并发一次非安静的扫描（不走有 30 秒节流的自动扫描）。`scan_ends` 数结束的扫描（完成、跳过、失败都算）：请求时正有扫描在跑，就等它后面那一次结束再选中，仍没有行只提示。`gone` 只提示「已经退出」。
- **herdr 命令失败**（server 没起、超时、pane 切不过去）发 `FocusFailed`：和 `NotInHerdr` 一样打开会话表，提示换成「herdr 没能切换到这个会话…」。两条路都在这时才把窗口带到前台（`bring_forward`），因为菜单行记着「在 herdr 里」时点击当场没有带。
- herdr 子进程和它的输出一起限时 3 秒：进程已经退出但派生出的进程还占着管道，也算超时。
- **提醒记录留到缓存过期**（`Reminders`），不按这一次在不在列表里：读到写了一半的 pid 文件会让会话缺席一拍。
- 没有任何 pid 文件时最多每 10 分钟看一次记录文件有没有在写（`PidFileWatch`），有就记一行日志。
- **菜单开着时不改 Warm Caches**：固定的 10 个行 item 加 `and N more`、`No warm caches`、`Notifications Off…`，只改标题和显隐；菜单关闭发 `ResidentCommand::MenuClosed`，那时再应用最新内容。
- 日志：`live: tick · …`（带与上一拍的间隔，窗口关着时看有没有被 App Nap 拖慢）、`notify: …`、`notification: …`、`go to session: …`、`live: focused …`。

### 周五周报提醒

同一拍里（`on_snapshot` → `check_weekly_reminder(at_ms)`）还判断周报提醒，用快照的时钟，所以 `ASM_LIVE_CLOCK_OFFSET_MS` 也能把它拨到周五傍晚（负值拨回上周五）。条件是纯函数 `weekly::reminder_due`：本地周五 ≥ 17:30（日历上的周五，错过了周六不补）、开关开（`weekly_report_reminder`，默认开，旧 `state.json` 缺字段也是开）、本周还没提醒过（`last_weekly_reminder_week`）、本周至少有 1 次调用（PRD 的「本周有活动」：没有公开单价的调用也算，这时通知里的金额是 `—`）。调用数和金额从内存里的三份用量算，口径与状态栏 Today 相同（`usage_data::today_totals`，起点换成本周一 4:00），只在前几项都满足时才算。发出通知（tag `weekly-report:<周>`）后立刻写 `last_weekly_reminder_week` 并保存视图状态；有 bundle 时先请求通知授权，授权有回音后的下一拍再发，免得第一条在授权框上丢掉。点通知（`reminder::command_for` → `OpenWeeklyReport(Some(周))`）生成的是通知说的那一周，不是点的时候那一周，窗口不出来（同上面「点通知引起的重开不显示窗口」）。

只有允许的启动才发（`LiveConfig::weekly_reminder`）：默认配置（测试）关；`AppPaths::from_env` 里由 `launch::weekly_reminder_allowed` 决定，导览（任一 `ASM_*_AUTOPLAY`）、设了 `ASM_NO_WEEKLY_REMINDER` 的启动（`screenshot-clicks.sh`）和没有 app bundle 的裸二进制（`make dev`：发不出通知，又和开发包共用 `state.json`，不能把这周记成已提醒）都关。菜单栏的 `Friday Weekly Report Reminder` 是开关本身，勾选状态随 `ResidentView.weekly_reminder` 推过去。

## 窗口隐藏之后

关窗不是关窗：红色按钮（`on_window_should_close` 的回调返回 false）、`⌘W` 和 File > Close Window（`CloseWindow` action）都走 `AppRoot::close_requested`，它把窗口 `orderOut:` 掉、把 activation policy 切到 Accessory（没有 Dock 图标、不在 `⌘Tab`、菜单栏交还给别的应用），记下 `window_hidden`。窗口对象、`AppRoot`、`Store`、搜索线程、所有任务都原样留着，所以：

| 部分 | 窗口隐藏时 |
|---|---|
| store / 读取 / 搜索线程 | 照常运行，请求和事件照常进出 |
| 自动扫描的定时器 | 每 600 秒醒一次（是 `AppRoot` 的任务，实体还在）；隐藏前停在 Usage 也是 600 秒，重新显示后回到每分钟 |
| 事件的应用 | 照常：行、用量、今天的费用都更新到 `AppRoot` 里 |
| 渲染 | 不发生：GPUI 在窗口被遮挡时停掉 display link，`cx.notify()` 只标脏，重开时一次重绘（usage-p2-probe 实测隐藏期间 `render` 调用 0 次）。所以 `on_store_events` 不需要为隐藏的窗口跳过任何计算 |
| 菜单栏项 | `sync_resident` 在扫描开始 / 结束、收到用量、换日、`asm-live` 的快照和授权状态变化时把标题和各行推过去，内容没变就不推 |
| `asm-live` | 照常每 15 秒检查并发通知 |
| 出错 | `Failed` 只改状态栏（看不见）和菜单第三行的计数；不弹通知。窗口右下角的通知只由窗口里的操作引起，窗口隐藏时不会发生（缓存提醒是系统通知，另见上一节）。store 线程已经不在时（索引打不开），扫描当场算失败，见「出错时」 |

菜单栏菜单的命令从 AppKit 进来：菜单项的 target（`resident::MenuTarget`，`define_class!` 定义的 NSObject）只把一个 `ResidentCommand` 送进 `async_channel`，`AppRoot::listen_to_menu` 起的任务收到后调 `on_resident_command`。AppKit 的回调里不碰 GPUI 的 `App`（那时它可能正被借用）。Finder / Spotlight 再次打开应用时 AppKit 调 `applicationShouldHandleReopen:`（只在没有可见窗口时），`main()` 里的 `on_reopen` 往同一条通道送 `OpenSessions`。

重开（`show_window`）的顺序固定：先切回 Regular，再 `cx.activate(true)`（`activateIgnoringOtherApps:`），再 `window.activate_window()`，然后焦点给表格、`roll_day`、`auto_scan("window shown")`。用户点了 Open Sessions、或在 Finder 里再次打开应用时，在这之前还有一步：AppKit 的回调里当场调 `resident::bring_forward`（切 Regular，再 `NSApp.activate()`），之后才把命令送进通道。原因：macOS 14 起激活是协作式的，`NSApp.activate()` 紧跟用户自己的操作时才生效（试验：真实点击后 1/1，定时器触发 0/4）；`activateIgnoringOtherApps:` 不需要点击，前台是终端、Finder 时有效，前台是游戏时 3 次都被拒绝（usage-p2-accept）。两条都走：点击和 Finder 靠前者，autoplay 这类没有点击的路径靠后者。实测（usage-p2-resident-r1，Finder 在前台）：点击 Open Sessions、程序化选 Open Sessions、`open` 再次打开 bundle，三种都 `active=true`，菜单栏换回本应用的菜单，Dock 图标回来。Finder 再次打开时 LaunchServices 先把应用（还是 Accessory）激活了，回调里才切 Regular（日志 `active before: true`），菜单栏照样回来。`activateIgnoringOtherApps:` 已被 Apple 标为弃用，哪天失效了，autoplay 拿不到前台，用户的路径不受影响。

第一次关窗（`state.json` 的 `resident_notice_shown` 为假）先弹 `window.prompt`（窗口上的 sheet），答案经一个任务回来：「好」隐藏窗口，「立即退出」退出；两种都把标记写进 `state.json`。对话框开着时再次关窗什么都不做。

退出只有 `cx.quit()` 一条路（`⌘Q` 的 `Quit` action、菜单栏菜单的 Quit、「立即退出」）；`NSApp terminate:`（Sparkle 的 Install and Relaunch、注销、关机）不经过 `windowShouldClose:`，不受影响。`main()` 写明 `QuitMode::Explicit`，最后一个窗口关掉也不退出（窗口其实从不关）。

### 扫描期间请求要排队

store 线程是单循环，扫描进行中到达的请求（收藏、取消收藏、换收藏目录）要等扫描结束。详情面板不受影响：它的对话走读取线程（下一节），冷启动或 Rebuild 期间选中一行，对话照常出现。

## 详情的读取

`Store::read_row(lane, row, matcher, codex_scope)` 按行的定位器向 `asm-reader` 发请求，返回 `seq`。线程调用对应来源的 core 读取器，按 matcher 标记命中，转换成回合卡（app 的 `conversation::build`，agy 用 `conversation::build_agy`），发出 `Conversation` 事件。主线程用带来源与原始 ID 的 `SessionId` 和 `seq` 核对所选行。读取线程拿着三个来源的根（`store.rs::Roots`）。

读取线程处理这些请求：

| 请求 | 入口 | 做什么 | 回应 |
|---|---|---|---|
| `Conversation` | Claude 有记录文件 | 读 Claude transcript | `Conversation` |
| `History` / `CodexPrompts` | 行只剩输入历史 | 按来源与原始 ID 读各自的 `history.jsonl`，Claude 还按 `encoded_dir` 分组 | `Conversation` |
| `Codex` | 行有 `HistoryView` | 调用 `codex::conversation::read_conversation` 或带范围的版本读取对话，再查询本线程已索引的调用与缓存诊断。查询失败时保留可读对话并提示 | `Conversation` |
| `Agy` | agy 行有对话日志（`SessionRow::agy_log`，扫描时找到的路径） | 调用 `agy::conversation::read_conversation` 或带范围的版本读日志，再开索引只读连接取这个会话的缓存读取下降（`Db::agy_cache`，`add_agy_cache` 放到各调用的卡上）。读不了时的原因用 `reason_for(Provider::Agy)`（`Unreadable` 的 `Display` 是 Codex 的措辞）；索引查询失败时保留可读对话并提示 | `Conversation` |
| `AgyPrompts` | agy 行没有日志、`history.jsonl` 里有它的后续提示（`Reader::AgyHistory`） | `agy::conversation::conversation_from_history`，说明行写为什么没有日志（行的 `unreadable_reason`）以及首条提示为什么不在其中 | `Conversation` |
| `Refused` | 定位器给出不可读的原因 | 回传 core 的原因 | `Conversation` |
| `Export` | `Store::export(session_id, ExportSource, dest)` | 各自的 core `read_transcript` 写 TXT，Claude 输出与 `asm transcript` 逐字相同；agy 用 `agy::conversation::read_transcript(日志, 原始 ID)`。来源与 `ExportSource` 不符时拒绝 | `Exported { dest, result }`，成功带跳过的坏行或条目数，失败带说明 |
| `WeeklyReport` | `Store::weekly_report(week, redact, now_ms)`：Usage 工具栏的 `Weekly Report` 菜单、菜单栏的 Open Weekly Report、点周五提醒（`AppRoot::weekly_report`，`weekly.rs`） | core `report::build_weekly_report`（三份账本和索引都只读打开，不扫描、不建库）再 `write_weekly_report` 写到索引旁的 `reports/weekly-<周>.html`，脱敏的写到 `weekly-<周>-redacted.html`（不覆盖原版）。金额总是显示：隐藏金额只有 `asm report --hide-cost` | `WeeklyReport { week, redact, result }`，成功带路径和 `report::headline` 那一行，失败带说明 |

- **详情请求按通道取代。** 会话表的详情面板（`Table`）和 Usage 的抽屉（`Usage`）各有一条 `ReadLane`，`seq` 从同一个全局计数器分配。读取线程在读前、读后各核对所在通道的 `seq`，只返回当时最新的结果。主线程再核对对应面板的 `seq` 和会话身份。导出和周报都没有 `seq`，按到达顺序执行，不被详情读取取代，也不取代详情读取（`a_weekly_report_neither_supersedes_nor_is_superseded_by_detail_reads`）。生成一份周报在真实数据上约 0.4–1 秒，排在它后面的详情读取要等它做完。
- **周报在生成中**（`AppRoot::weekly_report`）：请求一发出就让用户看到（首次生成实测 6.6 秒）。窗口在屏幕上时右下角提示「<周> 周报生成中…」，不自动消失，结果到了先撤掉它（`id1::<MakingNotice>`，键是周和是否脱敏）再提示结果。不论窗口开不开，菜单栏标题后面加 ` · Report…`，菜单项 Open Weekly Report 改成 `Making Weekly Report <周>…`（`ResidentView::with_weekly_making`），不发系统通知。正在生成的（周、是否脱敏）记在 `WeeklyState::making`，同一项再点不再排队，只打日志 `is being made already`。读取线程的计时日志只在写成时打 `made in …ms`，失败打 `not made, …ms`，原因由主线程打。
- **周报的结果**（`AppRoot::on_weekly_report`）：成功就交给默认浏览器（`cx.open_with_system`，在后台线程跑 `open`，不激活本应用，窗口留在原处），窗口在屏幕上时右下角再提示路径。失败时窗口在屏幕上就弹窗口通知，窗口隐藏（从菜单栏或通知发起）时发系统通知 `weekly-report-failed`。点它不执行任何命令，但和其他通知一样记下这次点击（`reminder::is_click_without_command`），随后 macOS 的重开不会把窗口带出来。测试里不调 `open`，只记在 `WeeklyState::opened`。周报用的是上一次扫描之后的账本和索引，生成前不另外扫描（自动扫描最多 10 分钟一次）。脱敏开关 `weekly_report_redact` 对三个入口都生效。
- **History session 走同一条通道。** `ConversationView.history` 为 true，每条输入一张 `prompt_only` 卡，只有卡头和输入。日期缺失时省略时间。顶栏写 `N prompts from history.jsonl`，下方说明只剩输入。表格搜索排除两种来源的纯历史行。
- **转换也在读取线程上做。** 卡片上的全部字符串（时间、用时、统计行、结果摘要、折叠位置）都在转换时算好，主线程只拿 `Arc<ConversationView>` 生成行表（`conversation::rows`）和绘制。记录文件读完就在读取线程上释放，内存里只留截断后的文本。release 下 70MB 的 `5f6eea99` 读取约 18ms、转换 0.2ms；465 次工具调用的 `4e5802b6` 读取 21ms、转换 1.1ms
- **`ConversationView.pattern` 记着读取时用的 `Matcher::pattern()`**（带大小写标记）。匹配式改变时重读。Codex 和 agy（`SessionRow::reads_scoped`）还按当前模式、Scope 和 Labels 选中能匹配的文本段，读取时用的选项记在 `AppRoot::conversation_scoped_options`。筛选在 core 选显示窗口前生效。Codex 工具的命令、字段和输出各自占一个命中位置；agy 按它的搜索计数（每段一个）：一次调用的输入算一处（停在第一个有命中的字段），输出另算一处（core `agy::conversation::hit_places`），所以卡片的命中数等于该行的 `RowHit.count`。Claude 详情沿用 M4 的页内匹配（一个工具步骤一处）。
- **agy 的空日志和读不了的日志。** 日志里还没有记录时卡片为空，`ConversationView.empty_note` 代替通用的 `No messages in this session`，写 agy 的措辞；日志在扫描后被删或读不了时，回应是 `Err(Antigravity 的原因)`，主线程按「读不了」显示（与 `Reader::Unsupported` 同样的说明样式，不当成失败）。
- **读不了文件不会带走线程。** 文件被删、没有权限时，事件里是 `Err(说明)`，下一个请求照常处理

界面这一侧（`main.rs`、`toolbar.rs`）：

| 时机 | 做什么 |
|---|---|
| 选中换了 session，或扫描后 Codex / agy 行改读别处（读取器、`HistoryView` 或 agy 日志路径变了，`SessionRow::reads_elsewhere_than`；Usage 抽屉同样） | 清空详情，按新行的定位器发读取请求并记录 `seq` |
| 收到 `Conversation` | 当前面板核对 `seq` 和 `SessionId`。同一个 session 重读时保留展开状态。没有搜索则在顶部 |
| 搜索与阅读都就绪 | 用 Codex 结果的 `RowHit.at`（回合 ID、条目 ID、段序号）解析到回合卡并对齐首处命中。定位失效或命中数不符时，同一轮结果最多再读一次 |
| 搜索重跑（`run_search`） | 匹配式改变时重读。Codex 和 agy 行的模式、Scope、Labels 有变化时也重读。重读期间旧内容留在屏幕上。agy 的命中没有地址，读完停在第一个命中（同 Claude），不做 Codex 的地址对齐 |
| 扫描刷新了当前搜索 | 重读仍被选中的 Codex 命中行，同一首处命中下优先保留用户跳到的地址；选中的 agy 行（`AgyTranscript`）只在行上的计数和详情的位置数不同时重读，停在原来的序号（`AppRoot::agy_refresh_hit`，日志只追加，序号不变）。Claude 行不重读 |
| 定位器判为不可读，或实际读取失败 | 对话区展示具体原因。已知不可读立即显示，读取时失败随事件返回。Usage 抽屉同样处理 |

Codex 卡片上方可显示 fork 前缀、缺段、运行中的提示及缓存诊断能覆盖的范围（有下降时也写下降几次、比较了几对，同 agy 的写法，agy-p3-app）。匹配到当前线程回合的诊断与用量显示在卡片上，会话表和 Usage 抽屉共用这套渲染。agy 卡片同样：上方一条说明缓存诊断的范围（agy 只记缓存读，只报读取下降），每次调用的命中、下降和换模型按 step 显示在它的卡上（`kb/docs/agy-session-data-format.md` §8）。Cost tab 使用索引中归到该线程的调用估价。状态栏的消息总数包含两种来源已经索引的消息。

每次换 session，第一帧画出对话时 stdout 打一行 `detail: <短 id> <大小> read <ms> build <ms> first frame <ms>`，起点是 `select_row`，终点是这一帧的 paint（列表后面的一个 `canvas` 在 paint 阶段打这行）。debug 下 70MB 的 `5f6eea99` 约 read 21ms、build 0.7ms、first frame 50–70ms。

## 操作入口

复制 resume 命令、复制 session ID、在 Finder 中显示记录文件、打开项目目录、导出 TXT、收藏，都在 `actions.rs`。详情标题行的按钮、表格行的右键菜单、`⌘C` / `⇧⌘C` 三个入口派发同一组 action，处理函数只写一遍：

- **action 带 `id: Option<String>`。** 右键菜单派发 `Some(那一行的 id)`，作用于右键点中的行（不一定是选中的行，右键不改选中）；快捷键绑定的是 `None`，和标题行按钮一样作用于选中的行
- **`⌘C` 优先复制 Conversation 的文字选区。** 在会话表里没有文字选区时复制 session ID。Usage 抽屉走组件库的 Copy action，由应用写入选区以保留代码的空白。搜索框处理自己的复制，复制 ID 按钮和行右键继续执行指定的会话操作
- **能不能做由纯函数 `actions::available(row, 原记录在不在, 项目目录在不在)` 决定**，每项是 `Ok` 或带英文原因的 `Err`。不能做时标题行按钮置灰、悬停提示写原因，菜单项置灰，快捷键弹通知说明原因、什么也不复制
- **可用性要碰文件系统（`is_dir`、收藏的原记录 `is_file`），只在需要时由 `actions::check` 做**：选中一行时（`select_row`，结果存在 `DetailState::actions`，标题行和 Metadata 的 Resume 一行读它）、打开右键菜单时、执行 action 时各做一次，每次两三个 stat。不放进 `SessionRow::from_summary`：那是整表加载的路径，几千行逐个 stat 不值得。`SessionTableDelegate` 创建时带着 `ClaudeDir`，菜单才能查收藏的原记录
- **Codex 的行由 `actions::available_codex` 计算。** 复制 ID 用原始 UUID，恢复命令和不可恢复的原因由 core 提供。Finder 优先显示收藏包，否则用 `CodexDir::locate_rollout` 复查原 rollout，支持归档和压缩。rollout 消失时恢复命令置灰。用 `cwd` 打开项目目录。收藏与 TXT 导出使用定位器给出的可用性。`menu_actions`、标题栏和 Usage 抽屉使用同样的判定。
- **agy 的行由 `actions::available_agy` 计算，`check` 当场复查会话库（`AgyDir::has_conv_db`）和日志（`AgyDir::locate_transcript`，先 `transcript_full.jsonl` 再 `transcript.jsonl`）。** 能不能恢复只看 core 的 `agy_resume_command`（删掉的、记录了阻断原因的、没有 `conversations/<id>.db` 的、ID 不是 UUID 的、不在默认根 `~/.gemini/antigravity-cli` 的都不能，原因用 `reason_for(Provider::Agy)`）；工作区只有一个且目录在时带 `cd`。Finder 只显示 transcript 日志（或收藏包），从不指向共用的 `conversation_summaries.db`；没有日志时按是删掉了、记录过但已不在、从来没有给出 agy 的原因。打开项目目录用 `cwd`，没有工作区时说没记录。导出读定位器给的日志，并要它此刻还在；收藏行的日志是收藏包里的副本（`check` 看副本，不看 agy 根）。已是收藏的总能取消收藏；其余与导出同条件，从此刻的日志存（agy-p2-fav）
- **恢复命令**：项目目录在时 `cd '<项目目录>' && claude --resume <id>`（路径总是单引号，里面的单引号写成 `'\''`），目录不在时 `claude --resume <id>`（Claude Code 2.1.223 起按 id 在所有项目里找）；只剩收藏副本时不提供。依据见 `kb/sessions/2026-10-27-asm-m4b-resume.md`
- **导出**。保存对话框默认打开本次运行上一次导出的目录，第一次是「下载」。默认文件名 `<项目名>-<id 前 8 位>.txt`。定位器的 `export_source` 和 `can_export` 共用同一判定，可用时把 Claude 文件或 Codex 历史视图（含收藏包定位）交给读取线程。收到 `Exported` 后弹通知。

## 收藏与目录切换

收藏、取消收藏和更换目录都在 store 线程执行，与扫描串行。界面发出 `Favorite`、`Unfavorite` 或 `SetFavoritesDir`，文件操作完成后扫描更新行，再发送完成通知。取消最后一份副本前显示原生确认框。对 Codex，store 先尝试打开原历史视图，视图缺失或读不了时由 store 请求确认；对 agy，store 查 agy 是否还有收藏时那份日志（`agy::snapshot::original_exists`，同名文件，`transcript.jsonl` 不顶 `transcript_full.jsonl`），没有就请求确认。两者都发 `ConfirmUnfavorite`，确认绑定快照标识，以免误删等待期间换入的收藏。只动选中那一行的来源：原始 ID 相同的其他来源的会话和收藏不受影响。文件选择器和确认框关闭后把焦点还给当前视图。

扫描先发现原目录和收藏目录，再按来源与原始 ID 去重，收藏优先。Claude 的主文件和 subagent 状态最终只指向胜出的路径。Codex 的收藏包提供对话和冻结的行数据，原件存在时仍单独记录其恢复能力和账本观察。agy 的收藏包提供日志副本和冻结的行数据，能不能恢复取原件这次扫描的样子，没有原件就是 agy 删掉了；收藏行不写 agy 持久库（`kb/docs/agy-session-data-format.md` §6.6）。收藏包迁移、被替换或取消时重新确定读取位置并更新消息行。Codex 或 agy 的收藏目录读不了时，其他扫描继续，增量扫描保留当前收藏根的快照行和消息。更换收藏根后，旧根的快照退出索引。

索引 meta 保存两个根目录。CLI 使用不同根目录扫描同一个索引会拒绝操作，提示指定其他 `--db` 或显式重建；桌面启动遇到根目录变化自动重建。正常迁移先移动文件，再保存共享配置并更新 meta，最后扫描；失败回滚已移动文件。

收藏路径配置保存在索引旁的 `config.json`，只有「仅看收藏」属于 `state.json` 视图状态。桌面和 `asm favorites-dir` 一并迁移 `claude/`、`codex/` 和 `agy/` 下的收藏（跨卷时复制、整包发布，再撤下旧包）。旧根下名为 `codex` 或 `agy` 的普通文件会原样留下，Claude 收藏照常迁移。目标位置已被占用时，Codex 和 agy 只跳过身份匹配的完整包。无效占位在迁移前报告冲突，两边的内容和配置均保留。`asm favorite`、`asm unfavorite` 和会话查询在 P2 仍然只处理 Claude 会话；`asm favorites-dir` 输出的迁移 / 跳过计数不含 agy（决定 8，P4 再改）。

## 搜索

搜索的对象由界面决定：通过当前过滤条件的 session，从新到旧。搜索线程只在这个范围里找，最多返回最新的 200 个有命中的 session。所以搜索结果始终是过滤结果的子集，不需要在两边各实现一遍过滤条件。

文本模式一次返回全部结果；正则模式每扫完一批（32 个）session 就返回一批，结果边扫边出。

### 三种来源

搜索对象里 Claude、Codex 和 agy 的行混在一起，按更新时间从新到旧（`SearchTarget` 带 `history`：Codex 行在历史库里的视图，`SessionSummary::history_view`；`path`：Claude 的 transcript，或 agy 的日志 `Locator::agy_log`）。

- **文本模式**：三种来源都查全文索引，不按来源过滤。Codex 的命中带第一个命中的逻辑地址（`SessionHit::first_at` → `RowHit::at`）
- **正则模式**：Claude 读 transcript（字节预过滤 + 解析）。Codex 线程在 core `search::codex` 里分两条路（决定 19），不用 Claude 的字节预过滤：
  - 不带 Tools：读本索引里这条线程的 `messages` 行（`Searcher::spawn` 把索引路径交给 `CodexSearch::with_index`），再从历史库补读索引之后 Codex 新加的条目。索引行跟历史库对不上时（索引落后、旧条目或回合变了、索引里没有这条线程），或查索引出错（重建前后缺表），这条线程改读历史库，结果不变，不计入读不了。规则见 [Codex 数据格式](codex-session-data-format.md) §8.2
  - 带 Tools：从历史库按页读条目（每页 512 条，各自一条短查询），SQL 取全部类型
  
  命中按阅读顺序排（先祖先段、再回合在段内的位置 `HistoryTurn::order`、再条目和段），所以表格里的第一个命中就是对话里第一个能看到的、也是索引给的第一个命中。`RowHit::at` 是它的逻辑地址
- 没有历史库视图的 Codex 行（被删的线程只剩 `history.jsonl` 的 prompt、读 rollout 的行）不做正则扫描；History 行照旧不参与搜索
- 历史库打不开（不存在、被锁、表结构不认得）时这些线程跳过并计数（`SearchSummary::unread`），状态栏写 `N Codex threads not readable now`，Claude 照常出结果；这次扫描里打开失败一次就不再重试（每次重试可能要等 500ms 的锁）。某条线程读到一半失败只跳过它；请求发出后 Codex 删掉的线程（历史库里没了）也算读不了，不算没命中
- **agy（P2）**：正则模式整份读日志，按回合卡的组装逐段匹配（core `search::agy`，`ScanTarget::Agy`），每段最多一个命中，按卡片的阅读顺序，所以命中数和第一个命中与回合卡一致；用 `asm search` 的整文件字节预过滤，带 Tools 时另在 `:`、`,`、`[`、`]` 处切片段。命中没有逻辑地址（同 Claude）。没有日志的 agy 行（只剩 `history.jsonl`、删掉的）不扫描、不计入读不了，扫描时日志不见了算没命中。规则见 [agy 数据格式](agy-session-data-format.md) §6.4
- 标签：Claude 的工具按名字（`tool_use:Bash` 等），Codex 的按条目类型（`tool_use:commandExecution` / `fileChange` / `webSearch`），agy 的按工具名（`tool_use:run_command` / `read_file` / `edit_file` / `write_file`）；MCP 调用按它自己的工具名（`tool_use:<tool>`），所以只有 `tool_use` 能一起选中。标签按子串匹配，Claude 的 `tool_use:Read` / `Edit` / `Write` 也选中 agy 的 `read_file` / `edit_file` / `write_file`。Codex 的推理摘要和 agy 的 thinking 是 `thinking`，工具输出是 `tool_result`，和 Claude 一样

### 新搜索取代旧搜索

每次搜索都有一个递增的序号。发起新搜索时序号加一，正在进行的正则扫描每处理一个文件（Codex 线程是读索引行之前和每读一页）检查一次，发现自己过期就停下；已经发出的旧事件到了界面也会因为序号不符被丢弃。没有排队，也没有"等上一次搜完"。真实数据上带 Tools 的扫描被取代后 3–11ms 内返回（`kb/sessions/2026-11-24-cdx-p2-search.md`）。

新搜索的第一条事件到达之前，表格保留上一次的结果。每敲一个字就清空表格的话，输入过程中表格会一直闪。

### 什么时候重新搜索

| 触发 | 说明 |
|---|---|
| 搜索词变化 | 停止输入 150ms 后；按 Enter 立即执行 |
| 搜索选项变化 | 模式、大小写、Scope、Labels |
| 过滤条件变化 | 搜索对象变了 |
| 扫描后的整表重读 | 索引内容或模型窗口变了；仅窗口变化也照常重搜 |
| 活动集合变化 | Active 过滤开着时扫到了新的用量，这段时间里有调用的 session 变了（`sync_active_ids`）；和扫描后的整表重读一样走静默的 `refresh_search` |
| 从 Usage 抽屉点标题（`reveal_session`；点行只开抽屉，不碰搜索） | 不会重搜：搜索只在没有任何重搜要发生时保留（见「从 Usage 回到会话表」）；其余情况（结果还没到、词还没搜、它不在命中里、`search_stale` 不为空、这次跳转放宽了过滤）清空搜索，旧的 `seq` 作废，迟到的结果被丢掉 |

程序化地改写搜索框不会产生"内容变化"事件，改写之后要自己触发搜索。

流式到达的 `Session` 不触发重搜，原因见上文"扫描之后为什么要整表重读"第 2 点。

### 扫描后的重搜是静默的

前三种是用户发起的新搜索：第一批结果到达时清空表格换上新结果并滚到顶部，状态栏先显示 `searching…`。扫描后的整表重读不是：自动扫描每 10 分钟就可能来一次，用户正往下翻搜索结果时不能被拉回顶部。所以重读走 `refresh_search`：

- 同样的查询再搜一次，命中先攒在 `AppRoot::search_refresh` 里；表格留着旧结果，状态栏留着旧摘要
- 搜索结束（`Done` 或 `Failed`）时用 `replace_hits` 一次换上全部命中，不滚动，再按 `relocate_selection(false)` 重新定位选中：还在结果里就留在原 session 上，不在了照旧退回第一行（这时会滚到第一行）
- 只在屏幕上的就是搜索框里这个查询的结果时才这样做；搜索框已经改了、或者新搜索的第一批结果还没到，就当新搜索跑。用户发起的任何搜索都会清掉 `search_refresh`，被取代的静默重搜的事件按序号丢弃

`keyboard_tests.rs` 的 `an_automatic_scan_does_not_scroll_search_results_back_to_the_top` 和 `a_selected_session_gone_from_refreshed_results_hands_the_selection_to_the_first_row` 锁住这两点。

## 选中

选中跟着 session 走，不跟着行号走。数据、过滤条件、搜索结果或排序（包括点表头）变化后，按下面的顺序决定选中哪一行：

1. 原来选中的 session 还在表格里：移到它的新位置
2. 不在了，表格非空：选第一行
3. 表格为空：清空选中，详情面板清空

两个例外，都是为了避免表格乱跳：

- **扫描正在流式填表、且当前没有选中时，不自动选第一行。** 设置选中行会顺带滚动到该行，而扫描期间第一行一直在变。等扫描结束再选
- **启动时要恢复上次的选中，但那一行还没出现时，先等。** 行出现就选中它；扫描结束仍然没有，才按第 2 条选第一行

**扫描引起的刷新不把表格滚回选中的行。** 自动扫描每 10 分钟就可能来一次，选中的 session 因为别的 session 排到前面而换了行号时，`set_selected_row` 会顺带把它滚进视口，用户正往下翻的表格就被拉回去。所以 `on_store_events` 走 `relocate_selection(false)`：选中的还是同一个 session、只是换了行时，照样 `set_selected_row`（高亮跟着 session 走），但在同一个 update 里把它留在列表滚动句柄上的延迟滚动请求（`vertical_scroll_handle.0.deferred_scroll_to_item`）拿回去，下一帧就不会滚。新选中的行（恢复上次的选中、退回第一行）照常滚进视口；过滤、排序引起的重新定位也照常滚动。搜索模式下扫描还会引起重搜，那条路径见「扫描后的重搜是静默的」。`keyboard_tests.rs` 的 `an_automatic_scan_does_not_scroll_the_table_back_to_the_selected_row` 锁住这一点（不这样做时滚动位置会从 −86px 回到 0）。

点表头排序是表格组件自己做的，它重排行却不改选中的行号。所以 `AppRoot` 观察表格时记下上一次的排序，一变就按上面的规则重新定位选中；记录要在重新定位之前更新，因为重新定位会再通知一次表格。凡是会改变 delegate 排序的路径都要通知表格，隐藏列（`AppRoot::update_columns`，隐藏的正是排序列时排序会变）也算：只刷新不通知，这个观察者不会运行，表格停在原来的行号上，选中的成了另一个 session，详情却还是原来的。

表格的 `SelectRow` 事件是通知，不是命令：表格先改好自己的选中行再发事件，事件要等当前 update 结束才处理。一次 update 里选了两次，就会排两个事件，只有和表格当前选中行一致的那个才处理，旧的丢掉。如果旧事件也照做，选中会被拉回旧行、再发一个事件，两个事件来回触发，主线程空转（autoplay 第二步曾因此卡死）。

详情面板只在选中的 session 换了之后才重新读对话。同一个 session 的行被扫描更新、点表头重排时，详情不重新加载（`keyboard_tests.rs` 的 `matches_header_sort_keeps_the_selected_session_and_detail_hit`）。对话返回时如果选中已经换成别的 session，或者之后又发过请求，结果丢弃。

## 键盘焦点

快捷键和菜单项都是发给"有焦点的元素"的动作，沿着它的祖先一路向上找处理者。窗口里没有任何元素有焦点时，动作只到得了窗口的根，到不了应用自己的处理者：除了退出（它注册在应用级），快捷键和菜单项都不起作用。

所以焦点任何时候都应该在应用的某个元素上：

| 时刻 | 焦点 |
|---|---|
| 启动 | 当前视图：表格，或上次停在 Usage 时 Usage 视图（`focus_view`） |
| `ctrl-1` / `ctrl-2`、View 菜单的 Sessions / Usage、工具栏的切换、状态栏的 `Today $…` | 切到的视图：表格或 Usage 视图（`usage_view.focus`，key context `Usage`） |
| `cmd-f` | 搜索框（在 Usage 里先切回会话表） |
| 搜索框里按 Enter 或 Escape | 表格 |
| 在 Conversation 列表内按下鼠标左键 | 当前视图（`focus_view`），拖选文字后仍可按原来的快捷键导航 |
| 在日期区间选择器里选完区间（或点了快捷项） | 表格；Usage 工具栏的那个选择器还给 Usage 视图 |
| 导出 TXT 的保存对话框、更换收藏目录的文件选择器、取消最后一份收藏的确认框关闭 | 当前视图（`focus_view`）：更换收藏目录在 Usage 里也能用，那时表格不在屏幕上，焦点给它就等于没有焦点（审阅 R1） |
| 窗口重新显示，不管关窗前焦点在哪 | Open Sessions：表格；Open Usage：Usage 视图；Finder / Spotlight 再次打开（`ResidentCommand::Reopen`）：关窗前的那个视图 |
| 从 Usage 跳转（点 session 行、`↗`）、点工具栏 `Active …` 标签的 ✕ | 表格（方向键、`⌘C` 立即可用）；session 留在 Usage 的那两种情况（没有行、项目被隐藏）焦点不动 |

新增会拿走焦点的界面（弹出层、对话框）时，关闭后要把焦点还给当前视图（`focus_view`）或搜索框；只在会话表里出现的界面才可以直接给表格。

上表说的是窗口里的焦点（GPUI 的 `FocusHandle`，存在窗口自己身上），和应用是否在前台、窗口是否是 key window 无关。正常启动时 `main()` 激活应用、窗口成为 key window；截图导览（autoplay，除了菜单栏常驻那条）不激活应用、窗口不成为 key window，并浮在其他应用的窗口之上（`launch.rs`），窗口里的焦点照上表给出。所以导览期间用户在别的应用里按的键不会进来，导览里 `focus=table` 这类判定照常成立。例外是 `window.prompt` 的确认框：它是 NSAlert sheet，一弹出 macOS 就把应用带到前台，所以 agy 收藏导览（`AGY_TOUR=fav`）的脚本等用户闲置 25 秒才让 app 弹它，app 弹出前自己再查一次闲置时间，截完马上退出。环境变量要哪个导览、应用怎么起来，只在 `launch.rs` 的 `Tour::from_vars` / `Launch::for_tour` 判断一次，`main()` 和 `AppRoot::new` 共用；激活与否、浮不浮起由 `Launch::activates` / `Launch::floats` 回答，`main()` 只照做。

`ctrl-1` / `ctrl-2` 不绑上下文，搜索框里也能切（`⌘1`–`⌘4` 已是 Preview 模式）。单键快捷键都绑在表格的上下文（`"DataTable"`）上，搜索框里打字不受影响：`n` / `shift-n` 在命中之间跳，`[` / `]` 在卡片之间跳。`[` / `]` 只在详情面板显示、且停在 Conversation tab 时起作用（`AppRoot::step_turn`）：把下一张卡（回合或 AUTO，不含 compact 分隔线）的卡头滚到顶端，`[` 先回到当前卡的开头；到第一张或最后一张不动，不改变展开状态（`DetailState::step_turn`，`keyboard_tests.rs` 的 `brackets_*` 两个测试）。

## 视图状态的保存

| 保存 | 不保存 |
|---|---|
| Preview 模式 | 搜索词 |
| 排序的列与方向 | 按 Matches 列的排序（离开搜索后这一列就不存在了） |
| 项目筛选、时间范围（含自定义区间的起止日）、Kind 筛选、Source 筛选（`source`，旧文件没有这个字段时是 All） | 详情面板当前的 tab |
| Model 筛选（`model` 及可选的 `model_source`） | |
| 隐藏的项目、是否显示没有 prompt 的 session | 窗口大小与位置、分栏宽度 |
| 详情面板是否可见 | 滚动位置 |
| 选中的 session | |
| 搜索选项（模式、大小写、Scope、Labels） | |
| 第一次关窗的说明是否已经显示过（`resident_notice_shown`） | |
| 停在哪个视图（`view`） | Usage 里点进去的那一天（存成点之前的范围） |
| Usage 的范围（`usage_range`）、自定义区间的起止日（`usage_custom_range`）、图的指标（`usage_metric`） | Usage 的滚动位置 |
| 周五周报提醒的开关（`weekly_report_reminder`，缺省为开）、上次提醒的 ISO 周（`last_weekly_reminder_week`）、周报是否脱敏（`weekly_report_redact`） | 正在生成的周报 |
| | 「这段时间里有活动」的过滤（`Filter.active`）：它是一次跳转的上下文；跳转时设的 Updated Any time 照常保存 |

规则：

- **凡是可能改变上述状态的操作之后都尝试保存，内容与上次保存的相同就不写盘。** 表格的任何变动都会触发一次尝试，包括与视图状态无关的变动，所以比较是必须的
- **读取时尽量宽容。** 文件不存在或内容损坏用默认值；缺少的字段取默认值，不认识的字段忽略。新版本加字段不需要迁移，旧文件照常可用。新加的字段必须有合理的默认值，例如 Kind 筛选的默认是全选
- **选中还在等待恢复时保存，写进去的是等待恢复的那个 id。** 否则启动后行还没出现就改了一次过滤条件，上次的选中就丢了
- **Model 菜单按来源保存选项。** 会话表按主模型计数，Usage 按调用计数，Active 用调用筛出会话。三处都将 Claude 模型去掉日期等后缀，Codex 模型则按执行模型的原名精确匹配。旧文件只有 `model` 时仍按各来源的规则匹配；菜单会把带日期的旧 Claude 筛选勾在已有的计数项上。
- **项目筛选和隐藏的项目按目录名保存；读回来的目录名一直按目录名匹配。** 行的 `project_key` 是项目的真实路径（没有路径时才是 `~/.claude/projects/` 下的目录名），界面里选项目、隐藏项目存的是它；写 `state.json` 时用 `model::saved_project_name` 换回目录名（这个项目的 Claude 行的 `encoded_dir`，没有 Claude 行时把路径编码成目录名），所以 1.0 写的文件和新版写的文件格式相同，旧版也读得懂。读回来的目录名不换成某个路径。Claude 行和 1.0 一样按自己的目录认；Codex 线程没有自己的目录，按它所在项目的所有别名认。
  - **行的目录名**是 `SessionRow::dir_name`：
    - Claude 行是 `encoded_dir`。History 行也有一个，是 `history.jsonl` 里的路径编码出来的（`load_history` 按 `encode_project_path` 分组）。
    - Codex 线程没有 Claude 的目录，也用路径按 Claude 的规则编码（`encode_project_path`）。
  - **Claude 行只认自己的**：`Filter::in_project`（选中）和 `Filter::hides`（隐藏）只看这一行的项目键和目录名，和 1.0、P0 一样。
    - 一个路径分在两个 Claude 目录里时，旧状态里按其中一个目录名隐藏或选中，只作用于这个目录里的 Claude 会话。另一个目录的会话、选中的会话都照旧（返工 r3 的 A9）。
    - 只有 Claude 数据时，过滤、隐藏、选中恢复的结果和 89b95f8 逐行一致。
  - **Codex 线程认整个项目**：表格的 delegate 在每次行变化时（`set_rows`、`upsert`）用全部行建一份 `model::ProjectAliases`，记下每个目录名对应哪些项目键、每个项目有哪些目录名。
    - 这份表跟着 `Filter.aliases`（`TableAliases`）走：`set_filter` 换上表格自己的那份。它不算选择，两个 filter 只差它时视为相等，也不存进 `state.json`。
    - Codex 线程除了自己编码出的名字，也认所在项目的任何一个别名。所以 Claude 截短加哈希的长路径目录名，也能覆盖同路径的 Codex 线程（返工 r2 的 A7）。
    - 一个路径分在两个 Claude 目录里时，按其中任何一个目录名隐藏，都会藏掉这个路径的 Codex 线程。
    - 长路径项目的 History 行按它编码出的名字认，所以按 Claude 截短后的目录名隐藏这个项目时，它照旧列着，和 1.0 一样。
  - **下拉**：`ProjectAliases::fill` 只给列出的行里有 Codex 线程的条目补全项目的全部别名。只有 Claude 会话的条目只带它列出的行的目录名，和 1.0 一样：比如不显示空会话时，只装着空会话的那个目录名，不会让整个项目进「隐藏」。Source / Kind / Model 的计数、下钻的隐藏检查都用同一个 `Filter`。
  - **只有 Codex 线程的项目**按保存时编码出的名字认回来。别名只来自表里现有的行：
    - Claude 的行还没到时，长路径的 Codex 线程先按自己的名字显示，Claude 的行一到就跟着隐藏。
    - 索引里留着、但表里已经没有行带着的别名不用。比如某个旧目录名下的最后一份记录被移到别的目录后，这个名字不再能隐藏同项目的 Codex 线程（A10，协调者定为已知问题，不改）。
  - **测试**：
    - A1 是 `keyboard_tests.rs` 的 `hidden_projects_hide_their_codex_threads_after_a_restart`、`a_picked_project_keeps_its_codex_threads_after_a_restart`（两次启动），和 `a_1_0_state_hiding_a_project_by_directory_name_hides_its_codex_threads`（从 1.0 格式的 `state.json` 起步，cdx-p1-verify 在真实数据上碰到的情形）。
    - A7 是 `a_1_0_state_naming_a_project_by_a_claude_directory_its_path_does_not_encode_to_covers_its_codex_threads`、`table.rs` 的 `a_claude_name_arriving_after_the_codex_threads_hides_them_too`，以及 `model.rs` 的两个单元测试。
    - A9 是 `a_1_0_state_naming_one_of_two_claude_directories_of_a_path_covers_that_directory_alone`（只有 Claude 数据，从 1.0 格式起步，隐藏和选中各起一次），`model.rs` 的 `a_name_of_one_of_two_claude_directories_of_a_path_covers_its_own_sessions_and_the_codex_threads`（混合来源）和 `a_dropdown_entry_of_claude_sessions_only_answers_to_the_names_of_its_rows`（下拉）。

  一个目录名对应几个路径时（`/a/b_c` 和 `/a/b.c` 都是 `-a-b-c`），它选中、隐藏的就是全部这些路径。下拉框按 `ProjectEntry::aliases` 认出目录名对应的项目：标签用 `model::entry_for` 取名字，隐藏的目录名把它下面每个项目都列进「隐藏」；从隐藏里点回一个路径时，`Filter::show_project` 去掉覆盖它的目录名，同目录的其他路径改按各自的项目键继续隐藏。`Filter::hide_project` 把选中项目最后一个可见的路径也藏掉时回到全部项目。Usage 视图同样认目录名：core `usage::ProjectUsage` / `ProjectEntry` 带 `aliases`（账本里这个项目的会话的目录名），By project 的行是否选中、Project 下拉的勾选和要不要补一个「没有调用的选择」都用它们的 `covers`，所以按目录名恢复的选择点一次就能清掉，下拉里也不会多出一项
- 文件是索引同目录下的 `state.json`，环境变量 `ASM_STATE` 可以改到别处。验收时用一次性的文件，保证从默认视图开始

## 出错时

- 后台线程的顶层把所有错误转成 `Failed` 事件，界面在状态栏显示。单个请求失败不会带走线程
- 索引打不开时 store 线程先关掉请求通道，再发出 `Failed`，然后结束，表格保持为空。之后的扫描请求（定时、窗口激活、Scan Now、菜单的 Scan / Rebuild）发不出去，`Store::request` 返回 false，`AppRoot::request_scan` 当场按扫描失败处理：不留在扫描中，菜单第三行是 `Scan failed HH:MM`，状态栏保留打不开的原因（之前没有出错信息时显示 `cannot scan: the index is not open, restart the app`）。先关通道再报错，是为了让 app 收到 `Failed` 之后发的请求一定被拒，不会丢在通道里等一个永远不来的结束事件。索引文件损坏、版本不符或 schema 与本版本建出的不一致都不算打不开：打开时会清空重建，之后按冷启动处理
- 搜索失败时搜索线程丢弃自己的连接，下次搜索重新打开。它的连接在第一次文本搜索时才建立，那时 store 线程已经把索引建好了
- Codex 的记录没读全时（扫描报告的 `codex.state` 是 `Locked`、`Degraded` 或 `Unreachable`）状态栏中间多一段琥珀色的 ` · Codex records not fully read`，悬停看原因（`main.rs::codex_notice`），两个视图都显示。它不是错误：扫描照常结束，下一次读全的扫描（`Read` 或 `NoRoot`）就把它去掉。日志里打 `codex notice: …` / `codex notice: cleared`
- agy 的记录没读全时（`agy.state` 是 `Locked`、`Degraded`（摘要库读不了，行只来自 transcript 日志）或 `Unreachable`）同样多一段 ` · Antigravity records not fully read`（`main.rs::agy_notice`，`AppRoot.agy_notice`；悬停的原因出自 core `AgyState::unread_reason`，与 `asm index` 同词，锁是 `its database or the agy ledger is locked`）。agy 根在但一份 agy 记录都没有时（空目录、只有空 `brain/`，决定 40）core 报 `NoRoot`，不提示。它和 Codex 的那段各自出现、各自消失，日志打 `agy notice: …` / `agy notice: cleared`

## 相关文件

- `crates/app/src/store.rs` — store 线程、读取线程、请求与事件类型；文件头注释有启动顺序，测试断言了冷启动、热启动、Rebuild 的事件序列，用量事件（首次整份、之后只发写过的、Rebuild 不丢）、安静的扫描遇到锁时跳过，以及读取在扫描期间照常返回、新请求取代旧请求（按通道，两个面板互不取代）、History 的 prompt、导出与导出不被取代
- `crates/app/src/actions.rs` — 操作的可用性（`available` / `check`）、恢复命令、导出文件名、各 action 与处理函数
- `crates/app/src/conversation.rs` — 回合卡的转换（`build`）与行表（`rows`、`card_rows`、`row_of`、`fold`）；`real_transcript_timings` 是量真实文件读取与转换耗时的 ignored 测试
- `crates/app/src/detail.rs` — 详情的状态（`DetailState`：加载状态、行表、展开 / 折叠、命中位置与停靠）；头部与 tab 的绘制，按视图取面板的访问器（`shown_session` / `shown_detail` / `shown_detail_mut`）
- `crates/app/src/turn_cards.rs` — 回合卡的绘制（`list` 的每一行），刻度的悬停与点击
- `crates/app/src/search.rs` — 搜索线程、取代机制、结果上限
- `crates/app/src/main.rs` — 两个接收任务、事件的成批应用、选中规则（`after_rows_changed`）、对话的请求与采用（`open_conversation`、`show_conversation`）、保存（`persist`）
- `crates/app/src/toolbar.rs` — 过滤条件的应用、搜索的防抖与重跑；视图切换和 Usage 的工具栏（范围、`Custom…`、三个下拉、`as of`、立即扫描）
- `crates/app/src/usage_view.rs` — Usage 视图：`UsageState`、`UsageSnapshot::build`（纯函数，测试断言它的字符串）、`refresh_usage`、范围 / 指标 / 点选某天、各区块的绘制
- `crates/app/src/usage_drawer.rs` — Usage 抽屉：`UsageDrawer`、`open_in_drawer`、`show_in_drawer`、`refresh_drawer_row`、`close_drawer` / `toggle_drawer` / `usage_escape`
- `crates/app/src/drilldown.rs` — 从 Usage 回到会话表：`reveal_session`、`show_active_sessions`、`clear_active`、活动集合（`active_ids_for`，带 Model；`sync_active_ids`）、是否保留搜索（`keeps_search`）、通知文字（`unlisted_notice`）
- `crates/app/src/table.rs` — 全部行与过滤排序后的顺序、活动集合（`set_active_ids`、`passes_filters`）、按 id 找行（`row_by_id`）、搜索对象的生成
- `crates/app/src/settings.rs` — 视图状态的读写与容错测试
- `crates/app/src/codex_tour.rs` — `ASM_CODEX_AUTOPLAY` 的导览（`scripts/screenshot-codex.sh` 用）
- `crates/app/src/launch.rs` — 环境变量要哪个导览（`Tour::from_vars`，`AppRoot::start_tour` 按它启动导览脚本）、应用在前台还是后台起来（`Launch::for_tour`、`activates`、`floats`、主窗口的 `window_options`）、后台导览的窗口浮在别的窗口之上（`float_window`）；测试断言正常启动激活应用、拿键盘、不浮起，各导览反过来，菜单栏常驻那条同正常启动，以及导览变量的先后顺序；agy 的两条导览各启动自己的脚本由 `keyboard_tests::each_agy_tour_starts_its_own_script` 断言（收藏导览 `Tour::AgyFavorite` 只有变量到导览的映射测试）
- `crates/app/src/resident.rs` — 菜单栏项与菜单（`install`、`Resident`、`MenuTarget`）、隐藏窗口与 activation policy、菜单文字的纯函数（标题取整、三行信息、连续失败的判定）
- `crates/app/src/keyboard_tests.rs` — 启动焦点与搜索的键盘路径（`cmd-f`、Enter、Escape、`n`、`cmd-g`）、`cmd-c` / `cmd-shift-c` 复制（用测试平台的剪贴板）的行为测试；状态栏的 Today、自动扫描（定时、窗口激活、30 秒节流、不改摘要、不滚回选中行）、跨过 4:00 换日；关窗即隐藏（红色按钮、`cmd-w`）、隐藏时定时扫描与 Scan Now、重开后视图不变且焦点在表格、第一次关窗的说明只弹一次；Usage 视图的切换与焦点、只属于会话表的快捷键在 Usage 下无效、点选某天与 Escape、共用的过滤、每分钟扫描与隐藏后回到十分钟、Usage 下推迟的搜索、重启后恢复视图；从 Usage 跳转（选中与焦点、只放宽挡住的过滤、清空搜索、没有行 / 项目被隐藏时留在 Usage、`↗` 设 Active、通知的计数、标签的 ✕、Active 下的搜索、重启后不恢复 Active、扫描后列表跟着变），以及 `↗` 不冒泡到行、Sessions 卡和标签的鼠标点击；返工补的：新搜索还在路上或搜索词还在防抖时点 session（在同一次 update 里发起搜索再点，然后手动投递那次搜索的结果）、Usage 里放宽过滤或扫描重读表格之后点旧命中（同一次 update 里点完，有搜索在途就投递一个不含它的「更新的 200 个」）、Active 下按调用比的 Model（A / B / C 三个 session）、会话表工具栏和 Usage 指标卡在窄窗口下（`simulate_resize`）、Usage 工具栏的分隔线不落在行末、通知不挡 Sessions 卡的 `↗`；Codex（P1，用 core 的 Codex fixture 副本，`copy_codex`）：Source 过滤的计数、搜索重跑、保存与旧文件恢复，标题栏 / 右键菜单 / 抽屉的可用性逐行一致，不能恢复的原因，cwd 带空格和单引号的 `⌘C` / `⇧⌘C`，扫描新增 Codex 行不抢选中、Codex 删掉的线程随重读消失，用量单元格不是 0，Conversation 的说明，Source = Codex 时的 Usage，状态栏的没读全提示，只有 Claude 数据时的界面；agy（P1，core 的 agy fixture 复制到测试自己 home 下的默认根，`copy_agy` / `default_agy`）：Source = Antigravity 只列 agy、存进 `state.json` 并在重启后恢复，旧 `state.json` 和不认识的 source 照常读，同一项目混排三种来源、Kind 与来源分开，空会话 / 收藏 / 时间过滤，按目录名隐藏的项目重启后也藏 agy 行，各类 agy 行（能恢复、没有会话库、删掉的、没有工作区、没有日志）的可用性和原因在标题栏 / 右键菜单 / 抽屉一致，非默认根不能恢复，`⌘C` / `⇧⌘C` / Finder（指向日志，不是摘要库）/ 项目目录 / `⌘D`，agy 的收藏（agy-p2-fav：`⌘D` 收藏与取消，agy 清理原件、重新扫描后收藏行照样文本 / 正则搜索、命中数等于行上的计数、`n` 跳下一处、导出与原件逐字相同，取消最后一份副本先确认、取消则保留），状态栏的 agy 没读全提示，没有 agy 根时 Source 下拉不列 Antigravity
- `crates/core/src/ledger.rs`、`crates/core/src/usage.rs` — 账本与 4:00 分日、`UsageData` 的合计；表结构与迁移规则见 [数据层设计](data-layer-design.md)
- `crates/core/src/index/indexer.rs` — 流式扫描与单事务写入
- `kb/notes/2026-09-21-m2-real-data.md`、`kb/notes/2026-09-21-m3-search.md` — 上述数字的来源与当时的取舍

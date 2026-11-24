---
created: 2026-09-28
updated: 2026-11-23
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
| `asm-search` | 索引的只读连接 | 文本搜索查全文索引（Claude 和 Codex 的行一起）；正则搜索扫 transcript 文件；Codex 线程不带 Tools 时读本索引里的行（加上 Codex 之后新加的条目），带 Tools 时按页读 Codex 的历史库（每次扫描在 rayon 线程上各开一组只读连接：历史库和索引，扫完即关） |
| `asm-reader` | 无（不碰索引） | 给详情面板直接读一个 session 的记录文件（或 History session 在 `history.jsonl` 里的 prompt），转换成回合卡；写导出的 TXT |
| rayon 线程池 | 无 | 扫描时并行解析文件，正则搜索时并行扫文件和 Codex 线程 |

界面向后台线程发请求，后台线程用事件回应。两个方向都是无界队列，发送方不等待接收方。主线程给每条后台线程配一个接收任务。

这样划分的原因：

- **一个连接只在一条线程上用，写索引的只有 store 线程。** 写者唯一就不需要锁，也不会出现两个写者互相等待。解析是并行的，写库在 store 线程的单个事务里完成。
- **搜索有自己的线程和连接。** store 线程一次只做一件事，一次冷扫描要 3–4 秒，搜索排在它后面的话输入时会卡住。索引是 WAL 模式，读和写可以同时进行。
- **读记录文件也有自己的线程。** 理由同上：冷启动或 Rebuild 期间选中一行，对话不能等扫描结束。它只读文件、不开连接，store 线程在写库也不受影响。线程由 `Store::spawn` 一起启动，事件走 store 的同一条通道。
- **两个来源在同一张表里。** Claude 的 session 和 Codex 的线程（行键 `codex:<uuid>`）都来自同一个索引，store 线程的 `Indexer` 带着 `CodexDir::from_env()`（`ASM_CODEX_DIR` > `CODEX_HOME` > `~/.codex`）。Source 过滤（All / Claude / Codex）是 `Filter.source`，两个视图共用；工具栏的 Source 下拉带三个计数（`AppRoot.source_counts`，不受 Source 本身影响），Kind 的计数只算选中的来源。Kind 下拉总是列出 Claude 的四种，Codex 的四种（Subagent / Exec / App server / Other）只在有这种线程或它被关掉时列出，所以只有 Claude 数据时界面和以前一样，只多一个 Source 下拉。Codex 的 `history.jsonl` 只记 TUI 的 prompt，exec / app-server / subagent 的 prompt 数常是 0：「没有 prompt」按 `SessionRow.has_input`（prompt 数 > 0，或 Codex 线程有首条 prompt）算，Codex 行 prompt 数为 0 时显示 `—`；最近活动时间未知（core 记成 `updated_at = 0`）时，表格的 Updated 和详情都显示 `—`，不显示 1970 年，排序仍把它当最旧的。没有工作目录的线程和 history-only 的行归进 `(unknown project)`，显示名是 `Unknown project`，不隐藏
- **过滤和排序留在主线程。** 5488 行过滤加排序 0–1ms，10k 行排序 7ms，送到后台再传回来更慢，还多出一套同步问题。后台只做 SQLite 查询和文件扫描。

## 启动与扫描

store 线程启动后先自己走完一遍固定流程，然后才开始处理请求：

```text
读取模型目录并打开索引 → 读出全部行 → 读出账本的全部用量 → 增量扫描 → 重读模型目录 → 记录或窗口有改动则再读一次全部行
```

它发给界面的事件：

| 事件 | 内容 | 界面的处理 |
|---|---|---|
| `Loaded` | 索引里的全部行 | 整表替换 |
| `Usage { full: true }` | 账本里全部 session 的小时汇总，紧跟第一个 `Loaded` | 整份替换 `UsageData`，算今天的费用 |
| `UsageUnavailable` | 这次运行没有账本（更新版本写的账本，或读不了） | 状态栏 `Today —` |
| `Progress` | 已处理与总文件数；安静的扫描不发 | 状态栏进度 |
| `Session` | 扫描刚写入的一行（新增或有变化）；安静的扫描等事务提交后才一起发 | 按 session id 新增或替换 |
| `Usage { full: false }` | 这次扫描写过的 session 在账本里的小时汇总，在 `ScanDone` 之前；没有就不发 | 按 session id 替换，算今天的费用 |
| `ScanDone` | 扫描报告、消息数、索引大小、是不是安静的扫描（`quiet`） | 状态栏摘要（安静的扫描什么都没变时不改）；结束扫描计时 |
| `ScanSkipped` | 安静的扫描等不到索引或账本的锁，回滚了；在它之前这次扫描什么都没发 | 只结束扫描计时，界面没有反应 |
| `Conversation` | 读取线程读好的回合卡（`ConversationView`）或出错信息，带 `seq` 和读取 / 转换耗时 | 见下文"详情的读取" |
| `FavoriteChanged` | 收藏 / 取消收藏完成 | 通知提示；行沿 Session / Loaded 更新 |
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
- `Loaded { sessions, catalog, elapsed }` 把 `Arc<ModelCatalog>` 与整表一起交给主线程，主线程先替换目录再构造行；流式 `Session` 使用最近一次 `Loaded` 的目录。Ctx 比例、排序与 Metadata 都从同一份窗口计算，SQLite 不存窗口，目录变化无需重建索引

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

用量账本（core 的 `ledger.rs`，索引同目录的 `usage-ledger.sqlite`）在 `Db` 里接上：store 线程写索引时同时记账，界面不碰账本。账本只增不删，所以界面的 `UsageData` 也只替换、不删除：

- **只有启动时整份读一次**（`Usage { full: true }`）。之后每次扫描只发它写过的 session（`Usage { full: false }`，按 id 替换）。Rebuild 清空的是索引不是账本，这次扫描读不到的 session（记录文件已删、又不在 history.jsonl 里）不会出现在事件里，界面保留原来的用量（`store.rs` 的 `a_rebuild_does_not_drop_usage_the_ui_already_has`）
- **今天的费用在主线程算**：`roll_day` → `refresh_today` 对 `UsageData` 求 `[今天 4:00, 下一个 UTC 整点)` 的合计。上界取下一个整点而不是现在，因为账本按 UTC 整点存小时桶，取现在会漏掉当前这个小时。状态栏的 `Today …` 在这里格式化成字段，render 只取
- **用量日**（`AppRoot::usage_day`，4:00 起）是会话表时间预设、日期选择器快捷项和今天的唯一依据。它不在 render 里算：`roll_day` 在收到用量或扫描结束、窗口激活、定时器醒来时检查，换了日就重新应用时间过滤（`set_range`），再重算今天。所以跨过 4:00 后，最迟到下一次检查（不超过 10 分钟）才换日
- 账本不可用（`UsageUnavailable`）时状态栏是 `Today —`，其余照常。还没收到账本时状态栏不显示这一段

## Usage 视图

主窗口有两个视图（`AppRoot::view`，`model.rs` 的 `MainView`）：会话表和 Usage。切换只有一个入口 `AppRoot::set_view`（`⌃1` / `⌃2`、View 菜单、工具栏左端的 `Sessions | Usage`、状态栏的 `Today $…`、菜单栏菜单的 Open Sessions / Open Usage 都走它）。

- **Usage 屏幕上的一切来自一份快照**（`usage_view.rs` 的 `UsageSnapshot`），由纯函数 `UsageSnapshot::build(UsageData, 账本是否可用, 查询, 现在, 用量日, 时区)` 生成，render 只取其中的字符串。快照只在 Usage 显示时重算（`refresh_usage`）：切到 Usage、`roll_day`（收到用量、扫描结束、窗口激活、定时器醒来都会经过它）、过滤变化（`apply_filter`，只在 Project / Kind / Model 变了时）、范围 / 指标 / 点选某天变化。会话表显示时调用它直接返回；内容和上一份相同就不 `notify`，所以没有变化的扫描界面不动。在真实账本副本上重算一次 1.5–4.5ms
- **过滤与会话表共用**：Project、Kind（CLI / SDK / BG）、Model、Source 就是会话表的那几个，在 Usage 里改了，回到会话表照样生效。Codex 的用量还没接入（P3），Source = Codex 时快照是 `Empty::CodexUsage`（指标卡是 `—`，图的位置写 `CODEX_USAGE`），All 和 Claude 显示的都是 Claude 的用量；状态栏的 Today 不看 Source。Model 存的是去掉日期和 `[1m]` 的名字（`pricing::normalize`，账本就这样记模型），会话行的主模型（`SessionRow::primary_model`）也存成这样，两边才对得上；旧版本存下的带日期的值在比较时同样去掉。**主模型**：Claude 的 session 是花费最高的模型（`cost::primary_model`，没有用量就没有主模型）；Codex 的线程没有用量可比（P1 不读），退回 Codex 给它记的模型（`SessionSummary.models`，状态库或 Codex 账本里的那一个），所以 Model 下拉会计入 Codex 线程，按这个模型过滤能找到它们。Usage 里没有 Codex 的调用，选了 Codex 的模型时 Usage 是「没有调用」（Source = All / Claude）或「Codex 的用量还没读」（Source = Codex）。隐藏的项目、空 session、收藏、History、会话表的时间范围不影响 Usage（花掉的钱都要算）。Usage 的时间范围是自己的一套（`UsageState::range` / `custom`），和会话表的 Updated 互不影响
- **Usage 显示时不搜索**：扫描后的整表重读在 Usage 下只记下 `search_stale = Refresh`，在 Usage 里改过滤只记下 `Rerun`（取较重的那个）；回到会话表时 `set_view` 按记下的跑 `refresh_search` 或 `run_search`。原因是 Usage 每分钟扫一次，正则搜索一次可能要几秒，看不见的结果没必要跟着重跑
- **只属于会话表的动作在 Usage 下直接返回**：收藏（快捷键；抽屉头部的 ★ 是按钮）、Preview 1–4、隐藏项目、显示空 session、命中 / 回合跳转、正则 / 大小写开关。`⌘F` 先切回会话表再聚焦搜索框；Escape 在 Usage 下是 `usage_escape`（抽屉开着先关抽屉，否则 `leave_day` 退出点进去的那一天）；`⌘\` 在 Usage 下开关抽屉（`toggle_drawer`），没打开过 session 时不响应
- **点选某一天**（`drill_into_day`）只在多天的图上、那天有调用时生效，`range` 变成 `Day`，记下来的 `back` 是点之前的范围；Escape 或小标签的 ✕ 调 `leave_day` 回去。保存视图状态时 `Day` 存成 `back`

### 从 Usage 回到会话表

`drilldown.rs` 有三个入口（spec 在 `kb/plans/2026-11-16-usage-stats/usage-drilldown.md`）：

- **`reveal_session(id)`**：点 Usage 抽屉（见下节「Usage 抽屉」）里的标题；点「Most expensive sessions」的一行只在抽屉里打开它，不跳转。表格的全部行里没有它（`row_by_id`，记录和历史都没了）或它的项目被隐藏，就留在 Usage 弹通知。否则只放宽挡住它的：过滤由纯函数 `Filter::relaxed_for` 逐项算（Updated、Project、Kind、Model、Favorites、Empty sessions、Active；Active 开着时还要知道它在那些天里调用了什么，`CallsInRange`：一次都没有放宽 Active，只调用过别的模型放宽 Model）。搜索只在 `keeps_search` 说屏幕上的结果确定不会再变、而且有它时保留：搜索框里的词就是搜过的 `query`、`!search_pending`（这次搜索的第一批结果已经上屏；它不是「全部结果已返回」，正则扫描之后还会来，但只会添加命中，200 个的上限在搜索线程里，已上屏的命中不会被拿掉）、它在命中里，并且没有任何搜索要重跑：`search_stale` 为空（在 Usage 里改过 Project / Kind / Model 是 `Rerun`，扫描重读了表格是 `Refresh`，回到会话表都会重搜），这次跳转也没有放宽过滤。重搜的对象变多或数据变新，只留最新 200 个有命中的 session，旧结果完整不完整都保证不了它还在（usage-p4-rv R1.1）。否则清空搜索框并结束搜索（名字记作 `Search`），旧 `seq` 作废，迟到的结果被丢掉。表格在新搜索的第一批结果到达前一直留着旧命中，只看 `hit(id)` 会被旧命中骗过（R1）。放宽了什么就通知什么。先把 `wanted_id` 设成它，过滤变化途中选中别的行、或启动时还在等的选中，都让给它。然后切到会话表、选中、`scroll_to_row`（已经选中的行 `select_row` 不滚）、焦点给表格
- **`show_active_sessions(project)`**：项目行的 `↗`（`Some(key)`）或 Sessions 卡的 `↗`（`None`，Project / Kind / Model 不动）。把 Usage 当前范围换成具体的起止用量日（`ActiveRange`）存进 `Filter.active`，Updated 改成 Any time，清空搜索，切到会话表，焦点给表格。Usage 按同样的 Project / Kind / Model 算到、表格却没列出的 session 数大于 0 就通知，并分开说多少个记录已被清理（没有行）、多少个被会话表的其他过滤挡住
- **`clear_active`**：工具栏 `Active … ✕` 标签，只清 `active`，焦点给表格
- **Active 下的 Model 按调用比**：`Filter.active` 为 `Some` 时 `Filter::matches` 不看主模型，Model 的选择并进活动集合：`active_ids_for(filter)` = `UsageData::active_sessions(span, filter.model)`，也就是这段时间里调用过这个模型的 session，和 Usage 按调用过滤算到的是同一批。`apply_filter` 在 `active` 或 `model` 变了时重算集合，所以跳转后再换模型也按调用比；清掉 Active 后回到主模型。通知因此只剩三种原因：记录已清理、被其他过滤挡住、项目被隐藏

**「这段时间里有活动」的集合不在 `Filter` 里。** `Filter` 只存起止日；集合（`Arc<HashSet<SharedString>>`）由 `AppRoot` 用 core `UsageData::active_sessions(span)` 算好，交给表格 delegate（`set_active_ids`），`passes_filters` 多查一次哈希。`active` 为 `Some` 而集合还没给时一行都不列。集合在两处更新：`apply_filter` 发现 `active` 变了（先给集合再 `set_filter`，过滤只重算一次）；`on_store_events` 收到用量之后（`sync_active_ids`，集合真变了才动），这时按扫描刷新的规矩走 `relocate_selection(false)`，搜索中走 `refresh_search`。行内的 `↗` 在自己的点击处理里 `cx.stop_propagation()`，否则行的点击（在 Usage 里按项目过滤）也会触发

### Usage 抽屉

点「Most expensive sessions」的一行不离开 Usage：右侧开一个抽屉，里面是和会话表详情面板同一个组件（`detail.rs` 的头部加 Metadata / Conversation / Cost 三个 tab）。点抽屉的**标题文字**才走 `reveal_session` 回会话表。状态在 `usage_drawer.rs` 的 `UsageDrawer`（`AppRoot.usage_drawer`）：`session`（关了也留着，`⌘\` 再开）、自己的 `DetailState`、`seq`、`open`、自己的 `ResizableState`（宽度单独记，默认 `DETAIL_W`，可拖 360–1200）。不写进 `state.json`，重启不恢复；两个视图来回切时保留。

- **按视图取面板，不另写一套绘制。** 两个视图不会在同一帧渲染，监听器也只在看得见的元素上触发，所以渲染代码用 `AppRoot::shown_session()` / `shown_detail()` / `shown_detail_mut()`：`Sessions` 返回 `selected` 和 `detail`，`Usage` 返回抽屉的 `session` 和 `detail`。`render_detail`、头部和按钮、`render_metadata` / `render_files` / `resume_value`、`turn_cards.rs` 的全部绘制函数和它们的监听器、`set_detail_tab` 都走这组访问器。
- **跟会话表选中绑定的逻辑继续直接用 `self.detail` / `self.selected`**：`select_row`、`relocate_selection`、`show_conversation`、`sync_projection`（状态栏的换模型预估只看会话表面板）、`step_hit` / `step_turn`、`first_frame_probe`（Usage 下不画）/ `detail_timing`、各 autoplay。抽屉里没有搜索，读对话不传 matcher：没有命中标记、命中导航，`[` / `]` 的提示不显示。
- **读取走 `ReadLane::Usage`**（见「详情的读取」）。`open_in_drawer(id)`：表格里没有这一行就 `say(GONE_NOTICE)`，抽屉不动；打开的就是抽屉现在这个（且没读失败）就不重读；否则 `begin_loading`、发读取、`actions::check`、`open = true`、打印 `drawer: <短 id>`（测试和导览脚本靠这行）、焦点留在 `usage_view.focus`。`StoreEvent::Conversation` 先按会话表的 `conversation_seq` 匹配，不匹配再按 `usage_drawer.seq` 和 session id 交给抽屉。
- **数据变了只换行不重读**：`on_store_events` 的 `data_changed`（扫描、收藏）里 `refresh_drawer_row` 用 `row_by_id` 换掉抽屉的 `Arc<SessionRow>` 并重新 `actions::check`；行没了就保留旧的。
- **头部按钮作用于本面板的行**：都显式传 `Some(row.id)`（★ 走 `favorite_session(&row.id)`），不靠 `action_target(None)`（那是会话表选中的行）。抽屉里的提示不写快捷键，`⌘C` / `⇧⌘C` 只在 `DataTable` 的上下文里生效。Copy resume 在两个视图里都只有图标。抽屉头部多一个 ✕（`close_drawer`），标题是链接（悬停 accent 色加下划线，提示 `Show in session table`）。
- **键盘**：Usage 下 Escape 先关抽屉再退出点开的那一天（`usage_escape`），`⌘\` 开关抽屉；焦点始终在 `usage_view.focus`，关抽屉、开抽屉都调 `focus_view`。
- **布局**：抽屉挤占内容宽度，不做浮层（宽布局下 session 列表在右栏，浮层会盖住它，用户没法再点别的 session）。`usage-view` 的 div 里放 `h_resizable("usage-main")`，key context 和焦点不变。Usage 内容是否堆叠（`NARROW_W`）按内容区宽度判断（`usage_content_width`：抽屉开着时取 resizable 的第一块尺寸，还没排过版就用窗口宽减 `DETAIL_W`），所以 1440 宽的窗口打开抽屉后内容区 860，会变成堆叠布局。`AppRoot` 观察抽屉的 `ResizableState`，拖动时重新判断。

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

## 窗口隐藏之后

关窗不是关窗：红色按钮（`on_window_should_close` 的回调返回 false）、`⌘W` 和 File > Close Window（`CloseWindow` action）都走 `AppRoot::close_requested`，它把窗口 `orderOut:` 掉、把 activation policy 切到 Accessory（没有 Dock 图标、不在 `⌘Tab`、菜单栏交还给别的应用），记下 `window_hidden`。窗口对象、`AppRoot`、`Store`、搜索线程、所有任务都原样留着，所以：

| 部分 | 窗口隐藏时 |
|---|---|
| store / 读取 / 搜索线程 | 照常运行，请求和事件照常进出 |
| 自动扫描的定时器 | 每 600 秒醒一次（是 `AppRoot` 的任务，实体还在）；隐藏前停在 Usage 也是 600 秒，重新显示后回到每分钟 |
| 事件的应用 | 照常：行、用量、今天的费用都更新到 `AppRoot` 里 |
| 渲染 | 不发生：GPUI 在窗口被遮挡时停掉 display link，`cx.notify()` 只标脏，重开时一次重绘（usage-p2-probe 实测隐藏期间 `render` 调用 0 次）。所以 `on_store_events` 不需要为隐藏的窗口跳过任何计算 |
| 菜单栏项 | `sync_resident` 在扫描开始 / 结束、收到用量、换日时把标题和三行信息推过去，内容没变就不推 |
| 出错 | `Failed` 只改状态栏（看不见）和菜单第三行的计数；不弹通知。通知只由窗口里的操作引起，窗口隐藏时不会发生。store 线程已经不在时（索引打不开），扫描当场算失败，见「出错时」 |

菜单栏菜单的命令从 AppKit 进来：菜单项的 target（`resident::MenuTarget`，`define_class!` 定义的 NSObject）只把一个 `ResidentCommand` 送进 `async_channel`，`AppRoot::listen_to_menu` 起的任务收到后调 `on_resident_command`。AppKit 的回调里不碰 GPUI 的 `App`（那时它可能正被借用）。Finder / Spotlight 再次打开应用时 AppKit 调 `applicationShouldHandleReopen:`（只在没有可见窗口时），`main()` 里的 `on_reopen` 往同一条通道送 `OpenSessions`。

重开（`show_window`）的顺序固定：先切回 Regular，再 `cx.activate(true)`（`activateIgnoringOtherApps:`），再 `window.activate_window()`，然后焦点给表格、`roll_day`、`auto_scan("window shown")`。用户点了 Open Sessions、或在 Finder 里再次打开应用时，在这之前还有一步：AppKit 的回调里当场调 `resident::bring_forward`（切 Regular，再 `NSApp.activate()`），之后才把命令送进通道。原因：macOS 14 起激活是协作式的，`NSApp.activate()` 紧跟用户自己的操作时才生效（试验：真实点击后 1/1，定时器触发 0/4）；`activateIgnoringOtherApps:` 不需要点击，前台是终端、Finder 时有效，前台是游戏时 3 次都被拒绝（usage-p2-accept）。两条都走：点击和 Finder 靠前者，autoplay 这类没有点击的路径靠后者。实测（usage-p2-resident-r1，Finder 在前台）：点击 Open Sessions、程序化选 Open Sessions、`open` 再次打开 bundle，三种都 `active=true`，菜单栏换回本应用的菜单，Dock 图标回来。Finder 再次打开时 LaunchServices 先把应用（还是 Accessory）激活了，回调里才切 Regular（日志 `active before: true`），菜单栏照样回来。`activateIgnoringOtherApps:` 已被 Apple 标为弃用，哪天失效了，autoplay 拿不到前台，用户的路径不受影响。

第一次关窗（`state.json` 的 `resident_notice_shown` 为假）先弹 `window.prompt`（窗口上的 sheet），答案经一个任务回来：「好」隐藏窗口，「立即退出」退出；两种都把标记写进 `state.json`。对话框开着时再次关窗什么都不做。

退出只有 `cx.quit()` 一条路（`⌘Q` 的 `Quit` action、菜单栏菜单的 Quit、「立即退出」）；`NSApp terminate:`（Sparkle 的 Install and Relaunch、注销、关机）不经过 `windowShouldClose:`，不受影响。`main()` 写明 `QuitMode::Explicit`，最后一个窗口关掉也不退出（窗口其实从不关）。

### 扫描期间请求要排队

store 线程是单循环，扫描进行中到达的请求（收藏、取消收藏、换收藏目录）要等扫描结束。详情面板不受影响：它的对话走读取线程（下一节），冷启动或 Rebuild 期间选中一行，对话照常出现。

## 详情的读取

`Store::read_conversation(session_id, 记录文件路径, 项目目录, matcher)` 把请求交给 `asm-reader` 线程，返回这次请求的 `seq`。线程读文件（core 的 `read_conversation`，给了 matcher 就顺便标出命中），再在同一条线程上转换成回合卡（app 的 `conversation::build`），发出 `Conversation` 事件。`session_id` 是 core 的 `SessionId`（来源 + 原始 ID），事件带回同一个值，主线程用它和行的 `SessionRow.session_id` 比较，不比行的字符串 id。

读取线程的队列里是 `ReadRequest`，三种：

| 请求 | 入口 | 做什么 | 回应 |
|---|---|---|---|
| `Conversation` | `Store::read_conversation(lane, …)` | 读记录文件 | `Conversation` |
| `History` | `Store::read_history(lane, session_id, encoded_dir, matcher)`（`session_id` 是带来源的 `SessionId`，`encoded_dir` 是 `history.jsonl` 分组用的目录名） | 读 `history.jsonl` 里这个 History session 的 prompt（core `history_prompts`，分组和表格一致），每个 prompt 一张卡（`conversation_from_history`） | `Conversation`，和记录文件的同一种事件 |
| `Export` | `Store::export(记录文件, 目标路径)` | core `read_transcript` 得到和 `asm transcript` 逐字相同的 TXT，写到目标路径 | `Exported { dest, result }`：成功是跳过的坏行数，失败是说明。不走 `Failed`，那个事件会把状态栏改成索引出错 |

- **新请求取代旧请求，做法照搬搜索，只对 `Conversation` / `History` 生效，按通道（`ReadLane`）分开取代。** 会话表的详情面板（`Table`）和 Usage 的抽屉（`Usage`）各有一条通道：`seq` 仍由一个全局计数器分配、全局唯一，`Newest` 按通道记各自最新的 `seq`。线程每次醒来先把队列里积压的请求取完，其中的导出按到达顺序全部执行，`Conversation` / `History` 每条通道只读它最后一个；开始读之前和读完之后各看一次这条通道最新的 `seq`，过期就不发。所以快速换行时只有最后选中的那个 session 被读，界面收到的同一通道的 `Conversation` 事件序号只增不减；界面仍要按 `seq` 和对应面板的 session 核对再用（`conversation_seq` 属于会话表，`usage_drawer.seq` 属于抽屉）。分通道的原因：在 Usage 里改 Project / Kind / Model 会让会话表重新选中一行（`relocate_selection` → `open_conversation`），这时马上在抽屉里开一个 session，单通道的话会话表那次读取被丢掉，详情面板停在 Loading；`reads_of_the_two_panels_do_not_supersede_each_other` 和 `the_drawer_and_the_detail_panel_keep_their_own_sessions` 守着这一点。导出没有 `seq`，换行再快也不会被丢掉（`store.rs` 的 `an_export_is_not_superseded_by_a_conversation_request`）
- **History session 走同一条路。** 选中它（`SessionRow.transcript_path` 为 `None`）时 `AppRoot::read_conversation` 发的是 `read_history`，返回同一种 `Conversation` 事件，取代、核对、搜索重读都一样。`ConversationView.history` 为 true，每张卡是 `prompt_only`：只有卡头（`TURN n`、时间、prompt），行表里一张卡就是一行 `Row::Head`，没有状态灯、刻度和卡尾；顶栏写 `N prompts from history.jsonl`，顶栏下面一块虚线框说明记录文件已被清理。搜索模式不读 history（和 Python 脚本一致），所以搜索时表格不会列出 History session，它的卡片在界面上碰不到命中标记；读取线程照样会标（`store.rs` 的测试）
- **转换也在读取线程上做。** 卡片上的全部字符串（时间、用时、统计行、结果摘要、折叠位置）都在转换时算好，主线程只拿 `Arc<ConversationView>` 生成行表（`conversation::rows`）和绘制。记录文件读完就在读取线程上释放，内存里只留截断后的文本。release 下 70MB 的 `5f6eea99` 读取约 18ms、转换 0.2ms；465 次工具调用的 `4e5802b6` 读取 21ms、转换 1.1ms
- **`ConversationView.pattern` 记着读取时用的 `Matcher::pattern()`**（带大小写标记）。搜索词变了要重读才能重新标记（详情里没有全文的缓存）；pattern 相同就不必重读
- **读不了文件不会带走线程。** 文件被删、没有权限时，事件里是 `Err(说明)`，下一个请求照常处理

界面这一侧（`main.rs`、`toolbar.rs`）：

| 时机 | 做什么 |
|---|---|
| 选中换了 session | 详情清空成骨架（`DetailState::begin_loading`，上一个 session 的内容不留在屏幕上，Metadata 的文件列表也收起），带当前搜索的 `Matcher` 发请求（有记录文件的 `read_conversation`，History session 的 `read_history`），记下返回的 `seq` 和这次请求的 pattern |
| 收到 `Conversation` | `seq` 等于最新一次请求、`session_id` 是当前选中的才用。屏幕上已经有这个 session 的对话（为新搜索重读）就保留展开状态，否则全部折叠；都停在第一个命中位置，没有搜索时回到顶部 |
| 搜索重跑（`run_search`；扫描后的 `refresh_search` 不改查询，不读） | 新 `Matcher::pattern()` 和最近一次请求的 pattern 不同才重读；过滤变化、扫描后整表重读引起的重搜 pattern 不变，不读文件（`keyboard_tests.rs` 有测试）。重读期间旧内容留在屏幕上 |
| 读取失败 | 对话区显示事件里的说明 |
| 这一行读不了（core 的 `reader()` 是 `Reader::Unsupported`：Codex 的线程，P2 才读正文） | 不进骨架，直接 `DetailState::unsupported()`（`Load::Unsupported`），对话区写「comes in a later version」那句（`CODEX_CONVERSATION_LATER`），不当成失败；请求照常发，store 拒绝后回来的 `Err` 在这一行上仍落成 `Unsupported`。Usage 抽屉相同。Cost tab 对 Codex 行也只写一句说明（`CODEX_USAGE_LATER`） |

每次换 session，第一帧画出对话时 stdout 打一行 `detail: <短 id> <大小> read <ms> build <ms> first frame <ms>`，起点是 `select_row`，终点是这一帧的 paint（列表后面的一个 `canvas` 在 paint 阶段打这行）。debug 下 70MB 的 `5f6eea99` 约 read 21ms、build 0.7ms、first frame 50–70ms。

## 操作入口

复制 resume 命令、复制 session ID、在 Finder 中显示记录文件、打开项目目录、导出 TXT、收藏，都在 `actions.rs`。详情标题行的按钮、表格行的右键菜单、`⌘C` / `⇧⌘C` 三个入口派发同一组 action，处理函数只写一遍：

- **action 带 `id: Option<String>`。** 右键菜单派发 `Some(那一行的 id)`，作用于右键点中的行（不一定是选中的行，右键不改选中）；快捷键绑定的是 `None`，和标题行按钮一样作用于选中的行
- **`⌘C` 优先复制 Conversation 的文字选区。** 在会话表里没有文字选区时复制 session ID。Usage 抽屉走组件库的 Copy action，由应用写入选区以保留代码的空白。搜索框处理自己的复制，复制 ID 按钮和行右键继续执行指定的会话操作
- **能不能做由纯函数 `actions::available(row, 原记录在不在, 项目目录在不在)` 决定**，每项是 `Ok` 或带英文原因的 `Err`。不能做时标题行按钮置灰、悬停提示写原因，菜单项置灰，快捷键弹通知说明原因、什么也不复制
- **可用性要碰文件系统（`is_dir`、收藏的原记录 `is_file`），只在需要时由 `actions::check` 做**：选中一行时（`select_row`，结果存在 `DetailState::actions`，标题行和 Metadata 的 Resume 一行读它）、打开右键菜单时、执行 action 时各做一次，每次两三个 stat。不放进 `SessionRow::from_summary`：那是整表加载的路径，几千行逐个 stat 不值得。`SessionTableDelegate` 创建时带着 `ClaudeDir`，菜单才能查收藏的原记录
- **Codex 的行另算**（`actions::available_codex`，`SessionRow.codex` 带着 core 的 `SessionSummary`，直接交给 core 判断）：复制 ID 复制原始 UUID（不带 `codex:`）；复制 resume 用 core `codex_resume_command`（`CODEX_HOME` 不是默认值时带上它，`-C '<cwd>'` 照样单引号），不能恢复时置灰，原因就是 `ResumeBlocker::reason()`；在 Finder 中显示用 `CodexDir::locate_rollout` 现找 rollout（Codex 会把它挪进 `archived_sessions/`、压缩成 `.jsonl.zst`），找不到时置灰并说明是被删了（`CODEX_DELETED`，只剩 history）还是没找到（`CODEX_NO_ROLLOUT`）。同一次检查发现 rollout 已经不在时，core 原本给出的恢复命令也作废，置灰的原因是 `NoRecord`；core 自己给出的原因（Deleted、fork 缺祖先等）更具体，照旧保留（返工 r1 的 A3）。只在扫描找到过 rollout 时才现找：扫描没找到的（被删的、从没写过的）每次选中都要走一遍两个目录树，等下一次扫描就行（A6）；打开项目目录用 `cwd`；导出和收藏置灰（`CODEX_NO_EXPORT` / `CODEX_NO_FAVORITE`，P2 再做）。`check` 对 Codex 行做的 stat 是 cwd 和 rollout 两处。`SessionTableDelegate` 也带着 `CodexDir`，右键菜单和标题栏算出的是同一份（`menu_actions`，测试逐行比对两者和抽屉）。Claude 的行不变
- **恢复命令**：项目目录在时 `cd '<项目目录>' && claude --resume <id>`（路径总是单引号，里面的单引号写成 `'\''`），目录不在时 `claude --resume <id>`（Claude Code 2.1.223 起按 id 在所有项目里找）；只剩收藏副本时不提供。依据见 `kb/sessions/2026-10-27-asm-m4b-resume.md`
- **导出**：保存对话框的默认目录是这次运行里上一次导出的目录（`AppRoot::last_export_dir`，不持久化），第一次是"下载"；默认文件名 `<项目名>-<id 前 8 位>.txt`。选好路径后交给读取线程写，`Exported` 到了再弹通知

## 收藏与目录切换

收藏、取消收藏和更换目录都在 store 线程执行，与扫描串行。界面发出 `Favorite`、`Unfavorite` 或 `SetFavoritesDir`，文件操作完成后扫描更新行，再发送完成通知。取消最后一份副本前，界面等待原生确认框；文件选择器和确认框关闭后把焦点还给当前视图。

扫描先发现原目录和收藏目录，再按 session id 去重，收藏始终优先。路径离开本次发现集合后会移除其增量状态；同 id 有另一份胜出时从头重读，避免旧消息或费用重复。所有主文件和 subagent 状态最终只指向胜出的路径。

索引 meta 保存两个根目录。CLI 使用不同根目录扫描同一个索引会拒绝操作，提示指定其他 `--db` 或显式重建；桌面启动遇到根目录变化自动重建。正常迁移先移动文件，再保存共享配置并更新 meta，最后扫描；失败回滚已移动文件。

收藏路径配置保存在索引旁的 `config.json`，只有「仅看收藏」属于 `state.json` 视图状态。

## 搜索

搜索的对象由界面决定：通过当前过滤条件的 session，从新到旧。搜索线程只在这个范围里找，最多返回最新的 200 个有命中的 session。所以搜索结果始终是过滤结果的子集，不需要在两边各实现一遍过滤条件。

文本模式一次返回全部结果；正则模式每扫完一批（32 个）session 就返回一批，结果边扫边出。

### 两种来源

搜索对象里 Claude 和 Codex 的行混在一起，按更新时间从新到旧（`SearchTarget` 带 `history`：Codex 行在历史库里的视图，`SessionSummary::history_view`）。

- **文本模式**：两种来源都查全文索引，不再按来源过滤。Codex 的命中带第一个命中的逻辑地址（`SessionHit::first_at` → `RowHit::at`）
- **正则模式**：Claude 读 transcript（字节预过滤 + 解析）。Codex 线程在 core `search::codex` 里分两条路（决定 19），不用 Claude 的字节预过滤：
  - 不带 Tools：读本索引里这条线程的 `messages` 行（`Searcher::spawn` 把索引路径交给 `CodexSearch::with_index`），再从历史库补读索引之后 Codex 新加的条目。索引行跟历史库对不上时（索引落后、旧条目或回合变了、索引里没有这条线程），或查索引出错（重建前后缺表），这条线程改读历史库，结果不变，不计入读不了。规则见 [Codex 数据格式](codex-session-data-format.md) §8.2
  - 带 Tools：从历史库按页读条目（每页 512 条，各自一条短查询），SQL 取全部类型
  
  命中按阅读顺序排（先祖先段、再回合在段内的位置 `HistoryTurn::order`、再条目和段），所以表格里的第一个命中就是对话里第一个能看到的、也是索引给的第一个命中。`RowHit::at` 是它的逻辑地址
- 没有历史库视图的 Codex 行（被删的线程只剩 `history.jsonl` 的 prompt、读 rollout 的行）不做正则扫描；History 行照旧不参与搜索
- 历史库打不开（不存在、被锁、表结构不认得）时这些线程跳过并计数（`SearchSummary::unread`），状态栏写 `N Codex threads not readable now`，Claude 照常出结果；这次扫描里打开失败一次就不再重试（每次重试可能要等 500ms 的锁）。某条线程读到一半失败只跳过它；请求发出后 Codex 删掉的线程（历史库里没了）也算读不了，不算没命中
- 标签：Claude 的工具按名字（`tool_use:Bash` 等），Codex 的按条目类型（`tool_use:commandExecution` / `fileChange` / `webSearch`）；MCP 调用按它自己的工具名（`tool_use:<tool>`），所以只有 `tool_use` 能一起选中。Codex 的推理摘要是 `thinking`，工具输出是 `tool_result`，和 Claude 一样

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

`ctrl-1` / `ctrl-2` 不绑上下文，搜索框里也能切（`⌘1`–`⌘4` 已是 Preview 模式）。单键快捷键都绑在表格的上下文（`"DataTable"`）上，搜索框里打字不受影响：`n` / `shift-n` 在命中之间跳，`[` / `]` 在卡片之间跳。`[` / `]` 只在详情面板显示、且停在 Conversation tab 时起作用（`AppRoot::step_turn`）：把下一张卡（回合或 AUTO，不含 compact 分隔线）的卡头滚到顶端，`[` 先回到当前卡的开头；到第一张或最后一张不动，不改变展开状态（`DetailState::step_turn`，`keyboard_tests.rs` 的 `brackets_*` 两个测试）。

## 视图状态的保存

| 保存 | 不保存 |
|---|---|
| Preview 模式 | 搜索词 |
| 排序的列与方向 | 按 Matches 列的排序（离开搜索后这一列就不存在了） |
| 项目筛选、时间范围（含自定义区间的起止日）、Kind 筛选、Source 筛选（`source`，旧文件没有这个字段时是 All） | 详情面板当前的 tab |
| 隐藏的项目、是否显示没有 prompt 的 session | 窗口大小与位置、分栏宽度 |
| 详情面板是否可见 | 滚动位置 |
| 选中的 session | |
| 搜索选项（模式、大小写、Scope、Labels） | |
| 第一次关窗的说明是否已经显示过（`resident_notice_shown`） | |
| 停在哪个视图（`view`） | Usage 里点进去的那一天（存成点之前的范围） |
| Usage 的范围（`usage_range`）、自定义区间的起止日（`usage_custom_range`）、图的指标（`usage_metric`） | Usage 的滚动位置 |
| | 「这段时间里有活动」的过滤（`Filter.active`）：它是一次跳转的上下文；跳转时设的 Updated Any time 照常保存 |

规则：

- **凡是可能改变上述状态的操作之后都尝试保存，内容与上次保存的相同就不写盘。** 表格的任何变动都会触发一次尝试，包括与视图状态无关的变动，所以比较是必须的
- **读取时尽量宽容。** 文件不存在或内容损坏用默认值；缺少的字段取默认值，不认识的字段忽略。新版本加字段不需要迁移，旧文件照常可用。新加的字段必须有合理的默认值，例如 Kind 筛选的默认是全选
- **选中还在等待恢复时保存，写进去的是等待恢复的那个 id。** 否则启动后行还没出现就改了一次过滤条件，上次的选中就丢了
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
- `crates/app/src/resident.rs` — 菜单栏项与菜单（`install`、`Resident`、`MenuTarget`）、隐藏窗口与 activation policy、菜单文字的纯函数（标题取整、三行信息、连续失败的判定）
- `crates/app/src/keyboard_tests.rs` — 启动焦点与搜索的键盘路径（`cmd-f`、Enter、Escape、`n`、`cmd-g`）、`cmd-c` / `cmd-shift-c` 复制（用测试平台的剪贴板）的行为测试；状态栏的 Today、自动扫描（定时、窗口激活、30 秒节流、不改摘要、不滚回选中行）、跨过 4:00 换日；关窗即隐藏（红色按钮、`cmd-w`）、隐藏时定时扫描与 Scan Now、重开后视图不变且焦点在表格、第一次关窗的说明只弹一次；Usage 视图的切换与焦点、只属于会话表的快捷键在 Usage 下无效、点选某天与 Escape、共用的过滤、每分钟扫描与隐藏后回到十分钟、Usage 下推迟的搜索、重启后恢复视图；从 Usage 跳转（选中与焦点、只放宽挡住的过滤、清空搜索、没有行 / 项目被隐藏时留在 Usage、`↗` 设 Active、通知的计数、标签的 ✕、Active 下的搜索、重启后不恢复 Active、扫描后列表跟着变），以及 `↗` 不冒泡到行、Sessions 卡和标签的鼠标点击；返工补的：新搜索还在路上或搜索词还在防抖时点 session（在同一次 update 里发起搜索再点，然后手动投递那次搜索的结果）、Usage 里放宽过滤或扫描重读表格之后点旧命中（同一次 update 里点完，有搜索在途就投递一个不含它的「更新的 200 个」）、Active 下按调用比的 Model（A / B / C 三个 session）、会话表工具栏和 Usage 指标卡在窄窗口下（`simulate_resize`）、Usage 工具栏的分隔线不落在行末、通知不挡 Sessions 卡的 `↗`；Codex（P1，用 core 的 Codex fixture 副本，`copy_codex`）：Source 过滤的计数、搜索重跑、保存与旧文件恢复，标题栏 / 右键菜单 / 抽屉的可用性逐行一致，不能恢复的原因，cwd 带空格和单引号的 `⌘C` / `⇧⌘C`，扫描新增 Codex 行不抢选中、Codex 删掉的线程随重读消失，用量单元格不是 0，Conversation 的说明，Source = Codex 时的 Usage，状态栏的没读全提示，只有 Claude 数据时的界面
- `crates/core/src/ledger.rs`、`crates/core/src/usage.rs` — 账本与 4:00 分日、`UsageData` 的合计；表结构与迁移规则见 [数据层设计](data-layer-design.md)
- `crates/core/src/index/indexer.rs` — 流式扫描与单事务写入
- `kb/notes/2026-09-21-m2-real-data.md`、`kb/notes/2026-09-21-m3-search.md` — 上述数字的来源与当时的取舍

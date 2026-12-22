# Agent Session Manager

macOS 桌面应用（Rust + GPUI / gpui-kit），以表格列出本机所有 Claude Code session：过滤、表头排序、全文搜索、详情面板、费用分析。核心诉求是界面响应与查询速度。

## 当前状态

Codex 本机会话接入已完成（2026-11-25，P0–P4）。涉及双来源会话、Codex 历史库读取或用量归属前，先读 `kb/plans/2026-11-23-codex-integration/index.md`，再按来源身份重构（P0，只动 Claude 数据、行为不变）、发现与恢复、搜索与阅读、用量与缓存、CLI 五期进入对应规格。Codex 的列表读状态库、对话只读历史库、用量读 rollout（明文或 `.jsonl.zst`）。P0 已完成（2026-11-24，`kb/sessions/2026-11-23-cdx-p0-*.md`）：会话身份是来源 + 原始 ID（Claude 行键仍是裸 ID，Codex 用 `codex:<thread-id>`），内容能否阅读、导出、恢复由定位类型按来源和载体算；项目按真实路径归并，`encoded_dir` 降为别名（`state.json` 和账本里仍存目录名）；默认索引换成 `index-multi.sqlite` / `index-cli-multi.sqlite`，账本按来源分批。P1 已完成（2026-11-24，`kb/sessions/2026-11-24-cdx-p1-*.md`）：同一次扫描读 Codex 的状态库、`history.jsonl`、`session_index.jsonl` 和 rollout 首行，写出 Codex 行（Kind、项目、标题、时间、内容在哪、恢复命令或不能恢复的原因），格式与降级规则见 `kb/docs/codex-session-data-format.md`；Codex 持久库 `usage-ledger-codex.sqlite` 记每条线程的元数据，线程被 `codex delete` 后仍保留项目和标题；两次扫描交错时按只增计数判断谁新，不看墙钟。界面里两种来源混排，有 Source 过滤（写进 `state.json`），Codex 行缺的用量显示 `—`；P1 时 `asm` 扫描读 Codex、命令仍只答 Claude，P4 起改为跨来源。项目别名只用来让 Codex 行认出 Claude 目录名存的项目过滤，Claude 行仍按自己的目录名匹配。P2 已完成（2026-11-24，`kb/sessions/2026-11-24-cdx-p2-*.md`）：对话只读 Codex 历史库，读取器输出和 Claude 同一套 `Conversation`，回合规则只在 core 一处；prompt / reply / thinking 带逻辑地址（回合、条目、段）进 `messages` 和 FTS，按投影序号增量；正则不带 Tools 时读索引里的 Codex 行、尾部从历史库补读，带 Tools 按页读历史库；详情、命中跳转、导出 TXT 与 Claude 共用回合卡和精简导出格式（中间进度文本两种来源都不导出）；收藏快照存 `favorites/codex/<thread-id>/`，原件清理后仍能搜索、阅读、导出。Codex 自己不会写出的损坏数据只保证不 panic、不卡住、不连累其他线程（各卡片排序可能不一致）。P3 已完成（2026-11-25，`kb/sessions/2026-11-2*-cdx-p3-*.md`）：用量只按 rollout 的 `token_usage_record` 入账（线程 + 响应 ID 去重，弱观测只补空缺、不抹掉已知事实，同级的当前直接观测可更正），子线程归父会话只算一次，fork 只计自己的 `usage`；逐响应事实、归属与小时汇总存在 Codex 持久库 v2，子线程原件删掉后父行和账本仍一致，重建与账本损坏都先从索引的两张调用表抢救；`scripts/codex-usage/` 是独立的 Python 对账（入账、估价、读缓存下降），改入账、计价或诊断要两边一起改。估价用 `kb/refs/openai-api-pricing.md` 核实过的 OpenAI 单价（长 prompt 档按模型阈值），估不了的部分不算 $0：未知显示 `—`，部分估价的正金额带 `*`，Claude-only 的显示与 P3 前相同。Codex 缓存诊断只报同一主线程、同一模型、上下文连续时读缓存少 ≥ 10k 的「读取下降」，压缩、换模型、回滚只断开比较、作为相邻观察，原因无证据时为未知，不说「重建」。P4 已完成（2026-11-25，`kb/sessions/2026-11-25-cdx-p4-*.md`）：`asm` 的 agent 命令（search / projects / session / transcript / cost / cache / favorite / unfavorite / favorites-dir / index / stats）默认跨两种来源，`--provider` 限定来源，全局 `--codex-dir`；按 `CLAUDE_CODE_SESSION_ID` / `CODEX_THREAD_ID` 排除正在提问的会话（`--include-self` 例外），同一 ID 或前缀跨来源命中时报歧义、不默选；`list` / `search-old` / `session-old` 仍只答 Claude（`make parity` 的基准）。只有 Claude 数据时，agent 命令的文字与 JSON 和 P4 前逐字相同。CLI 的估价与缓存沿用 P3 口径，和界面共用金额格式；Codex 的读取下降带调用序号，相邻观察只列调用号相差一的事件；`cost --compare` 只比有客户端金额的记录。只有收藏根变了时，`asm` 自动重建自己的索引。app 与 `asm` 的索引仍分开（v1.1.0 时决定不合并，`asm` 还没打进 app）；多来源版本已随 v1.1.0 发布（2026-12-01）。

Antigravity CLI（`agy`）本机会话接入已完成（2026-11-27，`kb/plans/2026-11-24-agy-integration/index.md`，P1–P4，建在 Codex 的多来源底座上），涉及 agy 数据前先读它和 `kb/docs/agy-session-data-format.md`。P1 发现与恢复已完成（2026-11-25，`kb/sessions/2026-11-25-agy-p1-*.md`）：同一次扫描读 agy 的状态库 `conversation_summaries.db`（只读，规则同 Codex）、`annotations/`、`history.jsonl` 和 `brain/` / `conversations/` 的存在性，写出 `agy:<id>` 行；agy 持久库 `usage-ledger-agy.sqlite`（主键 `(source_root, id)`）记见过的会话，被 agy 清理后保留为已删除的行。界面有 Source = Antigravity、`AGY` 徽章、agy 的 Metadata 与会话操作。agy 不认 `ANTIGRAVITY_APP_DATA_DIR`（那只是它给子进程的输出），换数据目录只能改 `HOME`，所以非默认根的会话恢复置灰；agy 对找不到的 ID 静默新开会话，缺会话库的行也置灰。P2 搜索、阅读与收藏已完成（2026-11-26，`kb/sessions/2026-11-2*-agy-p2-*.md`）：`transcript_full.jsonl` 只由 core `agy/conversation.rs` 解释一次，回合卡、导出 TXT、`messages` / FTS（按读取位置增量）、表格派生列和正则扫描（`search/agy.rs`，复用卡片的组装，整份读进内存、不 mmap）都出自它；命中位置也在 core（`agy::conversation::hit_places`，调用的输入与输出各算一处），所以行上的计数等于详情能走到的命中数。详情面板与 Usage 抽屉都能读 agy 行，无日志、仅后续提示、空日志给出说明；被重试过的 API 错误是卡内步骤（Tools 范围可搜），只有停在卡尾的错误不搜。收藏存为 `favorites/agy/<id>/` 快照包（manifest + 日志副本 + 引用的媒体），收藏行读包里的日志；收藏期间 agy 持久库照记原件（同 Codex）。P3 用量与缓存已完成（2026-11-26，`kb/sessions/2026-11-26-agy-p3-*.md`）：用量从 `PLANNER_RESPONSE` 入账（三个 token 字段都没有的不算调用，超过 `1 << 40` 的计数按缺字段），持久库 v2 存逐响应、归属与小时汇总，索引 `agy_calls`，用量列只由 `Db::refresh_agy_usage` 写；努力档后缀只对 agy 剥（`pricing::agy_base_model`，`normalize` 不剥），Gemini 单价见 `kb/refs/gemini-api-pricing.md`；读取下降只在 `agy/cache.rs::diagnose` 判定、不存表。`scripts/agy-usage/` 是独立的 Python 对账（入账、归属、4:00 分日、估价、Ctx、读取下降，`--ledger` / `--index` 比索引和持久库），改 agy 的入账、计价或诊断要两边一起改。Usage 的份额在缺口全是整次未计价时按已计价部分算（三来源共用 `UsageTotals::shares`）。P4 CLI 已完成（2026-11-27，`kb/sessions/2026-11-2*-agy-p4-*.md`）：`asm` 的 agent 命令默认跨三种来源，`--provider agy`、全局 `--agy-dir`，按 `ANTIGRAVITY_CONVERSATION_ID` 排除当前 agy 会话；`transcript` 解析 ID 时只读打开 `--db` 同目录的 agy 持久库，已删除的行也参与歧义；没有任何 agy 记录的根按无根处理（`index/agy.rs::holds_no_records` 一处判定，CLI 与状态栏都不提示），只有 Claude + Codex 时 `asm` 输出与接入前逐字相同。agy 根按 `ASM_AGY_DIR` > `ANTIGRAVITY_APP_DATA_DIR` > `~/.gemini/antigravity-cli` 解析。

缓存快过期提醒（`kb/plans/2026-11-23-cache-expiry-reminder/`，两期）第 1 期已完成并随 v1.2.0 发布（2026-12-01，`kb/sessions/2026-12-01-cer-p1-dev.md`、`kb/sessions/2026-12-01-cer-p1-accept.md`）：
- 机制：`asm-live` 线程每 15 秒读运行中的交互会话（`~/.claude/sessions/*.json` 的 pid 文件 + 记录文件尾部），1 小时缓存剩 10 分钟时发一次系统通知；
- 菜单栏：多一段 Warm Caches 和标题上的 `⏳N`；
- 点击：会话在 herdr 里就用 `herdr agent focus` 切过去，不在就打开会话表选中它。

- 失效的提醒自动撤回（2026-12-09，`kb/sessions/2026-12-09-stale-notif-dev.md`）：缓存过期或会话又发过请求就撤，进程退出不算（在有效期内 resume 仍能命中）；判定只在 core `policy.rs::Told::outdated`，tag 末尾带 `expires_ms`；启动时清掉上次留下的；标题写过期时刻和剩余分钟。随 v1.4.1 发布，尚未实机验收。

实机验收大部分通过。没通过的两项（终端带不到前台、点合并通知后菜单秒关）在 `6dcfb49` 修了，用户决定不复验，以收尾处理；点通知跳到 herdr 会话、ET 远端客户端也没在实机上做过。用户使用中报问题时，先查这几处。通知要 bundle，开发时用 `make dev-bundle`；实机清单在 `tmp/2026-11-23-cache-expiry-reminder/p1-manual-checklist.md`（会弹窗、会切换 herdr pane，要等用户空闲时一起做）。第 2 期保温（`keep-warm.md`）未开始，计划是第 1 期用过一段时间再做。

每周周报（`kb/plans/2026-12-04-weekly-report.md`）已完成（2026-12-07，`kb/sessions/2026-12-07-wr-*.md`）：core `report/` 只读三份用量账本和索引，算出 8 页的 `WeeklyReport`（JSON，`schema_version: 1`），注入单文件 HTML 模板（设计稿 version A），打开时不联网；入口是 `asm report`、Usage 工具栏的 `Weekly Report` 菜单、菜单栏项和默认开启的周五 17:30 提醒。金额是 `null` 时区分「隐藏」（`hide_cost`）和「估不了价」；脱敏版另存为 `weekly-<周>-redacted.html`。随 v1.4.0 发布（2026-12-07）。周五提醒整条链路没在实机上验证过，见 `kb/known-issues.md`。

v1.4.1（2026-12-21）补上 GPT-6.3 Astra 的 OpenAI Standard 价格和 Cost 换算选项，索引版本升至 30，首次重建后历史会话也有估价。同期发布缓存提醒自动撤回和 `asm git` 会话关联与存档。

动态价格（`kb/plans/2026-12-21-dynamic-pricing.md`）已接入 app 和 CLI，开发版实机验收通过，待发版。扫描后发现新的无价模型或检查满 24 小时，app 默认下载公开目录，`config.json` 的 `price_updates: false` 或 `ASM_NO_PRICE_UPDATE` 关闭自动下载。手动用应用菜单 Update Model Prices 或 `asm prices --update`。取价后只重算受影响的会话，Cost 页列出目录来源和日期。索引版本 31。

M0–M4 和 1.0 至 1.4.1 的发布已完成；本机用的是 `/Applications` 里的正式版，每个功能验收后按 `kb/docs/release.md` 发版。下一个里程碑是 M5（主要剩实时监听、subagent 查看、设置页；打包和图标已随 1.0 做完），定义在 `kb/plans/2026-09-08-agent-session-manager-prd.md` §3（开发任务的总入口，需求 R1–R13 也在里面；§2 架构未随实现更新）。各功能的实现状态在 `kb/docs/product-prd.md` §2，未解决的问题在 `kb/known-issues.md`。

用量统计（`kb/plans/2026-11-16-usage-stats/`，四期）已完成（2026-11-17）：用量账本（含状态栏 Today、4:00 分日、自动扫描，真实账本已从索引备份导入）、常驻菜单栏、Usage 视图、从 Usage 下钻回会话表。

asm skill 与 CLI（`kb/plans/2026-11-15-asm-skill-and-cli/`）的 P1 找会话已完成（2026-11-17）：面向 agent 的 `search` / `session` / `projects`、`transcript` 按范围读、`skills/asm/`，真实数据与 skill 端到端验收都已通过。P2 缓存检查已完成（2026-11-18）：缓存重建与主线调用在建索引时算好存表，`asm cache` 给出一段时间或一个会话的命中率、重建次数与原因、花费，skill 的 `references/cache-health.md` 教 agent 按原因给建议；60 天真实数据 842 次重建逐条一致、新会话端到端通过，记录在 `kb/sessions/2026-11-17-asm-p2-accept.md`。P3（可插拔文本索引）、P4（随 app 发布）未排期。

缓存失效判定（`kb/plans/2026-11-16-cache-break-accuracy.md`）已完成（2026-11-17）：用量按 `iterations` 计费、按祖先调用比较、请求记录给出原因、分段时长，60 天真实数据与参考脚本逐条一致，记录在 `tmp/2026-11-16-cache-break-accuracy/`。

## 结构

- `crates/core`（`agent-session-core`，无 gpui 依赖）：JSONL 解析（`claude/`）、Codex 本机数据（`codex/`：根与库目录、只读连接、状态库、`history.jsonl` / `session_index.jsonl`、rollout 首行与定位、Codex 持久库 `ledger.rs`（v2 起存逐响应用量、归属与小时汇总，`ledger_usage.sql`）、rollout 用量入账与缓存诊断 `usage.rs` / `cache.rs`、模型窗口目录 `model_catalog.rs`、历史库的对话读取 `history.rs` / `items.rs` / `conversation.rs`、收藏快照 `snapshot.rs`）、增量 SQLite 索引（`index/`；Codex 行在 `index/codex.rs`，Codex 对话的消息行在 `index/codex_history.rs`，Codex 调用与会话汇总在 `index/codex_usage.rs`；缓存结果解析时由 `claude/cache_events.rs` 投影重放，`index/cache.rs` 写表，`index/cache_query.rs` 供 `asm cache` 查询）、FTS5 / 正则搜索与 `asm search` 的会话级搜索（`search/`：TERM 在 `query.rs`，索引路径 `sessions.rs`，扫描路径 `scan.rs` + 字节预过滤 `prefilter.rs`，Codex 线程的正则 `codex.rs`）、app 和 CLI 共用的会话事实（`session.rs`：恢复命令、会话种类、改过的文件）、费用（`pricing.rs` 价格簿、`prices/` 目录更新与存储、`cost.rs` 换算、`index/db.rs` 按模型重算）、收藏、用量账本（`ledger.rs`，索引同目录的 `usage-ledger.sqlite`，app 和 `asm` 的索引共用一份）、用量日与内存里的用量聚合（`usage.rs`）、`asm` CLI（`bin/asm/`：面向 agent 的 `search.rs` / `session.rs` / `projects.rs` / `cache.rs` 及共用的 `agent.rs`，与 Python 脚本比对的旧命令在 `old.rs`；`asm transcript` 的参数处理在 `bin/support/transcript.rs`）、每周周报（`report/`：只读账本和索引聚合、脱敏、HTML 渲染与内置 `template.html`；`build.rs` 内嵌字体）
- `skills/asm/`：英文的 asm skill，教 agent 用 CLI 找会话、检查缓存。`SKILL.md` 是总说明，`references/cli.md` 是 CLI 的规范（先改规范再实现，`bin/asm/spec.rs` 的测试要求每个命令和参数在里面都有），`references/finding-sessions.md` 是找会话的方法，`references/cache-health.md` 是读 `asm cache` 输出、按重建原因对照官方文档给建议的方法。仓库里的 `.claude/skills/asm`（Claude Code）和 `.agents/skills/asm`（Codex）都链接到它；`README.md` 有一节 CLI，改命令时要同步
- `asm git`（`bin/asm/git.rs`、core `session_env.rs`、`archive.rs`）：装在全局 Git 配置里的 hook，给 agent 的提交加 `Agent-Session` trailer，并把会话的精简全文存到索引旁的 `transcripts/<来源>/`。hook 在用户所有仓库的每次提交里跑：任何失败都不能拦住提交，也不能打开索引或等锁。`asm transcript <完整 ID>` 先读存档，原记录变了先刷新；trailer 的写法已经留在各仓库的历史里，改动要兼容旧的。规范在 `skills/asm/references/cli.md`「asm git」
- `crates/app`（`agent-session-manager`）：gpui-kit 界面，保持薄（`usage_drawer.rs` 是 Usage 右侧抽屉的状态与入口，`weekly.rs` 是周报的菜单、提醒判定与结果反馈）。界面向五条后台线程发请求，线程回事件：
  - `asm-store`（`store.rs`）独占 `Db`，启动先装价格、重算再读索引出表，随后流式增量扫描
  - `asm-prices`（`prices.rs`）只取目录并读写价格文件，交给 store 安装。测试默认不起线程，autoplay 不自动取价
  - `asm-search`（`search.rs`）自带只读连接：文本模式走 FTS，正则模式流式扫描 transcript
  - `asm-reader`（也在 `store.rs`）不碰索引：详情的 Conversation 直接读记录文件（core `claude/conversation.rs::read_conversation`），在本线程用 app `conversation.rs` 转成卡片和行表，按 `seq` 取代旧请求；搜索词变了才重读
  - `asm-live`（`live.rs`，core `live/`）不碰索引，只读 pid 文件和记录文件尾部，算出快过期的缓存交给 `live_ui.rs`（通知、菜单行、跳转）。测试里的应用默认不起它，也不执行 herdr；`ASM_HERDR` 指定 herdr 路径，`ASM_LIVE_CLOCK_OFFSET_MS` 拨快它的时钟，验收用

各功能要先知道的事（对应文档在文末 Documentation）：

- 详情面板：`detail.rs` 用 GPUI 的 `list` + `ListState` 按行表渲染回合卡（`turn_cards.rs`），一行是卡片的一段；Usage 抽屉复用这个渲染，抽屉有自己的 `DetailState`。跟会话表选中绑定的逻辑（`select_row`、`sync_projection`、命中导航、`detail_timing`）直接用 `self.detail` / `self.selected`，只有渲染和它们的监听器走 `shown_*` 访问器
- 对话文字选择：`turn_cards.rs::ConversationText` 把现有的 `StyledText` 布局接入 GPUI 的窗口级选区，保留搜索高亮与行内代码。选中对话文字时 `⌘C` 复制选区，表格上没有选区时复制 session ID
- 用量账本：用量一旦被读到就永久留在账本里，删记录文件、重建索引、索引损坏都不影响；会话表的费用仍来自索引。store 线程在第一次 `Loaded` 之后发账本的全部用量（`StoreEvent::Usage { full: true }`），之后每次扫描只发写过的 session；`AppRoot` 在主线程算状态栏的 Today（`roll_day` / `refresh_today`）。用量日从本地 4:00 开始，全应用（时间预设、Today）只用 core `usage.rs` 的 `usage_day` / `day_start_ms`
- 自动扫描：应用开着时窗口激活和每 10 分钟（Usage 视图开着时 60 秒）各触发一次安静的增量扫描（30 秒节流）。安静的扫描不发进度，写过的行等事务提交后才发，遇到索引或账本被锁只发 `ScanSkipped`；菜单发起的扫描照旧流式更新
- 常驻菜单栏（`resident.rs`，NSStatusItem + NSMenu）：关窗（`⌘W`、红色按钮）只隐藏窗口并切到 Accessory，Dock 图标消失，应用留在菜单栏；第一次关窗弹说明框（`state.json` 的 `resident_notice_shown`）。`⌘Q` 或菜单 Quit 才退出，Open Sessions / Open Usage、Finder 重开把窗口带回前台。macOS 26 上用户把状态项拖出菜单栏，系统会关掉「系统设置 › 菜单栏 › 允许在菜单栏中显示」里的本应用，之后启动也不显示
- Usage 视图：`usage_view.rs`（`UsageSnapshot::build` 在主线程按范围、过滤、用量日现算，`render` 只取预格式化内容）、`usage_chart.rs`（自定义 `Plot`，绘制、悬停、点击共用 `slot_at`）。`⌃1` / `⌃2`、View 菜单、状态栏 Today 切换视图；Usage 下不重跑搜索，切回 Sessions 时按 `search_stale` 重搜。Project / Kind / Model 过滤两个视图共用，Model 存 `pricing::normalize` 之后的名字（Usage 按调用比，Sessions 按 session 的主模型比）
- 下钻与抽屉：在 Usage 里点 session 在右侧抽屉里打开（`usage_drawer.rs`，和会话表详情面板同一个组件，渲染按视图取面板：`shown_session` / `shown_detail`；Usage 里的内容区宽度是否堆叠按抽屉让出后的宽度算），点抽屉标题才回会话表并选中（`drilldown.rs` 的 `reveal_session`），被过滤挡住时只放宽挡住它的那几项（`Filter::relaxed_for`）；读取线程分 `ReadLane::Table` / `Usage` 两条通道，各自取代旧请求，互不影响；项目行或 Sessions 卡的 `↗` 加 Active 过滤，即这段时间有调用的 session。这个集合放在表格 delegate 上，不进 `state.json`；Active 下 Model 按调用比（`active_ids_for`）。跳转时搜索结果还没确定、或有待重跑的搜索（`search_stale`），就清空搜索（`keeps_search`）。Usage 里的行内按钮要 `stop_propagation`。通知在窗口右下角
- 会话操作（复制 resume 命令 / ID、Finder、导出 TXT、收藏等）都在 `actions.rs`，可用性由纯函数按行的事实算出；标题行按钮、右键菜单、`⌘C` / `⇧⌘C` 派发同一组 action
- History 行读 `history.jsonl` 显示 prompt 卡片，不参与搜索（与 Python 脚本一致）
- 费用由 core 按 `message.usage` × `pricing.rs` 价格表自算，按 `message.id` 去重，subagent 计入父 session；Claude Code 记录的 `cost-state` 只作对照
- 成本分析：主模型是花费最高的模型。Cost tab 和 `asm cost --model … --as …` 把主模型的 token 按另一个模型重新计价，其他模型原价。计价在 core `pricing.rs::price_tokens` / `cost.rs::compare`，app 用 `SessionRow.model_usage` 现算，不走后台请求
- Context 窗口优先读 Claude 数据目录的 `cache/model-catalog/`，缺失时回退内置表；启动与扫描后重读，窗口变了刷新整表，不用重建索引
- 缓存失效：读 Conversation 时由 core `claude/cache.rs::CacheTracker` 按接续的祖先调用比较，少读缓存 ≥ 10k token 记重建；请求记录提供原因和开始时间，缓存时长按丢失段计算，缺请求记录且其他原因不成立时退回不明。索引扫描时用同一个 `CacheTracker` 把结果存表（见 core 编码规则），`asm cache` 只查表、不读记录文件
- Sessions 工具栏的 `Favorites only` 独立于 Kind。两个视图共用 Kind 选择，`Select all` 只勾选当前菜单列出的类别。收藏的快照存到索引旁的 `favorites/claude/`、`favorites/codex/<thread-id>/`（带版本的自包含包，staging 后原子发布）；取消收藏是移到废纸篓
- 导出 TXT：`asm transcript` 和界面共用 `transcript::read_transcript`（Codex 行走 `codex::conversation::read_transcript`，同一格式），输出是 XML 风格标签分隔的精简文本，不要求是标准 XML。CLI 的阅读选项（`--outline` / `--turns` / `--grep`）在 `transcript/reading.rs`，显示 `asm search` 搜的全部 item，不带选项时输出与完整导出逐字相同
- 发布：打 `v*` tag 触发 GitHub Actions（构建、签名、公证、本仓库 Release、`reorx/homebrew-tap` 的 cask）。应用内更新用 Sparkle 2，`updater.rs` 运行时加载 bundle 里的 framework，debug 二进制没有更新器

## 开发命令

`make help` 列出全部命令。要点：

- `make dev`：编译并启动 app（`run` 先按开发二进制的完整路径停掉旧的开发实例，不碰 `/Applications` 里的安装版）。开发版用独立数据目录 `~/Library/Application Support/dev.reorx.AgentSessionManager.dev/`（`make dev` / `run` / `asm` 和五个读真实索引的截图命令的默认；第一次从安装版目录复制三份账本当种子），安装版独占 `…/dev.reorx.AgentSessionManager/`，自己设了 `ASM_DB` 的以自己的为准；直接跑二进制要自己设 `ASM_DB`（`scripts/dev/env.sh`）。手动起的 app 验证后必须 kill，只杀开发二进制：`scripts/dev/kill-dev-app.sh "$(make bin)"`，用 `pgrep -fl "$(make bin)"` 检查；不能 `pkill -f agent-session-manager`（会连安装版一起杀）。关窗不会退出（常驻菜单栏），用菜单 Quit 或上面的脚本
- `make release VERSION=x.y.z NOTES=notes.md [DRY_RUN=1]`：发版并装到本机（打 tag、CI、核对 Release 与 cask、brew 安装、装 `asm`），流程、版本号、notes、失败处理见 `kb/docs/release.md` 开头；`make release-bin` 是原来的 app release 二进制构建，`make test-dev` 是开发数据目录和杀进程范围的行为测试
- 测试：`cargo test -p agent-session-core`、`cargo test -p agent-session-manager`（纯逻辑，加上无界面窗口里的键盘测试）、`make test` 全跑
- `make asm ARGS="…"` 跑 `asm` CLI，导出精简 TXT 用 `make asm ARGS="transcript SESSION_ID -o session.txt"`；子命令和参数看 `--help`。`make install-cli` 把 release `asm` 复制到 `~/.local/bin/asm`：是副本不是链接（开发中的构建会提升 `SCHEMA_VERSION`，链接会让全局 `asm` 悄悄变成开发版），代码更新后要重跑。改价格表或用量解析后跑一次 `asm cost --compare`（自算费用与 `cost-state` 的偏差）
- 周报：`make fonts` 按固定版本和 sha256 下载内嵌字体到 `assets/fonts/vendor/`（gitignore，字体不进 git；缺字体时开发构建回退系统字体，发版构建失败）。改 `report/template.html` 后跑 `scripts/report-template/fuzz.sh`（浏览器里的固定种子属性测试）；`asm report --template <PATH>` 用外部模板预览。模板里的标题、项目名、模型名是不可信文本，只用 `textContent`
- `make parity`：在真实 `~/.claude` 上把 `asm` 的 `list`、`session-old`、`search-old` 与 Python 脚本（`~/Code/scripts/claude_session_search.py`，本项目的行为基准）逐字比对；改解析器、清理逻辑、`regex.rs` 或输出格式后必须跑。两边的列表顺序一致（开始时间降序，并列时按更新时间降序、再按 id），改排序要两边一起改（脚本的测试在它旁边的 `tests/test_claude_session_search.py`）。比对期间有 session 正在写入时 search 组偶尔失败，重跑即过
- 缓存判定的参考实现：`scripts/cache-breaks/expected_breaks.py`（独立的 Python 实现，19 个行为测试在同目录）。改 `CacheTracker` 的判定或投影后，用它在真实数据上生成 TSV，与 ignored 测试 `real_transcripts_cache_breaks` 的输出逐字节比对；判定规则本身要改时两边一起改。命令在脚本 docstring，`--out` 必填，指到 `tmp/`
- 截图：`make screenshot`、`screenshot-search`、`screenshot-detail`、`screenshot-cost` 由 app 的 autoplay 自己走流程。设了 autoplay 变量的启动都在后台（不激活、不拿键盘，窗口浮在最上层，`launch.rs`），跑之前不用等用户空闲；`screenshot-clicks`、`screenshot-resident` 和收藏导览里的确认框要真前台，照旧先确认空闲。`screenshot-clicks` 用 cliclick 真点击，坐标写在 `scripts/screenshot-clicks.sh`，改布局后要校对。都跑在真实索引上，输出到 `tmp/<date>-screenshots/`（`SHOT_DIR=` 可改）。各脚本截哪些图、怎么用 `ASM_AUTOPLAY_*` 指定 session 和查询，见 `kb/docs/gpui-kit-guide.md`「脚本化交互与截图」。`make screenshot-usage`（状态栏 Today、文件驱动的扫描 / 重建）例外：必须设 `ASM_DB`、`ASM_CLAUDE_DIR` 指向副本。`make screenshot-usage-view`（Usage 视图导览，19 张：范围、按小时 / 按天、悬停、点进某天、窄窗口、空状态、项目下钻、Usage 抽屉、抽屉标题回会话表、会话表窄窗口）要设 `ASM_DB`，账本放在它旁边。`make screenshot-resident`（菜单栏常驻：关窗、重开、菜单；`RESIDENT_CLICK=1` 改用真点击）和它的行为测试 `make test-screenshot-resident`：验收以退出码为准，不看日志里的 passed。记录目录里有 pid 文件时它拒绝运行，因为菜单多出 Warm Caches 行，点击坐标会错
- `make dev-bundle`：把开发二进制包成 `tmp/dev-bundle/Agent Session Manager Dev.app`，有自己的 bundle id（`…agent-session-manager.dev`）、没有 Sparkle、ad-hoc 签名，`LSEnvironment` 指向开发数据目录。系统通知只有 bundle 才能发。要用 `open` 启动它：直接跑包里的二进制、又没设 `ASM_DB` 时，它会拒绝启动
- 量耗时：搜索用 `ASM_BENCH_DB=<索引副本> cargo test -p agent-session-manager real_index_timings -- --ignored --nocapture`（`ASM_BENCH_QUERIES`、`ASM_BENCH_REGEX` 可换查询）；详情打开速度看 app 日志的 `detail:` 行（read / build / first frame），量的时候要停在 Conversation tab，停在 Metadata 上首帧要等切回来才打点。不要用截图脚本日志里的耗时，刚唤醒屏幕后的数字可以偏高 4–8 倍
- 构建产物在 `~/Library/Caches/cargo-target`（全局 cargo 配置），不在 `./target`；`make bin` 打印二进制路径。首次构建约 1.5 分钟，增量约 2 秒。在导出的源码树里跑 cargo 要设自己的 `CARGO_TARGET_DIR`：几棵树共用这个目录时产物会互相覆盖，主 checkout 的测试和 `make install-cli` 可能用上别的源码
- 环境变量：`ASM_NO_PRICE_UPDATE`（禁用价格自动更新）、`ASM_PRICES_URL`（pi.dev 提供方地址前缀）、`ASM_PRICES_BACKUP_URL`（models.dev 完整地址，两个地址都支持 `file://`）、`ASM_CLAUDE_DIR`（默认 `$CLAUDE_CONFIG_DIR` 或 `~/.claude`）、`ASM_CODEX_DIR`（app 和 `asm` 都读，默认 `$CODEX_HOME` 或 `~/.codex`，只开只读连接；换了根，索引按 `RootsChanged` 处理。Codex 持久库 `usage-ledger-codex.sqlite` 在索引同目录）、`ASM_DB`（程序本身的默认是 `~/Library/Application Support/dev.reorx.AgentSessionManager/index-multi.sqlite`，那是安装版的数据；`make` 起的开发版改用 `…AgentSessionManager.dev/` 下的同名文件；`asm` 没设时用同目录的 `index-cli-multi.sqlite`，开发期和 app 的索引分开，免得两边 schema 版本不同来回整库重建，随 app 发布时再合并。1.0 及更早的开发版用 `index.sqlite` / `index-cli.sqlite`，新索引第一次建时把同类旧索引里账本还没有的用量补进账本一次，成功后删掉旧索引（含 `-wal`、`-shm`、`-journal`）；失败会在下次打开时重试，旧文件保留，读不了的旧文件也保留）、`ASM_STATE`（仅 app，默认为索引同目录的 `state.json`）、`ASM_FAVORITES_DIR`（覆盖共享配置中的收藏目录）、`ASM_TRASH_DIR`（取消收藏改用此目录，测试必设）、`ASM_USAGE_AUTOPLAY`（gate 目录，用文件驱动扫描 / 重建，见 gpui-kit-guide）、`ASM_USAGE_VIEW_AUTOPLAY`（Usage 视图导览）、`ASM_RESIDENT_AUTOPLAY`（菜单栏常驻流程）、`ASM_NO_WEEKLY_REMINDER`（不发周五周报提醒；任一 autoplay 变量也同样关掉它，测试里默认关）。验收时把 `ASM_DB` / `ASM_STATE` 指到 `tmp/`，可反复测冷启动而不动真实索引；账本跟着 `ASM_DB` 在同一目录，所以也不会动真实账本
- Rust 由 mise 管理（版本锁在 `mise.toml`）；新机器先 `make setup`（含 Metal Toolchain）
- 发布：`make release-local` 在本地走完整条链（产物在 `dist/release/`，不上传），`make test-release` 是发布脚本的行为测试。名字、最低系统、Sparkle 公钥集中在 `scripts/release/config.sh`。Sparkle 私钥（`~/Sync/apple-developer/sparkle/agent-session-manager_ed25519.key`）永远不要重新生成
- `make icon`：把 `assets/icon/` 的两张 SVG 渲染成 `AppIcon.icns`；改了 SVG 要重跑，并提交生成的 `.icns`

## 验收流程

1. 熄屏时截图是黑的：截图脚本自带 `wake-screen`，手动截图前先跑一次
2. 截图必须用 `Read` 打开看过再下结论，不要只看文件大小
3. **不要用 System Events / osascript / cliclick 发按键，也不要动剪贴板**。cliclick 点击前用 `scripts/winid.swift --at` 确认点击处最上层窗口属于本应用（点菜单栏坐标还要确认前台 pid），每次点击前都重新确认；要把应用拉到前台时先确认用户空闲（`HIDIdleTime` ≥ 25 秒），在控件上停 ≥ 0.8 秒再点。agent-desktop 只看得到主菜单栏和少数窗口元素，Usage 视图和状态项都看不到（gpui-kit-guide「agent-desktop 能做什么」）。：全局按键只进最前台的 app，会打进用户正在用的窗口，GPUI 也收不到 cliclick 的按键。交互用环境变量驱动的 autoplay（app 每步稳定后打日志标记，脚本等到标记再按窗口 ID 截图）；cliclick 鼠标点击只用于无法程序化打开的弹出层
4. 通过后把截图归档到 `tmp/<date>-<task>/`（已 gitignore）并在报告里给出路径
5. 里程碑完成后更新本文件的「当前状态」和 `kb/docs/product-prd.md` 的状态表，然后 commit
6. 验收通过并提交后，按 `kb/docs/release.md` 开头的标准流程发版（`make release`）并装到本机

## core crate 编码规则

改 core 前读 `kb/notes/2026-09-17-m1-core-crate.md`（M1 笔记：模块划分、下列规则的原因、Python 比对方法）。

- 对外类型在 `model.rs`（`SessionSummary` = `sessions` 表一行，`MessageRow` = `messages` 表一行）；UI 层只消费这些类型，不自己解析 JSONL
- 解析器先写行为测试：fixture 在 `crates/core/tests/fixtures/`，由该目录的 `gen_fixtures.py` 生成（`uv run` 重跑并提交结果）；新记录类型先加进生成脚本再改 `parse.rs`
- 改 `parse.rs::classify`（字节预过滤）前，按 M1 笔记的方法在真实数据上全量验证
- `&RawValue` 不能放在 `#[serde(tag)]` / `untagged` / `flatten` 之下；记录和 block 都用「大结构体 + Option 字段 + match type」。新增未公开格式的缓存辅助字段用 `transcript.rs::cache_field` 做字段级降级：类型不符视为未知，不能让整条合法 JSON 记录失败、丢掉正文和工具
- 哪些记录被跳过、哪些 user 记录开回合，只由 `transcript.rs` 的 `RecordFilter` + `opens_turn` 决定，详情面板、导出、索引的解析器和扫描搜索共用，所以 `messages` 里 `kind = 'prompt'` 的行数就是回合数。回合规则的例外只写在 `transcript::is_human_input`（计划交接看 `planContent`，本地命令输出看开头标签），改它要提升 `SCHEMA_VERSION`。索引给每条有自己输入（`has_own_input`）的 user 记录写一行，追加扫描靠这些行的 uuid 接上过滤器；一条 assistant 记录可能写成 thinking 和 reply 两行
- 改 `schema.sql` 必须同步 `db.rs` 的 `SESSION_COLUMNS` 和 `row_to_session` 的列序。索引没有迁移：打开时版本号不符，或磁盘上的 schema 与本版本建出的不一致，都会整库重建。schema 的变化会被自动发现；schema 看不出的变化要提升 `SCHEMA_VERSION`，包括改 `pricing.rs` 的内置价、查价规则或解析结果。目录文件里的单价变动只走 `Db::reprice`，账本不动
- 只有 `asm` 的 main 线程和 app 的 store 线程能调用 `pricing::install`。库单元测试显式传 `Overlay`，全局安装路径放在独立集成测试二进制里
- 用量按 API 响应一行存在 `api_usage`（主键 `session_id, agent, msg_id`，subagent 文件的 `agent` 为文件名 stem）。`sessions` 上的费用 / token 列由 `refresh_session_usage` 和价格重算共用的 `summarize_usage` 从这张表汇总写入，`upsert_session` 不写它们。同一次响应会被增量扫描切成两半，所以去重只能靠这张表，不能在 `SessionDelta` 里累加
- `session_model_usage`（用量按模型 × fast × prompt 是否超过 `LONG_PROMPT` 分组）也只由 `summarize_usage` 重写，`SessionSummary::set_usage` 在内存里按同样规则分组（有测试断言两者一致）。启动时直接读这张表，不要改回读 session 时对 `api_usage` 现做 GROUP BY（冷缓存多 350ms）
- 缓存检查只存结果（schema 9）：`cache_calls` 每次主线调用一行（首条缓存输入，与 `api_usage` 取的末条计费快照不同），`cache_breaks` 每次重建一行，不存逐条事件。扫描时主记录有变化，就把这个文件的完整行从头整份重读、重算这个会话，在写事务里整体替换两张表；只有 subagent 变化时不重算。原因：存事件表时索引 704 MB、冷建更慢，只存结果是 308 MB（`kb/sessions/2026-11-17-asm-p2-store.md`）。全量与任意断点增量的结果必须一致（有测试）；改 `CacheTracker` 的判定或投影要提升 `SCHEMA_VERSION`
- 一个 `Db` 只在一个线程用；rayon 只用于解析，写库在调用线程的单个事务里
- 用量账本（`ledger.rs`、`ledger.sql`）只增不删，有自己的版本号和迁移，不能套用索引「版本不符就删库重建」的做法。`Db` 另开一个连接写账本：`Db::transaction` 先提交账本再提交索引，事务外的用量写入也先开内部事务；索引重建前 `build_schema` 先 `salvage_into_ledger`。账本的错误保留 SQLite 错误链（`is_busy` 认得出锁）但带 `LedgerFailure` 来源标记，不能被 `open_with` 当成索引损坏去删索引。账本存 token 不存费用，改价格不用动账本。改用量解析要提升 `SCHEMA_VERSION`，重建后按响应主键覆盖账本 token 并重算小时汇总；记录文件已删的响应保留旧值
- `SessionDelta::apply` 必须保持「全量解析 == 多次增量解析」（有测试断言）；新字段要归类为 first（只设一次）、last（覆盖）、count（累加）或 max（取较大值，如 `context_peak`）

## GPUI / gpui-kit 编码规则

改界面代码前先读 `kb/docs/gpui-kit-guide.md`。不读也不能违反的：

- 只依赖 `gpui-kit = "=0.6.1"`（`[dev-dependencies]` 里同一版本加开 `test-support`），**不要**再声明 `gpui` 或 `gpui-pre`，否则两份 GPUI 类型不匹配
- **API 以本地源码为准**，在线文档和 docs.rs 都有偏差。查签名直接 grep `~/.cargo/registry/src/index.crates.io-*/{gpui-component-0.6.1,gpui-base-0.6.1,gpui-pre-0.3.5}/src`
- 数据只经 `store.rs` 进出（UI 发 `StoreRequest`，后台线程回 `StoreEvent`）；`SessionRow::from_summary` 是 core 类型到界面行的唯一转换点
- 搜索只经 `search.rs` 进出：每次搜索取代上一次，`on_search_events` 丢弃旧 `seq` 的事件；搜索对象是通过当前过滤条件的 session，所以过滤变化或整表 reload 后要重搜
- 只有 SQLite 查询和文件扫描走后台，过滤 / 排序在主线程做；`render_td` 只取预格式化的字符串，不做计算
- 色值集中在 `style.rs`，不要在别处写 hex
- `Task` drop 即取消：`cx.spawn` 的结果要 `.detach()` 或存进字段；`this.update(cx, ..)` 返回 Result，用 `.ok()` 不要 unwrap
- 测试模块里要写 `use core::prelude::v1::test;`，否则 `use gpui_kit::*` 带进的 `test` 宏会让 `#[test]` 展开递归超限
- 表格的 `TableEvent::SelectRow` 是延后送达的通知：`on_table_event` 只处理与 `selected_row()` 一致的那个。照做旧事件会让两次选中互相触发、主线程空转（原因见 `kb/docs/app-architecture.md`「选中」）
- 焦点必须始终在应用的某个元素上：没有焦点时快捷键和菜单动作到不了 `AppRoot`。启动时焦点给表格；新增弹出层，关闭后把焦点还给当前视图（`focus_view`），不要固定还给表格：Usage 视图下表格没有渲染，等于没有焦点
- 不要在 GPUI 的 `update`（action、事件处理）里同步调 `NSWindow performClose:`（AppKit 同步回调 `windowShouldClose:`，借用冲突让进程 abort）或打开 NSMenu（嵌套 run loop）：`⌘W` 走自己的 `CloseWindow` action，打开菜单经 `performSelector:withObject:afterDelay:0` 推迟（gpui-kit-guide）
- 改快捷键、焦点或搜索框的按键处理，先在 `keyboard_tests.rs` 写行为测试（整个应用跑在无界面窗口里，按键走 GPUI 的分发）
- 程序化 `InputState::set_value` 不发 `InputEvent::Change`，之后要自己触发后续逻辑（如 `AppRoot::set_query` 直接调 `run_search`）
- 扫描引起的刷新不把表格滚回选中的行（`relocate_selection(false)`）；搜索模式下扫描后的重搜走 `refresh_search`（结果攒齐后一次替换），不走 `run_search`。新加的刷新入口照这个走

## 关键决策

- UI 走 gpui-kit 精确锁版（提交 Cargo.lock）：官方 `gpui` 在 crates.io 停更，Zed 的 `ui` / `theme` crate 是 GPL 且未发布，只读源码不依赖。理由见 `kb/docs/gpui-framework-research.md` §1
- 数据层：SQLite（rusqlite bundled，WAL，单写线程）+ FTS5 trigram，只索引 user / assistant 文本；正则模式用 memmap2 + memchr + `regex` 扫原始文件，在 JSON 解码后的文本上匹配
- SDK 与后台 session 不隐藏，用 Kind 列徽章区分
- bundle id 是 `com.reorx.agent-session-manager`；数据目录保持 `dev.reorx.AgentSessionManager`，不迁移
- 发布只出 Apple Silicon（arm64），macOS 14 起；正式发版只打 tag，版本号只来自 git tag，构建号是 CI run number
- 画稿用 Artifact（HTML 页面），以当前界面的截图和 `style.rs` 的色值为基准；不再使用 Claude Design，2026-09-16 的旧设计稿不再是依据

## Documentation

`kb/docs/`（描述现状）：

- `kb/docs/app-architecture.md` — 线程划分、冷 / 热启动的事件顺序、扫描后整表重读的原因、搜索何时重跑、键盘焦点、选中与视图状态保存的规则；改 `store.rs`、`search.rs`、`main.rs` 的事件处理或 `settings.rs` 前读，加线程或加事件后要更新它
- `kb/docs/gpui-kit-guide.md` — 表格、主题、菜单、搜索框与键盘、命中高亮、长列表的做法，已核实的 API，键盘测试的写法，截图脚本；改界面代码前读
- `kb/docs/claude-session-data-format.md` — `~/.claude` 数据源与 JSONL 记录类型实测、用量与费用的字段；改解析器、派生字段、history 回退逻辑前读
- `kb/docs/agy-session-data-format.md` — Antigravity CLI（`agy`）各载体在本应用里读什么、怎么读、读不到时怎样，建行规则、恢复命令、agy 持久库；改 `agy/` 或 `index/agy.rs` 前读
- `kb/docs/codex-session-data-format.md` — Codex 各载体（状态库、历史库、rollout、`history.jsonl`、`session_index.jsonl`）在本应用里读什么、怎么读、读不到时怎样，建行规则、增量与降级、Codex 持久库；改 `codex/` 或 `index/codex.rs` 前读
- `kb/docs/data-layer-design.md` — 开工前的设计稿：存储选型论证、DDL、增量索引；类型草案与线程方案已与实现不符（顶部有说明）。改 schema、索引器、增量更新、搜索前读
- `kb/docs/release.md` — CI 流程、`.app` 的组成、签名与公证、Sparkle 与密钥、Homebrew cask、本地出包、发布后验收、失败处理；发版、改打包或更新逻辑前读
- `kb/docs/product-prd.md` — 产品视角的功能描述与实现状态表；核对功能状态或向他人介绍应用时读
- `kb/docs/gpui-framework-research.md` — 开工前的调研：GPUI 心智模型、组件目录、选型理由；用到还没用过的组件或重新评估依赖时读

`kb/refs/` — 官方文档副本（2026-11-12）：Claude API 价格与缓存倍率、prompt caching、compaction、Claude Code 的 prompt caching；改 `pricing.rs`、用量解析或缓存失效判定前读，与线上页面不一致时以线上为准

plans / notes / sessions（当时的方案、实测与取舍），改到对应部分前读：

- `kb/notes/2026-09-21-m2-real-data.md` — store 线程与事件流、流式扫描时序；改 `store.rs` / `main.rs` 数据流前读
- `kb/notes/2026-09-21-m3-search.md` — 搜索的取代机制、两段式 FTS 的原因、`Matcher`、Matches 列；改 `search.rs`、`fts.rs`、`regex.rs::scan_sessions` 或搜索界面前读
- `kb/plans/2026-10-26-m4-detail-panel.md` — 详情面板总 plan：回合、AUTO、步骤、命中位置等概念，决策 D1–D12；改详情面板前先读它，再读 `kb/plans/2026-10-26-m4a-turn-cards-spec.md`（回合卡、行模型、命中跳转、读取线程）或 `kb/plans/2026-10-26-m4b-actions-and-extras-spec.md`（操作入口、导出、History、`[` / `]`、代码块）
- `kb/sessions/2026-10-27-asm-m4a-accept.md`、`kb/sessions/2026-10-27-asm-m4b-accept.md` — M4 验收证据、打开速度实测、与 spec 的差异；resume 命令的依据在 `kb/sessions/2026-10-27-asm-m4b-resume.md`
- `kb/plans/2026-10-23-cost-context-columns.md` — 费用口径的实测依据、价格表、自定义时间范围；改费用口径、价格表或时间过滤前读
- `kb/plans/2026-11-10-cost-analysis.md` — 主模型定义、换模型计价口径、分组用量存表的原因；改 Cost tab、Model 过滤或 `asm cost --as` 前读
- `kb/plans/2026-11-03-context-window-from-catalog.md` — 模型目录格式、合并优先级、刷新；改模型目录读取或窗口来源前读
- `kb/plans/2026-11-12-columns-and-cache-breaks.md` — 列开关、命中率、缓存失效的判定与原因；改表格列、`claude/cache.rs` 或回合卡说明行前读
- `kb/plans/2026-11-16-usage-stats/` — 用量统计四期（账本、常驻菜单栏、Usage 视图、下钻）：各期共用的口径（4:00 分日、按调用时间归日、In 的定义、账本只增不删）在 `index.md`，各期一份 spec；改账本、`usage.rs`、自动扫描、状态栏 Today、会话表的时间预设、常驻菜单栏（`resident.rs`）或 Usage 视图前读。各期的实现与验收在 `kb/sessions/2026-11-16-usage-p*-*.md`
- `kb/plans/2026-11-16-cache-break-accuracy.md` — 缓存重建判定：用量明细（`iterations`）、按祖先调用比较、请求记录（`api-request`）给出的原因、分段时长与冻结数据审计；改用量解析、`claude/cache.rs::CacheTracker` 或回合卡失效文案前读
- `kb/plans/2026-11-15-asm-skill-and-cli/` — asm skill 与 CLI 四期（找会话、缓存检查、可插拔文本索引、分发）：文本类别、会话级匹配等共用概念在 `index.md`，P1 的方案在 `session-search.md`，P2 的方案在 `cache-health.md`；改 `asm` 的 search / session / projects、`transcript` 的阅读选项、`messages.kind` 或 skill 前读，改 `asm cache` 或缓存结果表前读 `cache-health.md`。各任务的实现与验收在 `kb/sessions/2026-11-1*-asm-p1-*.md`、`kb/sessions/2026-11-1*-asm-p2-*.md`
- `kb/plans/2026-12-04-weekly-report.md` — 周报的 8 页数据定义、统计口径（陪伴时长、Agent-Hours、并行杠杆、同期环比）与开工和实施中的决定；改 `report/`、周报模板、`asm report` 或周五提醒前读
- `kb/plans/2026-10-26-favorites.md` — 收藏快照、目录迁移、去重优先级、索引根目录守卫；改收藏流程前读
- `kb/notes/2026-10-10-transcript-reader-xml.md`（导出格式）、`kb/notes/2026-10-10-transcript-reader.md`（压缩规则）；改导出内容前读
- `kb/sessions/2026-10-28-release-1.0.md` — 1.0 发布的决定、升级测试证据、Sparkle 延后弹提示的原因
- `kb/notes/2026-10-28-app-icon.md` — 图标定稿、小尺寸的像素对齐、打包时的核对项；改图标前读

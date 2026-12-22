---
created: 2026-09-15
updated: 2026-12-22
tags:
  - prd
  - product
  - agent-session-manager
---

# Agent Session Manager 产品 PRD

面向产品视角的需求文档：说明这个应用是什么、由哪几块组成、每块怎么交互，以及各功能当前的实现状态。技术方案、数据格式、里程碑排期见文末"相关文档"，本文不重复。

## 1. 产品定位

**一句话**：一个 macOS 桌面应用，把本机所有 Claude Code 对话（session）汇总成一张可筛选、可排序、可全文搜索的表格，选中即看详情，随时复制命令恢复对话。

**用户**：使用 Claude Code 的开发者本人，单机使用，本机数据量约 85 个项目、几百个 session、近 1GB 记录文件。

**要解决的痛点**

- 记录散落在 `~/.claude` 下几百个 JSONL 文件里，找"上周在哪个项目里讨论过某个问题"只能靠命令行脚本全量扫描，慢且不能交互
- 脚本只能看到 session 摘要，看不到消息全文，跨项目切换要反复跑命令
- 被 Claude Code 自动清理掉的旧 session 只剩零散的 prompt 历史，难以追溯

**核心价值**：快。热启动即出表格，筛选排序在一帧内完成，全文搜索百毫秒级返回。

**一期非目标**：编辑或删除记录、启动新 session、云同步、其他平台打包、Codex 等其他 agent 的记录（数据模型预留扩展位）。

## 2. 实现状态

截至 2026-09-21 完成 M0（技术栈验证）、界面重构（见 `../notes/2026-09-16-design-refactor.md`）、M1（核心数据层与 `asm` 命令行，见 `../notes/2026-09-17-m1-core-crate.md`）M2（界面接入真实数据，见 `../notes/2026-09-21-m2-real-data.md`）和 M3（界面搜索，见 `../notes/2026-09-21-m3-search.md`），2026-10-27 完成 M4（详情面板）：M4a 按回合卡显示完整对话（见 `../plans/2026-10-26-m4a-turn-cards-spec.md`），M4b 加上操作入口、History 的 prompt 卡片、代码块与按回合跳转（见 `../plans/2026-10-26-m4b-actions-and-extras-spec.md`）。**App 现在显示本机真实的 session：启动即读索引出表，后台增量扫描，首次启动边索引边填充。** 搜索框已接上全文与正则搜索。下表用三种状态标记各模块：

| 状态 | 含义 |
|---|---|
| ✅ 已实现 | 在真实数据上可用 |
| 🟡 界面已就位 | 控件已显示，但操作不影响结果 |
| ⬜ 未开始 | 仅有需求定义 |

| 模块 | 状态 | 说明 |
|---|---|---|
| Session 收藏 | ✅ | 2026-10-26 完成：⌘D、Favorites 菜单、行右键和详情星标；快照优先、仅收藏过滤、目录迁移、最后副本确认，见 `../plans/2026-10-26-favorites.md` |
| Session 表格 | ✅ | 13 列（Project / Preview / Started / Updated / Prompts / Cost / Ctx / In / Hit / Hit% / Out / Size / Kind）、36px 两行、虚拟滚动、行选中、表头排序；Preview 列随窗口自适应；2026-11-12 起表头右键可隐藏 / 显示 Preview 以外的列，重启后保留 |
| 费用与 context | ✅ | Cost 按 token 用量和官方价格自算（含 subagent），Ctx 是结束时的 context 占用；状态栏合计当前显示行的费用；`asm cost` 命令行同样可用，见 `../plans/2026-10-23-cost-context-columns.md`。2026-11-03 起窗口优先取 Claude Code 本机模型目录，启动或扫描后生效，无需重建索引；`asm cost --windows` 可对比窗口与 Ctx 差异 |
| 模型价格 | ✅ | 默认在扫描发现新的无价模型或距上次检查满 24 小时时下载公开价格。应用菜单 Update Model Prices 可手动更新。Cost 页注明来源和日期，历史会话、Usage 和 Today 按生效价重算。可在 `config.json` 设 `price_updates: false` 关闭自动下载，保留已取价格。见[动态价格方案](../plans/2026-12-21-dynamic-pricing.md) |
| 成本分析 | ✅ | 2026-11-10：工具栏 Model 下拉按主模型（花费最高的模型）过滤；In / Out 列，2026-11-12 加缓存命中的 Hit / Hit% 列；详情 Cost tab 列出主模型单价和按 token 种类的费用，可换成另一个模型（默认 Fable 5.2）看同样 token 下的费用与变化，其他模型原价计入；Cost tab 打开时状态栏给出当前所有行换模型后的合计；`asm cost --model … --as …` 同样可用，见 `../plans/2026-11-10-cost-analysis.md` |
| Preview 展示模式切换 | ✅ | 工具栏 Preview 下拉或 `cmd-1..4`，四种模式即时切换 |
| 详情面板 | ✅ Metadata / ✅ Conversation / ✅ Cost / ✅ 操作入口 | 头部 + 三个 tab（Cost 见上方「成本分析」）；Metadata 为真实数据（含自算费用与 Claude Code 记录的费用、token 用量、context、时长、模型、权限模式、top 工具、修改过的文件）；Conversation 2026-10-27 完成 M4a：直接读记录文件，按回合卡显示全部对话（工具调用、thinking、AUTO、compact、打断与 API 错误），命中在哪都能跳过去，扫描期间照常显示，70MB 的 session 首帧 45–79ms（release，页缓存热；冷的一般 150–160ms）。M4b 同日完成：标题行操作按钮（收藏、复制 resume 命令、复制 ID、在 Finder 中显示、打开项目目录、导出 TXT），表格右键菜单提供同一组操作，`⌘C` / `⇧⌘C`；History session 显示 history.jsonl 里的 prompt 卡片；代码块是等宽框、行内代码等宽浅灰底；`[` / `]` 按回合跳转（`../plans/2026-10-26-m4-detail-panel.md`）。2026-11-12：Metadata 的 Tokens 行带一位小数的缓存命中率；Conversation 标出缓存重建的回合（重写量、费用、原因），顶部摘要给出次数；按接续的祖先调用比较，结合请求记录区分原因，缓存时长按丢失段计算，具体口径见下文「缓存重建说明」（`../plans/2026-11-16-cache-break-accuracy.md`，逻辑、真实数据审计与截图验收均已通过，2026-11-17） |
| 分栏与折叠 | ✅ | 拖拽调宽，快捷键折叠 |
| 状态栏 | ✅ | 左：显示数 / 总数 · 显示行的费用合计 · 今天的费用（2026-11-16，`Today $X`，4:00 起全部调用，来自用量账本，不受过滤影响；点它打开 Usage 的 Today；Usage 视图里左侧只有它，右侧是口径 `by API response time · day starts 04:00`）；中：操作状态 + 索引状态（loading / indexing n / m / 完成摘要 / 错误）；右：消息数、DB 大小、首批行上屏耗时 |
| 搜索框与范围切换 | ✅ | 搜索框（`cmd-f` 聚焦、Enter 回到表格、`esc` 清空）、Scope 多选、`.*` 正则开关、`Aa` 大小写、Labels 多选；选项重启后保留 |
| 时间范围过滤 | ✅ | Updated 下拉：Today / 3 / 7 / 30 days / Any time / This month / Last month / 自定义起止日期，即时过滤；2026-11-16 起一天从本地 4:00 开始，应用开着跨过 4:00 时自动换到新的一天 |
| 项目过滤 | ✅ 单选 + 隐藏项目 | Project 下拉按最近活动列出真实项目与 session 数；可把噪音项目（如 CodexBar 的 `ClaudeProbe`）整个隐藏并随时恢复；多选、可搜索、worktree 聚合待做 |
| Kind 过滤 | ✅ | Kind 多选下拉（CLI / SDK / BG / History，各带 session 数），默认全选，选择持久化；有 Codex 线程时多出 Subagent / Exec / App server / Other 四种，计数跟随 Source |
| Codex 会话 | ✅ 发现与恢复 / ✅ 对话、搜索与收藏 / ✅ 用量与缓存 / ✅ CLI | 2026-11-24（P1）：本机 Codex 会话和 Claude 会话在同一张表里混排，`CODEX`、`ARCHIVED` 徽章与 Kind 分开显示；工具栏 Source 下拉（All / Claude / Codex）两个视图共用，选择持久化；同一工作目录的两种来源归到同一项目，隐藏项目对两者一起生效；Codex 删掉的线程只剩输入历史时仍在表里，保留之前见过的项目和标题，从没见过的归入未知项目。Metadata 有模型、版本、分支、Codex 的原始 `source` / `originator` / `thread_source` 等；复制恢复命令（带 `-C` 工作目录，自定义 Codex 根会带上环境变量）、复制 ID、Finder、打开项目按行可用，不能恢复时说明原因。费用、token 等用量列显示 `—`。2026-11-24（P2）：Conversation 显示 Codex 的回合卡（AUTO、压缩、fork 继承的前缀与缺段提示、未完成状态、线程仍在运行的提示），文本与正则搜索都覆盖 Codex 行，命中按段跳转，可导出 TXT、收藏；收藏是自包含快照，原件被清理后仍能搜索、阅读、导出。Codex 正则不带 Tools 约 0.1 s，带 Tools 热缓存约 0.4 s、第一次读约 1 s；打开详情首帧 40–100 ms。`asm` 暂时只答 Claude。冷建时 Codex 部分 0.2 s；冻结的真实数据上加 Codex 后热启动出表约慢 30%（行数多 29%）。2026-11-25（P3）：Codex 行的 token、Hit、Ctx、费用在会话表、Metadata、Cost（可按其他 OpenAI 模型重新计价）里显示；Usage 视图可按来源过滤，模型图例按所选时段里的模型分组，Today 与菜单栏是两种来源的合计；从 Usage 点 Codex 会话在抽屉打开、回到会话表定位。用量按 rollout 的逐响应记录入账，原件删掉、重建索引后仍只算一次；估不了价的显示 `—`，部分估价带 `*`，不会当成免费。Codex 回合卡显示缓存命中和「读取下降」（同模型、上下文连续时少读 ≥ 10k），压缩、换模型、回滚作为相邻观察，原因无证据时为未知。带 Codex 冷建索引比 P2 多约 1–4 s。2026-11-25（P4）：`asm` 的找会话、读回合、费用、缓存、收藏和索引命令默认同时查 Claude 和 Codex，可用 `--provider` 限定；排除正在提问的会话，ID 或前缀跨来源撞上时列出候选、不替用户选。Claude Code 和 Codex 的新会话都能发现 asm skill，用它找到另一个来源的会话、给出恢复命令、解释缓存。只有 Claude 数据时命令输出与之前逐字相同。性能上 Claude-only 与接入前一致；热启动本来就超过 300 ms 的目标（540 ms，两源混合约 720 ms），记在 known-issues。见 `../plans/2026-11-23-codex-integration/` |
| Antigravity（agy）会话 | ✅ 发现与恢复 / ✅ 对话、搜索与收藏 / ✅ 用量与缓存 / ✅ CLI | 2026-11-25（P1）：本机 Antigravity CLI（`agy`）会话和 Claude、Codex 会话在同一张表里混排，带 `AGY` 徽章，Kind 为 CLI / Subagent / History；Source 下拉在有 agy 会话时多出 Antigravity，选择持久化；同一工作目录的三种来源归到同一项目，隐藏项目对三者一起生效。Metadata 有状态、Agent、子代理角色、父会话、步数、工作区、分支；复制恢复命令（`cd '<目录>' && agy --resume <ID>`，工作目录不在或有多个工作区时不带 `cd`）、复制 ID、Finder（只定位正文日志）、打开项目按行可用。agy 没有换数据目录的环境变量，会话不在默认目录、缺会话库（agy 对找不到的 ID 不报错，会静默新开会话）或已被清理时恢复置灰并说明原因。ASM 见过的会话被 agy 清理后仍在表里，保留项目和标题。2026-11-26（P2）：详情面板和 Usage 抽屉能读 agy 对话的回合卡，用户消息去掉外层元数据标签；文本与正则搜索都覆盖 agy（Scope、Labels、大小写），搜索后打开停在第一个命中，命中数与行上一致；导出 TXT 可用；没有日志、只剩后续提示、日志为空时给出说明。agy 会话可以收藏，原件被 agy 清理后仍能搜索、阅读和导出，取消最后一份副本前要确认。2026-11-26（P3）：agy 会话的输入、缓存命中、输出、Ctx 和估价显示在会话表、Metadata、Cost tab（可换模型比较）、Usage 视图（Source 可选 Antigravity）、Today 与菜单栏；有公开价的 Gemini 和 Claude 模型计价，没有公开价的调用标为未计价、不显示为 $0，部分可估的金额带 `*`；子会话的用量计入父会话、只算一次；用量记在持久库里，原件被删、重建索引后仍在。回合卡显示每次调用的命中和缓存读取下降（少读 ≥ 10k），换模型单列，其他原因写未知。Usage 的份额在有未计价调用时按已计价部分算并注明。2026-11-27（P4）：`asm` 的 agent 命令默认跨 Claude、Codex、agy 三种来源，`--provider agy` 限定，全局 `--agy-dir`；在 agy 会话里运行时自动排除当前会话（`ANTIGRAVITY_CONVERSATION_ID`）；原始 ID 或前缀跨来源碰撞时列出候选、不默选（含已被 agy 清理的会话）；`transcript` 能按 ID、日志路径或收藏包导出，内容与界面导出 TXT 相同；`cost` / `cache` 的 agy 数字与界面一致，未计价和读取下降照 P3 口径；agy 根为空时与没有 agy 根一样安静。asm skill 在三种客户端里都能用。见 `../plans/2026-11-24-agy-integration/` |
| 更多过滤 | ⬜ | 最少 prompt 数的界面控件、使用过的工具、有 PR、有 subagent |
| 全文搜索、正则搜索 | ✅ | 文本模式 FTS5（2–40ms，两字 CJK 走 LIKE 约 20ms）、正则模式流式扫描 transcript（2GB 记录文件，260–530ms，带 Tools 范围时已到 500ms 的目标线）；Matches 列、高亮片段、详情内命中跳转（命中在工具输入输出、thinking 里也能跳到）。命令行里同样逐条列出消息的是 `asm search-old`（与 Python 脚本逐字一致）；`asm search` 已改为按会话找，见「asm 命令行与 skill」 |
| 真实数据读取与索引 | ✅ | 解析器、增量 SQLite 索引、history.jsonl 补位、损坏自动重建；界面热启动约 200ms 出表（5488 行），冷索引 1.27GB 约 4s 且表格流式填充；Index 菜单可手动 Scan / Rebuild |
| 实时更新 | 🟡 定时 | 2026-11-16：应用开着时自动增量扫描（窗口回到前台、每 10 分钟，30 秒内只扫一次），有变化才刷新表格；关掉窗口后照常扫描；不监听文件。用量账本见 `../plans/2026-11-16-usage-stats/usage-ledger.md` |
| 常驻菜单栏 | ✅ | 2026-11-16：启动后菜单栏有一个图标和今天的费用（取整到美元）；红色按钮和 `⌘W` 只隐藏窗口，Dock 图标随之消失，应用留在菜单栏继续扫描；菜单里有今天的费用、In / Out、上次扫描的时刻，Open Sessions、Open Usage、Scan Now、Quit；从 Finder 重开时窗口和关掉前一样。见 4.10 与 `../plans/2026-11-16-usage-stats/menubar-resident.md` |
| 缓存快过期提醒 | ✅ 提醒与跳回 / ⬜ 保温 | 2026-12-01（第 1 期，v1.2.0）：应用开着时（窗口关着也行）每 15 秒看一次本机运行中的 Claude Code 交互会话。1 小时缓存、闲着、上下文 ≥ 5 万 token 的会话剩 10 分钟时发一次系统通知，几个同时到点合成一条；菜单栏标题追加 `⏳N`，菜单多一段 Warm Caches。点通知或菜单行回到会话：在 herdr 里就切到那个 pane 并把终端带到前台，不在就打开会话表选中它。实机验收大部分通过；终端带到前台、点合并通知弹菜单两项修过后没有实机复验，点通知跳到 herdr 会话、ET 远端客户端也没在实机上做过（用户决定，使用中有问题再修）。第 2 期保温未开始。见 4.12 与 `../plans/2026-11-23-cache-expiry-reminder/` |
| Usage 视图 | ✅ | 2026-11-16：`⌃2` / 工具栏 `Usage` 切到用量视图：范围（Today / Yesterday / 7 / 30 days / This month / Last month / Custom），和会话表共用 Project / Kind / Model 过滤；五张指标卡（Cost / In / Out / Calls / Sessions，与上一段时间对比）；按小时 / 按天的柱状图（按模型堆叠，可切 Cost / In / Out / Hit rate，按小时时叠前一天的虚线框和现在线，按天时有 7 日均线，悬停看明细，点一天的柱子看它的小时）；钱花在哪（按 token 种类）、按模型、按项目（点一行按项目过滤）、费用最高的 session；Usage 开着时每分钟扫描一次。2026-11-16 第 4 期：项目行和 Sessions 卡的 `↗` 列出这段时间里有调用的 session（工具栏 `Active …` 标签）。2026-11-19：点费用最高的 session 在 Usage 右侧的抽屉里打开它（详情头部加 Metadata / Conversation / Cost 三个 tab，和会话表的详情面板同一个组件），点抽屉的标题才回会话表并选中。见 4.11、`../plans/2026-11-16-usage-stats/usage-view.md` 与 `usage-drilldown.md` |
| 每周周报 | ✅ | 2026-12-07：按 ISO 周（本地周一 04:00 起）把三种来源的用量做成一份 8 页的离线 HTML 周报（算力总览、Agent 与时长、项目、模型、会话之最、缓存效率与保温、24 小时节律、人格名片与 Markdown 摘要），桌面逐页下滚、手机逐页翻看。入口是 Usage 工具栏的 `Weekly Report`（本周至今 / 上周 / 上上周，可勾脱敏）、菜单栏 `Open Weekly Report`、周五 17:30 后的系统提醒（默认开，菜单栏可关）和 `asm report`（`--hide-cost` 只在这里）。点生成立刻提示生成中，生成后用默认浏览器打开。周五提醒没有在实机上验证过。见 `../plans/2026-12-04-weekly-report.md` |
| 快捷键与菜单 | ✅ 部分 | 退出、`cmd-w` 关窗（留在菜单栏）、`ctrl-1` / `ctrl-2` 切换会话表与 Usage、折叠详情面板、`cmd-f`、`cmd-1..4`、`cmd-shift-r` 重建索引、`cmd-c` / `cmd-shift-c` 复制 ID / resume 命令、`[` / `]` 按回合跳转；File 菜单的 Close Window；View 菜单可显示 / 隐藏没有 prompt 的空 session；表格行有右键菜单。启动后和窗口重开后焦点在表格上，不需要先点击就能用快捷键 |
| 设置与状态持久化 | ✅ 视图状态 / ⬜ 设置页 | 项目与时间过滤（含自定义区间）、排序、Preview 模式、空 session 开关、详情面板开合、选中行存 `state.json`，下次启动恢复 |
| 安装与自动更新 | ✅ | 2026-10-28 发布 1.0：Homebrew cask（`brew install --cask reorx/tap/agent-session-manager`）或 GitHub Release 的 dmg，Apple Silicon、macOS 14 起，Developer ID 签名并经 Apple 公证；应用内每天检查一次更新（也可菜单 Check for Updates…），用户确认后安装并重启；About 面板显示版本。见 `release.md` |
| 精简 TXT 导出 | ✅ CLI / ✅ GUI | `asm transcript`：通过 Session ID、唯一前缀或文件路径导出用户输入、最终回复与工具计数，去掉思考和工具结果；2026-10-27 GUI 完成：详情标题行的导出按钮或右键菜单弹出系统保存对话框，内容与 CLI 相同；同日起被用户打断留下的 `[Request interrupted by user]` 不再当成用户输入导出 |
| asm 命令行与 skill | ✅ 找会话 / ✅ 缓存检查 / ⬜ 随 app 发布 | 2026-11-17：`asm` 加上给 agent 用的命令。`search` 按会话找：每个 TERM 是一个概念，`\|` 分隔几种说法，会话里出现全部概念才算命中；prompt / reply / thinking / other 走全文索引（几十毫秒），工具输入输出扫原始文件（默认最近 30 天）；每个会话给出各类命中数、带回合号的片段和恢复命令，默认不含当前会话。`session` 是单个会话的卡片，`projects` 列项目，`transcript` 可以 `--outline` / `--turns` / `--grep` / `--tools` 按回合读；`--json`，输出不在终端时不带颜色。旧的 `search` / `session` 改名为 `search-old` / `session-old`，输出不变。`skills/asm/` 的 skill 教 Claude Code 用它找会话并给出恢复命令，在本仓库里打开的会话自动加载；`make install-cli` 把 `asm` 复制到 `~/.local/bin`（更新后要重跑）。开发期间 CLI 用自己的索引 `index-cli-multi.sqlite`（2026-11-24 起；之前是 `index-cli.sqlite`），和 app 共用收藏与用量账本。找会话的真实数据与新会话端到端验收已通过。2026-11-17 加上缓存检查：`cache` 给出一段时间（默认最近 7 天，按调用的时间算）的命中率、输入的读 / 写 / 未缓存占比、缓存重建的次数和各原因的次数与花费、按重建花费 / 命中率 / 输入量排的会话，`--by day\|project\|model` 分组；`cache ID` 列出一个会话的每次重建（回合、时间、原因、少读与写入的 token、花费，与详情回合卡一致），`--calls` 列出每次主线调用；文字输出的命中率与 `asm session`、详情 Metadata 一样保留一位小数、向下截断。重建在建索引时算好存表，查询不读原始文件。skill 的 `references/cache-health.md` 教 agent 读这些输出、按原因对照 Anthropic 官方文档给出建议。缓存检查的真实数据（60 天 842 次重建逐条一致）与新会话端到端验收 2026-11-18 通过。随 app 发布（P4）未排期。见 `../plans/2026-11-15-asm-skill-and-cli/` |

## 3. 产品架构

```text
数据源                     核心层                         界面层
~/.claude/projects/*.jsonl   解析 → SQLite 索引 + 全文索引   工具栏（过滤 / 搜索 / 展示模式）
~/.claude/history.jsonl      增量更新 + 文件监听              表格  |  详情面板
                             搜索（全文 / 正则）             状态栏
```

三条原则决定了产品体验：

1. **索引一次，反复查询**。首次启动做全量索引并显示进度，之后启动只做增量，热启动目标 300ms 内可交互。
2. **摘要常驻内存，正文按需读取**。表格所需的几千行摘要全部在内存里，筛选排序不碰磁盘；消息全文只在选中 session 时读取对应文件。
3. **表格与详情联动**。左侧表格是唯一的导航入口，右侧详情面板随选中行变化，不开新窗口。

界面固定为三段式布局：顶部工具栏、中间可拖拽分栏（表格 + 详情面板）、底部状态栏。窗口默认 1440×900。窗口窄得放不下一行时工具栏换行（搜索框先从 220 缩到 160），Preview 留在所在行的最右边，所有控件都在窗口里。通知出现在右下角、状态栏上方，几秒后消失。

## 4. 功能与交互

### 4.1 Session 表格 ✅

主视图，一行一个 session，默认按更新时间倒序。

| 列 | 内容 | 可排序 |
|---|---|---|
| Project | 项目名，取路径末段 | 是 |
| Preview | 两行：第一行标题，第二行按展示模式显示的预览文本（灰色） | 否 |
| Started / Updated | 首条消息时间 / 最后活动时间，`MM-DD HH:mm` | 是，Updated 为默认排序 |
| Prompts | 用户消息数 | 是 |
| Cost | session 整个生命周期的费用（含 subagent），如 `$3.42`；算不出来显示 `—` | 是；没有费用的视为最低，降序时排在最后 |
| Ctx | 结束时 context 占用：最后一次主线调用的输入 token（含缓存）÷ 该模型的窗口，如 `41%`、`<1%`；窗口优先取 Claude Code 本机缓存的模型目录，缺失时退回内置表 | 是；没有数据的视为最低，降序时排在最后 |
| In / Out | 全部输入 token（未缓存 + 缓存写 + 缓存读，含 subagent）/ 输出 token，如 `13.1M` / `120k`；没有调用显示 `—` | 是 |
| Hit / Hit% | 缓存命中：从 prompt 缓存读出的输入 token（含 subagent），以及它占 In 的比例，如 `197.9M` / `99%`。Hit% 向下取整，只有全部命中才显示 `100%`，命中不到 1% 显示 `<1%`，一次都没命中是 `0%`；没有调用显示 `—` | 是；Hit% 没有数据的视为最低 |
| Size | 记录文件大小 | 是 |
| Kind | 来源徽章：普通 CLI 不标记；**SDK** / **BG**（后台）/ **HIST**（记录已被清理，仅剩历史 prompt） | 是 |

Branch、Tools、ID 不作为列，只在详情面板的 Metadata 里显示（设计稿把表格收敛到 7 列，Cost、Ctx、In、Hit、Hit%、Out 是后加的）。

**费用怎么算**：每次 API 调用的 token 用量（输入、输出、5 分钟 / 1 小时缓存写入、缓存读取、fast mode）乘以官方价格，subagent 的调用计入它所属的 session。Claude Code 自己也会记一个数（`cost-state`），但很多 session 没有这条记录或记成 0，被 resume 过的 session 往往只记了最后一次运行，所以只在详情里作为对照。本机实测：Claude Code 记了费用的 973 个 session 里 96% 与自算相差不到 10%，合计相差约 1%。自算不含记录文件之外的调用（标题生成、分类器等）。新模型上线后要更新价格表，在此之前它的调用不计价，详情里会列出这些模型。Preview 列第一行是标题，第二行按展示模式显示灰色预览（换行显示为 `⏎`，截到 240 字）。没有任何 prompt 的空 session 默认隐藏，View 菜单可切换。

**交互**：单击选中并刷新详情面板；双击展开详情面板；表头点击三态排序（升 / 降 / 恢复默认），同值按更新时间倒序保持稳定；表头右键勾选显示哪些列（隐藏正在排序的列会回到默认排序）；列宽可拖拽；键盘上下、Home / End、翻页导航；表格有焦点时 `⌘C` 复制选中 session 的 ID、`⇧⌘C` 复制它的 resume 命令。

**右键菜单**（✅ 2026-10-27）：作用于右键点中的那一行，不改变选中。依次是 Favorite / Unfavorite（⌘D）；Copy Session ID（⌘C）、Copy Resume Command（⇧⌘C，下面用小号灰色等宽字预览这条命令）；Reveal Transcript in Finder、Open Project Folder、Export Transcript as TXT…；Hide Project "<项目>"。哪些项置灰、为什么，和详情标题行的按钮相同（见 4.5）。

**待补充**（⬜）：Updated 一分钟内显示"live"绿点、hover 显示完整路径与 top 工具名、列显隐与列宽持久化。

### 4.2 Preview 展示模式 ✅

工具栏右侧「Preview ▾」下拉（`cmd-1..4`），决定 Preview 列第二行显示什么：**Title** / **First prompt**（默认）/ **Last prompt** / **Last message**（最后一条助手回复）。切换即时生效，不重新查询。

标题的取值优先级：用户自定义标题 > agent 名称 > AI 生成标题 > 首条 prompt 首行。

待补充（⬜）：行密度（单行 / 两行）、相对时间显示、列顺序拖拽，以上均需持久化。

### 4.3 过滤 ✅ 项目单选 + 隐藏项目 + 时间预设 + Kind 多选 / ⬜ 其余

工具栏左侧，多个条件叠加生效，结果实时更新（真实 5488 行 0–1ms，状态栏显示耗时）。过滤后保持原选中行，若它被滤掉则选中第一行。

- **时间范围**：「Updated ▾」下拉，预设 Today / 3 days / 7 days / 30 days / Any time、This month / Last month，分隔线后是 Custom range…。选 Custom 后按钮右侧出现日期区间选择器（两个月并排，左侧有本月 / 上月 / 近 7 天 / 近 30 天快捷项，起止日都包含在内，首次默认本月 1 日到今天）；选完表格立即过滤，焦点回到表格。判断的是 session 的最后活动时间，费用仍按整个 session 计，不按天切分。切换为 Started 待做。
- **项目**：「Project ▾」下拉，按最近活动列出所有项目与各自 session 数，单选。待做：可搜索（真实数据上百个项目，目前靠滚动）、多选、worktree 聚合。
- **隐藏项目**（✅）：把整个项目从表格里排除，用于探针 / 监控工具产生的噪音目录（真实数据里 CodexBar 的 `ClaudeProbe` 一个目录就有 2571 条 History，隐藏后 5484 行降到 2913 行）。三个入口：选中某项目后 Project 下拉顶部出现 `Hide “<项目>”`（隐藏后项目筛选自动回到 All）；选中一行后用 View 菜单的 "Hide Project of Selected Session"；或在表格行的右键菜单里选 `Hide Project “<项目>”`（作用于右键点中的那一行）。噪音项目往往不活跃、在下拉里排得很靠后（ClaudeProbe 排第 82），从表格行直接隐藏更快。已隐藏的项目列在 Project 下拉顶部的 Hidden 区，点一下恢复；按钮显示 `All · 1 hidden` 提示有行被排除。隐藏是全局排除（与"显示空 session"同级）：Project 总数与 Kind 计数都不含隐藏项目。持久化到 `state.json`。
- **Kind**（✅）：「Kind ▾」下拉，位于 Updated 之后，多选 CLI / SDK / BG / History，每项右侧是该 Kind 的 session 数（口径与 Project 下拉一致：遵循"显示空 session"开关，不受项目 / 时间过滤影响）。按钮显示 `All`、选中项短名（如 `CLI, SDK, BG`）或 `None`（表格为空）。默认全选，不隐藏任何来源；真实数据里 History 占 83%，取消它后 5479 行降到 932 行。
- Sessions 和 Usage 的 Kind 菜单首项都是 `Select all`。点击后勾选当前菜单列出的所有类别并收起菜单，已经全选时该项置灰。Sessions 在 Kind 右侧提供独立的 `Favorites only` 开关，实心星标表示正在筛选收藏。
- **更多过滤**（⬜）：折叠面板，含最少 prompt 数（默认 ≥1 以过滤空 session，目前由 View 菜单开关控制）、使用过的工具、有 PR、有 subagent。
- 条件持久化到下次启动（✅）；生效条件以 chip 展示可逐个移除、"Reset" 清空（⬜）。

### 4.4 搜索 ✅

- 工具栏搜索框，`cmd-f` 聚焦，输入停顿 150ms 后搜索；Enter 立即搜索并把焦点交回表格，`esc` 清空并回到表格。
- **范围**：「Scope ▾」多选下拉，User / Assistant / Tools 三个复选项，默认 User + Assistant（显示为 Both）。Tools 指工具调用的输入与输出，仅正则模式可用。
- **模式**：文本（默认，不区分大小写，多词为 AND）/ 正则（`.*` 按钮或 ⌥⌘R；非法正则按字面量匹配）。正则模式下多出 `Aa`（区分大小写）和「Labels ▾」标签过滤，如只搜 Bash 调用或 thinking 内容。
- **结果呈现**：表格只保留有命中的 session，新增 Matches 列显示命中数并可排序；Preview 列改为显示第一个命中片段并高亮；详情面板内高亮命中，`▲ 2 / 9 hits ▼`、`n` / `shift-n`（表格有焦点时）或 `cmd-g` / `cmd-shift-g` 逐个跳转。命中落在工具调用的输入输出、thinking、回复或压缩摘要里时，详情面板同样高亮并能跳过去（见 4.5）；详情的命中数按"命中位置"计，和 Matches 列可能不同。
- 搜索与过滤条件叠加（只在通过过滤的 session 里搜）；History session 没有记录文件，不参与搜索（和 Python 脚本一致：搜索模式不读 history.jsonl）；结果上限为最新的 200 个 session，超出时状态栏提示；命中数与耗时显示在状态栏。

### 4.5 详情面板 ✅ Metadata / ✅ Conversation / ✅ 操作入口

右侧分栏，默认 580px，可拖拽，`cmd-\` 折叠；未选中时显示"Select a session"。

**头部**：标题、`id · project · branch · Kind 徽章`、Metadata / Conversation 分段 tab、右侧 `N prompts · N tools · size`。标题右边是一组操作按钮，从左到右：★ 收藏、Copy resume（复制 resume 命令，只有图标）、复制 session ID、在 Finder 中显示记录文件（收藏了的 session 选中收藏副本）、打开项目目录、导出 TXT。每个按钮有悬停提示（Copy resume 没有文字，靠提示认）；复制成功弹通知"已复制 resume 命令" / "已复制 session ID"。

- **resume 命令**：`cd '<项目目录>' && claude --resume <id>`，路径一律加单引号；项目目录已不存在时是 `claude --resume <id>`（Claude Code 2.1.223 起按 ID 跨项目查找）。
- **置灰**：History session（记录文件已被清理）的 ★、Copy resume、在 Finder 中显示、导出置灰，提示 "The transcript is gone"；没有 session ID 的早期 History session 连复制 ID 也置灰（"This session has no ID"）；收藏过、原记录已被清理的只有 Copy resume 置灰（"Only the favorite copy is left; restoring from a favorite is not supported here yet"）；项目目录不存在时只有打开项目目录置灰（"The project folder no longer exists"）。
- **导出 TXT**：弹出系统保存对话框，默认文件名 `<项目名>-<id 前 8 位>.txt`，默认目录是这次运行里上一次导出的目录（第一次是"下载"）。内容与 `asm transcript` 相同，写完通知"已导出 <文件名>"，有解析不了的行时加一句"有 N 行无法解析，已跳过"。

**Metadata tab**：Project、Branch、Path、ID、Started、Updated、Prompts、Tools、Size、Cost（自算，旁边是 Claude Code 记录的 `CC: $x`）、Tokens（输入 / 输出 / 缓存读 / 缓存写）、Context（最终占用 / 窗口 · 峰值）、算不了价的模型（有才显示）、Messages、Duration、Kind、Subagents、权限模式、Claude Code 版本、Models、Top tools、Files（改过的文件，写 `12 files`，项目目录下的写相对路径，先列 10 个，多的用 Show all 展开；没改过写 —）、PR、Resume 命令（不能 resume 时用灰字写原因），以及 First prompt / Last prompt / Last message 全文（各截到 2000 字）。

**Conversation tab**：直接读这个 session 的记录文件，按回合显示全部对话，没有条数上限。读取在后台线程进行，索引扫描进行中选中一行也照常显示。

- **复制对话文字**：用鼠标拖选 prompt、回复、代码、thinking 或展开后的工具 input / output，再按 `⌘C`。搜索命中的文字和 Usage 抽屉里的对话也可以直接选取。
- **顶栏**：`9 turns · 2 auto · 214 tool calls`；没有搜索时后面是 `[ ] jump between turns` 的键帽提示，有搜索时这个位置换成 `▲ 3 / 9 hits ▼`；最右边 Expand all / Collapse all 展开或收起所有回合的步骤。
- **按回合跳转**：表格有焦点、停在 Conversation 时，`]` 跳到下一张卡（回合或 AUTO）的开头，`[` 跳到上一张（视口顶端在一张卡中间时先回到这张卡的开头），到头不动，不改变展开状态。
- **回合卡**：一个回合从用户的一条真实输入开始，标题 `TURN n`。卡头依次是状态灯（绿：正常结束；红：被打断或 API 出错；灰：没有回复）、开始时间、步数与用时、出错数和结束说明，Show steps 开关在这一行右端。prompt 最多显示 4 行、最终回复最多 6 行，超出的用 Show all 展开；折叠按原文行数算，一整段不换行的长文约 900 字后折叠。prompt 里粘贴的图片或文档显示成 `image · 231 KB` 这样的标签。
- **缓存重建说明**：本次比接续的祖先调用少读至少 10k token 时，回合卡显示重写量、费用和原因，顶部摘要累计次数。rewind 与实际接续点比较；原因依次为 compact、换模型、effort、fast、登录标记、其他请求设置、空闲超时、system / 工具、更早消息改写、请求未变但未命中、不明。可用信息来自记录文件，旧会话缺少请求记录时仍可能显示不明；空闲间隔优先按请求开始时间，TTL 按丢失的缓存段计算。
- **刻度条与统计行**：一步一格（工具调用是竖杠、出错的是红色；过程文字是实心点；thinking 是空心点），下面写各工具的次数和文字、thinking 的段数。鼠标停在一格上，统计行改写成这一步（`35 / 120  Read  …/10.jpg`）；点一格会展开这个回合、滚到这一步并展开它。
- **步骤**：展开后每步一行。工具调用是 `时间 ▶ 工具名 参数摘要 结果摘要`（`212 lines`、`ok`、红色的 `error · 46 lines`），MCP 工具只写工具名（`list_windows`），点开看完整名、input 和 output（output 先显示 12 行）；thinking 一行，点开看全文；Agent 在工具调用之间说的话直接显示成一段 ASST 文字。展开状态在选中期间保留，换一个 session 回到全部折叠。
- **特殊段落**：不是人发起的消息（后台任务通知、自动续跑、其他 Agent 发来的消息）显示成不编号的 AUTO 卡，带来源标签；后台任务通知折叠时只显示一句摘要（如 `Background command "…" completed (exit code 0)`），Show all 看整条原文；第一条输入之前已有的 Agent 活动放进一张 "session start" AUTO 卡。上下文压缩显示为一条分隔线 `context compacted · 时间`，压缩摘要可以展开。被打断的回合底部写 `[Request interrupted by user]`，API 出错的回合底部是红框里的错误文字。
- **长文本**：prompt、回复、过程文字、thinking 各保留前 2 万字，工具输出保留前 3000 字。被截过的文本，展开链接只数保留下来的部分并注明截断（`+ 47 more lines · cut, 3,000 of 16,319 chars`）。
- **搜索命中**：选中时直接停在第一个命中位置，命中所在的回合、步骤和被折叠的段落自动展开；命中黄色、当前命中橙色；卡片标题写这张卡的命中位置数，刻度上含命中的格子带黄圈。第一个命中没有完整落在保留范围里时（在它之后，或跨过截断处），保留的那一段移到命中前面（前面最多留 200 字，命中长时少留），放得进保留范围的命中都整段显示；比保留范围还长的命中从保留范围的开头标到末尾；只能空匹配的正则（如 `^`）标出匹配处的一个字符，所以正则扫描数到的每段文字都有标记。改搜索词会重读并保留已展开的回合；清空搜索回到顶部。
- **状态**：读取中显示几张卡片骨架；读取失败（文件刚被删、没有读权限）显示一行错误说明；一条消息都没有时显示 "No messages in this session"。
- **History session**：记录文件已被 Claude Code 清理、只剩 history.jsonl 里 prompt 的 session，顶栏写 `5 prompts from history.jsonl`，下面一个虚线框说明记录已被清理（没有回复、工具调用和费用），每个 prompt 一张只有卡头的卡片（`TURN n`、时间、prompt，粘贴的长文本已还原，同样折叠到 4 行），没有状态灯、刻度和回复。`[` / `]` 照常可用；History session 不参与搜索。
- **代码块与行内代码**：prompt、过程文字和最终回复里，``` 围起来的代码块显示成浅灰底、细边框的等宽框，不换行（超宽部分截掉），fence 行本身不显示，没闭合的一直算到文末；单个反引号的行内代码用等宽字、浅灰底。折叠仍按原文行数算，折叠点落在代码块中间时退到代码块之前。代码里的搜索命中照样高亮。工具的 input / output、thinking 不分段。其余 Markdown（标题、列表、表格、加粗）不渲染，按纯文本显示。

**待补充**：在终端里直接打开 resume、查看 subagent 的对话、对话随记录文件追加实时刷新，都在 M5；从收藏副本恢复对话是收藏方案的后续工作。

### 4.6 索引与实时更新 ✅ 索引与界面 / ✅ 定时扫描 / ⬜ 监听

- 首次启动全量索引，状态栏显示进度，表格随索引流式填充
- 之后启动增量更新，通常 100ms 内完成
- 应用开着时自动做增量扫描（✅ 2026-11-16）：窗口回到前台时、之后每 10 分钟；上一次还没结束或结束不到 30 秒就跳过。窗口关掉（应用留在菜单栏）后定时扫描照常，重开窗口时也扫一次。自动扫描是安静的：没有变化时界面没有任何反应，状态栏中间留着上一次的摘要；有变化时和 Scan for Changes 一样整表刷新，选中的 session 保持选中，表格不会滚回选中的行；另一个进程（`asm`）占着索引时放弃这一次，不报错
- 运行期间监听数据目录（⬜），新 session / 新消息立即出现，Updated 列实时刷新
- 记录文件被清理后行保留并标记为 History
- 菜单提供"Rebuild Index"；索引损坏时自动重建，不崩溃
- subagent 默认不作为独立行出现，只在主 session 的 Kind 列显示数量；设置里可切换为缩进子行

### 4.7 快捷键与菜单 ✅ 部分

已实现：`cmd-q` 退出、`cmd-w` 关掉窗口（应用留在菜单栏，File 菜单的 Close Window 同样）、`ctrl-1` / `ctrl-2` 切到会话表 / Usage（View 菜单最上面两项，搜索框里也能用；Usage 里 `cmd-f` 先回会话表再聚焦搜索框，会话表专用的快捷键不起作用）、`cmd-\` 折叠 / 展开详情面板、`cmd-f` 聚焦搜索框、`cmd-1..4` 切换展示模式，对应 App 菜单与 View 菜单。M4 新增（表格有焦点时）：`cmd-c` 复制 session ID、`cmd-shift-c` 复制 resume 命令（搜索框里的 `cmd-c` 仍是复制文字）、`[` / `]` 按回合跳转。

M2 新增：`cmd-shift-r` 重建索引，Index 菜单（Scan for Changes / Rebuild Index），View 菜单的空 session 开关。

待补充：`enter` 打开详情、`cmd-r` 在终端 resume、`cmd-,` 设置。

### 4.8 状态栏 ✅ 部分

22px 等宽字体。左：当前显示 N / 总 M 个 session 与这 N 个 session 的费用合计（搜索时只合计命中的），再加今天的费用：`42 / 5488 sessions · $123.45 · Today $203.69`。Today 是今天 4:00 以来全部 API 调用按当前价格表算的费用，来自用量账本（记录文件删了也还在），不受过滤和搜索影响；每次扫描后更新，过了 4:00 归零；有价格表里没有的模型时加 `(N unpriced)`，账本读不了时是 `Today —`；点击切到 Usage 视图的 Today（两个视图里都可以点）；Usage 视图里左侧只显示 Today，右侧是口径说明。中：最近一次操作状态（过滤耗时等）+ 索引状态（`loading index…` / `indexing 598 / 941 files` / `index up to date · 941 files checked in 0.07s` / 错误信息）；右：已索引消息数、DB 大小、首批行上屏耗时。搜索时中间显示「N sessions · M matches」，右侧最前面是搜索耗时。待补充：生效过滤 chip。

### 4.9 设置 ⬜

数据目录（默认 `~/.claude`，可改以支持多账号）、主题（跟随系统 / 亮 / 暗）、终端应用、默认过滤、是否索引 subagent。所有视图状态（排序、列宽、展示模式、过滤条件、窗口尺寸）自动持久化。

### 4.10 常驻菜单栏 ✅

2026-11-16 完成（`../plans/2026-11-16-usage-stats/menubar-resident.md`）。目的：应用开着就一直记账，关掉窗口也不停。

- **菜单栏项**：一个单色的柱状图图标，后面是今天的费用取整到美元（`$204`，满千加逗号 `$1,204`），口径同状态栏的 Today。每次扫描后更新，过了 4:00 归零。账本读不了时只有图标。点它弹出菜单，不直接开窗口。
- **菜单**：只读三行 `Today  $203.69`（有没有价格的模型时同状态栏加 `(N unpriced)`）、`In 492.7M · Out 2.4M`、`Scanned 15:53`（扫描中是 `Scanning…`，连续两次扫描失败或被 `asm` 的锁跳过时是 `Scan failed 16:13`）；然后 Open Sessions、Open Usage（窗口打开并停在 Usage）、Scan Now（扫描中置灰）、Quit Agent Session Manager。
- **关窗**：红色按钮、`⌘W`、File > Close Window 都只隐藏窗口；Dock 图标消失，`⌘Tab` 里也没有，菜单栏换回别的应用的菜单。后台线程、定时扫描、表格里的数据都还在。第一次关窗弹一个系统对话框说明「会留在菜单栏继续记录用量，要完全退出请按 ⌘Q」，按钮「好」/「立即退出」，选过之后不再弹（记在 `state.json`）。
- **重开**：菜单的 Open Sessions，或在 Finder / Spotlight 里再打开应用。Dock 图标回来，窗口到最前，视图、过滤、排序、选中、搜索词、滚动位置都和关掉前一样，关掉期间扫到的变化已经在表格里；焦点在表格上，快捷键马上能用。
- **退出**：`⌘Q`、应用菜单的 Quit、菜单栏菜单的 Quit；Sparkle 的 Install and Relaunch、注销、关机照常退出。
- 用 Thaw / Bartender 这类菜单栏管理工具时，新的菜单栏项可能先被收进隐藏区，要在工具里把它拖到可见区。
- 2026-12-01 起菜单里还有缓存快过期提醒的 Warm Caches 一段，标题可能带 `⏳N`，见 4.12。

### 4.11 Usage 视图 ✅

和会话表共用一个窗口：工具栏最左边是 `Sessions | Usage` 切换（`⌃1` / `⌃2`、View 菜单同样），重启后停在上次的视图。数据来自用量账本，记录文件删了也还在。口径见 `../plans/2026-11-16-usage-stats/index.md`（按 API 响应时间归日，一天从 4:00 开始）。

- **工具栏**：范围按钮 Today / Yesterday / 7 days / 30 days / This month / Last month，`Custom…` 后出现日期区间选择器；Project / Kind / Model 三个下拉和会话表是同一组过滤（Project 列出账本里所有有调用的项目，包括被隐藏的；Kind 只有 CLI / SDK / BG；Model 按调用数列出账本里所有模型，不带日期后缀，会话表的 Model 下拉也这样合并）；右侧是数据的时刻 `as of 16:44`（扫描中是 `scanning…`）和立即扫描按钮。窗口放不下一行时（约 1,140pt 以下）工具栏换到第二行，数据时刻和刷新按钮总在所在行的最右边；范围和过滤之间的竖线只在两边控件同一行时画。
- **指标卡**（窗口窄于 960 时排成三张加两张，大数字不折行）：Cost（与上一段时间对比，今天比的是昨天的同一时刻之前；有没有价格的模型时注明多少调用未计价）、In（缓存读取占比、缓存写入、未缓存）、Out（对比）、Calls（每次调用的平均费用；有调用没价时按有价的调用算，写 per priced call）、Sessions（涉及的项目数）。
- **图表**：单天按小时、多天按天，可切 Cost / In / Out / Hit rate。柱子按模型堆叠（Opus / Sonnet / Fable / Haiku 各一色，其余合成「Earlier models」），Hit rate 是一条折线。按小时时每根柱子后面有前一天同一钟点的虚线框（夏令时那天按钟点对），今天的图上有一条标着时刻的现在线、还没到的小时空着；按天时有一条 7 日移动平均虚线（右侧标最后的值），周末的日期标签变浅，今天的柱子上标 `so far`。鼠标停在柱子上弹出明细：各模型的值、合计、In · 命中率 · Out、调用数，按小时时加前一天同一小时，按天时加 7 日均值和「Click to see its hours」。点一天的柱子看那一天的小时，工具栏出现这一天的标签，点它的 ✕ 或按 Escape 回到原来的范围。图例只列出图上有的模型和虚线。纵轴刻度的小数位数跟着刻度间隔走（几美分的范围写 `$0.005`）；明细框从绘图区顶端往下开，不盖图例。不在今年的范围标题带年份（`Jan 3 – Jan 9, 2000`）。
- **下方四块**：钱花在哪（Cache read / Cache write / Output / Uncached input 的费用和占比，有 web search 时加一行）、按模型、按项目（前 7 个，其余合成一行；点一行按项目过滤，再点取消）、费用最高的 6 个 session（范围内的费用）。有调用整次没价时，三块表格的占比按已计价部分算、没价的一项写 —，Cost 卡的涨跌比已计价部分；有部分估价的调用（Codex 缺输入拆分）时占比都写 —。窗口窄于 960 时两列改成上下排列，整个视图可纵向滚动。
- **空状态**：账本还没有数据时卡片是 `—`、图的位置写 `No usage recorded yet`；范围内没有调用时卡片是 `$0.00` / `0`，各表写 `No calls in this range`；账本不可用时整个视图只有一句说明。
- **刷新**：切到 Usage 时扫一次（30 秒内扫过就不扫），Usage 开着时每分钟扫一次，回到会话表或关掉窗口后恢复每 10 分钟；没有变化时界面不动。Usage 显示期间搜索结果不重跑，回到会话表时才补上。
- **回到会话表**（✅ 2026-11-16，`../plans/2026-11-16-usage-stats/usage-drilldown.md`）：
  - 点「费用最高的 session」的一行：留在 Usage，在右侧抽屉里打开这个 session（这一行高亮，默认 Conversation tab；点别的行换成那个，点已打开的什么也不变）。抽屉挤占内容宽度，宽度可拖（360–1200，默认 580），内容区窄了面板上下堆叠；头部是和会话表详情面板一样的按钮（★、Copy resume、复制 ID、Finder、打开项目目录、导出），作用于抽屉里的 session，末尾多一个 ✕。Escape（先关抽屉，再退出点进去的那一天）、`⌘\` 开关抽屉；两个视图来回切时抽屉里的 session 保留，重启不恢复。抽屉里没有搜索，对话没有命中标记。点抽屉的**标题文字**（悬停变色加下划线，提示 `Show in session table`）才切到会话表，选中它、滚到它、详情显示它，焦点在表格上。被过滤或搜索挡住时只放宽挡住它的那几项（搜索词、Updated、Project、Kind、Model、只看收藏、空 session、Active），通知写明放宽了什么（`已清除过滤：Updated、Model`）。搜索只在结果确定还有它时保留：会话表正在搜另一个词、结果还没出来，或者回到会话表时搜索要重跑（在 Usage 里改过 Project / Kind / Model，或扫描更新了数据），搜索都被清空，不让新结果把它挤掉。会话表里完全没有它（记录和历史都被清理）时留在 Usage 并通知，这种行的短 id 是灰色的、悬停有说明；它的项目被隐藏时同样留在 Usage 并通知，不替用户取消隐藏。
  - 项目行末尾的 `↗`：Project 设为这个项目；Sessions 卡右上角的 `↗`：Project / Kind / Model 不变（范围内没有调用时不显示）。两者都切到会话表，Updated 改为 Any time、清空搜索，只列出在 Usage 当前范围里至少有一次调用（含 subagent）的 session；工具栏 Updated 后面出现 `Active 11-01 – 11-16 ✕`（只有一天时 `Active 11-12`），点 ✕ 清掉，其他过滤不变。这个过滤和其他过滤、搜索叠加，扫描到新的调用时列表跟着变，重启后不保留。它开着时 Model 按「这段时间里调用过这个模型」比，和 Usage 一样，列出的就是 Usage 算进去的那批 session；清掉后回到按主模型。Usage 算到、会话表却列不出的 session 有多少，跳转后通知里说（区分记录已被清理和被其他过滤挡住）。点项目行的其余部分仍是在 Usage 里按项目过滤。

### 4.12 缓存快过期提醒 ✅ 第 1 期 / ⬜ 第 2 期保温

2026-12-01 第 1 期完成（`../plans/2026-11-23-cache-expiry-reminder/reminder.md`）。目的：Claude Code 会话闲着时，1 小时的 prompt 缓存过期前提醒你回去，免得下一条消息整份重建缓存。只提醒和跳回，不往会话里发任何东西。

- **看哪些会话**：本机运行中的 Claude Code 交互会话（不含 SDK），应用开着就看，窗口关着也一样，每 15 秒一次；不读索引、不触发扫描。到期时间按最后一次成功的主线请求的开始时间加 TTL 算，可能比服务端早几秒到几十秒，提醒只会早不会晚。
- **菜单栏标题**：有 1 小时缓存进入最后 10 分钟时，今日费用后面追加 `⏳N`（如 `$204 ⏳2`）。
- **Warm Caches**：菜单里 Today / In·Out / 扫描时间下面，每个缓存还热的会话一行：项目和标题、剩余时间、上下文（`8m · 152k`），等你确认的加 `waiting`，最后 10 分钟的行前加 `⏳`，按剩余时间升序；5 分钟缓存的会话也列出，但不计数、不通知。最多 10 行，多的写 `and N more`（点它打开会话表）；没有时是灰色的 `No warm caches`。菜单开着时数值不跳。
- **通知**：1 小时缓存、闲着或等你确认、上下文 ≥ 5 万的会话剩 10 分钟时发一次，标题「缓存 N 分钟后过期」，正文「项目 · 标题 · 15 万 token」，带 `Go to Session` 按钮；同一次检查里几个会话到点合成一条「3 个会话的缓存 N 分钟内过期」。会话又发了请求就是新的一轮，到点再提醒。在忙、上下文小、已过期的不提醒。
- **跳回会话**：点单个会话的通知、按钮或菜单行，会话在 herdr 里就切到它的 pane，并把运行 herdr 的终端应用带到前台；不在 herdr 里就打开会话表选中它，右下角提示「请到它所在的终端继续」；已经退出的提示「这个会话已经退出」；herdr 切换失败也落到会话表并提示。点合并通知弹出菜单栏菜单。
- **通知权限**：第一次出现 1 小时缓存的热会话时系统询问。被拒后 Warm Caches 里多一行 `Notifications Off…`，点它打开系统设置的通知页，授权后这行消失；计数和列表照常。
- **限制**：应用没开着就没有提醒（第一次关窗的说明框写了这句）；只看 Claude Code，不看 Codex、agy；远程机器上的会话看不到。
- **实机验证情况**：通知、菜单、合并、授权、不在 herdr 时落到会话表、节拍与空载 CPU（1 小时增量 5 秒）都在实机上通过。终端带到前台、点合并通知弹菜单这两项在实机上没通过，修过后用户决定不复验；点通知跳到 herdr 会话、ET 远端客户端没在实机上做过。

## 5. 核心使用流程

1. **启动**：热启动直接显示表格；首次启动看到索引进度，行逐步出现。
2. **缩小范围**：选项目、选时间段，表格即时收窄；状态栏显示 N / M 和这些 session 的费用合计。按 Cost 或 Ctx 排序找出最贵、context 最满的 session。
3. **找到目标**：按列排序，或输入关键词搜索，Preview 列显示命中片段。
4. **查看**：单击行，右侧看摘要与消息流；搜索时直接定位到命中处。
5. **回到对话**：复制 resume 命令（详情标题行的 Copy resume、右键菜单或 `⇧⌘C`），粘到终端继续这个 session；直接在终端打开留到 M5。

## 6. 性能目标

| 指标 | 目标 | 实测 |
|---|---|---|
| 热启动到表格可交互 | < 300ms | 2064 个 session，release 101–127ms 上屏（2026-10-27） |
| 首次全量索引（约 1GB） | < 3s，期间界面可用 | 数据已涨到 2061 个文件、3.97GB：debug 7.9s，期间表格流式填充，可选中查看对话（2026-10-27） |
| 过滤 / 排序 | < 16ms | M0：10k 行排序 7ms |
| 全文搜索 | < 100ms；正则 < 500ms | 文本 2–40ms；正则 260–530ms（2.0GB，2026-09-28） |
| 打开 session 详情 | 从选中一行到对话出现 < 200ms，基准为本机最大的记录文件（70MB），以 release 构建为准（2026-10-24 定；立项时是 30MB） | 页缓存热时 release：70MB 首帧 45–79ms（读取 20ms、转换 0.2ms），5MB 级 35–40ms。先把文件逐出页缓存再打开：release 首帧一般 152–161ms，偶发 356ms（本机文件读过一两分钟就会被逐出，冷读取是常态）（2026-10-27） |
| 常驻内存 | < 150MB | 未量 |

## 7. 术语

- **Session**：一次 Claude Code 对话，对应一个 JSONL 记录文件；ID 为 uuid。
- **Kind**：session 来源。CLI 为终端交互；SDK 为通过 Agent SDK 发起；BG 为后台运行；History 表示记录文件已被自动清理，仅剩 history.jsonl 里的 prompt。
- **Subagent**：主 session 派生的子任务对话，存于主 session 的 `subagents/` 目录下。
- **Prompt**：用户发出的一条消息；Prompts 列即用户消息数。

## 8. 相关文档

- 原始 PRD（含实现方案与里程碑）：`../plans/2026-09-08-agent-session-manager-prd.md`
- M4 详情面板总 plan（含画稿链接与两期 spec）：`../plans/2026-10-26-m4-detail-panel.md`
- M0 验证记录与截图说明：`../notes/2026-09-15-m0-spike.md`；界面重构记录（设计稿、模块划分、gpui-kit 坑、与设计稿差异）：`../notes/2026-09-16-design-refactor.md`；M1 核心库记录（模块、实测、与旧脚本的比对）：`../notes/2026-09-17-m1-core-crate.md`
- 数据格式：`claude-session-data-format.md`；数据层设计：`data-layer-design.md`；UI 框架：`gpui-framework-research.md`


## Session 收藏

已实现（2026-10-26）。通过 Favorites 菜单、⌘D、行右键或详情星标保存会话快照。Sessions 工具栏的 Favorites only 可与其他过滤叠加，再点一次恢复原筛选结果。收藏副本优先显示，原会话被清理后仍能搜索与导出。取消收藏移至废纸篓；最后副本先确认。菜单支持显示、更换或恢复默认收藏目录，更换时迁移，重复 id 保留目标副本。

验收与数据规则见 [收藏方案](../plans/2026-10-26-favorites.md)。

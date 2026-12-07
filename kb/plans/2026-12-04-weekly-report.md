---
created: 2026-12-04
tags:
  - weekly-report
  - usage-stats
  - prd
  - agent-session-manager
---

# Agent 每周周报（Weekly Wrapped）

## PRD

### 背景

Agent Session Manager 目前已经在日常统计与诊断中沉淀了覆盖 Claude Code、Codex 与 Antigravity（agy）的多维度指标，包括分时段 Token 消耗、API 等值费用估算、项目与模型分布、会话级跨度与活跃时长，以及缓存命中率与缓存重建原因。

然而这些指标平时分散在会话表、用量视图与诊断命令中，缺乏一个在每周工作结束时（例如周五下午）将整周战果串联起来的回顾载体。用户希望拥有一份类似 Spotify Wrapped 或网易云音乐年度报告的「每周周报」：把本周与多个 Coding Agent 并肩作战的总量、峰值、效率短板与作息节奏凝练成一份独立、可交互、可分享的多页报告。

本 PRD 只定义周报的产品结构、页面数量、每页需要展示的数据项、统计口径及数据来源，刻意不约束任何视觉风格、版式布局、图表形态或前端交互实现细节，以便后续交由设计师独立设计。

### 目标

在每周结束时或用户任意指定的一周内，完全基于本机离线数据，生成一份固定为 **8 页** 的多维周报，让用户在几分钟内看清本周：

1. 花了多少 Token 与 API 等值算力、靠缓存省下了多少钱、每日趋势如何；
2. 一共调动了多少 Agent 会话与调用次数、陪伴与干活时长分布、并行时间杠杆有多高；
3. 最燃的主战场项目、主力模型、最烧钱与最长跨度的极值会话是谁；
4. 缓存效率最低的会话、缓存重建失血原因以及缓存保温节省的费用；
5. 本周 24 小时作息节律、实际工程产出与本周 Agent 人格总结。

### 通用统计口径与数据来源

#### 1. 覆盖平台与会话归属

- 覆盖本机全部三个来源：**Claude Code**、**Codex**、**Antigravity（agy）**。
- Subagent 与子线程的 API 响应及 Token 消耗一律归属其父会话，不重复计入独立会话总数。

#### 2. 统计周期、日切与环比口径

- **统计周期**：以自然周（ISO 周，周一至周日）为单位，沿用本应用统一的本地 `04:00` 用量日切规则，即 `本周一 04:00` 至 `下周一 04:00`（本地时区）。若本周尚未结束（如周五下午生成），则统计截至生成时刻，但仍纳入该周已发生的全部自然日。
- **环比口径**：与上周对比时，取上周周一 `04:00` 起**同等已过时长**的时间窗口（例如本周统计至周五 `17:00`，则对比上周周一 `04:00` 至上周五 `17:00`），确保周五下午查看时能与上周同一进度做公平对比。

#### 3. 费用、Token 与缓存节省口径

- **API 等值费用**：按各平台官方标准 API 公开单价估算（Claude、OpenAI/Codex、Gemini/agy 各自对应公开价目表，并考虑各平台对应的 Fast 模式或长上下文阶梯倍率）。该费用仅作算力消耗的等值衡量，不等同于订阅制账号的实际账单；没有公开单价的模型不按 `$0` 计入。
- **缓存节省费用**：定义为所有「缓存读取（Cache Read）」Token 若按同模型同倍率标准未命中输入单价计费所需金额，减去实际缓存读取费用的差额。
- **总缓存命中率**：`总缓存读取 Token / (未命中输入 Token + 缓存写入 Token + 缓存读取 Token)`；若存在无法拆分未命中输入的 Codex 调用，则仅在已知完整拆分的范围内计算。

#### 4. 活跃时长与并行度口径

- **陪伴时长（Wall-Clock 活跃时长）**：将目标范围内按时间排序的 API 响应时间戳，以「相邻两次响应间隔 `≤ 5 分钟`」合并为连续活跃片段，每个片段末尾额外加 `30 秒` 尾部估算，再对片段时长求和。用于衡量人类或单个平台在真实时钟上处于活跃伴随状态的总时长。
- **干活时长（Agent-Hours 累计工时）**：先对每条独立会话分别按上述规则计算各自活跃时长，再对所有会话求和。用于衡量多路并行叠加后所有 Agent 实际投入工作的累计总工时。
- **并行时间杠杆**：`所有会话的 Agent-Hours 总和 / 人类全局 Wall-Clock 活跃时长`。
- **多线并行率与最高并发**：将统计时间按 5 分钟切分为固定时间桶，统计桶内出现 `≥ 2` 个不同独立会话的桶占全部活跃桶的百分比，即为多线并行率；单桶内同时出现的最大独立会话数及其对应时刻，即为最高并发与峰值时刻。

#### 5. 数据来源总览

周报数据完全来自本机已有数据资产，不依赖外部联网查询：

| 数据资产 | 提供的信息 |
|---|---|
| **三平台持久化用量账本** | Claude、Codex、Antigravity 各自的逐次 API 响应记录，包含响应时间戳、原始模型名、各类输入/缓存/输出/推理 Token 数、会话与项目归属。即使原始对话文件已被清理，账本内的历史用量仍完整保留。 |
| **本机会话索引** | 三平台会话元数据与派生统计，包含会话标题、首条提问、项目真实路径、工具调用次数、用户指令数、Subagent 数量、代码增删行数、Claude 缓存重建事件记录及用户消息文本。 |
| **内置官方标准 API 价格表** | 各平台已核实公开单价、阶梯阈值与模型名称归一化规则。 |

**跨平台数据覆盖边界（如实呈现，不臆造缺失来源的数据）**：

- 用量、Token、费用、会话数、时长与并发指标：覆盖 **Claude Code、Codex、Antigravity** 全部三平台。
- 缓存重建原因解剖、缓存保温识别、代码增删行数：仅覆盖 **Claude Code**（Codex 与 Antigravity 原始日志不提供此类字段）。
- 工具调用次数与用户指令数：覆盖本机会话索引已收录的记录（其中 Codex 原始记录不统计工具调用次数）。

---

### 页面结构与各页数据定义（共 8 页）

| 页序 | 页面主题 | 核心回答的问题 | 主要数据来源 |
|---|---|---|---|
| 第 1 页 | 本周算力总览（首页） | 本周烧了多少 Token、花多少钱、每天走势如何？ | 三平台持久化用量账本、API 价格表 |
| 第 2 页 | Agent 全景统计与时间对决 | 用了多少个 Agent、调用怎么分布、谁陪最久、谁干最多？ | 三平台持久化用量账本、API 价格表 |
| 第 3 页 | 主战场项目 | 哪个项目最烧算力、各项目里分别是哪些模型在干活？ | 三平台持久化用量账本、会话索引、API 价格表 |
| 第 4 页 | 主力模型排行 | 哪个模型是绝对主力、全周输出量有多惊人？ | 三平台持久化用量账本、API 价格表 |
| 第 5 页 | 殿堂级会话 | 单条最烧钱、时间跨度最长的会话分别是哪几条？ | 三平台持久化用量账本、会话索引、API 价格表 |
| 第 6 页 | 效率体检与缓存保温 | 钱是怎么在缓存之外溜走的、保温功能省了多少钱？ | 三平台持久化用量账本、会话索引、API 价格表 |
| 第 7 页 | 24 小时作息图谱与实际产出 | 每天几点战斗力最强、最晚干到几点、产出了多少代码？ | 三平台持久化用量账本、会话索引 |
| 第 8 页 | 本周 Agent 人格名片与摘要导出 | 本周我属于哪种驾驶风格、如何一键分享战绩？ | 由前 7 页全部指标汇总派生 |

---

#### 第 1 页 · 本周算力总览（首页）

- **定位**：开屏首页，一上来即通过核心汇总与每日走势呈现本周算力全貌。
- **需展示的数据项**：
  1. **周期标识**：ISO 周编号（如 `2026-W49`）、起止日期范围、本地 `04:00` 日切说明。
  2. **本周 Token 总吞吐量**：所有平台全部类型 Token 总和，及四类构成明细：
     - 缓存读取（Cache Read）
     - 总输出（Output）
     - 缓存写入（Cache Write）
     - 未命中输入（Uncached Input）
  3. **本周总花费与环比**：API 等值估算总美元花费；较上周同期相同已过时长的涨跌百分比，以及上周同期的基准金额。
  4. **核心概括指标**：
     - API 调用总次数及覆盖的活跃平台数；
     - 并行时间杠杆倍数，附带人类在场总时长与 Agent 累计总工时；
     - 活跃项目总数与独立会话总数。
  5. **缓存红利指标**：本周总缓存命中率，以及靠缓存累计节省的美元金额。
  6. **每日算力花费趋势**：按 `04:00` 用量日切分的周一至周五（若周末有活动则延展至周末）每日总花费，以及每日内 Claude Code、Codex、Antigravity 各自贡献的花费金额。
- **数据来源**：三平台持久化用量账本逐次响应汇总 + 内置官方标准 API 价格表。
- **空态与边界**：当上周同期总花费为 `0` 时，不展示环比涨跌百分比。

#### 第 2 页 · Agent 全景统计与时间对决

- **定位**：汇总本周调动的全部 Agent 平台与会话规模，集中解答「调用次数分布」与「哪个 Agent 使用时间最长」。
- **需展示的数据项**：
  1. **全局规模与并行汇总**：
     - 本周活跃 Agent 平台数、独立会话总数、API 调用总次数；
     - 人类真实在场总时长（全局 Wall-Clock）；
     - 所有会话累计干活总时长（总 Agent-Hours）；
     - 并行时间杠杆倍数；
     - 多线并行率（5 分钟活跃桶中 `≥ 2` 路并发的占比）与峰值并发数（含峰值发生的具体日期与时刻）。
  2. **各 Agent 调用次数分布**：Claude Code、Codex、Antigravity 各自的 API 调用次数及其占全周总调用次数的百分比。
  3. **各平台分项对比**（按 Claude Code、Codex、Antigravity 分别提供）：
     - 平台总花费；
     - 调用次数及占全周比例；
     - 独立会话数及占全周比例；
     - 陪伴时长（该平台自身的 Wall-Clock 活跃时长）；
     - 干活时长（该平台下所有会话各自的 Agent-Hours 之和）；
     - 平台缓存命中率；
     - 平台 Token 总吞吐量。
- **数据来源**：三平台持久化用量账本（响应时间戳、会话归属、Token 明细）+ 内置官方标准 API 价格表。
- **空态与边界**：某平台在本周无任何调用时，其调用、会话、时长与花费记为 `0`（不出现除零错误）；若仅有一个平台活跃，并发与杠杆口径照常计算。

#### 第 3 页 · 主战场项目

- **定位**：揭示本周算力投入最高的项目仓库，以及每个主力项目内部究竟由哪些模型驱动。
- **需展示的数据项**：
  1. **头号主战场聚焦**：排名第 1 的项目名称、总花费、占全周总花费比例、发起的独立会话数、API 调用次数、Token 总吞吐量，以及全周前 3 名项目的合计花费占比。
  2. **项目花费排行榜（前 6 名）**：按项目总花费降序排列，每条包含：
     - 排名、项目名称；
     - 独立会话数、API 调用次数、Token 总吞吐量；
     - 项目总花费及占全周总花费百分比；
     - **项目内各模型费用拆分**：该项目总花费中各个具体模型各自占用的金额与项目内占比。
  3. **模型分类图例与归并规则**：
     - 必须以**模型名称**（如规范化/去后缀后的模型名）而非 Provider 平台名区分各模型的费用构成；
     - 过滤长尾：全周总费用占比低于 **3%** 的模型统一归入「**其他**」类（并保留全周占比最高的前 6 个具名模型 + 「其他」），确保所有项目的模型拆分遵循同一套清晰图例。
- **数据来源**：三平台持久化用量账本（按项目归并并按模型累加费用）+ 本机会话索引（补全项目真实路径并取目录 basename 作为项目名）+ 内置官方标准 API 价格表。
- **空态与边界**：活跃项目不足 6 个时按实际数量展示；无法识别项目路径的会话归为 `Unknown`。

#### 第 4 页 · 主力模型排行

- **定位**：跨平台盘点本周真正承担思考与输出的模型分布。
- **需展示的数据项**：
  1. **头号主力模型聚焦**：花费排名第 1 的模型名称、所属平台、总花费、占全周总花费比例、调用次数、该模型累计输出 Token 数。
  2. **跨平台模型排行榜（最多前 7 名）**：按全周花费降序排列，每条包含：
     - 所属平台标识；
     - 模型显示名称（Claude 归一化去掉日期与 `[1m]` 后缀、Codex 保留精确模型名、Antigravity 剥离努力档后缀归并到基础模型）；
     - 总花费、调用次数、输出 Token 量。
  3. **总输出量具象换算**：全周所有模型输出 Token 总量，及其趣味等值换算（按约 `250,000` Token / 部折合长篇小说部数，按约 `30` Token / 行折合源代码行数）。
- **数据来源**：三平台持久化用量账本 + 内置官方标准 API 价格表。

#### 第 5 页 · 殿堂级会话（最烧钱与最持久）

- **定位**：盘点本周单个会话维度上的两大极值代表，各自突出第 1 名并附带第 2–4 名候补。
- **需展示的数据项**：
  1. **单会话花费之最（第 1 名 + 第 2–4 名）**：
     - 第 1 名：所属平台、会话总花费、所属项目名、会话标题、API 调用次数、累计活跃时长、时间跨度、缓存命中率，以及（若索引有记录）工具调用次数与代码新增/删除行数；
     - 第 2–4 名：排名、项目名、会话标题、花费金额。
  2. **时间跨度之最（第 1 名 + 第 2–4 名）**：
     - 第 1 名：所属平台、本周内时间跨度（本周内最后一次响应时刻 − 首次响应时刻，单位小时）、所属项目名、会话标题、本周起止时刻、累计活跃时长、API 调用次数、会话总花费；
     - 第 2–4 名：排名、项目名、会话标题、时间跨度与累计活跃时长。
- **数据来源**：三平台持久化用量账本（会话级累计花费、调用与时间戳）+ 本机会话索引（补全会话标题、工具调用数与代码增删行）。
- **空态与边界**：无显式标题的会话依次回退至首条用户提问摘要、短会话 ID；超长标题需做合理截断；Codex 与 Antigravity 会话若无代码行数或工具调用统计，不显示对应字段。

#### 第 6 页 · 效率体检与缓存保温

- **定位**：从多个维度排查本周低效与浪费算力的会话，剖析缓存失效原因，并量化缓存保温功能带来的实际节流。
- **需展示的数据项**：
  1. **低效会话诊断榜单（支持三类口径，各取前 5 名）**：
     - **口径 A · 缓存命中率最低**：仅纳入本周 `调用次数 ≥ 15` 且 `花费 ≥ $2.00` 的有效会话（排除单次测试或极短会话），按缓存命中率由低到高排序（命中率相同时按花费降序），展示平台、项目名、标题、命中率、非缓存花费、总花费、调用次数。
     - **口径 B · 非缓存花费最高**：按「未命中输入花费 + 缓存写入花费」之和降序，展示平台、项目名、标题、非缓存花费、非缓存占该会话总花费比例、总花费、命中率。
     - **口径 C · 缓存重建失血榜（Claude）**：按缓存重建额外开销降序，展示项目名、标题、重建损失金额、重建次数、涉及原因分类、被丢弃/重写的缓存 Token 量。
  2. **Claude 缓存重建解剖**：
     - 本周缓存重建总次数、额外花费总额、累计重写/丢弃的缓存 Token 总量；
     - 按重建原因（上下文压缩 `compaction`、超时失温 `idle`、切换推理强度 `effort`、切换模型 `model_switch`、Fast 模式切换等）拆分的次数与花费明细。
  3. **缓存保温成效（Keep-Warm）**：
     - **缓存保温调用次数**：本周自动触发并成功完成的保温回合次数（依据记录中由保温功能发出的 `[asm keep-warm]` 回合及其对应响应）；
     - **由此节省的费用**：估算这些保温调用因延续 1 小时缓存 TTL 而避免下次重新写入全量上下文所净节省的美元金额（避免的 1 小时缓存写入费用减去保温回合自身花费）；
     - **未开启或零触发态说明**：当本周保温调用次数为 `0` 时，明确展示 `0 次` 与 `$0.00`，并附带本周实际发生的 `idle` 超时失温次数与损失金额，作为开启保温后的预计可挽回空间参考。
- **数据来源**：三平台持久化用量账本（口径 A/B 及保温响应费用）+ 本机会话索引（口径 C 与重建解剖来自缓存重建记录；保温回合识别来自用户消息记录）。

#### 第 7 页 · 24 小时作息图谱与实际产出

- **定位**：还原本周跨越 24 小时的工作节律与熬夜记录，并用工程侧产出指标收束工作量。
- **需展示的数据项**：
  1. **24 小时算力分布**：按本地时钟 `00:00`–`23:00` 共 24 个小时段各自的本周累计花费与 API 调用次数，明确标出：
     - 全天算力峰值小时及金额；
     - 上午峰值时段（`06:00`–`12:00` 内花费最高小时）与晚间峰值时段（`18:00`–`23:00` 内花费最高小时）；
     - 全周最安静时段（花费最低小时）；
     - 凌晨 `00:00`–`03:59` 时段（按 `04:00` 日切归属前一工作日尾部）。
  2. **最晚熬夜呼出**：若本周在凌晨 `00:00`–`03:59` 存在 API 调用，记录最晚一次呼出的日期时间、所属平台与所属项目。
  3. **实际工程产出汇总**（来自已索引的本周活跃会话）：
     - 工具调用总次数；
     - 用户指令总条数；
     - Subagent 派发总次数；
     - Claude 代码净变动（新增代码行总数与删除代码行总数）。
- **数据来源**：三平台持久化用量账本（本地小时时间戳）+ 本机会话索引（工具调用、用户消息、Subagent 与代码行变动）。
- **空态与边界**：本周若无凌晨 `00:00`–`03:59` 记录，则省略「最晚呼出」指标。

#### 第 8 页 · 本周 Agent 人格名片与摘要导出

- **定位**：将整周数据浓缩为一张带有确定性人格标签的总结名片，并提供纯文本摘要导出以便分享或归档。
- **需展示的数据项**：
  1. **周期信息**：ISO 周编号与起止日期范围。
  2. **本周 Agent 人格称号与解读**：由确定性规则根据核心指标判定，不依赖随机文案：
     - 并行时间杠杆 `≥ 3.5×`：「多线并行指挥官」
     - `2.0× ≤` 并行时间杠杆 `< 3.5×`：「双线协奏构建者」
     - 并行时间杠杆 `< 2.0×`：「深度单线程匠人」
     - 附带一句包含真实数据的客观解读（如人类专注小时数、撬动的 Agent-Hours、最高并发会话数）。
  3. **五项核心数字摘要**：总花费、总 Token、缓存省下金额、Agent 累计工时、并行时间杠杆。
  4. **三项本周之最**：最燃项目、主力模型、主力花费 Agent。
  5. **纯文本周报摘要导出**：可一键复制的格式化 Markdown 摘要文本，囊括人设与杠杆、总算力、缓存红利、主力项目、主力模型、时间之王（干活时长最长 vs 陪伴时长最长）、最贵会话、最长跨度会话。
- **数据来源**：由第 1–7 页汇总指标直接派生。

---

### 入口与交互

1. **三端生成入口**：
   - **桌面端用量视图工具栏**：提供「Weekly Report」入口，默认生成本周周报，并支持直接选择最近的历史自然周；生成完成后自动用系统默认浏览器打开。
   - **桌面端常驻菜单栏**：在菜单栏提供快捷入口，无需打开主窗口即可直接生成并打开本周周报。
   - **命令行 CLI**：提供 `asm report` 命令，支持按 ISO 周（如 `2026-W49`）或日期指定目标周，支持在默认浏览器打开、导出到指定文件或直接输出结构化 JSON。
2. **独立可移植产物与实时回算**：
   - 周报以自包含的本地 HTML 文件形式呈现，由默认浏览器打开浏览与分享；平时不额外维护周报缓存数据库，点击入口或触发命令时基于本机账本与索引即时只读回算，并将最新产物保存在本地报告目录方便快速重开。
   - 数据输出与页面模板解耦：后续设计师交付的新版报告模板可直接替换默认模板或通过指定外部模板路径预览，无需修改统计逻辑。
3. **可选的周五晚间提醒**：
   - 支持一个可开启的每周五提醒开关（每周五傍晚且本周有活动时发送一次系统通知），用户点击通知后实时生成最新周报并在浏览器打开，不会强行覆盖或打断当前未保存的工作状态。
4. **隐私脱敏与分享模式**：
   - 生成或导出周报时支持开启隐私脱敏选项：将真实项目名称替换为匿名代号，移除会话标题中的本机路径或敏感提示词文本；并支持可选隐藏具体美元金额（仅保留 Token 量、比例与并行倍率），方便对外分享。

### 通用产品要求

1. **纯本地离线运行**：全部数据读取、聚合计算与周报生成均在本机完成，不上传任何对话文本、项目路径或用量指标到远端服务器。
2. **结果确定可复现**：对于已经结束的历史周，在本地账本与索引未变化的前提下，多次生成周报得到的数据、排行、称号与文本摘要必须完全一致。
3. **支持任意周选择**：既可为「本周至今」实时生成，也可回溯指定任意历史自然周（如上周、上上周）生成同一结构的 8 页周报。
4. **可分享与敏感信息考量**：最终产物应支持导出或分享；由于会话标题与项目名可能包含本地路径或内部项目信息，后续需考虑脱敏/隐私保护选项（具体形态在技术设计阶段确定）。

### 不做的事

- **不定义 UI 与视觉实现**：本文档不包含任何色彩体系、排版网格、字体字号、图表样式、动效或前端技术栈选型，全部交由设计师与后续技术设计阶段决定。
- **不做跨设备/云端汇总**：不建设账号体系，不合并多台电脑上的数据。
- **不引入 LLM 动态生成文案**：不调用外部或本地大模型对周报进行润色或总结，保证生成速度、零额外费用与结果确定性。
- **不回写原始数据与索引**：周报生成全程为只读分析，不改动任何 Agent 原始日志、账本或索引状态。
- **本期不做月报与年报**：范围严格聚焦于按周生成的周报，月度/年度回顾留待后续扩展。

### 验收标准

1. **页面数量与结构**：生成的周报完整包含 PRD 定义的 **8 个页面**，每页无缺失或错位的数据项。
2. **与现有用量口径一致**：第 1–4 页的总花费、Token 拆分、缓存命中率、按 `04:00` 日切划分的每日花费，与桌面端 Usage 视图及 CLI 在同一时间窗口、同一价格表下一致。
3. **公平环比**：在周中或周五下午生成本周周报时，第 1 页环比对比的是上周同日起同等已过时长的窗口，而非上周整周 7 天。
4. **主战场模型拆分**：第 3 页项目榜单中的分色/分段拆分按模型名称统计，全周占比低于 3% 的模型正确归入「其他」，图例清晰无歧义。
5. **双维度时间与调用分布**：第 2 页同时准确给出各平台的调用次数与占比、独立会话数与占比、Wall-Clock 陪伴时长与 Agent-Hours 干活时长，且杠杆倍数、并发率与峰值时刻自洽。
6. **效率三视角与保温统计**：第 6 页三个低效榜单排序与过滤门槛正确，Claude 重建原因之和等于总重建次数与总重建金额；缓存保温在未启用时准确反映 `0 次` / `$0.00` 并给出 Idle 失温可挽回参考，在启用后能正确统计保温调用次数与节省费用。
7. **24 小时作息与最晚呼出**：第 7 页 24 个小时段累计之和等于全周总花费与总调用；有 `00:00`–`03:59` 调用时准确列出最晚一条，无则不强行展示。
8. **摘要导出与边界容错**：第 8 页导出摘要内的所有数字与前 7 页完全一致；当某平台数据缺失或某周无数据时能平稳降级，不崩溃、不显示 `NaN`。

## Tech Design

### 现状

- **三份持久化用量账本**：`crates/core/src/claude/paths.rs` 通过 `ledger_path`（`usage-ledger.sqlite`）、`codex_ledger_path`（`usage-ledger-codex.sqlite`）、`agy_ledger_path`（`usage-ledger-agy.sqlite`）定位三份账本，它们与索引位于同一数据目录，桌面端索引（`index-multi.sqlite`）与 `asm` CLI 索引（`index-cli-multi.sqlite`）共用这三份账本。
- **三平台统一定价与日切规则**：集中在 `crates/core/src/pricing.rs`（Claude 的 `price` / `price_tokens` / `normalize`，Codex 的 `openai_price` / `price_openai_tokens`，Antigravity 的 `agy_price` / `agy_base_model` / `agy_long_prompt`）以及 `crates/core/src/usage.rs`（`DAY_START_HOUR = 4`、`usage_day`、`day_start_ms`）。
- **会话元数据与缓存诊断明细**：会话标题、项目路径、`tool_use_count`、`user_msg_count`、`subagent_count`、`lines_added` / `lines_removed`、Claude `cache_breaks` 与 `messages` 存储在 `crates/core/src/index/schema.sql` 定义的本机索引中。
- **CLI 与规格约束**：`asm` 子命令注册在 `crates/core/src/bin/asm/main.rs`，并由测试 `crates/core/src/bin/asm/spec.rs` 强制要求与 `skills/asm/references/cli.md` 逐命令、逐参数保持一致。
- **桌面端常驻、通知与后台线程**：菜单栏与命令派发在 `crates/app/src/resident.rs`（`ResidentCommand`）；系统通知构建与点击回调在 `crates/app/src/reminder.rs` 与 `crates/app/src/live_ui.rs`；持久化配置在 `crates/app/src/settings.rs`（`ViewState` / `state.json`）；后台线程分离在 `crates/app/src/store.rs`（`asm-store` 独占写索引，`asm-reader` 承担只读详情读取与 TXT 导出）。

### 方案

**整体思路**：在 `crates/core` 中新增 `report` 模块，使用只读 SQLite 连接读取三份持久化账本与本机索引，直接复用 `pricing.rs` 与 `usage.rs` 完成全部 8 页所需的聚合计算，产出结构稳定的 `WeeklyReport`（`schema_version: 1`）并序列化为 JSON；HTML 渲染层将 JSON 安全注入单文件静态模板的 `<script id="asm-weekly-report-data" type="application/json">`（同时挂载 `window.__ASM_REPORT__`），写出自包含文件到 `reports/weekly-YYYY-Www.html` 后交由默认浏览器打开。

**关键决策与被否决的备选**：

1. **Rust `core` 原生聚合 vs 外部 Python 脚本**：选择 Rust `core`。否决 Python 脚本：三平台定价细节、长上下文/Fast 倍率及模型归一化都在 `pricing.rs`，若在 Python 重写一套，后续每次调价或接新模型都要双倍维护，且无法直接内嵌进桌面端分发。
2. **JSON 契约与静态 HTML 模板解耦**：`render.rs` 默认内嵌 `include_str!("template.html")`，同时在 CLI 提供 `--template <PATH>` 覆盖。设计师只需基于本 PRD 与 `asm report --json` 导出样例即可独立开发单文件模板，并能用真实本地数据直接预览；定稿后替换 `template.html` 即可完成换皮，零 Rust 逻辑改动。
3. **按需即时回算，不建周报缓存库**：三份用量账本永久保留逐次响应，单周数据在 Rust 只读查询下百毫秒级可算完，不需要额外建表、做增量失效或迁移。生成的 HTML 文件按周名缓存在 `paths::reports_dir(db_path)` 下，便于快捷打开与导出，每次触发均按最新账本重新覆盖写出。
4. **App 端放到 `asm-reader` 线程只读生成**：打开账本与索引统一使用只读模式（`SQLITE_OPEN_READ_ONLY` + 2 秒 `busy_timeout`），避免和 `asm-store` 的增量扫描争抢写锁或阻塞 GPUI 主线程。
5. **隐私脱敏双层支持**：在 Rust `report::redact` 层实现确定性脱敏（`--redact` 将项目名按花费排序映射为 `Project A / B / …`，会话标题剥离本机路径并替换为泛化标签；`--hide-cost` 将金额脱敏为占位符并保留 Token、百分比与杠杆），确保导出给他人浏览的 HTML 文件本身不含敏感字符。
6. **周五晚间提醒复用现有通知链路**：不引入额外守护进程，由 `live_ui.rs` 配合现有心跳周期检查：`weekly_report_reminder` 开启、本地时间为周五且 `≥ 17:30`、本周已有至少 1 次调用、且 `last_weekly_reminder_week != 当前 ISO 周` 时发一条系统通知并写入 `last_weekly_reminder_week`；用户点击通知后异步生成本周最新 HTML 并在浏览器打开，不强行前置主窗口。

### 数据变动

- **SQLite Schema**：**无任何表结构改动**，`SCHEMA_VERSION` 与三份账本版本号均保持不变。
- **报告产物目录**：`<索引同目录>/reports/weekly-YYYY-Www.html`（由 `paths::reports_dir` 解析，自动随安装版与开发版数据目录隔离）。
- **`WeeklyReport` JSON 契约（`schema_version: 1`）**：
  - `schema_version`：固定整数 `1`，供模板兼容性校验。
  - `meta`：`iso_week`、`week_start`、`week_end`、`period_label`、`generated_at`、`day_start_hour`（`4`）。
  - `overview`（第 1 页）：`total_cost`、`total_saved`、`total_tokens`、`input_tokens`、`cache_write_tokens`、`cache_read_tokens`、`output_tokens`、`total_calls`、`total_sessions`、`total_projects`、`active_providers_count`、`hit_rate`、`prev_same_cost`、`prev_full_cost`、`wow_cost_pct`、`wow_calls_pct`、`wow_tokens_pct`。
  - `time_and_leverage` & `providers`（第 2 页）：`human_wall_hours`、`total_agent_hours`、`leverage`、`peak_concurrency`、`peak_concurrency_at`、`multi_session_pct`、`wall_longest_provider`、`agent_hours_longest_provider`；各平台列表包含 `key`、`name`、`cost`、`cost_share`、`calls`、`calls_share`、`sessions`、`sessions_share`、`wall_hours`、`agent_hours`、`hit_rate`、`saved`、`tokens`、`output_tokens`。
  - `days`（第 1 页趋势）：按 `04:00` 用量日切分的每日 `{ date, label, weekday, cost, claude, codex, agy, calls }`。
  - `projects` & `project_model_legend`（第 3 页）：前 8 名项目（含 `model_segments`，其中全周费用占比 `< 3%` 或第 6 名之后的模型归为「其他」）与统一图例数组 `{ label, color, share }`。
  - `models`（第 4 页）：跨平台模型排行 `{ provider, provider_name, model_key, label, cost, cost_share, calls, calls_share, tokens, output_tokens }`。
  - `sessions`（第 5、6 页）：`most_expensive`、`longest_span`、`deepest_grind`、`lowest_hit_rate`（`calls >= 15 && cost >= 2.0`）、`highest_non_cache`、`top_rebuild_bleeders`。
  - `cache_anatomy`（第 6 页）：`rebuild_count`、`rebuild_cost`、`rebuild_dropped`、`causes`，以及 `keep_warm`（`calls`、`cost_usd`、`saved_usd`、`idle_bleed_count`、`idle_bleed_cost`）。
  - `rhythm` & `craft`（第 7 页）：24 小时分布 `hours`、双峰与最安静小时、`latest_night`，以及 `user_messages`、`tool_uses`、`subagents`、`lines_added`、`lines_removed`、`novel_equivalents`、`code_line_equivalents`。
  - `persona`（第 8 页）：`title`、`tag`、`desc`、`top_provider`、`top_project`、`top_model`、`summary_markdown`。
  - `redacted`、`hide_cost`：布尔标记，指明本次输出是否经过脱敏处理。
- **`crates/app/src/settings.rs`（`ViewState`）**：新增 `#[serde(default)]` 字段以兼容旧版 `state.json`：
  - `weekly_report_reminder: bool`（默认 `false`）
  - `last_weekly_reminder_week: Option<String>`（默认 `None`）
  - `weekly_report_redact: bool`（默认 `false`）

### 逻辑变动

- **`crates/core/src/claude/paths.rs`**：新增 `pub fn reports_dir(index: &Path) -> PathBuf`（返回索引同级 `reports` 目录）。
- **`crates/core/src/lib.rs`**：新增 `pub mod report;`。
- **`crates/core/src/report/`（新增模块）**：
  - `mod.rs`：定义 `WeeklyReportOptions`（目标周 `week` / `date`、`now_ms`、`redact`、`hide_cost`）、`WeeklyReport` 全套 `Serialize` 结构体，以及核心入口 `build_weekly_report(index_path: &Path, opts: &WeeklyReportOptions) -> Result<WeeklyReport>`。读取 `ledger_path`、`codex_ledger_path`、`agy_ledger_path` 与 `index_path`，分别处理三平台响应（Codex `input` 扣除 `cached` 得未命中输入，Subagent 通过 `owners` 归属父会话；AGY 使用 `pricing::agy_base_model` 与 `agy_price`），缺某份账本或索引字段时平稳降级为 `0`。
  - `time.rs`：实现 `parse_iso_week`、`week_bounds`（基于 `usage::day_start_ms`）、`active_minutes`（5 分钟连续段合并 + 30 秒尾部）与 5 分钟桶并发统计。
  - `keep_warm.rs`：查询索引 `messages` 表中 `role = 'user'` 且正文（去前导空白）以 `[asm keep-warm]` 开头的记录，匹配 `usage-ledger.sqlite` 中 120 秒内的首条主线响应，按 `pricing::price` 估算避免 1 小时缓存重写所净节省的费用，并汇总同期 `idle` 失温次数与金额。
  - `redact.rs`：实现 `apply_redaction(&mut WeeklyReport, redact: bool, hide_cost: bool)`，统一替换项目名、会话标题（剥离路径与原始 Prompt）与 `summary_markdown` 中的对应文本；开启 `hide_cost` 时掩码美元字段并保留 Token 与百分比。
  - `render.rs` & `template.html`：实现 `render_html(report: &WeeklyReport, custom_template: Option<&str>) -> Result<String>` 与 `write_weekly_report(index_path: &Path, report: &WeeklyReport, out: Option<&Path>, custom_template: Option<&str>) -> Result<PathBuf>`，注入 JSON 时转义 `</script>` 防止脚本闭合注入。
- **`crates/core/src/bin/asm/report.rs` & `main.rs`**：
  - 新增 `Cmd::Report(report::ReportArgs)`，支持 `--week <YYYY-Www>`、`--date <YYYY-MM-DD>`、`--json`、`--out <PATH>`、`--open`、`--redact`、`--hide-cost`、`--template <PATH>`、`--no-scan`。默认非 `--no-scan` 时先增量刷新 CLI 索引（带 `BUSY_TIMEOUT` 回退），保证缓存重建与会话标题最新。
  - 同步更新 `skills/asm/references/cli.md`（新增 `### asm report` 小节及完整参数表以通过 `spec.rs` 检查）与 `README.md` 的 CLI 命令列表。
- **`crates/app/src/store.rs`**：
  - 在 `ReadRequest` / `Store` 新增 `GenerateWeeklyReport { week: Option<String>, redact: bool, hide_cost: bool, open: bool }`，在 `asm-reader` 线程调用 `report::build_weekly_report` 与 `report::write_weekly_report`，返回 `StoreEvent::WeeklyReportReady { iso_week, path, open, result }`。
- **`crates/app/src/usage_view.rs`**：
  - 在 Usage 视图工具栏右侧新增 `Weekly Report` 下拉菜单按钮：提供「本周至今」「上周」「上上周」三个生成项，并在分隔线下方提供「脱敏敏感名称（Redact）」勾选项（读写 `weekly_report_redact`）。
- **`crates/app/src/resident.rs`、`reminder.rs`、`live_ui.rs`、`main.rs`**：
  - `ResidentCommand` 新增 `OpenWeeklyReport` 与 `ToggleWeeklyReminder`；在菜单栏 `Open Usage` 下方插入 `Open Weekly Report`，在设置/提醒分组插入可勾选的 `Friday Weekly Report Reminder`。
  - `reminder.rs` 新增 `weekly_report_notification(iso_week, cost_label)`（tag 格式 `weekly-report:<iso_week>`），并在 `command_for` 映射回 `ResidentCommand::OpenWeeklyReport`。
  - `live_ui.rs`（或主线程收到 `StoreEvent::Usage` / 定时 tick 时）检查周五 `≥ 17:30`、开关开启、本周花费 `> 0` 且 `last_weekly_reminder_week != 本周`，满足即派发一次系统通知并立即持久化 `last_weekly_reminder_week`；收到 `OpenWeeklyReport` 后派发异步生成，在 `StoreEvent::WeeklyReportReady` 回调中用 `open::that(&path)`（或 macOS `NSWorkspace` / `/usr/bin/open`）调起默认浏览器，并在右下角状态提示路径。

### 实施步骤

**Stage 1：Core 数据引擎 + 模板契约 + `asm report` CLI**

- [x] 1. 在 `skills/asm/references/cli.md` 补充 `### asm report` 规格与参数表（规格先行）。
- [x] 2. 实现 `crates/core/src/report/time.rs` 与 `redact.rs`，编写覆盖 `04:00` 日切、跨年 ISO 周、并发时间桶、同等已过时长环比及脱敏幂等性的单元测试与属性测试。
- [x] 3. 实现 `crates/core/src/report/mod.rs` 与 `keep_warm.rs`，在真实数据副本上与 `tmp/2026-12-04-weekly-report-prototype/weekly-data.json` 对照核验核心数值一致。
- [x] 4. 实现 `render.rs` 与内置 `template.html`（单向注入 `window.__ASM_REPORT__`，支持 `--template` 热替换）。
- [x] 5. 接入 `crates/core/src/bin/asm/report.rs`、`main.rs` 与 `README.md`；运行 `cargo test -p agent-session-core`（含 `spec.rs`）并用 `make asm ARGS="report --open"` 验证真实报告生成。

**Stage 2：App 入口 + 菜单栏 + 周五通知**

- [x] 6. 在 `crates/app/src/settings.rs` 扩展 `ViewState`；在 `crates/app/src/store.rs` 的 `asm-reader` 线程实现 `GenerateWeeklyReport` 与 `StoreEvent::WeeklyReportReady`。
- [x] 7. 在 `crates/app/src/usage_view.rs` 工具栏接入 `Weekly Report` 下拉菜单与脱敏选项，以及通知/错误反馈。
- [x] 8. 在 `crates/app/src/resident.rs`、`reminder.rs`、`live_ui.rs`、`main.rs` 接入菜单栏 `Open Weekly Report`、周五提醒开关与通知触发；运行 `cargo test -p agent-session-manager` 并在开发包（`make dev-bundle`）上完成实机验收。

### 测试与验证

1. **纯函数与属性测试（对应 PRD 验收 2、3、5、7）**：
   - `time.rs`：测试 `04:00` 日切边界（03:59 归前一天、04:00 归当天）、ISO 跨年周（如 W01/W52）、周一到周五同等已过时长环比窗口、连续 5 分钟突发合并与并发桶计数。
   - `redact.rs`：属性测试验证开启 `redact` 后输出 JSON 与 Markdown 摘要中不再出现任何原始项目名、路径片段或会话标题；开启 `hide_cost` 后不暴露美元数但保留比例与 Token。
2. **内存 SQLite 集成测试（对应 PRD 验收 1、2、4、6、7、8）**：
   - 构造包含 Claude、Codex（含 Subagent `owners` 归属与 `input` 包含 `cached`）、Antigravity（含努力档后缀模型）的内存账本与索引，验证 8 页字段完整性、`< 3%` 模型归并「其他」、低效阈值过滤（`≥ 15 calls && ≥ $2`）、`[asm keep-warm]` 零次态与非零次态、无凌晨呼出时的降级、以及某平台缺失时的平滑容错。
3. **差分对账与 CLI 契约测试**：
   - 运行 `crates/core/src/bin/asm/spec.rs`，确保 `asm report` 全部参数在 `cli.md` 中有完整记录。
   - 在真实数据上对比 `asm report --json` 与 `usage.rs` / `asm cache` 同一时间窗口的总花费、总调用和 Claude 重建次数。
4. **App 测试与实机验收**：
   - 在 `crates/app` 单元测试中覆盖 `ViewState` 向后兼容反序列化、Usage 工具栏菜单动作、周五 `17:30` 提醒判定（注入假时钟且同周仅触发一次）及 `command_for` 路由。
   - 使用开发包验证菜单栏打开浏览器、Usage 视图生成上周/本周周报与脱敏导出。

### 风险与待定

- **视觉模板迭代衔接**：在设计师正式交付模板前，Stage 1 内置一份功能完备的默认单文件模板；若设计师后续需要增加新的派生字段，只需以向后兼容方式小幅扩展 `WeeklyReport` 结构，不破坏既有契约。
- **App 与 CLI 索引尚未合并**：当前 `index-multi.sqlite` 与 `index-cli-multi.sqlite` 仍各自独立（`kb/plans/2026-11-15-asm-skill-and-cli` P4 未做）。虽然三份用量账本已共享，但 `cache_breaks`、代码行数与 `messages` 来自索引本身；因此 `asm report` 默认先执行一次增量扫描（除非指定 `--no-scan`），防止 CLI 索引落后于桌面端。
- **缓存保温功能尚未上线**：自动保温（`kb/plans/2026-11-23-cache-expiry-reminder/keep-warm.md`）目前未开始实现，因此周报上线初期第 6 页保温数据会处于 `0 次 / $0.00` 的零触发态，待保温功能上线后无需改动周报代码即可自动统计。
### 开工时的决定（2026-12-07）

1. 周五晚间提醒开关**默认开启**（`weekly_report_reminder` 缺省为 `true`，旧 `state.json` 缺字段时也是开），覆盖上文数据变动里写的默认 `false`。
2. 隐藏美元金额只保留 CLI 参数 `--hide-cost`，桌面端菜单和报告页面都不加开关。
3. 模板用设计稿 version A（`tmp/2026-12-07-weekly-report-design/project/`，未进 git）。
4. 生成的 HTML 内嵌 Inter 与 JetBrains Mono，打开时不联网；字体文件不进 git，构建时按固定版本与校验和下载，正式发版缺字体即失败。

### 实施中的变化（2026-12-07）

- 脱敏版默认写 `weekly-YYYY-Www-redacted.html`，不覆盖原版（上文数据变动里的路径只指未脱敏版）。
- 周五提醒的条件是本周至少 1 次调用，不看花费。
- 还没开始的周直接报错；`--no-scan` 不建也不写任何数据库；脱敏产物不带会话 ID。
- 验收后：点生成立刻提示生成中；第 7 页金额标在柱顶，手机上点开看每小时明细；会话标题里的家目录路径不缩写（用户定）。
- 步骤 8 的实机验收只做了工具栏和菜单栏部分，周五提醒那组没做（`kb/known-issues.md`）。

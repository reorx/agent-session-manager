---
created: 2026-11-23
tags:
  - codex
  - agent-session-manager
  - plan
---

# Codex 用量、估价与缓存诊断

## PRD

本期对应[总计划](index.md) P3，依赖[发现与恢复](sessions.md)和[搜索与阅读](conversation-search.md)。

### 看一次工作花了多少

会话表与 Metadata 显示可核实的输入、缓存命中、输出、上下文与模型；Cost 按模型和用量展示 API 等价估价，并支持已知价格模型的费用比较。模型没有价格时照常看 token。用量可按来源、项目、Kind、模型与时段核对，Today 仍从本地 04:00 开始；通过 Usage 抽屉可回到对应会话。父子会话合计一次，重复读取、收藏、压缩、归档或重建均不会增加历史消费。

### 读懂缓存表现

能查看缓存读入量、可计算的命中率，以及有证据的命中变化和对应回合。原因、重建花费或缓存时长缺乏依据时显示未知。按 API 价格估算的金额有明确标识；部分调用无法估价时，合计说明覆盖范围。

### 验收标准

- U1 用可手算的混合模型、重复事件、父子会话和跨 04:00 的样例，对齐会话详情、Today、Usage 与缓存检查。
- U2 删除原件、重建索引和两个入口分别刷新后，历史用量保留且只计一次；缺价格用量保留，合计不会把未知金额显示为免费。
- U3 缓存变化能定位到有依据的回合；有命中但缺失效证据时，仍可读命中统计并看见诊断限制。
- U4 在 Usage 内按来源下钻，抽屉及会话表均定位正确；缺记录时仍可查用量。

## Tech Design

### 用量证据与去重

逐响应用量只在 rollout 里，历史库和状态库都没有。rollout 有明文和压缩两种形态（[总计划](index.md)「本机依据」），两种都读；压缩文件用流式 zstd 解码。本机 687 条线程里 684 条有 rollout。

2026-11-23 审计 194 个明文 rollout，共 31,314 条 `token_usage_record` 和 31,463 条 `event_msg.token_count`，每个文件两种都有。`response_id` 在全部文件里没有重复，每条记录的 `thread_id` 都等于所在文件的线程。确有两次真实调用的 token 向量完全相同（两个 fork 文件里各有一条记录，输入量和继承的累计值都相同，`response_id` 不同），所以不能按 token 值相等去重。

| 证据 | 入账规则 |
|---|---|
| `token_usage_record` | 唯一的入账依据。`usage` 是这次响应的量；`thread_token_usage`、`turn_token_usage` 只用于对账。以 `thread_id` 和 `response_id` 唯一标识调用，时间取记录时间。重复读用 upsert。 |
| `event_msg.token_count` | 不入账。`info.last_token_usage` 用于对账，`info.model_context_window` 是上下文窗口的来源；`info` 为空的限额通知跳过。 |
| 状态库的 `threads.tokens_used` | 线程级标量，不入账。rollout 不在或里面没有逐响应记录时，单列为带来源的「客户端记录总量」，不分摊到小时、模型或账单。之前已进账的逐调用照常计入。 |

模型：`token_usage_record` 不带模型，取同线程同 `turn_id` 的 `turn_context.model`。实测 4 条记录出现在所属回合的 `turn_context` 之前，这时取同线程上一个 `turn_context`，再没有就取状态库的 `threads.model`；都没有则保留 token 与时间，模型未知。

归属：子线程的记录里 `session_id` 是父线程的 ID（实测 84 条 `session_id != thread_id`），与状态库的 `thread_spawn_edges`（22 条）互相印证；`root_turn_id` 可跨线程，不能作响应主键。账本分别保存执行线程和费用汇总所属主会话，按调用主键聚合一次；父会话含子调用，独立子行可查看自身明细并注明已计入父会话，表格合计和 Usage 按唯一调用算。父线程后到或归属纠正只改归属和受影响的小时桶。缺父关系时保留独立用量，待关系出现再归组。

fork：fork 文件的首条记录里 `thread_token_usage` 从父线程的累计值起算（实测从 3.38 亿起），`usage` 才是本次响应的量。只按 `usage` 入账，父前缀和累计值不进入 fork 的消费；对账时用累计值的差，不用绝对值。

增量：rollout 只追加。索引存下每个文件读到的字节偏移，只消费换行完整的记录；同长替换、截断、改 inode 则重读。明文变压缩时解压后的内容与原文件逐字节相同（本机清理任务按 sha256 校验后才替换），偏移继续有效，不重读。这一点用 fixture 断言，并在冻结副本上抽查。

### 计价、窗口与诊断

- 价格：本机用到的 5 个模型（`gpt-6-astra`、`gpt-6.1-sol`、`gpt-6.2-astra`、`gpt-6.2-sol`、`gpt-6.1-terra`）都有 OpenAI 公开价，`model_provider` 全是 `openai`。输入超过 272k 另有一档（输入 2 倍、输出 1.5 倍；2026-11-23 取自 models.dev，登记前到 [OpenAI API 价格](https://openai.com/api/pricing/)页面核实）。依据具体模型、实际 `model_provider`、计价档及核实日期登记；第三方同名模型、未公布的型号或缺适用费率返回未知。保留原始模型名，扩展 `pricing.rs` 的 normalize / resolve / price_tokens 和 `cost.rs::compare`；主模型仍按可确定花费最高者，有未知部分时标明，完全无价格时另显实际使用模型。定价改动提升索引版本，账本按原始 token 重新估算。
- 长 prompt 档的阈值按模型取。现有的 `long_prompt` 分组在 `ledger.rs::refresh_hourly` 和 `session_model_usage` 里写死用 `pricing::LONG_PROMPT`（Claude 的阈值）；Codex 的小时汇总和分组用量按各模型自己的阈值算。
- 输入总数已包含读缓存：普通输入 = `input_tokens` − `cached_input_tokens` − `cache_write_input_tokens`，命中率分母为 `input_tokens`；`reasoning_output_tokens` 是输出明细，不二次累加。保留缺字段与显式 0 的区别，遇到相互矛盾的分量保留原始数据并标明无法细分。例：输入 1,000，读 600，写 100，输出 200（含推理 80），则普通输入 300、Hit 60%、输出按 200 计。
- 写缓存：本机 31,314 条记录的 `cache_write_input_tokens` 全是 0，公式里的写缓存项和它的单价无法用真实数据验证，只有 fixture。登记写缓存价格前按模型核实 [OpenAI 提示缓存说明](https://developers.openai.com/api/docs/guides/prompt-caching/)；核实不了就让这个桶返回未知，不把 Codex 写缓存放进 Claude 的 5 分钟或 1 小时桶。换模型只重算可映射的 token 桶，目标单价或语义缺失时不报完整金额。
- Ctx：分子用最后一次主线程调用的 `usage.input_tokens`，peak 取主线最大值；分母是当时的有效窗口，取 `token_count.info.model_context_window`（实测只有 475000 和 258400 两个值），没有时用 `models_cache.json` 里该模型的 `context_window` × `effective_context_window_percent`。`session_meta.context_window` 是窗口 ID 不是大小，`turn_context` 没有窗口字段，都不能用。分清单次输入、压缩后的上下文与整个线程累计。分子分母口径不明时显示已知量，比例未知。
- `claude/cache.rs::CacheTracker` 的祖先比较、阈值、TTL 和原因已有 Claude 审计基准。Codex 另做诊断：展示可核实的每次输入、命中和写入；对同一主线程、同一模型与连续上下文，较上次少读至少 10k 时给出「缓存读取下降」的量与位置，作为排查入口。rollout 里明确的换模型（`turn_context.model` 变化）和压缩（顶层 `compacted` 记录）可列为相邻观察；缺直接证据时原因未知。只有来源证据支持的重建、成本及因果才计入相应字段。混合来源的 `asm cache` 分列 Claude 重建与 Codex 可诊断覆盖数，零次与无数据分开。未进入来源记录的请求设置、TTL 不从时间差补算。

### 存储与界面

1. `index/schema.sql` 的 api_usage、session_model_usage、cache_calls/cache_breaks 与 `model.rs` 现有 Tokens/UsageRow 假定 Claude 字段。保留旧读取契约，新增 Codex 响应明细和来源专属字段（计价来源、执行/归属线程、可空写入/推理、可用维度与调用位置），通过统一的会话汇总写回列表。给 Codex 的缓存观察独立的语义，`index/cache_query.rs` 在查询时组合；详情使用同一套比较逻辑。
2. 既有 `usage-ledger.sqlite` v1 被已安装的 app 与开发 CLI 共用，旧版遇到高版本会打印后不带账本继续运行（`index/db.rs` 对 `NewerVersion` 的处理），Usage 和 Today 就没有数据。所以不升 v1 的版本，把 Codex 的持久数据放到索引旁的 **usage-ledger-codex.sqlite**，按独立版本管理，app 与 CLI 共用。两个账本逻辑上合成一个 Usage 数据集。这个库在 P1 建好并写入会话元数据（项目、标题、时间、Kind、模型，供被删线程的行使用，见 [P1](sessions.md)「被删除的会话」）；本期加响应事实、归属边和小时汇总。Claude v1 格式及主键继续保留。账本批次按来源隔离已在 P0 完成。
3. 事务顺序为写对应来源账本再提交可重建索引；两个账本是独立连接，部分已提交而后一步失败时，下一次扫描按稳定键重试。更新归属与刷新该来源的小时汇总在同一账本事务里完成。禁止因索引重建、源文件消失或读取到低质量来源而删除持久调用。来源账本遇锁沿用 ScanSkipped/CLI busy；真正错误保留来源，不得触发删另一份库。备份、损坏隔离与重建前 salvage 分别测试。
4. `core/usage.rs` 的 UsageFilter、Totals、active_sessions，`app/src/usage_view.rs` 固定的五个模型槽（`MODEL_SLOT_NAMES`），与 `app/src/{usage_chart,usage_drawer,drilldown,cost_tab,resident}.rs` 一起更新。来源可筛选，会话身份随抽屉/Active 集合传递；图例按所选范围中的模型分组并保留其他合计。全局状态栏/菜单栏 Today 仍显示两来源当天总计，Usage 内的过滤卡片显示选中范围。金额有缺口时标注已估部分和未估调用；时段完全没有调用与有调用但无法估价分别展示。保留现有 `asm cache --by day` 的自然日与 Usage 04:00 用量日边界，在对账时使用相同起止时刻。
5. 新增依赖：zstd 解码。用 `zstd` crate（C 实现，`rusqlite` 的 bundled 构建已经需要 C 工具链）；纯 Rust 的 `ruzstd` 解码更慢，冷建索引要解几 GB，不选；本期量过冷建耗时后可以重新评估。

### 实施与验证

- [x] U1：BDD 先写手算向量、相同 token 的两次真实调用、跨 04:00、回合内换模型、记录早于 `turn_context`、缺价、跨 272k 档与写缓存。增加 fork 的继承累计、父子顺序颠倒、明文读到一半后变压缩、相同响应两入口并发写及部分提交重试。
- [x] U2：从已有 v1 账本与两个索引的副本升级，含仅留在旧账本的 Claude 调用；比对升级前后 Claude 每日金额与响应键。用 Codex 数据验证收藏/删除/压缩/归档/重建后的响应集合和总量，验证已安装的版本仍能打开旧账本。
- [x] U3：用与生产解析器独立的只读脚本从冻结 rollout（明文和压缩）按 thread/response 对账，并用每条线程末尾的 `thread_token_usage` 减去继承值核对总量；单列没有逐响应记录、只有标量的线程；逐条核对样本的读量下降、明确事件与未知原因，同时跑原 Claude 缓存基准。
- [x] U4：给双来源的 Usage 过滤、曲线、Today、菜单栏、抽屉跳转与缺记录用例写逻辑/键盘测试，最后用隔离账本截图验收。
- [x] 真实数据入账并对账通过后，恢复 `mac-dev-cleanup` 的 codex 删除（`kb/next-up.md` 的对应条目）。

### 风险与待定

- 没有 `token_usage_record` 的旧版 rollout 不在范围内（[总计划](index.md)「数据边界」），遇到时只显示标量总量。
- 线程在入账前被 `codex delete`，用量就丢了。本机的删除一步已暂停到本期完成；其他机器上没有这个保护，账本只能覆盖 ASM 扫描过的线程。
- 冷建索引要解压并读完全部 rollout（本机压缩后 750 MB、明文 1.5 GB）。本期量冷建耗时；过慢时把 Codex 用量的首次读取放到列表出来之后的后台阶段。

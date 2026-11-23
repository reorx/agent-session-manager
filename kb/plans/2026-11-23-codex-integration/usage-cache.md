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

会话表与 Metadata 显示可核实的输入、缓存命中、输出、上下文与模型；Cost 按模型和用量展示 API 等价估价，并支持已知价格模型的费用比较。模型没有价格时照常看 token。用量可按来源、项目、Kind、模型与时段核对，Today 仍从本地 04:00 开始；通过 Usage 抽屉可回到对应会话。父子会话合计一次，重复读取、收藏、归档或重建均不会增加历史消费。

### 读懂缓存表现

能查看缓存读入量、可计算的命中率，以及有证据的命中变化和对应回合。原因、重建花费或缓存时长缺乏依据时显示未知。按 API 价格估算的金额有明确标识；部分调用无法估价时，合计说明覆盖范围。

### 验收标准

- U1 用可手算的混合模型、重复事件、父子会话和跨 04:00 的样例，对齐会话详情、Today、Usage 与缓存检查。
- U2 删除原件、重建索引和两个入口分别刷新后，历史用量保留且只计一次；缺价格用量保留，合计不会把未知金额显示为免费。
- U3 缓存变化能定位到有依据的回合；有命中但缺失效证据时，仍可读命中统计并看见诊断限制。
- U4 在 Usage 内按来源下钻，抽屉及会话表均定位正确；缺记录时仍可查用量。

## Tech Design

### 用量证据与去重

在 2026-11-23 审计的 194 个现存 rollout 中，每个都有逐响应记录和 token_count。共读到 31,225 条 `token_usage_record` 和 31,373 条 `event_msg.token_count`。把逐响应向量与随后遇到的 token_count.info.last_token_usage 比较，30,992 对相同，233 对不同。这个比对不能证明两条就是同一次调用，足以排除「两种各加一次」或「按 token 值相等去重」的算法。

| 证据 | 入账规则 |
|---|---|
| `token_usage_record` | `usage` 是候选逐响应量；`thread_token_usage`、`turn_token_usage` 用于对账。以实际执行 thread_id 和 response_id 唯一标识调用，时间取记录时间，模型取当时同线程同 turn 的上下文。重复读用 upsert。缺模型保留原始 token 与时间。 |
| 仅旧式 token_count | 先用版本样本验证 last 与累计的关系。以同一线程同一连续段内累计值的正向变化确认新调用，以已验证的 last 分解明细；重复快照无新增，限额通知及空 info 跳过。初始累计可能继承父线程；不能确认单次调用时只保留可核实总量与覆盖说明。负差、压缩重置、回退、缺维度不跨段相减。 |
| 混合或后来出现更强证据 | 在每个有明确边界的响应/区间优先采用逐响应记录，双表示区间的快照只对账。旧格式用来源线程、稳定事件序号及段标识定位，保存出处，以便后到的 response_id 替换同一逻辑调用。重放和升级要在同一事务中完成别名合并与汇总刷新；不能可靠对齐的重叠区只保留可证明的一份。 |
| SQL 投影或仅元数据 | 本机 thread_items 能恢复文字；状态库的 `threads.tokens_used` 仅是线程标量。可单列带来源的「客户端记录总量」；缺逐调用证据时不分摊到小时、模型或账单。之前已进账的逐调用照常计入。 |

子线程用 state 的 spawn 边或 rollout 的明确 parent_thread_id 关联；源表里实测有 22 条 spawn 边。root_turn_id 可跨线程，不能作响应主键。账本分别保存执行线程和费用汇总所属主会话，按调用主键聚合一次；父会话含子调用，独立子行可查看自身明细并注明已计入父会话，表格合计和 Usage 按唯一调用算。父线程后到或归属纠正只改归属和受影响的小时桶。缺父关系时保留独立用量，待关系出现再归组。fork 继承的是可读历史，父前缀和初始累计值不进入子线程新增消费。

### 计价、窗口与诊断

- 依据具体模型、实际 model_provider、可证实的计价档及核实日期登记价格。公共 OpenAI API 的同模型等价价用于显示估算；第三方同名模型、未公布的型号或缺适用费率返回未知。保留原始模型名，扩展 `pricing.rs` 的 normalize / resolve / price_tokens 和 `cost.rs::compare`；主模型仍按可确定花费最高者，有未知部分时标明，完全无价格时另显实际使用模型。定价改动提升索引版本，账本按原始 token 重新估算。[OpenAI API 价格](https://openai.com/api/pricing/)
- 输入总数已包含读缓存。对有独立写缓存且语义已核实的记录，普通输入 = input_tokens − cached_input_tokens − cache_write_input_tokens；命中率分母为 input_tokens。reasoning_output_tokens 是输出明细，不二次累加。保留缺字段与显式 0 的区别，遇到相互矛盾的分量保留原始数据并标明无法细分。按模型核实是否单独计写缓存，不把 Codex 写缓存放进 Claude 的 5 分钟或 1 小时桶。例：输入 1,000，读 600，写 100，输出 200（含推理 80），则普通输入 300、Hit 60%、输出按 200 计。换模型只重算可映射的 token 桶，目标单价/语义缺失时不报完整金额。[OpenAI 提示缓存说明](https://developers.openai.com/api/docs/guides/prompt-caching/)
- Ctx 用最后一次主线程可确认的上下文占用及当时有效窗口，peak 取主线最大值；分清单次输入、压缩后的上下文统计与整个线程累计。对读本地 `turn_context`、`token_count.info.model_context_window`、`session_meta.context_window` 和 `models_cache.json` 可用字段，优先逐回合明确值，再参考匹配模型目录。分子分母口径不明时显示已知量，比例未知。
- `claude/cache.rs::CacheTracker` 的祖先比较、阈值、TTL 和原因已有 Claude 审计基准。Codex 另做诊断：展示可核实的每次输入、命中和写入；对同一主线程、可比模型与连续上下文，较上次少读至少 10k 时给出「缓存读取下降」的量与位置，作为排查入口。出现明确的换模型/压缩事件可列为相邻观察；缺直接证据时原因未知。只有来源证据支持的重建、成本及因果才计入相应字段。混合来源的 `asm cache` 分列 Claude 重建与 Codex 可诊断覆盖数，零次与无数据分开。未进入来源记录的请求设置、TTL 不从时间差补算。

### 存储与界面

1. `index/schema.sql` 的 api_usage、session_model_usage、cache_calls/cache_breaks 与 `model.rs` 现有 Tokens/UsageRow 假定 Claude 字段。保留旧读取契约，新增 Codex 响应明细和来源专属字段（计价来源、执行/归属线程、证据类型、可空写入/推理、可用维度与调用位置），通过统一的会话汇总写回列表。给 Codex 的缓存观察独立的语义，`index/cache_query.rs` 在查询时组合；详情使用同一套比较逻辑。
2. 既有 `usage-ledger.sqlite` v1 被已发布的 app 与开发 CLI 共用，旧版遇到高版本会拒绝打开。把 Codex 持久明细放到索引旁 **usage-ledger-codex.sqlite**，按独立版本管理，app 与 CLI 共用。两个账本逻辑上合成一个 Usage 数据集。Codex 存响应事实、来源身份、归属边和小时汇总；Claude v1 格式及主键继续保留。P1 起就把 ledger.rs 的 batch、元数据和重建前 salvage 按来源隔离，避免 Codex 元数据混入旧账本；P3 再接入 Codex 写入。为共用库的旧版程序保留单独的旧索引路径或在升级场景中验证，重要的是验证旧版仍能读自己的账本。
3. 事务顺序为写对应来源账本再提交可重建索引；两个账本是独立连接，部分已提交而后一步失败时，下一次扫描按稳定键重试。更新归属与刷新该来源的小时汇总在同一账本事务里完成。禁止因索引重建、源文件消失或读取到低质量来源而删除持久调用。来源账本遇锁沿用 ScanSkipped/CLI busy；真正错误保留来源，不得触发删另一份库。备份、损坏隔离与重建前 salvage 分别测试。
4. `core/usage.rs` 的 UsageFilter、Totals、active_sessions 及固定五个模型槽，与 `app/src/{usage_view,usage_chart,usage_drawer,drilldown,cost_tab,resident}.rs` 一起更新。来源可筛选，会话身份随抽屉/Active 集合传递；图例按所选范围中的模型分组并保留其他合计。全局状态栏/菜单栏 Today 仍显示两来源当天总计，Usage 内的过滤卡片显示选中范围。金额有缺口时标注已估部分和未估调用；时段完全没有调用与有调用但无法估价分别展示。保留现有 `asm cache --by day` 的自然日与 Usage 04:00 用量日边界，在对账时使用相同起止时刻。

### 实施与验证

- [ ] U1：BDD 先写手算向量、旧式连续计数/重置、混合事件、相同 token 的两次真实调用、跨 04:00、模型变化、缺价与写缓存。增加 fork 前缀、父子顺序颠倒、相同响应两入口并发写及部分提交重试。
- [ ] U2：从已有 v1 账本与两个索引的副本升级，含仅留在旧账本的 Claude 调用；比对升级前后 Claude 每日金额与响应键。用 Codex 数据验证收藏/删除/归档/重建后的响应集合和总量，验证旧版打开旧账本。
- [ ] U3：用与生产解析器独立的只读脚本从冻结 rollout 按 thread/response 对账；单列只有快照/只有标量的覆盖率，逐条核对样本的读量下降、明确事件与未知原因，同时跑原 Claude 缓存基准。
- [ ] U4：给双来源的 Usage 过滤、曲线、Today、菜单栏、抽屉跳转与缺记录用例写逻辑/键盘测试，最后用隔离账本截图验收。

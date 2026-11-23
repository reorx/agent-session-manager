---
created: 2026-11-23
tags:
  - codex
  - agent-session-manager
  - plan
---

# asm、skill 与双来源整体验收

## PRD

本期对应[总计划](index.md) P4，依赖 [P0](provider-identity.md)、[P1](sessions.md)、[P2](conversation-search.md) 和 [P3](usage-cache.md)。

### 从 agent 完成同一件事

让 Claude 或 Codex 使用 asm skill，不知道来源时跨两者搜索，知道来源时可以限定。按项目和关键词找到会话，读指定回合、查看项目与用量、解释缓存、给出可用的恢复命令。命令行和桌面能对同一命中、同一段时间的用量给出一致解释。沿用既有自动化能使用的 Claude 命令与输出。

### 验收标准

- C1 两个客户端分别完成「找到另一个来源的那次对话」和「解释最近的缓存命中」；能排除正在提问的会话，能区分 ID 歧义。
- C2 混合项目、仅单一来源、压缩、归档与收藏、未知用量在文本与机器可读输出中有一致的意义；旧 Claude 脚本回归通过。
- C3 在固定混合数据上记录启动、扫描、搜索和打开详情的性能，核对 Claude 的结果和响应速度。

## Tech Design

### 命令契约

先改 `skills/asm/references/cli.md`（参数、默认值、JSON、错误及实例），再动 `crates/core/src/bin/asm/`。读取 Codex 的目录参数 `--codex-dir DIR` 为全局根配置；来源筛选 `--provider claude|codex` 作用于支持的查询命令，省略即查两者。以下均为拟实现契约。

| 命令 | 接入方式与兼容约定 |
|---|---|
| `search`、`projects` | 跨来源检索和按真实路径分组，保留 TERM、范围、--in、--tool、--same-message、时间与排序。会话结果带 provider 和原始 ID，项目结果给两种来源的计数。--provider 应先于 limit、统计及前缀匹配生效。 |
| `session`、`transcript` | 原始 ID 或唯一前缀跨源解析；歧义列出来源、ID、项目，用户加 --provider 即可。transcript 还支持文件路径：Claude 记录文件和 ASM 快照按内容识别；给的是 Codex rollout 路径时，从首行取线程 ID 再按 ID 读取，因为 Codex 的对话只从历史库读（[P2](conversation-search.md)）。来源选项与路径冲突报参数错误。按 ID 能直接定位到 Claude 记录文件、Codex 历史库或快照。保留现有直接读取且不建 ASM 索引的路径，以及 --outline / --turns / --grep / --thinking / --tools / -o 不覆盖文件等规则。 |
| `cost`、`cache` | 总览、指定会话、--as、--windows 与分组沿用各自时间及过滤规则，表示估价及不支持的维度。cost --compare 只在有客户端对照金额的记录上比较，给出缺数据数；cache 聚合的调用与下降/重建解释见 [P3](usage-cache.md)。 |
| `favorite`、`unfavorite`、`favorites-dir` | 前两者同样解析来源及歧义，--yes 原语义保留。迁移目录同时处理两种命名空间，按来源保留重复检查与失败恢复。 |
| `index`、`stats` | index 刷新/重建配置的两根并报告每源数量，stats 可按来源解释索引与缺记录数量。查询范围不改 index 根签名；--no-scan、写锁等待、首次建库与重建期间的旧约定仍适用。 |
| `list`、`search-old`、`session-old` | 固定 Claude 的 Python 兼容入口，索引模式也在查询时限定 Claude，选会话、排除、排序、文字格式与退出码保持逐字基准。跨来源通过上面的 agent 命令访问。 |

`agent.rs::excluded_session` 现只读 CLAUDE_CODE_SESSION_ID；本次运行环境能读到 CODEX_THREAD_ID。按来源排除实际调用线程，嵌套环境两变量均在时按来源各排除其明确标识，并在 meta 里说明。保留原有 `meta.excluded_session` 的旧字段，扩充带来源的列表；显式 `session ID`、`transcript ID`、缓存单会话沿用既有规则。字段缺失不按 cwd、mtime 猜当前会话。`--include-self` 恢复被排除项。所有需要 ID 的命令共用解析器及结构化错误；歧义不能默选最新一条。

### skill 与发布边界

- `bin/asm/{agent,main,search,session,projects,cache,cost,manage,old,spec}.rs` 与 `bin/support/transcript.rs` 使用 core 的来源、公用读取及用量 API；展示的 ID 保持原生形式，机器结果以 provider + id 引用。TTL、费用比较与缓存建议按实际来源生成。
- 更新英文 `skills/asm/SKILL.md`、`references/{cli,finding-sessions,cache-health}.md` 和 README 的 CLI 段；预检以新选项是否存在判断能力。沿用 `.claude/skills/asm`，为 Codex 工作区提供 `.agents/skills/asm` 指向同一 skill，在两个新会话中检验可发现性。无需为这个功能提前实施旧路线图中的 CLI 打包或可插拔索引。
- 先以 fixture 根运行命令，再使用只读源数据副本、临时 ASM 索引及账本。旧命令必须按既有规则运行 `make parity`。CLI 的滚动天数/本地午夜和 Usage 的 04:00 分日各自保留；费用跨入口验收用同一时区、同一明确区间、同一过滤。

### 实施与验证

- [ ] C1：先为上述入口写 CLI 行为用例，覆盖默认混查、来源过滤和同 ID/同前缀、当前线程排除与 --include-self、退出码和 JSON。为 transcript 增加直接路径（含 Codex rollout 路径）、历史库、快照与数据库不可用用例。执行 `bin/asm/spec.rs` 规范覆盖测试。
- [ ] C2：扩展 skill 并在新的 Claude、Codex 会话中各运行两项任务。记录所用命令、命中回合、来源、恢复命令、诊断证据及和 GUI 的核对。对旧命令逐字比较；对历史原件已删、缺费用的会话确认 agent 能说明哪些数据可查。
- [ ] C3：开工前固定 Claude-only、Codex-only、混合三套输入，记下线程数、文件/历史库字节数、最大会话与已索引消息数。在基线提交和最终提交分别用 release、同机、相同冷热缓存条件测启动、无变化/单线程续写扫描、20 个筛选/排序操作、相同查询的 FTS/正则、最大的 Claude 会话和最大的 Codex 会话首帧。Codex 正则搜索的方案和基准取自 P2 的实测记录。记录中位数及慢尾，记录文件/数据库读量；单个活跃线程追加不能退化为每次解码整个语料。
- [ ] 对照[产品性能目标](../../docs/product-prd.md)：热启动 <300ms、过滤/排序 <16ms、FTS <100ms、正则 <500ms、基准大记录详情首帧 <200ms；标明基准规模与冷读慢尾。混合语料按实际大小另报，历史基线本就超标的场景列出前后数字及原因。确认核心响应目标和 Claude-only 无新增可复现回退后再验收。
- [ ] 依次执行最终 `make test`、`make parity` 与真实数据对账。实机步骤遵守仓库的桌面验收规则，使用隔离的两源、状态、索引、账本、收藏根；修改布局后同时校对 `scripts/screenshot-clicks.sh` 坐标。截图覆盖 Default All、单来源、Codex 命中、压缩与仅历史的行、Usage 抽屉和不可估价展示，最后退出测试实例。

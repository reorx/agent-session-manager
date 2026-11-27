---
created: 2026-11-24
tags:
  - agy
  - antigravity
  - agent-session-manager
  - plan
---

# asm、skill 与三来源整体验收

## PRD

本期对应[总计划](index.md) P4，依赖 [P1](sessions.md)、[P2](conversation-search.md)、[P3](usage-cache.md) 以及 [Codex P4](../2026-11-23-codex-integration/cli-parity.md) 建立的多来源 CLI 与 skill 契约。

### 从任意客户端完成同一件事

在 Claude Code、Codex 或 `agy` 任意客户端里让 agent 使用 `asm` skill：

- 不知道来源时默认跨三种来源搜索，知道来源时可用 `--provider agy`（或 `claude`、`codex`）限定；
- 能按项目、时间与关键词找出目标 `agy` 会话，查看会话详情卡片，按大纲、回合范围或关键词阅读对话，导出精简 TXT，收藏或取消收藏，核对费用与缓存表现，并给出可直接执行的 `agy --resume` 恢复命令；
- 在 `agy` 会话内执行搜索等列表类命令时，默认自动排除正在提问的当前 `agy` 会话（可用 `--include-self` 显式包含）；
- 原始 ID 或短前缀跨三种来源解析，发生来源间碰撞或前缀歧义时列出候选的来源、ID 与项目并提示用户用 `--provider` 指定，绝不静默选错；
- 桌面端与 `asm` CLI 对同一会话、同一命中、同一时段的用量与缓存统计给出一致解释；既有面向 Claude 的旧兼容命令（`list`、`search-old`、`session-old`）保持逐字兼容不变。

### 验收标准

- **C1** 在 `agy` 新会话中通过 skill 自主完成「跨源找回 Claude 或 Codex 的某次讨论并给出恢复命令」以及「解释近期缓存命中与用量」；同时在 Claude / Codex 会话中找回 `agy` 对话。当前运行会话被正确排除，ID 碰撞按预期报歧义。
- **C2** 在三来源混合项目、仅单一来源、无正文日志、仅历史、收藏快照与含未计价模型的场景下，文本输出与 JSON 输出语义一致，既有 Claude 兼容脚本比对全部通过。
- **C3** 在固定的三来源混合真实数据副本上实测并记录启动、无变化与单会话追加扫描、筛选排序、全文与正则搜索及打开最大会话的首帧耗时，确认达到产品性能目标且 Claude / Codex 无新增可复现回退。

## Tech Design

### 现状

- `crates/core/src/bin/asm/main.rs` 负责 CLI 参数解析（`Cli`、`Cmd`）、构建 `App` 与 `Indexer`；`crates/core/src/bin/asm/spec.rs` 有自动化测试断言所有子命令和参数都已在 `skills/asm/references/cli.md` 中成文。
- 按 [Codex P4](../2026-11-23-codex-integration/cli-parity.md) 交付后的契约：`asm` 已具备全局 `--codex-dir`、`--provider`、跨来源 ID / 前缀解析与歧义报错、结构化 JSON 输出，以及 `agent.rs::excluded_session` 按环境变量排除当前会话（`CLAUDE_CODE_SESSION_ID`、`CODEX_THREAD_ID`）。
- 仓库内的 `.claude/skills/asm` 和 Codex P4 增加的 `.agents/skills/asm` 指向 `skills/asm/`；实测 `agy` 的定制发现机制（`agy-customizations` 规范）原生扫描工作区内的 `.agents/skills/*/SKILL.md`。
- 运行在 `agy` 会话内的子进程环境变量包含 `ANTIGRAVITY_CONVERSATION_ID`（本机实测确认）与 `ANTIGRAVITY_APP_DATA_DIR`。

### 方案

先修改 `skills/asm/references/cli.md` 契约，再同步实现 `crates/core/src/bin/asm/` 与 `skills/asm/`，不改变任何既有 Claude 旧命令（`list`、`search-old`、`session-old`）的逐字输出。

#### 1. CLI 参数与命令适配

- **全局参数**：在 `Cli` 中新增 `--agy-dir DIR`（环境变量 `ASM_AGY_DIR`，默认按 `AgyDir::from_env()` 解析），作为索引根配置之一传入 `Indexer::with_agy` 与 `check_roots`。
- **来源筛选**：将 `--provider` 的枚举值从 `claude|codex` 扩展为 `claude|codex|agy`，省略时默认查询全部三种来源。

| 命令 | 接入方式与兼容约定 |
|---|---|
| `search`、`projects` | 跨三来源检索与按真实路径分组；`search` 工具扫描路径（`search/scan.rs`）加入 `agy` 的 `transcript_full.jsonl`（mmap + prefilter，遵循 `--in`、`--tool`、`--same-message`、时间范围与 `--provider`）；`projects` 计数包含三种来源 |
| `session`、`transcript` | 跨三来源按原始 ID 或唯一前缀解析；碰撞时列出每条候选的 `provider`、`id`、项目，提示使用 `--provider agy` 指定。`transcript` 支持直接传入 `transcript_full.jsonl` / `transcript.jsonl` 文件路径或 `favorites/agy/<id>/` 快照目录（按内容首行/manifest 自动识别，不建 ASM 索引），`--provider` 与路径冲突时返回参数错误（exit 2）；保留 `--outline` / `--turns` / `--grep` / `--thinking` / `--tools` / `-o` 全部选项 |
| `cost`、`cache` | 纳入 `agy` 会话与 `AgyLedger` / `agy_calls`；`cost` 标明未计价模型与调用数，`cost --compare` 仅在有客户端对照金额的来源上比较并报告缺对照数；`cache` 按 P3 口径展示 `agy` 命中率、骤降观察与可诊断覆盖范围 |
| `favorite`、`unfavorite`、`favorites-dir` | 前两者支持三来源解析与歧义报错，取消最后一份 `agy` 副本遵循 `--yes`；`favorites-dir` 迁移同时处理 `claude/`、`codex/`、`agy/` 三个命名空间 |
| `index`、`stats` | `index` 刷新/重建三个来源并分列各源计数与降级状态；`stats` 分来源报告会话数、消息数、缺正文与仅历史数 |
| `list`、`search-old`、`session-old` | 保持仅查 Claude，与 `claude_session_search.py` 逐字一致（`make parity`） |

#### 2. 当前会话排除

- 扩展 `crates/core/src/bin/asm/agent.rs::excluded_session`：在 `CLAUDE_CODE_SESSION_ID`（Claude）与 `CODEX_THREAD_ID`（Codex）之外，读取 `ANTIGRAVITY_CONVERSATION_ID` 构造 `SessionId::agy(id)`；嵌套环境下多个变量同时存在时各自按对应来源排除，并在 JSON `meta` 中完整列出；`--include-self` 恢复被排除项。

#### 3. Skill 与文档同步

- 更新英文 `skills/asm/SKILL.md`、`skills/asm/references/cli.md`、`skills/asm/references/finding-sessions.md`、`skills/asm/references/cache-health.md`：加入 `agy` 来源说明、`--provider agy`、`--agy-dir`、`ANTIGRAVITY_CONVERSATION_ID` 自动排除规则、以及无公开价模型与 `agy` 缓存骤降的解读指引。
- 确认仓库根目录 `.agents/skills/asm` 符号链接指向 `../../skills/asm`（Codex 与 `agy` 共同原生发现），无需为 `agy` 再建第三份链接。
- 同步更新 `README.md` 的 CLI 小节、`kb/docs/product-prd.md` 状态表与 `AGENTS.md` 当前状态。

### 数据变动

- 无新增表或存储格式变动；仅扩展 `asm --json` 输出中的 `provider` 取值集合（新增 `"agy"`）与 `meta` 中的排除列表和三来源统计字段（保持向后兼容，不删除既有字段）。

### 逻辑变动

- `crates/core/src/bin/asm/main.rs`：新增 `--agy-dir`，更新 `App` 持有 `agy: AgyDir`，初始化 `Indexer::with_agy` / `with_agy_favorites`；扩展 `ProviderArg` 为 `Claude | Codex | Agy`。
- `crates/core/src/bin/asm/agent.rs`：`excluded_session` 支持 `ANTIGRAVITY_CONVERSATION_ID`；恢复命令与卡片渲染调用 `session::agy_resume_command`。
- `crates/core/src/bin/asm/{search,session,projects,cache,cost,manage}.rs` 与 `crates/core/src/bin/support/transcript.rs`：全链路贯通 `Provider::Agy`、`Reader::AgyTranscript`、`ExportSource::Agy`、`agy::snapshot`。
- `crates/core/src/search/scan.rs`：`asm search` 搜工具或 `--regex` 时并行扫描 `agy` 的 `transcript_full.jsonl`。
- `crates/core/src/bin/asm/spec.rs`：运行并更新规范一致性断言。

### 实施步骤

- [x] 先更新 `skills/asm/references/cli.md`，明确 `--agy-dir`、`--provider agy`、直接文件路径规则、`ANTIGRAVITY_CONVERSATION_ID` 排除、未计价与缓存观察输出格式。
- [x] 为三来源混查、`--provider agy`、三来源同 ID / 前缀歧义、`ANTIGRAVITY_CONVERSATION_ID` 自动排除与 `--include-self`、`transcript` 直接路径/快照、收藏与迁移、退出码和 JSON 编写 CLI 行为测试（C1、C2）。
- [x] 实现 `crates/core/src/bin/asm/*`、`support/transcript.rs`、`search/scan.rs` 改动，跑通 `spec.rs` 规范测试与全部 `cargo test`。
- [x] 更新 `skills/asm/` 其余文档与 `README.md`，确认 `.agents/skills/asm` 可被 `agy` 新会话自动发现，并分别在 `agy`、Claude、Codex 新会话中跑通端到端验收任务（C1）。
- [x] 在固定的 Claude-only、Codex-only、Agy-only 与三来源混合冻结副本上用 release 构建实测性能基准（热启动、无变化与单会话追加扫描、筛选排序、FTS、正则、最大会话首帧），确认达到产品目标且无回退（C3）。（2026-11-27：`asm index` / `stats` 汇总变慢已修，见 `kb/sessions/2026-11-27-agy-p4-stats.md`；Claude 最大会话首帧中位数多 11–21 ms、仍远低于 200 ms，原因未定位，用户叫停带窗口的测试后接受，见 `kb/sessions/2026-11-27-agy-p4-verify.md`「C3」）
- [x] 执行最终 `make test`、`make parity`、桌面三来源实机截图验收（隔离目录，覆盖 All / Antigravity 单选 / 命中跳转 / 无正文与仅历史 / 收藏 / Usage 抽屉 / 未计价提示，检查 `scripts/screenshot-clicks.sh` 坐标），最后同步 `kb/docs/product-prd.md` 与 `AGENTS.md`。（`screenshot-clicks.sh` 的真点击没测：坐标在 Usage P3 时就偏了，`kb/next-up.md` 有条目，agy 没移动控件）

### 测试与验证

- **C1**：CLI 集成测试覆盖 `ANTIGRAVITY_CONVERSATION_ID` 排除与冲突 ID 报错；实机在 `agy` 新会话与 Claude / Codex 会话中各执行跨源找会话与缓存解释任务，记录命令、命中、恢复命令与 GUI 一致性。
- **C2**：fixture 与冻结真实数据对比文本与 `--json` 输出；跑 `make parity` 验证 `list`、`search-old`、`session-old` 与 Python 基准逐字一致。
- **C3**：同机同缓存条件下对比接入前基线与最终提交的 release 耗时（热启动 < 300ms、筛选排序 < 16ms、FTS < 100ms、正则 < 500ms、大记录首帧 < 200ms），结果归档至 `tmp/` 并在验收总结记录。

### 风险与待定

- `agy` 终端内若通过 `agy` 子代理（`invoke_subagent`）运行 `asm`，其 `ANTIGRAVITY_CONVERSATION_ID` 为子代理自身 ID，排除的是该子代理会话而不是父会话——符合预期（与 Claude/Codex 行为一致），需在 `finding-sessions.md` 说明。
- 若本机同时存在 Codex 与 `agy`，`make install-cli` 后需确认全局 `~/.local/bin/asm` 已更新为包含三来源的 release 副本再做跨客户端实机 skill 验收。

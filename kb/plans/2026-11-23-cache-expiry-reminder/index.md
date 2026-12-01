---
created: 2026-11-23
tags:
  - prompt-caching
  - cache-ttl
  - menubar
  - notification
  - herdr
  - agent-session-manager
  - plan
---

# 缓存快过期提醒：常驻菜单栏提醒运行中会话的缓存快过期，并自动保温

## PRD

### 背景

用户同时开着几十个 Claude Code 会话（实测 45 个进程，都在 herdr 里），常离开一会儿。Claude Code 的提示缓存闲置超过有效期（TTL）就失效，回来发下一条消息要把整段上下文重写一遍：慢，还耗额度。订阅额度内主对话 TTL 是 1 小时，超额改用付费额度后降到 5 分钟，subagent 一直是 5 分钟。

近 60 天真实数据（`tmp/2026-11-16-cache-break-accuracy/cache-break-ref/after.tsv`）：因闲置导致的缓存重建 490 次、重写 8,600 万 token；其中回来时过期不到 1 小时的 115 次、1,870 万 token（约合 API 价 $300），是提醒和保温最可能挽回的部分。Claude Code 自带的「闲置压缩」会在 1 小时 TTL、上下文 ≥ 20 万时赶在过期前压缩对话，本机 455 条记录实测它在最后一次主线请求后 54.00–55.97 分钟开始；但压缩丢细节，对 20 万以下的会话也不起作用。应用常驻菜单栏，适合承担这件事。

### 目标

1. 缓存快过期时用户能及时知道，并一键回到那个会话。
2. 用户来不及回来时替他保温（最多 3 次），3 次之后交给 Claude Code（大会话被闲置压缩，小会话让它过期）。保温默认关。
3. 用户随时能在菜单栏看到哪些会话的缓存还热、还剩多久。

### 共用的概念

- **只管 Claude Code**：Codex、Antigravity（agy）接入后 herdr 里有三种 agent，本功能只处理 Claude Code 的交互式会话。数据只来自 Claude 的 pid 文件，且 `entrypoint` 为 `"cli"` 或缺失；SDK 起的进程（`entrypoint: "sdk-ts"`）不提醒也不保温；herdr 的 agent 只按 Claude 会话 id 对应 pane，类型不是 Claude 的 pane 一律不碰。
- **运行中的会话**：上面这种进程还活着的会话。
- **状态**：**闲置**（这一轮结束，等用户发消息；后台 shell 还在跑也算）；**等你操作**（停在权限确认、提问上）；**在忙**（在回复或跑工具，缓存自然保持，不提醒）。
- **到期时间**：主对话最后一次得到有效响应的请求的开始时间 + 它的 TTL。subagent 不算。
- **缓存还热**：运行中、闲置或等你操作、上下文 ≥ 5 万 token、未到期。小上下文重建便宜，不提醒不保温。
- **一段闲置**：从用户自己最后一次发消息，到他下一次自己发消息。保温消息不算用户发的。
- **保温**：过期前往会话发一条固定的极短消息，让 Claude 只回 `ok`；这次请求读一遍缓存，到期时间后推一个 TTL。它在对话里是看得见的回合，花一次缓存读取（基础输入价的 0.025–0.1 倍，约为一次 1 小时重建的 1/20 到 1/80）。
- **时间点**（1 小时 TTL）：第 50 分钟提醒；第 52 分钟保温（必须早于第 54 分钟起的闲置压缩）。
- **界面文字**：菜单标签和通知按钮用英文，通知标题和正文用中文。

### 分期

两期按顺序做，各自实现、验收、合并；保温出错代价大，所以在第 1 期用过一段时间后再上。

| 期 | spec | 内容 |
|---|---|---|
| 1 | [reminder](reminder.md) | 找出缓存还热的会话；菜单栏计数和会话列表；过期前 10 分钟系统通知；一键跳回会话 |
| 2 | [keep-warm](keep-warm.md) | 保温开关（默认关）；过期前 8 分钟自动保温、最多 3 次；发送前安全检查；`Don't Keep Warm`；最后一轮通知 |

验收按两期各自的表进行，另加：应用空载开 1 小时，`ps -p <pid> -o time=` 的 CPU 时间增量小于 10 秒。

### 已定的决定

- 保温默认关，不加全机上限（用户，2026-12-01）。
- SDK 进程不纳入（用户，2026-12-01）。
- 发送前加「用户正在用」保护（用户，2026-12-01）。
- 第 2 期合并前不做 4 小时真机验证，上线后日常观察（用户，2026-12-01）。
- 推迟或砍掉的 5 项（见下）全部接受（协调者，2026-12-01，用户可改）。

### 不做的事和以后再做

- `asm live` 之类的 CLI；快过期自动发 `/compact`；会话表实时状态列（留给 M5）；会话表里特殊标记保温回合；开机自启动（应用没开着就没有提醒，第一次关窗说明框和 README 写清楚）；Codex、agy、SDK 进程；远程机器和 ET / SSH 客户端。
- 以后再做：App Nap activity token（第 1 期验收时看 tick 日志，间隔漂移再加）；单个会话的 `Keep Warm ▸` 子菜单（现在只有通知上的 `Don't Keep Warm`，合并通知没有此按钮）；第 50 分钟预读屏幕（通知只按 pid 状态和 herdr 写）；`< 2.1.300` 的旧版 Claude Code（缺主线请求就当没有缓存窗口）；保温期间不被闲置压缩的 4 小时验证。

## Tech Design

### 跨期的关键决策

1. **数据来自 pid 文件和记录文件末尾，不读索引**：索引只在扫描时更新（关窗时 10 分钟一次），读它还会和 store 线程、`asm` 抢锁。
2. **到期时间 = 最后一次有效主线请求的开始时间 + TTL**。主线请求是 `api-request` 里 `querySource == "repl_main_thread"` 的，取它的 `timestamp`；有效 = 后面跟着带 usage 的非 sidechain、非 `<synthetic>` 的 assistant 记录（失败、中止的请求服务端缓存没刷新）。TTL 看 `cacheControl` 最后一项：`ttl == "1h"` 是 1 小时；缺失（真实记录里 5 分钟从不写 `"5m"`）或 `"5m"` 是 5 分钟。闲置压缩也从这个时间点起算。否决：回复结束时间（会估晚）、pid 文件 `statusUpdatedAt`（是状态变化时间）。
3. **判断都是 core 里的纯函数**（`live/policy.rs`），状态由 app 主线程持有，便于 BDD。保温次数从记录里数，不持久化；「提醒过」「不保温」「已尝试」只在内存里，重启丢失可以接受。
4. **新开 `asm-live` 线程**（app `live.rs`）读文件、调 herdr；不碰索引和账本。
5. **herdr 走命令行**（`agent list / focus / prompt / read`），不走 socket（协议版本 22，无稳定承诺）。二进制要显式找：Finder 启动的 app 的 PATH 里没有 `~/.local/bin`。
6. **系统通知用 GPUI 自带接口**，理由见 reminder「方案」。
7. **单机、单 agent 种类**。
8. **测试不碰真实环境**：herdr 路径、轮询间隔、时钟偏移、用户活动取值都作为 `AppPaths.live: LiveConfig` 的字段注入，只有 `AppPaths::from_env()` 读环境变量；现有 `keyboard_tests` 默认不找 herdr、不起 `asm-live`。

### 模块划分

| 位置 | 内容 | 期 |
|---|---|---|
| core `live/procs.rs` | pid 文件、进程是否活着 / 被挂起、本机终端 | 1、2 |
| core `live/tail.rs` | 增量读记录末尾得 `CacheWindow`；第 2 期加闲置段和保温计数 | 1、2 |
| core `live/herdr.rs` | herdr 命令行封装；第 2 期加读屏幕和 `input_box` | 1、2 |
| core `live/policy.rs` | 缓存还热的会话、何时提醒；第 2 期加何时保温、各种通知 | 1、2 |
| core `live/mod.rs` | `LiveTracker`：拼成快照 | 1 |
| app `live.rs`、`reminder.rs`、`notify_auth.rs`、`resident.rs`、`main.rs`、`settings.rs` | 线程、文字、授权、菜单、通知点击、设置项 | 1、2 |

新增依赖只有 app 的 `objc2-user-notifications` 和 `block2`（锁成 lock 里已有版本）；core 的 `libc`、`memmap2` 已有。第 2 期的第 0 步实测可以提前做。

### 文档

各期都更新：`AGENTS.md`（线程列表加 `asm-live`、功能说明一条、环境变量 `ASM_HERDR` / `ASM_LIVE_CLOCK_OFFSET_MS`、`make dev-bundle`、当前状态）、`kb/docs/app-architecture.md`、`kb/docs/claude-session-data-format.md`（pid 文件字段与 `shell`、`entrypoint`、`cacheControl` 省略 `ttl`、闲置压缩记录）、`kb/docs/gpui-kit-guide.md`（通知与开发包）、`kb/docs/product-prd.md`、`README.md`（先读 `~/.claude/docs/GITHUB_README.md`）。

### 跨期的风险

- 依赖 Claude Code 未公开格式（pid 文件、`api-request`、屏幕布局）：解析一律宽松，认不出就当未知，结果是少提醒、不保温，不能误发。
- 只在应用开着时有效，睡眠期间也不工作。
- 保温的实机验收消耗额度，只在专门的测试会话里做。

---
created: 2026-11-23
tags:
  - prompt-caching
  - cache-ttl
  - keep-warm
  - herdr
  - agent-session-manager
  - plan
---

# 第 2 期：自动保温

总 plan 见 [index.md](index.md)，共用概念（只管 Claude Code、一段闲置、保温、时间点）直接沿用；建立在第 1 期 [reminder](reminder.md) 的会话跟踪、通知、跳转和 `LiveConfig` 之上。用户来不及回来时，替他发一条极短消息续命，同一段闲置最多 3 次（缓存合计多撑约两个半小时），之后交给 Claude Code。

## PRD

**1. 开关**：菜单里 Warm Caches 组末尾有可勾选的 `Keep Caches Warm`，**默认不勾选**，勾选状态重启后保留。取消勾选立即停止一切保温（含已排队未发出的）；关着时第 1 期行为完全不变，不往任何会话发消息。

**2. 什么时候保温**：最后一次请求后第 52 分钟（过期前 8 分钟），同时满足：开关开着；1 小时 TTL 且上下文 ≥ 5 万；状态是闲置（等你操作时往里输入会被当成对确认框的回答）；会话在 herdr 的 pane 里；这段闲置保温不到 3 次；没点过 `Don't Keep Warm`；这个周期是从头看着走过来的（应用刚启动或唤醒时才第一次看到、已过第 52 分钟的周期只提醒）；发送前的安全检查通过。

**3. 保温做了什么**：往会话提交固定消息 `[asm keep-warm] Reply with only "ok". Do not run any tools.`，Claude 回 `ok`，这一轮在终端和记录里都看得见（会话表、详情、导出里和普通回合一样，不特殊标记）。到期时间后推一小时，菜单行显示 `warmed 1/3`、`2/3`、`3/3`。花费是一次缓存读取加几个输出 token。

**4. 次数**：同一段闲置最多 3 次；用户自己发消息（不含保温消息）就开始新的一段，次数清零，`Don't Keep Warm` 失效。同一个缓存周期只尝试一次：失败、跳过、没看到新请求都不在本周期重试。

**5. 安全与失败**
- 绝不打乱会话：不回答确认框，不把用户没写完的输入发出去，不在用户正使用这个终端时发（终端在前台、该 pane 是焦点、且 10 秒内有键鼠操作）。用户在用时过一会儿再看，一直挡到第 53 分钟就放弃这个周期，菜单行标 `skipped`，不弹通知。
- 输入框里有未发完的内容：静默跳过，菜单行标 `skipped`，不弹通知，内容原样保留。
- 等你操作、不在 herdr 里：第 50 分钟的通知写明「在等你确认，无法自动保温」「不在 herdr 里，无法自动保温」（开关关着时不写）。
- 发送失败（herdr 拒绝、pane 关了、认不出输入框）或发出后 2 分钟没看到新的有效请求：本周期不再重试，菜单行显示 `keep-warm failed`，立刻补一条「自动保温失败，缓存 X 分钟后过期」，带 `Go to Session`。

**6. 通知**（保温开着时）：

| 时间点 | 通知 |
|---|---|
| 第一个周期的第 50 分钟 | 「缓存 10 分钟后过期」，多一句「2 分钟后会尝试自动保温（第 1/3 次）」；按钮 `Go to Session`、`Don't Keep Warm` |
| 第 1、2 次保温后的周期 | 不弹，只更新菜单的 `warmed N/3` 和剩余时间 |
| 第 3 次保温后那个周期的第 50 分钟 | 「已自动保温 3 次，之后不再保温」；按钮 `Go to Session` |

几个会话同时到点时合成一条，写明哪些会保温、哪些不会，不带 `Don't Keep Warm`。`Don't Keep Warm`：这段闲置不再保温，菜单行 `won't keep warm`；只对发出通知时的那段闲置有效，用户之后发过消息再点旧通知无效。

### 不做

保温次数和时间点可设置；全机保温数量上限（默认关，用户自己开）；5 分钟 TTL 保温（每 4 分钟一次，3 次只多撑 12 分钟）；不经 herdr 的保温方式；失败后自动重试。

### 验收

| 验收标准 | 自动化测试 | 实机验收 |
|---|---|---|
| 首次启动未勾选且不保温；勾选后重启仍勾选 | `settings.rs`（缺字段 → false）、GPUI（只改字段再 `persist`，真的落盘） | 开发包点两次、重启 |
| 第 50 分钟通知，第 52 分钟出现保温和 `ok`，`warmed 1/3`，剩余回到约 60 分钟 | `policy.rs`、`tail.rs` | 测试会话 + `ASM_LIVE_CLOCK_OFFSET_MS=2_940_000`（假时钟快 49 分钟，每周期实际约 3 分钟到保温点） |
| 依次保温 3 次，第 2、3 次前无通知，第 3 次后收到「之后不再保温」，此后不再发 | `policy.rs` | 同上，3 轮加最后一次通知约 10 分钟 |
| 用户发消息后从 `1/3` 重来 | `tail.rs`、`policy.rs` | 在测试会话里发一条 |
| `Don't Keep Warm` 本段生效、下段恢复；点旧闲置段的按钮无效 | `policy.rs`、GPUI（模拟按钮） | 点通知按钮 |
| 等你操作、不在 herdr 都不保温并写明原因 | `policy.rs` | 让会话停在确认框上 |
| 有草稿：不保温、草稿原样、无失败通知 | `input_box`、`policy.rs` | `herdr pane send-text` 放草稿，读屏幕确认 |
| 用户在用不发；离开后同周期下一次检查才发；一直在用到第 53 分钟放弃并标 `skipped` | `policy.rs`（注入用户活动）、`asm-live` 检查测试 | 假时钟下保持测试 pane 在焦点并操作键鼠 |
| 失败后不重试：关掉 pane 触发保温，标 `keep-warm failed`、有通知，到过期前不再尝试 | `policy.rs`（周期状态）、假 herdr 错误 | 关掉测试 pane 后等到第 52 分钟 |
| 应用在第 53 分钟才启动：只提醒不保温，通知用实际分钟数 | `policy.rs` | 假时钟偏移 52 分钟以上时启动 |
| 关开关后不再保温 | `policy.rs`、`asm-live` 检查测试 | 开发包取消勾选 |

实机验收只用专门开的测试会话；`herdr pane send-text` 只发到测试 pane，不是全局按键。

## Tech Design

### 需要先知道的事实

- `herdr agent prompt <TARGET> <TEXT>` 提交一条 prompt，agent 处于 blocked 时拒绝（`agent_blocked`）；`herdr agent read <TARGET> --source visible --lines N` 的屏幕文字在 `result.text`。两次调用之间用户可能切进 pane 打字。Ctrl+Z 挂起 Claude 后 herdr 仍保留原 agent 身份，`idle` / `done` 不保证它在前台。
- Claude Code 屏幕（2.1.321）：输入框夹在两条 `─` 横线之间，以 `❯` 开头，空时只有 `❯`；横线下是状态栏，vim 模式最后一行带 `-- INSERT --` / `-- NORMAL --` 等。本机 `settings.json` 用 `editorMode: "vim"`、`tui: "fullscreen"`。
- 闲置压缩：1 小时 TTL、上下文 ≥ 20 万（`CLAUDE_CODE_IDLE_COMPACT_MIN_TOKENS`）时默认开；`"idleCompaction": false` 可关（关后满 3 次的会话下一段闲置照常过期，不影响本设计）；455 条记录显示它在最后一次主线请求后 54.00–55.97 分钟开始，留下 `system/informational`「Compacted while idle…」和 `trigger: auto` 的 `compact_boundary`。
- 经 herdr 提交的 prompt 在记录里是普通用户输入，会被 `opens_turn` 当作回合；用户输入常带包裹标签或前导空白（约 8%），所以认保温回合前要先过 `claude/clean.rs::clean_prompt`。

### 关键决策

1. **第 0 步先实测、后写代码**（见实施步骤 0）。
2. **发送前必须证明输入框为空**：`input_box(screen) -> InputBox { Empty, Draft, Unknown }`。分隔线 = 整行去空白后几乎全是 `─` 且长度 ≥ 10；最后一对分隔线之间只有一行、去掉 `❯` 和空白后为空才是 `Empty`；有别的内容是 `Draft`；认不出是 `Unknown`；状态栏有 vim 的非插入模式（`-- NORMAL --` / `-- VISUAL` / `-- REPLACE` 等，只放行 `-- INSERT --` 或没有模式行）也是 `Unknown`。否决：只看 `agent_status`（看不出草稿）。
3. **固定保温文字**，`TailState` 用 `clean_prompt(text).trim_start()` 是否以 `[asm keep-warm]` 开头认回合。认不出会让次数清零、无限保温，所以有测试：带标签、带前导换行的保温文字照样认出。否决「ok?」之类（认不出，也拦不住 Claude 顺手做事）。
4. **第 52 分钟**：每 15 秒轮询，最晚 52:15 发出，离第 54 分钟的压缩至少还有约 1.5 分钟；已压缩的会话 `CacheWindow` 为 `None`，自然不再保温。
5. **校验靠记录**：发送时 `Sent` 带 `request_ms_before`，之后快照里同一会话的 `request_ms` 大于它才算成功，2 分钟没看到记失败（超时用同一个 `now_ms`）。不拿发送时间和记录时间戳比：验收时 `now_ms` 带偏移。
6. **周期状态机放在 `policy.rs` 的纯函数里**：`cycles: HashMap<会话, (request_ms, CycleState)>`，`CycleState { Late, InFlight, Sent(Pending { sent_ms, request_ms_before }), Skipped, Failed }`；`user_skipped: HashSet<(会话, 闲置段)>` 记 `Don't Keep Warm`。
   - 周期首次被看到时剩余已不足 8 分钟 → `Late`（只提醒）。
   - 快照带「用户活动」（`UserActivity { idle_secs, terminal_frontmost }`，由 `LiveConfig` 注入的函数取）和各 pane 的 `focused`；「在用」= 终端在前台 ∧ pane `focused` ∧ `idle_secs < 10`。`tick` 在剩余 ≤ 8 分钟、条件都满足、用户不在用时记 `InFlight` 并发 `KeepWarm`；在用就什么都不记，下个 tick 再看；剩余 ≤ `GIVE_UP_AT`（7 分钟）还没发出则记 `Skipped`。`GIVE_UP_AT` 只作用于尚未 `Sent` 的周期，不会改掉等 Claude 回复的 `Pending`。
   - 一个 `request_ms` 只会有一次 `InFlight`，所以失败后不会每 15 秒重试。
   - `keep_warm_result(session, request_ms, Result<sent_ms, SkipReason>)`：`Ok` → `Sent`；`UserActive`（发送前复核撞上竞态）→ 周期匹配且剩余 > `GIVE_UP_AT` 就清掉 `InFlight` 允许下轮再试，否则 `Skipped`；`Draft` → `Skipped`；其他 → `Failed` 并发 `Failed` 通知。结果带 `request_ms`，周期已变的旧结果丢弃。
7. **发送前五项检查**由 `asm-live` 在发送那一刻**当场**做，按顺序，任一项不过都不发：
   1. 与主线程共享的 `Arc<AtomicBool>` 开关仍开；
   2. 重读 pid 文件：进程活着、没被挂起或不在前台进程组（`is_stopped`）、`sessionId` 没变、状态仍闲置、记录尾部 `request_ms` 仍是计划的那个周期；
   3. 重读 `agent list`：该 pane 的 agent 是 Claude、`agent_session.value` 仍是这个会话、`agent_status` 为 `idle` / `done`（挡住用户 `/clear`、`/resume`、改开别的 agent）；
   4. 用刚读到的 `focused` 和当前用户活动再判一次「在用」，撞上就回 `UserActive`；
   5. `read_screen` 得 `Empty` 后立刻 `prompt`。
   用户在 `read_screen` 与 `prompt` 之间开始打字的窗口无法完全消除，只能压小。
8. **「在用」的取值**：终端是否前台用 `NSRunningApplication` 查 `local_terminal()` 的结果，空闲时间用 `CGEventSourceSecondsSinceLastEventType` 或 IOKit `HIDIdleTime`（步骤 0 选在 launchd 启动的 app 里能用的）。`focused` 若只表示 herdr 里选中的 pane，必须和「终端在前台」一起判，否则用户在别的应用里工作时当前选中的会话永远保不了温。
9. **挂起与前台进程组**：`is_stopped(pid)` 读同一个 `proc_bsdinfo`，`pbi_status == SSTOP`，或 `e_tpgid != 0 && pbi_pgid != e_tpgid`（防 Ctrl+G 外部编辑器、前台子 shell）。本机实测挂起时 `pbi_status == 4`，正常的 Claude 进程都满足 `pbi_pgid == e_tpgid`。

### 数据与逻辑

保温次数不另存，`TailState` 从记录里数；`Don't Keep Warm`、周期状态只在内存里。索引、账本不变，保温回合照常进索引。

**core**
- `live/tail.rs`：`CacheWindow` 加 `stretch: String`（开启这段闲置的非保温用户回合的 uuid；uuid 缺失用 `off:<字节偏移>`；一直到文件头都没有则 `"start"`）和 `keep_warms: u32`。
  - `fold` 遇到 `opens_turn` 的用户记录：`clean_prompt(text).trim_start()` 以 `KEEP_WARM_PREFIX` 开头就 `keep_warms += 1`，否则 `stretch = uuid`、`keep_warms = 0`。
  - `open` 找到缓存窗口后，若没见到非保温用户回合，用 `memmap2`（`parse.rs::map_file` 的做法）从窗口起点往前按 `\n` 逆向切**完整行**，只解析含 `"type":"user"` 且不含 `"tool_result"` 的行：遇保温回合累加 `keep_warms`，遇非保温 `opens_turn` 回合定 `stretch` 并停止。一次性开销，之后靠 `append`；无块边界问题。
  - 测试：增量等于全量，覆盖两个新字段；保温回合落在 256 KB 窗口之外；单回合超过 8 MB。
- `live/procs.rs`：`is_stopped`（决策 9）。
- `live/herdr.rs`：`read_screen(pane)`（`agent read --source visible --lines 40`）、`prompt(pane, text)`（`agent_blocked` 等错误原样带上）、`input_box(screen)`。
- `live/policy.rs`：常量 `KEEP_WARM_BEFORE = 8 min`、`MAX_KEEP_WARMS = 3`、`VERIFY_WITHIN = 2 min`、`GIVE_UP_AT = 7 min`、`KEEP_WARM_PREFIX`、`KEEP_WARM_PROMPT`。第 1 期的 `due` 扩成 `tick(entries, now_ms, activity, keep_warm_on) -> Vec<Action>`：`Notify(Notice)`（`Expiring { sessions, plan }`、`Final`、`Failed { session, reason, minutes_left }`）和 `KeepWarm { session_id, pane_id, request_ms, stretch }`。保温后的周期（`keep_warms` 为 1、2 且开着）不发 `Expiring`，`keep_warms == 3` 的周期发 `Final`。`SkipReason { Waiting, NotInHerdr, HerdrBusy, Draft, InputUnknown, UserActive, Failed(String) }`，`Draft`、`UserActive` 不发通知。`set_skip(session, stretch, bool)` 给通知按钮用。

**app**
- `settings.rs`：`ViewState.keep_warm: bool`，默认 `false`（结构体有 `#[serde(default)]`，旧 `state.json` 读出来是关）。`AppRoot` 加独立字段 `keep_warm`（同 `resident_notice_shown`），`view_state` 读它；改字段后调 `persist`，不要直接改 `self.saved`（改了就相等、不会写盘）。
- `live.rs`：快照加 `UserActivity`；`LiveRequest::KeepWarm { session_id, pane_id, request_ms }` 按决策 7 检查，回 `LiveEvent::KeepWarm { session_id, request_ms, result }` 后立刻再 poll 一次。不在第 50 分钟读屏幕。
- `reminder.rs`：新通知文字（「2 分钟后会尝试自动保温（第 N/3 次）」「已自动保温 3 次，之后不再保温」「自动保温失败，缓存 X 分钟后过期」和各原因）；菜单后缀 `warmed N/3`、`won't keep warm`、`keep-warm failed`、`skipped`；按钮 id `go`、`skip`；tag 末尾加闲置段：`cache:<session_id>:<request_ms>:<stretch>`，`splitn(4, ':')` 解析。
- `resident.rs`：`Keep Caches Warm` 可勾选项，`toggleKeepWarm:` → `ToggleKeepWarm`。
- `main.rs`：`on_live_events` 把 `KeepWarm` 动作转成请求、`Notify` 转成通知，结果交 `keep_warm_result`；`ToggleKeepWarm` 改字段、同步共享的 `AtomicBool`、`persist`；通知里 `action_id == "skip"` 从 tag 取会话和闲置段，仅仍是当前闲置段才 `set_skip`。

### 实施步骤

- [ ] 0. **实测**（只在专门的测试会话里做，会消耗少量额度），结果写 `tmp/2026-11-23-cache-expiry-reminder/keep-warm-probe.md`，改变设计处回来改本节：
  - (a) 开测试会话（便宜模型，沿用用户的 `alwaysThinkingEnabled` 和 `effortLevel`），`herdr agent prompt <pane> "<KEEP_WARM_PROMPT>"`：记录里是普通用户回合且 `opens_turn` 为真，原始文字带不带包裹标签；回复是 `ok` 且没调工具；实际花多少 thinking / output token；会不会触发项目里的 `UserPromptSubmit` / `Stop` hook；新 `api-request` 的 `cacheControl` 是 1h、缓存读取约等于上次上下文。
  - (b) 用 `herdr pane send-text`（不带回车）放草稿：截 `agent read` 屏幕文字做 `input_box` fixture（单行、多行、空、vim INSERT / NORMAL / VISUAL、斜杠命令菜单、权限确认框）；开着 `promptSuggestionEnabled` 时灰色建议会不会被读成 `Draft`（会就评估 `--format ansi` 或写进已知限制）；看 `agent prompt` 遇到草稿时的行为（预期拼在一起发出，正是要防的）；做完清掉草稿。
  - (c) waiting 状态下 `agent prompt` 是否被拒（`agent_blocked`）。
  - (d) 选定系统空闲时间的取法并确认在 launchd 启动的 app 里能用；确认 `focused` 的含义（herdr 里选中的 pane，还是终端窗口真在前台）；确认 `NSRunningApplication` 能在 `asm-live` 线程查终端是否前台。
- [ ] 1. `TailState` 的闲置段与保温计数。
- [ ] 2. `input_box`（用步骤 0 的 fixture）。
- [ ] 3. `policy.rs` 的 `tick`、周期状态机、`keep_warm_result`。
- [ ] 4. `read_screen` / `prompt` / `is_stopped`（假 herdr 脚本测参数和错误）。
- [ ] 5. `asm-live` 的 `KeepWarm` 与五项检查（每项一个测试：开关关、用户在用、会话变了、pane 换了 agent、进程挂起、草稿）；设置项、通知按钮。
- [ ] 6. 实机验收、文档、提交。

### 风险

- `input_box` 的规则在步骤 0 实测前只是依据一次屏幕快照；屏幕格式随 Claude Code 版本变化时会返回 `Unknown`，结果是不保温并写明原因，不会误发。
- 压缩时间点来自 455 条记录；Claude Code 改得更早时，已压缩的会话 `CacheWindow` 为 `None`，只是少保一次。
- Claude 不老实回 `ok`（如 auto 模式跑工具）：步骤 0 观察，必要时改提示文字；保温回合照常计次。
- 保温回合是真实回合，会让会话的「最近活动」变成刚才，影响会话表 Updated 列和排序（`kb/known-issues.md` 已有同类问题），不特殊处理。
- 花费：开关默认关；步骤 0 实测一次保温的实际花费并记进文档，让用户打开前知道代价。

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

总 plan 见 [index.md](index.md)，其中的「各期共用的概念」（一段闲置、保温、时间点）本期直接沿用。依赖第 1 期 [reminder](reminder.md) 的会话跟踪、通知和跳转。

## PRD

### 背景

第 1 期的提醒只在用户能及时回来时有用。用户在开会、吃饭、处理别的事时，提醒到了也回不来，缓存照样过期，回来后要整段重建。

保温就是替用户发一条极短的消息续命：花一次缓存读取（约为一次 1 小时重建的 1/20），把到期时间往后推一小时。为免无人照看时没完没了地续下去，同一段闲置最多保温 3 次，合计让缓存多撑约两个半小时。之后交给 Claude Code：上下文 ≥ 20 万的会话会被它的闲置压缩处理，更小的会话就让缓存过期。

### 目标

- 用户离开 3 个半小时以内回来，缓存仍然是热的。
- 用户清楚知道应用在替他保温，能随时关掉，也能对某个会话说「这次别保温」。
- 保温绝不打乱会话：不回答确认框，不把用户没写完的输入发出去。

### 功能与交互

**1. 设置开关**

- 菜单栏菜单里新增一项可勾选的 `Keep Caches Warm`，放在 Warm Caches 组的末尾，**默认勾选**。勾选状态在重启后保留。
- 取消勾选后立即停止一切保温；已经保温过的会话不受影响，只是不再续。
- 关着时，第 1 期的提醒行为完全不变。

**2. 什么时候保温**

一个会话同时满足下面全部条件时，在最后一次请求后第 52 分钟（过期前 8 分钟）保温：

- 开关开着；
- 1 小时 TTL，上下文 ≥ 5 万 token；
- 状态是闲置。等你操作的会话不保温：这时往里输入，会被当成对确认框或提问的回答；
- 会话在 herdr 的某个 pane 里；
- 这段闲置里保温还不到 3 次；
- 用户没有对这段闲置点过 `Don't Keep Warm`；
- 输入框是空的。有用户没写完的内容，或者看不出输入框里有没有东西，都不保温。

第 52 分钟这个时间点早于 Claude Code 闲置压缩开始的时间（实测约第 54 分钟），保温后闲置计时重新开始，就不会被压缩。

**3. 保温做了什么**

- 往会话里提交一条固定消息：`[asm keep-warm] Reply with only "ok". Do not run any tools.`
- Claude 回复 `ok`，这一轮在终端和对话记录里都看得见。
- 到期时间随之后推一小时，菜单里这一行显示 `warmed 1/3`，依次 `2/3`、`3/3`。

**4. 次数和「一段闲置」**

- 同一段闲置最多保温 3 次。
- 用户自己发了消息（不是保温消息），这段闲置就结束了，次数清零，`Don't Keep Warm` 也随之失效。
- 保温消息不清零次数。

**5. 保温不成的时候**

- 不满足第 2 点任一条件的会话，按第 1 期照常提醒，通知正文写明不能自动保温的原因：
  - 「在等你确认，无法自动保温」；
  - 「不在 herdr 里，无法自动保温」；
  - 「输入框里有未发送的内容，没有自动保温」；
  - 「无法确认输入框是空的，没有自动保温」。
  - 开关关着时不写原因，和第 1 期完全一样。
- 第 50 分钟的通知按当时的情况说「2 分钟后自动保温」。到第 52 分钟发送前会再检查一遍；这时不满足了（例如用户刚在输入框里打了字），按下面的失败处理，通知里写明原因。
- 发送失败（herdr 拒绝、pane 已关闭）或发出后 2 分钟内没看到新的请求：
  - 这一轮不再重试；
  - 菜单行显示 `keep-warm failed`；
  - 立刻补一条通知「自动保温失败，缓存 X 分钟后过期」，带 `Go to Session`。

**6. 通知**

保温开着时，一段闲置里的通知变成这样（以第 1 期「第 50 分钟提醒」的时间点为准）：

| 时间点 | 通知 |
|---|---|
| 第一个周期的第 50 分钟 | 标题「缓存 10 分钟后过期」，正文多一句「2 分钟后自动保温（第 1/3 次）」；按钮 `Go to Session`、`Don't Keep Warm` |
| 第 1、2 次保温之后的周期 | 不弹通知，只在菜单里更新 `warmed N/3` 和剩余时间 |
| 第 3 次保温之后那个周期的第 50 分钟 | 标题「缓存 10 分钟后过期」，正文「已自动保温 3 次，之后不再保温」；按钮 `Go to Session` |

- 几个会话同时到点时，和第 1 期一样合并成一条，正文写明哪些会自动保温、哪些不会。合并的通知不带 `Don't Keep Warm`：要单独停哪个，到菜单里去改。
- `Don't Keep Warm`：这个会话这段闲置不再保温，菜单行显示 `won't keep warm`，缓存按原时间过期。
- 菜单里的会话行保持不变，点行就跳到会话。`Keep Caches Warm` 下面另有一个子菜单 `Keep Warm ▸`：
  - 列出这段闲置里会被保温的会话，每个前面打勾；
  - 去掉勾，就是这段闲置不保温（同 `Don't Keep Warm`）；再勾上就恢复。
  - 没有这样的会话时，子菜单是灰的。
  - 不在每一行上挂子菜单，是因为 macOS 菜单里带子菜单的项点了不触发动作，行就不能一点即跳了。

**7. 用户看到的代价**

- 每次保温在会话里多一个回合，花一次缓存读取和几个输出 token（订阅用户消耗的是额度）。
- 这些回合在会话表、详情面板、导出里和普通回合一样显示，不隐藏也不特殊标记（总 plan 已划出范围）。

### 不做的事

- 保温次数、保温时间点可设置：首版写死 3 次、第 52 分钟。
- 5 分钟 TTL 的会话保温：要每 4 分钟发一次，3 次只多撑 12 分钟，不值得。
- 不经 herdr 的保温方式：直接往终端写入，或者用 Claude Code 自己的会话间消息。
- 保温失败后自动重试。
- 总 plan「不做的事」里的各项。

### 验收标准

- [ ] 第一次启动新版本时，菜单里的 `Keep Caches Warm` 是勾选的；取消勾选后重启，仍是未勾选。
- [ ] 一个在 herdr 里、1 小时 TTL、上下文 ≥ 5 万、闲置的会话，第 50 分钟收到带「2 分钟后自动保温（第 1/3 次）」的通知，第 52 分钟（±1 分钟）会话里出现保温消息和 `ok` 回复，菜单显示 `warmed 1/3`，剩余时间回到约 60 分钟。
- [ ] 用户一直不回来：会话依次被保温 3 次，第 2、3 次之前没有通知；第 3 次保温后的第 50 分钟收到「之后不再保温」的通知；之后再没有保温消息。
- [ ] 上下文 ≥ 20 万的会话在保温期间没有被 Claude Code 闲置压缩；第 3 次保温之后约第 54 分钟被压缩（Claude Code 的行为，用来确认两者衔接正确）。
- [ ] 用户在保温过一次的会话里自己发消息后，下一段闲置重新从 `1/3` 开始。
- [ ] 点通知上的 `Don't Keep Warm` 后，这个会话这段闲置不再被保温，菜单行显示 `won't keep warm`；用户自己发过消息后，下一段闲置恢复保温。
- [ ] 等你操作的会话、不在 herdr 里的会话、输入框里有未发送内容的会话都不会被保温，通知正文写明原因。
- [ ] 输入框里有未发送内容时，那段内容原样留在输入框里，没有被发出去，也没有被改动。
- [ ] 关掉 herdr 里会话所在的 pane 后触发保温：菜单行显示 `keep-warm failed`，并收到「自动保温失败」的通知。
- [ ] `Keep Caches Warm` 取消勾选后，任何会话都不再被保温，提醒照常。

## Tech Design

跨期的决策在 [index.md](index.md)；本期建立在第 1 期 [reminder](reminder.md) 的 `LiveTracker` / `TailState` / `Reminders` / `herdr.rs` / `asm-live` 线程之上，这里只写增量。

### 现状

- **第 1 期提供的**：
  - 每 15 秒一次快照，含每个会话的状态、`CacheWindow`（`request_ms`、`ttl_ms`、`expires_ms`、`context`），以及 herdr 的 session → pane 对照；
  - `Reminders::due` 决定第 50 分钟的通知；
  - 通知点击经 `ResidentCommand` 回到主线程。
- **herdr 0.9.5 的相关命令**：
  - `herdr agent prompt <TARGET> <TEXT>`：提交一条 prompt。agent 处于 blocked 时直接拒绝（`agent_blocked`），不会送出任何输入。`--wait` / `--until` 可以等状态变化。
  - `herdr agent read <TARGET> --source visible --lines N`：返回 JSON，屏幕文字在 `result.text`。
- **Claude Code 的屏幕**（2.1.321 实测）：输入框夹在两条 `─` 横线之间，以 `❯` 开头；空的时候那一行只有 `❯`。横线下面是状态栏，最后一行在 vim 模式下带 `-- INSERT --` / `-- NORMAL --`。
- **Claude Code 的闲置压缩**：
  - 默认开着，条件是 1 小时 TTL、上下文 ≥ 20 万（`CLAUDE_CODE_IDLE_COMPACT_MIN_TOKENS` 可改）、交互式会话；
  - 在 settings.json 里设 `"idleCompaction": false` 可以关掉，关掉 feature flag 拉取时也不会运行。关掉后，保温满 3 次的会话就在下一段闲置里照常过期，本设计不受影响；
  - 本机实测 7 次（`~/Code/scripts` 下的会话，10–11 月）：compact_boundary 写在最后一次主线请求后 54.5–55.3 分钟，`durationMs` 31–77 秒，所以压缩**约在第 54.0 分钟开始**；
  - 记录里留下 `system/informational`「Compacted while idle, before the prompt cache expired」和 `trigger: auto` 的 compact_boundary。
- **回合**：`transcript.rs::opens_turn` 只认用户自己输入的回合。经 herdr 提交的 prompt 在记录里就是普通的用户输入，会被当成一个回合（第 0 步核实）。

### 方案

保温由 core 的 `Reminders` 在快照上决定（第 52 分钟、各项条件），主线程把「保温这个会话」的请求交给 `asm-live` 线程。线程在发送前再检查一遍：pid 状态、herdr 状态、屏幕上的输入框。都通过才 `herdr agent prompt`，结果作为事件回给主线程。主线程等下一次快照里出现新的主线请求，算保温成功；2 分钟内没出现就算失败。

保温次数不另外存：`TailState` 数「最后一个用户回合之后有几个保温回合」，所以重启应用也不会多保温。`Don't Keep Warm` 和发送中的状态只在内存里，按「闲置段 id」（开启这段闲置的用户回合的 uuid）记。

关键决策：

1. **第 0 步先实测、后写代码**：保温往用户的会话里发东西，几件事必须先在真实环境里确认（见实施步骤 0）。结论记进本节，改变设计的地方直接改这里。
2. **发送前必须证明输入框是空的**：`input_box(screen) -> InputBox { Empty, Draft, Unknown }` 是纯函数：
   - 只有找到最后一对 `─` 横线、两线之间只有一行、且这一行去掉 `❯` 和空白后为空，才是 `Empty`；
   - 横线之间有别的内容就是 `Draft`；
   - 认不出来就是 `Unknown`。
   - 状态栏带 `-- NORMAL --` 也算 `Unknown`：vim 普通模式下送进去的文字会被当成命令。
   - 宁可不保温，也不冒险。否决的备选：只看 herdr 的 `agent_status`，它看不出草稿。
3. **固定的保温文字**：`[asm keep-warm] Reply with only "ok". Do not run any tools.`。`TailState` 按开头的 `[asm keep-warm]` 认出保温回合。否决：更短的「ok?」之类，认不出来，也拦不住 Claude 顺手做事。
4. **第 52 分钟 = 过期前 8 分钟**：
   - 轮询每 15 秒一次，最晚 52:15 发出；herdr 提交加上 Claude Code 发请求在几秒内完成，离第 54 分钟的闲置压缩至少还有约 1.5 分钟。
   - 记录尾部在最后一次主线调用之后出现了压缩（`compacted_after_call`），说明已经被压缩，`CacheWindow` 为 `None`，自然不再保温。
5. **校验靠记录**：保温发出后，下一次快照里同一会话的 `request_ms` 大于发送时间，才算成功；这比 `herdr --wait` 等状态变化更直接。2 分钟内没看到就记失败，这一轮不重试（PRD）。
6. **第 50 分钟的预检**：
   - `asm-live` 在快照里给第 50 分钟附近（剩余 ≤ 11 分钟）的会话附上一次屏幕检查的结果（`InputBox`），用于写「2 分钟后自动保温」或不能保温的原因。
   - 平时不读屏幕：每个会话每个周期最多读两次，第 50 分钟一次、第 52 分钟一次。

### 数据变动

- `ViewState`（`crates/app/src/settings.rs`）加 `keep_warm: bool`，`Default` 里为 `true`。结构体已有 `#[serde(default)]`，旧的 `state.json` 读出来就是开着的。
- core `CacheWindow` 加 `stretch: Option<String>`（开启这段闲置的用户回合的 uuid；尾部窗口里没有时为 `None`）和 `keep_warms: u32`（这段闲置里的保温回合数）。
- 快照里的会话加 `input_box: Option<InputBox>`（只在预检时有）。
- 索引、账本不变。保温回合会照常进索引，成为普通回合（总 plan 不做特殊处理）。

### 逻辑变动

**core**

- `live/tail.rs`：
  - `fold` 遇到 `opens_turn` 的用户记录：文字以 `KEEP_WARM_PREFIX` 开头就 `keep_warms += 1`；否则记 `stretch = uuid`、`keep_warms = 0`。
  - `open` 往前读时，直到读到一个非保温的用户回合才停（仍以 8 MB 为上限）；保温回合很小，所以几乎不会多读。到上限时 `stretch = None`，按已读到的保温回合计数。
  - 测试：增量等于全量的不变量覆盖这两个字段。
- `live/herdr.rs`：
  - `read_screen(pane) -> Result<String>`：`agent read --source visible --lines 40`，取 `result.text`。
  - `prompt(pane, text) -> Result<()>`：herdr 返回 `agent_blocked` 等错误时原样带上。
  - `input_box(screen) -> InputBox`：方案第 2 点。
- `live/policy.rs`：
  - 常量 `KEEP_WARM_BEFORE = 8 min`、`MAX_KEEP_WARMS = 3`、`VERIFY_WITHIN = 2 min`、`KEEP_WARM_PREFIX`、`KEEP_WARM_PROMPT`。
  - `Reminders` 加 `skipped: HashSet<(String, String)>`（会话 id、闲置段 id）和 `pending: HashMap<String, Pending { sent_ms, request_ms_before }>`。
  - 第 1 期的 `due` 扩成 `tick(&mut self, entries, now_ms, keep_warm_on) -> Vec<Action>`：
    - `Notify(Notice)`，`Notice` 分三种：
      - `Expiring { sessions, plan: Vec<KeepWarmPlan> }`：每个会话会不会保温，不会的话原因是什么；
      - `Final`；
      - `Failed { session, reason, minutes_left }`。
    - `KeepWarm { session_id, pane_id }`。
  - 规则按 PRD「什么时候保温」和「通知」。保温之后的那几个周期不发 `Expiring`（`keep_warms` 为 1、2 且开着时静默）；`keep_warms == 3` 的周期发 `Final`。
  - `SkipReason`：`Waiting`、`NotInHerdr`、`Draft`、`InputUnknown`、`HerdrBusy`、`Failed(String)`。
  - `set_skip(session, stretch, bool)`：给通知按钮和 `Keep Warm ▸` 子菜单用。
  - `keep_warm_result(session, Result<(), SkipReason>)`：发送结果回来时调用。

**app**

- `live.rs`：
  - `LiveRequest::KeepWarm { session_id, pane_id }`。处理时依次检查：
    - `tracker` 里这个会话的状态仍是 Idle；
    - herdr 的 `agent_status` 是 `idle` 或 `done`；
    - `input_box(read_screen)` 为 `Empty`。
  - 都通过就 `prompt`。回 `LiveEvent::KeepWarm { session_id, result: Result<i64 /*sent_ms*/, SkipReason> }`，然后立刻再 poll 一次，好尽快看到新请求。
  - 快照时，对剩余 ≤ 11 分钟、1 小时 TTL、在 herdr 里、这个周期还没预检过的会话，读一次屏幕，附上 `input_box`。
- `reminder.rs`：
  - 通知文字：「2 分钟后自动保温（第 N/3 次）」、「已自动保温 3 次，之后不再保温」、「自动保温失败，缓存 X 分钟后过期」，以及各个原因的中文。
  - 菜单行后缀 `warmed N/3`、`won't keep warm`、`keep-warm failed`。
  - 按钮 id：`go`、`skip`。
- `resident.rs`：
  - 可勾选项 `Keep Caches Warm`（`setState(NSControlStateValueOn/Off)`），selector `toggleKeepWarm:` → `ResidentCommand::ToggleKeepWarm`。
  - 子菜单 `Keep Warm ▸`：会被保温的会话各一项，勾选状态 = 没被跳过；`representedObject` 是 `"<session>\t<stretch>"`，selector `toggleSessionKeepWarm:` → `ResidentCommand::SetSkip { session, stretch, skip }`。
  - 菜单开着时不重建（同第 1 期）。
- `main.rs`：
  - `on_live_events` 把 `tick` 的 `KeepWarm` 转成 `LiveRequest`，把 `Notify` 转成通知；`LiveEvent::KeepWarm` 交给 `keep_warm_result`。
  - `ToggleKeepWarm` 改 `saved.keep_warm` 并保存 `state.json`。
  - 通知回调里 `action_id == "skip"` → `SetSkip`。

### 实施步骤

- [ ] 0. **实测**，结果写进 `tmp/2026-11-23-cache-expiry-reminder/keep-warm-probe.md`，再回来改本节：
  - (a) 在 herdr 里开一个测试会话（用便宜的模型，内容随便），`herdr agent prompt <pane> "<KEEP_WARM_PROMPT>"`：
    - 记录里是普通用户回合，`opens_turn` 为真；
    - 回复是 `ok`，没有调用工具；
    - 新的 `api-request` 的 `cacheControl` 是 1h，usage 的缓存读取约等于上一次的上下文。
  - (b) 用 `herdr pane send-text`（不带回车）在输入框里放一段草稿：
    - 截下 `agent read` 的屏幕文字，作为 `input_box` 的测试 fixture，含单行、多行、空、vim NORMAL 几种；
    - 看 `agent prompt` 遇到草稿时做什么（预期是拼在一起发出去，这正是要防的）。做完把测试会话里的草稿清掉。
  - (c) 状态为 waiting 时 `agent prompt` 是否被拒（`agent_blocked`）。
  - 这一步会消耗少量额度，只在测试会话里做，不碰用户正在用的会话。
- [ ] 1. **`TailState` 的闲置段与保温计数**：先写测试再实现（普通回合清零、保温回合累加、任务通知不算回合、增量等于全量）。
- [ ] 2. **`input_box`**：用第 0 步截下的屏幕文字写测试，再实现。
- [ ] 3. **`policy.rs` 的 `tick`**：先写测试再实现。覆盖：
  - 第 52 分钟保温，第 50 分钟的通知文字；
  - 第 2、3 轮静默，`Final`；
  - 用户回合后清零；
  - `skip` 及其在新闲置段失效；
  - Waiting / NotInHerdr / Draft / Unknown 的原因；
  - 2 分钟内没有新请求 → `Failed`；
  - 5 分钟 TTL 和小上下文不保温；
  - 开关关掉后和第 1 期完全一样。
- [ ] 4. **herdr 的 `read_screen` / `prompt`**：用假 herdr 脚本测参数和错误。
- [ ] 5. **`asm-live` 的 `KeepWarm` 请求和预检**；app 的设置项、子菜单、通知按钮。GPUI 测试：
  - 勾选状态读写 `state.json`；
  - 模拟点 `skip` 后，不再发 `KeepWarm` 请求。
- [ ] 6. **实机验收**（见下）、更新文档、提交。

### 测试与验证

| PRD 验收标准 | 自动化测试 | 实机验收 |
|---|---|---|
| 默认勾选，取消后重启仍未勾选 | `settings.rs` 测试（缺字段 → true）、GPUI 测试 | 开发包里点两次、重启 |
| 第 50 分钟的通知，第 52 分钟出现保温和 `ok`，`warmed 1/3`，剩余回到约 60 分钟 | `policy.rs`、`tail.rs` | 测试会话 + `ASM_LIVE_CLOCK_OFFSET_MS=2_940_000`（每个周期实际约 11 分钟），看通知、终端、菜单 |
| 依次保温 3 次，中间不通知，最后一轮通知 | `policy.rs` | 同上，放约 35 分钟 |
| ≥ 20 万的会话保温期间不被闲置压缩 | — | 需要真实时间约 4 小时、一个 ≥ 20 万的会话（或在测试会话上设 `CLAUDE_CODE_IDLE_COMPACT_MIN_TOKENS=100000`）。会消耗额度，先问用户再做 |
| 用户发消息后从 `1/3` 重新开始 | `tail.rs`、`policy.rs` | 在测试会话里发一条消息 |
| `Don't Keep Warm` 本段生效、下段恢复 | `policy.rs`、GPUI 测试（模拟按钮） | 点通知按钮 |
| 等你操作、不在 herdr、有草稿都不保温，并写明原因 | `policy.rs`、`input_box` 测试 | 用 `herdr pane send-text` 放草稿；让会话停在一个确认框上 |
| 草稿原样保留 | `input_box` 测试 | 同上，之后读屏幕确认草稿还在、会话里没有新回合 |
| pane 关掉后保温失败的提示 | `policy.rs`（失败路径）、假 herdr 的错误 | 关掉测试 pane 后等到第 52 分钟 |
| 关掉开关后不再保温 | `policy.rs` | 开发包里取消勾选 |

- 实机验收只用专门开的测试会话，不在用户正在用的会话上保温。
- `herdr pane send-text` 走 herdr 自己的接口，只发到测试 pane，不是全局按键，符合 AGENTS.md 的验收规则。

### 风险与待定

- **`herdr agent prompt` 遇到草稿的行为**、vim 模式、多行输入在屏幕上的样子：第 0 步实测前，`input_box` 的规则只是根据一次屏幕快照写的。
- **屏幕格式随 Claude Code 版本变化**：横线、`❯` 一变，`input_box` 就会返回 `Unknown`，结果是不保温、通知里写明原因，不会误发。
- **闲置压缩的时间点**是从 7 次记录推出来的。Claude Code 改成更早压缩时，保温会落在压缩之后：已压缩的会话 `CacheWindow` 为 `None`，所以不会再保温，只是少保了一次。
- **Claude 不老实回复 `ok`**（例如开着 auto 模式时跑工具）：第 0 步观察；如有，改提示文字。保温回合本身都会照常算一次请求，次数照计。
- **保温会让会话的「最近活动」变成刚才**，会话表的 Updated 列和排序会受影响（`kb/known-issues.md` 里已有同类问题：闲置会话被 Claude Code 追加记录后更新时间变成刚才）。保温回合是真实回合，按总 plan 不做特殊处理。

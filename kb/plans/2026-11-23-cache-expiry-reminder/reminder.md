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

# 第 1 期：缓存快过期提醒

总 plan 见 [index.md](index.md)，共用概念直接沿用。这一期只做「知道」和「回去」，不往会话里发任何东西。

## PRD

**1. 后台跟踪**：应用开着时（窗口关着也一样）每 15 秒检查一次运行中的会话，不读索引、不触发扫描。

**2. 菜单栏标题**：有 1 小时 TTL 的会话进入最后 10 分钟时，在今日费用后追加 `⏳N`，如 `$204 ⏳2`；费用为空时只显示 `⏳2`；费用的其他写法（`$204*`、`<$1*`、`—`）不变。5 分钟 TTL 的会话不计入（它们一闲置就在最后 10 分钟里）。

**3. 菜单里的 Warm Caches 组**（Today / In·Out / 扫描时间下面）：
- 每个缓存还热的会话一行：项目名和标题（截断）、剩余时间（`8m`）、上下文（`152k`）；等你操作的加 `waiting`。按剩余时间升序，最后 10 分钟的行前加 `⏳`，5 分钟 TTL 的也列出。
- 最多 10 行，多出的写 `and N more`，点它打开会话表；没有时一行灰色 `No warm caches`。点一行跳到会话。菜单开着时数值不跳动。

**4. 系统通知**
- 1 小时 TTL、缓存还热的会话到第 50 分钟发一次；会话又发请求就是新周期，到点再发。同一次检查里几个会话到点，合成一条。应用刚启动或唤醒时第一次看到、已不足 10 分钟的周期照发，文字用实际剩余分钟数。
- 不发：5 分钟 TTL、在忙、上下文 < 5 万、已过期（如睡了一觉）。
- 单个会话：标题「缓存 23:47 过期（还剩 N 分钟）」，正文「项目名 · 标题 · 15 万 token」，等你操作时末尾加「（在等你确认）」，带 `Go to Session` 按钮。多个：标题「3 个会话的缓存 23:47 前过期（N 分钟内）」，时刻和分钟数取最晚过期的那个，正文列出项目和标题（截断）。时刻是过期时间的本地 `HH:MM`（秒舍去，只会早不会晚），N 为向上取整的实际剩余分钟。
- 点通知：单个会话跳过去，多个弹出菜单栏菜单。
- 权限：第一次发通知时系统询问；被拒后只在菜单里提醒，Warm Caches 组多一行 `Notifications Off…`，点它打开系统设置的通知页；之后授权了这行消失。应用重启后可能重复提醒，可接受。

**4a. 失效的通知自动撤回**（2026-12-09 增加）
- 一条提醒失效 = 它说的那份缓存已过期，或这个会话之后又发过请求（缓存续上了）。每次检查（15 秒一次，唤醒后第一轮也算）把失效的从通知中心撤掉。
- 会话进程退出不撤：过期前 `claude --resume` 仍能命中缓存；某次检查里会话缺席（pid 文件写到一半）也不撤。
- 合并通知要它说的每一份缓存都失效过才撤。
- 应用退出期间通知撤不掉（标题里的时刻让人看得出过时）。下次启动第一次检查时清理上次留下的：单会话的按同一规则判断，仍有效的留下、继续归运行中的规则管；合并的直接撤掉。旧版本发的单会话通知没记过期时间：只有会话还在、请求没变、缓存没过期才留。周报通知不碰。
- 点到已失效的单会话通知：照常跳过去，同时说明「这个缓存已经过期」；会话续上过且缓存还热时说「这条提醒已经过时：会话之后又发过请求，缓存已经续上」。落到会话表时在窗口右下角说；切到了 herdr pane 时窗口不在眼前，改发一条横幅通知，几秒后自己撤掉。合并通知照常弹菜单，菜单里就是当前状态。

**5. 跳回会话**
- 在 herdr 里：切到那个 pane，并把本机运行 herdr 的终端应用带到前台；找不到终端就只切 pane。
- 不在 herdr 里、或没装 herdr：打开本应用，切到会话表并选中它（被过滤挡住时像 Usage 下钻那样放宽）；刚开、还没进索引的会话先扫描，扫完再选中；右下角提示「这个会话不在 herdr 里，请到它所在的终端继续」。不提供 resume 命令（会抢同一份记录）。
- 会话已退出：落到会话表，提示「这个会话已经退出」。
- herdr 命令失败（没回应、pane 切不过去）：同样打开会话表并选中，提示「herdr 没能切换到这个会话，请到它所在的终端继续」。

**6. 边界**：刚开、没有记录的会话不显示；被闲置压缩后上下文变小多半从列表消失；报告不出状态的旧版本按闲置；到期时间按请求开始时间算，可能比服务端早几秒到几十秒，提醒只会早不会晚；第一次关窗的说明框加一句「应用没开着就没有缓存提醒」。

### 不做

保温（第 2 期）；提醒时间和门槛可设置；pane 在前台时不提醒；记住提醒过的会话。

### 验收

| 验收标准 | 自动化测试 | 实机验收 |
|---|---|---|
| 第 50 分钟（±1 分钟）收到通知，正文有项目、标题、上下文 | `policy.rs`、`reminder.rs`、GPUI `shown_system_notifications` | 开发包 + `ASM_LIVE_CLOCK_OFFSET_MS=2_940_000`，真实闲置会话，截图 |
| 同一周期只通知一次，发消息后下个周期再通知 | `policy.rs` | 同上，发一条消息后再等 |
| 两个会话同时到点合成一条，点它弹菜单 | `policy.rs`、`reminder.rs`、GPUI（模拟点击 → `ShowMenu`） | 两个会话同时到点 |
| 在忙、小上下文、5 分钟 TTL、已过期、SDK 进程都不通知 | `policy.rs`、`procs.rs` | — |
| 1 小时降到 5 分钟（请求只写 `ephemeral`）后按 5 分钟算 | `tail.rs` | — |
| 标题 `⏳N`；Warm Caches 的列表、排序、标记、空状态，剩余时间误差 ≤ 1 分钟 | `resident.rs`、`reminder.rs`、`policy.rs::warm` | 手动截打开的菜单（实机清单 B5）。原定给 `make screenshot-resident` 扩一步，改掉了：脚本拒绝带 pid 文件的目录，只能截到空状态 |
| herdr 会话：点菜单行或通知本体，pane 切换、终端到前台；点 `Go to Session` 按钮单独记录 | `procs.rs`（终端识别）、`herdr.rs`（假 herdr） | 真实 herdr 三种点法各一次 |
| 不在 herdr 的会话（含还没进索引的）：窗口出现、选中、有提示 | GPUI（`NotInHerdr` → 选中 / 扫描后选中 / 扫描后仍无行则只提示） | 不经 herdr 起一个会话后点它 |
| 拒绝权限后出现 `Notifications Off…`，计数和列表照常 | `resident.rs` 视图测试 | 开发包里拒绝授权 |
| 过期或续上后通知被撤回；进程退出、单次缺席不撤；合并通知全部失效才撤 | `live_policy.rs`、GPUI `dismissed_system_notifications` | 开发包 + 假时钟，看通知中心 |
| 标题是过期时刻加剩余分钟数 | `reminder.rs`、GPUI | 同上 |
| 启动时撤掉上次留下的失效通知，不碰周报通知 | `reminder.rs::left_overs`、GPUI（直接喂已送达列表） | 退出应用、过期后再启动 |
| 点已失效的通知：跳过去并说明 | `live_policy.rs`、GPUI（模拟点击） | 点一条过期通知（只有应用没开着时才点得到） |

实机验收按 AGENTS.md「验收流程」：不发按键、不动剪贴板，菜单用 autoplay 打开，点击前 `winid.swift --at` 确认。系统通知按窗口 ID 截不到，用 `screencapture -R`；没有屏幕录制权限时把脚本交给用户跑。产物放 `tmp/2026-11-23-cache-expiry-reminder/`。

## Tech Design

### 需要先知道的事实

- 菜单栏是 `resident.rs` 的 `NSStatusItem` + `NSMenu`；`ResidentView::new(Option<&UsageTotals>, …)` 已是多来源标题；`Resident::perform`（autoplay）按固定下标点菜单项；`keyboard_tests.rs` 直接构造 `AppPaths` 调 `AppRoot::new`，不经 `main()`。
- `drilldown.rs::reveal_session` 在表里没有该行时直接弹 `GONE_NOTICE`，不适合还没进索引的新会话。`show_window` 内部的自动扫描有 30 秒节流，遇锁会 `ScanSkipped`。
- pid 文件 `~/.claude/sessions/<pid>.json`（2.1.332）：`pid`、`sessionId`、`cwd`、`startedAt`（ms）、`kind`（实测全是 `interactive`）、`entrypoint`（`cli` 或 `sdk-ts`）、`name`、`status`（`idle` / `busy` / `waiting` / `shell`，`shell` = 这一轮已结束、后台 shell 在跑）、`statusUpdatedAt`；崩溃会留下文件。记录文件在 `<claude>/projects/<encode_project_path(cwd)>/<sessionId>.jsonl`。
- `api-request`（3,622 份文件全量实测）：`querySource` 只有 `repl_main_thread` 和 `sdk`；`cacheControl` 是顶层数组，1 小时的项写 `ttl: "1h"`，5 分钟的项**只写 `{"type":"ephemeral"}`**；约 0.2% 的主线请求没有对应响应；单行超过 256 KB 的记录常见（最大约 2 MB）。
- GPUI 通知（gpui-pre 0.3.5）：`show_system_notification` / `dismiss_system_notification` / `on_system_notification_response(|{tag, action_id}, cx|)`；没有 bundle id（`make dev` 的裸二进制）整体停用；第一次 show 才请求授权并把通知中心 delegate 换成自己的；动作按钮选项是 `UNNotificationActionOptions::empty()`（后台动作，点了不激活本应用）；没有授权状态接口；回调只给 `&mut App`。测试替身：`shown_system_notifications`、`simulate_system_notification_response`。
- herdr 0.9.5：`herdr agent list` 输出 `result.agents[]`，含 `agent_session.value`、`pane_id`、`agent_status`、`focused`；`agent focus <pane>`；精简环境（`env -i`）可用。本机 iTerm2 里的 herdr 客户端祖先链是 herdr → zsh → login → `~/Library/Application Support/iTerm2/iTermServer-*`（ppid 1），走不到 iTerm2.app；ET 客户端祖先是 `etterminal`。

### 关键决策

1. **用 GPUI 自带通知，不自己接 `UNUserNotificationCenter`**：两套并存会抢 delegate、丢点击回调。授权状态和已送达列表 GPUI 没提供，直接依赖 `objc2-user-notifications` 0.3.2，只调 `requestAuthorizationWithOptions`、`getNotificationSettingsWithCompletionHandler` 和 `getDeliveredNotificationsWithCompletionHandler`（撤回仍走 GPUI 的 `dismiss_system_notification`），**不设 delegate**，调用前先判断 bundle id。第一次出现 1 小时 TTL 的热会话时由我们先请求授权，免得通知在用户回答前被丢掉；之后每分钟最多查一次授权状态。
2. **轮询 15 秒，不用 FSEvents**：开销可忽略，精度 ±15 秒满足 ±1 分钟；M5 换 FSEvents 时 `LiveTracker::poll` 接口不变。
3. **菜单开着时不重建 Warm Caches 段**，只更新固定的几行；`Resident::perform` 改用保存的 `NSMenuItem` 引用，不再用固定下标。
4. **终端应用识别**（core 找、app 用 `NSRunningApplication` 激活）：从每个进程名正好是 `herdr` 的客户端往上走祖先，途经 `etterminal` / `sshd` / `mosh-server` 的跳过；可执行文件在 `*.app/Contents/MacOS/` 下的用它的 pid；路径含 `/iTerm2/iTermServer` 的用 bundle id `com.googlecode.iterm2`。激活发生在用户点击之后，符合协作式激活（见 `resident.rs::bring_forward`）。点菜单行时，不在 herdr 的会话在回调里当场 `bring_forward()`，在 herdr 的不调（要到前台的是终端）。
5. **会话显示名**：`rows` 里有同 id 就用它的 `project` 和 `title`，否则用 `cwd` 最后一段加 pid 文件的 `name`。
6. **`make dev-bundle`**：用 `bundle-app.sh --dev` 把 debug 二进制包成 `tmp/dev-bundle/Agent Session Manager Dev.app`，bundle id 改 `com.reorx.agent-session-manager.dev`（`config.sh` 的 `DEV_BUNDLE_ID`，不让环境改正式版的 `BUNDLE_ID`），Info.plist 的 `LSEnvironment` 指向开发数据目录，不带 Sparkle，ad-hoc 签名；不用正式 bundle id，免得和已装版本共用通知权限。
7. **点通知的回调在 `AppRoot::new` 注册**（不在 `main()`），捕获 `window.window_handle()` 和 `WeakEntity<AppRoot>`，这样 `main` 和 `keyboard_tests` 都能拿到窗口去 `show_window` / `reveal_session` / `say`。

### 数据与逻辑

索引、账本、`state.json` 不变，不提升 `SCHEMA_VERSION`。

**core**
- `transcript.rs::Record` 加 `cache_control: Option<Vec<CacheControlEntry>>`（`cache_field` 降级），每项是 `{ path, value: CacheControlValue { kind: Option<String> /* "type" */, ttl: Option<String> } }`；只在 `live` 里读。
- `live/procs.rs`：`read_pid_files`（宽松解析，坏文件跳过；`kind` 为 `interactive` 或缺失、`entrypoint` 为 `cli` 或缺失才要）；`is_alive(pid, started_at_ms)`（`proc_pidinfo(PROC_PIDTBSDINFO)` 的启动时间与 `startedAt` 相差 ≤ 120 秒，失败退回 `kill(pid,0)`）；`local_terminal() -> Option<TerminalHint { Pid, Bundle }>`（决策 4，祖先判断抽成吃 `(pid, ppid, path)` 列表的纯函数）。
- `live/tail.rs`：`TailState`。
  - `open(path)`：窗口从 256 KB 起翻倍（上限 8 MB），每个窗口从 EOF 整段读、只丢窗口开头不完整的行（窗口起点为 0 时不丢）；找到最后一次有效主线请求和主线调用，或见到 `compact_boundary` 就停；到上限仍没有则 `window()` 为 `None`。
  - `append(path)`：读追加的完整行，尾部不完整的留到下次；文件变短就重新 `open`。
  - `fold`：主线 `api-request` 存为 `pending { id, timestamp, ttl }`，TTL 规则见 index 决策 2（`cacheControl` 整体缺失或为空沿用上一次，起初按 5 分钟）。非 sidechain、非 `<synthetic>`、带 usage 的 assistant 记录把 `pending` 提交为 `request_ms` / `ttl`（`requestRef` 与 `pending.id` 都有时必须相等），并更新 `context = prompt_of(usage).0` 和 `model`；没有响应的请求永不提交。`compact_boundary` 标记 `compacted_after_call` 直到下一次主线调用。
  - `window() -> Option<CacheWindow { request_ms, ttl_ms, expires_ms, context, model }>`：无已提交请求或已压缩为 `None`。不变量：任意切分点 `open(前半)+append(后半) == open(全文)`。
- `live/mod.rs`：`LiveTracker::poll() -> Vec<LiveSession { session_id, pid, cwd, name, status, transcript, cache }>`；`LiveStatus { Idle, Waiting, Busy, Unknown }`（`shell` 记 Idle）。记录文件先按 `cwd` 编码目录找，找不到再扫各项目目录并缓存；文件 `len` / `mtime` 变了才 `append`；退出的会话清掉。
- `live/policy.rs`：`MIN_CONTEXT = 50_000`、`REMIND_BEFORE = 10 min`；`warm(sessions, now_ms)`（Idle / Waiting / Unknown、上下文够、未到期，按剩余升序，带 `expiring`）；`Reminders { notified: HashMap<会话, request_ms> }::due(entries, now_ms)`（1 小时 TTL、`expiring`、本周期未提醒；记录留到那份缓存过期才清，会话在某一次检查里缺席不会重复提醒）。失效判定只在这一处：`Told { session_id, request_ms, expires_ms: Option }`（一条通知说过的一份缓存）的 `outdated(sessions, now) -> Option<Outdated { Expired, Renewed }>`（同一会话的请求变了：新缓存还热是 `Renewed`，否则 `Expired`；请求没变或会话缺席：只看 `expires_ms`），`completed(sessions)` 给旧版本 tag 补过期时间；`Posted` 按 tag 记下屏幕上的通知各说了哪些缓存，`take_outdated` 返回该撤的 tag（合并通知里失效过的缓存逐个划掉，划完才撤）。
- `live/herdr.rs`：`Herdr::locate(configured)`（配置路径、`PATH`、`~/.local/bin`、`/opt/homebrew/bin`、`/usr/local/bin`）；`agents()`（宽松解析 `pane_id`、`agent_status`、`agent_session.value`、`focused`、区分 agent 种类的字段）；`focus(pane)`；子进程 3 秒超时，错误上抛。

**app**
- `AppPaths.live: LiveConfig { herdr, poll_interval, clock_offset_ms }`；`from_env()` 读 `ASM_HERDR`、`ASM_LIVE_CLOCK_OFFSET_MS`。测试里默认 `herdr: None`、不起 `asm-live`。
- `live.rs`：`asm-live` 线程循环 `recv_timeout(poll_interval)`；超时或 `PollNow` 时 `tracker.poll()`，装了 herdr 再 `agent list`（约 5 ms），只保留 Claude 且 session id 对得上 pid 文件的，发 `Snapshot { at_ms, sessions, panes }`。`Focus(id)`：找到 pane 就 `focus`、发 `Focused { id, terminal }`；否则发 `NotInHerdr { id, gone }`。herdr 启动时找一次，`Focus` 时找不到再找一次。`now_ms` 加 `clock_offset_ms`。
- `reminder.rs`（纯函数）：菜单行 `cw_edge · Fix login flow…  8m · 152k`、`and N more`、`No warm caches`、各种通知文字；tag `cache:<session_id>:<request_ms>:<expires_ms>`（v1.4.0 及更早没有 `expires_ms`）或 `cache:many:<at_ms>`，`parse_tag`（`splitn` 解析，之后的字段留给以后的版本，第 2 期的闲置段排在 `expires_ms` 之后）；`left_overs(identifiers, sessions, now)` 把上次留下的通知分成该撤的和继续管的；点击失效通知的两句话和横幅（tag `cache-stale-click`，不在 `cache:` 前缀里）。
- `notify_auth.rs`：`request()`、`query(tx)`（`denied: bool`）、`delivered(tx)`（已送达通知的 identifier），都先判断 `bundleIdentifier`。
- `live_ui.rs`：每个快照先撤失效的、再发新的；第一个快照时查一次已送达列表（本次运行自己发的不动）；点通知时按 `LiveState.config` 的时钟判失效，切到 pane（`Focused`）发横幅、8 秒后撤，落到会话表时 `say`。
- `resident.rs`：`ResidentView` 加 `expiring`、`warm_rows`、`more`、`notifications_off`；标题 = 现有标题后追加 `⏳N`（非空加空格，空则只有 `⏳N`）；Warm Caches 段插在 Scanned 行和第一条分隔线之间。`ResidentCommand` 去掉 `Copy`，加 `GoToSession(String)`、`ShowMenu`、`OpenSessionsList`、`OpenNotificationSettings`，selector `goToSession:`（`representedObject` 带会话 id，`tag` 记在不在 herdr）、`openSessionsList:`、`openNotificationSettings:`；`pub fn activate_terminal(hint)`。
- `main.rs`：`AppRoot` 加 `live`、`reminders`、`warm`、`notifications_off`、`pending_reveal`。`on_live_events` 更新 `warm`、发通知、更新菜单、触发授权。`GoToSession` 发 `Focus`；`Focused` 调 `activate_terminal`；`ShowMenu` 等点击引起的激活和重开过去后调 `Resident::pop_up_later(None)`（点通知引起的重开不显示窗口）；`OpenNotificationSettings` 用 `cx.open_url("x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=<bundle id>")`。通知回调：单个会话（点本体或按钮）= `GoToSession`，合并的 = `ShowMenu`。
- `NotInHerdr`：`show_window`、切到 Sessions 视图。表里有行就 `reveal_session`；没有行且未退出，则记 `pending_reveal = Some((id, scan_seq))` 并**显式发一次非静默扫描**（`StoreRequest::Scan { quiet: false }`，不依赖有节流的自动扫描），只在这次扫描的结束事件里处理：表里有行才 `reveal_session`，仍没有就只提示，不弹「记录已被清理」；`gone` 的会话提示「已经退出」、不选中。
- `RESIDENT_NOTICE_DETAIL` 加一句缓存提醒需要应用开着。`Makefile`、`scripts/release/{config,bundle-app}.sh`：`dev-bundle`。`scripts/screenshot-resident.sh`：点击坐标和标题校验随菜单更新，其 claude 目录里不放存活 pid 文件。
- `crates/core/tests/fixtures/gen_fixtures.py` 加 `live/` fixture：1 小时和省略 `ttl` 的 `api-request`、无响应的请求、SDK 的 pid 文件和请求、subagent 请求、压缩、跨 256 KB 边界的行、单行 > 256 KB。

### 实施步骤

- [x] 0. **实测**（只读），结果写 `tmp/2026-11-23-cache-expiry-reminder/reminder-probe.md`，改变设计处回来改本节：`herdr agent list` 里区分 Claude / Codex / agy 的字段名与取值；多个 herdr 客户端（本机 iTerm2 + ET）时 `agent focus` 切哪个；`make dev-bundle` 的 ad-hoc 签名 .app 能否弹授权框并送达通知；点通知本体和点 `Go to Session` 按钮后，本应用和 iTerm2 各自能否被激活（两项分开记）。（2026-12-01：只做了 `herdr agent list`：种类按顶层 `agent` 判，`agent_session` 部分 pane 没有；其余留实机。实机验收：授权框与送达通过；本应用经通知本体、按钮都能到前台；iTerm2 因 C1 的缺陷没能测；多客户端未测。2026-12-01 收尾：C1 修后用户决定不复验，iTerm2 能否到前台、多客户端都没在实机上看过。）
- [x] 1. fixture 与 `tail.rs`（先写行为测试，再加 `Record.cache_control`）。
- [x] 2. `procs.rs`（临时目录里的 pid 文件；用测试进程自己的 pid 算活着）。
- [x] 3. `policy.rs`。
- [x] 4. `herdr.rs`（步骤 0 录下的输出做 fixture；假 herdr 脚本测 `focus` 和超时）。
- [x] 5. `asm-live` 线程和 `LiveTracker`（fixture 目录上 `poll`，追加一行后快照更新）。
- [x] 6. 菜单与 `reminder.rs`，更新 `screenshot-resident.sh`。
- [x] 7. 通知：无界面窗口里用临时 claude 目录（pid 文件指向 `sleep` 子进程）、`LiveConfig` 的时钟偏移和假 herdr；确认现有 `keyboard_tests` 不起 `asm-live`、不执行真实 herdr。
- [x] 8. 跳转：先会话表上的 `NotInHerdr`，再真实 herdr 的 `Focused`；通知本体和按钮分别实测。（2026-12-01：`NotInHerdr` 部分做完、无界面测试覆盖；真实 herdr 和通知点击留实机。实机验收：pane 能切，终端带不到前台（`process_table()` 读不到 root 的 `login`），不通过。`6dcfb49` 改用 `PROC_PIDT_SHORTBSDINFO`，真实进程表的祖先链测试通过；用户决定不复验，点通知本体和按钮跳 herdr 会话也没在实机上做，使用中有问题再修。）
- [x] 9. `make dev-bundle` 与授权（首次出现热会话弹授权框；拒绝后出现 `Notifications Off…`）。（2026-12-01：`make dev-bundle` 做完、`codesign --verify` 通过、未启动；授权部分留实机。实机验收 A0–A4 通过。）
- [x] 10. 实机验收、文档、提交。验收时窗口关着放 30 分钟，看 `live: tick` 日志间隔是否漂移。（2026-12-01 实机验收做过：节拍与 CPU 通过；C1、B4 不通过，见 `kb/sessions/2026-12-01-cer-p1-accept.md`。两项在 `6dcfb49` 修了，用户决定不复验，以收尾处理：使用中有问题再单独修。）
- [ ] 11. 失效通知自动撤回、标题写过期时刻、点失效通知的说明（PRD 4、4a）。（2026-12-09：代码和自动化测试完成；实机清单在 `tmp/2026-12-09-stale-cache-notifications/manual-checklist.md`，还没做。）

### 风险

- pid 文件是未公开格式：缺 `status` 时按闲置，最多多提醒；读不到任何 pid 文件、但最近 10 分钟有记录被写过时打一行日志。
- 激活 iTerm2：从通知本体点进来本应用被系统激活，再激活别的应用一般允许；从菜单点进来本应用是 Accessory；`Go to Session` 按钮是后台动作，可能激活不了。步骤 0、8 实测，不行就先 `NSApp.activate()` 再 `activateWithOptions`，仍不行写进已知限制。
- 混合 TTL：读到 5 分钟 TTL 的缓存前缀时，即使请求改带 1 小时，那段前缀仍只续 5 分钟（`kb/refs/claude-api-prompt-caching.md`），这类会话可能比提醒的更早过期；已知局限，不处理。
- 第一次的通知可能因授权框没回答而丢，可接受。

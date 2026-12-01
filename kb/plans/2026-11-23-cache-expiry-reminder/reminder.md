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

总 plan 见 [index.md](index.md)，其中的「各期共用的概念」（只管 Claude Code、运行中的会话、状态、到期时间、缓存还热、时间点）本期直接沿用。

## PRD

### 背景

见总 plan。这一期只做「知道」和「回去」：让用户看得到哪些会话的缓存还热、还剩多久，在 1 小时 TTL 的缓存过期前 10 分钟收到通知，并能一键回到会话。不往会话里发任何东西。

### 目标

- 用户点开菜单栏，就能看到所有缓存还热的会话和剩余时间。
- 1 小时 TTL 的会话缓存快过期时，用户不看菜单也会收到系统通知。
- 从菜单或通知一步回到那个会话所在的终端 pane。

### 功能与交互

**1. 后台跟踪**

- 应用开着时（窗口关着、只留菜单栏也一样），每 15 秒检查一次运行中的会话，更新它们的状态和缓存到期时间。
- 检查不读索引，也不触发扫描，不影响会话表和 Usage 视图。

**2. 菜单栏标题**

- 有 1 小时 TTL 的会话进入最后 10 分钟时，标题在今日费用后面加沙漏和数量，例如 `$204 ⏳2`；今日费用为空（没有账本）时只显示 `⏳2`；没有这样的会话就和现在一样。费用部分保持现有各种写法（`$204*`、`<$1*`、`—`），沙漏只是追加。
- 5 分钟 TTL 的会话不计入：它们一闲置就在最后 10 分钟里，计进去数字就失去意义了。

**3. 菜单里的会话列表**

- 在现有的 Today / In·Out / 扫描时间这一组下面，新增一组 **Warm Caches**，每个缓存还热的会话占一行：
  - 项目名和会话标题（和会话表的标题一致，太长截断）；
  - 剩余时间，例如 `8m`、`42m`；
  - 上下文大小，例如 `152k`；
  - 等你操作的会话加一个标记（例如 `waiting`），提示回去要先处理确认框。
- 按剩余时间从少到多排。进入最后 10 分钟的行前面加 `⏳`；5 分钟 TTL 的会话也列出来，剩余时间照实显示。
- 最多列 10 行，再多就在最后一行写 `and N more`，点它打开会话表。
- 没有缓存还热的会话时，这一组只有一行灰色的 `No warm caches`。
- 点一行：跳到那个会话（见第 5 点）。
- 菜单开着时剩余时间不跳动，显示的是打开菜单那一刻的值。

**4. 系统通知**

- **何时发**：1 小时 TTL 的缓存还热的会话，到最后一次请求后第 50 分钟（过期前 10 分钟）时发。
  - 每个缓存周期只发一次：会话又发了请求（用户回来了、或者 Claude 在继续干活），就是新的周期，下一次到第 50 分钟再提醒。
  - 同一次检查里有几个会话同时到点，合成一条通知。
  - 应用刚启动或电脑刚唤醒时才第一次看到这个周期、已经不到 10 分钟的，照样发，文字用实际剩余的分钟数。
- **不发通知的情况**：
  - 5 分钟 TTL 的会话；
  - 在忙的会话；
  - 上下文小于 5 万 token 的会话；
  - 缓存已经过期的会话。例如电脑睡了一觉，醒来时已经过期，就不补发。
- **内容**（N 是实际剩余分钟数，向上取整）：
  - 一个会话时：标题「缓存 N 分钟后过期」，正文「项目名 · 会话标题 · 15 万 token」；会话在等你操作时，正文末尾加「（在等你确认）」。
  - 几个会话时：标题「3 个会话的缓存 N 分钟内过期」，正文列出项目名和标题，太多就截断。
- **点通知**：
  - 一个会话：跳到那个会话；
  - 几个会话：弹出菜单栏的菜单，用户在 Warm Caches 里选。
- **按钮**：一个会话的通知带 `Go to Session` 按钮，效果同点通知本身。
- **权限**：
  - 第一次要发通知时，系统会问用户是否允许。
  - 用户拒绝了，提醒只出现在菜单栏，菜单的 Warm Caches 组里多一行 `Notifications Off…`，点它打开系统设置的通知页。
  - 用户之后在系统设置里打开了权限，这一行就消失。
- **重复**：应用重启后，已经提醒过的会话可能再提醒一次，可以接受。

**5. 跳回会话**

- **装了 herdr、并且会话在 herdr 的某个 pane 里**：切到那个 pane，并把本机上运行 herdr 的终端应用（例如 iTerm2）带到前台。这是单机功能：从别的机器经 ET、SSH 连进来看 herdr 的情况不考虑；本机找不到这样的终端时，只切 pane。
- **没装 herdr，或者会话不在 herdr 里**：
  - 打开本应用的窗口，切到会话表，选中这个会话。被过滤条件挡住时，像从 Usage 下钻那样只放宽挡住它的那几项；会话还没进索引（刚开的新会话）时，先扫描一次，扫完再选中；
  - 右下角提示「这个会话不在 herdr 里，请到它所在的终端继续」。
  - 不提供 resume 命令：会话还在运行，再开一个实例会抢同一份记录。
- **跳的时候会话已经退出**：同样落到会话表，提示「这个会话已经退出」。

**6. 边界情况**

- 会话刚开、还没有对话记录：没有缓存可言，不显示。
- 会话正在被 Claude Code 闲置压缩，或刚压缩完：压缩后上下文变小，多半低于 5 万，会从列表里消失，属于正常现象。
- 会话退出后，下一次检查时从列表里消失。
- 应用没开着：没有提醒。第一次关窗的说明框和 README 写清楚这一点。
- Claude Code 版本太旧、报告不出状态的会话：按闲置处理。
- 到期时间按 Claude Code 记录的请求开始时间算，比 Anthropic 服务端的实际到期可能早几秒到几十秒，提醒只会早、不会晚。

### 不做的事

- 保温（第 2 期）。
- 提醒时间、上下文门槛可设置：首版写死为过期前 10 分钟、5 万 token。
- 用户正盯着这个会话时（pane 在前台）不提醒：判断不可靠，首版照常提醒。
- 记住提醒过哪些会话，重启后不重复提醒。
- 总 plan「不做的事」里的各项。

### 验收标准

- [ ] 一个 1 小时 TTL、上下文 ≥ 5 万、状态闲置的会话，最后一次请求后第 50 分钟（±1 分钟）收到系统通知，正文是它的项目名、标题和上下文大小。
- [ ] 同一个缓存周期里只通知一次；在这个会话里再发一条消息后，下一次闲置到第 50 分钟又会通知。
- [ ] 两个会话在同一次检查里到点，只收到一条合并的通知；点它弹出菜单栏菜单。
- [ ] 在忙的会话、上下文小于 5 万的会话、5 分钟 TTL 的会话、已经过期的会话、SDK 进程都不发通知。
- [ ] 用户超额度从 1 小时 TTL 降到 5 分钟（请求只写 `ephemeral`、没有 `ttl`）后，这个会话按 5 分钟算，不再通知。
- [ ] 菜单栏标题在有会话进入最后 10 分钟时显示 `⏳N`，N 是这样的 1 小时 TTL 会话数；没有时不显示。
- [ ] 菜单的 Warm Caches 列出全部缓存还热的会话（含 5 分钟 TTL），按剩余时间排序，剩余时间与实际相差不超过 1 分钟；等你操作的会话有标记；没有时显示 `No warm caches`。
- [ ] 在 herdr 里运行的会话，点菜单行或通知本体后，herdr 切到对应 pane，终端窗口到前台；点 `Go to Session` 按钮的表现单独记录（步骤 0）。
- [ ] 不在 herdr 里的会话，包括刚开、还没进索引的，点击后本应用窗口出现，会话表选中这个会话，并有提示。
- [ ] 拒绝通知权限后，菜单里出现 `Notifications Off…`，点它打开系统设置的通知页；菜单栏的计数和列表照常工作。
- [ ] 应用空载开 1 小时，`ps -p <pid> -o time=` 的 CPU 时间增量小于 10 秒。

## Tech Design

跨期的决策、模块划分、依赖和风险在 [index.md](index.md) 的 Tech Design，这里只写本期。

### 现状

- **菜单栏**（`crates/app/src/resident.rs`）：
  - `install` 建 `NSStatusItem` + `NSMenu`；菜单顺序是 Today / In·Out / Scanned、分隔线、Open Sessions / Open Usage / Scan Now、分隔线、Quit。
  - 标题和三行信息来自 `ResidentView`（预格式化字符串；`new(Option<&UsageTotals>, …)` 按多来源给出 `$204`、`$204*`、`<$1*`、`—` 或空串），`Resident::update` 直接 `setTitle`，菜单开着时也生效。
  - 菜单项的 selector 在 `MenuTarget` 上，经 async_channel 发 `ResidentCommand`，主线程在 `AppRoot::on_resident_command` 处理。
  - autoplay 的 `Resident::perform` 按固定下标（`OPEN_SESSIONS_ITEM` 等）点菜单项。
  - `menu_will_open` / `menu_did_close` 维护 `menu_open`。
- **后台线程**：store / reader / search 三条，事件经 async_channel 由 `AppRoot::new` 里的 pump 批量交给主线程。定时扫描由 `spawn_auto_scan` 用 GPUI timer 驱动。
- **配置**：`AppPaths`（`main.rs`）装着各数据目录；`keyboard_tests.rs` 直接构造它再调 `AppRoot::new`，不经 `main()`。
- **下钻**：`drilldown.rs::reveal_session(id, window, cx)` 打开会话表、选中会话、只放宽挡住它的过滤；会话没有行时它直接弹 `GONE_NOTICE`（「记录已被清理」）并返回，不适合还没进索引的新会话。`say()` 在右下角提示。`show_window` 把窗口带回前台。
- **记录解析**（core）：
  - `transcript.rs::Record` 是全应用共用的记录结构，未公开的缓存字段用 `cache_field` 做字段级降级。`api-request` 的 `querySource`、`timestamp` 已解析，`cacheControl` 没有。
  - `claude/cache_events.rs::project` 把一行投影成 Request / Call / Turn / Compact。
  - `parse.rs::prompt_of(usage).0` 是这次请求的全部输入（上下文大小）。
  - `transcript.rs::opens_turn` 判断用户自己开的回合：任务通知、别的会话发来的消息不算。
- **运行中的会话**：`~/.claude/sessions/<pid>.json`，2.1.332 实测字段：
  - `pid`、`sessionId`、`cwd`、`startedAt`（ms）、`kind`（实测全是 `interactive`）、`entrypoint`（`cli` 或 SDK 的 `sdk-ts`）、`name`；
  - `status`：`idle` / `busy` / `waiting` / `shell`。`shell` 实测是「这一轮已结束、后台 shell 还在跑」，屏幕上显示 `1 shell still running`；
  - `statusUpdatedAt`。
  - Claude Code 正常退出时删掉文件，崩溃会留下。
  - 记录文件在 `<claude>/projects/<encode_project_path(cwd)>/<sessionId>.jsonl`（`claude/paths.rs`）。
- **记录里的 `api-request`**（本机 3,622 份文件全量实测）：`querySource` 只有 `repl_main_thread` 和 `sdk`；`cacheControl` 是顶层数组，1 小时 TTL 的项写 `ttl: "1h"`，5 分钟 TTL 的项**只写 `{"type": "ephemeral"}`、没有 `ttl`**，`"5m"` 从未出现。约 0.2% 的主线请求没有对应的 assistant 响应（失败、中止）。单行超过 256 KB 的记录常见（带截图的用户回合、`api-request-blob`，最大约 2 MB）。
- **系统通知**：GPUI 自带（gpui-pre 0.3.5，经 `gpui_kit::*` 可用）：
  - `App::show_system_notification(SystemNotification { tag, title, body, actions })`、`dismiss_system_notification(tag)`、`on_system_notification_response(|SystemNotificationResponse { tag, action_id }, cx| …)`；
  - macOS 实现在 gpui-pre-macos `system_notifications.rs`：
    - 第一次用到时才初始化；
    - 没有 bundle id（`make dev` 的裸二进制）就整体停用；
    - 第一次 show 时请求授权；
    - 把通知中心的 delegate 设成自己的；
    - 动作按钮的选项是 `UNNotificationActionOptions::empty()`（后台动作，点了不会像点通知本体那样激活本应用）；
  - 测试用 `TestAppContext::shown_system_notifications` / `simulate_system_notification_response`。
  - 授权状态没有对外接口。
- **herdr 0.9.5**：
  - `herdr agent list` 输出 JSON：`result.agents[]` 的 `agent_session.value` 是 agent 的 session id，另有 `pane_id`、`agent_status`（idle / working / blocked / done / unknown）、`focused`；
  - `herdr agent focus <pane>`。
  - 在 launchd 那样的精简环境里（`env -i HOME=…`）可用。二进制在 `~/.local/bin/herdr`，不在 launchd 的 PATH 里。
- **本机终端**：
  - iTerm2 里的 herdr 客户端，祖先链是 herdr → zsh → login → `~/Library/Application Support/iTerm2/iTermServer-*`（ppid 1），走不到 iTerm2.app；
  - 经 ET 连进来的客户端，祖先是 `etterminal`。
- **开发时没有通知**：`make dev` 跑的是裸二进制。`scripts/release/bundle-app.sh BINARY APP VERSION BUILD` 能拼出 .app，bundle id 写死在 `scripts/release/config.sh`。

### 方案

`asm-live` 线程每 15 秒读一遍运行中会话的 pid 文件，再增量读它们记录文件的末尾，算出每个会话的状态、缓存到期时间和上下文大小，作为快照发给主线程。主线程用 core 里的纯函数决定菜单显示什么、哪些会话该发通知，用 GPUI 的系统通知发出去。点菜单行或通知时，主线程请 `asm-live` 调 herdr 切 pane，并找出本机运行 herdr 的终端应用；主线程把它激活。找不到就落到会话表。

关键决策（跨期的见 index.md）：

1. **用 GPUI 自带的系统通知**，不自己接 `UNUserNotificationCenter`。
   - 理由：GPUI 初始化时会把通知中心的 delegate 换成自己的，两套并存会抢 delegate、丢掉点击回调。GPUI 已经处理了不在 bundle 里、授权、按钮类别这些事，还带测试替身。
   - GPUI 唯一没提供的是授权状态。所以直接依赖 `objc2-user-notifications`（与 lock 里 gpui 用的同一版本 0.3.2），只调 `requestAuthorizationWithOptions` 和 `getNotificationSettingsWithCompletionHandler`，**不设 delegate**；调用前同样先判断有没有 bundle id。
2. **提前请求授权**：GPUI 在第一次 show 时才请求授权，这时添加的通知可能在用户回答前就被丢掉。所以第一次出现 1 小时 TTL、缓存还热的会话时，由我们先调一次 `requestAuthorizationWithOptions`。
3. **轮询 15 秒，不用 FSEvents**：几十个小 JSON 加上几个文件的增量读取，开销可以忽略；提醒精度 ±15 秒，满足 PRD 的 ±1 分钟。M5 的实时监听要换 FSEvents 时，`LiveTracker::poll` 的接口不变。
4. **菜单开着时不重建 Warm Caches 段**（PRD：剩余时间不跳动）：`Resident::update` 在 `menu_open()` 时只更新固定的几行，动态段等下一次快照。`perform` 改用保存的 `NSMenuItem` 引用，不再用固定下标，因为动态行会让下标移动。
5. **终端应用的识别规则**，在 core 里找，在 app 里激活。从每个 herdr 客户端进程（进程名正好是 `herdr`，不是 `herdr-core`）往上走祖先：
   - 途经 `etterminal`、`sshd`、`mosh-server` 的跳过：是远程客户端，PRD 不管；
   - 可执行文件在 `*.app/Contents/MacOS/` 下的进程：用它的 pid；
   - 可执行文件路径含 `/iTerm2/iTermServer`：用 bundle id `com.googlecode.iterm2`。
   - 主线程用 `NSRunningApplication`（已启用的 feature）激活。
   - 激活发生在用户点击之后（菜单项或通知本体），符合 macOS 14 起「协作式激活」的要求（见 `resident.rs::bring_forward` 的注释）。
6. **会话的显示名**：优先用主线程 `rows` 里同 id 的 `project` 和 `title`（索引里有的会话）；还没进索引的新会话，用 `cwd` 的最后一段加 pid 文件的 `name`。
7. **开发期能测通知**：新增 `make dev-bundle`，用 `bundle-app.sh` 把 debug 二进制包成 `tmp/dev-bundle/Agent Session Manager Dev.app`。
   - 改用 bundle id `com.reorx.agent-session-manager.dev`：让 `config.sh` 的 `BUNDLE_ID` 可由环境覆盖；
   - 不带 Sparkle（给 `bundle-app.sh` 加开关；`updater.rs` 找不到 framework 时本来就不启用）；
   - ad-hoc 签名后启动。
   - 不用正式的 bundle id，免得和已安装的正式版共用通知权限、Launch Services 记录。
8. **测试隔离**：`AppPaths` 加 `live: LiveConfig { herdr: Option<PathBuf>, poll_interval, clock_offset_ms }`。`from_env()` 读 `ASM_HERDR`、`ASM_LIVE_CLOCK_OFFSET_MS`；测试里构造的 `AppPaths` 默认 `herdr: None`、不起 `asm-live`，需要时由测试显式给假 herdr 和短间隔。系统通知的点击回调注册在 `AppRoot::new`（不在 `main()`），`keyboard_tests` 里才收得到 `simulate_system_notification_response`。

### 数据变动

- 索引、账本、`state.json` 都不变，不提升 `SCHEMA_VERSION`。
- `transcript.rs::Record` 新增 `cache_control: Option<Vec<CacheControlEntry>>`（`#[serde(rename = "cacheControl", default, deserialize_with = "cache_field")]`），`CacheControlEntry { value: Option<CacheControlValue> }`，`CacheControlValue { kind: Option<String> /* rename "type" */, ttl: Option<String> }`。只在 `live` 里读；索引的解析结果不变。
- core 新类型（`live/mod.rs`）：
  - `LiveSession { session_id, pid, cwd, name, status: LiveStatus, transcript: Option<PathBuf>, cache: Option<CacheWindow> }`；
  - `LiveStatus { Idle, Waiting, Busy, Unknown }`，其中 `shell` 记为 `Idle`；
  - `CacheWindow { request_ms, ttl_ms, expires_ms, context: u64, model: String }`。第 2 期再加闲置段的字段。
- `crates/core/tests/fixtures/gen_fixtures.py` 新增 `live/` 下的记录文件和 pid 文件（含 1 小时和省略 `ttl` 的 api-request、没有响应的 api-request、SDK 的 pid 文件和请求、subagent 请求、压缩、跨 256 KB 边界的行、单行超过 256 KB）。

### 逻辑变动

**core**（`agent-session-core`）

- `lib.rs`：`pub mod live;`
- `live/procs.rs`：
  - `read_pid_files(dir: &Path) -> Vec<PidFile>`：逐个文件宽松解析，坏文件跳过；只要 `kind` 为 `interactive` 或缺失、且 `entrypoint` 为 `cli` 或缺失的。
  - `is_alive(pid, started_at_ms) -> bool`：用 `libc::proc_pidinfo(PROC_PIDTBSDINFO)` 取进程启动时间，和 `startedAt` 相差 120 秒以内才算活着，排除 pid 被复用；调用失败时退回 `kill(pid, 0)`。
  - `local_terminal() -> Option<TerminalHint>`：按方案第 5 点，用 `proc_listallpids`、`proc_pidpath`、`pbi_ppid`。`TerminalHint { Pid(i32), Bundle(&'static str) }`。
- `live/tail.rs`：`TailState`，增量维护一个会话的缓存事实。
  - `TailState::open(path)`：从文件尾往前读，窗口从 256 KB 起每次翻倍（上限 8 MB），每个窗口都从 EOF 整段读起、只丢窗口最开头一条不完整的行；读到最后一次有效主线请求和最后一次主线调用就停。这样跨块的行、单行超过 256 KB 的记录都不会丢；到上限还没找到，`window()` 为 `None`。
  - `TailState::append(&mut self, path)`：从上次的 offset 读追加的完整行，最后不完整的一行留到下次。文件变短（被重写）就重新 `open`。
  - `fold(line)` 用 `Record` 解析：
    - `api-request` 且 `querySource == "repl_main_thread"`：存为 `pending`（`id`、`timestamp`、`ttl`），不立刻生效。TTL：`cacheControl` 最后一项的 `type == "ephemeral"` 时，`ttl == "1h"` 为 1 小时，`ttl` 缺失或 `"5m"` 为 5 分钟（显式覆盖上一次）；`cacheControl` 整体缺失或为空时沿用上一次，一开始没有就按 5 分钟（偏保守：最多是少提醒）。
    - 不是 sidechain、模型不是 `SYNTHETIC_MODEL`、带 usage 的 assistant 记录：把 `pending` 提交为 `request_ms` / `ttl`，更新 `context = prompt_of(usage).0` 和 `model`；没有 `pending` 时只更新 `context`。没有响应的请求永远不提交。
    - `system` 且 `subtype == "compact_boundary"`：标记 `compacted_after_call`，直到下一次主线调用。
  - `window(&self) -> Option<CacheWindow>`：没有已提交的请求或已压缩时为 `None`。
  - 不变量（写测试）：对任意切分点，`open(前半) + append(后半)` 与 `open(全文)` 给出相同的 `CacheWindow`。
- `live/mod.rs`：`LiveTracker { claude: ClaudeDir, tracked: HashMap<String, Tracked> }`，`poll(&mut self) -> Vec<LiveSession>`：
  - 读 pid 文件、判断进程是否活着；
  - 找记录文件：先按 `cwd` 编码的目录，找不到再在 `projects_dir` 下各目录里找 `<id>.jsonl`，结果缓存；
  - 文件的 `len` / `mtime` 变了才 `append`；进程已退出的会话从 `tracked` 里删掉。
- `live/policy.rs`（本期部分）：
  - 常量：`MIN_CONTEXT = 50_000`、`REMIND_BEFORE = 10 min`、`HOUR_TTL = 3_600_000`。
  - `warm(sessions, now_ms) -> Vec<WarmEntry>`：状态为 Idle / Waiting / Unknown、上下文 ≥ 门槛、`expires_ms > now_ms` 的会话，按剩余时间升序；`WarmEntry` 带 `expiring: bool`（1 小时 TTL 且剩余 ≤ 10 分钟）。
  - `Reminders { notified: HashMap<String, i64> }`：值是提醒过的那个周期的 `request_ms`。
  - `Reminders::due(&mut self, entries, now_ms) -> Vec<Due>`：1 小时 TTL、`expiring`、这个周期还没提醒过的会话；返回后记为已提醒；退出的会话顺手清掉。
- `live/herdr.rs`：
  - `Herdr::locate(configured: Option<&Path>) -> Option<Herdr>`：依次找配置的路径（`ASM_HERDR`）、`PATH`、`~/.local/bin/herdr`、`/opt/homebrew/bin/herdr`、`/usr/local/bin/herdr`。
  - `agents() -> Result<Vec<HerdrAgent>>`：serde 宽松解析，取 `pane_id`、`agent_status`、`agent_session.value`、`focused` 和区分 agent 种类的字段（字段名步骤 0 确认）。
  - `focus(pane) -> Result<()>`。
  - 子进程 3 秒超时。错误往上抛，由 `asm-live` 线程处理（顶层才处理错误）。

**app**（`agent-session-manager`）

- `Cargo.toml`：加 `objc2-user-notifications = { version = "=0.3.2", default-features = false, features = ["std", "block2", "UNUserNotificationCenter", "UNNotificationSettings"] }` 和 `block2 = "0.6"`（与 lock 一致）。
- `live.rs`（新）：
  - `Live::spawn(claude, config) -> (Live, Receiver<LiveEvent>)` 起 `asm-live` 线程，循环 `requests.recv_timeout(config.poll_interval)`：
    - 超时或 `PollNow`：先 `tracker.poll()`；装了 herdr 时再调一次 `herdr agent list`（实测约 5 ms），只保留 Claude 的、`agent_session.value` 对得上 pid 文件会话 id 的，得到 session id 到 pane 的对照；然后发 `LiveEvent::Snapshot { at_ms, sessions, panes }`。主线程据此在点击时就知道会话在不在 herdr 里，第 2 期也要用；
    - `Focus(id)`：查 herdr。找到 pane 就 `focus`，再发 `Focused { id, terminal: local_terminal() }`；找不到发 `NotInHerdr { id, gone }`（`gone` = 进程已退出）。
  - herdr 在线程启动时找一次，`Focus` 时找不到再找一次。
  - `now_ms` 加 `config.clock_offset_ms`，让真实会话很快走到第 50 分钟（只供验收）。
- `reminder.rs`（新，纯函数，带测试）：
  - 菜单行文字：`cw_edge · Fix login flow…  8m · 152k`，等你操作时加 `· waiting`，进入最后 10 分钟时前面加 `⏳`。
  - `and N more`、`No warm caches`。
  - 通知内容：单个、合并、等你确认几种情况。
  - 通知 tag：`cache:<session_id>:<request_ms>` 或 `cache:many:<at_ms>`，以及解析它的 `parse_tag`。
- `notify_auth.rs`（新）：`request()` 和 `query(tx)`（结果是 `denied: bool`），都先判断 `NSBundle::mainBundle().bundleIdentifier()`。
- `resident.rs`：
  - `ResidentView` 加 `expiring: usize`、`warm_rows: Vec<WarmRowView>`、`more: usize`、`notifications_off: bool`；标题 = 现有的费用标题（可为空）后面追加 `⏳N`，非空时中间一个空格，空时只有 `⏳N`。
  - 在 Scanned 行和第一条分隔线之间插入 Warm Caches 段：分隔线、灰色小标题 `Warm Caches`、行……
  - `Resident::update` 按方案第 4 点重建这一段。
  - `ResidentCommand` 加变体后不再是 `Copy`。新增：`GoToSession(String)`、`ShowMenu`、`OpenSessionsList`、`OpenNotificationSettings`。
  - 新 selector：
    - `goToSession:`：用 `representedObject` 里的 session id 发 `GoToSession`。
      - 行的 `tag` 记着这个会话在不在 herdr 里。不在的，在回调里当场 `bring_forward()`：协作式激活只认紧跟着点击的请求，等 `asm-live` 回话再激活就晚了。
      - 在 herdr 里的不调：本应用不该到前台，要到前台的是终端；
    - `openSessionsList:`（`and N more`）；
    - `openNotificationSettings:`。
  - `perform` 改为保存的 item 引用。
  - `pub fn activate_terminal(hint)`。
- `main.rs`（`AppRoot`）：
  - 字段 `live`、`_live_pump`、`reminders`、`warm`、`notifications_off`。
  - `AppRoot::new` 里注册 `cx.on_system_notification_response`，直接更新 `AppRoot`：单个会话的通知（点本体或 `Go to Session`）→ 同 `GoToSession(id)`；合并的通知 → `ShowMenu`。
  - `on_live_events`：按 `Snapshot` 更新 `warm`；`due` 不为空就 `cx.show_system_notification`；更新 `ResidentView`；第一次出现 1 小时 TTL 的会话时 `notify_auth::request()`，之后每分钟最多 `query` 一次。
  - `GoToSession` 发 `LiveRequest::Focus`；`Focused` 时调 `resident::activate_terminal`；`ShowMenu` 调 `Resident::pop_up_later(None)`；`OpenNotificationSettings` 用 `cx.open_url("x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=<bundle id>")`。
  - `NotInHerdr`：`show_window`、切到 Sessions 视图。表里有这一行就 `reveal_session`；没有行且会话没退出，记下 `pending_reveal = Some(id)`、请求一次扫描，扫描结束事件里再 `reveal_session` 并清掉；`say(…)` 的提示在两种情况下都发。`gone` 的会话按「已经退出」提示，不选中。
  - 第一次关窗的说明框（`RESIDENT_NOTICE_DETAIL`）加一句「应用没开着就没有缓存提醒」。
- `Makefile`、`scripts/release/config.sh`、`scripts/release/bundle-app.sh`：加 `dev-bundle`（方案第 7 点）。
- `scripts/screenshot-resident.sh`：菜单多了一段，`RESIDENT_CLICK=1` 用的点击坐标和标题校验随之更新；脚本用的 claude 目录里不放存活的 pid 文件。

### 实施步骤

- [ ] 0. **实测**（只读，不写功能代码），结果写进 `tmp/2026-11-23-cache-expiry-reminder/reminder-probe.md`，改变设计的地方回来改本节：
  - `herdr agent list` 的真实 JSON：区分 Claude / Codex / agy 的字段名与取值，`focused` 的含义；
  - 多个 herdr 客户端（本机 iTerm2 加 ET 客户端）时 `agent focus` 切的是哪个；
  - `make dev-bundle` 的 ad-hoc 签名 .app 能不能弹授权框并送达通知；
  - 点通知本体和点 `Go to Session` 按钮后，本应用和 iTerm2 各自能否被激活（两项分开记）。
- [ ] 1. **fixture 和记录解析**：先在 `gen_fixtures.py` 生成 `live/` fixture，写 `tail.rs` 的行为测试（到期时间、1h / 省略 `ttl` / 1h→5m 降级、没有响应的请求不生效、sidechain 不算、压缩后不热、增量等于全量、记录跨 256 KB 边界、单行 > 256 KB），再给 `Record` 加 `cache_control`，实现 `TailState`。跑 `cargo test -p agent-session-core`。
- [ ] 2. **pid 文件与进程**：先写测试（临时目录里的 pid 文件；SDK 的 `entrypoint` 被过滤；用测试进程自己的 pid 和启动时间算活着；不存在的 pid；`startedAt` 对不上算死；坏 JSON 跳过；`shell` 记为 Idle），再实现 `procs.rs`。`local_terminal` 的祖先判断抽成吃「(pid, ppid, path) 列表」的纯函数来测，含 iTerm2、ET、`.app` 三种链。
- [ ] 3. **策略**：先写 `policy.rs` 的测试（门槛、5 分钟 TTL 不提醒、在忙不提醒、已过期不提醒、同一周期只提醒一次、新周期再提醒、同一次合并、首次看到时已不足 10 分钟用实际分钟数），再实现。
- [ ] 4. **herdr**：用步骤 0 录下来的 `agent list` 输出（去掉路径隐私）测解析；用 `AppPaths` 里的 herdr 路径指向一个记录参数的 shell 脚本测 `focus` 和超时。
- [ ] 5. **`asm-live` 线程和 `LiveTracker`**：在 fixture 目录上跑 `poll`，验证追加一行后快照更新。
- [ ] 6. **菜单**：`reminder.rs` 和 `resident.rs` 的格式化纯函数测试（标题的各种写法加沙漏、行、`and N more`、空状态），再接 `Resident::update`；更新 `screenshot-resident.sh`。
- [ ] 7. **通知**：在 `keyboard_tests.rs` 式的无界面窗口里，用临时 claude 目录（pid 文件指向测试里起的 `sleep` 子进程）、`LiveConfig` 里的 `clock_offset_ms` 和假 herdr，断言 `shown_system_notifications` 的标题、正文、tag；再用 `simulate_system_notification_response` 断言跳转请求。并确认现有的 `keyboard_tests` 不起 `asm-live`、不执行真实 herdr。
- [ ] 8. **跳转**：先在会话表上验证 `NotInHerdr` 的退路（含还没进索引的新会话），再在真实 herdr 上验证 `Focused`；点通知本体和点按钮分别实测。
- [ ] 9. **`make dev-bundle` 和授权**：开发包里第一次出现 1 小时 TTL 的会话时弹授权框；拒绝后出现 `Notifications Off…`。
- [ ] 10. **实机验收**（见下）、更新文档、提交。验收时窗口关着放 30 分钟，看 `live: tick` 日志的间隔是否漂移，结果记进「以后再做」的 App Nap 一项。

### 测试与验证

| PRD 验收标准 | 自动化测试 | 实机验收 |
|---|---|---|
| 第 50 分钟收到通知，正文是项目名、标题、上下文 | `policy.rs`（到点）、`reminder.rs`（正文）、GPUI 测试（`shown_system_notifications`） | 开发包 + `ASM_LIVE_CLOCK_OFFSET_MS=2_940_000`，在一个真实的闲置会话上等通知，截图 |
| 同一周期只通知一次，新周期再通知 | `policy.rs` | 同上，在会话里发一条消息后再等一次 |
| 两个会话合并成一条，点它弹出菜单 | `policy.rs`、`reminder.rs`、GPUI 测试（模拟点击 → `ShowMenu`） | 两个会话同时到点 |
| 在忙、小上下文、5 分钟 TTL、已过期、SDK 都不通知 | `policy.rs`、`tail.rs`（TTL）、`procs.rs`（SDK） | — |
| 1h → 5m 降级后按 5 分钟算 | `tail.rs` | — |
| 标题 `⏳N` | `resident.rs` 的标题测试 | 菜单栏截图 |
| Warm Caches 列表、排序、标记、空状态 | `reminder.rs`、`policy.rs::warm` | `make screenshot-resident` 扩展一步，截打开的菜单 |
| herdr 会话跳到 pane、终端到前台 | `procs.rs`（终端识别）、`herdr.rs`（假 herdr） | 真实 herdr：点菜单行、通知本体、`Go to Session` 按钮 |
| 不在 herdr 的会话落到会话表并提示 | GPUI 测试（`NotInHerdr` → 选中行 / 扫描后选中 + 提示） | 不经 herdr 起一个 claude 会话后点它 |
| 拒绝权限后的 `Notifications Off…` | `resident.rs` 视图测试 | 开发包里拒绝授权 |
| CPU 无明显增加 | — | 开一小时，`ps -p <pid> -o time=` 前后对比 |

- 实机验收按 AGENTS.md「验收流程」：不发按键，不动剪贴板；菜单用 autoplay 打开，点击前用 `winid.swift --at` 确认。
- 系统通知是系统界面，按窗口 ID 截不到，用 `screencapture -R` 截屏幕右上角。agent 没有屏幕录制权限时，把截图脚本交给用户在自己的终端里跑（见记忆 agent-cannot-screencapture）。
- 验收产物放 `tmp/2026-11-23-cache-expiry-reminder/`。

### 风险与待定

- **pid 文件是未公开格式**：字段改名或去掉 `status` 时，Unknown 状态按闲置处理，最多多提醒几次；整个目录消失则功能失效。`read_pid_files` 读不到任何文件、但最近 10 分钟有记录文件被写过时，打一行日志，便于发现。
- **激活 iTerm2**：从通知本体点进来时，本应用被系统激活，再激活别的应用一般会被允许；从菜单点进来时，本应用不在前台（Accessory）；点 `Go to Session` 按钮是后台动作，本应用不会被激活，可能激活不了 iTerm2。步骤 0、8 实测，不行就先 `NSApp.activate()` 再 `activateWithOptions`，仍不行就写进已知限制。
- **混合 TTL**：读到 5 分钟 TTL 缓存前缀时，即使请求改带 1 小时 TTL，那段前缀仍只续 5 分钟（`kb/refs/claude-api-prompt-caching.md`）。提醒按最后一次请求自己的 TTL 算，这种会话可能比提醒的更早过期；已知局限，不处理。
- **第一次的通知可能丢**：授权框没回答前加的通知会被丢掉。只影响第一次，可接受。

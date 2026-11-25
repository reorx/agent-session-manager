---
created: 2026-11-26
tags:
  - agy
  - gpui
  - screenshots
---

# 截图导览不抢前台（agy-tour-bg）

## 协调者摘要（agy-tour-bg）

- 结果：除 `screenshot-resident` 外，所有设了 autoplay 变量的启动都在后台：不激活应用、窗口不成为 key window，并浮在其他应用的窗口之上（`crates/app/src/launch.rs`）。正常启动和菜单栏常驻导览照旧拿前台和键盘。`screenshot-clicks` 不设导览变量，按正常启动；它和 `screenshot-resident` 的文件头写明了为什么要真前台。
- 提交：见本文件所在的提交（代码、测试、文档和本总结在一起）。
- 测试：`launch::tests` 4 条（正常启动拿前台且 `WindowOptions.focus`、各导览不拿、常驻那条拿、选导览的先后顺序与旧代码一致）。两个变异（各导览改回前台、窗口总拿键盘）都被抓到。`make test` 最终一次：35 组、1192 通过、0 失败、21 ignored，退出码 0（`tmp/2026-11-25-agy-integration/agy-tour-bg/make-test-final.txt`）。`make test-screenshot-resident` 26 条全过。
- 实机：9 个导览（`screenshot`、`-search`、`-detail`、`-cost`、`-codex`、`-agy`、`AGY_TOUR=read`、`-usage-view`、`-usage`）用同一份冻结数据各跑两轮：旧二进制（ee5d13a）和新二进制，各 70 张截图。新二进制 9 个全部退出码 0，usage-view 的判定 `all checks passed`。每张截图后查前台：新版从头到尾是 Finder；旧版在 7 个导览的每张截图时都在前台，新加的检查都报了出来（反向对照）。截图在 `agy-tour-bg/screenshots/{before,after}/`，拼图在 `screenshots/diff/<导览>-after.png`，都用 Read 看过。
- 前后对比：70 对截图差 273–7242 像素（全图 537 万像素，至多 0.14%），差异区域只有标题栏（红绿灯和标题字变灰）、四个圆角、状态栏的耗时和索引大小。另外三处已查明原因：Today 图的「现在」线和 `as of` 时间（两轮相隔 5 分钟）；滚动条滑块（旧版窗口激活，停在表格上的指针让它显示）。正文内容没有变。逐对结果见 `agy-tour-bg/compare-results.txt`。
- 自己的决定：(1) 浮在最上层（floating level + `orderFrontRegardless`），不只是不激活。原因：不激活的应用 `orderFront:` 时，窗口排在前台应用的 key window 后面，实测被 Finder 盖住 57%；完全被盖住时 GPUI 停掉 display link，截到的会是旧帧。(2) 导览选择只在 `Tour::from_vars` 判断一次，`main()` 和 `AppRoot::new` 共用；收藏的 autoplay 也走后台。(3) `winid` 找主窗口改为认 normal 和 floating 两个层级。第一轮新版全部失败就是因为它只认 layer 0，证据在 `screenshots/after-r0-winid-layer/`。(4) 前台检查只打 `WARNING`，不改退出码。
- 未验证：没有在用户正往终端打字时跑（凌晨 1 点，用户空闲）。「不抢键盘」的依据是应用没被激活、窗口不是 key window，并且 `lsappinfo front` 全程不变。codex 的 `read` / `cache` 模式、收藏 autoplay、`screenshot-clicks`、`screenshot-resident` 没有实跑：它们的启动方式由单测覆盖，脚本本身只改了注释。没有试过前台应用全屏（另一个 Space）的情形。
- 交给协调者：见「交给协调者」一节，主要是 `AGENTS.md` 截图条目可以加一句。
- 返工 r1（审阅 T1、T4）：激活、浮起改由 `Launch::activates` / `floats` 回答并有断言；导览先后顺序两两都有断言；agy 两条导览各自的脚本由 keyboard 测试断言。审阅的 L5、L6、L9、L10、L11 都被抓到，只剩 `main()` 里执行的两行测不到。见文末「返工 r1」。

## 改了什么

| 文件 | 改动 |
|---|---|
| `crates/app/src/launch.rs`（新） | `Tour`：环境变量要哪个导览，顺序和旧的 if 链相同；三个 gate 变量为空时不算。`Launch::for_tour`：没有导览或是常驻导览时为 `Front`，其余为 `Background`。`Launch::window_options`：主窗口的 `WindowOptions`，`focus` 只在 `Front` 时为真。`float_window`：取 NSWindow，`setLevel(NSFloatingWindowLevel)` 后 `orderFrontRegardless()`，再打一行 `launch: in the background, …`。测试窗口没有 NSWindow，什么也不做 |
| `crates/app/src/main.rs` | `AppRoot::new` 的 if 链换成 `match Tour::from_env()`。`main()` 由 `Launch` 决定是否 `cx.activate(true)` 和 `focus`，`Background` 时在 `open_window` 里调 `float_window` |
| `crates/app/src/resident.rs` | `ns_window` 改为 `pub(crate)` |
| `crates/app/src/agy_tour.rs` | 文件头注释：后台不再是 agy 独有 |
| `scripts/shot-lib.sh` | 新增 `front_pid_name` / `watch_front` / `check_front` / `front_report`（只读 LaunchServices）。改名是为了不和 `screenshot-resident.sh` 自己的 `front_app` 冲突 |
| `scripts/screenshot{,-search,-detail,-cost}.sh` | 改为 source `shot-lib.sh`（用 `build_winid`，行为与原来内联的编译相同）；加前台检查；文件头写明后台启动，`ASM_DB` 可用 |
| `scripts/screenshot-{codex,agy,usage,usage-view}.sh` | 加前台检查，文件头补一句后台启动。`screenshot-usage.sh` 去掉了「窗口激活会触发自动扫描」的说法 |
| `scripts/screenshot-clicks.sh`、`scripts/screenshot-resident.sh` | 只在文件头加注释，说明为什么要真前台 |
| `scripts/winid.swift` | 按名字或 pid 找主窗口时，认 `kCGNormalWindowLevel` 和 `kCGFloatingWindowLevel`；菜单（101）和菜单栏项（25）仍然排除 |
| `kb/docs/gpui-kit-guide.md` | 「脚本化交互与截图」：新增一节「导览在后台跑，不抢前台」（做法、原因、后果、例外）；agy 那一行去掉「这条导览不激活」；`shot-lib.sh` 那段改成所有脚本共用 |
| `kb/docs/app-architecture.md` | 「键盘焦点」补一段：窗口里的焦点与应用是否在前台无关，以及导览怎么起来；「相关文件」加 `launch.rs` |

## 为什么要浮起来

GPUI 在窗口的遮挡状态变成「不可见」时停掉 display link（`gpui-pre-macos` 的 `window_did_change_occlusion_state`），之后不再绘制；`start_display_link` 也先看遮挡状态。只做 agy 导览原来那一步（`focus: false`、不 `activate`）时，窗口靠 `orderFront:` 出现。按 AppKit 的规则，应用不在前台时，窗口排不到 key window 前面。

实测（`zorder.swift`，列出窗口的 z 序和上面压着什么）：

- 旧的后台方式下，前台的 Finder 窗口压在 app 窗口上，盖住 57–61%。
- 屏幕熄灭时，loginwindow 的全屏窗口盖住 100%。

用户平时在一个大终端里工作，终端一旦完全盖住窗口，导览照样走、日志照样打，截到的却是旧帧，而且没有任何报错。

浮起来以后（`zorder-after.txt`），app 窗口在 level 3，上面只有 Dock 的透明全屏窗口和指针本身，Finder 的窗口在它下面，前台仍是 Finder。代价：

- 导览期间窗口盖在用户的窗口上，用户没法把它压到下面去。不过以前前台跑时同样盖着。
- 用户点它会激活应用，之后的按键就会进 app，`check_front` 会报出来。

GPUI 的 `WindowKind::Floating` 没有用：它建的是 NSPanel（`GPUIPanel`），外观不同，而且 NSPanel 默认在应用失活时隐藏。

非激活窗口的动画限到 30fps（`WindowOptions.inactive_frame_interval`），不影响截图：每一步都要等稳定后才截。

## 截图

- 数据：`agy-base/fz/claude`（只读）。`fz/codex`、`fz/agy` 各 `cp -c -R` 一份到 `agy-tour-bg/data/`。agy 的克隆放在一次性 home 的 `.gemini/antigravity-cli`，并照 P1 的做法把 `10e7beae` 的会话库移到 `aside/`，当作「不能恢复」的样本。
- 索引：用 `asm index` 先建一份（4887 个会话，42 秒），两轮共用。两轮的 `SCHEMA_VERSION` 相同；`screenshot-usage` 会重建它，所以排在每轮最后。
- 驱动脚本：`agy-tour-bg/run-tours.sh <label> <binary> [导览…]`。两轮都用这次改过的脚本，变的只有二进制。
- 两轮都跳过的步骤：detail 的 `special`（没设 `ASM_AUTOPLAY_SPECIAL`）和 `big-session`（冻结副本里没有 70MB 的那个会话），cost 的 `cache-breaks` / `cache-note`（没设 `ASM_AUTOPLAY_CACHE_SESSION`），agy 阅读的 `read-empty` / `read-history`（副本里没有这种会话）。
- 截图前后的前台（各导览日志的 `front app:` 行，`screenshots/<label>/<导览>.log`）：
  - 新版：9 个导览都是「Finder before the launch, Finder now」，没有一条 `WARNING`。
  - 旧版：除 agy 的两个导览外，每张截图时 app 都在前台。agy 的两个导览在旧版里本来就是后台。
- `HIDIdleTime`：脚本里的 `wake-screen` 用 `caffeinate -u` 唤醒屏幕，会把它清零（日志里有一次 `idle=9s`，就是 3 秒前唤醒造成的）。所以用户是否空闲要在 `wake-screen` 之前看。

## 交给协调者

1. `AGENTS.md`「开发命令」的截图条目可以补一句：「autoplay 导览在后台跑（不激活、不拿键盘，窗口浮在最上层，`launch.rs`），跑之前不用等用户空闲；`screenshot-clicks` / `screenshot-resident` 要真前台，照旧先确认空闲」。「验收流程」第 3 条不用改。
2. 用旧构建（如 `agy-base` 的 `92e8312`）跑导览做对比时，旧二进制仍会抢前台，只有 agy 导览例外。以后的对比要么挑用户空闲时跑，要么只拿新构建跑导览。
3. 留下的：`tmp/2026-11-25-agy-integration/agy-tour-bg/` 约 170 MB。其中截图：两轮各 70 张，每轮约 66 MB；拼图和裁图约 41 MB。另有日志、`compare-results.txt`、驱动和比对脚本、`zorder.swift`。数据克隆、索引、二进制副本、探针目录、usage-view 第二次启动建的索引都已删除。

## 返工 r1

审阅（`tmp/2026-11-25-agy-integration/agy-p2-review/review-tour-bg.md`）的 T1、T4 两条，T2、T3、T5 没改。行为不变，所以没有重跑截图和 `make test`。

**T1：激活和浮起要能测。** 两个判断从 `main()` 挪进 `Launch` 的纯函数：

- `Launch::activates()`：`Front` 为真。`main()` 照它决定是否 `cx.activate(true)`。
- `Launch::floats()`：`Background` 为真。`main()` 照它决定是否 `float_window`。

`main()` 不再自己比较枚举值。`launch::tests` 的三条都加了断言：

- 正常启动：激活、不浮起。
- 各导览：不激活、浮起。
- 菜单栏常驻导览：激活、不浮起。

**T4：先后顺序和映射。**

- 顺序：`the_first_tour_asked_for_wins_in_the_old_order` 改成按旧 if 链的顺序列出 10 个变量，两两组合（45 对）都断言排在前面的那个胜出。原来那几条零散的断言并进了这张表，保留的只有三条：agy 非 read 值、空 gate 跳过、search 加 resident 时仍走后台。
- 映射：`AppRoot::new` 里的 `match` 抽成 `AppRoot::start_tour`（只是搬家，`new` 仍只调它一次）。新增 `keyboard_tests::each_agy_tour_starts_its_own_script`：
  - 依次对 `Tour::AgyRead`、`Tour::Agy` 调 `start_tour`，拿到的任务立刻丢掉，脚本不会运行。
  - 看两个脚本在 spawn 之前同步留下的记号：阅读导览设 `labels_bounds`，菜单导览设表格的 `row_bounds`。
- 只测了 agy 这一对：它们共用 `ASM_AGY_AUTOPLAY` 一个变量，只靠值区分，接错了不容易看出来。其他导览各有自己的变量，接错时跑一次导览就会发现。要在测试里区分它们，得逐个找每个脚本在启动前留下的可观察状态，没有的还要加，这次没做。

**测试结果**（`tmp/2026-11-25-agy-integration/agy-tour-bg/`）：

- `cargo test -p agent-session-manager launch`：5 条通过（`r1-launch-tests.txt`）。
- keyboard_tests 里和启动相关的 5 条通过（`r1-tests.txt`）：新加的、启动后焦点在表格、autoplay 的过滤排序、重开恢复视图、Labels 记录位置。

**变异核对**：

- 方法：在 `git archive HEAD` 加上本次三个文件的导出树里跑，用自己的 `CARGO_TARGET_DIR`；脚本是 `mutate-r1.py`，结果在 `mutations-r1.txt`。
- 基线：app 全量 410 条通过（`r1-baseline.txt`）。
- 每个变异先跑相关的 5 条；都没失败，再跑 app 全量。

审阅里 L9 / L10 改的是 `main()` 的 `if launch == …`，那一行已经不存在。下表按同样的意思改到新函数上，`b` 是更粗的改法：

| 变异 | 结果 |
|---|---|
| L5 search 先于 spike | 被 `the_first_tour_asked_for_wins_in_the_old_order` 抓到 |
| L6 cost 先于 detail | 同上 |
| L9 `floats()` 改成 `Front` 为真（正常启动浮起、导览不浮） | 被 `launch::tests` 三条全部抓到 |
| L9b `floats()` 恒为真 | 被 `a_launch_without_a_tour_…` 和 `the_menu_bar_tour_…` 抓到 |
| L10 `activates()` 改成 `Background` 为真（导览激活应用） | 被 `launch::tests` 三条全部抓到 |
| L10b `activates()` 恒为真 | 被 `every_tour_but_the_menu_bar_one_…` 抓到 |
| L11 `AgyRead` 启动 `agy_autoplay` | 被 `each_agy_tour_starts_its_own_script` 抓到 |
| L11b `Agy` 启动 `agy_read_autoplay` | 同上 |
| M1 `main()` 写成 `if !launch.floats()` | 存活（app 全量 410 条） |
| M2 `main()` 写成 `if !launch.activates()` | 存活（app 全量 410 条） |

M1、M2 存活的原因：

- 剩下的只有 `main()` 里照着答案执行的那两行 `if`，它们的效果在无界面测试里看不到。GPUI 测试平台的 `activate` 是空函数，测试窗口也没有 NSWindow，`float_window` 什么都不做。
- 把这两行再包进 `Launch` 的方法也一样：包进去之后，执行效果的那一行同样测不到。
- 这两行出错时，截图脚本的前台检查（`check_front`）能抓到导览激活了应用；z 序是否改变，只能靠截图或 `zorder.swift` 看。

**改动的文件**：

- `crates/app/src/launch.rs`：`activates`、`floats` 和测试。
- `crates/app/src/main.rs`：抽出 `start_tour`，`main()` 改为调用 `activates` / `floats`。
- `crates/app/src/keyboard_tests.rs`：新测试。
- `kb/docs/app-architecture.md`：「键盘焦点」那段和「相关文件」里的 `launch.rs`。

**清理**：导出树和它的 target（2.6 GB）已删除。留下 `mutate-r1.py` 和 `mutations-r1.*`、`r1-*.txt` 几个小文件，目录仍约 170 MB，几乎全是截图。

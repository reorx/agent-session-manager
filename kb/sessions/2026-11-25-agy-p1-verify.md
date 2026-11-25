---
created: 2026-11-25
tags:
  - agy
  - antigravity
  - agent-session-manager
  - verify
---

# agy-p1-verify：agy 接入 P1 实机验收（4f15c7b）

## 协调者摘要（agy-p1-verify）

- 结果：**S1–S5 全部通过**。只有 Claude + Codex 时与 `agy-base/bin` 旧版无可见变化。没发现阻断项。
- 发现（建议级，是否返工由你定）：①31 条有日志的会话里有 9 条，`First prompt` 显示的是 agy 自动生成的标题，不是首条输入；②只删了摘要行、日志还在时，Finder 可定位日志，但收藏、导出的置灰原因写「its log is gone」；③默认窗口宽度下，状态栏的 agy 提示被截断并和中间文字挤在一起。
- 提交：无。证据在 `tmp/2026-11-25-agy-integration/agy-p1-verify/`（`screenshots/`、`logs/`、`scripts/`）。
- 方法上的偏离：S2/S4/S5 的驱动和逐行操作清单用了**我在导出树里加的验收驱动**（`scripts/verify_tour.rs`，只调应用自己的函数），不是原版二进制；原版二进制跑了自带导览、重启恢复、隐藏项目、新旧版对比、窗口激活扫描。
- 恢复命令实际执行了一次（隔离 `HOME`，带空格和单引号的路径）：回到同一 `conversation_id`，真实 `~/.gemini` 的会话列表没变。
- 未验证：Finder 定位 / 打开项目的实际调用（只验了可用性和目标路径）；`⌘C` / `⇧⌘C` 实际按键和剪贴板（按约束没做）；10 分钟定时扫描没等满。
- 我启动的 app 都已退出（`pgrep` 里只剩用户的 37127），`target/` 已删。`db/`（5.6G，多为 APFS 克隆和索引副本）可在签收后清理。

## 环境与方法

- 版本：`git archive 4f15c7b` → `src/`，独立 `CARGO_TARGET_DIR` 构建。原版二进制 `bin/app`、`bin/asm`。
- 数据：`agy-base/fz/{claude,codex,agy}` 的 `cp -c -R` 副本。agy 副本放在一次性 `home/.gemini/antigravity-cli`（默认根，能恢复）。`ASM_*` 全部显式指向副本。
- 为覆盖规格里的形态，对副本做的改动（`scripts/mutate.py`、`s4.py`、`s5.py`、`hold-running.py`）：带空格和单引号的工作目录、已删除的工作目录、多工作区、子会话、运行中（写连接一直开着，`-wal` 存在）、挪走一个 `conversations/<id>.db`、history 里加两条仅历史记录（其中一条 ID 不是 UUID）。
- 验收驱动 `bin/app-harness`：在同一导出树上加一个读命令文件的模块（切过滤、选行、滚动、手动 / 自动扫描、重建、按行导出应用算出的操作可用性、给自己窗口发点击）。产品逻辑没改。
- 前台：大部分运行用后台模式（`ASM_AGY_AUTOPLAY`，不激活）。需要前台的几次（新旧版对比、窗口激活）都在空闲 ≥ 25 秒后启动：用过一次 cliclick 点 Source 下拉（点前确认窗口归属），挪过一次鼠标，用 `open -a Finder` 切走、System Events `set frontmost` 切回。没发按键，没碰剪贴板。

## S1：混排、Source 过滤、隐藏项目 — 通过

- `cw_edge` 下 Claude、CODEX、AGY 三种行按时间混排：`screenshots/tour/3-mixed.png`。
- Source 下拉有 Antigravity（36）：`screenshots/s1-source-menu.png`；选中后只剩 agy 行（`logs/dump-agy.tsv`，34 行，6 个空会话默认隐藏）。
- 原版二进制重启后仍是 Antigravity：`screenshots/s1-restart-agy.png`、`logs/state-s1-restart-agy-after.json`。
- 隐藏 `cw_edge`：All 下 4884 → 4580（正好少掉 Claude 212 + Codex 86 + agy 6 = 304），Antigravity 下 36 → 30：`screenshots/c-hidden.png`。

## S2：各种形态与降级 — 通过

| 形态 | 结果 | 证据 |
|---|---|---|
| 普通 / 自定义 agent（`chatonly`） | Metadata 正确 | `screenshots/c-grid1.png` |
| 运行中（有 `-wal`） | `Status running · not fully idle` | `screenshots/m-running.png` |
| 子会话 | Kind Subagent、Parent、Depth 1 | `c-grid1.png` |
| 0 步空会话 | 默认隐藏，打开开关后 34 → 40 | `logs/dump-agy-empty.tsv`、`h2-agy-empty.png` |
| 无正文日志 | 正常展示，Finder 置灰 | `c-grid2.png` |
| 仅历史 / 已删除 | Kind HIST，原因正确 | `h2-agy-empty.png`、`s5-deleted.png` |
| 工作目录已删除 | 保留原路径，打开项目置灰 | `c-grid1.png` |
| 摘要库换成非数据库文件 | 42 行逐字段不变；日志和状态栏指出 Antigravity；修好后提示清除 | `logs/dump-garbage.tsv`、`logs/h-*.log`、`mixed-cw_edge-degraded.png` |
| agy 目录 `chmod 000` | 同上，行保留、有提示 | `logs/dump-chmod.tsv` |
| agy 根不存在 | 无提示无报错，Claude / Codex 照常 | `logs/h-dd.log`、`cmp-new-source.png` |
| 同一路径的根扫描后消失 | `NoRoot`，已有 agy 行保留，无提示 | `logs/h-vanish.log`、`dump-vanish.tsv` |

根改指到另一个不存在的路径时，旧根的 agy 行会从索引里去掉（4887，与旧版一致）。这是换根，与上一行的「根消失」不同。

## S3：恢复命令与操作可用性 — 通过

- 全部 40 行的命令和原因见 `logs/dump-agy-empty.tsv`。单工作区且目录存在时带 `cd`；缺目录、多工作区时只有 `agy --resume <ID>`。
- 带空格和单引号：`cd '…/ws/it'\''s a ws' && agy --resume 381ba449-…`（`logs/resume/command.txt`）。
- 置灰原因：缺会话库（`tour/5-cannot-resume.png`、`7-menu-cannot-resume.png`）；已删除（`s5-deleted.png`）；非默认根时 32 条可见行全部置灰且原因正确（`logs/dump-nondef.tsv`、`s3-nondefault-root.png`；这张截图是重建途中的旧帧，只作辅助，以 TSV 为准）。
- Finder 指向 `transcript_full.jsonl`，从不指向摘要库；无日志时置灰。打开项目按目录是否存在启用 / 置灰。右键菜单见 `tour/c-menus.png`。
- 真实执行：把应用打印的命令原样放进 `zsh -f -c`，末尾加 `-p … --model gemini-3.8-flash-low --output-format json`，`HOME` 指向隔离目录（按调研方法软链 Keychains，跑完已删软链）。返回 `conversation_id = 381ba449-…`、`SUCCESS`（`logs/resume/out.json`）；真实会话目录前后一致（`real-before.txt` / `real-after.txt`）。

## S4：各种扫描一致、增量更新不打断 — 通过

- 冷启动、手动扫描、重建索引后的逐行清单和 `sessions` ⋈ `agy_sessions` 只读查询结果零差异（`logs/idx-{cold,manual,rebuild}.txt`、`dump-*.tsv`）。`idx-auto.txt` 那次自动扫描被 30 秒节流拒绝了，不算证据；自动扫描由下面几条覆盖。
- 热启动：原版二进制读出同样的 42 行（`s1-restart-agy.png`）。
- 自动扫描（直接调 `auto_scan`）：新增 1 条、更新 1 条后界面更新。All 视图滚到别处时，选中不变、`scroll_y` 保持 -54000px；Antigravity 视图下选中行本身被更新、从第 33 行移到第 1 行，选中仍是它、滚动不动（`logs/harness.log` 的 `verify-pos:`）。
- 真实窗口激活：原版二进制切走再切回，日志出现 `auto-scan: window activated`，改过的标题到达表格顶部，原选中保持（`s4-activate.png`、`logs/activate.log`）。

## S5：删除后保留 — 通过

- 从摘要库删掉三条：`e513b1eb`（日志和会话库一起删，history 有后续提示）、`6d011cb3`（全删，history 里也没有）、`84dcfc06`（只删摘要行，只发过首条提示）。
- 三条都转为 History 行，项目、标题、时间、Prompts 数保留；Metadata 写明来自 ASM 的持久库（`s5-deleted.png`、`dump-s5a.tsv`）。
- 重建索引后逐行零差异（`dump-s5-rebuild.tsv`）。

## 只有 Claude + Codex 的对比 — 无可见变化

旧版 `agy-base/bin/agent-session-manager` 与新版各用一个新索引，agy 根指向不存在的目录。两边都是 `4848 / 4887 sessions · $20479.68*`，Source 下拉都是 All 4848 / Claude 3758 / Codex 1090（`c-menus.png`、`c-cmp3.png`）。像素差异只在 Source 按钮的鼠标悬停态和状态栏耗时。新版的下拉是用验收驱动给自己窗口发点击打开的（当时通知中心的窗口盖住了按钮，没用 cliclick），表格截图是原版。

## 发现（附复现）

### F1（建议，倾向在 P2 前修或写进 P2 完成标准）：First prompt 显示成生成标题

- 现象：`10e7beae` 的 Metadata 里 `FIRST PROMPT = General Greeting`、`LAST PROMPT = hi`，而日志里首条 `USER_INPUT` 就是 `hi`。表格 Preview = First prompt 时也显示标题。
- 范围：冻结数据 31 条有日志的会话里 9 条 `preview == title`（10e7beae、a77629fd、0a036d6c、f154a6f0、33250d2d、6ba9b279、2354043a、6d011cb3、24067674），真实首条输入都不同。
- 原因：首条提示取了状态库的 `preview`，agy 生成标题后该列就是标题。调研里「preview 是首条用户输入的前缀」对这类会话不成立。
- 复现：冻结副本原样扫描，选 `24067674`，看 Metadata，对照 `brain/<id>/.system_generated/logs/transcript_full.jsonl` 首条 `USER_INPUT`。
- 附带：没有 history 后续行的多提示会话，`LAST PROMPT` 是 `—`（如 `ccfee173`，Prompts 2）。P2 解析正文后应一起解决。

### F2（建议）：只删摘要行时原因文字与事实不符

复现：从 `conversation_summaries` 删 `84dcfc06` 一行，保留 `brain/` 和会话库，扫描。结果 `reveal = ok`（指向仍在的日志），收藏、导出的原因是「Antigravity deleted this conversation; its log is gone」。agy 自己清理时是否会只删这一行没有证据。见 `logs/dump-s5a.tsv`。

### F3（建议）：状态栏提示被挤掉

默认窗口宽度、Project 过滤下出现 agy 提示时，只显示到 `Antigravity records not full`，中间的扫描摘要左端也被裁。见 `screenshots/mixed-cw_edge-degraded.png`。Codex 提示走同一写法，应同样如此（没实测）。

## 给后续验收的坑

- 后台模式的窗口被别的窗口盖住后不再重绘，`screencapture -l` 拿到的是旧帧（本次 `s2-garbage*.png`、`s2-root-missing.png`、`s3-nondefault-root.png` 如此）。要新画面就重启一个实例再截。
- macOS 上命令行里的 `NSRunningApplication.activate()` 返回 true 但不生效。
- `HOME` 换成临时目录时 `wake-screen` 会跳过校验，要用真实 `HOME` 跑它。

## 交给协调者

1. F1–F3 是否返工、是否记 `kb/known-issues.md`。
2. 清理 `agy-p1-verify/db/`、`data/`、`home/`、`resume-home/`、`bin/`（本任务创建；`resume-home/` 里的 Keychains 软链已删）。

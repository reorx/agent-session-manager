---
created: 2026-11-24
tags:
  - codex
  - agent-session-manager
  - verify
---

# cdx-p1-verify：Codex 接入 P1 实机验收 S1–S5

## 协调者摘要（cdx-p1-verify）

- **被测版本**：`252eb53`。二进制副本在 `$V/bin/`（`COMMIT` 文件记了 hash），`$V` = `tmp/2026-11-23-codex-integration/cdx-p1-verify/`。没有提交、没改代码。
- **最终结论（含复验 r1–r3，最后被测 `a235367`）**：S1–S5 全部通过。S1 的隐藏项目在 `252eb53` 不通过（F1），`89b95f8` 修好，`311f218`、`a235367` 复验数字都与 r1 相同。仍然只有无界面测试、没在实机上走的：S3 的「rollout 在扫描后被删」（A3）和「选中 Codex 项」的点击；真实点击只做成了 Source 下拉（r2：All 4726 / Claude 3669 / Codex 1057），r3 又因用户重新使用电脑中止。回归通过；热启动带 Codex 时变慢约 30%（F2，未处理）。下面的 F1 一条是 `252eb53` 时的记录。
- **F1（`252eb53`，已在 `89b95f8` 修好，见「复验 r1」）隐藏项目对 Codex 行不生效**：用 1.0 格式的 `state.json`（`hidden_projects: ["-Users-reorx-Code-agent-session-manager"]`）启动，工具栏显示「1 hidden」，Claude 行消失，但同一项目的 Codex 行（`审阅 Codex P1 core`、`审阅 Codex P0 提交` 等）仍在表里；Source = Codex 时行数 1057 不变；换成 `-Users-reorx-Code-cw-edge` 同样没有效果。截图 `$V/ui/hidden/screenshots/shot.png`、`ui/codex-hidden/…/shot.png`、`ui/codex-hidden2/…/shot.png`。数据没问题：这些 Codex 行与 Claude 行同在 `projects.id=31`（`/Users/reorx/Code/agent-session-manager`），冷建索引里 `sessions` 31 号项目 claude 79 + codex 32。app 总结里的无界面测试 `hidden_projects_hide_their_codex_threads_after_a_restart` 是过的，所以是测试夹具与真实数据的差别，没查出原因。**没有用点击验证「用 Project 下拉隐藏」这一条路径**（见未验证）。
- **S1 其余**：Source 下拉（All / Claude / Codex）、混排、同项目 44 个两种来源共用、Source = Codex 时 1057 / 1079 行，旧 `state.json` 恢复成 Source = All（写回只多了 `source` 和四个 Codex Kind，`$V/ui/i2-aug/`），写着 `"source": "Codex"` 的 `state.json` 启动后显示 Source Codex（`ui/codex/`）。
- **S2**：见下，普通 / 压缩 / 归档 / 仅历史（386，未知项目）/ 只有 Claude / 只有 Codex 都通过；同一线程明文变压缩、活动转归档、再取消归档都仍是一行。
- **S3**：隔离根里造了 cwd 为 `…/my proj/it's here` 的线程，app 的 `resume=` 命令在 pty 里执行，打开的是目标 ID 和这个目录。fork 的祖先缺失时 app 给出原因而不是命令。
- **S4**：启动、扫描、重建后行数一致；新增线程后 +1。**没有在界面里验证「新增行不抢选中」**，以无界面测试为准。
- **S5**：先扫描、从状态库删掉线程和 rollout 与历史库行、再扫描、再 `--rebuild`，该行变成仅历史，项目、标题不变。
- **回归**：`export.sh` 在只有 Claude 的冷索引上与基线只有 `favorites-dir`（路径）和 `stats` 的索引大小两处差异；有 Codex 时 63 条命令输出也是这两处，db 表里只有含 Codex 行的 4 张表不同。parity 两轮 16 / 15 项通过，失败项都是正在写入的会话。账本在有无 Codex 时逐表相同。
- **热启动（F2）**：交替 2 轮 × 5 次共 10 次，on-screen 中位数：旧版 552 ms，新版只有 Claude 547 ms，新版加 Codex 722 ms（最小 582 对 494）；index read 493 / 491 / 646 ms。行数 3686 对 4765（+29%）。
- **谁动了我的文件（F3，需要协调者查）**：验收中途 `tmp/2026-11-23-codex-integration/` 下的 `*.sqlite*` 被成批删除，不是我删的：`cdx-p1-core/frozen-codex/` 的 `state_5.sqlite`、`thread_history_1.sqlite`（P2 要用的冻结副本）、`cdx-p0-base/` 的 `index-old.sqlite`、`usage-ledger.sqlite`，还有 `freeze/target`。现在 `frozen-codex/` 只剩 `sessions/` 和两个 jsonl。我用真实 `~/.codex` 重新冻结了一份到 `$V/codex-fz/`（693 个线程，比旧的 689 多，数据库用只读连接备份，rollout 为 APFS 克隆，路径已指进副本），P2 如要和旧冻结对账要重做。
- **未验证**：真实点击（用户一直在用电脑，`HIDIdleTime` 始终低于 25 秒，没有 cliclick）：Source 下拉的计数、Project 下拉隐藏项目、右键菜单置灰项、标题栏悬停原因、菜单 Scan / Rebuild、窗口激活触发的扫描、界面里的新增线程不抢选中、归档徽章的外观（走 SQL 和 asm，不是界面）。

## 一、方法与证据

- 二进制：`HEAD` 是 `252eb53`，`cargo build --release` 后复制 app 与 `asm` 到 `$V/bin/`，之后只用这两份。
- 数据：Claude 用 `cdx-p0-base/frozen/claude`；Codex 先用 `cdx-p1-core/frozen-codex`（冷建 689 线程 + 386 仅历史 = 1075 行，与 core 对账相同），被清理后改用 `$V/codex-fz`。都不碰真实索引目录，`ASM_DB`、`ASM_STATE`、`ASM_TRASH_DIR` 全在 `$V`。
- 截图先试过 `screencapture -x`，可用；窗口按 PID 取 ID（`tmp/winid --pid`）后 `screencapture -l`。每张图用 `Read` 看过。大文件（索引副本、隔离 Codex 根）做完已按字面路径或文件名删除，只留 `codex-fz`。

## 二、逐项

### S1
- 混排：`$V/s-tour/shots/2-table.png`（冷建后，4722 / 4761 行，`CODEX` 徽章，Cost 等是 `—`）。
- 共用项目：冷建索引里 231 个项目 = 224 个 Claude + 7 个只有 Codex 的；两种来源都有的 44 个。
- Source 过滤：`ui/codex/screenshots/shot.png`（Source Codex，1057 / 4765，Kind 多了 History / Exec / App server）。
- 旧状态：`ui/i2-aug/`（Sessions、Project cw_edge、选中 3e776e17、163 / 4765）、`ui/i2-frozen/`（Usage 视图）都还原；`i2-frozen` 的 `state.json` 没被重写，`i2-aug` 的只多 `source: "All"` 和 `subagent / exec / app_server / other` 四个 Kind，原有的 bg=false、history=false 保持。
- 失败：F1（隐藏项目）。

### S2
- 普通、仅历史：冷建 transcript 689、history 386，`id` 全是 `codex:` 前缀，Claude 行没有。仅历史行在未知项目（`projects.path` 为空，386）。
- 压缩 / 归档 / 来回切换（可写副本，`$V/scen.py`、`$V/scen.log`）：
  - 线程 X 用 `zstd --rm` 压成 `.jsonl.zst`，`rollout_path` 不改：扫描后仍是一行，标题、项目不变，`file_path` 变成 `.zst`。
  - 线程 Y 移进 `archived_sessions/`、`archived=1`：仍是一行，标题项目不变。取消归档且 `rollout_path` 留着 `.zst` 后缀（Codex 会这么漂）：仍是一行，`file_path` 回到明文。
  - 总行数始终 1075。
- 只装一种：只有 Claude（`ASM_CODEX_DIR` 指不存在的目录）：3686 会话、224 项目，不创建 `usage-ledger-codex.sqlite`，界面 3669 / 3686、$15440.21，无 Codex 标记（`ui/claude-only/`）。只有 Codex（Claude 目录为空）：1079 行，`asm index` 不报错，界面 1057 / 1079、$0.00（`ui/codex-only/`）。两者都有：4726 / 4765、$15440.21（`ui/both/`），Claude 合计不变。
- 归档徽章的外观没在界面里看，`codex_threads` 里有标记（SQL）。

### S3
- 命令来自 app 日志 `codex-tour: table … resume=`：`CODEX_HOME='…/homes/res1' codex resume -C '…/homes/work/my proj/it'\''s here' 01a1800a-1b33-7d20-be65-dab1a9967e4c`（`res-cmd-zst.txt`）。
- 在 pty 里用 `sh -c` 执行（`ptyrun.py`，输出 `res-pty-zst.txt`）：Codex 打开了这个 ID（退出时打印 `codex resume 01a1800a-…`），底栏目录是 `…/my proj/it's here`，回放的是该线程的历史；这个线程原来是 `.zst`，运行后在原目录变成 `.jsonl`（与调研 b 一致）。隔离根里没有 `auth.json`，没发 prompt，退出后 `killprobe.sh` 杀掉遗留的 app-server，确认无残留。
- 同一根里另一个线程（fork，祖先已不在）：app 的 `resume=` 是「the record of the thread it was forked from (…) is gone」，没有命令。冻结副本里工作目录已删的线程是 `its working directory no longer exists`（`s-tour/shots/4-cannot-resume.png`，标题栏按钮置灰，通知给出同一句原因）。
- 没验证：右键菜单置灰项、悬停原因、剪贴板（按约束不读）。

### S4
- 启动与扫描：冷建和 `asm index` 重扫的行数一致（1075）；新增线程（`scen.py` 往状态库插一行并放 rollout）后 1076，新行在表里。
- 重建：`--rebuild` 后仍是 1076。
- app 里：启动即显示 693 + 386 行（热启动），扫描在后台进行。
- 没验证：菜单 Scan / Rebuild、窗口激活扫描、界面里选中不被抢走。

### S5
- 线程 D（有 `history.jsonl` prompt，标题「审阅 usage-p1-rv-core 提交」，项目 `/Users/reorx/Code/agent-session-manager`）：扫描 → 从 `threads`、rollout、历史库删掉 → 扫描 → `--rebuild`。删除后和重建后该行 `carrier = history`，标题和项目都与删除前相同，总行数不变。

### 回归
- `export.sh`：`exp-c/diff.txt`（只有 Claude）仅 `favorites-dir`、`stats` 大小两处，与 P0 验收一致；`exp/diff.txt`（有 Codex）63 条命令同样仅这两处，db 表里 `counts`、`projects_by_path`、`session_usage`、`sessions` 含 Codex 行，账本四张表无差异。
- parity：`parity1.log` 16/21、`parity2.log` 15/21（`scripts/compare-with-python.sh` 复制的 `asm`，`ASM_DB` 在 `$V`，Codex 指冻结副本）。失败项（list-code-30d、list-agent-session-manager、search-traceback/grafana/regex/literal/roles/cjk/case）逐个看 diff 都是正在写入的会话：更新时间、大小、提示数变化，或多出一两条新匹配；其中 `search-roles` 在第二轮通过，`search-case` 是 diff 的「Binary files」行。没有稳定失败。
- 状态恢复：见 S1。
- 数字：见 S2 只装一种；Usage 视图（30 天）有无 Codex 的图和 By model 逐项相同（`ui/u-claude/`、`ui/u-both/`）。

### 热启动
`hot.sh`（`hot-start.sh` 加上克隆 `usage-ledger-codex.sqlite` 并按索引目录设 `ASM_FAVORITES_DIR`），`hot/*.txt`、`hot-summary.txt`：

| 组 | 行数 | on-screen 中位数 / 最小 | index read 中位数 |
|---|---|---|---|
| 旧版（P0 基线 binary） | 3686 | 552 / 494 | 493 |
| 新版，只有 Claude | 3686 | 547 / 476 | 491 |
| 新版，加 Codex | 4765 | 722 / 582 | 646 |

旧和新（只有 Claude）没有差别。加 Codex 慢约 175 ms（on-screen）和 155 ms（index read）：多出 29% 的行，多了 4 成的耗时；单次波动大（582–922 ms）。

## 三、发现

- **F1**：隐藏项目不隐藏 Codex 行。复现：`$V/ui-state-hidden.json`（旧格式，`hidden_projects` 只有一个目录名）+ `$V/launch.sh hidden ui-state-hidden.json $V/codex-fz 14 shot`（需要先有 `idx-x` 索引：用 `bin/asm index` 在 `ASM_CLAUDE_DIR=cdx-p0-base/frozen/claude ASM_CODEX_DIR=$V/codex-fz` 下建）。证据见摘要。我没有改。
- **F2**：加 Codex 后的热启动慢约 30%（表上）。需要协调者判断是否算 P4 的验收，还是现在要看。
- **F3**：tmp 下 sqlite 被批量删除（见摘要）。
- **F4（小）**：热启动场景下（`asm index` 建的索引、移到别的目录给 app 用），app 起来后会把 3671 个 Claude 文件全部重新解析，并因为 `files_superseded 3671` 而丢弃，旧版 app 同样（`ui/old-inplace.log` 已随索引清理，现象：`scan: … files_parsed: 3671 … files_superseded: 3671 … files_unchanged: 0`，旧版、新版只有 Claude、新版加 Codex 三种都是）。因为旧版也这样，不算 P1 引入；P0 验收的「交给协调者」第二条是同一件事。没查原因。

## 四、交接

- 做到哪：S1–S5、回归、数字、热启动都有结论；真实点击的部分没做（用户在用电脑）。
- 复验：F1 修了之后只需要用 `ui-state-hidden.json` 再起一次，看 Codex 行是否消失、行数是否减少。
- `$V/codex-fz`（约 2 GB 的 APFS 克隆，实际占用小）可以当 P2 的新冻结副本，也可以让协调者重新冻结到 `cdx-p1-core/frozen-codex/`。
- 隔离的 Codex 根 `homes/res1` 已删，只留脚本、截图与日志。

## 复验 r1（被测 `89b95f8`）

二进制：`$V/bin-89b95f8/{agent-session-manager,asm}`（`COMMIT` 记 hash）。Codex 数据是 `$V/codex-fz/`（只读），要改数据的步骤复制到 `codex-rw2`（用完已删）。索引在 `$V/idx-r1/` 重建（已删）。`launch.sh` 加了 `BIN` 环境变量。

| 项 | 结论 | 证据 |
|---|---|---|
| F1 / S1 隐藏项目 | **通过** | 同一份 `ui-state-codex.json`（Source = Codex）：不隐藏 1057 行，隐藏 `-Users-reorx-Code-agent-session-manager` 后 1025（少 32，正好是该项目的 Codex 线程数），换成 `-Users-reorx-Code-cw-edge` 后 983（少 74）。Source = All 时，隐藏同一个项目后表里没有该项目的 Codex 行（`ui/r1-hidden/screenshots/shot.png`，4212 / 4765）。`ui/r1-codex/`、`ui/r1-chidden/`、`ui/r1-chidden2/` 的 `bar.png` / `shot.png`。 |
| 重启后仍隐藏 | **通过** | `ui/r1-hidden/state.json` 是 app 退出时写的，`hidden_projects` 仍是 1.0 的目录名；用这份文件再起一次，同样 4212 行、「1 hidden」（`screenshots/second.png`）。 |
| A2 Model 过滤 | **通过** | 状态里 `model: "gpt-6.2-astra"`（索引里 100 个线程用它）：Source = Codex 时 98 / 4765 行（`ui/r1-model/`），Source = All 时同为 98（`ui/r1-model-all/`），全是 Codex 行；两者都没 Claude 行。差 2 行是 Kind 过滤。没有点 Model 下拉，所以「下拉里是否列出这个模型」没看。 |
| A3 rollout 扫描后被删 | **只有测试，实机未验证** | 要在窗口里选中后删 rollout 再触发动作，需要按键或点击；`HIDIdleTime` 一直低于 25 秒（用户在用电脑）。`cargo test -p agent-session-manager a_rollout_gone_since_the_scan` 通过（`actions::tests::a_rollout_gone_since_the_scan_takes_the_resume_command_away`）。autoplay 的各步只在选中时算动作，覆盖不了「选中之后再删」。 |
| A5 未知时间 | **通过（详情）** | 在副本里把线程 `01a20894-bc26…` 的 `updated_at` / `updated_at_ms` / `recency_at*` 设成 0，并从 `history.jsonl`、`session_index.jsonl` 删掉它。Metadata 的「State updated」是 `—`，不是 1970 年；Prompts 也是 `—`（`a5-shots2/3-metadata.png`）。表格的 Updated 列显示的是 21:24（由别的时间回退，与 Started 相同），不是 `—`：没有时间可退回的行造不出来，所以「表格里显示 —」没有看到。 |
| 真实点击 | **跳过** | 复验前后 `HIDIdleTime` 为 0.4–8 秒，不满足 ≥25 秒的条件，没有用 cliclick。Source 下拉计数、Project 下拉隐藏、右键菜单、悬停原因、菜单扫描仍未验证。 |

没有新问题。F2（热启动）和之前一样未处理；F4（`files_superseded`）没复查。

## 复验 r2（被测 `311f218`）

二进制 `$V/bin-311f218/`（`COMMIT` 记 hash）。数据与 r1 相同：Claude `cdx-p0-base/frozen/claude`，Codex `$V/codex-fz/`，状态文件同 r1。

| 项 | 结论 | 证据 |
|---|---|---|
| F1 / S1 隐藏项目的数字 | **与 r1 完全相同** | Source = Codex：不隐藏 1057，隐藏 `-Users-reorx-Code-agent-session-manager` 1025，隐藏 `-Users-reorx-Code-cw-edge` 983；Source = All 隐藏 agent-session-manager：4212 / 4765；重启（用 app 写出的 `state.json` 再起一次）仍是 4212、「1 hidden」；选中 `agent-session-manager` 一个项目：Source = All 111 行（79 Claude + 32 Codex，与索引里 project 31 的数一致），Source = Codex 32 行。图 `r2-bars.png`（七张状态栏与工具栏拼接），原图 `ui/r2-*/screenshots/`。没有数字不同的项。 |
| 只有 Claude（`ASM_CODEX_DIR` 指不存在的目录） | **通过，与 r1 一致** | P0 的两份旧 `state.json`（aug：Sessions、Project cw_edge、隐藏两个项目；frozen：Usage 视图）分别用 `311f218` 和 `89b95f8` 启动：aug 都是 163 / 3686、$2434.50，frozen 都是 Usage；退出后的 `state.json` 两版逐字相同，与 P0 输入相比只有 r1 已记录的差别（多四个 Codex Kind 与 `source: "All"`，隐藏项目数组顺序）。图 `c-bars.png`。 |
| 冷建 Codex 行数、Kind、rollout 首行新读法 | **通过** | 在 `codex-fz` 上冷建（`asm index`）：Codex 行 1079（transcript 693 + history 386）。用 `89b95f8` 与 `311f218` 的 `asm` 各建一份只含 Codex 的索引，把 Codex 行连同 `codex_threads.data` 的十六进制逐行导出，两份 md5 相同（`f8abad67…`），所以 Kind、项目、标题、时间、元数据、rollout 路径都和 r1 一样。Kind 在界面里没点开数，由此推断：Kind 来自 `codex_threads.data`，数据逐字相同。 |
| 真实点击 | **只做了一项** | 复验开始时 `HIDIdleTime` 为 902 秒，每次点击前都确认 ≥25 秒、`winid --at` 在本应用的窗口上、停 1 秒再点。Source 下拉点开：All 4726 / Claude 3669 / Codex 1057（`ui/click/screenshots/source-dropdown.png`，每个数字和计数一致，当前项有勾）。接着要点 Codex 项和做 A3（选中后删 rollout、点 Copy resume）时，用户又开始操作电脑（`idle` 小于 25 秒），按约束中止，只杀了自己的 PID。A3 还是只有测试证据。 |

没有新问题。

## 复验 r3（被测 `a235367`）

二进制 `$V/bin-a235367/`（`COMMIT` 记 hash）。数据、状态文件与 r2 相同。

| 项 | 结论 | 证据 |
|---|---|---|
| F1 / S1 的数字 | **与 r2、r1 完全相同** | Source = Codex：不隐藏 1057、隐藏 agent-session-manager 1025、隐藏 cw-edge 983；Source = All 隐藏后 4212 / 4765；用 app 写出的 `state.json` 重启仍是 4212、「1 hidden」；选中 agent-session-manager：Source = All 111 行（79 + 32）、Source = Codex 32 行。图 `r3-bars.png`，原图 `ui/r3-*/screenshots/`。 |
| 只有 Claude 的恢复与写回 | **与 `311f218`、`89b95f8` 逐字节相同** | P0 的 aug、frozen 两份旧 `state.json` 用 `a235367` 启动（`ASM_CODEX_DIR` 指不存在的目录）：aug 163 / 3686、$2434.50（Project cw_edge，隐藏两个项目），frozen 是 Usage 视图（`c3-bars.png`）。退出时写回的 `state.json` 与另外两版 `cmp` 逐字节相同（不只是 JSON 相同），所以与 P0 输入的差别也同 r1（多四个 Codex Kind、`source: "All"`、隐藏项目顺序）。 |
| 真实点击 | **跳过，原因：用户又在用电脑** | 开始时 `HIDIdleTime` 328 秒，点开 Source 下拉后（`winid --at` 确认是本应用窗口）下一次点击前空闲时间已小于 25 秒，按约束中止，只杀了自己的 PID（28931）。「选中 Codex 项」和 A3（选中后删 rollout、点 Copy resume）没做，A3 仍只有 `actions::tests::a_rollout_gone_since_the_scan_takes_the_resume_command_away`（r2 跑过，通过）。 |

没有新问题。

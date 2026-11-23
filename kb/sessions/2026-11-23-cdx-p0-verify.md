---
created: 2026-11-23
tags:
  - codex
  - agent-session-manager
  - verify
  - identity
---

# cdx-p0-verify：P0 实机验收 I1–I5

## 协调者摘要（cdx-p0-verify）

- **结果**：I1–I5 全部通过。所有结论针对 **9fec62e**（工作区代码与 HEAD 一致，只有 kb 文档有未提交改动）。无提交、没改代码。
- 二进制：`$V/bin/{asm,agent-session-manager}` 是 9fec62e 的 release 构建副本（asm 构建于 22:57，app 23:15，其间代码无改动）；cargo 的步骤（`real_index_timings`）用 `git archive 9fec62e` 解到 `$V/src/`、`CARGO_TARGET_DIR=$V/target`。`$V` = `tmp/2026-11-23-codex-integration/cdx-p0-verify/`。
- **I1**：冻结副本在全新目录冷建（3686 会话、224 项目），`export.sh` 导出与 `cdx-p0-base/baseline/` 逐条 `diff -r`：db 10 个 + ledger 4 个 + 63 条命令全部相同，仅 `stats` 的索引大小 341.9M→342.6M、`favorites-dir` 的路径（输出目录不同）两处差异。项目数 224（221 有路径 + 3 个路径为空，决定 12）。
- **I2**：旧格式 state.json（冻结版 + 我加了项目过滤和 2 个隐藏项目的版本）启动，选中会话 3e776e17、Project 过滤 cw_edge、隐藏项目、Usage 视图都还原，退出后 state.json 逐字段相同（仅隐藏项目数组顺序不同）。截图在 `$V/i2/run2/screenshots/`。
- **I3**：见 I1（命令输出逐字相同）。`make parity`：14/21 项每次都过，另外 7 项（list-agent-session-manager、list-code-30d、search-cjk/grafana/literal/case/traceback）在 5 次运行里各过 2–4 次，失败 diff 都只是比对期间正在写入的会话（更新时间 / 大小、或结果顺序因更新时间换位，8 个正在跑的 agent 在写 `~/.claude`）；未复现稳定失败。
- **I4**：不超过 10% 的变慢；搜索项的首次耗时（session table 12→288ms、搜索 56→696ms、regex 12.8→18.5s）看似变慢，旧版在同时同机交替重跑也同样（277ms / 686ms / 18.2s），属页缓存状态，不是回归。表见下。
- **I5**：隔离 HOME，旧 / 新 app 交替两轮：旧版 `index.sqlite` 的 inode、mtime、size、`user_version`=9、会话数 3686 全程不变；新版 `index-multi.sqlite`（`user_version`=10）inode 不变、没被旧版重建；账本 responses 169871、usage_hourly 6554、sum 与启动前完全一致。
- **自己的决定**：make parity 改用复制的 asm 直接跑脚本（`make parity` 会触发重编译）；I2 用自己扩展的 state；I5 用 `ASM_FAVORITES_DIR` 对齐种子索引的 favorites 根（见下）。
- **未验证**：真实 1.0（本机没装，用基线的旧提交构建代替）；真实 `~/.claude` 上稳定的 parity 全绿（活动太多，只能靠多次运行 + diff 分类）；过滤与排序耗时（决定 11）。
- **交给协调者**：①发现一：索引文件被搬到别的目录后（favorites 根随索引目录变）新旧版都会触发 `RootsChanged` → 「数据目录已更改，正在重建索引」，I2 第一次运行时选中被清成 null。旧版同逻辑，不是 P0 引入；`$V/i2/state-aug.json` 第一次运行（`$V/i2/screenshots/aug.png`）可复现。②基线的 `hot-start.sh` 把索引复制到别的目录，因此应用在读完索引（打点之后）也会进入重建；新旧同样，不影响 index read 的比较，但验收脚本若要测「热」整个流程要设 `ASM_FAVORITES_DIR`。③清理 `cdx-p0-base/frozen`、`target`（2G）、`$V/target`、`$V/src` 视签收后处理。

## 一、I1 / I3 冷建与导出

- 冷建：`ASM_DB=$V/cold/index-multi.sqlite $V/bin/asm index`（新目录，没有账本）：3671 files、3686 sessions、224 projects、342.6M，24s。
- 导出：`$B/export.sh $V/bin/asm $V/cold/index-multi.sqlite $B/frozen/claude $V/export-cold $V/sql`；`diff -r $B/baseline $V/export-cold`（`$B` = `cdx-p0-base`）只有上面两处。`sessions.tsv` 171514 行（含多行字段）、`projects_by_path` 222 行（221 路径 + `(null)`）、`projects_by_encoded` 224 行；`counts.tsv` 与基线相同；账本 `responses 169871 / usage_hourly 6554 / sessions 3671 / projects 224`；`ledger_projects` 前三列逐字相同。
- 开发者改写 SQL 的核对（`$V/sql/`，从 `cdx-p0-dev/selfcheck-230255/sql` 复制）：`sessions.sql` 把 `p.encoded_dir` 换成 `s.encoded_dir`，其余列和 JOIN、ORDER 不变，路径仍取 `p.path`，所以 `project_id → project.path` 的映射是被 diff 真正检验的；`projects_by_encoded.sql` 的 `sessions` 计数改按 `s.encoded_dir` 数，来源是会话行而不是项目，因此我另写 `$V/extra.sql` 单独核对：`encoded_dir` 不在所属项目别名里的会话 0 条、`provider<>'claude'` 0 条、`id<>native_id` 0 条，projects = aliases = 224，`user_version` = 10。`projects_by_encoded` 的 `agent` 列固定写成 `'claude-code'` 来对旧版的 `agent` 值，没有信息量但无害。其余 SQL（session_usage、api_usage_by_session、cache_*、counts、ledger*）用基线原样，说明裸 ID 行键没变。
- parity：`$V/parity.log`、`parity2.log`、`parity-bin{1,2,3}.log`；`make parity` 两次（ASM_DB 指到 `$V/parity/`）：20/21、18/21；复制的二进制三次：16/21、18/21、16/21。每个失败项的 diff（`tmp/2026-11-23-python-parity/*.diff`）都是同一类：正在被写的会话（含 cdx-p0-dev 自己的会话 218a58db）的更新时间或大小在两次调用间变化，或者因此在结果里换位。

## 二、I2

- 状态：`$V/i2/state-aug-in.json`（冻结版 + `view=Sessions`、`project_key=-Users-reorx-Code-cw-edge`、`hidden_projects` 两个目录名）、冻结版 `state-frozen-in.json`（`view=Usage`、`selected_id=3e776e17…`、`kinds` 等）。
- 第二轮（索引在同路径预建，`$V/i2/run2/`）：aug 截图显示 Sessions、Project cw_edge、163 / 3686 行、选中行 3e776e17、详情打开，状态栏「index up to date」；frozen 截图是 Usage 视图。退出后的 `state-*.json` 与输入 `python3 -m json.tool` 比较：frozen 逐字节相同；aug 只有 `hidden_projects` 数组的顺序不同。
- 第一轮（`$V/i2/screenshots/aug.png`）出现重建的通知，见「交给协调者」①。

## 三、I4 耗时对照（中位数，毫秒）

搜索（`real_index_timings` release，新版 `$V/bench/search-timings-new.txt` 三次，旧版 `cdx-p0-base/bench/search-summary-old.txt`；复核是旧新交替各 2 轮 `re-{old,new}-{1,2}.txt`）：

| 项 | 旧（基线）首次 / 热 | 新首次 / 热 | 复核：旧 | 复核：新 |
|---|---|---|---|---|
| session table | 12.4 / 6.6 | 287.5 / 5.3 | 277 / 5.3，234 / 6.4 | 229 / 5.2，228 / 5.0 |
| 搜索 | 56.4 / 44.8 | 696 / 40.3 | 686 / 40.2，602 / 40.1 | 589 / 39.2，636 / 40.5 |
| ab | 30.0 / 28.7 | 30.2 / 28.5 | 29.9 / 28.7，29.5 / 28.1 | 29.2 / 27.8，30.1 / 28.6 |
| 罕见 | 39.1 / 39.2 | 39.7 / 39.7 | 38.8 / 39.3，38.1 / 38.3 | 38.3 / 38.5，39.8 / 39.5 |
| 的 | 28.4 / 28.6 | 27.9 / 27.1 | 27.3 / 27.2，27.4 / 27.7 | 26.6 / 26.0，27.4 / 27.3 |
| regex 默认范围 | 12830 / 12824 | 18508 / 15445 | 18206 / 16014，13168 / 12568 | 13300 / 12499，13156 / 12450 |
| regex everything | 13288 / 12720 | 15985 / 16931 | 12621 / 12638，12895 / 12995 | 13026 / 13197，12571 / 13418 |

结论：基线里首次 session table 12ms、搜索 56ms 是页缓存很热时的数；同样条件下旧版现在也是 230–280ms、600–690ms，新版与旧版在交替复测里没有可区分的差别（互有高低，在 ±5% 内）。新版第一次三连跑里 regex 偏高是机器负载（cargo 构建同时在跑）；复核时旧新相同。

热启动（`hot-start.sh`，五次，`$V/hot-new-summary.txt`）：

| 指标 | 旧 5 次 | 旧中位数 | 新 5 次 | 新中位数 | 差 |
|---|---|---|---|---|---|
| 界面行上屏 | 575 / 521 / 529 / 504 / 554 | 529 | 598 / 511 / 545 / 554 / 524 | 545 | +3.0% |
| index read | 516 / 466 / 476 / 453 / 503 | 476 | 531 / 456 / 492 / 501 / 472 | 492 | +3.4% |

两项都不到 10%，不需要再各跑一轮。过滤与排序按决定 11 没量。

## 四、I5

- 搭建：`$V/i5/home/` 作 `HOME`（先确认：`lsof` 显示 app 打开的就是 `$HOME/Library/Application Support/dev.reorx.AgentSessionManager/` 下的文件；真实目录的修改时间没变），`ASM_CLAUDE_DIR` 指冻结副本，`ASM_FAVORITES_DIR=$B/favorites`（让种子索引里记录的 favorites 根与运行时一致）。种子：基线的 `index-old.sqlite`（+wal/shm）作 `index.sqlite`、`usage-ledger.sqlite`（+wal/shm）、`state.json`。
- 记录：`$V/i5/log.txt`（每次的打开文件和快照；`snap.sh` 是快照脚本）。顺序 旧 12s → 新 60s → 旧 12s → 新 20s：

| 时点 | `index.sqlite`（旧） | `index-multi.sqlite`（新） | 账本 |
|---|---|---|---|
| 开始 | inode …891 / mtime …805 / v9 / 3686 会话 / api_usage 169871 | – | responses 169871 / hourly 6554 / sessions 3671 |
| 旧 ① | 不变 | – | 不变 |
| 新 ① | 不变 | 新建，v10，3686 会话，api_usage 169871 | 不变（旧索引补账本一次，没有重复） |
| 旧 ② | 不变（同 inode） | inode 不变 | 不变 |
| 新 ② | 不变 | inode 不变，数同上 | 不变 |

  账本的响应总和（input+cache_read+output）全程 33834086267。旧版的 `index.sqlite` 全程是 9，新版是 10，没有被对方改成自己的版本，也没被重建。快照里新索引 mtime 在新 ① 之后变过一次，是我用 `sqlite3` 读时合并 WAL 造成的，inode 没变。
- 第一次尝试（`$V/i5/home-attempt1-wrong-favorites/`、`log-attempt1.txt`）没设 `ASM_FAVORITES_DIR`，旧版因 favorites 根与种子不一致启动了重建并被我提前杀掉，`index.sqlite` 变成 0 个会话，属搭建错误，结果作废。

## 交接

- 做到哪：I1–I5 全部有结论，没有未完成项。
- 踩过的坑：索引的 `favorites_root` 与索引所在目录绑定，复制或搬动索引再启动会触发重建；cargo 的共享 target 会被开发者的返工覆盖，所以用复制的二进制和 `git archive` 源码树；`make parity` 在有很多 agent 同时写 `~/.claude` 时每次都有 1–5 项随机失败。
- 进程：`pgrep` 核对没有留下自己启动的 app / asm。

## 复验 81d484b

## 协调者摘要（cdx-p0-verify-r2）

- **结果**：在 **81d484b** 上 I1、I2（含 N2）、I3、I5（含 N1）、热启动全部通过。无提交、没改代码，工作区代码与 HEAD 一致。
- 二进制：`$V/bin-81d484b/{asm,agent-session-manager}`（`$V` = `tmp/2026-11-23-codex-integration/cdx-p0-verify/`，构建时间 00:21，晚于提交 00:19，期间 `crates/` 无改动）。没有重编译，所以没用 `git archive`。
- **I1/I3**：冻结副本在新目录冷建（3686 会话、224 项目、`user_version` 10），`export.sh` 导出，`diff -r` 对基线只有 `stats` 的索引大小（341.9M→342.6M）和 `favorites-dir` 路径；`extra.sql` 的一致性检查全 0（`$V/r2/export-cold/`、`extra.sql` 输出同第一次）。账本 169871 / 6554 / 3671 / 224。
- **I2**：三份旧格式 `state.json`（冻结版、过滤+隐藏版、Usage 30 天+过滤版）启动、退出后与输入逐字段相同（隐藏项目按集合比较）。截图 `$V/r2/i2/screenshots/`：`aug.png`（Sessions、Project cw_edge、163/3686、选中 3e776e17、详情打开）、`frozen.png`（Usage）、`usage.png`。
- **N2**：`usage.png`：Usage 下 Project 显示 cw_edge，SESSIONS「1 project」，By project 只有 cw_edge 一行且高亮；cliclick 点一次该行 → `usage-after-row-click.png`：Project All、154 个项目、$10,977.15，过滤清掉了。项目下拉（`usage-dropdown-full.png`）能打开，顶部显示「Project cw_edge」，但已选项在需要滚动的位置，鼠标无法滚动，没有用肉眼数到勾选个数；这一点由开发的 `a_project_saved_by_directory_name_is_one_checked_pick_in_both_views` 覆盖，我没重跑。
- **I5**：隔离 HOME，旧/新交替两轮（`$V/r2/i5/log.txt`）：`index.sqlite` inode、mtime、size、`user_version`=9、3686 会话全程不变；`index-multi.sqlite`（v10）inode 不变；账本 responses 169871 / hourly 6554 / sessions 3671 / 响应总和 33834086267 全程不变。
- **N1**：`$V/r2/n1/log.txt`，都是从另一个工作目录（`cwd-other`）启动新版：A. 旧版冷建索引+账本，新版启动后账本数字同上、`legacy_salvage` 记录 0 条；B. 只放旧索引、没有账本，新版启动后补出的账本 169871 / 6554 / 3671 / 33834086267，与基线完全一致，旧索引未变，`legacy_salvage` 已清。
- **热启动**（`$V/r2/hot-*.txt`，方法同第一次）：新版 5 次 界面行上屏 577/572/554/568/535，中位数 568（基线 529，+7.4%）；index read 中位数 517（基线 476，+8.5%）。机器这时比基线时慢，所以旧新交替各再跑 2 轮 5 次：旧 584 / 563 vs 新 589 / 563（上屏），旧 521 / 511 vs 新 537 / 512（index read），无可区分差别，通过。
- 自己的决定：热启动用 `hot-start.sh` 原样（不设 `ASM_FAVORITES_DIR`，同基线条件）；I5 设 `ASM_FAVORITES_DIR=$B/favorites`（同第一次）。
- **未验证**：下拉里勾选个数的肉眼核对（见上）；不重跑 `real_index_timings`、parity（按任务）。
- 截图注意：屏幕很快又进入休眠，截图前要 `wake-screen`，否则窗口抓不到（第一次尝试 3 张失败后重跑）。结束时 `pgrep` 没有自己启动的进程。

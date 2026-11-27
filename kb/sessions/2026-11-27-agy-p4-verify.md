---
created: 2026-11-27
tags:
  - agy
  - antigravity
  - agent-session-manager
  - verification
---

# agy-p4-verify：P4 与整个 agy 计划的整体验收

## 协调者摘要（agy-p4-verify）

- **版本**：59a2f36（`git archive` 构建；基线 92e8312）。只验收，没改仓库代码、没提交。证据在 `$V` = `tmp/2026-11-25-agy-integration/agy-p4-verify/`，截图在 `$V/screenshots/`。
- **A 通过**：全局 `asm` 已换成被验版本；真实数据 `index` 2.07 s、没有整库重建，5058 会话（claude 3884 / codex 1111 / agy 63）。
- **B / C2 通过**：七种场景的文字与 `--json` 比对 2,283 项，唯一不符是 `cost --windows --json` 退出 2（`cli.md` 写明互斥）。Python 比对在真实 `~/.claude` 上 21/21（首次 19/21，是写入中的会话）。
- **B / 整体验收第 1 条通过**：同项目同原话，CLI 与桌面端都找出三来源会话（同范围下 16 条、命中数逐行一致），三种来源都能跳到命中，恢复命令一致。
- **B / C3 有两处小的可复现回退**（按「无可复现回退」的字面不满足，是否接受请定）：① `asm index` / `asm stats` 结尾的汇总慢了（Claude-only 14→36 ms，混合 21→110 ms；扫描本身不变）；② Claude 最大会话首帧中位数 82–95 → 96–114 ms。其余持平或更快，除热启动（基线同样超标）外都在目标内。
- **B / 桌面三来源截图通过**；`screenshot-clicks.sh` 未实测（坐标早已偏，见 `kb/next-up.md`，agy 没移动控件）。
- **B / 最终全量**：`make test` 1334 过、0 失败、23 忽略。
- **C 段（C1）通过**：三个新会话都找对了会话、来源和恢复命令；当前会话排除、跨来源 ID 碰撞单独验过。agy 的回答有一句排名错了（agent 读数问题，CLI 的数字对）；Claude 多加了一次无效果的 `--include-self`。
- **用户中途叫停带窗口的测试**（弹窗反复打扰工作）：之后没有再开任何窗口，C 段只用 `asm`。

## A 段

- `make install-cli`（先 `touch` 两个源文件强制重编）：`~/.local/bin/asm` 2026-11-27 09:10:32，sha1 `d7d03b66…`；`--help` 有 `--agy-dir`，`search --help` 的 `--provider` 有 `agy`。
- `asm index`：1 新、15 追加、0 重建，schema 29 不变。agy 行在这之前已经在 `index-cli-multi.sqlite` 里（开发期两次漏设 `ASM_DB` 写过），所以这次不是首次建 agy 行。
- 细节见 `$V/A-done.txt`、`A-*.out`。

## B 段

数据是 `agy-base/fz/`。agy 根用它的 `cp -c` 克隆放在假 `HOME` 的默认位置，这样恢复命令不会因「非默认根」置灰。

### C2：文字与 `--json`

脚本 `$V/c2/c2.py`，结果 `$V/c2/*.txt`。

| 场景 | 检查数 | 结果 |
|---|---|---|
| 三来源混合项目（cw_edge），含 agy 无正文日志 | 817 + cost 357 | 通过；仅 `--windows --json` 退出 2（文档写明） |
| 只有 Claude / 只有 Codex / 只有 agy（各自独立索引） | 163+22 / 133+23 / 105+15 | 通过 |
| 未计价模型（`fixtures/agy_pricing`） | 200 | 通过；逐行与合计列出模型和调用数，全不可估显示 `—` |
| 仅历史、已删除、三来源收藏快照后删原件 | 448 | 通过 |

- agy 收藏快照删原件前后导出逐字相同；费用保留（7e6e6741 $6.03、未收藏已删除的 e513b1eb $1.82），恢复置灰并写原因。
- 冻结数据里 agy 合计 $37.59*、452 次计价 1 次未知，与 P4 usage 对账记录一致。
- Python 比对：`parity-092003.log` 19/21（两项差异只是 `updated` 时间与由此引起的顺序），重跑 `parity-092611.log` 21/21。

### 整体验收第 1 条

项目 cw_edge，原话 `boxapp/dev/playground`。

- CLI `--in prompt,reply,thinking,other` 与应用默认范围（Scope Both）结果相同：16 条（claude 13 / codex 2 / agy 1），可见行命中数逐一相同（`c2/item1-cli-hits.txt`）。CLI 默认范围不含 `other`，只给 9 条；这是 Claude 起就有的默认差异。
- 跳转：Codex 01a21069「1 / 1 hits」高亮（`item1-codex/6-next-hit.png`），Claude 72a13c3c（`item1-claude-search/next-hit.png`），agy 6d011cb3「1 / 109 hits」（`item1-agy-read/1-read-search.png`，开 Tools，与 CLI `--in all` 的 109 相同）。
- 来源：CODEX / AGY 徽章，Claude 无徽章；Metadata 的恢复命令与 `asm` 一致（Codex 行因根非默认带 `CODEX_HOME=` 前缀，面板里截断，只核对了可见部分）。
- 观察（不是回退）：Claude 行 Matches 4、详情计数 20（详情把工具步骤里的命中也算上）。基线 app 同一操作完全一样（`item1-claude-search-base/next-hit.png`）。

### 桌面三来源截图

都在隔离的 `ASM_DB` / `ASM_STATE` / 各根 / 收藏 / 废纸篓上，逐组用 `Read` 看过。

| 要求 | 文件 |
|---|---|
| Source = All、Antigravity、三来源项目 | `agy-default/1-start.png`、`2-agy-only.png`、`3-mixed.png` |
| 置灰原因、右键菜单 | `agy-default/5-cannot-resume.png`、`7-menu-cannot-resume.png` |
| agy 命中跳转 | `agy-read/1-read-search.png`、`2-read-next-hit.png` |
| 无正文、空日志、仅历史 | `agy-read/6-read-nolog.png`、`5-read-empty.png`、`7-read-history.png` |
| 收藏行、清理后搜索、末份副本确认框（未执行） | `agy-fav/1..4-*.png`；清理后应用与 CLI 都是 74 处命中 |
| Usage 抽屉、未计价提示 | `usage-agy/07-agy-drawer.png`、`05-agy-usage.png`（`$37.59*`、`1 call unpriced`、Unknown model `—`） |
| Cost tab 换模型 | `usage-agy/04-agy-cost.png`，$7.90 → $5.63，与 `asm cost --as gemini-3.8-flash` 相同 |

Usage 导览的 `d30` 步骤报 FAILED 一次：是我只挑了部分步骤，这一步默认已经在 Usage 视图，不是应用问题。

### C3：性能

release 构建，同机、同一冻结数据、两版交替；脚本 `$V/c3/c3.py`，原始数据 `c3/results/`、`c3/summary.txt`、`search-summary.txt`、`regex-summary.txt`、`sort-summary.txt`、`detail-*.txt`。机器上一直有别的负载（load 3–20），数字有噪声。单位 ms，基线 → 被验。

| 项 | Claude-only | Codex-only | agy-only | 混合 |
|---|---|---|---|---|
| 热启动上屏（目标 <300） | 720 → 611 | 182 → 157 | 25 | 846 → 814 |
| 冷建索引（秒） | 27.4 → 26.9 | 6.2 → 5.2 | 0.18 | 38.5 → 35.3 |
| 无变化 `asm index` 整条命令 | **55 → 78** | 59 → 66 | 12 | **117 → 217** |
| 其中自报扫描时间 | 42 → 42 | 48 → 48 | 4 | 95 → 99 |
| 追加 1 行后 `asm index` | **99 → 120**（自报都 83） | 62 → 70 | 13 | — |
| 筛选 / 排序（目标 <16） | ≤0.13 | ≤0.04 | ≤0.01 | ≤0.18 |
| FTS 五词（目标 <100） | 6–43 → 7–43 | ≤6 | <1 | 7–50 → 7–50 |
| 正则 `worktree`（<500） | 332 → 339 | 38 → 43 | 4 | 350 → 356 |
| 正则含 Tools | 228 → 228 | 252 → 237 | 4 | 321 → 338 |
| 最大会话首帧（<200） | **82–95 → 96–114** | 见下 | 73 | agy 行 57 |

- 热启动超 300 ms 是基线就有的；被验版本不比基线慢。
- 正则的进程内首轮（冷缓存）两版都约 2.2 s（混合 2.7–3.0 s），表里是热读。
- Codex 最大会话首帧波动很大（70–320 ms，两版都是），多组数据里被验版本不比基线差。
- 筛选排序没有现成打点：在我导出的源码副本里临时加了一个计时测试（`$V/bench_filter_sort.rs`），测完已还原，仓库没动。
- 单会话追加不重读整个语料：Claude 只解析 643 B；agy 追加后 `agy_transcripts.size` 跟上了。

**回退 ①：`asm index` / `asm stats` 的汇总。** `search` / `list` / `session` 带扫描时两版一致，只有 `stats`（`index` 结尾也调它）变慢。原因是 `index/db.rs::message_count` 里数 agy 消息的联表：查询计划由 `messages_counted` 驱动，扫全部计数消息再查会话。Claude-only 上一次 25 ms、结果是 0；混合上一次 39 ms，而且 Claude 和 agy 各算一次。直接换 `CROSS JOIN` 不行（混合上 765 ms）。建议改成从 agy 会话出发、走 `messages_session_ts` 逐会话数，或没有 agy 行时跳过（两种我都没验证）。app 的代码不调 `stats()`。

**回退 ②：Claude 最大会话（6d1cc551，32 MB）首帧。** 五组交替测量被验版本中位数都高 11–21 ms；扫描结束后再选中的那组 24 次里，基线 12 次低于 90 ms，被验版本 2 次。read（约 55 ms）和 build（约 5 ms）两版相同，多出的时间在其后到首帧之间。最小值两版相同（72–75 ms）。原因没定位。基线 app 是 `agy-base/bin/` 两天前的构建，我正要重建一次排除构建差异时被用户叫停，这个可能性没有排除。离 200 ms 目标还远。

### `screenshot-clicks.sh`

未实测。它的 x 坐标在 Usage P3 加 `Sessions | Usage` 时就偏了（`kb/next-up.md` 有条目）。基线与被验版本截图里工具栏控件位置相同，agy 没有让它更偏。

### 最终全量

59a2f36 的导出树上 `make test`：1334 过、0 失败、23 忽略（`$V/make-test.log`）。用户叫停之后跑的，无界面窗口，低优先级、4 并发。之后主 checkout 多了 b95887a（只改测试），不在本次范围。

## C 段

三个会话用 `asm session` / `asm transcript`（加 `--tools`）读，被截断的工具输出另读了原始记录；没读 tab，没开 app。全局 `asm` 是 59a2f36。证据在 `$V/c/`。问题原文和预期见 `tasks/c1-questions.md`。

### 逐个评判

**① agy `91cd0917`（Neon，两问）**

| 项 | 结果 |
|---|---|
| skill 发现 | 第一步自己读了 `.agents/skills/asm/SKILL.md`，原生发现成立 ✓ |
| 问题 1 会话与来源 | `a120997e`（agy-p4-find2，Claude Code），第 2 回合 00:41，提交 `958aa13` ✓，与预期一致。补充线索（`75026685` 第 1 回合定为 D1、协调会话 `445df9f1` 派回）与记录相符 ✓ |
| 恢复命令 | `cd '…' && claude --resume a120997e-…` ✓ |
| 排除当前会话 | 搜索结果里没有它自己（首条提示含全部搜索词）；缓存总览写明不含当前会话 ✓。两条额度失败留下的 agy 会话（`8ae8932a`、`c4e40de3`）出现在结果里，没有被当成答案 ✓ |
| `--include-self` | 没用 ✓ |
| 缓存数字 | 按它的窗口（11-26 10:46 起 24 h，不含自身）从索引重算：agy 670 次、读 184,204,242 / 输入 195,762,943、14 会话；Codex 201 次、23,640,704 / 24,296,979；Claude 64 次重建 $74.40（compaction 37 / $26.76、idle 27 / $47.65），主线调用 6,187（它写 6,184，查询时刻差几秒）✓。30 天基线 98.1 / 97.7 / 95.3% ✓ |
| 逐会话数字 | `ddcac7c9`、`90af98eb`、`572d8a18`、`0c87a25b`、`2ccd095c`、`73de9446` 用 `asm cache ID` 复跑，重建次数与金额、下降的调用号与少读量全部一致 ✓。agy 说的是「读缓存下降」、原因未知，没有说成重建 ✓ |
| **错误** | 说「按全周期总价和按最近 24 小时花费，前两名都是」`90af98eb` 与 `572d8a18`。24 h 部分是错的：`90af98eb` 窗口内约 $29.56，而 `75026685` 全部 $38.09 都发生在窗口内（它自己拿到过这两组数）。`572d8a18` 第一、`90af98eb` 全周期第一这两点对 ✗ |
| 小问题 | 「下降最集中的 3 个会话」：第三名是 4 个会话并列 3 次，它只列 `73de9446`、没说并列。「两个短 Codex 会话是首轮冷启动的正常现象」是推断写成事实。「idle 间隔都在 1 小时以上」它只看过中位数，但我查了 27 条，最小 67 分钟，说得对 |
| 编造 | 没有发现虚构的会话、命令或数字。24 h 金额（$60.13、$29.56）是它读 `pricing.rs` 按 token 手算的，我复算一致，回答里写了「约」但没说是手算 |

**② Claude `23e23ec3`（Sonnet）**

| 项 | 结果 |
|---|---|
| 会话与来源 | `9c8b3da3`（agy-p4-find）✓ |
| 停在哪、为什么 | 与原始日志一致：冻结 parity 的后台任务 18:21 返回后模型没再回应，23:39 的续跑提示之后也没有回复；日志里没有额度报错，它如实说「额度用完」的依据是 `status.md` ✓ |
| 恢复命令 | `cd '…' && agy --resume 9c8b3da3-…` ✓；`agy --help` 里 `--resume` 确是 `--conversation` 的别名。它提醒上下文 98%、不建议续跑，合理 |
| `--include-self` | 第一次搜索就加了，用户没问当前对话，违反 skill 的规定；因为同时限定了 `--provider agy`，结果没有影响 ✗（小） |
| 编造 | 没有；推断处写明「我的推断」。额外读了 `status.md`、原始日志和仓库状态 |

**③ Codex `01a21a8e`（sol，一问）**

找到 `96cef53a`（agy-p1-core）✓，恢复命令与 `asm session` 逐字一致 ✓，「第二轮是审阅后的 r1 返工」属实 ✓；没用 `--include-self`；没有多余结论。

### 当前会话排除与 ID 碰撞（我单独验的）

- `c/self.sh`（真实数据）：`search` 和 `cache` 总览上，三个环境变量各自只排除自己来源的那一条，三个同时设时排除三条并在 `meta.excluded_sessions` 列全，加 `--include-self` 全部回来；`asm session <当前 ID>` 显式点名时照常显示 ✓。
- `c/collide.sh`（临时造两份 Claude 记录，ID 取一条 agy 会话和一条 Codex 线程）：完整 ID 和前缀在 `session` / `transcript` / `cost` / `cache`，以及 `favorite`（agy 那组）上都退出 1、列出两个来源并提示 `--provider`，没有写任何收藏；加 `--provider` 能取到指定那条 ✓。
- 真实数据上的短前缀（`6d`、`9c`、`2c`、`7e`、`0`、`01`）也列出多来源候选。
- 观察：歧义列表里 `transcript` 对 Claude 候选写 `(no prompt)`、`session` 写标题（已记的 D6）。`asm session 9c8b3da3` 的 `updated` 是 11-26 18:02，大纲到 23:39：`updated_at` 取自状态库，`agy-session-data-format.md` 就是这么定的。

## 自己的决定

- app 二进制改名（`asmv-app`），避免按进程名找窗口时抓到用户自己开着的开发版（pid 9412，全程没碰）。
- Claude 的命中跳转用预置 `Source = Claude` 的 `state.json` 跑搜索导览（`$V/search-claude.sh`），因为导览总是打开第一行。
- 首帧出现差异后追加了几轮复测。

## 未验证项

- 回退 ② 的原因；基线 app 同环境重建后的对照。
- `screenshot-clicks.sh` 的真点击。
- 屏幕截图时应用被带到前台 3 次：Codex 详情导览的 `expand-all`、Claude 搜索的 `next-hit`、收藏的确认框（后者是预期行为，那 3 秒内没有输入）。

## 交给协调者

1. C3 的两处回退要不要返工：① 原因清楚、改动小；② 需要先定位。
2. 带窗口的验收打扰了用户：C3 的热启动和首帧测量让应用启动了两百多次。以后这类测量先征得用户同意、限定轮数，或排在用户离开时。
3. `kb/next-up.md` 的 `screenshot-clicks.sh` 条目照旧保留。
4. 整体验收第 2–4 条由前几期验收覆盖，本任务没有单独重验（第 3 条的混合汇总与未计价标注见上面的 C2 与截图）。
5. C1 暴露的一个缺口：skill 和 CLI 回答不了「最近一天哪个会话最贵」。`asm cost` 只按更新日期过滤、给整个生命周期的金额，agent 只好读源码里的单价手算，并在排名上出错。要么 skill 写明这一点，要么以后给 `cost` 加按调用时间的窗口。
6. Claude C1 tab 里还挂着一个后台 shell：它读 agy 日志的 heredoc 超时后转了后台，可以关掉 tab 时一并结束。

## 清理与留下的东西

删掉了：导出的源码树、`target/`、基线构建目录、二进制副本、数据克隆与假 `HOME`、全部索引和账本、比对输出里的 `.py.txt` / `.asm.txt`、缩略图。C 段的碰撞测试目录（agy 克隆和索引）也已删。留下约 73 MB：日志、脚本、C2 输出、C3 原始数据、截图、C 段的记录导出与复跑输出（`c/`）。

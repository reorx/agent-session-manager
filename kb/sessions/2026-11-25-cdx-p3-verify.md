# Codex 接入 P3 实机验收（cdx-p3-verify）

> 协调者记录（2026-11-25）：U1–U4 与「只有 Claude 时不变」「速度」都通过，P3 签收。「交给协调者」第 1 条（`make screenshot-resident` 不认部分估价的 `<$1*` / `$N*` 标题）由 cdx-p3-resident-fix 修脚本。下文是验收原文，证据在 `tmp/2026-11-23-codex-integration/cdx-p3-verify/` 和 `screenshots/cdx-p3-verify/`（未提交）。


## 协调者摘要（cdx-p3-verify）

- 被验版本：HEAD 465bbb1 的 release 构建；对照版本 c33e428（`git archive` 导出，自己的 `CARGO_TARGET_DIR`）。只验收，没有改代码、没有提交。
- **U1 通过**：造的混合线程（两个模型、重复 `token_usage_record`、子线程、跨 04:00），会话详情 / Today / Usage / 回合卡的数字互相一致，也和手算一致（下表）。
- **U2 通过**：删子线程（状态行加 rollout）、另一条线程的 rollout，再做应用内扫描、显式重建、`asm index`、`asm index --rebuild`。四次的账本总量逐字相同（61,750 条响应，只算一次）。缺价用量显示 `—` 或带 `*` 的小计，没有变成 $0。
- **U3 通过**：冻结线程 `01a16740` 的回合 6 显示少读 138,752（原因未知）；回合 7 带 `model changed`，后面的 AUTO 回合带 `context compacted`。`01a1be44` 有命中、无下降，顶部有限制说明。
- **U4 通过**：Usage 按来源过滤、曲线、Today 都对；抽屉与点标题回会话表都定位正确；只在账本里的线程（状态行和 rollout 都删了）仍有用量。`screenshot-usage-view` 全部检查通过。
- **`make screenshot-resident` 退出码是 1**（有部分估价的 Today 时）：唯一失败项是脚本的标题取整判定不认新的 `<$1*` 标题格式。应用本身是按 P3 设计显示的。去掉缺价线程后重跑，退出码 0。见「交给协调者」。
- **只有 Claude 时不变（第 5 条）**：冷启动和热启动各一次，会话表、Cost、Usage、Today 的数字与 c33e428 逐行相同；sessions 表的费用与 token 列的哈希相同；`asm` 六个命令的输出只差索引路径与大小（343.8M → 343.9M）。
- **速度（第 6 条）**：冷建索引带 Codex 时 HEAD 24.5–27.7 s，c33e428 23.3–23.8 s（差 1–4 s，噪声大）；Claude-only 16–18 s。热启动 160 ms 上屏，无变化重扫 0.1–0.2 s，打开 Usage 视图 2–5 ms，都和 c33e428 同量级。
- 截图都用 Read 看过：`tmp/2026-11-23-codex-integration/screenshots/cdx-p3-verify/`。截图正常（`screencapture -x` 和按窗口 ID 都成功）。
- 自己做的决定：见「造的数据」。未验证项：见最后。

## 造的数据（只在克隆里）

数据：`cdx-p1-verify/codex-fz/` 和 `cdx-p0-base/frozen/claude/` 的 `cp -c -R` 克隆，状态库的 rollout 路径在第一次扫描前改指克隆。脚本在 `tools/`（`mk_today.py`、`mk_unpriced.py`、`delete_originals.sh`、`snap.sh`）。时区 UTC+8，用量日从本地 04:00 起。

| 线程 | 内容 |
|---|---|
| P `…a1`（父） | 03:50 `gpt-6.2-sol`：输入 100,000 / 读 60,000 / 出 10,000；04:10 同模型：200,000 / 150,000 / 5,000，这一条的记录和 `token_count` 各写了两遍；04:20 换成 `gpt-6.1-sol`：50,000 / 10,000 / 2,000 |
| C `…a2`（子） | 04:30 `gpt-6.2-sol`：30,000 / 0 / 1,000，记录里的 `session_id` 是 P |
| `…a3` | 04:41 `gpt-6.2-sol`：10,000 / 0 / 1,000；04:42 `gpt-9-mystery`（没有价格）：20,000 / 0 / 2,000 |
| `…a4` | 04:46 `gpt-9-mystery`：5,000 / 0 / 500 |

单价（每百万 token）：输入 2、读缓存 0.10、输出 10（两个 sol 模型相同）。`…a1` 到 `…a4` 在状态库里 `updated_at` 之外还要改 `recency_at`，否则表格的 Updated 列显示旧值（我第一次忘了，是造数据的缺陷，不是 app 的问题）。

## U1：手算对账

| 项 | 手算 | 界面 / 索引 | 证据 |
|---|---|---|---|
| P 家族费用 | 0.186+0.165+0.101+0.070 = **$0.522** | Metadata、行内 `$0.52`；索引 `cost_usd=0.522` | `screenshots/cdx-p3-verify/cdx1/3-metadata.png` |
| P 的 token | 输入 380k，读缓存 220k，出 18k，Hit 220/380 = 57.9%（显示 57%） | 行内 In 380k / Hit 220k / 57% / Out 18k | 同上 |
| 重复记录 | 只算一次（4 次调用，不是 5 次） | `codex_calls` 4 行；Metadata 写 6.1-sol 1 次、6.2-sol 3 次 | `run2/snap-0-baseline.txt` |
| 子线程 | $0.07，计入父线程 | 子行 `$0.07`、`SUB`，父行 Subagents 1；Usage 只数 1 个 session | `cdx1/…`、`uview/01-today.png` |
| Ctx | 末次主线调用输入 50,000 / 258,400 = 19%；峰值 200,000 | `50k / 258k · peak 200k` | `cdx1/3-metadata.png` |
| 跨 04:00 | 03:50 的调用在昨天，04:10 起算今天；Today = 0.165+0.101+0.070 = **$0.336** | 状态栏 `Today $0.34`；Usage Today：3 次调用、In 280k、Out 8k、读缓存 57.1%、6.2-sol $0.24（0.235）、6.1-sol $0.10；账本小时桶 19Z 一条、20Z 三条（含子线程 `sub=1`） | `uview/01-today.png`、`run1` 的账本查询（已随克隆清理，数字写在本表） |
| 回合卡缓存数字 | 冻结线程 `01a1b0ac` 第 6 次调用：27,359 输入、12,032 读 = 44.0%；上一次读 27,136，少读 15,104 | 回合 7：`Cache hit 44.0% · 12k read / 27k input`，`call 1 · 15104 fewer tokens` | `cache/1-cache-drop.png`，SQL 在 `codex_calls` |
| Python 独立对账 | 61,743 + 我造的 4 次 = 61,747 次调用，189 次下降，模型变更 2 次（冻结 1 + 我造的 1） | `expected_cache.py` 输出 | 终端输出（目录已清理） |

我造的线程没有历史库，所以没有回合卡；回合卡的缓存数字用冻结线程核对，对账方法见最后一行。

## U2：删原件、重建、两个入口

操作顺序（都在克隆里）：基线 `asm index` → 删除 `a2` 的状态行、边和 rollout，删除 `01a1fb97`（$89.24）的 rollout → 应用内 Scan for Changes → 应用内 Rebuild Index → `asm index` → `asm index --rebuild`。

- 账本总量四次相同：`codex responses = 61750`，`usage_hourly` 响应 61,750，输入 / 读缓存 / 出 token 合计不变（`run2/snap-0` 到 `snap-4`，除标题行外 `diff` 为空）。
- 删除后 `01a1fb97` 仍是 `$89.24`、1022 次完整估价；父线程 `a1` 仍是 `$0.522`（含已删除的子线程）；Today 一直是 6 次调用 `$0.37*`。
- 缺价：`a3` 部分缺价，行内 `$0.03*`；`a4` 全缺价，行内 `—`；Today 与状态栏 `$0.37* (estimated subtotal · 2 calls unpriced)`；Usage 的 By model 里 `gpt-9-mystery` 是 `—`，费用桶带 `*`，占比 `—`，页脚 `* Estimated subtotal. — Amount unavailable or share incomplete.`。证据：`usage-scan/3-rebuilt.png`、`unpriced/3-metadata.png`、`ledger-only/01-today.png`。
- 之后再把 `a3` 的状态行和 rollout 也删掉（只剩账本里的线程）：Today 仍是 6 次调用，Usage 的 Sessions 仍数 3 个，列表里 `a3` 变灰仍显示 `$0.03*`；账本与上一步相同。

## U3：缓存诊断

- `01a16740`（`cache2/1-cache-drop.png`）：回合 6 `Cache hit 7.5% · 12k read / 159k input`，`Cache read drop · call 1 · 138752 fewer tokens · cause unknown`；回合 7 `Before call 1 · model changed`；后面的 AUTO 回合 `Before call 4 · context compacted`。相邻观察没有被写成原因。顶部另有“2 indexed calls could not be placed on a turn card”，是已知的范围提示。
- `01a1b0ac`（`cache/1-cache-drop.png`）：回合 7 少读 15,104，原因未知，和 SQL 一致。
- `01a1be44`（`cache/2-cache-hit.png`）：首卡命中 44.3%，顶部“No cache read drops of 10k tokens or more across 6 comparable call pairs. Cache causes and lifetimes are unknown.”，命中统计照常显示。
- 没有给我造的线程截回合卡（没有历史库，`cache2` 的第二步按预期打不开）。

## U4：Usage 与下钻

- 来源过滤、曲线：混合 30 天 184,656 次（Claude 125,483 + Codex 59,173）、`$14,194.33`；Source = Codex 59,173 次、`$3,702.86`（`uview/13-mixed.png`、`14-codex-drawer.png`）。比总结里的 184,652 多的 4 次是我造的 4 次调用，对得上。
- 抽屉与回表：`uview/14-codex-drawer.png` 抽屉里是 Codex 线程 `01a1fb97`（Metadata `$89.24`、Ctx `103k / 258k`、峰值 206k）；点标题后 `uview/15-codex-jump.png` 会话表选中同一行，Source 保持 Codex，状态栏 `623 / 4767 sessions · $3702.86`。脚本检查全部通过（`uview.log` 末行 `all checks passed`）。
- 菜单栏：`resident/3-menu.png` 菜单的三行为 `Today  $0.37* (estimated subtotal · 2 calls unpriced)`、`In 315k · Out 12k`、`Scanned 08:24`；关窗、Scan Now、Open Sessions、Quit 的检查都通过。完整计价时（`resident-complete/`）标题 `$0`、`Today  $0.27 (API estimate)`，`make screenshot-resident` 退出码 0。
- 缺会话行的账本线程：见 U2 最后一条。

## 只有 Claude 时（第 5 条）与速度（第 6 条）

Claude 克隆、不设 Codex 目录，c33e428 与 HEAD 各冷启动一次、热启动一次，步骤 `today,yesterday,d30,d30-hover,project,month,sessions`：

- 两个版本的 15 行导览状态（调用数、费用、Today 等）逐行相同：30 天 125,483 次、`$10,491.46`，Today `$0.00`（`co-compare.txt`）。
- `sessions` 表（`cost_usd`、各 token 列、Ctx、模型）MD5 相同；`cache_breaks` 989 行、`cache_calls` 157,227 行相同。
- `asm index / cost / cost --compare / cache / cache --by day / projects / stats` 输出（`co-base/cli.txt`、`co-head/cli.txt`）只差路径和索引大小（343.8M → 343.9M）。
- 状态栏的会话合计两个版本都没有千分位（`$6018.15`、`$19543.03*`），是原有样式。

| 项 | c33e428 | HEAD | 说明 |
|---|---|---|---|
| 冷建索引，Claude-only | 22.2 s（应用内） | 19.7 s（应用内） | `asm index` 16.1 / 18.1 s |
| 冷建索引，带 Codex | 23.8 / 23.3 s | 24.5 / 27.7 s | 差 1–4 s，噪声大；P3 入账总结记的 0.5–0.8 s 增量在这个范围内 |
| 热启动上屏 | 160 ms（index read 42 ms） | 160 ms（index read 45 ms） | |
| 无变化重扫 | 46 ms（应用）/ 0.51 s（带 Codex 的 `asm index`） | 53 ms / 0.10 s | HEAD 更快 |
| 打开 Usage 视图（构建快照） | 1.4–3.4 ms | 1.6–4.6 ms | |
| 混合 30 天快照 | — | 5.3–6.5 ms | 总结里写 21 ms，这里更快 |
| 索引大小，带 Codex | 390 MB | 420 MB | Codex 账本 3.3 → 21 MB，与入账总结一致 |

Claude-only 和带 Codex 的冷建差 5–10 s 在 c33e428 就有（P1/P2 已读 Codex 历史库和 rollout 首行），不是 P3 引入。

## 交给协调者

1. **`make screenshot-resident` 在 Today 带部分估价时退出码为 1**（建议，不挡签收）。复现：克隆里放 `…a3`（一次可估价、一次缺价的今天调用）后跑 `scripts/screenshot-resident.sh`。预期：脚本把 `<$1*` 当作合法标题；实际：`FAILED: shown: the title $<1* is not the status bar's Today $0.37* rounded`。原因是 `scripts/screenshot-resident.sh` 的 `check_title` 只会把状态栏 Today 取整比较，不认 P3 新增的 `partial_cost` 标题（`crates/app/src/resident.rs`：有 Codex 调用且覆盖不全时用 `<$1*` / `$N*`）。应用行为符合规格。需要时给 `check_title` 加 `*`、`<$1*` 的分支和 `make test-screenshot-resident` 的用例。其余 12 个检查都通过。
2. 回合卡顶部会出现“2 indexed calls could not be placed on a turn card”（`01a16740`），是 cache 总结里写的范围提示；没发现数字错误。
3. `kb/sessions/2026-11-25-cdx-p3-ingest.md` 的冷建增量（Codex 部分 +0.5–0.7 s）与我测的整次冷建差（1–4 s、噪声大）在同一量级，没有新的变慢证据。

## 没验证的

- 我造的线程没有历史库，所以回合卡上的 U1 缓存数字用冻结线程对账，不是同一条线程。
- 压缩 rollout 的明文改压缩、`CODEX_SQLITE_HOME`、真实 `~/.codex` 都没碰。
- Usage 里“只在账本里的线程”的抽屉（全期摘要）没有截图，只验了列表、状态栏和账本；抽屉的缺行逻辑由 app 的测试覆盖（见 `cdx-p3-app.md`）。
- 菜单栏的真点击（`RESIDENT_CLICK=1`）没跑，走的是菜单项的程序化路径。

## 证据

- 目录：`tmp/2026-11-23-codex-integration/cdx-p3-verify/`：`tools/`（造数据与快照脚本）、`run1`–`run3`（日志与账本快照 `snap-*.txt`）、`co-base`/`co-head`（Claude-only 对比日志、`cli.txt`）、`co-compare.txt`、`speed/result.txt`、构建日志。
- 截图：`tmp/2026-11-23-codex-integration/screenshots/cdx-p3-verify/`（`uview`、`cdx1`、`cache`、`cache2`、`usage-scan`、`unpriced`、`ledger-only`、`resident`、`resident-complete`、`co-base`、`co-head`）。
- 清理：克隆、索引副本、导出源码树和它的 target 目录都已移到 `~/.Trash/cdx-p3-verify-*`；没有遗留的 app 进程，没有碰真实索引目录、`~/.claude`、`~/.codex`。

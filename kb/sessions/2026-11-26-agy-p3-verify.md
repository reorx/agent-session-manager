---
created: 2026-11-26
tags:
  - agy
  - antigravity
  - agent-session-manager
  - verify
---

# agy-p3-verify：agy 接入 P3 实机验收（416aed7）

## 协调者摘要（agy-p3-verify）

- 结果：**U1、U2、U3、U4、回归全部通过，没有阻断项。**
- 数字：冻结副本 32 行会话与 `expected_usage.py` 逐项 0 差异；Usage 近 30 天 453 次、$37.59*（ref 37.58635485）、1 次未计价，四个有调用的日期逐日一致；`agy_usage`（时间挪到今天）、`agy_pricing`、`agy_cache` 三套样例也一致。
- 回归（对 `802e6be`，agy 根不存在）：4848 行会话表文件 md5 相同，7 组 Usage 输出相同；截图差异只有状态栏耗时、鼠标悬停提示、红绿灯颜色。
- 提交：无。证据在 `tmp/2026-11-25-agy-integration/agy-p3-verify/`（`logs/`、`screenshots/`、`scripts/`、`ref-*/`、`reg/`，78 MB）。
- 方法偏离：逐项核对用我加在导出树里的验收驱动（`scripts/verify_tour.rs`，只调应用自己的函数）。原版二进制另跑了 agy 的 Usage 导览和 `AGY_TOUR=cache`，都退出 0。
- 未验证：菜单栏菜单没点开（标题截了图，菜单里的文字取自应用推给它的字符串）；应用开着时跨过 04:00 的换日；Codex 回合卡没做新旧对比。
- 交给协调者：三条建议级观察见末节（卡片与表格的命中率舍入差 0.1；agy 根整个不在时已删会话不进表格；两条导览各有一步 app 在最前面）。

## 结论与证据

截图路径都在 `screenshots/` 下，逐张或拼图 `Read` 过。

### U1：各入口数字一致 — 通过

| 项 | 对照 | 证据 |
|---|---|---|
| 冻结副本 32 行的 In / Hit / Hit% / Out / Cost / Ctx | ref `rows.tsv` 按应用的舍入规则格式化后 0 差异；没列出的 6 行都是 0 调用 | `logs/rows-compare.log`、`a-agy-table.png` |
| 全部可估 `a73790f7` | $7.90、74 次、Ctx 93%（479k / 512k） | `fz-a73790f7-{meta,cost}.png` |
| 全不可估 `10e7beae` | Cost `—`，「1 call unpriced」，比较处写需要有价的主模型 | `fz-10e7beae-{meta,cost}.png` |
| 部分可估（样例 `a1000051`、`agy_pricing`） | `$0.01*`、`$0.13*`、`$0.23*`，没价的模型写 `— · N calls unpriced` | `today-partial-cost.png`、`pricing-table.png` |
| 换模型比较 | `a73790f7` 比 3.8 Flash $5.63、比 Sonnet 5.5 $5.27；`7e6e6741` $4.36；`6d011cb3` $4.12；手算一致 | `fz-a73790f7-cost{,-sonnet}.png` |
| 回合卡命中 | `7e6e6741` 67 次、`6d011cb3` 67 次、`a73790f7` 74 次按卡分段后逐卡一致，无剩余 | `logs/cards.log` |
| Usage 与模型榜单 | neon 424 次 $37.22、flash 28 次 $0.37、Unknown 1 次 `—` | `usage-agy-d30.png`、`logs/u-*.txt` |
| 跨 04:00 | Today 12 次 $0.034205、2 次未计价；Yesterday 2 次 $0.006075；本地 03:41 / 03:59 归昨天，04:10 归今天 | `today-usage.png`、`ref-today/` |
| 父子只计一次 | 父行 `a1000052` $0.03 含子会话 3 次调用；打开 Empty sessions 后子行列出并写「Counted under」，合计仍是 `$0.04*` | `today-{child-meta,parent-meta,parent-cost}.png` |
| Today 与菜单栏 | 状态栏 `Today $0.03* (estimated subtotal · 2 calls unpriced)`，菜单栏标题 `<$1*` | `menubar-today.png` |

### U2：删原件、重建、收藏后保留 — 通过

在冻结副本的克隆上：收藏 `7e6e6741`，再按 agy 清理的样子删掉 `a73790f7`、`7e6e6741`、`10e7beae` 的状态库行、`brain/` 目录和会话库。

| 阶段 | 结果 |
|---|---|
| 删除前 / 重扫 / 换新索引文件名重建 | 每次都是 453 次、$37.59*、1 次未计价，三行数字不变 |
| 已删的行 | Kind History，Metadata 写日志已删、用量来自 ASM 记录；Cost tab 仍能比较（$7.90 → $5.63）；Conversation 只显示后续提示并说明原因 |
| 收藏的行 | 仍可读对话和下降提示，$6.03 |
| 整个 agy 根不在、再换新索引重建 | 用量仍是 453 次、$37.59*；表格只剩收藏那一行；抽屉打开已删会话显示账本用量 $7.90 · 74 次 |

没价的调用始终是 `—` 加未计价数，没有显示成 `$0.00`。证据 `logs/u2-*`、`u2-*.png`。

### U3：命中率口径与读取下降 — 通过

- 会话表、Metadata、回合卡、抽屉都是缓存读取 / 总输入。抽屉与表格详情的缓存行逐字相同。末位舍入见观察 1。
- `7e6e6741`：TURN 1 卡上 `call 19 · 15098 fewer tokens · cause unknown`，对应 step 81→83。`6d011cb3`：TURN 4 卡上 `call 1 · 219779 fewer tokens · cause unknown`，对应 step 93→97。见 `drop-*-card.png`、`drawer-conv-drop.png`。
- 换模型（`agy_cache`、`agy_pricing`）：卡上有 `Before call N · model changed from … to …`，其后的下降写 `after a model change`；子会话写只比较主会话；没有可比对和零下降分开写。下降条数与 ref `drops.tsv` 一致。

### U4：Usage 视图与下钻 — 通过

- Source = Antigravity / All：All = Claude 135,339 + Codex 60,937 + agy 453 = 196,729 次，$14,861.33*，金额和 token 也是三者之和。
- 图表按实际模型堆叠；All 下 gemini 排在前六之外，并进 Other models。
- 抽屉的三个 tab、抽屉标题回会话表并选中、项目 `↗`（6 行、$34.60，与项目榜一致）都正确。
- 原件已删的会话在 Usage 里仍可打开。
- 证据 `usage-all-d30.png`、`drawer-*.png`、`drawer-title-jump.png`、`jump-project.png`、`u2-drawer-deleted.png`、`u2-noroot-*.png`、`tour-usage/`。

### 回归：只有 Claude + Codex — 通过

`802e6be` 与 `416aed7` 各带同一套验收驱动，数据是同一份冻结克隆，agy 根指向不存在的目录。比了会话表全部行与状态栏合计、Usage（30 天、本月、11-24、11-25、Today、Source = Claude / Codex）、Claude 与 Codex 的 Metadata 和 Cost tab。文本输出一致（新版驱动多打印的 `agy=` 字段除外）。冻结数据当天没有调用，所以 Today 只比到 $0.00。旧版支持后台启动，没有抢前台的步骤需要等用户空闲。证据 `logs/reg-data.txt`、`logs/reg-img.txt`、`reg-side-{usage,detail}.png`。

## 交给协调者（建议级，不阻断）

1. **命中率末位舍入不一致**：回合卡四舍五入（`conversation.rs::agy_cache_stats`、`codex_cache_stats`），表格和 Metadata 向下取整。单回合会话能直接看到：`0f6c4843` 卡上 84.1%，Metadata 84.0%（`round-0f6c4843-{conv,meta}.png`）；另有 `77ce55a1`、`81f9b896`、`ccfee173` 差 0.1。Codex 卡同一写法。
2. **agy 根整个不在时，已删会话不进会话表**（只有收藏的行），项目 `↗` 会提示「还有 5 个 session 的记录已被清理，未列出」。与 `agy-session-data-format.md` 的 `NoRoot` 描述一致；决定 14 说的是会话从状态库消失的情形。记下供确认。
3. **导览提示 app 在最前面**：原版二进制的两条导览各在第一张截图时报了 `WARNING`（`agy-table`、`cache-drop`），结束时前台仍是 iTerm2。没查出原因；可能是用户点了浮在最上层的窗口（这次有两张截图里能看到鼠标悬停提示），agy-p3-app 也记过同样现象。截图内容不受影响。

## 清理与方法

- 我启动的 app 都已退出。开始前 `pgrep -fl agent-session-manager` 只匹配到一个无关的 shell（`logs/pgrep-before.txt`）。
- 已删：`src/`、`src-old/`、`target/`、`bin/`、`data/`（数据克隆与删掉的原件）、`db/`（索引与账本）、`favorites/`、`trash/`、`gate/`。留下文字证据和截图，共 78 MB（截图 70 MB）。
- 没发按键、没动剪贴板、没用 cliclick，没写真实的收藏目录和废纸篓。菜单栏截图是整屏截下后裁出右上角，整屏图已删。
- 复跑：`scripts/verify_tour.rs` 加进导出树的 `crates/app/src/`，`main.rs` 挂在 `Tour::Agy` 上（`ASM_VERIFY_GATE`），`cost_tab.rs` 末尾另加了三个取比较结果的小函数；`scripts/harness.sh`、`cmd.sh`、`shot.sh` 驱动。脚本里写的数据目录已删，重跑前要重新克隆。

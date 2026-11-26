---
created: 2026-11-26
tags:
  - agy
  - antigravity
  - agent-session-manager
  - verify
---

# agy-p2-verify：agy 接入 P2 实机验收（71a604e）

## 协调者摘要（agy-p2-verify）

- 结果：**R1、R2 不通过**（同一个缺陷，阻断，需返工）；**R3、R4、回归通过**。
- 缺陷：agy 出 API 错误后重试成功、且重试回复不带 thinking 和工具调用时，卡片仍以「API error」收尾，**回复整段不显示**；导出 TXT 和表格 lastmsg 有它，搜索把它计为命中，详情停在 `1 / 1 hits` 却没有可见高亮。
- 范围：冻结副本 31 份日志里 3 份（`0f6c4843`、`81f9b896`、`a73790f7`）。最小复现：打开 `0f6c4843`，看不到回复 `pong`。
- 原因：`crates/core/src/agy/conversation.rs::Builder::close` 先把回复从步骤里摘走，再判断最后一步是不是 `API error`。详见「缺陷」一节。
- 提交：无。证据在 `tmp/2026-11-25-agy-integration/agy-p2-verify/`（`logs/`、`screenshots/`、`scripts/`，81 MB）。
- 方法偏离：R1–R3 用我在导出树里加的验收驱动（`scripts/verify_tour.rs`，只调应用自己的函数）；确认框、R4 打开耗时、回归对比用原版二进制。
- 未验证：`n` / `⇧N`、`[` / `]`、`⌘D` 没发真实按键（直接调对应函数，`[` / `]` 没单独走）；运行中的回合（冻结数据没有）；导出没能和 `asm transcript` 比（`asm` 不读 agy）。
- 清理：我启动的 app 都已退出；`target/`、`src/`、数据克隆、索引副本、收藏与废纸篓、`bin/`、导览的 agy 克隆都已删。
- 交给协调者：返工上面的缺陷并补 fixture；两条建议级观察见末节。

## 缺陷（阻断：显示、搜索命中、跳转、导出指向不同内容）

日志形态（`0f6c4843`，全部 3 行）：

```
USER_INPUT        Reply with exactly: pong
ERROR_MESSAGE     API error (attempt 1): … EOF
PLANNER_RESPONSE  content = "pong"（无 thinking、无 tool_calls）
```

| 位置 | 看到什么 |
|---|---|
| 详情回合卡 | 红点「API error」+ 错误框，没有 `pong` |
| 表格 lastmsg | `pong` |
| 导出 TXT | `<agent>pong</agent>` |
| 正则 `^pong$`（Assistant、区分大小写） | 行上 1 个命中；详情 `1 / 1 hits`，卡头标 `1 hit`，没有任何高亮 |
| `a73790f7` 搜 `stderr 刷新` | 同样 1 个命中，`n` 停在 item 5 的 `Reply`，画面上只有错误框 |

截图：`screenshots/r1-bug-0f6c4843.png`、`r1-bug-search-pong.png`、`r1-bug-search-a73790f7.png`。受影响清单脚本和输出：`scripts/errcards.py`、`logs/errcards.txt`。

原因：`close()` 先 `candidate.take()` 把回复摘出 `steps`，剩下的最后一步正好是 `API error`，于是 `end = ApiError` 而 `reply = Some`。app 对 `(ApiError, _)` 只画错误框（`crates/app/src/conversation.rs` 的 `tail`）。重试回复带 thinking 时（`6ba9b279` 第 144 步）错误不在末尾，显示正常。

修法建议：`ends_on_error` 挪到摘回复之前判断（`push` 会清掉 `candidate`，错误是末步时本来就没有候选回复）。错误随后留作卡内步骤，照常可搜。

开发和审阅的测试没抓到：差分测试比的是 core 的标记，`Reply` 在 core 里带标记，丢它的是 app；fixture 里的 API 错误都是回合的最后一条记录。返工时 fixture 要加「错误 → 纯文字重试回复」。

## R1：同一份对话内容 — 不通过（上述缺陷），其余一致

- 表格对原始日志（独立脚本 `scripts/reconcile.py`）：31 份日志的 Prompts、首末提示 30 份一致；唯一不符是我截空的 `febee809`（空日志，首条提示取自状态库预览），符合预期。
- 最丰富的 `24067674`、`6ba9b279`、`a73790f7`（多轮、thinking、并行调用、工具报错、系统消息、前两份带图片）：
  - 导出的用户输入逐条等于剥离包装后的日志；工具计数与日志的 `tool_calls` 完全一致（109 / 92 / 232，与顶栏相同）。
  - 导出里没有 thinking、工具输出、`<USER_REQUEST>`、`<ADDITIONAL_METADATA>`。
  - 导出的回复与回合卡的回复：`24067674` 7/7、`6ba9b279` 11/11 同序同文；`a73790f7` 导出 11 条、卡片 10 条，差的就是缺陷那条。
- 图片附件在工具输出里显示为 `[image/png: step_79_media_0.png]`（`screenshots/panel-r1-media.png`）；系统消息显示为 AUTO 卡或步骤。

## R2：搜索、高亮、跳转、降级 — 不通过（上述缺陷），其余通过

- 17 组搜索（`logs/r2.txt`）：中英文、文本与正则、区分与不区分大小写、含与不含 Tools、6 种 Labels（含 4 个 agy 工具）、并行同名调用。所有命中行共 119 次逐个走完：行上命中数 = 详情总数 = 实际走到的位置数，打开停在第 1 个，再按一次回到第 1 个，反向到末尾。
- 这个计数核对发现不了缺陷里那种「位置存在但没画出来」。
- 截图核对高亮：中文提示、`run_command` 输入、thinking、三个并行 `mcp_weather_get_weather`、系统消息、媒体行（`screenshots/panels-r2-a.png`、`panels-r2-b.png`）。
- `USER_REQUEST|ADDITIONAL_METADATA|USER_SETTINGS` 在 User 范围 0 命中，标签形式在 User + Assistant 范围 0 命中。
- 降级（`screenshots/panels-r2-degraded.png`）：空日志（我截空 `febee809`）、无日志、只剩后续提示（我在 `history.jsonl` 加一条）三种说明清楚；这些行搜不到，也不报错。

## R3：收藏 — 通过

- 同 ID 碰撞：以 Codex 线程 `01a20b93-…` 的 ID 复制出一个 Claude 会话和一个 agy 对话。分别收藏、取消收藏三个来源，每次只有选中的那个来源变化（`logs/r3-*.tsv`）。
- 迁移收藏目录：`agy/`、`codex/`、`claude/` 一起搬到新目录，`config.json` 更新，星标保持。迁移用菜单项背后的 `SetFavoritesDir` 请求触发（菜单会开系统选择框）。
- 从 agy 副本删掉 `6ba9b279` 和碰撞 ID 的摘要行、`brain/`、会话库，**重启**后：收藏行仍在，`Facts from Favorite snapshot`，恢复置灰；文本搜索 7 个命中、正则 4 个命中逐个走完；导出与删原件前逐字相同；同 ID 的 Claude、Codex 行不受影响（`screenshots/panels-r3.png`）。
- 最后一份副本确认框：原版二进制 `AGY_TOUR=fav`，弹出前用户空闲 14318 秒、期间无输入；框内文字正确，没有东西进废纸篓（`screenshots/tour-fav/4-fav-confirm.png`）。

## R4：同机抽查 — 通过

冻结副本上本版 `asm` 建的索引，release。

| 项 | 本次（第 2–5 次） | 开发者 |
|---|---|---|
| agy 文本 `的` / `解析` | 31–33 / 45–47 ms | 31.6 / 46.6 ms |
| agy 正则 `worktree`，不含 / 含 Tools | 约 4.5 / 4.0 ms | 4.0 / 4.1 ms |
| agy 正则 `error\|失败` | 3.5 ms（118 / 522 命中，相同） | 3.6 ms |
| 最大样本 `a73790f7` 首帧，8 次启动 | 中位约 57 ms（去掉第 1 次；有两次 119、146） | 51.6 ms |

日志：`logs/r4-search.txt`、`logs/r4-open-agy.txt`。没有重做 Claude / Codex 的新旧版耗时基准。

## 回归：只有 Claude + Codex — 无可见变化

- 旧版 `agy-base/bin`（`92e8312`）和新版各自建索引，agy 根指向不存在的目录，跑 `screenshot-search.sh` 和 `screenshot-detail.sh`。旧版两次启动前用户空闲 14527、14572 秒。
- 17 对截图（`screenshots/reg/`）：差异只在标题栏（新版在后台、变灰）和状态栏的耗时文字。两版都是 4887 sessions，费用、命中数相同。
- 这两个导览不打开 Labels 菜单（见下）。

## 建议级观察

1. agy 根不存在时，Labels 菜单仍有 4 个 agy 工具项（15 项，旧版 11 项）。依据是代码里静态的 `LABELS`，没有截图对比。
2. `asm transcript <agy 日志路径>` 把它当成 Claude 记录，输出只有空的 `<transcript>`，不报错。`asm` 本期不支持 agy，可留给 P4。

## 环境

- `git archive 71a604e`，独立 `CARGO_TARGET_DIR`；数据是 `agy-base/fz` 的 `cp -c -R` 副本，`ASM_*` 全部指向副本。迁移那一段不设 `ASM_FAVORITES_DIR`，收藏目录默认落在 scratch 索引旁。
- 没发按键、没动剪贴板、没用 cliclick，没写真实收藏目录和废纸篓。验收结束时没有任何 agent-session-manager 应用进程。

## 复验 r1（229dceb）

**结论：R1 通过，R2 通过。** 上面的阻断缺陷已修好，抽查项没有变坏；P2 的 R1–R4 和回归现在全部通过（R3、R4、回归是 `71a604e` 上的结果，本次没重做）。

做法同上：`git archive 229dceb`，独立 `CARGO_TARGET_DIR` 加同一个验收驱动，agy 数据是 `agy-base/fz/agy` 的未改动克隆，Claude 指向空目录、Codex 指向不存在的目录。没发按键。证据在 `tmp/2026-11-25-agy-integration/agy-p2-verify/r1/`。

1. **回合卡**：`0f6c4843`、`81f9b896`、`a73790f7` 都显示重试后的回复，绿灯；被重试的错误是卡内的 `API error` 步骤（`screenshots/panels-cards.png`；`a73790f7` 那张卡见下一条的截图）。
2. **搜索**（`screenshots/panels-search.png`）：
   - 正则 `^pong$`：行上 1 个命中，详情 `1 / 1`，高亮落在回复 `pong` 上。
   - `stderr 刷新`：1 个命中，item 5 的 `Reply`，高亮可见。
   - 新增可搜的错误文字（`request.failed`，含 Tools）：`0f6c4843` 停在展开的 `API error` 步骤上并高亮。
3. **导出与卡片**：31 份日志逐份比对，卡片回复与导出的回复 78 / 78 同序同文，其中包括这 3 份（`logs/all.txt`）。没有任何卡片以 API 错误结尾（78 张以回复结尾，7 张没有回复）。
4. **没有变坏**：
   - 富样本 `24067674`、`6ba9b279`、`a73790f7`：用户输入、工具计数、回复顺序与日志和导出一致；`a73790f7` 上次差的那一条回复现在在卡片上（`logs/reconcile.txt`）。31 份日志的 Prompts、首末提示与原始日志 0 不符。
   - R2 的 17 组搜索整个重跑：120 次逐个走完，0 失败（`logs/r2.txt`）。命中数只有一组变化：`tool_result` 搜 `error` 从 10 行 232 处变成 11 行 235 处，多出的是那 3 个现在可搜的错误步骤，与返工说明一致。

清理：`r1/` 里的 `src/`、`target/`、数据克隆、索引、`bin/` 已删，只留日志、截图、脚本；我启动的 app 都已退出。

过程失误：我有一次用 `bash` 执行了一个 Python 脚本，`import` 行因此调用了 ImageMagick 的 `import`（截屏工具）。它只打印了用法说明，仓库根和 `r1/` 里没有多出文件。

# Codex 接入 P2 实机验收（cdx-p2-verify）

> 协调者裁定（2026-11-24）：下文 R1「导出缺进展文本」与 Claude 的精简导出规则一致（`kb/notes/2026-10-10-transcript-reader.md` 第 3 条：去掉中间进度文本，Claude 的这些文本同样能被搜到而不在导出里），按协调决定 21 不算 P2 回归；R1 其余各项（命中、跳转、双来源同句定位）通过。P2 签收。证据文件在 `tmp/2026-11-23-codex-integration/cdx-p2-verify/`（未提交）。

## 协调者摘要（cdx-p2-verify）

- **P2 实机验收需返工。R1 不通过，R2、R3、R4 通过。** HEAD 为 `269992c`，Claude 对照为 `974dc96`，均使用 release。仅写验收目录，无代码改动、无提交。
- **R1** 文本搜 `herdr`，普通线程 `01a1f7da` 和 fork `01a1feef` 的第二个命中可高亮跳转，但导出 TXT 分别漏掉 7、11 条命中的进展。小样本和双来源同句定位通过。[普通线程截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R1-plain-medium/next-hit.png) · [fork 截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R1-fork/hits-contact.png) · [原始记录与导出对照](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R1-raw.log)
- **R2** 中英文、转义、同回合重复工具和压缩两侧均定位正确。冻结库 42,715 条推理记录无可读摘要，样本无空卡。History 实机能读、两种模式均无结果。[截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/) · [日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R2-raw.log)
- **R3** 收藏普通、fork、zstd 三条，移除原件、迁移并重启后仍可搜索和打开。整份和首回合导出逐字节一致。迁移用共享 `asm favorites-dir`，范围导出走 core 的入口。最后一份的确认、取消和移入隔离废纸篓用 GPUI 模拟原生提示框，未操作实机提示框。共跑了 5 项既有定向测试，全部通过。[迁移前后截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R3-migrated-contact.png) · [导出哈希](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R3-migrated.log) · [测试](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/behavior-checks.log)
- **R4** Claude 搜索全程中位数差 −0.9 至 +1.4 ms，详情首帧 74.2 → 75.7 ms，落在波动范围内。Codex 小／中／大首帧中位数 48.4／37.1／97.6 ms，大样本首轮 248.5 ms。带 Tools 冷读全程 968.8 ms，符合已知约 1 s。[测量表](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R4-timings.tsv)
- **交给协调者** 修复 R1 的进展导出缺段。决定 19、21 的现象已复现。另观察到 P1 已有的 Claude 计数差和一次混合正则下 autoplay 未能跟回预选行，见末节。

## 验收环境

`cdx-p2-verify/` 中的 Claude 和 Codex 数据分别 APFS 克隆自 `cdx-p0-base/frozen/claude/` 与 `cdx-p1-verify/codex-fz/`。混合索引包含 3,686 条 Claude、693 条 Codex 状态库线程、386 条 Codex 仅输入历史，共 4,765 行、72,147 条索引消息。两份 Claude-only 索引各有 3,686 行、57,495 条消息。收藏与场景修改另用克隆。收藏迁移用索引同级的隔离配置文件设目录，让实机重启读取迁移后的配置。恢复命令只核对生成结果。

先用 `screencapture -x` 试拍，再按启动的进程 PID 获取窗口 ID，用 `screencapture -x -o -l` 截取真实窗口。报告引用的截图均已打开检查，未遇到截图命令失败。交互由现有 autoplay 完成。每次结束只终止本次启动的应用 PID。[HEAD 构建](head-build.log) · [P1 构建](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/baseline-build.log) · [截图目录](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/) · [运行日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/)

## R1 不通过

三条线程均含输入、进展、工具和最终回复。每条都在真实窗口搜索 `herdr`，核对首条命中、下一条、原始历史、表格 Matches、详情计数和桌面导出。原始历史、索引、详情和 TXT 的回合及首末输入相符。fork 的首条预览取本线程首个输入，首卡和导出从可读取的祖先对话开始，符合规格。fork 共 339 张卡，前 337 张来自祖先。

| Codex 线程 | 回合 | Matches / 详情 | TXT 中可找到的命中记录 | 证据 |
|---|---:|---:|---:|---|
| `01a1f87b-ed15-7280-b404-f821828fbe93` | 2 | 4 / 4 | 4 / 4 | [两次定位](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R1-plain-small/hits-contact.png) · [对照](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/probes/R1-plain-small/source.log) · [桌面 TXT](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/R1-plain-small/export.txt) |
| `01a1f7da-8fdc-74a1-a2e0-0a05780e1b39` | 7 | 12 / 12 | 5 / 12 | [第 2 条高亮](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R1-plain-medium/next-hit.png) · [对照](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/probes/R1-plain-medium/source.log) · [桌面 TXT](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/R1-plain-medium/export.txt) |
| `01a1feef-4da6-7cc2-ad7e-a1559528b3b7` | 322 | 15 / 15 | 4 / 15 | [两次定位](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R1-fork/hits-contact.png) · [对照](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/probes/R1-fork/source.log) · [桌面 TXT](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/R1-fork/export.txt) |

同一工作目录 `/Users/reorx/Code/campus_watch` 下，两个来源的首段输入逐字一致。搜原话中的 `org-image-watermark-switch.md`，分别选 Claude `cf73e9c0-ceec-4dd2-976f-bf1d478d35a9` 和 Codex `01a19f7f-759f-75f3-80da-a6f31598d505`，均定位到对应行的 TURN 1。Codex 行及详情有 `CODEX` 徽章，Claude 按现有界面默认显示。生成的命令分别是 `cd '<工作目录>' && claude --resume <Claude ID>` 与 `CODEX_HOME='<隔离克隆>' codex resume -C '<工作目录>' <Codex ID>`。[两条会话截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R1-mixed-contact.png) · [Claude 恢复日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/R1-resume-claude/app.log) · [Codex 恢复日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/R1-resume-codex/app.log)

## R2 通过

- `验收` 在 `01a1f7da` 得到 9 条，切换 `1 / 9` 到 `2 / 9` 后两个中文进展分别高亮。英文 `herdr` 的定位见 R1。[中文截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R2-chinese/hits-contact.png)
- Tools 范围和 `tool_use:commandExecution` 标签下，带引号及反斜杠的正则 `"rg -n .*\\\\\[\[ x\]\\\\\]` 将 `01a1f7da` 的两个 `rg` 输入分别定位到 `turn-report-display.md` 和 `reporter-git-facts.md`，同一回合内原始序号 40、41。`git diff` 在只保留目标状态库线程的克隆中得到 6 条，实机从 `1 / 6` 跳到 `2 / 6`，展开的是同一回合原始序号 91、115 的两次调用。[转义截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R2-escaped/hits-contact.png) · [同名工具截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R2-same-tool-isolated/hits-contact.png) · [重复调用日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/R2-same-tool-isolated/app.log)
- 正则 `分别处理|先修复并验证` 在 `01a1f7da` 命中压缩两侧。原始条目序号 1257、1445，中间是 1278 的 `contextCompaction`，三条同源回合 ID，第二个命中落在续接的 AUTO 内容。样本未渲染空推理卡，冻结历史库的 42,715 条 `reasoning` 均无非空 `summary`。[压缩前后截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R2-compaction/hits-contact.png) · [原始统计](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R2-raw.log)
- History-only Codex `01a0fd23-8563-7e53-97d3-7e64ae2227ed` 打开有 3 张输入卡。切到 `Source Codex` 搜 `Finder 的 CPU 占用好像很高`，待搜索完成后文本、正则均为 0 结果。[History](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R2-history-card/history-card.png) · [两种搜索](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R2-history-confirm/search-contact.png) · [完成日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/R2-history-confirm/app.log)

## R3 通过

实机用 `favorite-save` 收藏三条，核对快照内 rollout 的原始字节及压缩类型。在验收克隆删除三条的状态行、历史条目、回合、投影水位、JSONL 引用及 rollout，再从新索引打开。`favorite-open` 每条均完成打开、导出和搜索命中，仅剩快照时 `resumable=No`。迁移用 `head-asm favorites-dir <验收目录>/favorites-migrated` 得到 `moved 3, skipped 0`，旧目录无快照 manifest，新目录三个都在。用相同配置重启桌面，再把三条全量 TXT 与迁移前和删除原件前比较。回合导出用 `read_transcript_turns`，首回合也逐字节一致。两个桌面 autoplay 入口使用应用的完整 TXT 导出流程。[收藏截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R3-save-contact.png) · [删原件后](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R3-open-contact.png) · [迁移并重启后](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R3-migrated-contact.png) · [删除日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R3-delete.log) · [迁移日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R3-migrate.log)

| 样本 | ID | 整份 TXT 字节 | 首回合 TXT 字节 |
|---|---|---:|---:|
| 普通 | `01a1f87c-0289-71f1-a03c-90a416af6ed1` | 2,181 | 981 |
| fork | `01a1feef-4da6-7cc2-ad7e-a1559528b3b7` | 240,831 | 668 |
| zstd | `01a1800a-1b33-7d20-be65-dab1a9967e4c` | 1,054 | 566 |

原件删除前、删除后及迁移后 TXT 在 `probes/R3-{before,open,migrated}-{plain,fork,zst}/`，桌面 TXT 在 `runs/R3-{save,open,migrated}-{plain,fork,zst}/export.txt`。[保存及 rollout 哈希](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R3-before.log) · [删除后 TXT 哈希](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R3-open.log) · [迁移后 TXT 哈希](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R3-migrated.log)

同一原始 ID `11111111-aaaa-4bbb-8ccc-000000000001` 的测试夹具中，实机选择 Codex 收藏，索引的 Codex 行为 `favorite=1`，Claude 行仍 `favorite=0`，磁盘只创建 Codex 快照。最后一份副本的真实窗口 autoplay 没有原生提示框控制入口。现有 GPUI 行为测试移走 Codex 原件、搜索快照，再断言点击「取消」保留快照，点击「移到废纸篓」后快照消失、隔离废纸篓新增一项。来源碰撞的迁移、移入废纸篓另由既有 core 测试核对。原生选目录框也由 GPUI 测试模拟，真实数据的迁移和重启用上述共享命令验证。[碰撞截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R3-collision-save/codex-favorite.png) · [索引与磁盘检查](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R3-collision-check.log) · [行为测试命令与输出](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/behavior-checks.log)

## R4 通过

Codex 共 693 条可读状态库线程。热缓存取 `解析器`、`session table`、`cargo test`、`zqxnothing` 每个查询预热后 3 次的中位数。第一次读每次使用新的索引和历史库 APFS 克隆，三条查询各 3 次，带 Tools 只量 `解析器` 各 3 次。下表为查询中位数的范围，首个结果只统计有结果的查询。判断磁盘缓存状态同时看进程实读字节。[逐项数据](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R4-timings.tsv) · [原始日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/r4/) · [测量脚本](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/bench.py)

| Codex 搜索 | 热缓存首个 / 全程 | 第一次读首个 / 全程 | 第一次读磁盘实读 |
|---|---|---|---:|
| 文本 | 0.2–3.0 / 0.1–3.0 ms | 19.4–34.6 / 3.7–34.6 ms | 0.6–6.8 MB |
| 正则，无 Tools | 16.8–27.2 / 42.6–47.9 ms | 40.2–52.5 / 90.8–94.2 ms | 49.9–51.7 MB |
| 正则，含 Tools | 29.3–33.2 / 389.8–397.6 ms | 69.4 / 968.8 ms | 719.9 MB |

热缓存与 search 总结同量级。无 Tools 冷读中位数略低于此前 101–105 ms，磁盘实读仍约 50 MB，符合从索引取消息的路径。带 Tools 与此前 1.04 s 接近，仍要读历史库约 720 MB，超过 500 ms，符合决定 19。

详情每次新起 release app，恢复到同一会话并停在 Conversation。交替六轮，热缓存表去掉第一轮。大样本首轮 248.5 ms，其中读取与解码 215.8 ms，热缓存最大 172.5 ms。app 开发总结曾测到大样本 331.1 ms，其中 287.3 ms 在读取。超 200 ms 的尾部仍可复现，主要在历史库读取与解码。Claude 与 P1 的首帧差 1.5 ms，在样本范围内。与 app 开发总结使用同一个会话，但其 Claude 基线为 `821d510`，本次为 `974dc96`。[逐轮详情](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/r4/detail.tsv)

| 详情 | 大小 | 读取中位数 | 首帧中位数与范围 |
|---|---|---:|---:|
| Codex 小 `01a1f8e7` | 29.1 KiB / 7 项 | 0.9 ms | 48.4 ms（41.1–58.1） |
| Codex 中 `01a17b9d` | 597.6 KiB / 130 项 | 4.6 ms | 37.1 ms（34.9–40.2） |
| Codex 大 `01a1fb9f` | 11.7 MiB / 3,989 项 | 57.5 ms | 97.6 ms（78.8–172.5） |
| Claude `6d1cc551`，P1 | 32.4 MiB | 49.9 ms | 74.2 ms（73.2–82.0） |
| Claude `6d1cc551`，HEAD | 32.4 MiB | 50.6 ms | 75.7 ms（73.4–86.5） |

Claude-only 搜索用 release `real_index_timings`，P1 和 HEAD 交替跑 4 轮，每轮每项舍弃预热后取 4 次。两版的命中数、显示行数完全相同。`worktree` 的无 Tools 和 Tools 范围分别测量，范围不同会走不同的扫描路径。此前开发记录使用 debug 构建，其绝对耗时与本次 release 不直接比较。[测量表](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/R4-timings.tsv)

| Claude 搜索 | P1 全程中位数 | HEAD 全程中位数 |
|---|---:|---:|
| `session table` | 4.9 ms | 5.0 ms |
| `搜索` | 38.0 ms | 38.3 ms |
| `ab` | 26.8 ms | 27.0 ms |
| `罕见` | 36.9 ms | 37.5 ms |
| `的` | 25.1 ms | 25.1 ms |
| `worktree` 正则，无 Tools | 253.7 ms | 255.1 ms |
| `worktree` 正则，含 Tools | 170.1 ms | 169.2 ms |

## 交给协调者

1. **阻断 R1，TXT 省掉搜索可见的 Codex 进展。** 在冻结混合索引保持 Both 文本范围，选 `01a1f7da`，搜 `herdr`，跳到第 2 条并导出 TXT。预期能在该回合的导出找到刚定位的进展。实际卡片中「我会用 herdr-coordinator 和 herdr 读取计划」有高亮，该 `agentMessage`（`msg_05074fa4f124c997016afff68b2e7887d082c1dbb6eb968152`）在 TXT 中整段缺失。fork `01a1feef` 同样可重现，第二条是祖先的 `msg_0182bb22fc9f78bc016b00059e4d8c87d0a54c2d0a194fc854`。`crates/core/src/codex/conversation.rs:128` 的 `render_transcript` 迭代进展所在的 `card.steps` 时只累计工具调用，最后写工具汇总及最终答复。验收判定针对完整缺失的进展文本，工具汇总沿用精简 TXT 的格式。[普通线程逐条对照](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/probes/R1-plain-medium/source.log) · [fork 逐条对照](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/probes/R1-fork/source.log)
2. **决定 21，复现 Unicode 折叠差异和扫描后未刷新详情。** 在隔离历史库中把两条进展分别改为 `ᲐᲑᲒ` 与 `აბგ`，文本搜 `აბგ` 实机表格 Matches 为 1，详情可从 `1 / 2` 到 `2 / 2`。另无搜索时打开会话，给首条输入加 `P2VERIFY-STALE-PROMPT` 再触发扫描。索引已变，原窗口详情仍显示旧内容，重启后详情与导出均有新文本。同一窗口停在旧详情时未执行导出，扫描和导出的现有 autoplay 不能在一个流程中联动。首次索引抽查使用了忽略 WAL 的连接而误报，换为能读 WAL 的只读连接后通过。[Unicode 截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/known-unicode/hits-contact.png) · [扫描前后与重启](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/known-stale/scan-contact.png) · [扫描日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/known-stale/app.log) · [重启导出](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/known-stale-restart/export.txt)
3. **P1 已有的 Claude 计数差。** `campus_watch` 查 `org-image-watermark-switch.md`，选 `cf73e9c0`。Codex 对应行 Matches 为 1、详情为 `1 / 1`。Claude 行 Matches 为 1、详情为 `1 / 7`，步骤区也有高亮，仍定位到 TURN 1。P1 `974dc96` 同样显示 `1 / 7`。[HEAD 混合截图](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R1-mixed-contact.png) · [P1 同一行](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/screenshots/R1-p1-Claude-reference/shared-hit.png)
4. **混合范围的正则 autoplay 有一次跳离预选行。** 在两来源混合数据和 Tools 范围，用 `git diff (?:--stat &&|--check -- test/herdr-bridge\.test\.ts)`，预选 `01a1f87b`。首批命中后详情跳到 `01a20698`，全程 13.9 s，autoplay 的定位步骤超时。记录为混合数据的脚本观察，未验证手动再选目标行后的表现。R2 的重复同名工具用同一份真实目标线程及更小的状态库复验，定位正确。[混合搜索日志](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/R2-same-tool-targeted/app.log) · [目标线程复验](../../tmp/2026-11-23-codex-integration/cdx-p2-verify/runs/R2-same-tool-isolated/app.log)

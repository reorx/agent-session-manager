# asm 跨 Claude Code 与 Codex 查询用量和管理收藏

## 协调者摘要（cdx-p4-cli-usage）

- `cost`、`cache`、`favorite`、`unfavorite`、`favorites-dir`、`index`、`stats` 接入两种来源。CLI 发现只有收藏根变化时，在一次写事务里重建自己的索引。
- 按来源复用 P3 的估价和诊断。Codex 费用保留覆盖数，读取下降单列。按用量归属汇总费用，缓存详情看被点名线程自己的调用。
- 两套 skill 入口指向同一目录。代码、测试、CLI 规范、skill、README 和这份总结在同一提交。
- `make test` 1,056 项通过，19 项忽略，0 项失败。`spec.rs` 三项通过。
- Python parity 21 项逐字通过。
- Claude-only 与 `0519ecb` 对照 85 组。归一化耗时与隔离路径后全部逐字一致。
- 冻结样本复现 P3 的 Codex 61,743 次调用、189 次缓存读取下降和 $89.24 线程估价。两源收藏同次迁移与移除通过。
- 验证证据记录在 `tmp/2026-11-23-codex-integration/cdx-p4-cli-usage/`。
- 协调者负责 C2 新会话实测、C3 性能与桌面整体验收。

## 概要

「找与读」的来源过滤和 ID 解析已在 `1d77981`、`9c1ebdc` 落地。这次先更新 CLI 契约，再写五个行为测试，将同一组规则接到用量和管理命令。两套收藏快照沿用原迁移与冲突处理。共享收藏目录从应用侧改动后，CLI 仍可正常刷新。

## 修改的文件

- `crates/core/src/bin/asm/{cache,cache_codex,cost,cost_sources}.rs` 处理来源选择、费用覆盖、缓存统计及文字和 JSON 输出。
- `crates/core/src/bin/asm/{main,manage,old}.rs` 负责管理命令、共享查询和刷新入口。
- `crates/core/src/index/{db,indexer,codex_usage}.rs` 提供来源计数、收藏根变更的事务重建和保留子线程调用查询。
- `crates/core/tests/{cli,cli_usage,codex_favorites,codex_sessions,codex_usage,provider_identity}.rs` 覆盖混合数据、显式来源以及保留的旧入口行为。
- `skills/asm/`、`README.md`、`.agents/skills/asm` 和 `kb/docs/codex-session-data-format.md` 更新命令契约、两套客户端的 skill 入口和当前实现说明。

## 测试与对照

`cargo test -p agent-session-core --test cli_usage` 的五项用例先失败后通过，见 `bdd-red.log` 与 `bdd-green.log`。

- `cost_filters_before_matching_and_distinguishes_unknown_and_partial_estimates`
- `cache_keeps_codex_read_drops_separate_and_distinguishes_zero_from_no_pairs`
- `favorites_resolve_source_and_migrate_as_one_operation`
- `index_and_stats_report_each_source_and_stats_does_not_scan`
- `only_a_favorites_root_change_rebuilds_automatically`

另外以 `0519ecb` 的 release 二进制单独复现收藏根变化后的退出 1，见 `roots-red.log`。现有测试改用 Claude 数据根变化验证刷新报错，并检查收藏根变化后不再索引旧收藏；旧入口的 Claude-only 断言保留，`cost`、`cache` 与 `stats` 的隔离断言改用显式来源。

`make test` 最终 1,056 项通过、19 项忽略，其中 `spec.rs` 的三项检查验证了命令、参数与规范一致。见 `make-test.log`。

按 brief 用 `scripts/compare-with-python.sh` 在冻结 Claude 克隆上执行 `make parity` 的比对流程，输出 21 项逐字通过（`list` 7 项、`session-old` 3 项、`search-old` 11 项）。Python 的 HOME 指向冻结 Claude 克隆，Rust 保留真实项目路径的 HOME，ASM 索引独立。见 `parity.log`。

### Claude-only 与 `0519ecb` 逐字对照

`claude-diff.py` 让两份 release 二进制从各自空索引读取同一 Claude 克隆，Codex 根指向不存在的目录。85 组对照涵盖 `cost --compare`、常用文字与 JSON、缓存详情和分组、收藏迁移和错误、扫描与重建。59 组原样一致，其余 26 组只有运行耗时或各自的隔离绝对路径不同。归一化两项后，85 组的 stdout、stderr 和退出码全部一致，涉及 1,157,259 字节。见 `claude-diff.log`。

新增的用法有自己的输出，包括 `cost ID`、`cost --json` 和显式 `--provider`。帮助及新增参数的诊断随命令扩展。仅收藏根变化时退出 1 改为自动重建后继续。

另按 brief 用 P0 的 `export.sh` 和 P3 的 SQL 导出。14 组索引和账本结果逐字一致，63 个命令导出有三处沿用前次验收的差别。见 `p0-baseline.diff`。

- `favorites-dir.out` 里的路径是本任务的隔离目录，P0 使用 `<BASE>/favorites`。
- `session-old-conv-match.out` 的 AUTO 卡命中 24 → 25，总命中 381 → 382，来自 P2 的 `76fd6bf`。
- `stats.out` 的索引物理大小 341.9M → 343.9M，与 P3 和上一个开发任务的对照相同。会话、消息、项目和文件数一致。

### 冻结数据自查

用 `cdx-p0-base/frozen/claude/` 与 `cdx-p1-verify/codex-fz/` 的克隆。本任务只在克隆状态库内改写 693 个 rollout 路径，`ASM_DB`、配置、收藏和废纸篓均在证据目录内。读取命令在索引刷新后加 `--no-scan`，表格简写了会话 ID。命令在 `verify-usage.py`，冷建见 `frozen-usage-first.log`，完整复验见 `frozen-usage.log`。克隆和索引副本验证后已清理。

| 命令 | 结果 |
|---|---|
| `asm index --rebuild`、`asm index` | 4,765 个会话、72,147 条消息、231 个项目。空库重建 30.345 秒，无变更重扫 0.109 秒 |
| `asm stats --provider claude`、`asm stats --provider codex` | Claude 3,686 会话，缺完整记录 15；Codex 1,079 会话，缺对话记录 386，690 个 rollout |
| `asm cost 00622292 --provider claude --json`、`asm cache 00622292 --provider claude --json` | Claude 会话估价约 $0.266522，缓存返回 Claude 的统计及重建字段 |
| `asm cost 01a1fb97 --provider codex --json` | $89.240784、1,022 次完整估价，Ctx 39.78%，与 P3 的 $89.24 和约 103k / 258k 一致 |
| `asm cost 01a1e8ca --provider codex --as gpt-6.2-astra --json` | $11.837628 → $6.1540832，81 次完整估价，与 P3 换模型核对一致 |
| `asm cost --compare --json` | 2,407 条有两种金额，2,357 条缺客户端金额，1,632 条缺估价。两类缺失可以重叠 |
| `asm cache -d 0 --provider codex --by day --json` | 61,743 次调用，60,139 对可比较，189 次读取下降，命中率 97.75%。P3 在同一冻结语料另加了四次合成调用，189 次下降一致 |
| `asm cache 01a1b0ac --provider codex --calls --json` | 27,359 输入、12,032 读、少读 15,104，和 P3 回合卡的数值一致。P3 表中写「第 6 次」，本次索引的零基序号字段实为 `seq: 6` |
| `asm cache 01a16740 --provider codex --calls --json`、`asm cache 01a1be44 --provider codex --json` | 分别复现少读 138,752 和 6 对可比较、零次下降 |
| `asm favorite ID --provider SOURCE`、`asm favorites-dir PATH`、`asm unfavorite ID --provider SOURCE` | Claude 的 `00622292` 和 Codex 的 `01a1b0ac` 各收藏一份，同次迁移 2 份，移除后两份均进入隔离废纸篓 |

## 注意事项

- 混合费用总览仅在归属线程累计子线程调用。单独查询子线程时可看它自己的估价。日期过滤沿用会话更新时间；缓存总览按调用时间，日分组从本地午夜起算。
- 缓存诊断的比较范围按后一次调用归日。已知命中率与可比较次数是两项独立的证据。Claude 重建花费可用于排序，Codex 可用 `--sort hit` 或 `--sort tokens`。
- 只有收藏根变化时，CLI 在写锁内再次核验数据根，再清索引和写回。其他读者仍可读取上次提交的索引。保留 `--no-scan` 与写锁回退规则。

## 给 C2 实测的说明

1. 在仓库启动新的 Claude Code 和 Codex 会话。让 agent 检查 `asm search --help` 和 `asm cache --help` 的 `--provider`，再读 skill。只给主题时先 `asm search 'TERM' -d 30`，若明确要另一个来源，则加 `--provider codex` 或 `--provider claude`。默认排除当前会话；要找当前对话时加 `--include-self`。
2. 取命中项的来源和完整 ID。执行 `asm session ID --provider SOURCE`、`asm transcript ID --provider SOURCE --outline`、`asm transcript ID --provider SOURCE --turns N --grep 'TERM'`。记下实际命中回合和原样恢复命令。若有歧义，先看候选，按来源和完整 ID 重查。历史不可读时记录 CLI 给出的原因。
3. 解释最近缓存时先 `asm cache -d 7`，用 `asm cache -d 7 --provider SOURCE --by day --sort hit` 找待看的日期或会话，再以 `asm cache ID --provider SOURCE --calls` 核对。解释 Claude 重建时引用记录支持的原因和费用；解释 Codex 时记录命中率、可比较数、少读 token 和相邻观察。无可比较调用时说明覆盖不足，有比较且零次时报告零次。会话估价另用 `asm cost ID --provider SOURCE`，记录缺价或部分覆盖。

## 遗留问题

C2 新会话、C3 性能与桌面实机按协调者的验收安排继续。

## 已解决的已知问题

- 「asm：在 app 里换了收藏目录后，`asm` 的命令都报 RootsChanged 失败」。已从 `kb/known-issues.md` 移除。自动重建由混合数据和纯 Claude 的测试覆盖。

## 相关文档

- [P4 命令契约](../plans/2026-11-23-codex-integration/cli-parity.md)
- [找与读的开发记录](2026-11-25-cdx-p4-cli-find.md)
- [P3 实机与数字对照](2026-11-25-cdx-p3-verify.md)
- [Codex 数据格式](../docs/codex-session-data-format.md)
- [asm 命令规范](../../skills/asm/references/cli.md)

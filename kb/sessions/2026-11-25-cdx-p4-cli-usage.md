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

## 协调者摘要（cdx-p4-cli-usage-r1）

- UR1 父线程只有客户端 token 总数时，实际及换模型估价的会话行与合计均标为部分估价，响应数和金额仍来自逐响应记录。测试 `cost_keeps_child_estimates_partial_when_parent_only_has_client_tokens`。
- UR2 CLI 和界面共用部分金额格式。小于一美分的正金额显示 `<$0.01*`，未知显示 `—`，完整的零显示 `$0.00`。测试 `cost_formats_subcent_partial_unknown_and_complete_zero_amounts`。
- UR3 `cost --compare` 将客户端显式零额计入 `zero_recorded`，缺值计入 `missing_recorded`，正额仍可进入比较。测试 `cost_compare_distinguishes_missing_zero_and_positive_recorded_amounts`。
- UR4 README 列明默认查询双来源的命令，并注明 `list`、`search-old` 和 `session-old` 只查 Claude。已与 CLI 规范对照。
- 三个回归测试先在 `687a15f` 复现，再通过。`make test` 1,059 项通过，19 项忽略，其中 `spec.rs` 三项通过。
- 冻结数据复核通过。父线程 $0.394098 和换模型 $1.576392 都标为部分估价，保留 14 次完整响应。比较结果为缺记录 1,134、客户端零额 1,223、有效比较对 2,407。
- 纯 Claude 与 `0519ecb` 对照 89 组，含 11 组 `cost`。归一化耗时与隔离路径后全部逐字一致。
- Python parity 21 项逐字通过。P0 的 14 组索引和账本导出一致，命令导出仅有已记录的三类差异。
- 验证证据在 `tmp/2026-11-23-codex-integration/cdx-p4-cli-usage/r1/`。

## 协调者摘要（cdx-p4-polish）

- 验收第 1 条：Usage 空数据启动给 Claude 和 Codex 各建一个空根，并清空该次启动的 `CODEX_SQLITE_HOME`。`bash -n` 和 `fresh-env.sh` 环境探针通过。
- 验收第 2 条：Codex 读取下降带一基调用号，随行观察只保留调用号相差一的边界。`--calls` 在各次调用上显示边界。测试 `codex_cache_drop_shows_only_neighboring_call_boundaries`。
- 验收第 3 条：CLI 生成的会话标识使用裸 ID。skill 说明遇到界面或索引提供的 `codex:<id>` 时，取裸 ID 并加 `--provider codex`。冻结两源输出验证 `frozen-output.py` 通过。
- 验收第 4 条：`cost` 只在显示带 `*` 的金额时打印脚注。Codex 缺估价时显示 `no priceable calls`。测试 `cost_without_priceable_calls_has_no_partial_amount_footnote`。
- 验收第 5 条：两份 skill 参考在搜索和缓存总览命令旁说明 `--include-self` 只用于询问当前对话。skill 元数据验证通过。
- 两项回归先复现再通过。`make test` 1,061 项通过、19 项忽略，其中 `spec.rs` 三项通过。
- 纯 Claude 与 `0519ecb` 对照 89 组，含 `cache` 和 `cost` 各 11 组。归一化耗时与隔离路径后全部逐字一致。
- Python parity 21 项逐字通过。P0 的 14 组索引和账本导出均一致，命令导出沿用 r1 记录的三处差异。
- 验证证据在 `tmp/2026-11-23-codex-integration/cdx-p4-cli-usage/polish/`。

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

## 返工 r1

先更新 `skills/asm/references/cli.md`，再用 CLI 的正常入口写三个回归测试。`r1/red.log` 记录 `687a15f` 的实现将父线程标为完整估价、将正的部分估价显示为 `$0.00*`、将客户端显式零额算作缺值。修复后 `cargo test -p agent-session-core --test cli_usage` 8 项通过，见 `r1/green.log`。`r1/make-test.log` 中全仓测试通过 1,059 项、忽略 19 项，其中 `spec.rs` 三项通过。

实际和换模型估价共用 `SessionSummary::has_codex_client_total()` 判断是否还存在无法拆成逐响应费用的用量。JSON 的 `totals.partial` 和 `totals.as_partial` 继承纳入汇总的会话行的覆盖标记。小额部分估价沿用原界面函数 `partial_cost`，函数移到 core 供两处调用。两类金额仍保留 JSON 精度。跨来源比较从 `total_cost_usd` 单独数缺值与显式零，比较对仍要求已知估价和正额记录。纯 Claude 的默认费用命令沿用旧输出路径。

`r1/frozen-cost.py` 用两源冻结克隆复核审阅样本，见 `r1/frozen-cost.log`。从 Codex 克隆暂移父线程 `01a1a655-d419` 的 rollout 后冷建索引和账本。状态库保留 18,373,426 个客户端 token，子线程仍提供 14 次可完整估价的响应。JSON 行和合计保留实际 $0.394098、换模型 $1.576392，两类覆盖标记均为 `true`。文本行和合计都显示 `$0.39*`、`$1.58*`。只读 SQL 和 `cost --compare` 的 JSON 及文本核对了 1,134 条缺客户端金额、1,223 条显式零、2,407 个比较对和 1,632 条缺 API 估价。原报告中的 2,357 包含前两类。显式查询 Claude 会话 `5e7f4fdf` 时，客户端零额计 1，缺记录计 0。

`r1/claude-diff.py` 用两份 release 二进制从空索引读同一 Claude 克隆，对照 `0519ecb` 的退出码、stdout 和 stderr。89 组中 63 组原样一致，归一化耗时与隔离路径后 89 组、1,161,928 字节逐字一致。11 组费用命令覆盖默认、日期范围、上下文排序、项目、模型、换模型、比较、窗口以及组合过滤与未知目标模型。见 `r1/claude-diff.log`。

按 brief 在 Claude 冻结克隆上执行 `make parity` 的 `scripts/compare-with-python.sh` 流程，21 项逐字通过，包括 7 项列表、3 项会话读取和 11 项搜索。见 `r1/parity.log`。用 P0 `export.sh` 复核，14 组索引和账本导出一致。63 组命令输出沿用前次的三类差异，分别为隔离收藏目录路径、P2 的 AUTO 卡多一个命中、本次物理索引大小为 344.0M（P0 为 341.9M）。与 `0519ecb` 的 `stats` 对照通过。见 `r1/p0-baseline.diff`。

验证后清理本轮的冻结克隆、隔离索引、账本和 `0519ecb` 构建目录，保留原冻结样本及 `r1/` 内的验证脚本、输出和日志。

## 验收后修正

修正 P4 验收的前五项。先补 CLI 规范和行为测试，再修改实现。`polish/red.log` 复现第 10 次调用的下降和第 52 次前的压缩混排，以及无估价金额时仍打印部分估价脚注。修复后 `cli_usage` 10 项通过，见 `polish/green.log`。全量结果见 `polish/make-test.log`。[P4 验收记录](2026-11-25-cdx-p4-verify.md)

缓存诊断继续使用 P3 的连续调用对。JSON 保留零基 `seq`，增加一基 `thread_call`，并在每次下降上给出 `nearby_observations`。文本同时给出下降与观察的调用号。回归样本验证第 10 次的下降只列第 9 次和第 11 次调用之前的边界。第 52 次之前的压缩随 `--calls` 显示在第 52 次调用上。费用回归涵盖没有逐响应用量的线程和没有对应模型价格的调用，JSON 仍保留覆盖状态。

按 CLI 的来源标签、候选项、排除项和结果的生成路径核对，内部索引键与 CLI 会话标识在输出层分开。保留现有输入契约，skill 用同一条规则说明怎样把外部索引键传给查找和阅读命令。搜索和缓存参考的示例旁写明启用 `--include-self` 时当前对话会进入查询范围。见 `polish/skill-validation.log`。

`polish/frozen-output.py` 冷建混合索引，验证搜索命中的 15 个裸 ID、歧义错误的 1,079 个裸候选和缓存总览的当前会话排除。点名查询的文本和 JSON 都把冻结线程 `01a1b0ac` 的 15,104 个 token 下降标在第 7 次调用。详情、费用、阅读、收藏和取消收藏均可使用同一裸 ID 和来源。见 `polish/frozen-output.log`。

Usage 脚本的空启动段在 stub 中执行一次，确认两种根为空、索引和状态文件都指向本轮目录，继承的 SQLite 路径只在该次启动内清空。见 `polish/fresh-env.log`。按任务范围，本轮以环境探针验收空启动。

两份 release 二进制从各自空索引读同一 Claude 冻结克隆。和 `0519ecb` 比较 89 组退出码、stdout 和 stderr，63 组原样一致，归一化耗时和隔离路径后 89 组、1,162,976 字节逐字一致。其中 `cache` 覆盖总览、分组、日期、模型、项目、点名、逐调用和当前会话排除，`cost` 覆盖估价、换模型、客户端比较和上下文窗口。见 `polish/claude-diff.log`。

按 brief 在冻结克隆运行 `make parity` 的比对脚本，7 项列表、3 项会话读取和 11 项搜索逐字通过，见 `polish/parity.log`。P0 的 14 组索引和账本导出一致。63 组命令输出保留隔离收藏路径、P2 的 AUTO 卡多一个命中、索引物理大小 341.9M → 344.0M 三处既有差异，见 `polish/p0-baseline.diff`。验证后清理本轮数据克隆、构建目录、索引与账本，保留日志、脚本和导出。

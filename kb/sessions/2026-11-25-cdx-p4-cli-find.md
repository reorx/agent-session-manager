# asm 跨 Claude 与 Codex 查找会话、阅读回合

## 协调者摘要（cdx-p4-cli-find）

- `search`、`projects`、`session`、`transcript` 默认跨来源，支持 `--provider` 和全局 `--codex-dir`。代码、CLI 规范和本总结在同一提交。
- `transcript` 可用原始 ID、唯一前缀、Claude 记录、Codex rollout 或 ASM 快照。明文、压缩和改名的 rollout 都从首行确定线程，再读 Codex 历史库。
- 冻结数据找到 466 条匹配。两个来源各读到一段包含搜索词的指定回合，`session` 和 `transcript` 的跨来源前缀歧义均返回 1。
- `make test` 1,043 通过、19 忽略、0 失败，`spec.rs` 三项通过。Python parity 21 项逐字通过。证据目录为 `tmp/2026-11-23-codex-integration/cdx-p4-cli-find/`。
- 仅 Claude 时与 `0519ecb` 对照 81 条命令，归一化耗时和隔离目录后 stdout、stderr 和退出码全部一致。
- 兼容性处理保留 Claude-only 的 JSON 字段顺序、旧 ID 查找与错误输出，Codex 和显式来源选项启用新字段。帮助和参数错误可多显示新选项。
- 协调者负责审阅、C2 新会话 skill 验收、C3 性能及实机验收。下一个开发任务负责用量、管理命令和 skill / README。

## 协调者摘要（cdx-p4-cli-find-r1）

- 本提交修复 1d77981 的 F1–F7。`r1/red.log` 记录 8 个新增用例在修复前失败。
- F1 让仅输入历史的 Claude 身份参与歧义。`transcript_counts_history_only_claude_in_exact_and_prefix_ambiguities` 覆盖同一完整 ID 和不同 ID 的同前缀。
- F2 让回复和工具的 `turn: null` 命中可在 `<automatic>` 段读到。`codex_transcript_grep_reads_hits_before_any_numbered_turn` 也核对编号回合从 1 开始。
- F3 恢复旧收藏根有普通 `codex` 文件时的 Claude 导出。见 `transcript_ignores_a_legacy_codex_file_in_claude_favorites_root`。
- F4 将缺 token 和缺更新时间显示为 `null` / `—`，保留实际零值。见 `codex_session_tokens_preserve_unknown_zero_and_incomplete_sums`、`codex_session_uses_null_for_an_unknown_update_date`。
- F5 从历史库或快照统计工具，区分零调用与历史不可读。见 `codex_session_counts_tools_from_history_and_saved_history`。
- F6 将响应模型合入会话卡列表。`codex_session_lists_state_and_counted_response_models` 也核对主模型与搜索过滤一致。
- F7 在混合根复用歧义和缺失诊断。`transcript_uses_source_aware_lookup_errors_in_mixed_homes` 覆盖没有 Codex 候选的情况。
- `make test` 1,051 通过、19 忽略、0 失败，`spec.rs` 三项通过。证据目录为 `tmp/2026-11-23-codex-integration/cdx-p4-cli-find/r1/`。
- 冻结数据的 Python parity 21 项逐字通过。仅 Claude 时与 `0519ecb` 对照 82 条命令，归一化耗时和隔离路径后全部一致。混合数据复验了两个来源的回合导出及 F1、F2、F5–F7。
- 桌面实机和 C3 性能仍由协调者另行安排。

## 概要

P3 已提供两种来源的会话索引、Codex 历史读取、快照和用量。本次先更新 `cli.md`，再写 CLI 行为测试。四个命令共用来源约定，搜索中的文件扫描和历史库扫描共用逐会话计数、片段排序和限额。Codex 的搜索命中用投影位置和回合号，阅读由 P2 的对话组装器及共用的选择性导出器完成。

## 修改的文件

- `skills/asm/references/cli.md` 规定根目录、来源过滤、当前会话排除、ID 与路径解析、JSON 字段、退出码和四个命令的例子。
- `crates/core/src/bin/asm/{main,agent,projects,session,search,cache}.rs` 配置两个来源，共用 ID 解析与输出字段，按来源处理项目统计、会话卡和搜索。`cache` 适配共用的过滤和错误类型，仍按 Claude 查询。
- `crates/core/src/bin/support/transcript.rs` 以路径内容或来源限定后的 ID 分派读取，保留 `-o` 新建文件语义。
- `crates/core/src/search/{codex_sessions,codex,sessions,scan,mod}.rs` 提供 CLI 的 Codex 会话级扫描与既有 FTS 合流。文本优先用接得上的索引与历史尾部，含工具时分页读历史，收藏读快照。
- `crates/core/src/codex/{conversation,items,rollout,snapshot,paths}.rs`、`crates/core/src/index/{codex,db,mod}.rs`、`crates/core/src/transcript.rs`、`crates/core/src/transcript/reading.rs` 和 `crates/core/src/cost.rs` 提供只读发现、路径识别、选择性导出和读取共有元数据的接口。
- `crates/core/tests/{cli_find,codex_search,codex_sessions,provider_identity,search_sessions}.rs` 覆盖两源 CLI、FTS 与扫描的一致性、同 ID 隔离，以及旧命令和用量命令的 Claude-only 行为。
- `crates/app/src/keyboard_tests.rs` 让 Usage 切回 Sessions 的既有用例等待 `Loaded` 触发的重搜标记。`ScanDone` 可以先到，原测试依赖两个事件碰巧被同一批取走。全量运行重现失败，定位后单项通过，见 `make-test-final-r2.log`、`app-reload-fixed.log`。
- `kb/docs/codex-session-data-format.md` 补充 CLI 对历史库、rollout 和快照的读取边界。

## 注意事项

- `--provider` 在限额、计数、前缀查找前生效。`search`、`projects` 用带来源的 `SessionId` 分别排除两个当前会话，两个环境变量同时存在时同名 ID 也各自处理。`session` 和 `transcript` 是显式查找。
- 默认有 Codex 行或显式 `--provider` 时，`search`、`projects`、`session` 输出来源字段。来源已知的会话卡使用原始 `session_id` 和 `provider`。存在完整 ID 时优先完整 ID，同一个 ID 来自两源仍视为歧义。仅 Claude 时沿用 `session` 的前缀规则和 `transcript` 的旧路径定位。
- 跨来源项目以可确定的真实路径归并，路径不存在时以可解析的祖先目录为起点。只有 Claude 数据且未选来源时仍按旧目录键分组。
- `transcript` 直接读取来源数据，独立于 ASM 索引和账本。传入已收藏的 rollout 时优先读同 ID 的快照。历史库缺失、损坏或线程不可读时给出错误。Codex 的搜索 snippet `offset` 是逻辑位置，读取时用 `turn`。
- 同一工具条目的输入和输出各自匹配。Codex 扫描和选择性导出共享工具输入文本，沿用历史投影的条目和回合规则。

## 测试与冻结数据

最终 `make test` 退出 0，1,043 通过、19 个基准或真实数据等用例保持忽略，`cli_find` 的 9 个用例与 `bin/asm/spec.rs` 的 3 个用例全部通过。见 `make-test-final-r3.log`。

`cargo test -p agent-session-core --test cli_find` 的以下六个用例先失败，再通过，见 `bdd-red.log`、`bdd-green.log`。

- `mixed_search_uses_native_ids_and_filters_before_tally_and_limit`
- `mixed_projects_merge_paths_and_count_only_selected_sources`
- `current_ids_are_excluded_independently_and_include_self_restores_them`
- `session_resolves_exact_ids_and_reports_cross_source_prefix_and_id_ambiguity`
- `transcript_reads_both_direct_paths_and_codex_turns_without_an_asm_index`
- `transcript_finds_snapshots_and_explains_unavailable_codex_history`

补测 `codex_scan_reads_history_tail_and_matches_the_refreshed_index` 验证 `--no-scan` 下能读到新回合，刷新后的 FTS 返回同样结果。兼容回归 `claude_only_json_keeps_session_id_first` 检查原 JSON 顺序，`an_unrelated_manifest_does_not_turn_a_claude_file_into_a_codex_snapshot` 检查路径识别，两者在 `compat-red.log` 中先失败。

`scripts/compare-with-python.sh` 按 brief 用 release 二进制、冻结 Claude 根和独立 `parity-0949/` 索引执行。21 项逐字比较通过，其中 `list` 7 项、`session-old` 3 项、`search-old` 11 项。Python 的 HOME 指向冻结 Claude 根，Rust 的 HOME 保留真实项目路径。见 `parity.log`。

冻结自查使用 `cdx-p0-base/frozen/claude/` 与 `cdx-p1-verify/codex-fz/` 的克隆，Codex 状态库的 693 条 rollout 路径在任务克隆内重定向到该克隆。`frozen-smoke.py` 通过独立 ASM 索引执行这些检查。初次冷建及命令见 `frozen-smoke.log`，最终 release 二进制复验见 `frozen-smoke-final.log`。

| 命令 | 结果 |
|---|---|
| `asm search worktree --no-scan -n 0 --json` | 466 条，两种来源，使用 FTS |
| `asm search --provider claude worktree --no-scan -n 20 --json`，`asm session --provider claude e3f18bc7-db7e-4ce5-ab1a-1f9ab39b6c3c --no-scan --json`，`asm transcript --provider claude e3f18bc7-db7e-4ce5-ab1a-1f9ab39b6c3c --turns 2` | 命中第 2 / 6 回合，导出恰好一个回合且含搜索词，16,529 字节 |
| `asm search --provider codex worktree --no-scan -n 20 --json`，`asm session --provider codex 01a1f81e-4389-7302-aba5-8ac5e24e84f9 --no-scan --json`，`asm transcript --provider codex 01a1f81e-4389-7302-aba5-8ac5e24e84f9 --turns 22` | 命中第 22 / 32 回合，导出恰好一个回合且含搜索词，699 字节 |
| `asm session 0 --no-scan --json`，`asm transcript 0` | 两条命令均退出 1，候选显示两种来源。`session` 返回 1,292 项候选 |
| `asm projects --no-scan -n 0 --json` | 44 个项目同时有两种来源的会话 |

## Claude-only 逐字对照

`claude-diff.py` 使用 `git archive 0519ecb` 的源码与单独的 `CARGO_TARGET_DIR` 构建基线。两份 release 二进制读同一份冻结 Claude，Codex 根均指向不存在的目录。两边分别从空索引开始。81 条命令涵盖两种常规输出、旧入口、`--include-self` 的排除环境、缺失与歧义、直接路径、用量、收藏与目录迁移、索引重建。

- 55 / 81 组原样逐字相同。其余 26 组的差异限于耗时及各自隔离目录的绝对路径。归一化两者后，81 / 81 组的 stdout、stderr 和退出码一致，对照 1,156,830 字节。最终证据为 `claude-diff-final.log`。
- 对照中发现的 `search`、`session` JSON 字段位置差异已修复，并由 `claude_only_json_keeps_session_id_first` 持续覆盖。
- 帮助和参数诊断可变化。全局帮助介绍两个来源和 `--codex-dir`，四个命令列出 `--provider`，`transcript` 的参数说明列出新增路径类型。`cli.md` 已注明此类差异。

用 P0 的 `export.sh` 和 P3 已适配的 SQL 对 `3a243a9` 基线补做对照。14 组索引和账本导出逐字一致，63 条命令的导出共三处差异，见 `p0-baseline.diff`。

- `favorites-dir.out` 显示本任务独立收藏目录，基线是 `<BASE>/favorites`。
- `session-old-conv-match.out` 的单张 AUTO 卡命中 24 → 25、合计 381 → 382，是 P2 `76fd6bf` 的既有修正。
- `stats.out` 的物理索引大小为 343.9M，P0 是 341.9M，和 P3 的 Claude-only 导出一致。会话、消息、项目和文件数量一致。

## 给 cdx-p4-cli-usage 的接口

- `bin/asm/main.rs` 的 `Global::codex_dir` 和 `App::codex` 已解析根目录。`--codex-dir` 覆盖 `ASM_CODEX_DIR`，`CODEX_SQLITE_HOME` 和 Codex `config.toml` 的 SQLite home 规则照常生效。
- 在子命令参数里 flatten `agent::ProviderArgs`。索引命令通过 `source.scope(&db)` 得到 `SourceScope` 的 `provider` 和 `show_provider`，`scope.excluded(include_self)` 返回按来源过滤的 `Vec<SessionId>`。`agent::excluded_session` 保留 Claude-only 兼容用法。
- 先按来源筛选候选，再把原始 ID 或前缀交给 `agent::resolve_id`。身份解析涵盖仅输入历史的会话，读取能力在选中身份后判断。`LookupError` 处理歧义和缺失，`App::fail_as_json` 把错误转为规范的 JSON 并保留退出码。`index::codex_transcript_candidates` 返回 `(是否发现任何 Codex 身份, 匹配候选)`，默认的 index-free `transcript` 用它保留纯 Claude 的诊断。
- 会话卡通过 `Db::codex_counted_calls` 读计入的逐响应事实，保留缺失桶与显式零值的区别。`CodexTotals` 的数值列不携带每一桶的完整性，不能据此判断整条会话的响应是否都报告了该字段。
- 按原有位置写 `"session_id": s.id.native()` 来维持 JSON 字段顺序，再通过 `SourceScope::json_provider` 追加来源。`SourceScope::json_meta` 可追加来源过滤和本次实际排除的 ID，旧 `meta.excluded_session` 仍保留。恢复提示调用 `App::resume` 或 `App::resume_text`。

## 交给协调者

- 运行 P4 接下来的开发、审阅与验收任务。用量、收藏和管理命令的跨来源接入，以及收藏根目录改变后的索引修复归 `cdx-p4-cli-usage`。
- 已按字面路径清除本任务的两源克隆、对照构建目录和临时索引，保留测试日志、脚本及对照导出。两份冻结原件仍在。

## 相关文档

- 按 P4 命令契约实现。[CLI 与 Python 行为合同](../plans/2026-11-23-codex-integration/cli-parity.md)
- 补充本次读取行为。[Codex 会话数据格式](../docs/codex-session-data-format.md)
- 复用 P2 的会话级搜索、Codex 对话组装与快照读取。[P2 搜索](2026-11-24-cdx-p2-search.md) [P2 读取](2026-11-24-cdx-p2-reader.md) [P2 收藏](2026-11-24-cdx-p2-fav.md)

## 返工 r1（新 agent 接手）

`transcript` 按 ID 读取时，来源感知路径用 Claude transcript、收藏文件以及 `history_sessions` 建候选。已找到的文件优先于同 ID 输入历史。Codex 发现同时返回是否有任何线程或快照，以便默认查询在混合根下统一报告歧义和缺失，在纯 Claude 根保留原诊断。旧收藏根的普通 `codex` 文件走已有迁移容错。只有确定最终身份、读到正文后才创建 `-o` 文件。

选择性 Codex 阅读把首个编号回合之前的内容聚为一个自动段。`--grep` 对它使用原有的命中、邻近项、工具和上下文处理。自动段可计入 `matched` 或 `context`。纯 `--outline` 和 `--turns` 沿用编号回合，全文导出沿用原格式。

Codex 会话卡对逐响应的输入和输出独立求完整总和。输入拆分只需每个响应的输入、缓存读写齐备且相加有效。缺输入或缺输出的桶在 JSON 中为 `null`，文本为 `—`。复查会话卡数字时发现 Codex 的 `updated_at=0` 是未知日期，也改成 `null` / `—`。`turns`、`prompts` 和 `subagents` 是现有索引计数。工具统计按线程自己的条目计算，fork 的祖先不算作该线程执行的工具。调用计价与账本继续用已有口径。

`cargo test -p agent-session-core --test cli_find` 的初次运行保存在 `r1/red.log`，首次修复后的 17 项通过保存在 `r1/green.log`。`r1/make-test.log` 记录全量，`r1/spec.log` 记录独立的 `cargo test -p agent-session-core --bin asm spec::`。全量之后仅加强 F1 的前缀测试，让两个不同的原始 ID 共享前缀，17 项单独重跑通过，见 `r1/cli-find-final.log`。

旧命令的 Python parity 用 release 二进制和冻结 Claude 副本，通过 `scripts/compare-with-python.sh` 跑了 `make parity` 的 21 项逐字对照，见 `r1/parity.log`。Claude-only 对照从 `git archive 0519ecb` 构建独立 release，两份二进制分别从空索引开始。沿用原 81 组命令，加测旧收藏根的 F3 布局。58 组原样一致，归一化耗时和各自绝对路径后 82 组的 stdout、stderr 和退出码均一致，共对照 1,158,326 字节，见 `r1/claude-diff.log`。

混合验证共查到 466 条 `worktree` 命中、44 个双来源项目。Claude 的第 2 回合与 Codex 的第 22 回合均导出了包含搜索词的整段。F1 在 Claude 副本补了两条仅输入历史项，完整 ID 和不同 ID 共用的前缀在 `session` 与 `transcript` 中各返回两个候选，歧义时没有创建 `-o` 文件。F2 在审阅的自动线程中复现一条 `turn: null` 命中，`transcript --grep` 从自动段导出原句。F5 的会话卡和历史库均计出 18 条命令，F6 的会话卡列出 `gpt-6-astra` 与 `gpt-6.1-sol`。F7 检查了混合根中的纯 Claude 候选歧义和缺失提示，见 `r1/frozen-smoke.log`。

已清理本轮两源副本、对照构建目录和临时索引，证据目录保留日志、脚本及 Python parity 对照文本。冻结原件和真实索引均留在原处。

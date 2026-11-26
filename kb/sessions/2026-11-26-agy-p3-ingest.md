---
created: 2026-11-26
tags:
  - agy
  - antigravity
  - agent-session-manager
  - usage
  - ledger
---

# agy-p3-ingest：agy 用量的 core 入账（agy 接入 P3）

## 协调者摘要（agy-p3-ingest）

- **结果**：agy 用量进了索引和持久库：持久库 v1→v2 在事务里迁移（不删表），`agy/usage.rs` 与 P2 的消息索引同一遍读日志，索引新增 `agy_calls` / `agy_original_marks`（`SCHEMA_VERSION` 27），用量列只由 `Db::refresh_agy_usage` 写；归属按决定 25；收藏原件改为增量读（R2）；补回、写入顺序、遇锁、损坏照 Codex。
- **提交**：本总结所在的提交（`git log -1 -- kb/sessions/2026-11-26-agy-p3-ingest.md`）。
- **测试**：`tests/agy_usage.rs` 15 个行为测试，5 个单元测试，差分测试扩到调用；2 种变异都被抓到；`make test` 36 组 1239 个用例通过。
- **对账**（冻结副本）：`expected_usage.py --ledger --index` 453 次调用 0 差异；`rows_vs_ref.py` 比 38 行合计、Ctx、owner 与 30 个模型分组 0 差异；`agy-base/compare.sh` 两遍 × 2 轮 × 378 个文件 0 差异。
- **Python parity**：两次都没全过，差异都在 Claude 数据上：别的 agent 正在写的会话，和两条 mtime 纳秒级相同的会话并列排序不同；本次没改 Claude 的解析和搜索（第二节）。
- **自己的决定**（第三节）：调用只增改不删；账本存 `turn`、键不含 `source_root`；收藏取副本 ∪ 原件；写过的行重算后只发一次事件；app 暂显示 `—`。
- **未验证**：界面没实机看（agy-p3-app）；可选的 N2–N5 没补；耗时没量。
- **交给协调者**（第五节）：parity 并列排序；持久库损坏后已清理会话的元数据补不回（P1 起）；根 `AGENTS.md` 当前状态一句。
- **交接**：文末「给 agy-p3-price / cache / app 的接口」；证据 `$E` = `tmp/2026-11-25-agy-integration/agy-p3-ingest/`（28 MB，只剩文字，第六节）。

## 一、改了什么

| 位置 | 内容 |
|---|---|
| `agy/usage.rs`（新） | `call(line, conversation, turns)`：一条带用量的 `PLANNER_RESPONSE`（有 `step_index`）就是一次调用；`CallCounts` 记调用数、没有 step 的数、没有用量的数 |
| `model.rs` | `AgyCall`（会话、step、turn、ts、model、未缓存输入、缓存读、输出） |
| `agy/ledger_usage.sql`（新）、`agy/ledger.rs` | 版本 2：`responses` / `owners` / `usage_hourly`，`migrate` 对 v0 建两段、对 v1 只补第二段；`record_usage(batch, Read｜Missing)`（IMMEDIATE 事务，受影响的 owner 从 `responses` 重算小时行）、`usage(ids)`（Claude 格式，id 为 `agy:<owner>`）、`calls`、`response_counts`、`owners`、`salvage_from`、`index_recovery_batch` |
| `index/schema.sql` | `agy_calls`（主键 `session_id, step_index`）、`agy_original_marks`（收藏原件的读取位置，列同 `agy_transcripts`） |
| `index/agy_transcript.rs` | `read(path, mark, conversation)`：同一遍读出调用，`LogUpdate::Replace/Append` 带 `calls`；`Carry.calls`（`#[serde(default)]`）；原件读取位置的读写；差分测试同时比调用和计数 |
| `index/agy_usage.rs`（新） | 写调用、账本补回（`restore_plan`）、归属（`owner_of`，照 Codex）、`refresh_agy_usage`、排队给账本、`flush_agy_usage` / `reconcile_agy_ledger_once` / `salvage_agy_usage`、对外的 `agy_calls` / `agy_counted_calls` / `agy_ledger_usage` |
| `index/agy.rs` | prepare：原件按自己的读取位置读、对账一次、算补回；write：收集调用、写原件读取位置、删掉不再是收藏的行的原件读取位置、行被删时重算它的 owner、调 `agy_usage::write`；写过的行不在写行时发事件，重算后发；报告加 `originals_appended`、`usage` |
| `index/db.rs` | `SCHEMA_VERSION = 27`；`agy_usage` / `agy_reconciled` 字段；`flush_ledger` 在 Codex 之后写 agy；`build_schema` 和 `clear_index` 先抢救 agy 调用，`clear_index` 清掉 `agy_calls`、`agy_original_marks`；持久库损坏重建后把 `agy_reconciled` 复位 |
| `cost.rs` | `agy_call_cost(&AgyCall) -> Option<f64>`：agy 唯一的计价点，现在走 `pricing::price`，agy 模型都没有价 |
| app `model.rs` | `without_usage`：agy 行的用量格用一份去掉用量的副本格式化，仍显示 `—`；测试改为行上带用量时格子还是 `—` |
| fixture | `gen_fixtures.py::agy_usage_main` → `fixtures/agy_usage/`（7 条会话，数字在脚本里手算）；`fixtures/agy_ledger_v1.sql`（冻结的 v1 结构） |
| 文档 | `kb/docs/agy-session-data-format.md`：新增 §7 用量，§5 持久库版本，§6.3 / §6.6 改为增量读原件 |

## 二、测试与证据

**行为测试**（`tests/agy_usage.rs`，fixture `agy_usage/`）：

1. 未缓存输入和缓存读混着的一条会话：in 2020 / cache read 5200 / out 297，没有缓存写，没有 cost。`unpriced_models` 列出 4 个模型，未知模型记为 `""`。Ctx 400，峰值 2050。4 个模型分组。6 次调用和它们的 turn。账本里的时间对得上。
2. 04:00 两侧：03:41、03:59:30 两次调用算 2026-11-19，从 04:10:30 起的 4 次算 2026-11-20。账本小时行按 UTC 小时和模型分。
3. 子会话、孙会话都算到父会话下：两者的 `usage_owner` 都是父会话。父会话行 1950 / 120600 / 270。超过 `LONG_PROMPT` 的调用单独一组。Ctx 只看自己的调用。账本里子会话、孙会话没有自己的用量，全账本每次调用只算一次。
4. 父会话后出现：孤儿先算在自己名下；状态库里加上父会话后，下次扫描改归父会话（`regrouped = 1`），账本的小时行跟着移过去。
5. 互指的环（决定 25）：A 的 owner 是 B，B 的 owner 是 A。账本里每次调用只算一次，各在对方名下；表里两行都显示自己加对方。再扫一次没有变化。
6. 再扫一次不写用量。追加的日志只算新增的调用，turn 从读取位置接着数。换 inode 重写日志，从头读，调用不重复。第二个索引共用同一个账本，不多记。
7. 在 7 个位置切开分段扫描（包括行中间），得到的调用、合计、Ctx 和分组等于整份读一次。
8. 会话被 agy 清理后，行变成已删除行，用量还在。`rebuild` 时先从账本补回全部 14 次调用，再用 agy 还留着的日志覆盖。新建的索引也一样。被清理的子会话靠账本记下的父会话，仍算在父会话下。
9. v1 账本迁到 v2：v1 里那条会话（agy 里已经没有）还是已删除行；`observed` 从 3 变成 4；表结构和新建的账本相同。
10. 账本损坏会被移走，删掉会重建。两种情况下都从索引补回，`responses`、`owners`、`usage_hourly` 和原来相同。
11. 版本不同的索引在重建前，先把 agy 调用交给账本。
12. prepare 之后账本被别的进程锁住：这次扫描按 busy 失败，索引不变；下次扫描补记。
13. 扫不扫 agy，Claude 和 Codex 的账本内容、Claude 和 Codex 行的用量都相同。没有 agy 根时不建 agy 账本。
14. `asm` 的 cost / cost --compare / cache / projects / search / session 输出，在有没有 agy 调用时逐字相同（决定 8）。
15. 收藏：第一次扫描从头读原件（`originals_read = 1`）。原件追加后接着读（`originals_appended = 1`），追加的调用不在包里。原件被清理后调用还在。`rebuild` 后取的是包里的调用加上账本里的。

**单元测试**：`agy::usage` 3 个，`index::agy_usage::owner_of` 1 个（含孤儿、环、走进环的链），`index::agy_transcript` 1 个（fixture 的 turn 和计数）。两个差分测试（每份 fixture 日志、随机拼成的日志，在随机位置接着读）现在也比较调用和 `CallCounts`。

**变异**：
- 让 `restore_plan` 永远返回空：抓到 2 个测试失败（清理后重建、收藏）。
- 让打开时永远不对账：抓到 1 个测试失败（账本损坏或被删）。
- 变异代码已删掉，`grep MUTANT_` 没有结果。

**冻结副本对账**（`$E/reconcile-084321/`）：
- 做法：用 release 版 `asm index` 在 scratch 索引上扫一次（`ASM_DB`、`ASM_STATE`、收藏目录、废纸篓都指向 scratch）。
- 参考脚本：`expected_usage.py --ledger --index` 退出码 0。`comparison.md` 里 453 次调用、0 差异（`compare.log`）。
- 会话行：`rows_vs_ref.py` 比对 38 行会话行的 token 合计（有子会话的行对 `owners.tsv`）、`context_tokens`、`context_peak`、`context_model`、owner，以及「有调用就没有 cost」；另比 30 个模型分组，全部 0 差异（`rows_vs_ref.log`）。
- 冻结副本没有子会话，归属只在 fixture 上验证过。
- 跑的时候 `agy-base-r3` 已经把 `conversations/` 恢复到 38 个文件，所以没有遇到「缺会话库」的情况。

**`agy-base/compare.sh`**：
- 两次运行：`compare-1-084556.log`、`compare-2-084851.log`。
- 每次 a、b 两轮，各 378 个文件，0 差异，退出码 0。
- 脚本用到 `sandbox-exec`，所以在沙箱外跑。

**Python parity**（`scripts/compare-with-python.sh`，`ASM_DB` 在 scratch）：两次都没全过，差异都在 Claude 的真实数据上。

| 次 | 结果 | 差异 |
|---|---|---|
| 1（`parity-085150`） | 18 / 21 | `list-code-30d`：3 条 08:52 还在写的 cw_edge 会话，大小差 0.1M。`search-cjk`、`search-regex`：vocalflow 的 `3283ff65` 和 `5d4183f3` 两边顺序相反 |
| 2（`parity-085851`） | 16 / 21 | 第 1 次的三项，加上 `search-grafana`、`search-bash`：扫描期间新出现一条会话，会话数差 1 |

- 两条 vocalflow 会话的 mtime 都是 `1795651565.429000000`，精确到纳秒相同。它们在今天 08:06 被同时设过，猜测是某次复制或归档。
- 所以按「更新时间降序」排是并列，并列时 Python 和 `asm` 的顺序不同。
- 本次改动的文件都不是 Claude 的解析、搜索或排序代码（见第一节）。我判断这不是回归，但没有用旧版 `asm` 重跑来证实。

**`make test`**：退出码 0，36 组测试全部 ok，共 1239 个用例（`$E/make-test.log`）。

## 三、自己的决定

1. **调用只增改、不删**。
   - 索引的 `agy_calls` 按 `(会话, step)` upsert，日志从头读时也不删本次没读到的调用。这一点和 Codex 的 `retain_codex_calls` 不同。
   - 理由：调用确实发生过，账本也保留着它；索引和账本保持一致，补回的逻辑就简单。
   - 补回方向是账本 → 索引：某行的调用数比账本少，就在扫描前从账本取出这行的全部调用；写事务里先写这些，再写这次日志读到的（日志为准）。
   - 反方向是索引 → 账本：每次打开索引后第一次读 agy 时对一次（`reconcile_agy_ledger_once`），账本重建后再对一次。
2. **账本的 `responses` 多存 `turn`**（规格里没有）：这样补回来的调用和从日志读出的完全相同，给 agy-p3-cache 用。
3. **`responses` 的键不含 `source_root`**：同一会话复制到另一个根，调用是同一批，不该算两次。
4. **收藏的调用是副本和原件的并集**，都记在这行的 ID 下。副本是原件的前缀，所以原件还在时等于原件的，原件没了时是副本的，再加上之前读到的。原件有自己的读取位置表 `agy_original_marks`，行不再是收藏时删掉它。
5. **归属照决定 25**。
   - 什么算已知：索引里有这行，或 agy 账本里这个根下有这条会话。
   - 父会话取自：行的 `agy.parent_id`；没有时用账本里记下的 `facts.parent_id`。
   - `usage_owner` 存行键，算在自己名下时为空。
   - owner 变了的行，旧 owner、新 owner 和它自己都重算。
   - agy 没有 Codex 那样的「保留子会话」表：子会话被清理后，行由决定 14 的已删除行保留。
6. **遇锁照 Codex**：写账本时被锁，整次扫描按 busy 失败，没有要记的调用就不碰账本。P1 的 `locked_agy_ledger_leaves_claude_and_codex_alone` 照常通过。
7. **写过的行只发一次事件**。`upsert_session` 会覆盖 context 列，所以写过的行都要重算用量；事件放到重算之后发。若写行时先发一次，P1 的 `rescan_without_changes_writes_zero_agy_rows_and_updates_only_changed` 会失败（同一行收到 2 个事件）。
8. **app 先显示 `—`**：做法和 Codex 入账那一期一样，agy 行的格子用一份去掉用量的副本格式化。改由 agy-p3-app 接上。

## 四、没做的与已知缺口

- 可选的 N2–N5（`agy-p2-review/review-fav.md`「复核 r1」R1）没补。它们说的是「改回原件」和收藏原件的项目路径这几处，代码本身是对的，只是没有测试钉住。
- 没量冷启动和单次扫描的耗时。日志本来就读，用量只是多解析三个字段，再写一张表。
- 界面没实机跑过：agy 行的格子是 `—`，Usage 视图还没合并 agy 账本。
- 收藏包里没有父会话关系。原件和账本都没了的收藏子会话，会算在自己名下（规格写的是「靠账本」）。

## 五、交给协调者

1. **parity 并列排序**（第二节）：两条会话 mtime 完全相同时，Python 和 `asm` 的 search 输出顺序不同。建议记进 `kb/known-issues.md`，或者让两边并列时都按 id 排。这只影响 parity 比对，用户看不到。
2. **持久库损坏**：agy 账本损坏后，用量会从索引补回，会话元数据要等下次扫描补回。已被 agy 清理的会话，元数据补不回来，行会消失。这是 P1 起就有的，P3 没改。
3. 根 `AGENTS.md`「当前状态」的 agy 段可以加一句：P3 core 入账已完成（2026-11-26，`kb/sessions/2026-11-26-agy-p3-ingest.md`），持久库 v2，索引 `agy_calls`，`SCHEMA_VERSION` 27。

## 六、临时文件

`$E` = `tmp/2026-11-25-agy-integration/agy-p3-ingest/`，共 28 MB，都是文字：

- `reconcile-084321/`：`agy-usage-cmp/`（参考脚本的全部输出，含 `comparison.tsv` / `.md`）、`compare.log`、`rows_vs_ref.log`、agy 账本（176 KB）
- `compare-1-084556/`、`compare-2-084851/`（各 5.3 MB，命令输出）和两份 `.log`
- `parity-085150/`、`parity-085851/`（各约 8 MB，Python 与 `asm` 的输出和 diff）和两份 `.log`
- `make-test.log`、`rows_vs_ref.py`、`explore.py` / `explore.txt`（开工时对冻结副本的探查）

7 份索引副本（每份 430–466 MB）和各轮 Claude、Codex 账本的副本，都已按字面路径删掉。

## 给 agy-p3-price / cache / app 的接口

**agy-p3-price**
- 唯一的计价点是 `cost::agy_call_cost(&AgyCall) -> Option<f64>`。现在它调 `pricing::price(model)`：agy 的模型名带努力档后缀，所以都没有价。
- 行上的 `cost_usd`、`session_model_usage.cost_usd`、`unpriced_models` 都由 `refresh_agy_usage` 逐次调用这个函数算出，存在索引里。所以改价格或改模型名映射之后，要提升 `SCHEMA_VERSION`。
- 分组里的 `long_prompt` 用的是 `pricing::LONG_PROMPT`（总输入 > 100k）。Gemini 的长 prompt 门槛如果不同，要在这里、分组和 `AgyLedger::usage` 三处一起改。
- 未知模型在分组和账本里存为 `''`，在 `unpriced_models` 里也是 `""`。
- Ctx：`context_tokens` / `context_peak` / `context_model` 已经填好。`SessionSummary::context_ratio` 对 agy 仍返回 None，窗口由你们来接。

**agy-p3-cache**
- `Db::agy_calls(&SessionId) -> Vec<AgyCall>`：这条会话自己的调用，按 step 排，带 turn、ts、model 和三种 token。
- `Db::agy_counted_calls(&SessionId)`：自己的加上子会话的，按时间排。
- 判断子会话：看行的 `agy.parent_id` 和 `nesting_depth`（决定 25：有父会话，包括孤儿，或 `nesting_depth > 0` 的不诊断）。
- 账本 `responses` 里也有 turn 和 ts。
- 冻结副本上参考脚本给出 2 次骤降：`7e6e6741` 81→83、`6d011cb3` 93→97。
- 诊断结果要存进索引的话，提升 `SCHEMA_VERSION`。
- 读取位置的 `carry.calls`（`CallCounts`）里有「没有 step」和「没有用量」的响应数，需要的话可以拿来用。

**agy-p3-app**
- 会话表：删掉 app `model.rs` 里 `SessionRow::from_summary` 的 `usage_free` 分支和 `without_usage`，并改测试 `an_agy_row_shows_missing_usage_as_dashes_and_its_own_metadata`。
- 合计：`table.rs::recompute` 现在把 agy 行一律标成不完整。改成 Codex 那样：`usage_owner` 是另一行、而且那一行也显示着时，跳过这一行，否则子会话会重复计算。互指的环里两行都显示自己加对方（决定 25）。
- Usage 视图：`Db::agy_ledger_usage(Option<&[SessionId]>) -> Option<Vec<SessionUsage>>` 是 Claude 格式，id 为行键 `agy:<owner>`。只传非 agy 的 id 时返回空；显式列出的 owner 没有用量时给一条空记录。可以在 store 线程里和 Claude 的 `ledger_usage` 一起发出，在 `UsageData` 里合并。价格到位前这些调用都算 unpriced。
- 扫描报告：`AgyScanReport::usage`（`AgyUsageScan { calls, restored, regrouped, refreshed }`），以及 `originals_read`、`originals_appended`。`changed()` 也把用量重算算作变化。

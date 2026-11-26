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

- **结果**：agy 用量进了索引和持久库：持久库 v1→v2 在事务里迁移（不删表），`agy/usage.rs` 与 P2 的消息索引同一遍读日志，索引新增 `agy_calls` / `agy_original_marks`，用量列只由 `Db::refresh_agy_usage` 写；归属按决定 25；收藏原件改为增量读（R2）；补回、写入顺序、遇锁、损坏照 Codex。
- **返工 r1**（第七节）：I1 token 数超过 `1 << 40` 当作没有这个字段（`Line::parse`），超大值不再卡住所有来源的扫描；I2 agy 根不在、但持久库在时也从持久库补回；I6 agy 已没有的会话先按持久库 `owners` 归属；I3 搬了审阅的 3 条探针，另补了钉住 M13、M4 的两条；I5 文档补一句。`SCHEMA_VERSION` 27 → 28，因为解析结果变了。
- **返工 r2**（第八节）：I11 从持久库补回时也按 `1 << 40` 过滤；I8 搬了审阅探针（索引整库新建后只靠持久库 `owners`）；I9 补了 M2 那条路径的测试；I7 照决定 30 写进文档，行为不变；I10 写进文档。`SCHEMA_VERSION` 不再提升，理由见第八节。
- **提交**：本总结所在的提交（`git log -1 -- kb/sessions/2026-11-26-agy-p3-ingest.md`）。
- **测试**：`tests/agy_usage.rs` 26 个行为测试，6 个单元测试。r1、r2 的修复都先红后绿；审阅的存活变异 M1、M2、M3、M4、M11、M13、Ro、Rg、Rl，以及 r1、r2 的 5 个回退变异都被抓到；M8、M10 不补（理由在第七节）。`make test` 36 组 1251 个用例通过。
- **对账**（冻结副本，r1 后）：ref r1（12fecb4）的 `--ledger --index` 8 项全部 0 差异；`agy-base/compare.sh` 两遍 0 差异（r2 后又跑一遍，0 差异）；审阅的复现脚本在 release `asm` 上三次 `index` 都 exit 0，新 Claude 会话写进了索引。
- **Python parity**：首轮两次没全过，差异在 Claude 数据上（正在写入、mtime 并列排序）。审阅已核实并列排序是既有问题（92e8312 同样）。r1 没改 Claude 代码，没再跑。
- **自己的决定**（第三节、第七节）：调用只增改不删；账本存 `turn`、键不含 `source_root`；收藏取副本 ∪ 原件；写过的行重算后只发一次事件；app 暂显示 `—`。r1 新增两条：上限放在 `Line::parse`，消息和回合卡也看不到超大值；已知会话加上「用量记在它名下的」。
- **未验证**：界面没实机看（agy-p3-app）；可选的 N2–N5 没补；耗时没量。
- **交给协调者**（第五节、第七节）：Codex 有 I2 同样的缺口（`index/codex.rs:421`）；parity 并列排序；持久库损坏后已清理会话的元数据补不回（P1 起）；根 `AGENTS.md` 一句（版本号是 28）。
- **交接**：文末「给 agy-p3-price / cache / app 的接口」；证据 `$E` = `tmp/2026-11-25-agy-integration/agy-p3-ingest/`（第六节、第七节）。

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
- ~~收藏包里没有父会话关系。原件和账本都没了的收藏子会话，会算在自己名下（规格写的是「靠账本」）。~~ r1 更正：包里存了 `parent_id`。持久库元数据丢了以后的归属见第七节 I6。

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

## 七、返工 r1

审阅：`tmp/2026-11-25-agy-integration/agy-p3-review/review-ingest.md`；任务：`tasks/agy-p3-ingest-r1.md`；处理方式：brief 决定 28。本节的证据在 `$E/r1/`。

### 改了什么

| 位置 | 内容 |
|---|---|
| `agy/transcript.rs` | I1：`MAX_COUNT = 1 << 40`（照 `codex/usage.rs::count`）。`Line::parse` 读三个 token 字段时，超过上限的当作没有这个字段，不截到上限。所以 `messages` 的 token 列、回合卡、调用都看不到超大值；三个字段都超过的响应不是调用（计进 `without_usage`） |
| `index/agy_usage.rs` | `restore_plan` 改为 `ledger_plan`，返回 `LedgerPlan { restore, owners }`：同一次读持久库，取补回用的调用和 `owners`。I6：`write` 里 agy 已没有的会话（`agy_sessions.data` 的 `resume_blocker` 为 `deleted`，即已删除的行和原件被清理的收藏）按顺序取父会话：持久库 `owners` 记的 owner → 索引存的 owner → 行记的 `parent_id`，前两个是自己时跳过。已知会话加上持久库 `owners` 两端和索引的 `usage_owner`，也就是「用量记在它名下的」 |
| `index/agy.rs` | I2：`prepare` 读持久库的条件从「读了 agy 根」改成「读了 agy 根，或者持久库已经存在」（`Db::has_agy_ledger`），没有根也没有持久库时不新建 |
| `index/db.rs` | `has_agy_ledger()`；`SCHEMA_VERSION` 27 → 28 |
| `tests/agy_usage.rs` | 新增 8 个行为测试（见下）；`agy::usage` 新增 1 个单元测试 |
| `kb/docs/agy-session-data-format.md` | §7.1 加上限；§7.2 归属改写，加 agy 已没有的会话怎样取父会话、什么算已知会话，补回加「根不在但持久库在」；§7.3 加分叉副本（I5），损坏后 owner 照旧 |

### 每条修复先红后绿

| 修复 | 测试 | 修前失败的一行 |
|---|---|---|
| I1 | `a_token_count_past_two_to_the_forty_is_no_count_and_the_scan_goes_on`：追加 `i64::MAX`、`2^40`、`2^40 + 1`、`u64::MAX` 几种值，同时新加一个 Claude 会话；扫描成功，Claude 行写进了索引，超大值按缺字段计，`2^40` 本身照记，下一次扫描也成功 | `panicked at crates/core/src/index/agy_usage.rs:253:13: attempt to add with overflow`（debug 版；release 版是账本 `sum()` 的 integer overflow，见下面的复现） |
| I1 | `agy::usage::tests::a_count_past_two_to_the_forty_is_the_field_missing` | 修前没单独跑。回退变异 R1（上限改回 `u64::MAX`）让它和上一条都失败 |
| I2 | `a_favorite_keeps_the_ledger_s_calls_through_a_rebuild_with_agy_s_root_gone`（审阅探针 P4） | `left: 0 right: 7`（`restored`） |
| I6 | `a_subagent_agy_cleaned_up_counts_under_its_parent_after_the_ledger_lost_their_metadata`：子会话和父会话都被 agy 清理，持久库损坏后重建，连扫两次。分两支：子会话是收藏，或者只剩 `history.jsonl` 里的一条后续提示 | 收藏一支：`left: (None, (850, 600, 110, 0)) right: (Some(agy:…0052), (550, 600, 80, 0))`，子会话改归自己，还把孙会话的调用算了进来。history 一支是修后补的，回退变异 R3a 让它失败 |

- I2 的断言修后从 `restored = 7` 改为 `CALLS + 1 = 15`，并加了父会话行的断言。原因：根不在时重建，索引留下的其他行（不是收藏的已删除行）也一起拿回了调用。审阅在 I2「影响」第 3 条提到，这些行的 `agy_calls` 原本是空的，修后也补回了。
- 收藏一支没用上「先读 `owners`」：包里存了父会话，修前失败是因为父会话不再算已知。~~history 一支的行没有记下父会话，只能靠 `owners`。~~ r2 更正：这个测试接着用同一份索引，索引自己存的 `usage_owner` 就够保住归属，所以变异 Ro、Rg、Rl 都没被抓到。只有索引整个新建（版本号不符、新的 `ASM_DB`）时才非靠持久库 `owners` 不可，这由 r2 搬进来的审阅探针钉住（第八节）。

### I3：探针搬进仓库，加变异

搬进 `tests/agy_usage.rs` 的探针，按仓库的写法改了名：
- `a_row_agy_renamed_without_a_new_call_keeps_its_usage_and_context`（M1，审阅 P2），另比合计和分组；
- `a_subagent_s_new_call_counts_in_its_parent_s_row_too`（M3，审阅 P1）；
- `the_context_is_the_row_s_own_last_call_even_after_a_subagent_s_later_one`（M11，审阅 P3），另比子会话自己的 Ctx。

新写的两条：
- `the_ledger_s_hours_tell_a_subagent_s_calls_from_the_conversation_s_own`：钉住 M13。Usage 视图读的 `agy_ledger_usage` 里，父会话自己 2 次、子会话和孙会话 3 次分开，没有子会话的会话全是自己的；
- `a_rebuild_hands_the_index_s_agy_calls_to_the_ledger_before_emptying_the_index`：钉住 M4。持久库缺调用（放回了旧副本）时 `rebuild`，`clear_index` 先抢救，调用回得来。

变异在主工作区跑（`$E/r1/mutants.py`）：每次改一处，跑 `agy_usage`、`agy_favorites` 和 lib 的 agy 测试，再写回原文。跑完逐字节核对文件，和原来相同。日志在 `$E/r1/mutants.log` 和 `mutants-r3.log`。

| 变异 | 结果 |
|---|---|
| M1 写过的行不重算 | 被 `a_row_agy_renamed_…` 抓到 |
| M3 变化行的 owner 不重算 | 被 `a_subagent_s_new_call_…` 抓到 |
| M4 `clear_index` 不抢救 | 被 `a_rebuild_hands_…` 抓到 |
| M11 Ctx 用全部计入的调用 | 被 `the_context_is_…` 抓到 |
| M13 `AgyLedger::usage` 的 `sub` 恒为 false | 被 `the_ledger_s_hours_…` 抓到 |
| R1 去掉上限、R2 根不在时不读持久库、R3a 已没有的会话只看行记的父会话、R3b owner 不算已知 | 分别被 I1、I2、I6 的测试抓到 |
| M2 换 owner 时旧 owner 不重算 | 存活，不补 |
| M8 行被删时它的 owner 不重算 | 存活，不补 |
| M10 flush 时发现持久库坏了、重建后不对账 | 存活，不补 |

不补的理由：
- **M2**：旧 owner 只在两种情况下变成别人。一是链上更高处出现了父会话，这时旧 owner 自己也改了归属，已经在重算的集合里。二是旧 owner 的行没了，也就没有行要重算。要测到它，得让 agy 给一个会话换父会话，agy 不会这样做。（r2 更正：r1 新增了第三种。agy 已没有的会话先用持久库的 owner，持久库和索引的 owner 不同时，旧 owner 自己不变也要重算。r2 补了测试，见第八节。）
- **M8**：agy 行只在 agy、持久库元数据、`history.jsonl` 都没有它时才会被删，也就是持久库损坏后的已知问题（第五节第 2 条）。在这条路径上钉住现在的行为，等于把那个问题的现状固定下来。
- **M10**：要在同一次扫描的 prepare 和 flush 之间损坏持久库，而这时扫描自己的连接还开着它。SQLite 这时从缓存和 WAL 读，发不发现损坏不确定，写出来的测试不可靠。打开时就发现损坏的情况由 test 10 钉住。
- M5、M6、M9、M15：审阅判断不必补，我同意，没跑。

### `SCHEMA_VERSION` 27 → 28

- 上限改变了解析结果：超过 `2^40` 的 token 数原来照记，现在当作没有这个字段，影响 `agy_calls` 和 `messages` 的 token 列。
- AGENTS.md 的规则是「schema 看不出的变化（包括改解析结果）要提升 `SCHEMA_VERSION`」，所以提升。
- 提升后，版本 27 的索引会重建一次：重建前 agy 调用先抢救进持久库，之后日志重读，持久库里同一 step 被这次读到的值覆盖，超大值也就消失了。
- 代价是开发中的索引都整库重建一次。多来源版本还没发布，没有用户受影响。
- 留下的边角：版本 27 的开发版如果读到过超大值，而那份日志后来没了，这个值就留在持久库里，重建后补回索引时会原样带回来。只有接近 i64 上限的值，再加上新的调用，才可能再次溢出。这需要 27 版恰好读到过这种数据，没有处理。

### I1 复现（release `asm`）

- 脚本：审阅的 `agy-p3-review/repro-overflow/run.sh`，复制到 `$E/r1/repro-overflow/`，用仓库 fixture 的副本。
- 二进制：修后的 release `asm`。
- 结果（`$E/r1/repro-overflow/r1.log`）：
  - 三次 `index` 都 `exit=0`。修前第二、三次是 `exit=1`（`agy ledger`）。
  - 新 Claude 会话 `33333333-…00ff` 写进了索引（1 行）。
  - u_main 的调用是 8 次，step 12、13 记为 `(input 0, cache_read 0, output 1)`；行合计 `(2020, 5200, 299)`；持久库里也是这两次。
- 脚本里的 `sqlite3 "file:…?mode=ro"` 两行报 `unable to open database file`：WAL 模式的库没有 `-shm` 文件，只读打开时建不了它。审阅的 `new.log` 也是这样。我用 Python 普通方式打开 scratch 副本查的，结果追加在同一份日志末尾。

### I4、I5

- **I4**：现实里没有来源。agy 的日志只追加不改写，收藏副本是原件逐字节的前缀。所以同一 step 再读到时，内容和上次相同，不会出现「这次缺字段、上次有值」的情况，也就不会用 0 或 `model: null` 覆盖已知值。将来 agy 会改写日志时，再照 Codex 的「弱观测只补空缺」改。
- **I5**：在 §7.3 `responses` 下补了分叉副本的行为。两个根各自续写同一会话时，同号 step 以后读到的为准，账本只留一份；一边多出来的 step 也记在这个会话下，所以合起来既不是哪一边的，也不是两边之和。只有用户在两个 `HOME` 里恢复同一会话才会这样，不处理。

### 验证

- 覆盖改动的测试：`agy_usage` 23 个、`agy_favorites` 16 个、`agy_sessions` 29 个、`agy_conversation` 16 个、`agy_search` 13 个、lib agy 28 个，全部通过。
- 冻结副本对账（`$E/r1/reconcile-101519/`）：
  - 用修后的 release `asm index`，Claude、Codex 给空目录；
  - 用 ref r1（12fecb4）的 `expected_usage.py --ledger --index` 比对，退出码 0；
  - 8 项全部 0 差异：`ledger.responses` 453、`ledger.owners` 30、`ledger.usage_hourly` 42、`ledger.days` 4、`index.agy_calls` 453、`index.rows` 38、`index.sessions` 38、`index.session_model_usage` 30。
- `agy-base/compare.sh` 两遍（`compare-1-100841.log`、`compare-2-101150.log`）：每遍 a、b 两轮各 378 个文件，0 差异，退出码 0。
- `make test`：在最终代码上跑一次，退出码 0。36 组全部 ok，共 1248 个用例，比首轮多的 9 个就是 r1 新增的测试（`$E/r1/make-test.log`）。

### 交给协调者（r1）

1. **Codex 有 I2 同样的缺口**（决定 28 说收尾时记 known-issues）。
   - `index/codex.rs:421`：`prepare_live` 在 `!dir.root().is_dir()` 时直接返回 `CodexState::NoRoot`，走不到 `:504` 的 `codex_usage::prepare`。所以 `codex_usage.rs:191` 起「`lacking` → 从 Codex 持久库 `restore`」这段不会跑。
   - 后果：Codex 根整个不在时重建索引，收藏行只剩快照里的调用。这是照代码推断的，没实测。
2. 根 `AGENTS.md`「当前状态」的那一句，版本号要写 28，不是 27。
3. 第五节第 2 条（持久库损坏）补一点：agy 已清理会话的元数据仍补不回来，但 r1 后它们的 owner 随用量从索引补回，归属不再被改。剩下的问题只是行会消失（P1 起就有）。

### 临时文件（r1）

`$E/r1/` 只留文字证据：
- `mutants.py`、`mutants.log`、`mutants-r3.log`；
- `red-integration.log`、`green-integration.log`；
- `repro-overflow/{run.sh,r1.log}`；
- `reconcile-101519/{compare.log,asm-index.log,agy-usage-cmp/}`；
- `compare-{1,2}-*.log`；
- `make-test.log`。

索引、持久库、fixture 的副本，以及 `compare-*` 的命令输出目录，都按字面路径删掉了。

## 八、返工 r2

复核 r1 可签收（`agy-p3-review/review-ingest.md`「复核 r1」），r2 做它的建议 I7–I11。任务：`tasks/agy-p3-ingest-r2.md`；口径：brief 决定 30。证据在 `$E/r2/`。

### 改了什么

| 位置 | 内容 |
|---|---|
| `agy/ledger.rs` | I11：`AgyLedger::calls`（只用于补回）把超过 `MAX_COUNT` 的计数记为 0，和现在读日志的结果相同 |
| `agy/transcript.rs` | `MAX_COUNT` 改为 `pub(crate)`，供上面使用 |
| `tests/agy_usage.rs` | 新增 3 个行为测试；第一个测试加了 step 8 的断言（I7） |
| `kb/docs/agy-session-data-format.md` | §7.1 写明 I7 的口径；§7.2 加 I10 一句，补回一段加 I11 |
| 本总结 | 第七节两处更正（I8 的说法、M2 的理由） |

### 逐条

- **I7**：行为不改，只把决定 30 的口径写进 §7.1：三个 token 字段都没有的 `PLANNER_RESPONSE`（包括三个都超过上限的）不算调用、不入账，只计入 `CallCounts.without_usage`。钉住它的测试已经有：
  - `agy::usage` 的两个单元测试：`a_response_without_usage_or_a_step_is_no_call_and_is_counted`、`a_count_past_two_to_the_forty_is_the_field_missing`。
  - 第一个行为测试列出了 u_main 的全部调用，其中没有 step 8，账本也是 `CALLS` 条。
  - 这次又加了一句显式断言：step 8 不在 `agy_calls`，也不在账本的 `responses`。
- **I8**：审阅探针搬进来，改名为 `a_subagent_only_history_names_keeps_its_owner_after_a_damaged_ledger_and_a_new_index`。
  - 步骤：子会话、父会话被 agy 清理 → 持久库损坏后重建 → 把索引版本号改小，让它整库新建 → 连扫两次。
  - 新索引里子会话那行的 `parent_id` 是空的，归属只能靠持久库的 `owners`。
  - 这个测试在修改前的代码上就通过，抓的是变异：Ro、Rg、Rl 都被它抓到（见下表）。
  - 第七节「history 一支只能靠 owners」的说法已更正。
- **I9**：补了测试 `the_owner_the_index_had_sums_again_when_a_cleaned_up_conversation_counts_under_the_ledger_s`。
  - 做法：把持久库里孙会话的 owner 改成 u_main，再让 agy 清理孙会话。改 owner 是用来代替「放回了旧账本」或「另一个索引的账本」。
  - 结果：孙会话改归 u_main。父会话自己什么都没变，也照样重算，合计里去掉了孙会话的 `(300, 0, 30)`。
  - M2 被它抓到。
  - 测试只断言索引的行和账本的 `owners`，不看账本的 `usage_hourly`。原因：直接改 `owners` 绕过了持久库自己的重算，父会话的小时行还停在改之前。真的放回一份旧账本时，它的小时行和 `owners` 是一致的。
- **I10**：§7.2「已知会话」后加了一句：持久库 `owners` 不带根，一份持久库见过两个根时，另一个根的会话也算已知，这个根的子会话可能归到它名下；ref 只认本根会建行的会话，单根时两边相同。
- **I11**：补回时按上限过滤。测试 `a_count_past_two_to_the_forty_the_ledger_kept_is_none_when_it_gives_the_call_back` 先红后绿：
  - 做法：u_main 被 agy 清理后，把持久库里 step 11 的 input 改成 `2^50`，step 9 的三个计数都改成 `2^50`（模拟 27 版照原值记下的），然后 `rebuild`。
  - 修前失败的一行：`left: (6, [(9, Some(2), None, 1125899906842624, 1125899906842624, 1125899906842624), (11, Some(3), Some("gemini-3.8-flash-low"), 1125899906842624, 0, 40)])`，超大值原样回到了索引。
  - 修后：step 11 记为 `(0, 0, 40)`，step 9 记为 `(0, 0, 0)`，行合计 `(1550, 5200, 290)`。再扫一次，`restored` 和 `refreshed` 都是 0。
  - 自己的决定：三个计数都超过上限的响应补回后仍是一次调用，记为 `(0, 0, 0)`，没有按 I7 丢掉。持久库算它是一次响应；索引要是少这一条，每次扫描都会发现索引比持久库少、再补一遍（一直重算、一直发事件）。持久库里的原值不改（见「交给协调者」）。

### 变异

在主工作区跑（`$E/r2/mutants.py`，写回原文，跑完逐字节核对文件和原来相同，日志 `$E/r2/mutants.log`）：

| 变异 | 结果 |
|---|---|
| Ro `ledger_plan` 不读 `owners` | 被 I8、I9 的测试抓到 |
| Rg 已没有的会话不看持久库的 owner | 被 I8、I9 的测试抓到 |
| Rl 已知会话不含持久库的 owners | 被 I8 的测试抓到 |
| M2 换 owner 时旧 owner 不重算 | 被 I9 的测试抓到 |
| R4 补回不按上限过滤（I11 回退） | 被 I11 的测试抓到 |

审阅列出、仍然存活的 Rh、Ri、Rj、Rm，都只在持久库和索引的 owner 不一致、而且两者的组合恰好有区别时才可达，r2 没有为它们补测试。M8、M10 的理由不变（第七节）。

### `SCHEMA_VERSION`：不提升（仍是 28）

- 补回的结果只在一种数据上变：27 版开发版照原值写进持久库的、超过 `2^40` 的计数，而且对应的日志后来没了。28 版在 `Line::parse` 就去掉了这种值，自己写不出来。
- 冻结副本里没有这种数据，现实里没见过。28 版是今天（35b9fa3）才有的开发版。
- 一份 28 版索引要带着这种值，得先从这样的持久库补回过一次。下一次 `SCHEMA_VERSION` 提升时（agy-p3-price 改价格就要提升，见文末接口）会整库重建，补回经过上限，这种值就消失了。
- 为一种实际上不存在的数据，让所有开发中的索引再整库重建一次，不划算。

### 验证

- 覆盖改动的测试（`$E/r2/covering-tests.log`）全部通过：`agy_usage` 26 个、`agy_favorites` 16 个、`agy_sessions` 29 个、`agy_conversation` 16 个、`agy_search` 13 个、lib agy 28 个。
- `agy-base/compare.sh` 一遍（`$E/r2/compare-105226.log`）：a、b 两轮各 378 个文件，0 差异，退出码 0。release `asm` 是 r2 的代码。
- `make test`：在最终代码上跑一次，退出码 0。36 组全部 ok，共 1251 个用例，比 r1 多的 3 个就是 r2 新增的测试（`$E/r2/make-test.log`）。

### 交给协调者（r2）

- 持久库自己不过滤：27 版写进去的超大值仍留在 `responses` 和 `usage_hourly` 里，Usage 视图读持久库（agy-p3-app）时会照原值显示。只有开发版的数据才会这样，没有处理。要清的话，在持久库加一次迁移。

### 临时文件（r2）

`$E/r2/` 只留文字：
- `mutants.py`、`mutants.log`；
- `red.log`、`green.log`、`covering-tests.log`；
- `compare-105226.log`；
- `make-test.log`。

`compare-105226/` 的命令输出目录（含索引副本）已按字面路径删掉。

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
- token 字段超过 `1 << 40` 的，和缺这个字段一样记为 0（r1），`AgyCall` 里分不出这两种情况。

**agy-p3-app**
- 会话表：删掉 app `model.rs` 里 `SessionRow::from_summary` 的 `usage_free` 分支和 `without_usage`，并改测试 `an_agy_row_shows_missing_usage_as_dashes_and_its_own_metadata`。
- 合计：`table.rs::recompute` 现在把 agy 行一律标成不完整。改成 Codex 那样：`usage_owner` 是另一行、而且那一行也显示着时，跳过这一行，否则子会话会重复计算。互指的环里两行都显示自己加对方（决定 25）。
- Usage 视图：`Db::agy_ledger_usage(Option<&[SessionId]>) -> Option<Vec<SessionUsage>>` 是 Claude 格式，id 为行键 `agy:<owner>`。只传非 agy 的 id 时返回空；显式列出的 owner 没有用量时给一条空记录。可以在 store 线程里和 Claude 的 `ledger_usage` 一起发出，在 `UsageData` 里合并。价格到位前这些调用都算 unpriced。
- 扫描报告：`AgyScanReport::usage`（`AgyUsageScan { calls, restored, regrouped, refreshed }`），以及 `originals_read`、`originals_appended`。`changed()` 也把用量重算算作变化。

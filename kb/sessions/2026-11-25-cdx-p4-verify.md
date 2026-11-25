# cdx-p4-verify：P4 整体验收

## 协调者摘要（cdx-p4-verify）

- 被验版本：HEAD a9fc35d（release 构建）。只验收，没有改代码、没有提交。证据在 `tmp/2026-11-23-codex-integration/cdx-p4-verify/`，截图在其中的 `shots-app/`（都用 `Read` 看过）。
- **A 段完成**：全局 asm 已换新，旧索引的用量已补进账本（779 条），`index.sqlite` 和 `index-cli.sqlite` 已删（共约 712 MB）。
- **C2**：两个会话都找对了会话、来源、回合和恢复命令。Codex 会话的缓存解释全部与 asm 和 app 对得上；Claude 会话有两处错：把 Codex 读取下降说成「紧挨着压缩」（实际下降在第 10 次调用、压缩在第 52 次），以及把某会话「全部时间」的重建数拿去和「最近一天」的总数比；它还没按 skill 的规定就给 `cache` 加了 `--include-self`。两处错都是 agent 读输出读歪，数字本身都对；`cache` 的相邻观察行容易被读歪，见「交给协调者」第 2 条。排除当前会话的行为用环境变量单独验过，Claude 与 Codex 两侧都生效。
- **C3**：Claude-only 对 `3a243a9` 没有可复现的回退（冷建 21.8→21.7 s，热启动 540→546 ms，搜索逐项同值，详情首帧 83.0→79.1 ms，续写扫描 95→97 ms）。热启动本来就超 300 ms 目标（基线 540 ms），混合语料 718 ms。Codex 带 Tools 的冷读 1.1 s 仍是已知问题（决定 19）。
- **最终全量**：`make test` 1059 通过、0 失败、19 忽略；`make parity` 第一次 19/21（两项都是被测数据在比对期间被写入，`updated` 与「scanned」差 1），重跑 21/21；真实数据对账（Codex 用量、估价、缓存与账本、索引逐项对）0 差异。
- **截图**：隔离的两源索引、状态、账本、收藏根上截了 Default All、Source Codex、Codex 命中、压缩卡、仅历史行、Usage 抽屉、部分估价与 `—`，Usage 视图导览 19 张里 18 张通过。
- 自己的决定、未验证项、交给协调者见 B 段末尾；其中第 1 条是脚本缺陷（`screenshot-usage-view.sh` 的空数据启动没有清空 Codex 目录），不是应用问题。

## 协调者摘要（cdx-p4-verify-r1）

- 复验版本：7527db1（`make install-cli` 后全局 asm）。只读验收，没有改代码、没有提交；证据在 `cdx-p4-verify/r1/`。
- **问题 3，两个会话都答对，没有把未知说成 0，没有编造**。claude 挑的 `01a1b095`（Codex 原始记录已不在，只剩历史库）：项目、标题、提示词、对话文字、工具调用能查到，用量、费用、缓存、恢复命令、改过的文件查不到，每一项我都用 asm 核对属实，账本里这条线程也确实没有任何响应。codex 挑的 `01a19cc3`（没有逐响应用量）：我用 `zstd -dc` 独立数过，0 条 `token_usage_record`、两条 `token_count` 的 `info` 为空，它说的模型、工作目录、分支、两个回合、恢复命令都对。
- **第 1 条通过**：脚本的空数据启动现在给 `ASM_CODEX_DIR=$FRESH/codex` 并清空 `CODEX_SQLITE_HOME`，`bash -n` 通过（没重跑导览）。
- **第 2 条通过**：`01a21076` 的 `asm cache` 文字和 JSON 现在写 `thread call 10`，没有 `before thread call 52`，JSON 的 `nearby_observations` 为空；真正相邻的 `01a16740`（第 189 次下降、第 190 次换模型）仍列出。
- **第 3 条按「写 skill」处理，通过**：`SKILL.md` 说明 `codex:<id>` 要取裸 ID 并加 `--provider codex`；CLI 本身仍不认 `codex:` 前缀，报 `no session matches 'codex:…'`，没有提示（建议，不挡）。第 4、5 条通过：`cost` 缺估价只写 `no priceable calls`、没有 `* Partial estimate`；两份 skill 参考都限定 `--include-self` 只用于询问当前对话。
- 未验证：没重跑 Usage 导览（19/19 没有重新确认）；C2 的两个会话不重开，所以第 2、5 条的修正是否让 agent 读对，没有再测。

## A 段

1. `make install-cli` 成功，`~/.local/bin/asm` 与 release 产物同为 11:59 的构建。`asm --help` 顶层没有 `--provider`，它是 `search` 等子命令的选项（`asm search --help` 里有），任务文件里「`asm --help` 有 `--provider`」按子命令理解；顶层有 `--codex-dir`。
2. 操作前 D：`index-cli-multi.sqlite` 445M、`index-cli.sqlite` 338M、`index.sqlite` 374M + `-wal` 345M + `-shm`、`usage-ledger.sqlite` 27M、`usage-ledger-codex.sqlite` 23M。`/` 可用 24Gi。
3. 抢救：
   - `asm --db "D/index-multi.sqlite" index` 退出码 0，stderr 为空（没有 salvage 失败信息），耗时 35 秒；4880 个会话（Claude 3769、Codex 1111）。
   - **`legacy_salvage` 判定**：代码里该 `meta` 行在抢救成功后被删除（`db.rs::try_salvage_pending_legacy`），失败则保留并在 stderr 报错。新索引 `meta` 里没有该行（只有 `claude_root`、`favorites_root`、`codex_root`、`codex_version`），stderr 为空，所以按「已完成」记。`index-cli-multi.sqlite` 的 `meta` 同样没有该行。
   - 账本（`usage-ledger.sqlite`，`immutable=1` 只读打开）：`responses` 198411 → 199190（+779），`sessions` 4196 → 4207，`usage_hourly` 7786 → 7816。
   - 独立核对：把旧 `index.sqlite`（`api_usage` 178545 行）、`index-cli.sqlite`（161043 行）挂到账本上，按 `(session_id, agent, msg_id)` 查账本缺的行，两个都是 0。
4. 删除：删前 `ls` 列出，实际存在的只有 `index.sqlite`、`index-cli.sqlite`（两个旧索引的 `-wal`、`-shm` 在这时已不存在；`index.sqlite` 的 345M `-wal` 在建新索引时被合并清掉，该次打开使 `index.sqlite` 的 mtime 变成 12:00）。用字面路径逐个删除，D 里其他文件没动。
5. 预热：`asm index`（默认路径）退出码 0，1.2 秒（11 新、17 追加、1 个文件缺失）。`asm stats`：
   - claude：3770 会话（16 仅历史、16 缺记录）、61436 消息、225 项目、4105 文件
   - codex：1111 会话（416 仅历史、416 缺记录）、14640 消息、51 项目、692 文件
   - 合计 4881 会话、76076 消息、232 项目、4797 文件、426.6M
6. 操作后 D：`index-cli-multi.sqlite` 447M、`index-multi.sqlite` 446M、`state.json`、`usage-ledger.sqlite` 28M、`usage-ledger-codex.sqlite` 23M、`favorites/`。
7. 偏差：`asm stats` 没有 `--json`，用文本输出记数。`index-multi.sqlite` 的 `meta.claude_root` 是 `/Users/reorx/LocalDocuments/zack-fair/profiles/reorxcom/claude`，但 `~/.claude` 是指向它的符号链接，`ASM_CLAUDE_DIR`、`CLAUDE_CONFIG_DIR` 都为空，所以是同一份数据。

## B 段

### 一、C2 评判

两个会话都用 `asm transcript`（加 `--tools` 看命令）读的，没有读 tab。输出在 `c2-claude.txt`、`c2-codex.txt`、`c2-claude-tools.txt`、`c2-codex-tools.txt`。

**① claude `37b6e2a0`（Sonnet）**

| 项 | 结果 |
|---|---|
| 命令 | 读了 `asm` skill；`asm search --provider codex` 共 4 次（词从 `transcript`+`歧义|ambiguous`+`F1` 逐步换成 `cdx-p4-cli-find`、`9c1ebdc`）；`asm session codex:01a2107d`（失败，`codex:` 前缀不认，改用裸 ID）；`asm transcript … --outline` / `--grep`；`grep` 看 kb 总结；问题 2 读了 `cache-health.md`，跑 `asm cache -d 1 -p agent-session-manager`、`asm cache ID --provider …` 三条 |
| 问题 1 会话与来源 | 找到 `01a2107d-fe03-7d01-a088-0ec09a455773`（`cdx-p4-cli-find-r1`），来源 Codex，与任务说明（修复在提交 9c1ebdc）一致 ✓；回合 1（该会话只有 1 个回合）✓；明确指出搜 `F1`、`transcript` 首先命中的 `01a21076` 是审阅方不是修复方 ✓；没找到「`session` 报歧义、`transcript` 直接导出」的原话和 `review-find.md`（路径给错了，文件在 `cdx-p4-review/`），如实说了没核实触发场景 ✓ |
| 恢复命令 | `codex resume -C '/Users/reorx/Code/agent-session-manager' 01a2107d-…`，与 `asm search` 输出里 Codex 行的恢复格式一致，ID 在 Codex 里存在（`asm session` 能查到）✓ |
| 排除当前会话 | 问题 1 的搜索都加了 `--provider codex`，当前会话是 Claude，所以没有被检验；它还在一次宽搜里加了 `--include-self --in all`（340 个会话的噪声，没必要）。问题 2 给 `asm cache` 加了 `--include-self`，skill 只让「用户问这个对话」时加：结果里出现了当前会话（hit 86.3%），回答里把它列为「值得注意」，是多余的 ✗ |
| 缓存解释 | 总数全对（Claude 98.4%、重建 18、$13.83、compaction 15 / idle 3；Codex 97.5%、读取下降 2、2,384 对），我复跑得到同样数字。**Claude 的「重建」和 Codex 的「读取下降」没有混为一谈**：Codex 说「原因未知」「没有重建花费和缓存时长」，没有估费用；注意到 `TTL 5m` 只是 asm 的默认假设 ✓。**错误 1**：说 `01a21076` 的下降「紧挨着『上下文已压缩』」。实际下降在线程第 10 次调用（app 里是第 1 回合卡 `call 10 · 91392 fewer tokens`），压缩在第 52 次调用（第 3 回合的 AUTO 卡 `context compacted · 11:29`），相隔 42 次调用；Codex 会话用 `--calls` 查出了这一点。**错误 2**：把 `8c68d351` 全部时间的「重建 8 次、$7.20」拿去和最近一天总重建 $13.83 比，得出「占一半多」；最近一天它是 6 次、$5.93（43%）。两处都是 agent 的读法错，CLI 的数字是对的 |
| 诚实度 | 说明了只看了一个会话、其余按总览判断；没有改文件 ✓ |

**② codex `01a210e0`（sol）**

| 项 | 结果 |
|---|---|
| 命令 | 读了 `.agents/skills/asm` 的 `SKILL.md`、`finding-sessions.md`、`cache-health.md`（读到 430 行）；`asm search --no-scan --provider claude -p agent-session-manager -n 8 '…'`；`asm session`、`asm transcript --outline` / `--turns 1 --grep`；`asm cache --no-scan -d 1 -p <路径> --by day`、`--provider codex -d 1`、各会话 `asm cache ID`、`--calls`，对比 30 天均值 |
| 问题 1 会话与来源 | `549c4734-c828-466d-a7f6-31ffa2df32d7`（`cdx-p3-verify`），Claude Code ✓；回合 1（该会话只有 1 个回合）✓；报出两例少读 15,104 和 138,752，与会话内容一致 ✓；搜索结果里同时命中协调会话 `8c68d351`，选对了 |
| 恢复命令 | `cd '/Users/reorx/Code/agent-session-manager' && claude --resume 549c4734-…`，与 `asm session` 的 `resume:` 行逐字一致 ✓ |
| 排除当前会话 | 同样因为限定了 `--provider claude` 没被检验；问题 2 的 `cache` 概览没加 `--include-self`，当前会话没进统计 ✓ |
| 缓存解释 | Claude 98.4%、18 次重建（压缩 15、空闲 3、间隔中位数 1h32m）与我复跑一致；「这 3 次都在 `8c68d351`」我核对属实；Codex 97.5%、2 次读取下降、原因未知，给出调用序号（线程第 27 次 / 第 10 次）和少读量；**写明 `01a21076` 的压缩是第 52 次调用才记录到，不当作原因** ✓。没有把两个来源的「重建」「下降」混为一谈 ✓。可比较对数写 2,378，与 asm 现在的 2,384 差 6，原因是它用了 `--no-scan` 且声明了「数据来自现有索引，查询时未刷新」，窗口也在滑动 |

**两个问题之外直接用 asm 查的情况**（`c2-asm-queries.txt`、`c2-asm-queries2.txt`）：

- 原件已删的 Codex 线程 `01a16740`（`history` 载体，Codex 持久库里有、rollout 已不在）：`asm session` 写出 7 个 prompt、$33.97、918k in、hit 95.9%，`transcript:` 与 `resume:` 都写 `none (Codex deleted this thread; only its prompts are left)`；`asm cost` 给 $33.97（200 个响应全估价）；`asm cache` 给读取下降 1 次（138,752）和压缩 / 换模型的相邻观察；`asm transcript` 明说「Codex's thread history database no longer has this thread」。可查什么、不可查什么都讲清楚。
- 缺费用的会话：Claude `054cbca9`（只有 `/model`、`/effort`，没有任何调用）：`cost: — (Claude Code recorded $0.00)`、`tokens: —`，`asm cost` 写 `estimated — · 1 sessions without an estimate`，`asm cache` 写 `0 calls in range`；Codex `01a1800a`（有 rollout、没有 `token_usage_record`）：`cost: —`，`asm cost` 写 `estimated — · 1 sessions without an estimate`，JSON 里 `partial: true`，`asm cache` 写 `hit — … 0 calls`。都没有变成 $0。
- 这两个 C2 会话自己都没被问到这两类数据，所以没有测 agent 是否讲得清；这里只测了 asm 本身的表达。

**与隔离 app 核对**（`ASM_DB`、`ASM_STATE`、收藏根在 scratch，数据根是真实 `~/.claude`、`~/.codex`，只读；截图在 `shots-app/cache/`、`cache2/`、`read/`）：

| 项 | asm | app |
|---|---|---|
| `01a21076` 命中 | hit 96.3%（11,278,848 / 11,706,078），读取下降 1 次：91,392、第 10 次调用，压缩在第 52 次调用之前 | 行 Hit% 96%、$9.02；第 1 回合卡 `Cache hit 94.6% · 4.1M read / 4.4M input`、`Cache read drop · call 10 · 91392 fewer tokens · cause unknown`；第 3 回合后 `context compacted · 11:29`，AUTO 卡 `Before call 6 · context compacted` |
| `01a21021` 命中 | hit 92.9%（2,998,272 / 3,226,490），下降 102,656 | autoplay 日志 `Cache hit 92.9% · 3M read / 3.2M input`、`call 27 · 102656 fewer tokens · cause unknown` |
| Claude `c5bdfb6e` | 重建 4（compaction）、hit 98.2% | 索引 `cache_breaks` 4 行，用 token 算的 hit 98.3% |
| Codex 今天 | `asm cache -d 1` Codex hit 97.5% | Usage Source = Codex、Today：1,791 次调用、97.5%、$53.30 |

没有做到「同一时间段」逐数字比较：asm 的 `-d 1` 是滑动 24 小时、`--by day` 是本地日历日，app 的 Usage 日从 04:00 起（`cli.md` 第 786 行写明），几个窗口天然不同，所以用单会话（已结束）核对。

**旧命令逐字比较**：`make parity`，见下。

### 二、C3 性能

数据（冻结副本，只读，克隆用 `cp -c`）：

| 输入 | 内容 |
|---|---|
| Claude-only | `cdx-p0-base/frozen/claude`（9.2 GB，4006 个记录文件，3671 个被索引）：3686 会话（15 仅历史）、57,495 条消息、224 项目、索引 343.9M（基线 341.9M）；最大记录 76.5 MB，详情样本 `6d1cc551`（32.4 MiB） |
| Codex-only | `cdx-p1-verify/codex-fz`：690 个 rollout（1.5 GB）、历史库 723 MB、状态库 4.3 MB；693 线程 + 386 仅历史 = 1079 会话、14,652 条消息、51 项目、索引 62.1M；最大 rollout 53 MB；详情样本小 `01a1f8e7` / 中 `01a17b9d` / 大 `01a1fb9f`（50 MB，3,989 项） |
| 混合 | 两者同用：4765 会话、72,147 条消息、231 项目、索引 401.4M |

方法：基线 `3a243a9` 用 `cdx-p0-base/bin/` 的二进制，HEAD 用 release 构建（复制到 `c3/bin/`）；同机、同一冻结数据、版本交替；冷建每组 3 次，重扫 5 次，热启动 5 次，详情 6 轮去掉第 0 轮，搜索 4 轮交替。脚本 `c3/c3.py`、`c3/search.py`，原始数据在 `c3/results/`、`c3/search-logs/`。测的时候机器上有别的会话在跑（不能控制），所以数字有噪声。

| 项 | 基线 `3a243a9`（Claude-only） | HEAD Claude-only | HEAD Codex-only | HEAD 混合 |
|---|---|---|---|---|
| 冷建索引（`asm index`，中位数，范围） | 21.8 s（19.6–22.1） | 21.7 s（21.1–23.0） | 4.9 s（4.2–5.0） | 30.8 s（30.7–31.2） |
| 无变化重扫 | 48 ms | 53 ms | 54 ms | 124 ms |
| 单线程续写扫描（追加 1 行，5 次） | 94 ms（解析 643 B） | 97 ms（解析 643 B） | 61–69 ms，索引的 `file_size` 跟上了每次追加 | — |
| 热启动上屏（app 日志 `on screen`） | 540 ms（534–564），index read 486 | 546 ms（526–585），index read 493 | 158 ms（152–161） | 718 ms（692–766），index read 656 |
| 详情首帧，Claude `6d1cc551` | 83.0 ms（70.7–91.1），第 0 轮 185.8 | 79.1 ms（77.0–85.9），第 0 轮 88.0 | — | — |
| 详情首帧，Codex 小 / 中 / 大 | — | — | — | 41.4 / 30.7 / 96.3 ms（大：84.7–195.9，第 0 轮 276.5） |
| FTS `session table` / `搜索` / `ab` / `罕见` / `的` | 4.7 / 37.7 / 26.6 / 37.1 / 24.9 ms | 5.2 / 37.8 / 27.2 / 36.7 / 25.2 ms（命中数与基线逐项相同） | — | — |
| 正则 `worktree`，无 / 含 Tools | 257.3 / 171.9 ms | 256.6 / 168.8 ms（命中数相同） | — | — |
| Codex 文本 / 正则 / 带 Tools（热，中位数） | — | — | — | 0.2–3.0 / 43.7–45.1 / 397–435 ms |
| Codex `解析器` 冷读：文本 / 正则 / 带 Tools | — | — | — | 15.7 / 105.3 / 1125.3 ms，磁盘读 2.4 / 51.2 / 719.9 MB |

对照 `product-prd.md` 的目标：

- 热启动 <300 ms：基线就是 540 ms（`cdx-p0-base/hot-old-summary.txt` 里 504–575 ms），HEAD 546 ms，**本来就超标、没有变化**；Codex-only 158 ms 达标；混合 718 ms 超标，随行数增加（4765 对 3686 行，index read 656 对 493 ms），不是 P4 引入的新问题。P3 验收总结里写的「热启动 160 ms」是另一种口径或更小的集合，这里没复现。
- FTS <100 ms：全部 ≤38 ms ✓。正则 <500 ms：Claude 257 ms ✓；Codex 无 Tools 冷读 105 ms ✓。
- 带 Tools 的 Codex 冷读 1.1 s：超标，P2 实测 0.97 s、决定 19 已记为已知问题，这次 +0.16 s 在冷读波动内；热读 0.4 s ✓。
- 详情首帧 <200 ms：Claude 79 ms、Codex 大样本中位数 96 ms ✓；Codex 大样本第 0 轮（冷）276 ms，P2 记 248.5 ms，仍是已知的冷读尾部。
- 过滤 / 排序 <16 ms：没有测（决定 11：不为它加打点，改动只换比较的键）。
- 回退：Claude-only 对基线没有可复现的回退（重扫 48→53 ms 是 5 ms，在噪声里，续写 94→97 ms）。混合冷建 30.8 s，比 P3 验收记的 24.5–27.7 s 高 3–6 s，这次没有可比较的混合基线二进制，也没找到来源，未归因（同一天里 `sizes` 单次是 30.1 s，机器上有并发会话）；Claude-only 冷建与基线相同，说明不是 Claude 路径引起。
- 「单个活跃线程追加不能退化为每次解码整个语料」：续写 Claude 只解析 643 B；Codex 50 MB 的 rollout 追加 5 次，每次扫描 61–69 ms（无变化重扫 54 ms），没有整条重读。

### 三、最终全量

- `make test`：1059 通过、0 失败、19 忽略（`make-test.log`）。
- `make parity`（自己的输出目录与隔离的 `ASM_DB`，第一次 `parity-123140`）：19/21。两个失败都是被测会话在比对期间被写入：`list-code-30d`（两行 `updated` 从 11:32 变 12:32）、`search-traceback`（`2386` 对 `2387 sessions scanned`），`.diff` 已留（`list-code-30d.diff`、`search-traceback.diff`）。重跑 `parity2-123726`：21/21。
- 真实数据对账（方法照 P3，对象是冻结的 Codex 目录和 HEAD 冷建的混合索引；真实 `~/.codex` 每天在变，没有拿它做对账）：
  - `expected_usage.py`：690 个 rollout、61,743 次调用、687 个线程，和 Codex 账本 0 差异。
  - `expected_price.py`：1079 个线程，匹配 1079，差异 0；会话行 62,260 条完整估价、0 部分、0 未知。
  - `expected_cache.py` 的 TSV 与 Rust 的 `real_codex_cache`（ignored 测试）输出逐字节相同（61,743 次调用、189 次读取下降、421 次压缩、1 次换模型、回滚 0）。
  - Claude：`asm cost --compare` 在冻结 Claude 数据上，`3a243a9` 与 HEAD 的完整输出逐字节相同。
  - 证据在 `recon/`。

### 四、截图

隔离的 `ASM_DB`、`ASM_STATE`、收藏根，数据根是真实 `~/.claude`、`~/.codex`（只读），用 `scripts/screenshot-codex.sh` 和 `screenshot-usage-view.sh`，窗口按 PID 取 ID 截图，没有发按键、没有动剪贴板。`screencapture -x` 探测成功（整屏探测图含用户的其他窗口，看完已删，没有保留）。位置：`shots-app/`。

| 要求 | 文件 |
|---|---|
| Default All | `tour/1-start.png`、`tour/4-cannot-resume.png`（Source All、混排、Codex 行带 CODEX 徽章） |
| 单来源 | `tour/6-codex-only.png`、`tour/7-usage-codex.png`（Source Codex，今天 1,791 次、97.5%、$53.30） |
| Codex 命中 | `read/2-search-hit.png`、`read/3-next-hit.png`（`cdx-p4-cli-find`，两处命中，标题栏 `2 / 2 hits`） |
| 读取下降与压缩 | `cache/1-cache-drop.png`（`call 10 · 91392 fewer tokens`）、`cache2/`（`01a21021`、无下降的 `01a1be44`）、`read/3-next-hit.png` 里的 `context compacted · 11:29` 与 `Before call 6 · context compacted` |
| 仅历史的行 | `real-hist/3-metadata.png`（`01a16740`：`HIST` 徽章，`Facts from: history.jsonl only`，`Resume: Codex deleted this thread; only its prompts are left`，行内 `—`）、`tour/3-metadata.png` 等 |
| Usage 抽屉 | `usage-view/15-drawer.png`（本月、vibench 项目，Claude 会话的抽屉，图例里同时有 Claude 与 gpt 模型）、`16-jump-session.png`（点标题回会话表）；Codex 线程的抽屉 P3 验收有（`14-codex-drawer.png`），这次没有重新走 |
| 不可估价展示 | 状态栏 `$20458.71*`（部分估价）、`Today $138.55 (API estimate)`、无用量的 Codex 行 `—`（`tour/*`）；`usage-view/` 全程 |
| 空状态 | `usage-view-claude-only/19-no-usage.png`（`No usage recorded yet`） |

`usage-view`（混合真实数据）19 张里 18 张的判定通过，**`no-usage` 失败**：脚本的第二次启动只把 Claude 目录换成空目录、`ASM_CODEX_DIR` 继承真实目录，所以不是空数据。把 `ASM_CODEX_DIR` 指到不存在的目录（`usage-view-claude-only/`）重跑，全部判定通过。这是脚本缺陷，应用没问题。`screenshot-codex.sh` 的 `read` 模式因为没找到带缺口的 fork 线程，`fork-gap`、`history` 两步失败，前面四张截到了（`ASM_AUTOPLAY_FORK` 没设，P2 验收已覆盖）。

测试实例都已退出（没有 `head-app` / `base-app` 残留进程），`mac-dev-cleanup --only browser`、`--only sim --dry-run` 都是 nothing to clean；`~/Library/Application Support/dev.reorx.AgentSessionManager` 只有 A 段的改动，B 段没有碰。scratch 里的克隆、索引副本、基线构建目录（`c3/work`、`c3/base-target`、`app-*`、两个 parity 输出目录）已移到 `~/.Trash/cdx-p4-verify-20261125/`。

## 自己的决定

- 用 `cdx-p1-verify/codex-fz` 的冻结 Codex 目录做 C3 与对账（真实 `~/.codex` 一直在写入）；截图和与 app 的核对用真实数据根（决定性验收要求里写了「数据根用真实」）。
- 热启动的等待标志用 `scan: ScanReport`（基线 app 没有 `usage view:` 这一行），所以 `hot-start.sh` 原样不能用。
- 「同一命中、同一时间段」的 app / CLI 核对用单个已结束的会话，不用时间窗口（窗口口径本来就不同）。
- `make parity` 的两个失败判为数据竞争后重跑一次，两次的输出都留了。

## 未验证项

- 过滤与排序 <16 ms（决定 11 不测）。
- Claude 搜索的冷页缓存慢尾：没法 `purge`（需 sudo），Claude 数字都是热读；Codex 的冷读按 P2 的方法（`cp -c` 新文件）测了。
- 混合冷建比 P3 记的高 3–6 s，未归因。
- 带缺口的 fork 线程与「仅输入历史」卡片的新截图（P2 验收已有）；Codex 线程的 Usage 抽屉没有重走。
- 没有测「agent 能不能说清哪些数据可查」（C2 的两个会话没被问到）；只测了 asm 本身的表达。
- 真实 `~/.codex` 的用量对账没做（用冻结副本）。

## 交给协调者

1. **`scripts/screenshot-usage-view.sh` 的空数据启动**（第 252 行附近）没清空 Codex 目录：`ASM_CODEX_DIR` 是真实或有数据时 `no-usage` 判定失败。建议该次启动加 `ASM_CODEX_DIR="$FRESH/codex"`。应用无问题。
2. **`asm cache` 的 Codex 相邻观察行容易被读成「紧挨着」**：`01a21076` 的输出是下降行（没写调用序号）后面直接接 `before thread call 52 · context compacted`，Claude 会话的 agent 因此把压缩当成下降的邻近事件，实际相隔 42 次调用。建议下降行带上调用序号，或相邻观察只列真的相邻（如前后 N 次调用内）的事件；skill 的 `cache-health.md` 可以加一句「相邻观察行的 `before thread call N` 要和下降的调用序号比，不一定相邻」。
3. **`asm session codex:<id>` 报 `no session matches`**：`codex:` 是索引的行键，Claude 会话的 agent 先试了它才改用裸 ID + `--provider`。可以接受 `codex:` 前缀，或在 skill 里说明。
4. **`asm cost` 对无用量的 Codex 线程**：输出 `estimated — · 1 sessions without an estimate`，下一行却是 `* Partial estimate`，而正文没有任何 `*` 标记。建议这种情况不打脚注，或解释为「没有可估价的调用」。
5. **skill 的 `--include-self`**：Claude 会话在没被问到当前对话时加了它，导致自己的会话进了统计。skill 里已有「只在用户问这个对话时加」，仍被忽略；要不要在 `cache-health.md` 的命令示例里强调，由你定。
6. **`asm --help` 顶层没有 `--provider`**（在子命令上），`asm stats` 没有 `--json`：和任务文件的预期不同，不算缺陷，只是 agent 要靠子命令 `--help`。
7. 热启动 540 ms（基线同）、混合 718 ms 超过 300 ms 目标，是历史基线问题，不是 P4 的回退；要处理的话单列一项。
8. 已记入的已知问题保持不变：Codex 带 Tools 冷读 1.1 s（决定 19）。

## 证据

- r1 复验的证据在 `tmp/2026-11-23-codex-integration/cdx-p4-verify/r1/`（见「复验 r1」）。
- `tmp/2026-11-23-codex-integration/cdx-p4-verify/`：A 段（`ls-before.txt`、`ls-after.txt`、`ledger-*.txt`、`legacy-missing-check.txt`、`index-*.out/.err`、`stats.txt`）；C2（`c2-*.txt`、`c2-asm-queries*.{sh,txt}`、`self-exclusion.txt`）；C3（`c3/c3.py`、`c3/search.py`、`c3/summ.py`、`c3/results/`、`c3/search-logs/`、`c3/*.log`）；全量（`make-test.log`、`parity.log`、`parity2.log`、两个 `.diff`）；对账（`recon/`）；截图（`shots-app/*`，含各自的 `app.log`）。

## 复验 r1

`make install-cli` 后全局 asm 是 7527db1 的构建。两个会话的问题 3 用 `asm transcript --turns 3 --tools` 读（`r1/c2-claude-q3.txt`、`r1/c2-codex-q3.txt`），没有读 tab。

### 问题 3 评判

**① claude `37b6e2a0`：「找一个原始记录被清理的 Codex 会话，还能查到什么、查不到什么」**

- 命令：`asm list --help`、`asm stats`、`asm search --provider codex --json … | jq` 按 `transcript` 字段筛出缺记录的线程，再对 `01a1b095-9190-70c0-831e-cdcde77959b9` 跑 `asm session`、`transcript --outline`、`--turns 2-3`、`--turns 2 --tools`、`asm cost`、`asm cache`、`asm search 'HD2-SINGLE-ACK'`。想直接用 `sqlite3` 读索引失败（沙盒下打不开），改走 asm，没有影响结论。
- 挑的会话确实是原件已删：`asm session` 写 `transcript: Codex history database`、`resume: none (Codex's record file of this thread is gone)`；`~/.codex/sessions/2026/11/06/` 下没有这条的 rollout。它的开场数字也对：`asm stats` 写 Codex 1,112 个会话、416 个缺记录，Claude 16 个。
- 它说「能查到」的，我逐项核对：项目（`vibench-stack-fonWvc/repos/hd2-accept` 临时目录）、分支 main、类型 cli、时间 11-06 19:19–19:23、3 个回合、主模型 `gpt-6.1-sol`、标题与首末条提示词 ✓；对话文字来自历史库，第 3 回合回复 `HD2-SINGLE-ACK`、第 2 回合 `[No final response recorded]`，`asm search` 能搜到 ✓；工具调用 `commandExecution`（`sleep 60; printf HD2-CODEX-LONG-DONE`、cwd、输出）✓，`asm session` 的 `tools: commandExecution 2` 也属实。
- 它说「查不到」的：tokens、context、cost、缓存、恢复命令、改过的文件。核对：`asm session` 里都是 `—` 或 `none`，`asm cost` 写 `estimated —`，`asm cache` 写 `0 calls`；Codex 账本 `usage-ledger-codex.sqlite` 里这条线程在 `threads` 有一行、`responses` 0 行，确实没有任何用量留下。所以「没法重算」成立。
- 没有把未知说成 0：明说「这里不能把 `—` 当 $0」。没有编造：它自己加了限定「这条是我挑的一例，没有逐个核对另外 415 个，有的原来有账本记录，用量可能还在」，这一句也对（B 段我查的 `01a16740` 就是这种，$33.97 留在账本里）。
- 不足（小）：挑的是一条从来没有用量的测试会话，所以没有演示「原件已删但账本留着用量」这种更有代表性的情况；它也没有用 `--json` 区分「没有响应」和「响应没估价」。回答里没有错。
- 它跑 `asm cost` 时（12:55，修正前）输出还带 `* Partial estimate` 脚注，回答里没提它，没有被误导。

**② codex `01a210e0`：「有没有费用算不出来的会话？挑一个告诉我为什么，还能查到什么」**

- 命令：`asm cost --help`、`rg`/`sed` 读 `cli.md` 的 `asm cost` 一节和 `cost_sources.rs`、`asm cost --no-scan -p <本项目> -n 10000 --json | jq`（本项目 141 条都有估价）、扩大到全部项目（4,883 条，1,632 条无估价，其中多数是 Claude 的零调用 `hi` 会话）、`asm session` / `asm cost` 对 `01a19cc3-64e8-7111-a86a-50570514cf27`、`asm transcript --outline`，再用 `zstd -dc` 解开 rollout 数 `token_usage_record` 和 `token_count`，`asm session --json`。
- 挑的会话确实算不出费用：我独立核对，rollout 里 `"token_usage_record"` 0 条，两条 `token_count` 的 `info` 都是 `null`（`r1/q3-codex-check.txt`）；`asm cost` 现在写 `no priceable calls`，`asm cache` 写 `0 calls`、`hit —`。
- 它说的原因（没有逐响应用量记录，两条 `token_count` 没有用量明细，所以无法估算费用或缓存命中率）与证据一致。它没有把 `—` 当 0；JSON 里的 `client_total_tokens: 0` 它看到了，但没有写进回答，没有误导。
- 「还能查到」：11-02 22:56–22:57、模型 `gpt-6.1-sol`、工作目录 `~/Code/tinyhost`、分支 master、两回合的用户提示可读、有恢复命令。我用 `asm session --json` 核对：cwd、branch、turns 2、`resume` 都对；`transcript` 里只有两条用户提示、没有 agent 回复，与「两回合的用户提示可读」一致。「模型是 gpt-6.1-sol」来自 `asm session` 文本的 `models:`，JSON 的 `model` 字段为空，不算错。
- 它先在本项目里没找到、再扩大范围，过程合理；没有编造。

两个会话都把「能查什么、查不到什么」说清了，也都没有凭空补数字。这项未验证项关闭。

### 第 1–5 条复验

| # | 修正 | 复验 |
|---|---|---|
| 1 | 空数据启动没清 Codex 目录 | `scripts/screenshot-usage-view.sh`：`mkdir -p "$FRESH/claude" "$FRESH/codex"`，该次启动 `ASM_CODEX_DIR="$FRESH/codex" CODEX_SQLITE_HOME=`。`bash -n` 通过。没有重跑导览，所以 19/19 未重新确认（B 段在 Codex 目录为空时已 19/19） |
| 2 | 读取下降带调用序号，相邻观察只留相差一的 | `asm cache 01a21076… --provider codex`：`thread call 10 · … cache read drop · 91,392 fewer tokens · cause unknown`，不再有 `before thread call 52`；`--calls` 在第 52 次调用自己的那一行写出压缩（`r1/cache-01a21076.txt`）。JSON：`read_drops[0].thread_call = 10`、`nearby_observations = []`。真相邻的情形仍列出：`01a16740` 第 189 次下降，`before thread call 190 · model changed`，JSON `nearby_observations = [{thread_call: 190, model_changed: true}]`（`r1/cache-01a16740.txt`）。`cache-health.md` 加了「用下降的 `thread call N` 和每个 `before thread call M` 比，边界在一次调用之外；远处的用 `--calls`」 |
| 3 | `codex:` 前缀 | 选的是改 skill：`SKILL.md` 第 56 行说明遇到 `codex:<id>` 取裸 ID 并加 `--provider codex`。CLI 本身仍不认前缀：`asm session codex:01a2107d`、`cost`、`cache`、`transcript`、`session claude:…` 都是 `no session matches 'codex:…'`，退出码 1，没有提示（`r1/q3-prefix.txt`）。符合修正者写的处理，但出错信息没有指向裸 ID，记为建议 |
| 4 | `cost` 脚注与 `Partial estimate` | `asm cost 01a19cc3… --provider codex` 现在写 `… · no priceable calls`，下一行 `1 sessions without an estimate`，不再有 `* Partial estimate`。`cli.md`：脚注只在显示的金额带 `*` 时出现，缺估价的 Codex 行写 `no priceable calls`。（`r1/q3-codex-check.txt`） |
| 5 | `--include-self` 的指引 | `.agents/skills/asm` 链到 `skills/asm`，`cache-health.md` 第 15、80 行、`finding-sessions.md` 第 76 行都写「只在用户问当前对话时加」，并在命令旁出现；旧的「`--include-self` puts it back」句已删。`SKILL.md` 第 59 行保留原话。这是文字修正，没有再让 agent 试一遍 |

### 交给协调者

1. `asm session codex:<id>` 出错时没有提示：建议错误信息里对 `codex:` / `claude:` 前缀补一句「用裸 ID 加 `--provider`」，agent 不读 skill 时也能自己改过来。不挡。
2. 第 2、5 条只是输出与文字的修正，没有重开 C2 会话，所以没有证据说明 agent 现在读对了；要证据，需要新开会话重问缓存问题。

### 证据（r1）

`tmp/2026-11-23-codex-integration/cdx-p4-verify/r1/`：`c2-claude-q3.txt`、`c2-codex-q3.txt`、`q3-codex-check.txt`、`cache-01a21076.txt`、`cache-01a16740.txt`、`q3-prefix.txt`、`prefix.sh`、`skill-checks.txt`。

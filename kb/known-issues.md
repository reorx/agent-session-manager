# Known Issues

> 当前 app 已知、待后续处理的问题：缺陷、简化实现、未验收项、待建流程。只反映最新状态——解决了就删掉条目，经过记到 `kb/sessions/`。

## 缓存提醒：失效后自动撤回还没在实机上验证过

- 记录：2026-12-09（`kb/sessions/2026-12-09-stale-notif-dev.md`，commit `a6f6f68`）
- 提醒失效（缓存过期、会话又发过请求）后撤回、启动时清理上次留下的、标题写过期时刻、点失效通知时的说明，都只有无界面测试。开发包里读已送达通知、撤回后是否真的从通知中心消失、切到 herdr 时那条 8 秒横幅，都没在实机上看过。
- 已知的限制：会话被压缩后记录里没有缓存窗口，旧提醒要到原过期时间才撤；应用没开着时撤不掉，要等下次启动清理。
- 处理方向：按 `tmp/2026-12-09-stale-cache-notifications/manual-checklist.md` 实机验收（`kb/next-up.md`）。

## 周报：周五提醒整条链路没有在实机上验证过

- 记录：2026-12-07（周报实机验收，清单 R1–R6 用户决定不做；`kb/sessions/2026-12-07-wr-accept.md`）
- 到周五 17:30 发通知、同一周只发一次、点通知打开通知里那一周、开关关掉不发，都只有无界面测试。提醒默认开，出问题时用户会收不到、重复收到或在错的时间收到。
- 处理方向：看 2026-12-11 的实际表现（`kb/next-up.md`）；有问题再按验收清单 R 组拨时钟复现（`ASM_LIVE_CLOCK_OFFSET_MS`，要开发包）。

## 周报：窗口关着时点周报失败通知，Dock 图标回来

- 记录：2026-12-07（周报实机验收 M5 不通过；`kb/sessions/2026-12-07-wr-accept.md`「M5 现象」）
- 常驻菜单栏、窗口关着时点「周报生成失败」通知，Dock 图标重新出现，窗口不出现，要再点一次 Dock 图标。周五提醒和缓存提醒的通知点击走同一段代码，可能一样，没有验证。
- 现状：之后加了缓解（点通知后窗口仍隐藏就把激活策略改回 Accessory，日志记下应用和系统两边的策略），原因没有在实机上证实，修复也没有复验。
- 处理方向：窗口关着时点一次通知，看 Dock 图标和那行日志。

## 测试：agy 收藏的一条键盘测试跑全量时偶尔失败

- 记录：2026-12-07（周报二期开发和审阅的全量测试里各失败过一次；`kb/reviews/2026-12-07-wr-p2-review.md`）
- `command_d_keeps_an_agy_favorite_readable_…` 单独跑和重跑全量都通过，与周报改动无关，原因没有查。CI 发版跑全量测试，撞上会让一次发版失败。
- 处理方向：先抓一次失败的输出。

## 扫描：Codex 的 `config.toml` 链到 iCloud Drive 时，系统权限框会卡住整次扫描

- **记录**：2026-12-01，缓存提醒第 1 期实机验收「另外发现」1（`tmp/2026-11-23-cache-expiry-reminder/p1-acceptance.md`，采样 `c-stuck-sample.txt`）。v1.1.0 起就有。
- **现象**：
  - `codex/paths.rs` 读 `<codex 根>/config.toml` 找 `sqlite_home`。本机的这个文件是链到 `~/Library/Mobile Documents/com~apple~CloudDocs/` 的软链接。
  - 一个应用身份第一次读到它时，macOS 弹出「wants to access files managed by iCloud Drive」。`asm-store` 卡在 `open()` 上，一直等到有人回答。
  - 卡住期间表格 0 行，状态停在 `indexing 0 / N files`。实测超过 13 分钟。
- **影响**：
  - 实测在开发包（新的 bundle id）上。
  - 安装版问过没有、问的时候是否同样卡住，都没有查。
  - 用户把 Codex 配置放进 iCloud 的话，首次启动就会表现为「应用不出数据」。
- **处理方向**：
  - 只有 Claude 的扫描不该等 Codex 的配置文件：读 `config.toml` 时设超时，或者把它挪出扫描的关键路径。卡住时按「没有 `sqlite_home`」走默认目录，并在状态栏提示。
  - 先在安装版上确认会不会弹框。

## 会话表：被强杀的 agy 会话一直显示运行中

- 记录：2026-11-25（agy P1 调研，`kb/sessions/2026-11-25-agy-p1-probe.md` 5.6 节；协调记录决定 13）
- agy 进程被 `kill -9` 后，它在 `conversation_summaries.db` 里的行永远停在 `CASCADE_RUN_STATUS_RUNNING`。ASM 只照这一列显示状态，所以这类会话在 Metadata 里一直是运行中。
- 处理方向：可靠的判据是 `presence/<id>.lock` 上有没有进程持有排他 flock，但 ASM 去取锁可能和正在启动的 agy 抢锁，P1 没有做。可以考虑只用 `F_GETLK` / `lsof` 这类不取锁的查询，先在隔离目录实测不会干扰 agy。

## 测试：一条 Claude 键盘测试跑全量时偶尔失败

- 记录：2026-11-25（agy P1 app 审阅 A4，`tmp/2026-11-25-agy-integration/agy-p1-review/review-app.md`）
- `keyboard_tests.rs` 的 `a_saved_directory_name_covers_both_paths_whether_their_sessions_come_together_or_apart` 在 `make test` 全量里偶发失败：7d8d2e4 上 16 遍挂 4 遍，4f15c7b 上 24 遍挂 3 遍，它测的是 Claude 目录名归并，app 改动之前的 7d8d2e4 上同样会挂，审阅判断不是 P1 app 引入的；原因没有查。 agy P2 期间（2026-11-26）又挂过 5 次，都在重新编译后的第一遍全量、机器 load 高（14–17）时，单跑和未改动的树上连跑都没复现。
- 处理方向：先抓一次失败的输出，看是等待时间不够还是和别的测试共用了状态。

## 搜索：卡尾的 API 错误文字，三种来源处理不一

- 记录：2026-11-26（agy P2 search 审阅 S1、S4，`tmp/2026-11-25-agy-integration/agy-p2-review/review-search.md`；返工 r2 缩小了 agy 的范围）
- Claude 行：回合以 API 错误结束时，错误文字能被文本和正则搜到、算一次命中，回合卡却不标。只有这一处命中的会话出现在结果里，打开后没有高亮，`n` 无处可去。
- Codex、agy 行：停在卡尾、没有被重试的 API 错误不进搜索（agy 被重试过的错误是卡内步骤，照常可搜）。冻结副本里 agy 没有这种卡。
- 处理方向：让三来源共用的 `TurnEnd::ApiError` 带命中标记，卡片能标、搜索都算；改的是 core 模型，Claude、Codex、agy 一起改。

## 详情：搜索开着时扫描不刷新已打开的 Claude 详情

- 记录：2026-11-26（agy P2 app 审阅 P1，`tmp/2026-11-25-agy-integration/agy-p2-review/review-app.md`）
- 搜索开着时，扫描让选中的 Claude 会话多了命中：行上的计数变了，详情仍是旧内容，新回合看不到，`n` 走不到新命中，要重新选中或改搜索才对齐。Codex 和 agy 会重读（agy 在 ee5d13a 修了，`toolbar.rs::on_refresh_events`）。
- 处理方向：照 agy 的做法，计数与详情的位置数不同时重读，按序号停回当前命中；Claude 记录也只追加，旧位置有效。

## 界面：Project / Model / Kind 菜单在矮窗口里伸出窗口

- 记录：2026-11-26（agy P2 app「交给协调者」第 4 条，`kb/sessions/2026-11-25-agy-p2-app.md`）
- 这几个下拉菜单用固定的 `max_h(420)`，窗口内容高度低于约 490pt 时会伸出窗口。Labels 菜单已改为按窗口高度限高。
- 处理方向：按 Labels 的做法统一限高。

## 收藏：Codex 状态库被锁或读不到时取消收藏，原件那一行会暂时消失

- 记录：2026-11-26（agy P2 fav 返工 r1「交给协调者」，`kb/sessions/2026-11-26-agy-p2-fav.md` 第六节第 7 条）
- agy 在 71a604e 修了同类问题（降级、被锁、不可达时取消收藏保留原件的行）。Codex 只处理了降级扫描，被锁和不可达时这次扫描会删掉原件那一行，下一次正常扫描才回来，不丢数据。
- 处理方向：照 agy 的 `index/agy.rs` 做法补上被锁和不可达两种情况。

## 费用：agy 的 Carbon / Argon、Gemini 3.8 Flash 调用在涨价日之前估高一倍

- 记录：2026-11-26（agy P3 价格调研须定 1，用户决定只用新价；协调记录决定 26，`kb/refs/gemini-api-pricing.md`）
- Carbon / Argon 从 2026-12-01 起、3.8 Flash 从 2027-01-01 起单价翻倍。`pricing.rs` 没有按日期选价，只登记了翻倍后的价，所以这之前的调用在会话表、Cost tab、Usage、Today 上都按两倍算。冻结副本里 28 次 3.8 Flash 调用（2026-11-18）估 $0.365，按当时的价是一半。
- 有意的简化，前提是这些调用以涨价之后的为主。处理方向：价格表支持生效日期，按每次调用的时间选价（Claude、Codex 只有一段价，结果不变）；改价要提升 `SCHEMA_VERSION`。

## 费用：Codex 数据目录整个不在时重建索引，收藏线程在收藏之后的调用不回到会话表

- 记录：2026-11-26（agy P3 ingest 审阅 I2，`tmp/2026-11-25-agy-integration/agy-p3-review/review-ingest.md`；agy 在 35b9fa3 修了同类问题）
- Codex 根不存在时（换了 `CODEX_HOME`、目录被删），`index/codex.rs` 的准备阶段直接返回 `NoRoot`，不从 Codex 持久库补回调用。这时重建索引，收藏的 Codex 线程只剩快照包里的调用，会话表上的 token 和费用偏低；持久库里的响应还在，Usage 视图不受影响。
- 处理方向：照 agy 的 `index/agy.rs::prepare`，根不在、持久库在时也走补回。

## 用量：已被 agy 清理的会话，在持久库损坏或 agy 根缺失 / 为空后重建索引时从会话表消失

- 记录：2026-11-26（agy P3 ingest「交给协调者」，`kb/sessions/2026-11-26-agy-p3-ingest.md` 第五节；P1 起就是这样）；2026-11-27 补根缺失 / 为空的情形（agy P4 usage 复核 R1，`tmp/2026-11-25-agy-integration/agy-p4-review/review-usage.md`）
- 两种情形，会话表都少了 ASM 见过、后来被 agy 清理掉的那些 History 行（项目、标题只在持久库里）：① `usage-ledger-agy.sqlite` 损坏被隔离重建，元数据补不回；② agy 根不存在或里面没有任何 agy 记录（空根按无根处理，协调记录决定 40）时整库重建索引，`NoRoot` 不打开持久库，已删除的行不恢复。已有的索引不受影响，用量照样从索引 / 持久库读，Usage 视图仍能看到。
- 处理方向：①重建持久库时从索引里的 agy 行写回已删除会话的元数据；②`NoRoot` 时也只读打开已有的持久库，恢复其中的已删除行（缺根与空根一起改）。

## 命中率：回合卡四舍五入，会话表和 Metadata 向下取整，同一会话差 0.1 个百分点

- 记录：2026-11-26（agy P3 实机验收，`kb/sessions/2026-11-26-agy-p3-verify.md`「交给协调者」第 1 条）
- agy 和 Codex 的回合卡命中率（`conversation.rs::agy_cache_stats`、`codex_cache_stats`）四舍五入，会话表和 Metadata 向下取整。单回合的 agy 会话 `0f6c4843` 卡上 84.1%，Metadata 84.0%，冻结副本里另有 3 条差 0.1。
- 处理方向：统一用一种取整，放进一个共用的格式化函数。

## 缓存失效：会话开头读到的缓存时长未知，按 5 分钟算，5–60 分钟的间隔可能被误判为空闲超时

- 记录：2026-11-18（asm P2-3 发现，`kb/sessions/2026-11-17-asm-p2-skill.md`「交给协调者」②；P2-4 验收第 6 条量了 60 天，`kb/sessions/2026-11-17-asm-p2-accept.md`）
- 会话第一次调用读到的缓存是在本会话之外写的（例如同样前缀的其他会话、resume 之前的运行），记录里看不到这一段的缓存时长，`claude/cache.rs::segment_ttl` 按 5 分钟算。如果它其实是 1 小时缓存，之后隔 5–60 分钟丢掉这段时，会被记成 `idle`（TTL 5m），真正的原因被盖住；app 的回合卡、`asm cache` 和照着 skill 给建议的 agent 都会说「空闲太久」。60 天真实数据 490 次 idle 里有 101 次落在这种只写过 1 小时缓存的会话，其中间隔在 5–60 分钟的只有 1 次（`3ab39cd0`，38.6 分钟），其余都超过 60 分钟、怎么算都是 idle。
- 处理方向（推测）：未知段沿用本会话第一次写入的缓存时长；改判定要提升 `SCHEMA_VERSION`，并在冻结的 842 条上重新对照（`kb/plans/2026-11-16-cache-break-accuracy.md`）。

## 会话表与 asm：闲置会话被 Claude Code 追加记录后，更新时间变成刚才

- 记录：2026-11-16（asm P1-4 跑 parity 时发现，`kb/sessions/2026-11-16-asm-p1-cmds.md`「交给协调者」第 4 条）；2026-11-17 P1-7 验收实证（`kb/sessions/2026-11-17-asm-p1-accept.md` F1）
- 新版 Claude Code（约 2.1.321）会往打开着但闲置的会话追加不带时间戳的 `permission-mode`、`session-owner`、`atis-latch` 记录，看上去每小时一次（推测，只看了几个会话）。`updated_at` 取记录文件的 mtime，于是这些会话在会话表的 Updated 列和按它的排序、时间过滤里，以及 `asm` 的 `updated`、`--days` / `--until`、按最近活动排序里，都像刚活动过。例：`36050a78` 最后一个回合在 11-15 11:52，`asm session` 的 updated 是 11-16 09:54。
- 处理方向：`updated_at` 改用最后一条带时间戳的记录的时间，mtime 只用来判断文件变没变。`list` 的输出会变，要和 Python 脚本一起改（`make parity`），并提升 `SCHEMA_VERSION`。

## 索引：app 打开或写索引失败后，扫描和重建请求被悄悄丢掉

- 记录：2026-11-15（asm P1-1 返工，`kb/sessions/2026-11-15-asm-p1-cli.md` R1 / R2 / R4「交给协调者」；复核 R2-4，`tmp/2026-11-14-asm-skill-cli/reviews/asmcli-p1-rv-cli-r2.md`）
- app 的 store 线程等锁 5 s，没有 `asm` 那样「拿不到锁就跳过刷新」的回退。打开索引时要重建、而另一个进程持锁超过 5 s，或者磁盘满、没有权限，store 线程报错后直接退出：状态栏有完整报错，但之后菜单里的扫描、重建都没有反应，只能重启 app。另外 `asm` 冷建索引要写 8–12 s，这期间菜单发起的扫描或重建以 busy 失败，下次扫描恢复。开发期 `asm` 默认用自己的 `index-cli.sqlite`，只有 `ASM_DB` / `--db` 指向 app 的索引时才碰得到；两个索引合并（P4）后会常见。
- 处理方向：store 线程打开失败后留在循环里，下一个请求再试；手动扫描遇到 busy 也像自动扫描一样跳过并提示。

## asm：重建索引的头几秒里启动的 `asm` 用几乎空的索引作答，不提示

- 记录：2026-11-15（复核 R3-1，`tmp/2026-11-14-asm-skill-cli/reviews/asmcli-p1-rv-cli-r3.md`；`kb/sessions/2026-11-15-asm-p1-cli.md` 返工 R4「交给协调者」第 1 条）
- 重建分两步：先 `clear_all` 清空，再单独一个扫描事务，而 `has_scanned` 只是扫描前读到的快照。`clear_all` 结束前约 2 s 内启动的 `asm` 照旧当作「扫描过」，把根目录和 history-only 行写进刚清空的索引，然后用它作答（exit 0，没有提示）；之后整个重建期间（真实数据约 17 s）别的 `asm` 也带着 busy 提示用这份残缺的索引作答。agent 会以为没有匹配。`cli.md` 说会等正在重建的索引，在这个窗口里不成立。要有人跑 `asm index --rebuild`（或共用索引时 app 重建）的同时有查询才会碰到。
- 处理方向：清空和扫描放进同一个写事务，或清空时在 `meta` 写一个重建中的标记，查询方看到就等。

## 索引：`--db` / `ASM_DB` 指错文件时，别的程序的 SQLite 库会被清空

- 记录：2026-11-15（复核 R2-3，`tmp/2026-11-14-asm-skill-cli/reviews/asmcli-p1-rv-cli-r2.md`）
- 打开索引时 schema 和本版本不一致就删掉全部表重建，不检查这是不是本应用的库。`--db` 或 `ASM_DB`（app 也读）误指到别的程序的 SQLite 文件，就会把它清空。`cli.md`「Only a file that is not an index at all … is deleted」容易让人以为别的库是安全的。
- 处理方向：建库时写 `PRAGMA application_id`，打开时 id 不符且库里有表就报错、不清空；同时改 `cli.md` 那句。

## asm：app 写账本时，`asm` 要等 5 s 才回退（索引锁只等 2 s）

- 记录：2026-11-17（asm P1-6 实测，`kb/sessions/2026-11-16-asm-p1-skill.md`「交给协调者」第 5 条；用户定先记下，P4 合并索引时一起看）
- `asm` 打开索引时等锁 2 s，拿不到就跳过刷新、用现有索引作答；但用量账本的连接用 `ledger.rs` 自己的 5 s busy timeout。app 或另一个 `asm` 正在写账本时，命令要 5 s 多才回退（实测持有账本写锁时 5.69 s 后 `index_refresh: "busy"`，exit 0），agent 连着调用时每条多等约 3 s。`cli.md` 写的是现状。
- 处理方向：CLI 打开索引后把账本连接的 busy timeout 也设成 2 s，或在 P4 合并索引时统一。

## 窗口：700 pt 左右时会话表的状态栏文字重叠，详情面板被挤成半宽

- 记录：2026-11-17（usage-p4-accept 复验与 usage-p4-drill 返工时发现，`tmp/2026-11-12-usage-stats/usage-p4-accept/report.md`）
- 两个视图的工具栏在窄窗口下已经会换行，但窗口再窄到 700 pt 左右时，会话表底部状态栏的左右两段文字叠在一起，详情面板只剩半宽，标题和按钮被截掉。
- 处理方向：给窗口设最小宽度（例如 900 pt），或分别收拾状态栏和详情面板的窄屏布局。设最小宽度要用户定。

## 下钻：从 Usage 抽屉标题跳到会话表时，搜索多半会被清空

- 记录：2026-11-17（usage-p4-drill 第二次返工的取舍，`kb/sessions/2026-11-16-usage-p4-drill.md`「协调者摘要（usage-p4-drill-r2）」）
- 从 Usage 抽屉点标题跳回会话表时，只要有待重跑的搜索就清空搜索，免得重搜只取前 200 条时把刚选中的 session 挤掉。Usage 开着时每分钟扫描一次，有 session 在写就会重读表格，所以在 Usage 里待一会儿再点标题，搜索多半被清空（通知里写 `Search`）。在 Usage 列表点行只打开抽屉，会话表的搜索词保留。另外，Active 过滤下会话表的 Model 下拉只列当过主模型的模型。
- 处理方向：让重搜一定保留目标 session（搜索请求带一个必须保留的 id，改 `search.rs`），或比较前后两次搜索的范围；Model 下拉在 Active 下按这段时间的调用数。

## 验收：详情截图脚本可能拍到另一个同名实例

- 记录：2026-11-20（Vibench #2 实机验收）。已有同名 debug app 开着时，`make screenshot-detail` 成功退出，但第一张 Conversation 截图是旧实例的 Usage 窗口。脚本按进程名取窗口，新启动的进程负责打印导览标记，因此截图与标记可能来自不同实例。
- 处理方向：让 `scripts/screenshot-detail.sh` 像 Usage 截图脚本一样，按它启动的 PID 找窗口。

## 常驻菜单栏：菜单栏项被系统关掉后，关窗就找不到应用了

- 记录：2026-11-16（用户手动检查第 2 期时发现，`tmp/2026-11-12-usage-stats/status.md` 日志）
- macOS 26 上用户把状态项拖出菜单栏（或在 Thaw 这类工具里拖动时误拖出去），系统会关掉「系统设置 › 菜单栏 › 允许在菜单栏中显示」里的本应用（Control Center 的 `trackedApplications` 里 `isAllowed: false`），之后每次启动都不显示，Thaw 里也看不到。这时按 `⌘W` 关窗，Dock 图标也跟着消失，应用没有任何可见入口，只能从 Finder 双击或 `open` 把窗口叫回来。
- 处理方向：关窗前判断状态项是否真的显示着（macOS 26 是否给得出这个信号要实测），不显示就保留 Dock 图标或直接退出；至少在说明框里写一句怎么在系统设置里恢复。

## 发版：`make notarize` 不能重跑

- 记录：2026-11-16（usage-p2-accept2 跑 `make release-local` 时发现）
- dmg 公证遇到网络超时后，重跑 `make notarize` 会因为 dmg 已经签过名直接失败，只能从头出包。
- 处理方向：签名前检查是否已签名（或先删掉旧签名），让 notarize 这一步可以单独重跑。

## 费用：同一模型带日期和不带日期的名字混用时，主模型可能判错

- 记录：2026-11-16（usage-p3-chart 返工时发现，`kb/sessions/2026-11-16-usage-p3-chart.md`「协调者摘要（usage-p3-app-r1）」）
- core `cost::primary_model` 按原始模型名分组算花费，同一个 session 里 `claude-haiku-4-5-20251001` 和 `claude-haiku-4-5` 都出现时，花费被拆成两组，主模型（Cost tab、按模型换算、会话表的 Model 过滤）可能落到另一个模型上。很少见。
- 处理方向：分组前先 `pricing::normalize`，会改主模型的结果，要提升 `SCHEMA_VERSION` 或确认它不进索引。

## 工具栏：Custom 日期选择器的默认区间跨月后不更新

- 记录：2026-11-16（usage-p1-app 发现，`kb/sessions/2026-11-16-usage-p1-app.md`「交给协调者」）
- 没选过 Custom 时，日期选择器默认显示「本月 1 日到今天」，这个默认值只在启动时算一次。应用连续开过月初（用量统计第 2 期起关窗不退出，会更常见）后，打开 Custom 看到的还是上个月。时间预设本身会在跨过 4:00 时重算（`roll_day`），不受影响。
- 处理方向：`roll_day` 换日时一并重算 `RangePreset::default_custom` 的默认区间（用户没手动选过时）。

## 打包：从 Finder / Dock 启动的 app 读不到 shell 里的环境变量

- 记录：2026-10-28（1.0 打包时核对代码发现，未实测）
- `.app` 由 launchd 启动，只有系统默认的环境，不带 `~/.zshrc` 里设的变量。两处受影响：`CLAUDE_CONFIG_DIR`（`crates/core/src/claude/paths.rs`）设了的用户，app 仍然读 `~/.claude`；`PATH` 里没有 `/opt/homebrew/bin`，`regex.rs` 找不到 `shfmt`，长 shell 命令不再折行（会安静地退回原样显示）。从终端运行二进制、`asm` CLI 不受影响。
- 处理方向：Claude 目录做成 app 里的设置（和收藏目录一样存进 `config.json`）；`shfmt` 额外查 `/opt/homebrew/bin`、`/usr/local/bin`。

## 表格与详情：Prompts 列的数字比详情里的回合数多

- 记录：2026-10-27（M4a 验收；总 plan D7，`kb/sessions/2026-10-27-asm-m4a-accept.md`）
- Prompts 列沿用 Python 脚本的口径（`make parity` 逐字比对）：非 sidechain、非 isMeta、有文字的 user 记录都算一条（`parse.rs::is_human_prompt`）。详情只从真实输入开始编号回合，下面这些在 Prompts 里算、在详情里不是回合：打断标记 `[Request interrupted by user]`（详情记为上一回合的 interrupted）、compact 摘要（详情是分隔线上的 summary）、task-notification 等非人工消息（详情是不编号的 AUTO 卡）。本机例子：`481e870a` Prompts 2、详情 1 turn，多出的是打断标记；`35fec037` Prompts 21、详情 13 turns · 4 auto，另 4 条是 compact 摘要。
- 影响：按 Prompts 排序或估计对话长短时数字偏大，表格和详情并排时看上去对不上。
- 处理方向：Prompts 改口径要和 Python 脚本一起改（脚本是行为基准）；不改的话至少在表头提示或术语里说明它数的是 user 记录。M4 不动。

## 详情：Read 图片的步骤看不出读到了什么

- 记录：2026-10-27（`kb/sessions/2026-10-26-asm-m4a-store.md`"遗留"；M4a 验收在 `5f6eea99` 上确认）
- core 的 `ToolResult` 只记文字输出，工具结果里的图片 block 被丢掉。Read 一张图片的步骤结果摘要是空的，展开后只有 input、没有 output，看不出读没读成功、图多大。`5f6eea99` 的 112 次工具调用里有 79 次是这样。
- 处理方向：core 解析工具结果时像 prompt 附件一样记下图片（`ToolResult` 加 attachments），app 在结果摘要和 output 里显示 `image · 230 KB`。

## 启动：热启动上屏约 540 ms（混合两源约 720 ms），超过 300 ms 的目标

- 记录：2026-11-25（Codex 接入 P4 验收 C3；`kb/sessions/2026-11-25-cdx-p4-verify.md`「二、C3 性能」，数据在 `tmp/2026-11-23-codex-integration/cdx-p4-verify/c3/results/`）
- release、同一冻结数据、热页缓存，app 日志的 `on screen`：Claude-only 在 Codex 接入前的 `3a243a9` 就是 540 ms（534–564），P4 之后 546 ms；Codex-only 158 ms；两源混合 718 ms（692–766）。时间几乎都在读索引（index read 486 / 493 / 656 ms），随会话行数增长（混合 4765 行对 Claude-only 3686 行）。不是 Codex 接入引入的回退，但 `kb/docs/product-prd.md` 的热启动 <300 ms 一直没达到。
- 处理方向（推测，未验证）：先按行数拆开 index read 的耗时（SQL 本身、`row_to_session`、`SessionRow::from_summary`）；可能的做法是先读出首屏可见的行和排序列，其余行后台补齐。

## 详情：记录文件不在页缓存里时，打开 70MB 的 session 首帧约 150–160ms，偶发超过 200ms

- 记录：2026-10-27（M4a 验收；`kb/sessions/2026-10-27-asm-m4a-accept.md`"实测数字"，数据在 `tmp/2026-10-27-m4a-turn-cards/accept/timing/cold-*.log`）
- 200ms 的目标是在页缓存热时量的（release 45–79ms）。先用 `tmp/2026-10-27-m4a-turn-cards/accept/evict.py` 把 `5f6eea99` 逐出页缓存再打开：release 首帧 152 / 161 / 356ms，时间几乎全在读取（119–335ms）。本机这个文件读过一两分钟后再查就已经不在页缓存里，所以打开一个好一阵没看的大 session 多半是冷的，用户会看到骨架停留一下。只量了这一个文件。
- 处理方向（推测，未验证）：映射后 `madvise(MADV_SEQUENTIAL | MADV_WILLNEED)` 让内核预读，或者改成大块顺序 `read`；先在 `asm session --conversation` 上对比冷读取耗时。

## 表格：Size 列在 1000 MB 以上时首位被截掉

- 记录：2026-10-27（M4a 验收时在合成的 4GB 记录文件上看到；`tmp/2026-10-27-m4a-turn-cards/accept/states-shots/crop-size.png`）
- `model.rs::format_size` 只有 KB 和 MB 两档，4 GiB 的文件写成 `4096.0 MB`，60px 宽的 Size 列放不下，左边被截掉，显示成 `096.0 MB`，看上去比实际小 40 多倍，按 Size 排序的结果却是对的。本机现在最大的记录文件 70MB，还没有真实 session 碰到。
- 处理方向：1000 MB 起改写成 `1.0 GB`。

## 表格与详情：粘贴内容的 `<pasted_content id="…">` 标签原样显示

- 记录：2026-10-27（M4a 验收；`tmp/2026-10-27-m4a-turn-cards/accept/r1/c/1-conversation.png`）
- 用户粘贴的长文本在记录里包在 `<pasted_content id="9c86">…</pasted_content>` 里。表格 Preview 列、详情标题和回合卡 prompt 的第一行都是这个标签，真正的内容要往下看；本机 2061 个 session 里有 72 个的第一条 prompt 以它开头（`tmp/2026-10-27-m4a-turn-cards/accept/pasted-count.py`）。
- 处理方向（推测）：显示时剥掉标签外壳、保留内容，必要时加一个 `pasted` 小标签。First prompt / Preview 的文字也进 `asm list` 的输出，和 Python 脚本逐字比对（`make parity`），所以只在 app 显示层改，或者两边一起改。

## 搜索：扫描原始文件的搜索慢，app 的正则模式 30 天要 6–8 秒，`asm search` 搜工具输出在负载下约 2 秒

- 记录：2026-09-28（复测 M3 的数字时发现；`kb/sessions/2026-09-28-m3-known-issues.md`）；2026-11-14 复测；2026-11-17 asm P1-7 验收量了新的 `asm search`（`kb/sessions/2026-11-17-asm-p1-accept.md` F4）
- app 的正则模式和 `asm search-old`：2026-09-28 本机 2.0GB 时，app 探针量到只搜 User + Assistant 250–310ms、加上 Tools 460–530ms，PRD 目标 500ms 以内。2026-11-14 数据已到 7.4GB，用 CLI 的正则搜索量到约 1 秒/GB：7 天 1.6GB 2.4s，30 天 5.1GB 6.0–7.7s，只搜 User + Assistant 与全搜一样慢，时间花在逐行解析 JSON 上（当时机器 load 5–6）。app 的正则模式用同一套逐行解析，推测同样慢，未在 app 里量。结果是流式出现的，首批行远早于结束。
- 新的 `asm search` 搜工具类别或用 `--regex` 时也扫原始文件，但先做字节预过滤（整份不含某个 TERM 的文件跳过，行里没有 TERM 的不解析）。P1-3 在 30 天 5.7GB 上量到中位数 0.86–2.0s；P1-7 验收时机器负载 3.5–6.5，`--in tool` 三组查询中位数 1.75 / 1.92 / 2.49s，2 秒的目标在边缘，没做空载复测。TERM 里有常见词（`error`）时文件跳不掉，接近 1 秒/GB。
- 处理方向：app 的正则模式和 `search-old` 接上同样的预过滤（`kb/plans/2026-11-15-asm-skill-and-cli/session-search.md` 的 `search/prefilter.rs`），改完必须跑 `make parity`；`asm search` 要稳在 2 秒内的话，先空载复测，再看时间花在读文件还是解析上。

## 搜索：刚唤醒屏幕后的十几秒里查询耗时可以到平时的 4–8 倍，原因没有查明

- 记录：2026-09-28（`kb/sessions/2026-09-28-m3-known-issues.md` 的对照表）
- `wake-screen` 把睡着的屏幕唤醒后立刻跑 app：两字搜索 74–87ms（平时 17–20ms），正则首次扫描 1.1–2.3s（平时 0.26–0.31s），第 13 秒左右恢复正常。确认唤醒过的 3 次运行，正则扫描全部变慢，两字搜索 2 次变慢；另有 2 次没有唤醒的运行也各出现了一次约 1s 的扫描，没有解释。采样显示时间花在扫描线程上而不是等锁，推测是系统在这段时间里压低了 app 线程的调度，未验证。
- 影响：`make screenshot-search` 日志里的耗时不能当性能数字；用户唤醒电脑后马上搜索也可能遇到。
- 处理方向：量耗时用 `real_index_timings` 探针。要查原因的话，在唤醒后用 `sample` 和 `powermetrics` 对比线程落在哪类核心上。

## 搜索：正则扫描在页缓存是冷的时候要多久，没有量过

- 记录：2026-09-28（M3 笔记把 1.6s 记成了冷缓存耗时，复测发现那是上一条的现象）
- 清空页缓存需要 `sudo purge`，验收环境里没有做。重启后第一次正则搜索要从磁盘读 2GB，耗时未知。
- 处理方向：手动 `sudo purge` 后跑一次探针。如果超过 1s，切到正则模式时在后台预读 transcript。

## 搜索：一到两个字的查询是全表扫描，耗时随消息文本量线性增长

- 记录：2026-09-28（有意为之的简化实现；`kb/notes/2026-09-21-m3-search.md`）
- 全文索引按三个字符切词，更短的词查不了，改走 `LIKE`。现在 21MB 消息文本要 16–20ms，离 100ms 的目标还有 5 倍余量。
- 处理方向：消息文本超过 100MB 再考虑。届时可选另建两字索引，或把文本读进内存扫描。

## 搜索：带 Tools 范围的 Codex 正则，历史库不在页缓存里时第一次要约 1 秒

- 记录：2026-11-24（Codex 接入 P2，`kb/sessions/2026-11-24-cdx-p2-search.md`「四」「十」；P2 验收复测 0.97 s）
- 冻结的真实数据（693 条线程，历史库 723 MB）上，带 Tools 的正则热缓存 0.39–0.47 s，第一次读约 1.0 s，首个结果约 60 ms 就出现。历史库的 `item_type` 列排在大块 `item_json` 后面，按类型过滤也要从磁盘读约 600 MB。不带 Tools 时改读本索引里的 Codex 行，第一次读约 0.1 s，不受影响。
- 处理方向：P4 性能验收时再定。可选把工具文字存进索引旁的文件（索引会明显变大，2026-11-24 用户决定先不做），或在切到 Tools 范围时后台预读历史库。

## 搜索：文本模式的命中数和详情里的标记数，在少数 Unicode 大小写上不一致

- 记录：2026-11-24（Codex 接入 P2 的 app 审阅 P1；P2 验收复现）。Claude 和 Codex 都有，从 M3 的两段式搜索起就存在。
- 表格的 Matches 和命中位置来自 SQLite FTS5 trigram 的大小写折叠，详情的高亮和「n / m hits」来自 Rust `Matcher`，两者的 Unicode 折叠表不同。例：两段文字分别是格鲁吉亚文的 `ᲐᲑᲒ`（Mtavruli）和 `აბგ`，搜 `აბგ` 时 Matches 是 1，详情是 2，详情默认停在表格没命中的那一段。ASCII 和常见文字不受影响。
- 处理方向：让文本搜索和卡片高亮用同一套选段规则（例如 FTS 命中后用 `Matcher` 复核，或高亮只标 FTS 命中的段）。

## 搜索：搜工具参数名时 `asm` 算命中，界面详情不标

- 记录：2026-11-27（agy P4 find 审阅 D5，`tmp/2026-11-25-agy-integration/agy-p4-review/review-find.md`）。Claude、Codex、agy 三种来源一样，不是 agy 引入的。
- 带 Tools 范围搜工具参数的名字（如 `WaitMsBeforeAsync`、`Replacement`）时，`asm search` 按 `cli.md` 规定的 `key: value` 拼法把参数名也算进去，行上有命中；界面详情只在参数值里找，同一会话打开后没有这个命中可跳。agent 照 `asm` 的命中让用户去界面看时会找不到。
- 处理方向：两边用同一种工具输入文字（参数名要么都算、要么都不算），命中数在 core 一处算。

## 详情：没有搜索词时，扫描追加了内容，已打开的详情不重读，导出却是新的

- 记录：2026-11-24（Codex 接入 P2 的 app 审阅 P2；P2 验收复现）。Claude 和 Codex 都有：扫描后选中的还是同一个会话就不重读（`main.rs` 的 `same_session`），有搜索词时走重搜才会刷新。
- 影响：正在看的会话被追加了回合，详情还是旧的，切到别的行再切回来、或重启才看到新内容；同时从这一行导出 TXT 会读到新内容，两者对不上。
- 处理方向：随 M5 的实时监听一起做，扫描报告带上「选中会话的内容变了」，按 lane 重读并保留阅读位置。

## 费用：自算费用不含记录文件之外的 API 调用，个别 session 偏低 10% 以上

- 记录：2026-10-23（`kb/plans/2026-10-23-cost-context-columns.md`）
- Cost 列按 transcript 里每次 API 响应的 usage 计价。2026-11-12 在 1,954 个 Claude Code 自己记了费用（`cost-state`）的 session 上，97.6% 与它相差不到 10%，34 个自算偏低超过 10%，合计偏低 1.95%。Claude Code 文档写明 compact 的摘要请求（会把整段历史读一遍）、session 标题和部分辅助请求是主对话之外的独立请求（`kb/refs/claude-code-prompt-caching.md`），它们不写进 transcript；各类各占多少未量过。按项目或月份看合计时，结果会比实际账单略低。
- 处理方向：找一个偏低的 session，对照 `cost-state.modelUsage` 确认缺的是哪类调用；compact 的摘要请求可按 compact 次数和当时的 context 大小补估。

## 费用：价格表写在代码里，新模型上线后它的调用不计价

- 记录：2026-10-23（有意的简化；`crates/core/src/pricing.rs`），2026-12-21 更新
- 三种来源的价格都编译在程序里，用上表里没有的模型后，这些调用没有金额，要等改代码、发版、装上新版本才补上。现在缺的：Codex 的 `gpt-6.3-astra`（2026-12-12 起，到 12-21 安装版索引里 31,160 次调用）、agy 的 `gemini-helium-high`（262 次）、`gemini-flash-worker-agy`（209 次）、`gemini-pro-orchestrator-neon`（112 次，后两个没有公开价格）。
- Claude 行的 Cost 只显示已计价的部分，看不出少了，只有详情 Metadata 的 Unpriced 一行列出模型名；Codex 和 agy 行显示 `—` 或带 `*` 的部分金额。`asm cost` 在末尾列出未计价的模型。
- 处理方向：`kb/plans/2026-12-21-dynamic-pricing.md`（草稿，等用户确认）：先补 `gpt-6.3-astra` 发补丁版本，再做从公开价格目录自动补新模型的价格。

## Context：目录声明的窗口可能与会话实际窗口不同

- 记录：2026-11-03（有意的简化；`kb/plans/2026-11-03-context-window-from-catalog.md`）
- Ctx 使用当前缓存声明的窗口，不还原会话当时的账号、`CLAUDE_CODE_DISABLE_1M_CONTEXT`、Claude Code 内置上限或 GrowthBook 调整。受这些条件影响时，表格、Metadata 和 CLI 虽然一致，百分比仍可能低于或高于实际占用；本机当前 8 种模型的目录与内置窗口一致。
- 后续判断依据：出现真实的窗口不一致样本时核对运行时口径；当前保持只读本机目录和静默回退。

## Context 与费用：用量带 compaction 明细时，Ctx、峰值和 Haiku 长 prompt 计价按各项之和算，会偏大

- 记录：2026-11-18（asm P2 决定 37，探索报告 T10：`tmp/2026-11-14-asm-skill-cli/asmcli-p2-explore/report.md`）
- 服务端 compaction 会在 `usage.iterations` 里先记一个 `compaction` 项再记 `message` 项，最后一项才是压缩后的实际 context（`kb/refs/claude-api-compaction-threshold.md`）。缓存判定已经只取最后一个 `message` 项（`parse.rs::prompt_of`），但 `UsageRow::prompt_tokens` 仍取各项之和：Ctx 列、Context 峰值、`asm cost` 的 context，以及 Haiku 5.5 超过 `LONG_PROMPT` 的加价判断都用它。有 compaction 项的调用上，Ctx 和峰值会偏大，Haiku 的调用可能被按长 prompt 多算钱。两者只在有 compaction 项时不同；本机真实数据目前没有，所以现在不影响任何数字，这个简化只在 Claude Code 不写 compaction 项时成立。
- 处理方向：context 与长 prompt 判断改取最后一个 `message` 项，计费 token 仍取各项之和；要同时改 `pricing.rs`、`SessionSummary` 与 `session_model_usage` 的分组、账本的分组和旧 schema 的 salvage，提升 `SCHEMA_VERSION`。出现第一份带 compaction 项的真实记录时就该做。

## 项目：目录名和路径对不上时，账本独有的会话和旧状态的项目过滤会归错

- 记录：2026-11-24（Codex P0 审阅的 R3、N3 与协调者取舍：`tmp/2026-11-23-codex-integration/cdx-p0-review/review-r1.md`、`kb/sessions/2026-11-23-cdx-p0-dev.md`「返工第 1 轮」「返工第 2 轮」的交给协调者；P1 界面复核的 A10：`tmp/2026-11-23-codex-integration/cdx-p1-review/review-app-r2.md`）
- P0 起项目按真实路径区分，但账本和 `state.json` 仍按 Claude 的目录名（`encoded_dir`）存项目。两个工作目录只差被编码成 `-` 的字符（如 `/a/b_c` 和 `/a/b.c`）时：只剩在账本里的会话（记录文件已被清理或索引重建过）的用量，在 Usage 里都记到这个目录名最后写入的路径下；在其中一条路径上设的项目过滤或隐藏，存进 `state.json` 后重开会同时作用于两条路径。索引里还在的会话按自己的路径归属，不受影响。
- P1 起 Codex 行没有目录名，按所在项目在表格里出现过的目录名（别名）认 `state.json` 里的项目过滤。某个旧目录名下最后一份 transcript 被挪到别的目录后，表格里再没有行带这个名字，按它隐藏的项目里的 Codex 行会重新出现（Claude 行照旧隐藏）。
- 本机真实数据里有路径的项目和目录名一一对应，目录名也都等于路径编码，以上目前都不会出现。
- 处理方向：账本按会话存工作目录路径（改账本 schema，放在 Codex P3 改账本时一起做）；`state.json` 改存路径要等不再需要和旧版互读。别名也可以改由 store 从索引的项目别名随 `Loaded` 带给界面，不依赖表格里还有哪些行。

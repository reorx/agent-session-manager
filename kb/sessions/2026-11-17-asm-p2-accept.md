---
created: 2026-11-17
tags:
  - asm
  - cache
  - acceptance
  - agent-session-manager
---

## 协调者摘要（asmcli-p2-accept）

被验收提交 1cc1689。证据在 `tmp/2026-11-14-asm-skill-cli/asmcli-p2-accept/`（下称 scratch）。

- 1 总览与分组：**通过**。7 天总览、`--by day/project/model` 文字与 JSON 都正常，JSON 字段与 cli.md 逐项核对无缺（`ev/check_json.py`、`ev/json-check-overview.txt`）；分组重建数之和 = 总览（286）。人工看原因分布（compaction 165 / idle 113 / model_switch 4 / request_settings 3 / system_or_tools 1）与榜单合理。
- 2 与 app 一致：**基本通过，有未覆盖项**。3 个会话（62cf5f6b、51f8bcfe、0a57238a，含 model_switch、system_or_tools、compaction、idle）：app 标题行「N cache rebuilds」与 `asm cache` 次数一致（2 / 4 / 3），app 回合卡说明行与 `asm cache` 行一致（62cf5f6b 回合 3：101k / $0.81 / 由 Sonnet 5.5 换模型；0a57238a 回合 1：334k / $2.67 / system 或 tools，回合 2：51k / $0.41 / compaction 之后）。其余重建（62cf5f6b 回合 4 idle、51f8bcfe 全部 4 次、0a57238a 回合 3）app 里没截到，`session-old --conversation` 不打印缓存说明，只核对了回合编号存在于 `transcript --outline`。
- 3 60 天对照：**通过**。`real_indexed_cache_breaks` 3,398 前缀 / 842 重建，`actual.tsv` 与 `after.tsv` 逐字节相同（SHA256 943b4a0f…）。再在冻结前缀的冷索引上 `asm cache -d 0 --include-self`：133,186 次主线调用、842 次重建、写入 113,942,318，原因分布与 after.tsv 完全一致；逐会话取重建，（会话、msg_id、原因、少读、写入）842 条与 after.tsv 0 差异。冻结输入缺 3 份：1 份用 r1 manifest、2 份用 p2-store 的恢复前缀补（SHA256 相同，`ev/manifest-merged.json`）。
- 4 耗时：**通过（有一次离群值）**。热索引 30 天 `--no-scan`：0.11 / 0.09、0.15 / 0.12 / 0.10 / 0.11 / 0.10 s；但第一次测的第一条是 1.08 s（刚经过 7.5 GB 前缀之外的冷缓存，没复现）。带默认扫描 0.35 / 0.14 / 0.15 s。负载 `uptime` 3.0–5.1（`ev/timing*.txt`）。冷建 21.9 s（308 MB 索引）。
- 5 不退化：**通过**。`make test` 699 passed / 0 failed / 12 ignored（`ev/make-test.log`）。parity：r1 19/21（search-grafana、search-traceback），r2 20/21（list-code-30d）；全部差异都落在比对期间正在写入的会话（search 多出或少出 updated 16:12–16:13 的会话；list 的 975a2373 只差 size 746.6K → 796.8K），视为通过。
- 6 判定疑点：60 天 idle 共 490 次，TTL 记 5 分钟的 107 次，其中该会话只写过 1 小时缓存的 101 次（另 6 次会话有 5 分钟写入）；这 101 次中间隔 ≥ 60 分钟的 100 次（怎么算都是 idle），**间隔在 5–60 分钟的只有 1 次：3ab39cd0，38.6 分钟**（msg_011CgtugeKkPAnU9KyU8zhXs）。
- 7 skill 端到端：**通过**（用户授权后补做，被测会话 `asmcli-p2-e2e`，`ASM_DB` 指向新路径，`ps eww` 确认；只发「看看最近 7 天缓存命中得好不好」）。先装全局 `asm`：HEAD 1cc1689、工作区干净，`make install-cli` 一次，`asm cache --help` 可用，与构建产物 `cmp` 相同。被测会话：自己加载了 asm skill（Skill asm），随即 `cat references/cache-health.md` 并 `asm cache --help` 检查就绪；命令序列：`asm cache` / `-d 30` / `--by day` → `--no-scan` 的 `--by day/project/model` → `--json` + jq 榜单、变化类重建 → 按日期 `--since/--until` → 逐个会话 `asm cache ID`（约 100 个，取每次 idle 的间隔）→ `asm transcript ID --outline`、`asm cache ID --calls` → 自己读原始 JSONL 查 5b60a1e0 / fabb1042 / 23224ca9 的 system 与 beta 变化。新 `ASM_DB` 的第一条 `asm cache` 在前台冷建索引（约半分钟）后直接出结果，没有出现等待或失败；该条命令因 `| head -12` 退出码为 1，是管道造成的。回答（`ev/e2e-transcript.txt`、数据 `ev/e2e-cache7.json`、`ev/e2e-idle.tsv`）：有命中率 98.2%（601 会话 / 49,696 次调用 / 97.7 亿 token）、重建 294 次 $237.31 及各原因次数和金额、按空闲间隔分档（1–3h 53 / 3–12h 44 / 12h+ 19）、最该看的会话（91ebc8fb $14.30、3c8132da、5b60a1e0 间隔 53 秒的 system_or_tools $2.39 等）、三条有依据的建议。数字与它自己 JSON 的总览一致（601 / 49,696 / 98.20% / 294 / $237.31、各原因次数和金额之和相符）；91ebc8fb（$14.30、94.8%）和 5b60a1e0 的 $2.39 与我在较早时间的 `asm cache` 一致；3c8132da 等仍在写入的会话数字随时间变（10 → 11 次），属正常。「空闲重建间隔全在 1 小时以上」与 idle.tsv 一致（3ab39cd0 的 38.6 分钟在窗口之外）。建议部分：按 skill 规则把事实与推测分开（「我的推测」「这只是猜测」），明确写了重建金额不是可省的钱，先看间隔再判可避免（11 次变化类重建里 11 次发生在 1 小时以后，只认定 3 次真发生在缓存有效期内）；对 TTL 5 分钟的疑点没有被误导。小瑕疵：回答里有一处建议是「开新会话而不是 resume」，带有一个官方链接，属于有依据；它还问要不要把缺口记进 kb/todo.md（没有擅自改仓库）。它另在本仓库建了 `tmp/2026-11-17-cache-health-7d/`（gitignored，我已复制到 `ev/e2e-*`，未删）。辅助 tab 已关，没有遗留进程。
- 发现：
  - F1 low：`asm cache ID` 文字的命中率用四舍五入（96.7%），`asm session` 与 app Metadata 用截断（96.6%）；JSON 的 hit_rate 完全相同（0.96684）。同一会话两个命令差 0.1 个百分点，agent 对照时可能困惑。
  - F2 low：首次 30 天 `--no-scan` 有一次 1.08 s（见第 4 条）。
  - F3 low：app 回合卡的缓存说明只能靠截图核对，`session-old --conversation` 不输出缓存说明；以后验收要逐条对照需要一个无界面的打印。
  - F4 info：判定疑点（第 6 条）只有 1 次，影响很小。
- 未验证项：第 2 条里未截到的重建行；冷 OS 缓存下的耗时。
- 交给协调者：① 全局 `~/.local/bin/asm` 现在是 1cc1689 的副本。② F1 是否统一取整方式。③ 被测会话提出的缺口（总览没有空闲间隔分布；request_settings 看不到是哪个 beta 变了，system_or_tools 看不到是哪些工具变了）可考虑记进 known-issues / todo。④ `tmp/2026-11-17-cache-health-7d/` 是被测会话留下的，可删。

## 证据索引（scratch）

| 内容 | 路径 |
|---|---|
| 7 天总览、分组、JSON 校验 | `ev/cache-7d.txt`、`ev/by-{day,project,model}.{txt,json}`、`ev/check_json.py` |
| 3 个会话的 cache / session / 截图 | `ev/s/`、`screenshots/<前 8 位>/6-cache-breaks.png`、`8-metadata-hit.png` |
| 60 天审计 | `audit/audit.log`、`audit/actual.tsv`、`ev/frozen-compare.txt`、`ev/frozen-all.json`、`ev/frozen-rebuilds.tsv` |
| 耗时 | `ev/timing.txt`、`ev/timing2.txt` |
| 测试与 parity | `ev/make-test.log`、`parity/r1.log`、`parity/r2.log`、各 `.diff` |
| 安装与端到端 | `ev/install-cli.log`、`ev/tab-create2.json`、`ev/e2e-transcript.txt`、`ev/e2e-cache7.json`、`ev/e2e-idle.tsv` |

清理：导出树、`target/`、冻结前缀、全部索引副本与 parity 的索引已删；app 已退出（`pgrep` 无残留），辅助 tab 已关，无遗留 `asm` 进程。

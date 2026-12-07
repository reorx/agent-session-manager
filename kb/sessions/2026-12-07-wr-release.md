---
created: 2026-12-07
tags:
  - weekly-report
  - release
  - agent-session-manager
---

# wr-release：v1.4.0 发版并装到本机

## 协调者摘要（wr-release）

- 结果：**v1.4.0（构建号 7）已发布并装到本机**。tag 打在 `c0dcef3`；发版记录和本总结在随后的一个提交里，已 push。
- 版本号：升 minor（1.3.0 → 1.4.0），因为 `v1.3.0..HEAD` 带来新功能周报。
- CI run 47800372122：一次通过，没有重跑（agy 收藏的偶发用例这次没撞上）。<https://github.com/reorx/agent-session-manager/actions/runs/47800372122>
- 流程 4–7：Release 三个文件齐全；cask 1.4.0，sha256 与 `SHA256SUMS` 一致；`/Applications` 是 1.4.0 (7)、Notarized Developer ID、`codesign` 通过、进程在跑；`~/.local/bin/asm` 重装于 18:59。
- 字体：CI 的 Build Release 步骤以 `ASM_REQUIRE_FONTS=1` 构建通过；安装版 app 和 `asm` 的二进制都含两款字体的完整 base64；装好的 `asm report` 产物有两条内嵌 `@font-face`，没有外部资源引用。
- 自己做的决定：字体核对的报告加了 `--no-scan --redact`（不写安装版数据、少带私人内容），检查完已删。
- 未验证：Sparkle 应用内更新（本机是 brew 升级的）；周五提醒（见 `kb/next-up.md` 2026-12-11）；装好的 app 里点出周报没有人看过。
- 交给协调者：见下面「交给协调者」三条。

## 过程

1. notes：`tmp/2026-12-07-weekly-report/release/notes.md`（英文，只写周报相关的四条）。
2. `make release VERSION=1.4.0 NOTES=… DRY_RUN=1` 八项检查通过，随后真发，退出码 0。日志 `tmp/2026-12-07-weekly-report/release/release.log`。
3. 发版前安装版在运行，脚本让它退出、升级后重新打开。
4. 脚本之外又独立核对了一遍：Release 资源与摘要、tap 里 cask 的版本和 sha256、`releases/latest` 的 appcast（1.4.0、build 7、版本化下载地址）、安装版版本与签名、`asm report --help`。

## 字体核对

脚本 `tmp/2026-12-07-weekly-report/release/check_fonts.py`，只输出计数和是否通过，不打印报告内容。以 `assets/fonts/vendor/` 里按 sha256 固定的两个 woff2 为基准：

| 对象 | Inter（base64 64344 字节） | JetBrains Mono（base64 53872 字节） |
|---|---|---|
| `asm report` 产物的 `@font-face` | 含 | 含 |
| `/Applications` 里的 app 二进制 | 含 | 含 |
| `~/.local/bin/asm` | 含 | 含 |

产物里指向 `http(s)` 的 `src` / `href`、非 `data:` 的 CSS `url()`、`@import`、`<link>`、`fetch` / XHR / WebSocket 都是 0。文件里另有 6 处 `http(s)` 字样，去掉数据段和注释后一处不剩。

CI 日志里 `fetch-fonts.sh` 成功时不打印内容，依据是缺字体时这一步的构建会失败，而且 `test-release` 里验证这一点的两条用例在同一个 run 里通过。

## 交给协调者

1. `AGENTS.md`「当前状态」可以补一句周报随 v1.4.0 发布（「1.0、1.1.0、1.2.0 发布已完成」那句也停在旧版本）。按 brief 它归协调者，我没改。
2. `kb/next-up.md`「下一次发版时：验证每日自动检查的真实升级」这次没有办，条目原样留着。
3. 范围外：本机 `eza`（`ls` 的别名）现在起不来，`libgit2` 1.9.7_2 找不到 `libllhttp.9.4.dylib`。`llhttp` 在 18:36 升到了 9.5.0，那时发版脚本还在等 CI、没有跑 brew，来源没查。没动它；处理方向（推测）是 `brew upgrade libgit2`。

另记：release job 用了约 30.5 分钟，比 `kb/docs/release.md` 写的 20–25 分钟长，没有查原因。

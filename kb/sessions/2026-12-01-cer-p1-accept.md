---
created: 2026-12-01
tags:
  - prompt-caching
  - menubar
  - notification
  - herdr
  - acceptance
---

# 缓存快过期提醒第 1 期实机验收：两项不通过

## 概要

按实机清单在开发包上验收第 1 期（代码 `f41545f`）。授权、单会话通知、菜单、`⏳N`、不在 herdr 的跳转、常驻节拍与 CPU、菜单栏脚本都通过；**C1 不通过**（herdr pane 切过去了，终端没带到前台），**B4 不通过**（点合并通知后菜单约 0.25 秒就关掉）。C2–C5 未做。没有改产品代码。逐项结果和证据在 `tmp/2026-11-23-cache-expiry-reminder/p1-acceptance.md`。

**最终结论**：开发在 `6dcfb49` 修了两个不通过项，**复验未做**——用户决定跳过，以后使用中发现问题再单独修。C1–C3、B4、A2，以及「点单个会话的通知不弹应用窗口」这处改动，都没有在实机上验证过。

## 修改的文件

- `kb/sessions/2026-12-01-cer-p1-accept.md` — 本文件
- `kb/plans/2026-11-23-cache-expiry-reminder/reminder.md` — 勾选步骤 9，步骤 0、8、10 记下现状

## 注意事项

- `proc_pidinfo(PROC_PIDTBSDINFO)` 读不了别的用户的进程（EPERM）。iTerm2 的 shell 经 root 的 `login` 启动，所以 `process_table()` 丢掉它，祖先链断开。`PROC_PIDT_SHORTBSDINFO` 能读到。用手写进程表测 `terminal_of` 抓不到这类问题。
- D 组实测：242 次 tick 间隔 15017–15134 ms；关窗 1 小时 CPU 增量 5.13 s（debug）；`ms to look` 中位 23 ms（约 40 个运行中会话）。
- 验收的做法：`fake_warm.request(root, id, 49)` 能在同一次运行内造新周期；`ASM_RESIDENT_AUTOPLAY` 打开菜单后用 `winid --menu` 定位、cliclick 点行。D 组不能用 autoplay（它每 200 ms 轮询）。
- 开发包有自己的 TCC 身份：`~/.codex/config.toml` 链到 iCloud 时会弹权限框，框没回答前扫描一直停着。验收时可用 `--env ASM_CODEX_DIR=<空目录>` 避开。

## 遗留问题

- C1：`6dcfb49` 已改 `live/procs.rs` 读进程信息的方式，实机未复验（C1–C3）。
- B4：`6dcfb49` 已改点通知后的时序，实机未复验；800 / 300 / 2000 ms 这几个时间依据不足。
- A2、点单个会话的通知不弹窗口：`6dcfb49` 的改动，实机未复验。
- 未做：C2、C3（要人点通知）、C4、C5（要人看 ET 远端 / 关本机客户端）；C7 的「（在等你确认）」后缀没见到。
- iCloud 权限框卡住扫描（不是本期引入），安装版的情况没查，待协调者决定是否记 known-issues。
- 小处：授权框未回答时就显示 `Notifications Off…`；会话全部正常退出也打 `has no pid files`。

## 相关文档

- [第 1 期计划](../plans/2026-11-23-cache-expiry-reminder/reminder.md) — 按它验收
- [第 1 期开发总结](2026-12-01-cer-p1-dev.md) — 被验收的实现

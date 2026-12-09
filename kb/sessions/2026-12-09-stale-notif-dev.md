---
created: 2026-12-09
tags:
  - prompt-caching
  - notification
  - agent-session-manager
  - session
---

# 缓存提醒通知：失效后自动撤回，标题写过期时刻

## 概要

用户过一夜回来，通知中心里堆着几条「缓存 10 分钟后过期」：通知只发不收，标题又是相对时间，分不出哪些还有效。现在每次检查（15 秒）把失效的提醒撤掉（缓存过期，或会话之后又发过请求）；启动后第一次检查时清理上次运行留下的；标题改成「缓存 23:47 过期（还剩 10 分钟）」；点到已失效的通知照常跳过去并说明原因。自动化测试通过（`cargo test -p agent-session-core` 1039 passed / 22 ignored，`-p agent-session-manager` 531 passed / 2 ignored）。实机部分没有做。

## 偏离 plan

相对任务说明（`tmp/2026-12-09-stale-cache-notifications/brief.md`）的决定，都是用户不在场时定的，**待确认**：

- **切到 herdr pane 时，失效说明用系统横幅**。任务说明定的是 `say`（窗口内提示），但这条路径上本应用窗口不在眼前，说了看不到。改为发一条 `cache-stale-click` 通知，8 秒后自己撤掉。落到会话表时仍用 `say`。
- **续上过的缓存不说「已经过期」**。会话又发过请求、新缓存还热时，说「这条提醒已经过时：会话之后又发过请求，缓存已经续上」，说「过期」是错的。
- **tag 末尾加了 `expires_ms`**（任务说明允许）。启动清理因此和运行中用同一条规则，进程已退出但缓存没过期的提醒重启后也留着。v1.4.0 及更早发的 tag 没有它，按任务说明的办法判断（看全部会话而不只是热列表，所以在忙的会话、小上下文不会被误撤）。
- **撤回走 GPUI 的 `dismiss_system_notification`**，自己的 objc 只做 `getDeliveredNotificationsWithCompletionHandler`。GPUI 的 dismiss 调的就是 `removeDeliveredNotificationsWithIdentifiers`，这样无界面测试能断言。
- **合并通知里的缓存逐个划掉**：某个会话续上过一次就记住，不要求所有会话在同一次检查里都判得出失效。
- **点失效的合并通知不另外说明**：它不跳转，弹出的菜单就是当前状态。

## 修改的文件

- `crates/core/src/live/policy.rs` — `Told`、`Outdated`、`Posted`：失效判定只在这一处
- `crates/core/tests/live_policy.rs` — 过期、续上、仍有效、会话缺席、合并部分 / 全部失效
- `crates/app/src/reminder.rs` — 新标题与 `clock_label`、tag 带 `expires_ms`、`left_overs`、失效说明文字与横幅
- `crates/app/src/live_ui.rs` — 快照里撤回、记住已发通知、启动清理、点击失效通知的说明
- `crates/app/src/notify_auth.rs` — `delivered(tx)`：列出已送达通知，无 bundle 立即返回，不设 delegate
- `crates/app/src/keyboard_tests/live_tests.rs` — 无界面窗口里的行为测试
- `kb/plans/2026-11-23-cache-expiry-reminder/reminder.md` — PRD 4 的新文字、4a 撤回规则、步骤 11

## 注意事项

- 依赖时间的 app 层测试直接把带时间戳的 `Snapshot` 喂给 `on_live_events`（不起 `asm-live`），不用等缓存真的过期。起真实线程的测试只用来验证续上、进程退出、herdr 这些要读文件的路径。
- 启动清理要跳过本次运行自己发的 tag：查询是异步的，回来时第一次检查发的通知可能已经在列表里，合并通知会被自己撤掉。
- 点击时的「现在」用 `LiveConfig::now_ms()`，不用上一次快照的时间：刚唤醒时快照可能是几小时前的。

## 遗留问题

- 实机没验证：`getDeliveredNotificationsWithCompletionHandler` 在开发包里的行为、撤回是否真的从通知中心消失、herdr 路径的横幅看不看得清、应用没开着时点通知能否收到回调。清单在 `tmp/2026-12-09-stale-cache-notifications/manual-checklist.md`。
- 会话被压缩后记录里没有缓存窗口，旧提醒要到原过期时间才撤，虽然那份缓存对用户多半已经没用。
- 应用退出期间通知撤不掉，下次启动才清（标题里的时刻可辨认）。
- 第 2 期 `keep-warm.md` 要跟着改：tag 的闲置段只能排在 `expires_ms` 之后（`cache:<id>:<request>:<expires>:<stretch>`）；通知标题文字已变；保温发的请求会让上一条提醒（连同它的 `Don't Keep Warm` 按钮）被撤回。
- `kb/docs/gpui-kit-guide.md`「系统通知与开发包」和 AGENTS.md 还没写撤回与已送达查询（本任务不改它们）。

## 相关文档

- [第 1 期：缓存快过期提醒](../plans/2026-11-23-cache-expiry-reminder/reminder.md) — 依据并更新
- [第 2 期：保温](../plans/2026-11-23-cache-expiry-reminder/keep-warm.md) — 参考，tag 与文字受影响
- [GPUI / gpui-kit 指南](../docs/gpui-kit-guide.md) — 参考通知与测试写法

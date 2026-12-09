# Next up

> 接下来要做的事，按时间排。做完一项就删掉，结果记到条目指定的 kb 文档，这里不留记录。

## 用户空闲时：缓存提醒撤回的实机验收，通过后发版

- 来源：2026-12-09 失效提醒自动撤回（`kb/sessions/2026-12-09-stale-notif-dev.md`，`kb/known-issues.md`）
- 按 `tmp/2026-12-09-stale-cache-notifications/manual-checklist.md` 用开发包拨快时钟，用户看屏幕判定，每次 2–3 步。通过后删掉本条和 known-issues 里的对应条目，结果记进 `kb/sessions/2026-12-09-stale-notif-accept.md`，再按 `kb/docs/release.md` 发版

## 2026-12-11（周五）17:30 之后：看周报提醒

- 来源：2026-12-07 周报实机验收没做周五提醒那组（`kb/known-issues.md`）
- 装着发布版的本机在应用开着时应收到一次「2026-W50 周报已就绪」通知，点它在浏览器打开 W50 周报且主窗口不出现、Dock 图标不回来；之后当天不再来第二条。通过后删掉本条和 known-issues 里的对应条目（Dock 图标那条只在图标确实没回来时删），结果记进 `kb/sessions/2026-12-07-wr-accept.md`

## 下一次发版时：验证每日自动检查的真实升级

- 来源：2026-10-28 发布 1.0.0（`kb/docs/release.md`「发布后验收」）
- 在一台装着 1.0.0 的机器上（通过 brew 或 dmg 安装，不是测试副本）照常使用，不手动「Check for Updates…」。发出下一版后，等 Sparkle 的每日检查自然触发：切回 app 时出现更新提示（app 在后台时 Sparkle 会等你切回来才弹），确认安装后重启，About 显示新版本。通过后删掉本条，结果记进 `kb/docs/release.md`

## 下次改界面布局时：校对 `screenshot-clicks.sh` 的坐标

- 来源：2026-11-17 usage-p4-drill 发现（`kb/sessions/2026-11-16-usage-p4-drill.md`「交给协调者（r1）」）
- 2026-12-02 已用开发版窗口核对 Kind、各类别和 Select all 的位置，见 `tmp/2026-12-02-fav-toggle/screenshots/`。Project、Updated 和自定义日期选择器仍沿用加入视图切换前的坐标，需要校对。菜单栏多了周报两行后，`screenshot-resident.sh` 里 Scan Now 的点击偏移按估算从 206 改成 229，`RESIDENT_CLICK=1` 时同样要实测。校对完删掉本条

## 屏幕解锁后：Usage 抽屉的实机验收（截图和真点击）

- 来源：2026-11-19 Usage 抽屉（`kb/docs/app-architecture.md`「Usage 抽屉」）。实现和测试都已做完，导览的逻辑判定全过（`drawer`、`jump-session`、`empty` 的状态行和日志），但没能 `Read` 截图看版面，也没能真点击。第一次跑时屏幕锁着；`wake-screen` 之后屏幕是亮的、没锁（`capture_ready=1`），`screencapture` 仍然报 `could not create image from display`（连整屏都不行，关掉沙箱也一样）：Vibench 派出来的 agent 进程链是 `vibench-dispatcher` → `claude`，它没有「系统设置 › 隐私与安全性 › 屏幕录制」的权限，`CGPreflightScreenCaptureAccess()` 为 false
- 在用户自己的终端里（那个终端有屏幕录制权限）跑，或给 `vibench-dispatcher` 授权后让 agent 跑：`ASM_DB=$PWD/tmp/2026-11-19-usage-drawer/data/index.sqlite SHOT_DIR=$PWD/tmp/2026-11-19-usage-drawer/screenshots make screenshot-usage-view`（`data/` 里的索引和账本副本还在；过期了就按 `kb/docs/gpui-kit-guide.md` 重新备份）。逐张 `Read`：`15-drawer`（Usage 堆叠布局、那一行高亮、抽屉里是这个 session 的 Conversation、Copy resume 只有图标、头部末尾有 ✕）、`16-jump-session`（会话表选中了它）、`18-empty`（没有抽屉）；再跑 `make screenshot-detail` 看会话表详情头部的 Copy resume 只有图标
- 真点击（照 AGENTS.md「验收流程」，每次点击前用 `winid.swift --at` 确认点到的是本应用的窗口）：在 Usage 里点行打开抽屉，悬停标题出现 `Show in session table` 提示，点标题跳到会话表。验收完 kill 掉 app。通过后删掉本条

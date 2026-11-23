# Next up

> 接下来要做的事，按时间排。做完一项就删掉，结果记到条目指定的 kb 文档，这里不留记录。

## 下一次发版时：验证每日自动检查的真实升级

- 来源：2026-10-28 发布 1.0.0（`kb/docs/release.md`「发布后验收」）
- 在一台装着 1.0.0 的机器上（通过 brew 或 dmg 安装，不是测试副本）照常使用，不手动「Check for Updates…」。发出下一版后，等 Sparkle 的每日检查自然触发：切回 app 时出现更新提示（app 在后台时 Sparkle 会等你切回来才弹），确认安装后重启，About 显示新版本。通过后删掉本条，结果记进 `kb/docs/release.md`

## 下次改界面布局时：校对 `screenshot-clicks.sh` 的坐标

- 来源：2026-11-17 usage-p4-drill 发现（`kb/sessions/2026-11-16-usage-p4-drill.md`「交给协调者（r1）」）
- 第 3 期在工具栏加了 `Sessions | Usage` 切换后，脚本里写死的 x 坐标就偏了：现在 Project 在 164–270、Updated 在 381–523、Kind 在 529–614，脚本点的却是 54 / 274 / 383。要真点击才能校对，照 AGENTS.md「验收流程」的点击规则做。校对完删掉本条

## Codex 用量入账（P3）对账通过后：恢复 `mac-dev-cleanup` 的 codex 删除

- 来源：2026-11-23 review Codex 接入 plan（`kb/plans/2026-11-23-codex-integration/usage-cache.md`「风险与待定」）。Codex 的逐响应用量只在 rollout 里，线程被 `codex delete` 后就没有了，而 ASM 还没有把 Codex 用量写进账本。所以每天 06:00 的清理任务暂时带着 `--codex-delete-days 36500`，只压缩不删除
- 恢复：删掉 `~/Code/scripts/skills/systools/launchd/com.reorx.mac-dev-cleanup.plist` 里 `ProgramArguments` 的这两个参数和上面的注释，然后 `launchctl bootout gui/$(id -u)/com.reorx.mac-dev-cleanup`、`launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.reorx.mac-dev-cleanup.plist`。`launchctl print gui/$(id -u)/com.reorx.mac-dev-cleanup` 的 arguments 应只剩脚本路径；`mac-dev-cleanup --only codex --dry-run` 应重新列出待删的会话。在 scripts 仓库提交
- 恢复前先确认真实数据已入账：待删会话的响应都在 `usage-ledger-codex.sqlite` 里。做完删掉本条，并勾掉 `usage-cache.md`「实施与验证」的最后一步

## 屏幕解锁后：Usage 抽屉的实机验收（截图和真点击）

- 来源：2026-11-19 Usage 抽屉（`kb/docs/app-architecture.md`「Usage 抽屉」）。实现和测试都已做完，导览的逻辑判定全过（`drawer`、`jump-session`、`empty` 的状态行和日志），但没能 `Read` 截图看版面，也没能真点击。第一次跑时屏幕锁着；`wake-screen` 之后屏幕是亮的、没锁（`capture_ready=1`），`screencapture` 仍然报 `could not create image from display`（连整屏都不行，关掉沙箱也一样）：Vibench 派出来的 agent 进程链是 `vibench-dispatcher` → `claude`，它没有「系统设置 › 隐私与安全性 › 屏幕录制」的权限，`CGPreflightScreenCaptureAccess()` 为 false
- 在用户自己的终端里（那个终端有屏幕录制权限）跑，或给 `vibench-dispatcher` 授权后让 agent 跑：`ASM_DB=$PWD/tmp/2026-11-19-usage-drawer/data/index.sqlite SHOT_DIR=$PWD/tmp/2026-11-19-usage-drawer/screenshots make screenshot-usage-view`（`data/` 里的索引和账本副本还在；过期了就按 `kb/docs/gpui-kit-guide.md` 重新备份）。逐张 `Read`：`15-drawer`（Usage 堆叠布局、那一行高亮、抽屉里是这个 session 的 Conversation、Copy resume 只有图标、头部末尾有 ✕）、`16-jump-session`（会话表选中了它）、`18-empty`（没有抽屉）；再跑 `make screenshot-detail` 看会话表详情头部的 Copy resume 只有图标
- 真点击（照 AGENTS.md「验收流程」，每次点击前用 `winid.swift --at` 确认点到的是本应用的窗口）：在 Usage 里点行打开抽屉，悬停标题出现 `Show in session table` 提示，点标题跳到会话表。验收完 kill 掉 app。通过后删掉本条

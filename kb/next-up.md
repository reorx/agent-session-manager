# Next up

> 接下来要做的事，按时间排。做完一项就删掉，结果记到条目指定的 kb 文档，这里不留记录。

## 下一次发版前：删掉 1.0 的旧索引，跑从 1.0 升级的测试

- 来源：2026-11-25 Codex 接入完成时，用户决定这次先不发版。`kb/plans/2026-11-23-codex-integration/index.md`「改可重建索引，保留持久账本」一行约定：旧的 `index.sqlite`、`index-cli.sqlite` 在开发期保留（已安装的 1.0 还在用），随多来源版本发布时由新版在首次建好新索引后删除。这段代码还没写：`claude/paths.rs` 的 `LEGACY_INDEX_FILES` 只用来抢救用量，不删文件。本机的两个旧索引已在 P4 验收时手动抢救并删掉（`kb/sessions/2026-11-25-cdx-p4-verify.md`「A 段」），别的装着 1.0 的机器还在
- 发版前要做：新版建好 `index-multi.sqlite` / `index-cli-multi.sqlite`、旧索引的用量抢救成功之后（`meta` 里待抢救的 `legacy_salvage` 行被删掉、没有报错），删掉同目录对应的旧索引（含 `-wal`、`-shm`），写行为测试；`make test-release` 加一个从 1.0 升级的用例（1.0 的索引和账本在，升级后用量不丢、旧文件被删、Codex 持久库新建）。如果到时 agy 接入也已完成，用例里带上三种来源
- 同时决定 app 和 `asm` 的索引是否在这一版合并（2026-11-25 用户决定：开发期不合并，`asm` 随 app 发布时再合并）

## agy 接入 P4 签收后：撤掉 dev-space 对冻结副本的 protect

- 来源：2026-11-26 用户决定（agy 协调记录决定 27）。每日 06:00 的 `mac-dev-cleanup` 会按 `tmp-db-copies` 规则删 `tmp/` 下的 `.db` / `.sqlite`，冻结副本被删过一次，所以在 `~/Code/scripts/skills/systools/config/dev-space.toml` 的 `[projects.agent-session-manager]` 加了 `protect`（`~/Code/scripts` 提交 `34ec09b`），保护 `tmp/2026-11-25-agy-integration/agy-base/fz`、`tmp/2026-11-23-codex-integration/cdx-p0-base/frozen`、`tmp/2026-11-23-codex-integration/cdx-p1-verify/codex-fz`
- 代价：这几个任务目录也不会被 `tmp-evidence-archive` 归档到 LaCie。agy P4 签收、冻结副本不再用作对比基准后，删掉这一项 `protect`（提交到 `~/Code/scripts`），删掉本条

## 下一次发版时：验证每日自动检查的真实升级

- 来源：2026-10-28 发布 1.0.0（`kb/docs/release.md`「发布后验收」）
- 在一台装着 1.0.0 的机器上（通过 brew 或 dmg 安装，不是测试副本）照常使用，不手动「Check for Updates…」。发出下一版后，等 Sparkle 的每日检查自然触发：切回 app 时出现更新提示（app 在后台时 Sparkle 会等你切回来才弹），确认安装后重启，About 显示新版本。通过后删掉本条，结果记进 `kb/docs/release.md`

## 下次改界面布局时：校对 `screenshot-clicks.sh` 的坐标

- 来源：2026-11-17 usage-p4-drill 发现（`kb/sessions/2026-11-16-usage-p4-drill.md`「交给协调者（r1）」）
- 第 3 期在工具栏加了 `Sessions | Usage` 切换后，脚本里写死的 x 坐标就偏了：现在 Project 在 164–270、Updated 在 381–523、Kind 在 529–614，脚本点的却是 54 / 274 / 383。要真点击才能校对，照 AGENTS.md「验收流程」的点击规则做。校对完删掉本条

## 屏幕解锁后：Usage 抽屉的实机验收（截图和真点击）

- 来源：2026-11-19 Usage 抽屉（`kb/docs/app-architecture.md`「Usage 抽屉」）。实现和测试都已做完，导览的逻辑判定全过（`drawer`、`jump-session`、`empty` 的状态行和日志），但没能 `Read` 截图看版面，也没能真点击。第一次跑时屏幕锁着；`wake-screen` 之后屏幕是亮的、没锁（`capture_ready=1`），`screencapture` 仍然报 `could not create image from display`（连整屏都不行，关掉沙箱也一样）：Vibench 派出来的 agent 进程链是 `vibench-dispatcher` → `claude`，它没有「系统设置 › 隐私与安全性 › 屏幕录制」的权限，`CGPreflightScreenCaptureAccess()` 为 false
- 在用户自己的终端里（那个终端有屏幕录制权限）跑，或给 `vibench-dispatcher` 授权后让 agent 跑：`ASM_DB=$PWD/tmp/2026-11-19-usage-drawer/data/index.sqlite SHOT_DIR=$PWD/tmp/2026-11-19-usage-drawer/screenshots make screenshot-usage-view`（`data/` 里的索引和账本副本还在；过期了就按 `kb/docs/gpui-kit-guide.md` 重新备份）。逐张 `Read`：`15-drawer`（Usage 堆叠布局、那一行高亮、抽屉里是这个 session 的 Conversation、Copy resume 只有图标、头部末尾有 ✕）、`16-jump-session`（会话表选中了它）、`18-empty`（没有抽屉）；再跑 `make screenshot-detail` 看会话表详情头部的 Copy resume 只有图标
- 真点击（照 AGENTS.md「验收流程」，每次点击前用 `winid.swift --at` 确认点到的是本应用的窗口）：在 Usage 里点行打开抽屉，悬停标题出现 `Show in session table` 提示，点标题跳到会话表。验收完 kill 掉 app。通过后删掉本条

---
created: 2026-10-28
tags: [release, signing, notarization, sparkle, homebrew, ci]
---

# 发布

> 写给要发新版本、排查发布失败、或在新机器上本地出包的人。通用流程见 `~/.claude/skills/macos-app-release/`（本项目不是 Xcode 项目，脚本从它的模板改写而来，差异见文末）；Apple 凭据的权威说明在 `~/Sync/apple-developer/AGENTS.md`。

用户安装：

```sh
brew install --cask reorx/tap/agent-session-manager
```

或从 [Releases](https://github.com/reorx/agent-session-manager/releases) 下载 `AgentSessionManager-<version>.dmg`。只支持 Apple Silicon，macOS 14 及以上。

## 发一个版本（标准流程）

**什么时候发**：每个功能验收通过、提交之后，都公开发一个正式版，并装到本机。用户日常用的是装好的版本，不是 `make dev`。以后在新会话里说「发布新版本」，读这一节照做即可。

**版本号**：`MAJOR.MINOR.PATCH`，不带 `v`。有新功能升 minor（1.1.0），只有修复升 patch（1.1.1），major 只在不兼容时升。发版的 agent 看上次 tag 以来的提交（`git log $(git describe --tags --abbrev=0)..HEAD --oneline`）判断，并在报告里写出升了哪一位和理由。版本号只来自 tag，构建号取 CI 的 run number，Cargo.toml 的 `version` 与产品版本无关。

**写 notes**：英文，写给用户看（Release 页的「What's new」），一个标题句加几条要点，只写用户感知得到的变化，不写内部重构。存成文件，例如 `tmp/<date>-release/notes.md`。它会成为附注 tag 的说明；CI 把它放在 Release 正文最前面，下面接安装说明和 GitHub 生成的提交列表。notes 为空时脚本拒绝发版。

**命令**（在 master、工作区干净、测试已过的情况下）：

```sh
make release VERSION=1.1.0 NOTES=tmp/2026-12-01-release/notes.md DRY_RUN=1   # 先只检查，打印步骤，什么都不改
make release VERSION=1.1.0 NOTES=tmp/2026-12-01-release/notes.md             # 真发
```

没设 `NOTES` 又在终端里跑时，脚本会打开 `$EDITOR` 让你写；agent 一律用 `NOTES=`。脚本在 `scripts/release/publish.sh`，参数都是环境变量：`VERSION`、`NOTES`、`DRY_RUN`。

**每一步做什么**（总共约 25 到 30 分钟，大部分在等 CI）：

| 步骤 | 做什么 | 耗时 |
|---|---|---|
| 1 检查 | 在 master；工作区干净（被 ignore 的不算）；和 origin 同步（只能领先）；版本号格式对且高于最新 tag；tag 还不存在；notes 非空；`gh` 已登录；`brew` 里 `reorx/tap` 已 tap 且已 trust。全部检查完一起报，每条失败都写了怎么修 | 几秒 |
| 2 打 tag | 附注 tag（说明是 notes），`git push --atomic origin master vX.Y.Z`：tag 一推，CI 就开始 | 几秒 |
| 3 等 CI | 找到这个 tag 的 release workflow run，每 20 秒查一次。失败时打印 run 链接和失败的步骤 | 20 到 25 分钟 |
| 4 核对 | Release 上有 dmg、`SHA256SUMS`、`appcast.xml`；homebrew job 成功；tap 里 cask 的版本等于这次的版本 | 几秒 |
| 5 装到本机 | 安装版在运行就先让它退出（给它的 bundle id 发 Apple Event `quit`，等于菜单 Quit，也是 cask 的 `uninstall quit` 用的办法；不发按键）；`brew update`；没装过 `brew install --cask reorx/tap/agent-session-manager`，装过 `brew upgrade --cask --greedy reorx/tap/agent-session-manager`；再核对 `/Applications/Agent Session Manager.app` 的版本、`spctl` 显示 `source=Notarized Developer ID`、`codesign --verify --deep --strict` | 约 1 分钟 |
| 6 启动 | `open -a` 打开安装版，确认进程起来。**会弹出窗口**，所以只在真发版时做，dry-run 和测试都不做 | 几秒 |
| 7 装 `asm` | 在 tag 对应的提交上 `ASM_REQUIRE_FONTS=1 make install-cli`，重装 `~/.local/bin/asm`，确认它是新写的 | 约 1 分钟 |
| 8 总结 | 版本、构建号、Release 链接、安装位置、`asm` 路径，和下面要做的事 | |

用户的数据目录不动：安装版独占 `~/Library/Application Support/dev.reorx.AgentSessionManager/`；开发版（`make dev`、`make asm`、截图命令）用 `…AgentSessionManager.dev/`，所以发版装上后，开发版和安装版互不影响。

**失败了怎么办**：先看脚本打印的 run 链接和失败的步骤，再看文末「失败了怎么办」一节。脚本停在哪一步，前面的步骤已经做完，不会回滚：

- 第 1 步失败：什么都没改，照提示修了再跑。
- 第 2 步 push 失败：tag 只在本地，按提示重推或 `git tag -d vX.Y.Z`。
- 第 3 步 CI 失败：按下面「失败了怎么办」处理（重跑、或删 tag 重打）。**只有 homebrew job 失败**时，在 Actions 页面 Re-run failed jobs，然后重跑第 4 步以后：因为 tag 已存在，`make release` 会拒绝，手动做 `brew update && brew upgrade --cask --greedy reorx/tap/agent-session-manager`，再 `ASM_REQUIRE_FONTS=1 make install-cli`。
- 第 5 步之后失败（装不上、版本不对、Gatekeeper 不认）：Release 已经发布，不要重打 tag。看 `brew` 的输出，修好后手动完成剩下的步骤。发布后发现问题发新的 patch 版本。

**发版后要更新**：

1. 在下面「发版记录」表里加一行（版本、日期、构建号、主要内容），脚本总结里有构建号。
2. 删掉 `kb/next-up.md` 里这次发版已经办完的条目，结果记进对应文档。
3. 提交（`git add kb/docs/release.md kb/next-up.md`），下次发版时一起 push。
4. 在 `AGENTS.md` 的「当前状态」里，只在发版带来了新的事实（比如首个多来源版本）时改一句。

### 发版记录

| 版本 | 日期 | 构建号 | 主要内容 |
|---|---|---|---|
| v1.0.0 | 2026-10-28 | 2 | 首个公开版：会话表、搜索、详情、费用、收藏、Sparkle 更新，只含 Claude Code |
| v1.1.0 | 2026-12-01 | 4 | 首个多来源版本：Codex、Antigravity CLI 与 Claude Code 混排，三种来源都能阅读、搜索、收藏、计费；常驻菜单栏与 Usage 视图；`asm` CLI（从源码装）；从 1.0 升级时删掉旧索引。第一次跑（构建号 3）因 CI 上的 `make test-dev` 失败，删 tag 重发 |
| v1.2.0 | 2026-12-01 | 5 | 缓存快过期提醒第 1 期：Claude Code 会话的 1 小时缓存剩 10 分钟时发通知，菜单栏 `⏳N` 与 Warm Caches，点击跳回 herdr pane 或会话表。验收后修的两项没有实机复验（用户决定） |
| v1.3.0 | 2026-12-02 | 6 | Sessions 在 Kind 旁新增独立的 Favorites only 开关。Sessions 和 Usage 的 Kind 菜单首项 Select all 可一次勾选当前菜单的全部类别。 |
| v1.4.0 | 2026-12-07 | 7 | 每周周报：`asm report`、Usage 工具栏与菜单栏入口、默认开启的周五 17:30 提醒（提醒链路没有实机验证过）。首个内嵌字体的版本 |
| v1.4.1 | 2026-12-21 | 8 | 补齐 GPT-6.3 Astra 历史估价和 Cost 换算，失效的缓存提醒自动撤回（尚未实机验收），`asm git` 关联提交与会话并在本地存档。 |

## 产物

`make build-release` 产出 `<cargo target>/release/Agent Session Manager.app`：

```
Contents/
  Info.plist                       bundle-app.sh 写入：版本、bundle id、图标、Sparkle 配置
  MacOS/agent-session-manager      cargo build --release 的二进制（arm64）
  Resources/AppIcon.icns           assets/icon/AppIcon.icns
  Frameworks/Sparkle.framework     Sparkle 2.10.0 官方发布包里的 framework
```

- bundle id `com.reorx.agent-session-manager`；数据目录沿用 `~/Library/Application Support/dev.reorx.AgentSessionManager/`（`directories` crate 算出来的，与 bundle id 无关，没有迁移）
- 只有 hardened runtime，没有 entitlements：不沙盒，不用 JIT，只读写普通文件
- dmg 文件名用 `AgentSessionManager-<version>.dmg`：GitHub 会把 Release 资源名里的空格换成点，所以不能用带空格的 app 名
- 所有名字、最低系统、架构、Sparkle 公钥集中在 `scripts/release/config.sh`；workflow 的 `env` 重复了 `DMG_NAME` 和 `CASK_TOKEN`

## 周报字体

周报 HTML（`asm report`，core `report/`）内嵌 Inter 和 JetBrains Mono（latin 子集的可变字重 woff2，SIL OFL 1.1），打开时不联网。中文用系统的苹方，不内嵌。

- 字体文件和 base64 不进 git。`scripts/fetch-fonts.sh`（`make fonts`）按固定版本的 URL 和 sha256 下载到 `assets/fonts/vendor/`（已 gitignore）；文件已在且校验一致时不联网。换版本要同时改脚本里的版本号和四个 sha256
- `crates/core/build.rs` 把它们连同版权与 OFL 全文写成 `@font-face` CSS，编进二进制（app 和 `asm`）
- 没有字体时开发构建和测试照常通过（`cargo:warning`，报告用系统字体）；`ASM_REQUIRE_FONTS=1` 时构建失败。`make build-release`（CI 和 `release-local` 都经过它）和 `publish.sh` 装 `asm` 的那一步设了它，所以发出去的版本一定带字体
- `make build` / `dev` / `asm` / `install-cli` / `release-bin` / `test` 会先下载（失败只提示）；直接跑 `cargo build` 不会下载

## CI 流程

`.github/workflows/release.yml` 有两个 job：

**release**（macos-15，arm64）
1. mise 装 `mise.toml` 里的 Rust，`make setup` 补 Metal Toolchain，`Swatinem/rust-cache` 缓存 `target/`
2. `make test`（先下载周报字体）与 `make test-release`。`make test-dev` 不在 CI 跑：它测的是开发用的脚本，不影响发出去的 app；而且它复制 `/bin/sleep` 当替身进程，在 CI 的 macOS 机器上替身一启动就被系统杀掉（v1.1.0 第一次发版就是因此失败的），只在本机跑
3. 临时 keychain 导入 Developer ID Application 证书
4. `make build-release VERSION=<tag> BUILD_NUMBER=<run number>`：`scripts/fetch-fonts.sh` → `ASM_REQUIRE_FONTS=1 cargo build --release` → `bundle-app.sh` 拼 .app → `sign-app.sh` 由内到外重签全部嵌套代码（主程序和 Sparkle 的 Autoupdate、Updater.app、两个 XPC 服务、framework）→ `verify-app.sh` 逐个自查 Developer ID、hardened runtime、时间戳、无 `get-task-allow`，另查主程序含 arm64
5. `make notarize-app dmg notarize`，公证两轮：
   - app 打 zip 公证，票据钉进 app。Homebrew 装的是从 dmg 里拷出来的 app，只钉 dmg 的话装好的 app 没票据，离线首次启动会被 Gatekeeper 拦
   - 用已带票据的 app 打 dmg → 签 dmg → 公证 → staple → 终验：挂载后对 app 评估要求 `source=Notarized Developer ID`，且 app 自带票据
6. staple 之后算 `SHA256SUMS`，`make appcast` 对最终 dmg 签名并生成 `appcast.xml`
7. 上传 artifact，在本仓库创建 Release（正文依次是附注 tag 的说明「What's new」、安装说明、自动生成的变更列表；tag 不是附注 tag 或说明为空，第 1 步就失败，不等到构建完。`release-notes.sh <tag>` 拼前两段，`test-release.sh` 测它），附件是 dmg、`SHA256SUMS`、`appcast.xml`

**homebrew**（ubuntu，只在 tag 触发时跑）
1. 从刚发布的 Release 下载 dmg 与 `SHA256SUMS` 并核验
2. `scripts/release/render-cask.sh` 生成 `Casks/agent-session-manager.rb`
3. 拒绝降级（tap 里已有更高版本就失败），用 deploy key 推到 `reorx/homebrew-tap`

`workflow_dispatch` 手动触发只跑 release job 到 artifact 为止（版本 0.0.0），不发 Release、不动 tap，用来验证链路。

耗时（2026-10-28，run #1，缓存为空）：release job 约 15.5 分钟，其中测试 8 分钟（debug 构建）、Release 构建 5.5 分钟、两轮公证约 1 分钟。仓库公开，Actions 分钟不计费。

Homebrew 7 默认只加载 trust 过的第三方 tap，新机器上先 `brew trust --tap reorx/tap`。cask 声明了 `auto_updates true`，`brew outdated` 和普通 `brew upgrade` 会跳过它，日常走应用内更新。要用 Homebrew 主动升级：

```sh
brew update
brew upgrade --cask --greedy reorx/tap/agent-session-manager
```

## Sparkle 应用内更新

- app 不链接 Sparkle，`crates/app/src/updater.rs` 在启动时用 `NSBundle` 加载 `Contents/Frameworks/Sparkle.framework`，再用 `objc2` 创建 `SPUStandardUpdaterController`。裸跑的 debug 二进制和测试没有这个 framework，就没有更新器，菜单里也没有「Check for Updates…」
- 应用菜单：About Agent Session Manager（系统标准面板，显示版本和构建号）、Check for Updates…（Sparkle 自己的窗口）
- 配置都在 Info.plist（`bundle-app.sh` 写入）：feed 为 `https://github.com/reorx/agent-session-manager/releases/latest/download/appcast.xml`；每天检查一次（`SUScheduledCheckInterval` 86400）；不静默安装（`SUAutomaticallyUpdate` / `SUAllowsAutomaticUpdates` 为 false），由用户点安装并重启
- appcast 每次只有当前正式版一项，下载地址是版本化的 `releases/download/v<version>/AgentSessionManager-<version>.dmg`
- Sparkle 的「Install and Relaunch」通过 `NSApp terminate:` 退出，和菜单 Quit 走同一条路（GPUI 的 `applicationWillTerminate:` 回调）
- 本地测试可以换 feed：`FEED_URL` 改 Info.plist 的 `SUFeedURL`，`DOWNLOAD_URL` 改 appcast 的下载地址
- 首次启动（偏好里没有 `SULastCheckTime`）就会自动检查，不等一天（2026-10-28 实测）
- **定时检查发现更新时，app 不在前台就不弹提示**，等用户下次切回 app（`NSApplicationDidBecomeActive`）才显示。这是 Sparkle 对普通 app 的设计（`SPUStandardUserDriver.m` 2.10.0 第 270 行附近："For regular applications, we will show the update alert when the user comes back to the app"）；app 在前台且刚启动时会立即显示。所以从后台 shell 启动的测试实例（抢不到焦点）看不到启动时的提示，偏好里却已有 `SULastCheckTime` 和 `NSWindow Frame SUUpdateAlert2`。测试时用菜单「Check for Updates…」，或者让 app 到前台
- 「Install and Relaunch」后 Sparkle 重启的进程不继承启动时的环境变量，`ASM_DB` / `ASM_STATE` 会丢，重启后的 app 用的是真实索引

### 不打 tag 测更新流程

改了 `updater.rs`、Info.plist 的 Sparkle 键或 Sparkle 版本时，先在本机走一遍，再发正式版。已发布的版本更新器坏了，装了它的人就收不到后续更新。脚本在 `tmp/2026-10-28-release/e2e-setup.sh`（tmp 不入库，做法如下）：

1. `make build-release VERSION=0.9.0 BUILD_NUMBER=1 FEED_URL=http://127.0.0.1:8765/appcast.xml`，把产物 `ditto` 到临时目录作为旧版
2. `make release-local VERSION=0.9.1 BUILD_NUMBER=2 FEED_URL=… DOWNLOAD_URL=http://127.0.0.1:8765/AgentSessionManager-0.9.1.dmg`，把 dmg 和 `appcast.xml` 拷到 feed 目录，`python3 -m http.server 8765 --bind 127.0.0.1 --directory <feed 目录>`
3. 先备份 `~/Library/Application Support/dev.reorx.AgentSessionManager/state.json`，再带 `ASM_DB` / `ASM_STATE` 启动旧版。有更新提示后点 Install Update → Install and Relaunch（Sparkle 的窗口用 AX 点，不发按键：`osascript -e 'tell application "System Events" to click button "Install Update" of window "Software Update" of (first process whose unix id is <pid>)'`），核对同一路径的 Info.plist 变成 0.9.1 (2)、About 面板显示 0.9.1 (2)、再「Check for Updates…」提示 up to date。「Ready to Install」刚出现时立即点 Install and Relaunch 可能不生效（实测一次），没退出就再点一次
4. 清理：按 PID 结束测试进程，恢复 `state.json`，`defaults delete com.reorx.agent-session-manager`，删 `~/Library/Caches/com.reorx.agent-session-manager` 和 `~/Library/HTTPStorages/com.reorx.agent-session-manager`，停掉 feed 服务

密钥：

- 私钥备份在 `~/Sync/apple-developer/sparkle/agent-session-manager_ed25519.key`（600），同一把在登录钥匙串里，account 为 `agent-session-manager`；CI secret 是 `SPARKLE_ED_PRIVATE_KEY`
- 公钥写在 `scripts/release/config.sh` 的 `SPARKLE_PUBLIC_KEY`
- **永远不要重新生成**：已安装的版本只接受这把钥匙签的更新，丢了或换了，它们就再也收不到更新。重配 secret 用 skill 的 `setup-secrets.sh --sparkle`，它只会复用备份

## secrets

| Secret | 内容 |
|---|---|
| `CERT_P12` | Developer ID Application 证书 + 私钥的 p12，base64 |
| `CERT_P12_PASSWORD` | p12 密码 |
| `APPLE_TEAM_ID` | Team ID |
| `ASC_PRIVATE_KEY` | App Store Connect API key（Developer 角色）p8，base64 |
| `ASC_KEY_ID` / `ASC_ISSUER_ID` | 上面那把 key 的 ID 与 Issuer |
| `TAP_DEPLOY_KEY` | `reorx/homebrew-tap` 上标题为 `release: reorx/agent-session-manager` 的可写 deploy key 的私钥 |
| `SPARKLE_ED_PRIVATE_KEY` | Sparkle EdDSA 私钥（导出文件原样，不再次 base64） |

全部由 skill 脚本一次配好（可重复执行，deploy key 会轮换，Sparkle 密钥只复用）：

```sh
~/.claude/skills/macos-app-release/scripts/setup-secrets.sh --repo reorx/agent-session-manager --sparkle --cask-token agent-session-manager
```

## 本地出包

```sh
make build-release     # .app：下载周报字体、cargo build、拼 bundle、签名、自查
make notarize-app      # 公证 app 并钉票据（凭据从 ~/Sync/apple-developer/secrets.env 读）
make dmg               # → dist/release/AgentSessionManager-<version>.dmg
make notarize          # 签 dmg + 公证 + staple + 终验
make appcast           # 对最终 dmg 签名，生成 dist/release/appcast.xml（默认用私钥备份文件，不弹钥匙串）
make release-local     # 以上步骤连跑，不上传、不改 tap
make release-local VERSION=0.9.0 BUILD_NUMBER=1   # 指定版本号和构建号
make test-release      # 发布脚本的行为测试，不碰钥匙串、网络和签名（含周报字体缺失时发版构建失败）
```

需要本机钥匙串里有 Developer ID Application 证书和 `~/Sync/apple-developer/secrets.env`。产物在 `dist/release/`（`release-local` 会先清空 `dist/release/`）。

## 发布后验收

确认两个 CI job 都成功后，核对 Release 上有 dmg、`SHA256SUMS`、`appcast.xml`，tap 里 cask 的版本和 sha256 与 Release 一致。

用户安装通道：`brew fetch --cask reorx/tap/agent-session-manager` 验下载，再 `brew install --cask --appdir=<临时目录> reorx/tap/agent-session-manager` 安装；`spctl -a -t execute -vv <app>` 应显示 `source=Notarized Developer ID`，`syspolicy_check distribution <app>` 应通过。清理前先 `pgrep -fl "Agent Session Manager.app"`，有别的实例在跑就不要 `brew uninstall`（cask 的 `uninstall quit` 会按 bundle ID 把它也退出），直接删临时 app 和 `$(brew --prefix)/Caskroom/agent-session-manager`。

v1.0.0（2026-10-28，run #2，构建号 2）按本节全部做过：Release 三个文件齐全，cask 的 sha256 与 `SHA256SUMS` 一致，`brew audit --cask` 无报错，brew 装到临时目录后 Gatekeeper 与 `syspolicy_check` 通过；分发核对全过；本地 0.9.0（构建号 1）从真实 feed 升到 1.0.0 (2)，升级后的 app 带票据，About 显示 1.0.0 (2)。核对脚本与截图在 `tmp/2026-10-28-release/`（`verify-dist.sh`、`real-feed/shots/`）。

Sparkle 的分发核对：下载 Release 上的三个文件，核对 appcast 的版本、构建号、长度、版本化下载地址，用备份密钥跑 `sign_update --verify <dmg> <signature>`，确认 `releases/latest/download/appcast.xml` 与本次 Release 的 appcast 字节一致、安装包的 `SUPublicEDKey` 与 `config.sh` 一致。这些只证明分发链路；真实更新要用同 bundle id、同公钥、同 feed 的低版本（`make build-release VERSION=0.9.0 BUILD_NUMBER=1`）在临时目录运行，从真实 feed 完成发现 → 下载 → 安装 → 重启。每日自动检查要等装着上一正式版的机器自然触发，登记在 `kb/next-up.md`。

## 失败了怎么办

- **只有 homebrew job 失败**（deploy key 失效、tap 冲突）：修好后在 Actions 页面 Re-run failed jobs。它只读已发布的 Release，不会重新签名公证
- **release job 失败**：看日志里的步骤。公证被拒时脚本会自动打印 `notarytool log`。瞬态网络问题先重跑原 run；需要改代码时，修好后删掉 tag 重打：`git push --delete origin vX.Y.Z && git tag -d vX.Y.Z`，前提是 Release 还没建出来
- **stapler 报 Error 68 / network connection was lost**：`notarize.sh` 已重试 5 次；仍失败就重跑原 run
- Release 已存在时发布步骤失败，不使用 `--clobber`。发布后修复发新版本，不替换已发布字节：cask 的 sha256 和 Sparkle 签名都绑定旧文件

## 从 1.0 升级

多来源版本第一次启动：建新索引 `index-multi.sqlite`，把 1.0 的 `index.sqlite` 里账本还没有的用量抢救进账本，成功后删掉 `index.sqlite`（含 `-wal`、`-shm`、`-journal`）；抢救失败会保留旧文件，下次打开再试，旧文件读不了（不是数据库）时放弃抢救也不删。`asm` 的 `index-cli.sqlite` 同理。Codex、agy 的持久库在第一次扫描时新建。行为测试：`crates/core/tests/upgrade_from_1_0.rs`（由 `make test-release` 跑）。app 和 `asm` 的索引这一版不合并（`asm` 还没打进 app）。

## 与 skill 模板的差异

- 没有 XcodeGen / xcodebuild：`bundle-app.sh` 拼 bundle，Info.plist 由它生成；没有 `Config/Release.xcconfig`，签名全在 `sign-app.sh`
- 只出 arm64：`verify-app.sh` 查 `config.sh` 的 `ARCHS`，不查 Universal
- Sparkle 不走 SPM，用 `sparkle-tools.sh` 下载的官方 tar 包里的 framework；Swift 的 `UpdateController` 换成 `updater.rs`，没有 Debug 专用 delegate（Debug 二进制根本没有 Sparkle）
- 名字从 `config.sh` 读，不靠 apply-templates 替换占位符；dmg 名与 app 名分开
- 仓库公开，cask 只有普通 URL，没有私有仓库分支

## 相关文件

- `.github/workflows/release.yml`
- `scripts/release/`：`config.sh`、`bundle-app.sh`、`list-code.sh`、`sign-app.sh`、`verify-app.sh`、`make-dmg.sh`、`notarize.sh`、`render-appcast.sh`、`sparkle-tools.sh`、`render-cask.sh`、`release-notes.sh`、`publish.sh`（`make release`）、`version.sh`、`test-release.sh`
- `scripts/dev/`：开发版的数据目录（`env.sh`）、`make run` 只杀开发二进制（`kill-dev-app.sh`）、`run-app.sh`、`asm.sh`、行为测试 `test-dev.sh`
- `crates/app/src/updater.rs`
- `scripts/fetch-fonts.sh`、`crates/core/build.rs`：周报字体
- `Makefile`：`release`（发版）/ `test-dev` / `build-release` / `notarize-app` / `dmg` / `notarize` / `appcast` / `test-release` / `release-local`

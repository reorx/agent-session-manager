---
created: 2026-12-01
tags:
  - release
  - dev-data
  - homebrew
  - scripts
---

# 固定发版流程：一条命令发版并装到本机，开发版数据与安装版分开

## 概要

用户每天用这个应用，要求每个功能验收后都公开发版并装进 `/Applications`。本次做了四件事：`make release VERSION=x.y.z` 一条命令走完检查、打附注 tag、等 CI、核对 Release 与 cask、brew 安装、核对签名、启动、重装 `asm`（支持 `DRY_RUN=1`）；第一次多来源发版的前置工作（新索引抢救成功后删除 1.0 的旧索引，加从 1.0 升级的用例）；开发版改用独立数据目录，`make run` 只杀开发二进制；`kb/docs/release.md` 开头改成标准流程并加发版记录表。没有 push、没有打 tag、没有启动 app。`make release-local` 跑通（3 分 49 秒，公证通过）。

## 修改的文件

- `crates/core/src/index/db.rs`：抢救成功后删除旧索引及 `-wal` / `-shm` / `-journal`（`delete_old_index`）；失败、旧文件读不了时保留
- `crates/core/tests/ledger.rs`、`common/mod.rs`、`upgrade_from_1_0.rs`：旧索引相关测试改成新行为；`SCHEMA_9_SUBSET` 移到 common；新增从 1.0 升级的用例（三种来源）
- `scripts/release/publish.sh`、`version.sh`：发版脚本与版本比较；`release-notes.sh <tag>` 拼 What's new；`config.sh` 的 `DESC` 涵盖三种来源，新增 `TAP`、`TAP_REPO`
- `scripts/release/test-release.sh`：版本、发版前检查的各种失败、dry-run 无副作用、整条流程（用 gh / brew / make 的替身）、notes 拼装、从 1.0 升级
- `scripts/dev/env.sh`（开发数据目录与种子账本）、`kill-dev-app.sh`、`run-app.sh`、`asm.sh`、`test-dev.sh`；五个读真实索引的截图脚本 source `env.sh`
- `Makefile`：只当入口。原 `release`（app 的 release 二进制）改名 `release-bin`，新增 `release`、`test-dev`
- `.github/workflows/release.yml`：tag 起跑就检查并拼 notes（重新 fetch 附注 tag），发布步骤用它；测试步骤加 `make test-dev`
- `kb/docs/release.md`、`AGENTS.md`、`README.md`：标准流程、发版记录、开发数据目录、`make release`

## 注意事项

- `actions/checkout` 把附注 tag 取成指向提交的引用，tag 说明会丢，所以 workflow 先 `git fetch --force origin refs/tags/<tag>:refs/tags/<tag>`。这一步没法在本地真跑，第一次发版时看 CI 日志确认
- 读 WAL 模式的账本做种子，会在真实目录留下空的 `-wal` / `-shm`（`-readonly` 反而打不开）；它们无害，别的进程打开账本时也会建
- 复制的 `/bin/sleep` 会被 macOS 杀掉，测试里要重新 ad-hoc 签名
- 抢救完成才删旧索引；`legacy_salvage` 的 meta 行和文件删除的先后：先删文件再删 meta，文件删除失败时下次重试（抢救本身幂等）
- 发版时 tag 的说明为空，脚本和 CI 都拒绝

## 遗留问题

- 屏幕录制、真实 brew 安装、真实 CI 里取附注 tag 的行为没法在本地验证，第一次真发版（v1.1.0）时核对
- `kb/next-up.md` 第一条已办完，由协调者删除；`AGENTS.md` 当前状态里「多来源版本还没发布」等发版后再改
- 安装版退出用 Apple Event `quit`；若 app 在常驻菜单栏模式下不响应，脚本会在 10 秒后报错并给出手动步骤

## 相关文档

- [发布](../docs/release.md) — 更新：标准流程、发版记录、从 1.0 升级
- [next-up](../next-up.md) — 依据：第一条「下一次发版前」
- [Codex 接入计划](../plans/2026-11-23-codex-integration/index.md) — 依据：旧索引随多来源版本删除的约定

---
created: 2026-12-21
tags:
  - pricing
  - usage-stats
  - codex
  - agy
  - asm-cli
---

# 模型价格：补上 GPT-6.3 Astra，新模型的价格不用发版就能拿到

> 状态：草稿，等用户确认「方案」里带 ❓ / ⚠️ 的决定。调查用的脚本、取回的目录和比对结果在 `tmp/2026-12-21-dynamic-pricing/`。

## PRD

### 背景

2026-12-12 起，用户的 Codex 改用 `gpt-6.3-astra`。到 12-21，安装版索引里这个模型有 31,160 次调用，全部没有金额：会话表的费用是 `—` 或带 `*` 的部分金额，Usage 里这部分算作未计价。原因是应用的价格表是编译进程序的，里面的 OpenAI 模型只到 `gpt-6.2-astra`。

同样没有价格的还有 agy 的三个模型：

| 模型（agy 的写法） | 调用数 | 公开目录里有没有价格 |
|---|---:|---|
| `gemini-helium-high` | 262 | 有（`gemini-helium`：输入 $1.50、读缓存 $0.075、输出 $7.50） |
| `gemini-flash-worker-agy` | 209 | 没有 |
| `gemini-pro-orchestrator-neon` | 112 | 没有 |

现在每出一个新模型，都要改代码、提升索引版本、发一个新版本，用户装上之后金额才出现。这中间的几天到几周，新模型的用量一直显示为未知。

### 目标

1. 立刻补上 `gpt-6.3-astra` 的价格。
2. 之后应用遇到不认识的模型，自己在后台从公开的价格目录取价格，取到后金额自动出现，不用等新版本。
3. 取不到、形状对不上的价格仍然显示为未知，不猜。

### 功能与交互

**F1 补上 GPT-6.3 Astra（先发一个补丁版本）**

装上新版本后，`gpt-6.3-astra` 的调用按官方 Standard 价计价：输入 $8、读缓存 $0.40、输出 $40（每百万 token），输入超过 272,000 token 的请求输入和读缓存 ×2、输出 ×1.5。会话表、详情、Cost、Usage、菜单栏 Today、周报、`asm` 的金额都跟着补齐。Cost 的「换成别的模型」列表里多一项 GPT-6.3 Astra。

**F2 遇到没有价格的模型，后台自动取**

- 触发：应用扫描完数据，发现有调用的模型没有价格，就在后台去取一次价格目录。不影响扫描、搜索和界面操作。
- 取到了：受影响的会话和 Usage 的金额在几秒内更新，窗口右下角出一条提示，例如 `Price added for gemini-helium (from models.dev)`。不用重启，也不重建索引。
- 目录里也没有这个模型：什么都不显示，金额保持未知。之后隔一段时间再查（第一次隔 24 小时，之后每次翻倍，最长 7 天）。
- 没有网络或请求失败：自动触发的不提示，10 分钟后才允许下一次尝试。
- 目录里有这个模型，但计价方式应用表达不了（见下面「估不了的情况」）：保持未知。

**F3 手动更新**

应用菜单里加一项 `Update Model Prices`，点了立刻取一次，结果在窗口右下角提示，四种之一：

- `Price added for <模型名>`（多个时列出，超过 3 个写数量）
- `Model prices are up to date`
- `No published price yet for <模型名>`（有未计价模型、目录里也没有时）
- `Couldn't update model prices: <原因>`

**F4 看得出价格从哪来**

内置价格是对照官方价格页核实过的，目录价格没有逐个核实。会话的 Cost 页里，用到目录价格的模型下面有一行说明：`Price from models.dev, fetched Dec 21`。表格里的金额不加标记。

**F5 命令行**

`asm prices` 列出当前用到的每个模型的单价和来源（内置或目录、取回日期），以及有调用但没有价格的模型和原因（目录里没有 / 计价方式不支持 / 还没查过）。`asm prices --update` 立刻取一次目录。其他 `asm` 命令读应用取回的同一份价格，自己不联网。

**F6 关掉自动更新**

默认开。可以在数据目录的配置文件里关掉；关掉后应用只用内置价格和已经取回的那份，`Update Model Prices` 和 `asm prices --update` 仍然可以手动取。

**估不了的情况（都显示为未知，不算 $0，也不猜）**

- 内置表和目录都没有的模型。
- 目录里价格是 0 的模型。
- 分档方式应用表达不了的模型：Claude 模型的分档不在 100,000 token、或各项倍数不一致；Gemini 模型带分档；任何模型有两档以上。
- 目录价格的 Claude 模型在快速模式下的调用：目录不给快速模式的倍数。普通调用照常计价，这个会话的金额带 `*`。

**内置价格优先**

内置表里有的模型，永远用内置价格，目录不能覆盖。目录只补内置表没有的模型。之后某个版本把一个模型收进内置表，装上后这个模型改用内置价格。

**联网与隐私**

这是应用除检查更新外第一次主动联网。请求只是下载一份公开的价格目录，不带模型名、用量、会话或任何本机信息，客户端标识是应用名加版本号。

### 不做的事

- 不按调用日期用历史价格：改过价的模型，新旧调用都按当前价格算（现状如此）。
- 不从目录取 Context 窗口大小：窗口仍然来自各家客户端自己的记录和内置表。
- 不让目录价格的模型出现在 Cost「换成别的模型」的列表里（`asm cost --as <模型>` 写全名可以用）。
- 不做用户自己填价格的入口。两个目录里都没有的模型（`gemini-flash-worker-agy`、`gemini-pro-orchestrator-neon`）仍然未知。
- 不做设置页（属于 M5）。
- 目录价格不改账本：账本只存 token，金额显示时现算。

### 验收标准

1. 装上补丁版本后，12-12 以来用 `gpt-6.3-astra` 的 Codex 会话有金额，Usage 的未计价调用数相应减少。
2. 在只有内置价格的数据目录上启动应用，`gemini-helium-high` 的 agy 会话在后台取到价格后金额出现，右下角有提示；整个过程不重建索引，表格不清空。
3. 断网时启动应用：扫描、搜索、金额显示与现在相同，没有报错提示。
4. `gemini-flash-worker-agy` 的金额保持 `—`，24 小时内不再为它发请求。
5. 点 `Update Model Prices`，四种结果各自出现对应的提示。
6. `asm prices` 列出 `gpt-6.3-astra`（内置）和 `gemini-helium`（目录，带日期），以及两个未知模型和原因。
7. 目录里把一个内置模型的价格改成别的数，应用里这个模型的金额不变。
8. 关掉自动更新后，应用启动和扫描都不发请求。
9. 只有内置模型的数据上，应用和 `asm` 的所有金额、文字和 JSON 输出与改动前相同。

## Tech Design

### 方案

价格分两层。底层是编译进程序的内置表（现在的 `pricing.rs`，核实过，带快速模式倍数、两种缓存写入价）。上层是从公开目录取回、存在数据目录里的一份补充价格，只对内置表不认识的模型生效。app 里新开一条后台线程取目录；取回的价格变了，store 线程只重算用到这些模型的会话，不重建索引。分三期：

| 期 | 内容 | 交付 |
|---|---|---|
| P1 补丁 | 内置表加 `gpt-6.3-astra` | 发 v1.4.1 |
| P2 core 与 CLI | 价格簿（内置 + 补充）、目录解析、补充价格文件、按模型重算索引、`asm prices`、对账脚本读补充价格 | 不单独发版；`asm prices --update` 后 app 重启即可用上 |
| P3 app | `asm-prices` 线程、发现未知模型时触发、菜单项、提示、Cost 页来源说明 | 实机验收后发 v1.5.0 |

关键决定：

1. ❓ **目录用 models.dev，不直接用 pi.dev。** 两个都实测过（2026-12-21，`tmp/2026-12-21-dynamic-pricing/compare-catalogs.txt`）：

   | | models.dev `/api.json` | pi.dev `/api/models/providers/<id>` |
   |---|---|---|
   | 性质 | 开源的公开模型数据库，接口就是给第三方用的（据我所知，今天没有重新核对它的许可） | Pi 客户端自己的后端，没有对外承诺 |
   | 和内置表 25 个共有模型比 | 25 个全同 | 24 个同；`gemini-3.8-flash` 是 2026 年内的价（$0.75 / $3.75），内置表和 models.dev 是 2027-01-01 起的价（$1.50 / $7.50） |
   | `gpt-6.3-astra`、`gemini-helium` | 都有，两边数字相同 | 都有 |
   | 分档 | `cost.tiers[].tier.size` | `cost.tiers[].inputTokensAbove` |
   | 大小 | 一个文件 7.3 MB（330 家），gzip 后 775 KB，有 ETag | 三家各一个文件共 58 KB，有 ETag / Last-Modified |
   | 版本 | 不分客户端 | 按 User-Agent 里的 Pi 版本选给哪一版目录（`remote-catalog-provider.js` 的注释）；今天不带 Pi 的标识也给了最新的 |

   选 models.dev 的理由：应用是公开分发的，装出去的二进制改不了，依赖一个明确给第三方用的接口比依赖别人客户端的私有后端稳；pi.dev 按客户端版本给数据，将来格式升级时一个不认识的客户端会拿到什么没有保证。代价是文件大，但只在有未知模型时才取，且有 ETag。备选：(a) 直接用 pi.dev，最小最快，就是用户最初的想法，风险如上；(b) 自己在仓库里维护一份价格文件，由 CI 定时从目录生成，应用只连自己项目的地址，格式自己定、出问题改生成脚本就行，代价是多一套定时任务和托管，目录到应用多一天延迟。目录格式的解析隔在一个模块里，以后换来源或加 (b) 只动这个模块。
2. ❓ **内置表优先，目录只补缺。** 内置表里有按决定写的口径（3.8 Flash 用 2027 年的价，决定 26），目录覆盖它会让金额悄悄变。代价：已有模型官方改价后仍然要发版。备选是目录优先、内置兜底。
3. ⚠️ **应用开始主动联网**，默认开，`config.json` 的 `price_updates: false` 或环境变量 `ASM_NO_PRICE_UPDATE` 关。测试里的应用、任何 autoplay 启动默认关（同周报提醒的做法）。
4. **只有 app 自动取，`asm` 不自动联网。** `asm` 在 Git hook 和别的 agent 的命令里跑，不能等网络；只有 `asm prices --update` 取。app 和 `asm` 读数据目录里的同一份文件。
5. **取目录用系统自带的 `/usr/bin/curl` 子进程**，不加 HTTP / TLS 依赖（现在两个 crate 都没有）。备选 `ureq` + rustls，多一组依赖和编译时间。
6. **价格变了只重算受影响的会话。** 整库重建要 30–40 秒，会清空表格，而 app 常驻、很少重启，等下次启动也不行。重算的结果必须和用同一份价格冷建的索引相同（差分测试）。
7. **价格簿是进程内的一份全局数据**，`pricing::price` / `openai_price` / `agy_price` 的签名不变。这三个函数有约一百处调用，包括 rayon 里的解析，逐层传参改动面太大。约束：只有 app 的 store 线程和 `asm` 的 `main` 能安装补充价格；库里的单元测试不安装，补充价格的行为用显式传入价格簿的纯函数测。
8. ❓ **目录价格的 Claude 模型，快速模式的调用不计价**（目录没有倍数）。备选是按现有四个模型都是 ×2 来推，金额更完整，但是猜的。
9. ❓ **来源只在 Cost 页和 `asm prices` 里说明，表格金额不加标记。** 备选是给目录价的金额加一个记号，要动会话表、Usage、菜单栏、周报四处的金额格式。
10. **目录是不可信输入**：响应上限 32 MB、超时 20 秒；单价必须是有限数、大于 0、不超过 $10,000 / 百万 token；模型名限长度和字符；解析失败、版本不认识的文件都当作没有补充价格，不能让启动或扫描失败。

### 数据变动

- **新文件 `model-prices.json`**，在索引同目录（开发版和安装版各一份，app 与 `asm` 共用），原子写入（临时文件 + rename，同 `config.json`）。只存三家（`openai`、`anthropic`、`google`）归一化后的条目，不存原始目录：

  ```json
  {
    "version": 1,
    "source": "models.dev",
    "etag": "\"cedbe2…\"",
    "fetched_at_ms": 1797818686922,
    "checked_at_ms": 1797818686922,
    "failed_at_ms": null,
    "models": {
      "openai": {
        "gpt-6.3-astra": {
          "input": 8, "output": 40, "cache_read": 0.4, "cache_write": 10,
          "long": { "above": 272000, "input": 16, "output": 60, "cache_read": 0.8, "cache_write": 20 }
        }
      },
      "anthropic": {},
      "google": { "gemini-helium": { "input": 1.5, "output": 7.5, "cache_read": 0.075 } }
    },
    "misses": { "gemini-flash-worker-agy": { "checked_at_ms": 1797818686922, "tries": 1 } }
  }
  ```

  形状表达不了的条目（两档以上等）在写入时就丢掉，记进 `misses` 并带 `reason: "unsupported"`。
- **`config.json`** 加 `price_updates: bool`，缺省为 `true`；现有的 `favorites_dir` 不变，读旧文件不报错。
- **索引 `meta` 表**加一个键 `price_overlay`：这个索引上次重算时用的补充价格（归一化 JSON）。打开索引或补充价格变化时，和当前的比，不同就重算差异涉及的模型，同一个事务里写回。app 的索引和 `asm` 的索引各记各的。
- **`SCHEMA_VERSION`**：P1 提到 30（改了价格），P2 提到 31（价格的解析结果与 `meta` 的含义变了），各触发一次重建。
- **账本不变**（只存 token）。
- **`kb/refs/openai-api-pricing.md`** 加 `gpt-6.3-astra` 一行（P1）。

### 接口变动

core `pricing.rs`：

```rust
pub struct Overlay { /* provider → model → CatalogPrice，来自 model-prices.json */ }
pub fn install(overlay: Overlay);            // 只给 store 线程和 asm main 用
pub fn overlay() -> Arc<Overlay>;
pub enum PriceSource { BuiltIn, Catalog }
pub fn price_source(provider: Provider, model: &str) -> Option<PriceSource>;
// price / openai_price / agy_price 签名不变：先查内置，再查补充
```

- `OpenAiPrice` 的长档从固定倍数改成显式的四个长档单价（内置行仍按 ×2 / ×1.5 构造），`cache_write_12h` 改成 `Option<f64>`（目录没有）。
- `ModelPrice` 加 `fast_known: bool`；`fast_known == false` 且调用是快速模式时不计价，这条规则只写在 `pricing.rs` 一处。
- `OPENAI_MODELS` 加 `gpt-6.3-astra`，放第一个（P1）。

core 新模块 `prices/`：

```rust
// catalog.rs：models.dev 的 JSON → 归一化条目；不认识的形状返回原因
pub fn parse_models_dev(bytes: &[u8]) -> Result<Catalog>;
// store.rs：读写 model-prices.json
pub fn load(db: &Path) -> PriceFile;         // 读不了就是空的
pub fn save(db: &Path, file: &PriceFile) -> Result<()>;
// policy.rs：纯函数，时钟由调用方给
pub fn should_fetch(file: &PriceFile, unpriced: &BTreeSet<String>, now_ms: i64, forced: bool) -> bool;
pub fn merge(file: PriceFile, fetched: Fetched, unpriced: &BTreeSet<String>, now_ms: i64) -> (PriceFile, Outcome);
// fetch.rs
pub trait Fetch { fn get(&self, url: &str, etag: Option<&str>) -> Result<Response>; }  // 实现：curl；测试：假的
```

core `index/db.rs`：

```rust
impl Db {
    pub fn unpriced_models(&self) -> Result<BTreeSet<String>>;   // sessions.unpriced_models 的并集
    pub fn reprice(&mut self, overlay: &Overlay) -> Result<Vec<SessionId>>;  // 与 meta.price_overlay 比，重算并写回
}
```

CLI（先改 `skills/asm/references/cli.md`，再实现）：`asm prices [--update] [--json]`。

app：`StoreRequest::ApplyPrices(Overlay)`；`StoreEvent::Unpriced { models }`（每次 `Loaded` 和扫描写过行之后发）；action `UpdatePrices`；环境变量 `ASM_NO_PRICE_UPDATE`、`ASM_PRICES_URL`（换目录地址，测试和验收指向本地文件）。

### 风险与待定

- ⚠️ models.dev 的格式或地址变了，已经装出去的版本取不到新价格，退回只用内置表和上次取回的那份，不会出错。要彻底避免只有备选 (b)。
- ⚠️ `claude/cache.rs` 给每次缓存重建存了金额（`cache_breaks.cost_usd`）。重算它需要当时的写入 token 分布，实现时先看 `cache_breaks.data` 里够不够；不够就对受影响的会话走现有的「整份重读、重算这个会话」。以差分测试为准。
- models.dev 每天都在变（330 家），ETag 多半命中不了，有永远查不到的模型的用户每次重试都会下 775 KB。重试间隔翻倍到 7 天是为这个。
- 目录里同名但不是同一个东西的模型：Codex 行只在记录的提供方是 `openai` 时查 `openai` 目录（现有规则），agy 的名字先去掉努力档后缀再查 `google`。别家转售的同名模型不会被误配。
- 两份 Python 对账脚本各有一张手抄的价格表（`scripts/codex-usage/expected_price.py`、`scripts/agy-usage/expected_usage.py`）。P2 给它们加 `--prices <model-prices.json>`，按同样的「内置优先」合并，否则有补充价格的索引对不上账。
- 开发版和安装版各取各的目录，各存一份。

> 以上是用户确认过的决定，实现时要偏离先问用户；用户不在场就选最保守的做法继续，交付时第一条汇报。以下是实现细节，可以按实际调整，改的地方写一句原因。

### 现状

- 价格全在 `crates/core/src/pricing.rs`：`price`（Claude，先 `normalize` 去掉 `[1m]` 和日期后缀）、`openai_price`（要求提供方是 `openai`，模型名精确匹配，5 个模型）、`agy_price`（先 `agy_base_model` 去努力档后缀；Gemini 6 个，`claude-` 开头的转给 `price`）。
- 存进索引、改价后不重算就不会变的金额：`api_usage.cost_usd`（解析时 `claude/parse.rs` 调 `pricing::cost`）、`session_model_usage.cost_usd` 和 `sessions.cost_usd` / `unpriced_models`（Claude 由 `refresh_session_usage` 汇总；Codex 由 `index/codex_usage.rs::refresh_codex_usage` 从 `codex_calls` 现算，连同 `sessions.codex_usage` 的 JSON；agy 由 `index/agy_usage.rs::refresh_agy_usage` 从 `agy_calls` 现算）、`cache_breaks.cost_usd`。
- 显示时现算、换了价格簿自动变的：Usage（`usage.rs` 的 `totals_with` / `summary_with` / `series_with`，账本的 token × 价格）、Codex 与 agy 账本的小时用量、周报（`report/load.rs`、`report/keep_warm.rs`）、Cost 页的换模型比较（`cost.rs`）。
- OpenAI 长档的倍数（输入和读缓存 ×2、输出 ×1.5）写死在 `price_openai_tokens`；rollout 不记缓存保留时长，写缓存 token 不为 0 时这一项本来就不计价。
- `ModelPrice.window` 被 `builtin_window` 当作 Context 窗口的兜底。
- 应用没有任何 HTTP 客户端；现有的联网只有 Sparkle（`github.com/…/releases/latest/download/appcast.xml`）。
- 共享配置在 `config.rs`（`config.json`，只有 `favorites_dir`）。
- Pi 的做法（已对照 `~/.pi/agent/install/releases/1.10.0/…/remote-catalog-provider.js` 和 `pi-ai/dist/models.js`）：每家一个请求，带 `If-None-Match`，4 小时内不重复查，304 只更新检查时间，失败保留旧数据；按 `类型 + id` 合并；`calculateCost` 取阈值最高的已超过的一档。用户贴的描述与源码一致。

### 逻辑变动

**P1**

- `pricing.rs`：`openai_price` 加 `"gpt-6.3-astra" => (8.0, 0.40, 10.0, 20.0, 40.0, 272_000)`，`OPENAI_MODELS` 加一项，文件头注释加核对日期。
- `index/db.rs`：`SCHEMA_VERSION` 30，注释写原因。
- `scripts/codex-usage/expected_price.py` 的价格表加同一行。
- `kb/refs/openai-api-pricing.md` 加一行（2026-12-21 核对，来源模型页）。

**P2**

- `pricing.rs`：加 `Overlay` 和全局安装点；三个查价函数在内置表没有时查补充价格，按来源套规则：
  - `openai`：精确 id；无分档或一档，长档单价照抄。
  - `anthropic`：`normalize` 后的 id，再试原始 id；无分档，或一档且阈值等于 `LONG_PROMPT`、输入 / 输出 / 读缓存倍数相同；写缓存价仍按输入 ×1.25 / ×2 推（不用目录的 `cache_write`）；`fast_known = false`；`window` 不可用，`builtin_window` 对补充价格的模型返回 `None`。
  - `google`（agy）：base 名；只接受无分档的条目。
- `prices/`：见接口。`merge` 负责：把本次未计价的模型里目录有且形状支持的放进 `models`，其余记进 `misses`（`tries` 加一）；`should_fetch` 的规则：强制；或开关开着、离上次失败 ≥ 10 分钟、且存在未计价模型没有 miss 记录或已过了它的间隔（`24h × 2^(tries-1)`，上限 7 天）。
- `index/db.rs::reprice`：算出新旧补充价格里有差异的模型 → Codex：`codex_calls.model` 命中的线程的归属行，逐个 `refresh_codex_usage`；agy：`agy_calls.model`（去后缀后）命中的，逐个 `refresh_agy_usage`；Claude：`api_usage.model` 命中的行重算 `cost_usd`，再 `refresh_session_usage`，`cache_breaks` 按「风险」里说的处理。一个写事务，最后写 `meta.price_overlay`。打开索引后、扫描前调用一次。
- `bin/asm/`：新 `prices.rs`；`main.rs` 启动时 `prices::load` + `pricing::install`（hook 路径 `asm git` 不读）；`spec.rs` 的测试要求 `cli.md` 里有这个命令。
- `config.rs`：`price_updates`。
- 两份对账脚本加 `--prices`。
- 文档：`skills/asm/references/cli.md`、`README.md` 的 CLI 一节、`AGENTS.md`（core 编码规则加「谁能安装补充价格」、环境变量）。

**P3**

- 新 `crates/app/src/prices.rs`：`asm-prices` 线程，收 `Lookup { unpriced, forced }`，调 `should_fetch` → `Fetch` → `merge` → `save`，回 `PricesEvent::{Updated { overlay, added }, UpToDate, Missing { models }, Failed { reason }}`。测试里的应用默认不起（同 `asm-live`）。
- `store.rs`：启动时 `prices::load` + `install` + `reprice`；处理 `ApplyPrices`（`install` → `reprice` → 发受影响的行和 `Usage { full: true }`）；`Loaded` 和扫描后发 `Unpriced`。
- `main.rs`：`Unpriced` → 发 `Lookup`；`Updated` → 发 `ApplyPrices` 并出提示；菜单项和 action；手动触发时四种结果的提示。
- `cost_tab.rs`：目录价格的模型下加来源说明行。
- 文档：`kb/docs/app-architecture.md`（新线程和事件）、`kb/docs/product-prd.md` 状态表、`AGENTS.md` 当前状态、`README.md`（联网说明和关闭方法）。

### 实施步骤

P1

- [x] 行为测试：`gpt-6.3-astra` 短档、长档的金额；提供方不是 `openai` 时无价
- [x] 改价格表、`SCHEMA_VERSION`、对账脚本、refs
- [x] `asm cost --compare`；对账脚本在真实数据上跑一遍
- [ ] 按 `kb/docs/release.md` 发 v1.4.1

P2

- [ ] `cli.md` 写 `asm prices`
- [ ] 目录解析：真实 models.dev 片段做 fixture，行为测试 + 属性测试
- [ ] 价格簿合并规则：行为测试 + 属性测试
- [ ] `policy`：假时钟下的行为测试
- [ ] 补充价格文件读写
- [ ] `reprice` 与差分测试
- [ ] `asm prices`、`asm` 启动安装
- [ ] 对账脚本 `--prices`
- [ ] 文档；`make parity`、`asm cost --compare`

P3

- [ ] `asm-prices` 线程与事件（store 线程的事件测试）
- [ ] 菜单项、提示（键盘测试）
- [ ] Cost 页来源说明
- [ ] 文档
- [ ] 实机验收（见下）、发 v1.5.0

### 测试与验证

- **合并规则**（对任何输入都要成立 → 例子 + 固定种子的属性测试）：任意补充价格下，内置表里每个模型的价格、分组、金额不变；补充价格的模型只在形状支持时有价；任何输入都不产生负数、NaN 或 $0 的价。
- **目录解析**：fixture 取自 2026-12-21 的 models.dev（裁到三家）；任意字节和任意 JSON 不 panic；`gpt-6.3-astra`、`claude-haiku-5-5`（100k 一档）、`gemini-helium`（无档）、带 200k 档的 Gemini（拒绝）、价格为 0 的（拒绝）各一例。
- **重算 == 冷建**（两种做法必须一致 → 差分测试）：同一份 Claude + Codex + agy fixture，用价格 A 建索引后 `reprice` 到 B，和直接用 B 冷建的索引，逐表比 `sessions`、`api_usage`、`session_model_usage`、`cache_breaks` 的金额列和 `unpriced_models`、`codex_usage`；A→B、B→A（价格被撤掉）、A→A（不写）三种；账本前后逐字节相同。
- **取目录的时机**（跟时间有关 → 假时钟，不真等）：有新未知模型立即取；miss 之后 24 小时内不取，之后间隔翻倍到 7 天；失败后 10 分钟内不取；开关关掉不取，强制时仍取。
- **`Fetch`**：测试用假实现（200、304、超时、超大、坏 JSON）；curl 实现只有一个 ignored 的真实网络测试。
- **不变性**（验收 9）：只有内置模型的 fixture 上，`asm` 各命令的文字和 JSON 与改动前逐字相同；`make parity`。
- **实机验收**（P3，用开发数据目录，`ASM_PRICES_URL` 先指本地 fixture 再指真实地址）：验收 2、3、4、5、8 各走一遍；会弹窗口，等用户空闲时做，每轮 2–3 步，由用户看屏幕判断。

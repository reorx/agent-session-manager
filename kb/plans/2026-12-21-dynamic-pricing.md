---
created: 2026-12-21
tags:
  - pricing
  - usage-stats
  - codex
  - agy
  - asm-cli
---

# 模型价格：补上 GPT-6.3 Astra，价格从公开目录动态更新

> 状态：用户已确认（2026-12-21）。分三期实施，P1 先行。调查用的脚本、取回的目录和比对结果在 `tmp/2026-12-21-dynamic-pricing/`。

## PRD

### 背景

2026-12-12 起，用户的 Codex 改用 `gpt-6.3-astra`。到 12-21，安装版索引里这个模型有 31,160 次调用，全部没有金额：会话表的费用是 `—` 或带 `*` 的部分金额，Usage 里这部分算作未计价。原因是应用的价格表是编译进程序的，里面的 OpenAI 模型只到 `gpt-6.2-astra`。

同样没有价格的还有 agy 的三个模型：

| 模型（agy 的写法） | 调用数 | 公开目录里有没有价格 |
|---|---:|---|
| `gemini-helium-high` | 262 | 有（`gemini-helium`：输入 $1.50、读缓存 $0.075、输出 $7.50） |
| `gemini-flash-worker-agy` | 209 | 没有 |
| `gemini-pro-orchestrator-neon` | 112 | 没有 |

现在每出一个新模型或官方改一次价，都要改代码、提升索引版本、发一个新版本，用户装上之后金额才对。这中间的几天到几周，新模型的用量一直显示为未知。

### 目标

1. 立刻补上 `gpt-6.3-astra` 的价格。
2. 之后价格以公开的价格目录为准：应用在后台取目录，新模型的金额自动出现，已有模型改价后金额自动跟上，都不用等新版本。
3. 取不到、形状对不上的价格不猜：有内置价格的用内置的，没有的显示为未知。

### 功能与交互

**F1 补上 GPT-6.3 Astra（先发一个补丁版本）**

装上新版本后，`gpt-6.3-astra` 的调用按官方 Standard 价计价：输入 $8、读缓存 $0.40、输出 $40（每百万 token），输入超过 272,000 token 的请求输入和读缓存 ×2、输出 ×1.5。会话表、详情、Cost、Usage、菜单栏 Today、周报、`asm` 的金额都跟着补齐。Cost 的「换成别的模型」列表里多一项 GPT-6.3 Astra。

**F2 价格以目录为准，后台自动取**

- 来源：pi.dev 的价格目录（Pi 客户端用的那份）。pi.dev 取不到时，改从 models.dev 取，作为备用。
- 什么时候取：应用扫描完数据后，满足下面任一条就在后台取一次，不影响扫描、搜索和界面操作：
  - 发现有调用的模型没有价格，而且还没为它查过；
  - 距上次查目录超过 24 小时。
- 目录里有的模型，用目录的价格，即使内置表里也有。内置表只在没有目录数据（从没取到过、已关闭更新）或目录里没有这个模型时起作用。
- 取到后价格有变化（新模型有价了，或已有模型改价了）：受影响的会话和 Usage 的金额在几秒内更新，窗口右下角出一条提示，例如 `Price added for gemini-helium` 或 `Price changed for gemini-3.8-flash`，只提本机有调用的模型。不用重启，也不重建索引。
- 目录里没有这个模型：有内置价格的照旧，没有的保持未知，什么都不提示。之后每 24 小时的例行检查会再看一次。
- 没有网络或两个来源都失败：自动触发的不提示，金额保持原样，10 分钟后才允许下一次尝试。

**F3 手动更新**

应用菜单里加一项 `Update Model Prices`，点了立刻取一次，结果在窗口右下角提示，四种之一：

- `Price added for <模型名>` / `Price changed for <模型名>`（多个时列出，超过 3 个写数量）
- `Model prices are up to date`
- `No published price yet for <模型名>`（有未计价模型、目录里也没有时）
- `Couldn't update model prices: <原因>`

**F4 看得出价格从哪来**

会话的 Cost 页底部有一行说明这个会话用到的价格来自哪里，例如 `Prices from pi.dev, fetched Dec 21`；其中有模型用的是备用来源或内置价格时一并写出（`… · built-in for claude-opus-4-1`）。全部是内置价格时不显示这一行。表格里的金额不加标记。

**F5 命令行**

`asm prices` 列出本机用到的每个模型的单价和来源（pi.dev、models.dev 或内置；目录价带取回日期），目录条目没被采用时写出原因，以及有调用但没有价格的模型。`asm prices --update` 立刻取一次目录。其他 `asm` 命令读应用取回的同一份价格，自己不联网。

**F6 关掉自动更新**

默认开。可以在数据目录的配置文件里关掉；关掉后应用不再自动取，继续用已经取回的那份（没有就用内置价格），`Update Model Prices` 和 `asm prices --update` 仍然可以手动取。

**目录价格不被采用的情况**

下面这些目录条目不采用。这个模型有内置价格就用内置的，没有就显示为未知，不算 $0，也不猜：

- 价格是 0、负数或不是数。
- 分档方式应用表达不了：Claude 模型的分档不在 100,000 token、或各项倍数不一致；Gemini 模型带分档；任何模型有两档以上。
- 和内置价格差了 10 倍以上（防目录出错，比如单位写错）。

**快速模式**

目录不给快速模式的倍数。内置表里有的 Claude 模型，单价用目录的，倍数仍用内置的。只有目录有价的 Claude 模型，快速模式下的调用不计价，普通调用照常计价，这个会话的金额带 `*`。

**联网与隐私**

这是应用除检查更新外第一次主动联网，默认开。请求只是下载公开的价格目录（pi.dev 三个小文件，失败时再加 models.dev 一个文件），不带模型名、用量、会话或任何本机信息，客户端标识是应用名加版本号。

### 不做的事

- 不按调用日期用历史价格：改过价的模型，新旧调用都按当前价格算（现状如此）。目录改价后，历史调用的金额也跟着变。
- 不从目录取 Context 窗口大小：窗口仍然来自各家客户端自己的记录和内置表。
- 不让只有目录有价的模型出现在 Cost「换成别的模型」的列表里（`asm cost --as <模型>` 写全名可以用）。
- 不做用户自己填价格的入口。两个目录里都没有的模型（`gemini-flash-worker-agy`、`gemini-pro-orchestrator-neon`）仍然未知。
- 不做设置页（属于 M5）。
- 目录价格不改账本：账本只存 token，金额显示时现算。

### 验收标准

1. 装上补丁版本后，12-12 以来用 `gpt-6.3-astra` 的 Codex 会话有金额，Usage 的未计价调用数相应减少。
2. 在从没取过目录的数据目录上启动应用，`gemini-helium-high` 的 agy 会话在后台取到价格后金额出现，右下角有提示；整个过程不重建索引，表格不清空。
3. 目录里一个模型的价格和内置表不同（今天是 `gemini-3.8-flash`）：取到目录后这个模型的金额按目录价显示。
4. 断网时启动应用：扫描、搜索、金额显示与现在相同，没有报错提示。
5. pi.dev 取不到、models.dev 能取到时，新模型仍然拿到价格，`asm prices` 里来源写 models.dev；之后 pi.dev 恢复，来源变回 pi.dev。
6. `gemini-flash-worker-agy` 的金额保持 `—`，24 小时内不为它重复发请求。
7. 点 `Update Model Prices`，四种结果各自出现对应的提示。
8. `asm prices` 列出每个在用模型的单价、来源和日期，以及两个未知模型。
9. 目录里一个内置模型的价格被改成原来的 100 倍，应用里这个模型的金额不变，`asm prices` 说明没采用的原因。
10. 关掉自动更新后，应用启动和扫描都不发请求。
11. 没有目录数据时（没取过或已关闭），应用和 `asm` 的所有金额、文字和 JSON 输出与改动前相同。

## Tech Design

### 方案

价格有两层。上层是从公开目录取回、存在数据目录里的目录价格，目录里有的模型以它为准。下层是编译进程序的内置表（现在的 `pricing.rs`），在没有目录数据或目录没有这个模型时兜底，并提供目录没有的属性（快速模式倍数、OpenAI 的 12 小时写缓存价）。app 里新开一条后台线程取目录；生效的价格变了，store 线程只重算用到这些模型的会话，不重建索引。分三期：

| 期 | 内容 | 交付 |
|---|---|---|
| P1 补丁 | 内置表加 `gpt-6.3-astra` | 发补丁版本 |
| P2 core 与 CLI | 价格簿（目录 + 内置）、两种目录的解析、取目录与备用、目录价格文件、按模型重算索引、`asm prices`、对账脚本读目录价格 | 不单独发版；本机 `make install-cli` 后 `asm` 可用 |
| P3 app | `asm-prices` 线程、扫描后触发、菜单项、提示、Cost 页来源说明 | 实机验收后发版 |

用户确认过的决定（2026-12-21）：

1. **主来源 pi.dev，备用 models.dev。** pi.dev 按提供方分三个请求（`https://pi.dev/api/models/providers/{openai,anthropic,google}`，共 58 KB，有 ETag）；某个提供方的请求失败（网络错误、非 200 / 304、内容解析不了）时，取一次 models.dev（`https://models.dev/api.json`，7.3 MB，gzip 后 775 KB，有 ETag），只给失败的提供方用。pi.dev 能取到但里面没有某个模型时，不去问 models.dev。两个来源的实测对比在 `tmp/2026-12-21-dynamic-pricing/compare-catalogs.txt`：和内置表 25 个共有模型比，models.dev 全同，pi.dev 只有 `gemini-3.8-flash` 不同（pi.dev 是 2026 年内的价 $0.75 / $3.75，内置表和 models.dev 是 2027-01-01 起的价 $1.50 / $7.50）。
2. **目录优先。** 同一个模型的查价顺序：pi.dev 的条目 → models.dev 的条目 → 内置表。已经存下的 pi.dev 条目不会被 models.dev 的替换；models.dev 的条目只补 pi.dev 没有的模型，pi.dev 恢复并带回这个模型后让位。
3. **应用默认联网**，`config.json` 的 `price_updates: false` 或环境变量 `ASM_NO_PRICE_UPDATE` 关。测试里的应用、任何 autoplay 启动默认关（同周报提醒的做法）。
4. **只有目录有价的 Claude 模型，快速模式的调用不计价。** 内置表里有的模型，倍数用内置的。
5. **来源只在 Cost 页和 `asm prices` 里说明**，表格金额不加标记。

由此带来、实现时要守住的做法：

6. ⚠️ **目录优先会改变现有金额。** 取到 pi.dev 后，`gemini-3.8-flash` 的调用按 $0.75 / $3.75 / $0.075 算，是现在的一半（原来按协调决定 26 用 2027 年的价）；pi.dev 之后更新，金额再变。`kb/known-issues.md`「费用：agy 的 Carbon / Argon、Gemini 3.8 Flash 调用在涨价日之前估高一倍」一条要跟着改写。
7. ⚠️ **目录条目和内置价格差 10 倍以上就不采用**（输入、输出、读缓存任一项）。目录优先之后，目录里一个错数会改掉所有金额，这是唯一的防线；合理的调价到不了 10 倍，单位写错是 1000 倍。只有目录有价的模型没有可比的内置价，只做范围检查（大于 0、不超过 $10,000 / 百万 token）。
8. **只有 app 自动取，`asm` 不自动联网。** `asm` 在 Git hook 和别的 agent 的命令里跑，不能等网络；只有 `asm prices --update` 取。app 和 `asm` 读数据目录里的同一份文件。
9. **取目录用系统自带的 `/usr/bin/curl` 子进程**，不加 HTTP / TLS 依赖（现在两个 crate 都没有）。备选 `ureq` + rustls，多一组依赖和编译时间。
10. **价格变了只重算受影响的会话。** 整库重建要 30–40 秒，会清空表格，而 app 常驻、很少重启，等下次启动也不行。重算的结果必须和用同一份价格冷建的索引相同（差分测试）。
11. **价格簿是进程内的一份全局数据**，`pricing::price` / `openai_price` / `agy_price` 的签名不变。这三个函数有约一百处调用，包括 rayon 里的解析，逐层传参改动面太大。约束：只有 app 的 store 线程和 `asm` 的 `main` 能安装目录价格；库里的单元测试不安装，目录价格的行为用显式传入价格簿的纯函数测。
12. **目录是不可信输入**：pi.dev 每个响应上限 4 MB、models.dev 上限 32 MB，超时 20 秒；模型名限长度和字符；解析失败、版本不认识的文件都当作没有目录数据，不能让启动或扫描失败。
13. **例行检查每 24 小时一次**（Pi 自己是 4 小时）。目录成了价格的依据，已有模型改价要能跟上；pi.dev 的 ETag 稳定，没变化时是三个 304。

### 数据变动

- **新文件 `model-prices.json`**，在索引同目录（开发版和安装版各一份，app 与 `asm` 共用），原子写入（临时文件 + rename，同 `config.json`）。只存三家归一化后的条目，不存原始目录：

  ```json
  {
    "version": 1,
    "failed_at_ms": null,
    "providers": {
      "openai": {
        "pi": {
          "etag": "\"0532ec…\"", "fetched_at_ms": 1797818686922, "checked_at_ms": 1797818686922,
          "models": {
            "gpt-6.3-astra": {
              "input": 8, "output": 40, "cache_read": 0.4, "cache_write": 10,
              "tiers": [{ "above": 272000, "input": 16, "output": 60, "cache_read": 0.8, "cache_write": 20 }]
            }
          }
        },
        "backup": null
      },
      "anthropic": { "pi": { "…": "…" }, "backup": null },
      "google": { "pi": { "…": "…" }, "backup": { "fetched_at_ms": 1797818686922, "models": { "…": {} } } }
    },
    "backup_etag": "\"cedbe2…\"",
    "misses": { "gemini-flash-worker-agy": 1797818686922 }
  }
  ```

  条目按目录给的原样归一化存下（含分档列表，两档以上也存）；能不能用、为什么不能用在查价时判断，`asm prices` 才说得出原因。`misses` 记「为这个未计价模型查过目录、没有」的时间，模型有价后删掉。
- **`config.json`** 加 `price_updates: bool`，缺省为 `true`；现有的 `favorites_dir` 不变，读旧文件不报错。
- **索引 `meta` 表**加一个键 `price_overlay`：这个索引上次重算时生效的目录价格（归一化 JSON）。打开索引或目录价格变化时，和当前的比，生效价格不同的模型重算，同一个事务里写回。app 的索引和 `asm` 的索引各记各的。
- **`SCHEMA_VERSION`**：P1 提到 30（改了价格），P2 提到 31（价格的解析结果与 `meta` 的含义变了），各触发一次重建。
- **账本不变**（只存 token）。
- **`kb/refs/openai-api-pricing.md`** 加 `gpt-6.3-astra` 一行（P1）。

### 接口变动

core `pricing.rs`：

```rust
pub struct Overlay { /* provider → pi / backup → model → CatalogPrice，来自 model-prices.json */ }
pub fn install(overlay: Overlay);            // 只给 store 线程和 asm main 用
pub fn overlay() -> Arc<Overlay>;
pub enum PriceSource { Pi, Backup, BuiltIn }
pub enum Rejected { Zero, OutOfRange, UnsupportedTiers, FarFromBuiltIn }
/// 一个模型用的是哪里的价，以及目录条目没被采用的原因
pub fn price_origin(provider: Provider, model: &str) -> (Option<PriceSource>, Option<Rejected>);
// price / openai_price / agy_price 签名不变：先查目录（pi → backup），再查内置
```

- `OpenAiPrice` 的长档从固定倍数改成显式的四个长档单价（内置行仍按 ×2 / ×1.5 构造），`cache_write_12h` 改成 `Option<f64>`（目录没有；内置表里有的模型沿用内置的）。
- `ModelPrice` 加 `fast_known: bool`；`fast_known == false` 且调用是快速模式时不计价，这条规则只写在 `pricing.rs` 一处。
- `OPENAI_MODELS` 加 `gpt-6.3-astra`，放第一个（P1）。

core 新模块 `prices/`：

```rust
// catalog.rs：两种目录的 JSON → 同一种归一化条目
pub fn parse_pi(bytes: &[u8]) -> Result<BTreeMap<String, CatalogPrice>>;            // 一个提供方
pub fn parse_models_dev(bytes: &[u8]) -> Result<BTreeMap<Provider, BTreeMap<String, CatalogPrice>>>;
// store.rs：读写 model-prices.json
pub fn load(db: &Path) -> PriceFile;         // 读不了就是空的
pub fn save(db: &Path, file: &PriceFile) -> Result<()>;
// policy.rs：纯函数，时钟由调用方给
pub fn should_fetch(file: &PriceFile, unpriced: &BTreeSet<String>, now_ms: i64, forced: bool, enabled: bool) -> bool;
// fetch.rs
pub trait Fetch { fn get(&self, url: &str, etag: Option<&str>, max_bytes: u64) -> Result<Response>; }  // 实现：curl；测试：假的
// update.rs：取 pi.dev 三家，失败的提供方回退 models.dev，合并进文件
pub fn update(file: PriceFile, fetch: &dyn Fetch, unpriced: &BTreeSet<String>, now_ms: i64) -> (PriceFile, Outcome);
pub enum Outcome { Changed { added: Vec<String>, changed: Vec<String> }, UpToDate, Missing { models: Vec<String> }, Failed { reason: String } }
```

core `index/db.rs`：

```rust
impl Db {
    pub fn unpriced_models(&self) -> Result<BTreeSet<String>>;   // sessions.unpriced_models 的并集
    pub fn used_models(&self) -> Result<…>;                      // 各来源有调用的模型，asm prices 和提示用
    pub fn reprice(&mut self) -> Result<Vec<SessionId>>;         // 当前价格簿与 meta.price_overlay 比，重算并写回
}
```

CLI（先改 `skills/asm/references/cli.md`，再实现）：`asm prices [--update] [--json]`。

环境变量（core 读，app 和 `asm` 共用）：`ASM_NO_PRICE_UPDATE`；`ASM_PRICES_URL`（替换 pi.dev 的地址前缀）、`ASM_PRICES_BACKUP_URL`（替换 models.dev 的地址），测试和验收指向本地文件（curl 支持 `file://`）。

app：`StoreRequest::ApplyPrices(Overlay)`；`StoreEvent::Unpriced { models }`（每次 `Loaded` 和扫描写过行之后发）；action `UpdatePrices`。

### 风险与待定

- ⚠️ pi.dev 是 Pi 客户端自己的后端，没有对外承诺，并且按 User-Agent 里的 Pi 版本决定给哪一版目录（`remote-catalog-provider.js` 的注释）。2026-12-21 不带 Pi 的标识也给了最新的目录；以后它改格式或拒绝别的客户端，应用退到 models.dev，再退到上次取回的那份和内置表，不会出错。
- ⚠️ models.dev 的格式或地址也变了，已经装出去的版本就只剩上次取回的和内置表，新模型要等发版。
- ⚠️ `claude/cache.rs` 给每次缓存重建存了金额（`cache_breaks.cost_usd`）。重算它需要当时的写入 token 分布，实现时先看 `cache_breaks.data` 里够不够；不够就对受影响的会话走现有的「整份重读、重算这个会话」。以差分测试为准。
- pi.dev 和 models.dev 对同一个模型给不同的价时（今天只有 `gemini-3.8-flash`），pi.dev 出故障期间不会来回跳：已存的 pi.dev 条目一直有效，models.dev 只补 pi.dev 没有的模型。
- 目录里同名但不是同一个东西的模型：Codex 行只在记录的提供方是 `openai` 时查 `openai` 目录（现有规则），agy 的名字先去掉努力档后缀再查 `google`（`claude-` 开头的查 `anthropic`）。别家转售的同名模型不会被误配。
- 两份 Python 对账脚本各有一张手抄的价格表（`scripts/codex-usage/expected_price.py`、`scripts/agy-usage/expected_usage.py`）。P2 给它们加 `--prices <model-prices.json>`，按同样的查价顺序和不采用规则合并，否则有目录价格的索引对不上账。
- 开发版和安装版各取各的目录，各存一份。

> 以上是用户确认过的决定，实现时要偏离先问用户；用户不在场就选最保守的做法继续，交付时第一条汇报。以下是实现细节，可以按实际调整，改的地方写一句原因。

### 现状

- 价格全在 `crates/core/src/pricing.rs`：`price`（Claude，先 `normalize` 去掉 `[1m]` 和日期后缀）、`openai_price`（要求提供方是 `openai`，模型名精确匹配）、`agy_price`（先 `agy_base_model` 去努力档后缀；Gemini 6 个，`claude-` 开头的转给 `price`）。
- 存进索引、改价后不重算就不会变的金额：`api_usage.cost_usd`（解析时 `claude/parse.rs` 调 `pricing::cost`）、`session_model_usage.cost_usd` 和 `sessions.cost_usd` / `unpriced_models`（Claude 由 `refresh_session_usage` 汇总；Codex 由 `index/codex_usage.rs::refresh_codex_usage` 从 `codex_calls` 现算，连同 `sessions.codex_usage` 的 JSON；agy 由 `index/agy_usage.rs::refresh_agy_usage` 从 `agy_calls` 现算）、`cache_breaks.cost_usd`。
- 显示时现算、换了价格簿自动变的：Usage（`usage.rs` 的 `totals_with` / `summary_with` / `series_with`，账本的 token × 价格）、Codex 与 agy 账本的小时用量、周报（`report/load.rs`、`report/keep_warm.rs`）、Cost 页的换模型比较（`cost.rs`）。
- OpenAI 长档的倍数（输入和读缓存 ×2、输出 ×1.5）写死在 `price_openai_tokens`；rollout 不记缓存保留时长，写缓存 token 不为 0 时这一项本来就不计价。
- `ModelPrice.window` 被 `builtin_window` 当作 Context 窗口的兜底。
- 应用没有任何 HTTP 客户端；现有的联网只有 Sparkle（`github.com/…/releases/latest/download/appcast.xml`）。
- 共享配置在 `config.rs`（`config.json`，只有 `favorites_dir`）。
- Pi 的做法（已对照 `~/.pi/agent/install/releases/1.10.0/…/remote-catalog-provider.js` 和 `pi-ai/dist/models.js`）：每家一个请求，带 `If-None-Match`，4 小时内不重复查，304 只更新检查时间，失败保留旧数据；响应可能是数组、`{models: […]}` 或以 id 为键的对象（2026-12-21 实测是最后一种），三种都要认；按 `类型 + id` 合并，不带 `types` 参数时只给 chat 模型；`calculateCost` 取阈值最高的已超过的一档（`cost.tiers[].inputTokensAbove`）。models.dev 的分档在 `cost.tiers[].tier.size`（另有旧字段 `context_over_200k`，不读）。

### 逻辑变动

**P1**

- `pricing.rs`：`openai_price` 加 `"gpt-6.3-astra" => (8.0, 0.40, 10.0, 20.0, 40.0, 272_000)`，`OPENAI_MODELS` 加一项，文件头注释加核对日期。
- `index/db.rs`：`SCHEMA_VERSION` 30，注释写原因。
- `scripts/codex-usage/expected_price.py` 的价格表加同一行。
- `kb/refs/openai-api-pricing.md` 加一行（2026-12-21 核对，来源模型页）。

**P2**

- `pricing.rs`：加 `Overlay` 和全局安装点；三个查价函数先查目录条目（pi → backup），条目不可用或没有时查内置表。目录条目按来源套规则：
  - 通用：输入、输出、读缓存和实际采用的 OpenAI 写缓存单价均须大于 0、不超过 10,000，遵守 PRD 的零价拒绝规则。与内置价比较输入、输出和读缓存，达到 10 倍或低至 1/10 即拒绝。
  - `openai`：精确 id；无分档或一档，长档单价照抄；写缓存 30 分钟价用目录的 `cache_write`，12 小时价沿用内置的（没有内置就是 `None`）。
  - `anthropic`：目录 id 和记录里的 id 都先 `normalize` 再比；无分档，或一档且阈值等于 `LONG_PROMPT`、输入 / 输出 / 读缓存倍数相同；写缓存价仍按输入 ×1.25 / ×2 推（不用目录的 `cache_write`）；快速模式倍数和 `window` 沿用内置的，没有内置时 `fast_known = false`、`builtin_window` 返回 `None`。
  - `google`（agy）：base 名；只接受无分档的条目；窗口仍由 `agy_window` 给。
- `prices/`：见接口。`update` 的流程：三家各取 pi.dev（已存的 `pi` 有模型时带 ETag）；200 整份替换这一家的 `pi`，304 只更新检查时间；有失败的就取一次 models.dev（带 `backup_etag`），给失败的那几家写 `backup`。为免 304 复用错误的提供方子集，只在这些提供方均存有对应 ETag 时发送备用 ETag。一家两处都取不到就记 `failed_at_ms`，避免连续重试；全部失败才返回 `Failed`。然后按传入的未计价模型更新 `misses`，比较前后生效价格得出 `Outcome`。`should_fetch`：强制；或开关开着、离上次失败 ≥ 10 分钟、且（距上次检查 ≥ 24 小时，或有未计价模型不在 `misses` 里）。
- `index/db.rs::reprice` 在一个索引写事务内比较生效价并更新 `meta.price_overlay`，仅日期变化不写。Claude 和 agy 用现有 `session_model_usage` 分组定位会话，另查 `cache_breaks`；Codex 查逐响应表、归属和保留的子线程，因为记录的 API 提供方属于执行线程。复用 `refresh_codex_usage`（保留窗口）与 `refresh_agy_usage`。Claude 更新 `api_usage.cost_usd` 后，复用从 `refresh_session_usage` 拆出的汇总，跳过账本队列。`cache_breaks.data` 单独不够，但 `cache_calls.data` 有首个快照的写入分布、速度与 prompt，可直接复用冷建算法，无须重读原件。
- core 的 `Provider` 表示客户端。为保留这个含义，`parse_models_dev` 用厂商字符串作键，`Db::used_models` 返回 `BTreeSet<(Provider, String, Option<String>)>`，后两项是原始模型名和 Codex API 提供方。P3 提示先排除非 openai 的 Codex 记录，再比较本机使用的模型在新旧价格簿中的生效价，用 `pricing::catalog_key` 取规范名。这样即使 CLI 已经更新共享文件，也以 app 内存里正在使用的价格为准。
- 单价本身不能判断调用速度。费用换算、用量、缓存与周报入口在计算前都调用 `ModelPrice::for_speed`，快速模式规则仍只在 `pricing.rs`。
- `bin/asm/`：新 `prices.rs`；`main.rs` 启动时 `prices::load` + `pricing::install`，写索引的命令在扫描前 `reprice`（hook 路径 `asm git` 不读文件、不开索引）；`spec.rs` 的测试要求 `cli.md` 里有这个命令。
- `config.rs`：`price_updates`。
- 两份对账脚本加 `--prices`。
- 文档：`skills/asm/references/cli.md`、`README.md` 的 CLI 一节、`AGENTS.md`（core 编码规则加「谁能安装目录价格」、环境变量）、`kb/known-issues.md`（「价格表写在代码里」和「费用：agy 的 Carbon / Argon、Gemini 3.8 Flash 调用在涨价日之前估高一倍」两条按新状态改写）。

**P3**

- 新 `crates/app/src/prices.rs`：`asm-prices` 线程，收 `Lookup { unpriced, forced }`，调 `should_fetch` → `update`（curl 实现）→ `save`，把 `Outcome` 和新的 `Overlay` 发回。测试里的应用默认不起（同 `asm-live`）。
- `store.rs` 启动时 `prices::load` → `install` → `reprice`。保留首次 `Loaded` 紧接 `Usage` 的顺序，之后发 `Unpriced`。每次成功扫描后再发，包括没有写行的扫描，以便检查 24 小时间隔。收到 `ApplyPrices` 后安装、重算、发受影响的行和 `Usage { full: true }`，最后发 `PricesApplied`。价格变动不推进账本的增量游标，因此这次读完整 Codex 用量。
- `main.rs` 和 `prices.rs` 在扫描结束后按 `Unpriced` 发 `Lookup`，合并同时到达的请求。每次取价成功都发 `ApplyPrices`，让同价时来源和日期也能更新。等 `PricesApplied` 再提示本机模型的变化，避免重算失败时误报成功。菜单项 `Update Model Prices` 触发 `UpdatePrices`，手动操作有四种结果提示。
- `cost_tab.rs`：底部的来源说明行。
- 文档：`kb/docs/app-architecture.md`（新线程和事件）、`kb/docs/product-prd.md` 状态表、`AGENTS.md` 当前状态与结构、`README.md`（联网说明和关闭方法）。

### 实施步骤

P1

- [x] 行为测试：`gpt-6.3-astra` 短档、长档的金额；提供方不是 `openai` 时无价
- [x] 改价格表、`SCHEMA_VERSION`、对账脚本、refs
- [x] `asm cost --compare`；对账脚本在真实数据上跑一遍
- [x] 按 `kb/docs/release.md` 发补丁版本

P2

- [x] `cli.md` 写 `asm prices`
- [x] 两种目录的解析：2026-12-21 取回的真实片段做 fixture，行为测试 + 属性测试 + 两种解析的差分测试
- [x] 价格簿查价规则：行为测试 + 属性测试
- [x] `should_fetch`：假时钟下的行为测试
- [x] `update`（含回退 models.dev）：假 `Fetch` 下的行为测试
- [x] 目录价格文件读写
- [x] `reprice` 与差分测试
- [x] `asm prices`、`asm` 启动安装与重算
- [x] 对账脚本 `--prices`
- [x] 文档；`make parity`、`asm cost --compare`；真实数据验证

P3

- [x] `asm-prices` 线程与事件（store 线程的事件测试）
- [x] 菜单项、提示（键盘测试）
- [x] Cost 页来源说明
- [x] 文档
- [x] 开发版实机验收（见下）
- [ ] 发版

### 测试与验证

- **查价规则**（对任何输入都要成立 → 例子 + 固定种子的属性测试）：没有目录数据时，每个模型的价格、分组、金额与改动前相同；目录条目可用时用目录价，不可用时等于内置价或无价；差 10 倍以上不采用；任何输入都不产生负数、NaN 或 $0 的价；pi 条目存在时 backup 条目不生效。
- **目录解析**：fixture 取自 2026-12-21 的 pi.dev 三家和 models.dev（裁到三家），在 `crates/core/tests/fixtures/prices/`；任意字节和任意 JSON 不 panic；pi.dev 的三种响应形状各一例；`gpt-6.3-astra`、`claude-haiku-5-5`（100k 一档）、`gemini-helium`（无档）、带 200k 档的 Gemini、价格为 0 的各一例。两种解析对两份 fixture 里共有的模型给出同样的归一化条目，全目录共有模型的实测差异单列（除了内置表比对发现的 `gemini-3.8-flash`，还有 `gemini-3.6-flash`、`gemini-3.7-flash`、`gemini-flash-latest`、`gemini-2.5-pro` 和 `gpt-5.6-sol`）（两份实现必须一致 → 差分测试）。
- **重算 == 冷建**（差分测试）：同一份 Claude + Codex + agy fixture，用价格 A 建索引后 `reprice` 到 B，和直接用 B 冷建的索引，逐表比 `sessions`、`api_usage`、`session_model_usage`、`cache_breaks` 的金额列和 `unpriced_models`、`codex_usage`；A→B（加价、改价）、B→A（价格被撤掉）、A→A（不写）三种；账本前后逐字节相同。
- **取目录的时机**（跟时间有关 → 假时钟，不真等）：有没查过的未计价模型立即取；查过没有的，24 小时内不取；满 24 小时取；失败后 10 分钟内不取；开关关掉不取，强制时仍取。
- **取目录与回退**：假 `Fetch`（200、304、超时、超大、坏 JSON）。一家失败 → 只这一家用 models.dev；全部失败 → 文件里的价格不变；pi.dev 恢复 → 这一家回到 pi 条目。curl 实现只有一个 ignored 的真实网络测试。
- **不变性**（验收 11）：没有目录数据时，`asm` 在 fixture 上与 v1.4.1 比较 19 组文字及 JSON 输出，只遮掉每次实测都会变化的耗时，其他字节相同。2026-12-22 `make parity` 18 组通过，3 个搜索组的两份旧记录 mtime 相差 67 微秒，Python 按秒的小数部分排序，Rust 按毫秒再按路径排序；保留原时间复跑，v1.4.1 与 P2 逐字相同，见 `tmp/2026-12-21-dynamic-pricing/p2/pair.log`。
- **真实数据验证**（P2，开发数据目录）：`asm prices --update` 取真实的 pi.dev；`asm prices` 的列表；`gemini-helium-high` 的会话有金额、`gemini-3.8-flash` 在 12 月 21 日快照下金额减半（12 月 22 日实时目录已与内置相同，因此用快照复验），过程没有重建索引；`ASM_PRICES_URL` 指向不存在的地址时走 models.dev；两份对账脚本带 `--prices` 与索引一致。
- **实机验收**（P3，验收 2、3、4、5、6、7、10）：2026-12-22 用户在开发数据副本上确认本地目录验收通过，要求关闭开发版并直接发版。日志显示重算 30 个会话，8 个 Helium 会话有金额，Flash 合计减半，两个无价模型保持未知。桌面端未逐项实测的情形见 [known-issues](../known-issues.md)，证据见 `tmp/2026-12-21-dynamic-pricing/p3/`。

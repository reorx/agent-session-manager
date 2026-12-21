//! API token prices for Claude transcripts, Codex rollouts and agy logs.
//!
//! Checked against https://platform.claude.com/docs/en/about-claude/pricing on 2026-10-23;
//! Fable 5.2 / Mythos 5.2 added from Anthropic's model list on 2026-11-10; every row re-checked
//! on 2026-11-12 against the copy in `kb/refs/claude-api-pricing.md`. agy's Gemini models: the
//! Gemini API's Standard prices of 2026-11-26 (`kb/refs/gemini-api-pricing.md`), see `agy_price`.
//! OpenAI Standard rates checked 2026-11-25, GPT-6.3 Astra added 2026-12-21.
//! Stored costs are computed at index time: after changing a price, bump
//! `index::db::SCHEMA_VERSION` so the index is rebuilt (about 4 seconds).
//! Context windows prefer Claude Code's cached catalog, then this table. They are resolved
//! at display time, so catalog changes do not require an index rebuild.
//!
//! Not modelled: US-only inference (`inference_geo`, ×1.1; never seen in local transcripts) and
//! the old 1M-context beta premium of Sonnet 4 / 4.5.

use crate::claude::model_catalog::ModelCatalog;
use crate::model::{CodexTokens, Tokens, UsageRow};

/// Prices in USD per million tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    /// Context window in tokens.
    pub window: u64,
    /// Fast mode multiplies every token price (cache multipliers stack on top); 1 for a model
    /// without a fast mode.
    pub fast_mult: f64,
    /// Multiplier for prompts over `LONG_PROMPT` tokens: Haiku 5.5 prices them higher.
    pub long_prompt: Option<f64>,
}

impl ModelPrice {
    pub fn cache_write_5m(&self) -> f64 {
        self.input * CACHE_WRITE_5M
    }

    pub fn cache_write_1h(&self) -> f64 {
        self.input * CACHE_WRITE_1H
    }
}

/// Prompt size (every input token of a request) above which a long-prompt tier applies.
pub const LONG_PROMPT: u64 = 100_000;
const CACHE_WRITE_5M: f64 = 1.25;
const CACHE_WRITE_1H: f64 = 2.0;
const WEB_SEARCH_USD: f64 = 0.01;
const M: u64 = 1_000_000;
const K200: u64 = 200_000;

/// What a session can be re-priced as, current generation first (`cost::compare`).
pub const CURRENT_MODELS: [&str; 4] = ["claude-fable-5-2", "claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"];
pub const EARLIER_MODELS: &[&str] = &[
    "claude-fable-5-1",
    "claude-opus-5",
    "claude-sonnet-5",
    "claude-opus-4-8",
    "claude-sonnet-4-6",
    "claude-haiku-4-5",
];

const fn p(input: f64, output: f64, cache_read: f64, window: u64) -> ModelPrice {
    ModelPrice { input, output, cache_read, window, fast_mult: 1.0, long_prompt: None }
}

const fn fast(price: ModelPrice) -> ModelPrice {
    ModelPrice { fast_mult: 2.0, ..price }
}

/// `claude-opus-5[1m]` → `claude-opus-5`, `claude-haiku-4-5-20251001` → `claude-haiku-4-5`.
pub fn normalize(model: &str) -> &str {
    let model = model.strip_suffix("[1m]").unwrap_or(model);
    match model.rsplit_once('-') {
        Some((head, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => model,
    }
}

pub fn price(model: &str) -> Option<ModelPrice> {
    Some(match normalize(model) {
        "claude-fable-5-2" | "claude-mythos-5-2" => fast(p(8.0, 40.0, 0.20, M)),
        "claude-fable-5-1" | "claude-mythos-5-1" => p(10.0, 50.0, 0.25, M),
        "claude-fable-5" | "claude-mythos-5" => p(10.0, 50.0, 1.0, M),
        "claude-opus-5-5" => fast(p(4.0, 20.0, 0.20, M)),
        "claude-opus-5" | "claude-opus-4-8" => fast(p(5.0, 25.0, 0.50, M)),
        "claude-opus-4-7" | "claude-opus-4-6" => p(5.0, 25.0, 0.50, M),
        "claude-opus-4-5" => p(5.0, 25.0, 0.50, K200),
        "claude-opus-4-1" | "claude-opus-4" => p(15.0, 75.0, 1.50, K200),
        "claude-sonnet-5-5" => p(2.0, 10.0, 0.10, M),
        "claude-sonnet-5" => p(2.0, 10.0, 0.20, M),
        "claude-sonnet-4-6" => p(3.0, 15.0, 0.30, M),
        "claude-sonnet-4-5" | "claude-sonnet-4" => p(3.0, 15.0, 0.30, K200),
        "claude-haiku-5-5" => ModelPrice { long_prompt: Some(5.0), ..p(0.10, 0.50, 0.01, M) },
        "claude-haiku-4-5" => p(1.0, 5.0, 0.10, K200),
        "claude-3-5-haiku" => p(0.80, 4.0, 0.08, K200),
        _ => return None,
    })
}

/// A model id from a short name: `fable-5-2` → `claude-fable-5-2`. `None` without a price.
pub fn resolve(name: &str) -> Option<String> {
    let id = if name.starts_with("claude-") { name.to_string() } else { format!("claude-{name}") };
    price(&id).map(|_| id)
}

/// `claude-opus-5-5` → `Opus 5.5`, `claude-3-5-haiku` → `Haiku 3.5`; anything that is not a
/// Claude model id comes back as it is.
pub fn display_name(model: &str) -> String {
    let Some(rest) = normalize(model).strip_prefix("claude-") else { return model.to_string() };
    let (mut family, mut version) = (None, Vec::new());
    for part in rest.split('-') {
        match part.bytes().all(|b| b.is_ascii_digit()) {
            true => version.push(part),
            false if family.is_none() => family = Some(part),
            false => return model.to_string(),
        }
    }
    let Some(family) = family else { return model.to_string() };
    let mut chars = family.chars();
    let family: String = chars.next().map(|c| c.to_ascii_uppercase()).into_iter().chain(chars).collect();
    if version.is_empty() { family } else { format!("{family} {}", version.join(".")) }
}

/// USD for each kind of token.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CostLines {
    pub input: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
    pub output: f64,
    pub web_search: f64,
}

impl CostLines {
    /// What every input token cost: uncached, written to the cache, read from it.
    pub fn input_total(&self) -> f64 {
        self.input + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }

    pub fn total(&self) -> f64 {
        self.input_total() + self.output + self.web_search
    }

    pub fn add(&mut self, other: &CostLines) {
        self.input += other.input;
        self.cache_write_5m += other.cache_write_5m;
        self.cache_write_1h += other.cache_write_1h;
        self.cache_read += other.cache_read;
        self.output += other.output;
        self.web_search += other.web_search;
    }
}

/// `tokens` at `price`'s rates: in fast mode, and with prompts over `LONG_PROMPT`, when the
/// flags say so. Web searches cost the same either way.
pub fn price_tokens(price: &ModelPrice, tokens: &Tokens, fast: bool, long_prompt: bool) -> CostLines {
    let mut mult = if fast { price.fast_mult } else { 1.0 };
    if long_prompt && let Some(factor) = price.long_prompt {
        mult *= factor;
    }
    let usd = |n: u64, per_m: f64| n as f64 * per_m * mult / 1e6;
    CostLines {
        input: usd(tokens.input, price.input),
        cache_write_5m: usd(tokens.cache_write_5m, price.cache_write_5m()),
        cache_write_1h: usd(tokens.cache_write_1h, price.cache_write_1h()),
        cache_read: usd(tokens.cache_read, price.cache_read),
        output: usd(tokens.output, price.output),
        web_search: tokens.web_search as f64 * WEB_SEARCH_USD,
    }
}

/// What one API response cost, or `None` when the model has no known price.
pub fn cost(u: &UsageRow) -> Option<f64> {
    let price = price(&u.model)?;
    Some(price_tokens(&price, &u.tokens(), u.fast, u.prompt_tokens() > LONG_PROMPT).total())
}

pub fn builtin_window(model: &str) -> Option<u64> {
    price(model).map(|p| p.window)
}

pub fn context_window(catalog: &ModelCatalog, model: &str) -> Option<u64> {
    catalog.window(model).or_else(|| builtin_window(model))
}

// ---- agy (plan 2026-11-24-agy-integration, P3 usage-cache.md §2) ----------------------------------
//
// agy names a model with the effort it ran at (`gemini-4-neon-high`, `claude-opus-5-5-high`). The
// suffix comes off agy's names alone (decision 24): Codex's exact ids end in `-max` too, and
// `normalize` is Claude's and the Usage view's. The raw name stays in the calls, the groups and
// `unpriced_models`; prices, long-prompt tiers and windows go by the base name.

const AGY_EFFORTS: [&str; 5] = ["-low", "-medium", "-high", "-xhigh", "-max"];

/// `gemini-4-neon-high` → `gemini-4-neon`, `claude-opus-5-5-high` → `claude-opus-5-5`: an agy
/// model name without the effort suffix at its end (one; a name that is only a suffix stays).
/// For agy's names only.
pub fn agy_base_model(model: &str) -> &str {
    AGY_EFFORTS
        .iter()
        .find_map(|suffix| model.strip_suffix(suffix).filter(|base| !base.is_empty()))
        .unwrap_or(model)
}

/// agy's Gemini models with a price, by base name: what an agy session can be compared as besides
/// Claude's models (`cost::compare_agy`).
pub const GEMINI_MODELS: &[&str] =
    &["gemini-4-neon", "gemini-4-carbon", "gemini-4-argon", "gemini-4-hydrogen", "gemini-3.8-flash", "gemini-3.5-flash-lite"];

/// The Standard rates of an agy call's model, by its base name, or `None` without a public price:
/// GPT-OSS 120B (OpenAI sells no API of it; Google Cloud's price has no cache read), the
/// orchestrator, Hydrogen's sonar and tiered models, a Claude thinking model, an unknown one.
/// Claude's models are Claude's table's, as Claude's names have them. Gemini's (Gemini API, Paid
/// Tier, verified 2026-11-26, `kb/refs/gemini-api-pricing.md`) have no long-prompt tier, no fast
/// mode, and only the doubled prices of Carbon, Argon (from 2026-12-01) and 3.8 Flash (from
/// 2027-01-01), whatever a call's date (decision 26: calls before those dates are priced high).
/// agy writes no cache write. The `window` of a Gemini price is not agy's: `agy_window` has those.
pub fn agy_price(model: &str) -> Option<ModelPrice> {
    let base = agy_base_model(model);
    let gemini = |input, cache_read, output| Some(p(input, output, cache_read, 0));
    match base {
        "gemini-4-neon" => gemini(3.00, 0.15, 15.00),
        "gemini-4-hydrogen" => gemini(1.50, 0.075, 7.50),
        "gemini-4-carbon" | "gemini-4-argon" => gemini(4.00, 0.20, 20.00),
        "gemini-3.8-flash" => gemini(1.50, 0.15, 7.50),
        "gemini-3.5-flash-lite" => gemini(0.30, 0.03, 2.50),
        _ if base.starts_with("claude-") => price(base),
        _ => None,
    }
}

/// Whether an agy call of `model` with a prompt (uncached input and cache reads) of `prompt`
/// tokens is past its model's long-prompt threshold: Claude's `LONG_PROMPT` for a Claude model
/// (Claude's rule: its groups split there, and `ModelPrice::long_prompt` says whether the price
/// changes), never for Gemini (G1 lists no long-prompt tier) or a model with no known tier.
/// Groups, the ledger's hours and prices all use it.
pub fn agy_long_prompt(model: &str, prompt: u64) -> bool {
    agy_base_model(model).starts_with("claude-") && prompt > LONG_PROMPT
}

/// The context window of an agy call's model, apart from its price (`None`: not known). Neon's
/// and 3.8 Flash's are the ones agy itself records in `gen_metadata` and Antigravity states
/// (512,000 and 256,000: decisions 24, 29), not the API's 1,048,576; the other Gemini 4 models'
/// and GPT-OSS 120B's are their model pages'; Claude's are Claude's table's. 3.5 Flash-Lite's is not
/// known.
pub fn agy_window(model: &str) -> Option<u64> {
    match agy_base_model(model) {
        "gemini-4-neon" => Some(512_000),
        "gemini-3.8-flash" => Some(256_000),
        "gemini-4-hydrogen" | "gemini-4-carbon" | "gemini-4-argon" => Some(1_048_576),
        "gpt-oss-120b" => Some(131_072),
        base if base.starts_with("claude-") => builtin_window(base),
        _ => None,
    }
}

/// Models with verified OpenAI Standard API prices. Codex keeps the exact model id.
pub const OPENAI_MODELS: &[&str] = &["gpt-6.3-astra", "gpt-6.2-astra", "gpt-6.2-sol", "gpt-6.1-terra", "gpt-6.1-sol", "gpt-6-astra"];

/// Standard USD rates per million tokens, verified 2026-11-25 and 2026-12-21 (GPT-6.3 Astra) (kb/refs/openai-api-pricing.md).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpenAiPrice {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write_30m: f64,
    pub cache_write_12h: f64,
    pub output: f64,
    pub long_prompt: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum PromptTier {
    #[default]
    Unknown,
    Standard,
    Long,
}

impl OpenAiPrice {
    pub fn tier(self, input: Option<u64>) -> PromptTier {
        match input {
            Some(input) if input > self.long_prompt => PromptTier::Long,
            Some(_) => PromptTier::Standard,
            None => PromptTier::Unknown,
        }
    }
}

/// Resolve the exact published OpenAI id under the recorded model provider. A Claude-style
/// suffix normalization could treat an unpublished OpenAI id as a verified one.
pub fn openai_price(provider: Option<&str>, model: &str) -> Option<OpenAiPrice> {
    if provider != Some("openai") {
        return None;
    }
    let (input, cache_read, cache_write_30m, cache_write_12h, output, long_prompt) = match model {
        "gpt-6-astra" => (10.0, 1.0, 12.5, 25.0, 50.0, 272_000),
        "gpt-6.1-sol" => (2.0, 0.10, 2.50, 5.0, 10.0, 272_000),
        "gpt-6.2-astra" => (8.0, 0.40, 10.0, 20.0, 40.0, 272_000),
        "gpt-6.3-astra" => (8.0, 0.40, 10.0, 20.0, 40.0, 272_000),
        "gpt-6.2-sol" => (2.0, 0.10, 2.50, 5.0, 10.0, 272_000),
        "gpt-6.1-terra" => (1.0, 0.05, 1.25, 2.50, 5.0, 272_000),
        _ => return None,
    };
    Some(OpenAiPrice { input, cache_read, cache_write_30m, cache_write_12h, output, long_prompt })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheRetention {
    Minutes30,
    Hours12,
}

/// Individual applicable costs, with unknown token counts or rates represented by `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodexCostLines {
    pub input: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
    pub output: Option<f64>,
}

impl CodexCostLines {
    pub fn complete(self) -> bool {
        [self.input, self.cache_read, self.cache_write, self.output].into_iter().all(|usd| usd.is_some())
    }

    /// Amount covered by the estimate. Partial evidence of only zero charges does not establish
    /// an amount. A fully observed, zero-token response does establish zero.
    pub fn total(self) -> Option<f64> {
        let total: f64 = [self.input, self.cache_read, self.cache_write, self.output].into_iter().flatten().sum();
        (self.complete() || total > 0.0).then_some(total)
    }
}

/// Known dollars and missing prices for a single token bucket across responses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodexCostBucket {
    pub usd: f64,
    pub missing: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodexCostBreakdown {
    pub input: CodexCostBucket,
    pub cache_read: CodexCostBucket,
    pub cache_write: CodexCostBucket,
    pub output: CodexCostBucket,
}

impl CodexCostBreakdown {
    pub(crate) fn record(&mut self, lines: CodexCostLines) {
        let bucket = |usd: Option<f64>| CodexCostBucket { usd: usd.unwrap_or_default(), missing: u64::from(usd.is_none()) };
        self.add(Self {
            input: bucket(lines.input), cache_read: bucket(lines.cache_read),
            cache_write: bucket(lines.cache_write), output: bucket(lines.output),
        });
    }

    pub fn add(&mut self, other: Self) {
        for (total, bucket) in [
            (&mut self.input, other.input), (&mut self.cache_read, other.cache_read),
            (&mut self.cache_write, other.cache_write), (&mut self.output, other.output),
        ] {
            total.usd += bucket.usd;
            total.missing += bucket.missing;
        }
    }
}

/// Price a Codex response at OpenAI Standard rates. Rollouts do not record cache retention.
pub fn price_openai_tokens(price: OpenAiPrice, tokens: &CodexTokens, retention: Option<CacheRetention>) -> CodexCostLines {
    let (input, output) = match price.tier(tokens.input) {
        PromptTier::Unknown => return CodexCostLines::default(),
        PromptTier::Standard => (1.0, 1.0),
        PromptTier::Long => (2.0, 1.5),
    };
    let write = retention.map(|retention| match retention {
        CacheRetention::Minutes30 => price.cache_write_30m * input,
        CacheRetention::Hours12 => price.cache_write_12h * input,
    });
    price_codex_buckets(tokens, price.input * input, price.cache_read * input, write, price.output * output)
}

/// Compare the shared input, cache read and output quantities under Claude rates. Positive
/// Codex cache writes have no equivalent Claude lifetime bucket.
pub(crate) fn price_codex_as_claude(price: ModelPrice, tokens: &CodexTokens) -> CodexCostLines {
    let Some(prompt) = tokens.input else { return CodexCostLines::default() };
    let mult = if prompt > LONG_PROMPT { price.long_prompt.unwrap_or(1.0) } else { 1.0 };
    price_codex_buckets(tokens, price.input * mult, price.cache_read * mult, None, price.output * mult)
}

fn price_codex_buckets(tokens: &CodexTokens, input: f64, read: f64, write: Option<f64>, output: f64) -> CodexCostLines {
    let usd = |n: u64, rate: f64| n as f64 * rate / 1e6;
    let split = tokens.normal_input();
    let cached = tokens.cache_read_tokens();
    let written = tokens.cache_write.filter(|_| split.is_some()).and_then(|n| match n {
        0 => Some(0.0),
        _ => write.map(|rate| usd(n, rate)),
    });
    CodexCostLines {
        input: split.map(|n| usd(n, input)),
        cache_read: cached.map(|n| usd(n, read)),
        cache_write: written,
        output: tokens.output.map(|n| usd(n, output)),
    }
}

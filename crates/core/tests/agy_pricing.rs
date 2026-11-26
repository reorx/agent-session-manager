//! agy pricing and context windows (plan `2026-11-24-agy-integration`, P3 `usage-cache.md` §2,
//! agy-p3-price): an agy model name loses its effort suffix (agy's names alone: decision 24) and
//! is priced at the Standard rates `kb/refs/gemini-api-pricing.md` and
//! `kb/refs/claude-api-pricing.md` give, Carbon / Argon / 3.8 Flash at their doubled prices
//! whatever the date (decision 26); a model without a public price stays unpriced, never $0;
//! Gemini has no long-prompt tier, Claude keeps its own; windows apart from prices (Neon 512,000,
//! 3.8 Flash 256,000: decisions 24, 29). Fixture: `fixtures/agy_pricing/`
//! (`gen_fixtures.py::agy_pricing_main`), the numbers worked out by hand there.

mod common;

use std::collections::BTreeSet;

use agent_session_core::claude::model_catalog::ModelCatalog;
use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::cost::{agy_call_cost, agy_coverage, compare_agy, compare_codex};
use agent_session_core::index::{Db, Indexer};
use agent_session_core::model::{AgyCall, CodexCall, CodexTokens, CostCoverage, ModelUsage, SessionId, SessionSummary, Tokens};
use agent_session_core::pricing::{self, GEMINI_MODELS, agy_base_model, agy_long_prompt, agy_price, agy_window};
use agent_session_core::usage;
use common::*;

fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

fn p_mixed() -> String { aid(0x61) }
fn p_claude() -> String { aid(0x62) }
fn p_new() -> String { aid(0x63) }
fn p_oss() -> String { aid(0x64) }
fn p_lite() -> String { aid(0x65) }
fn p_neon() -> String { aid(0x66) }

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-12
}

#[track_caller]
fn assert_usd(actual: Option<f64>, expected: f64) {
    let actual = actual.unwrap_or_else(|| panic!("no amount, expected ${expected}"));
    assert!(close(actual, expected), "${actual} is not ${expected}");
}

/// A coverage: its estimate (to 1e-12), complete and unknown calls, never a partly priced one
/// (an agy call's three counts are all known: a priced model prices all of it).
#[track_caller]
fn assert_coverage(c: CostCoverage, usd: Option<f64>, complete: u64, unknown: u64) {
    assert_eq!((c.complete, c.partial, c.unknown), (complete, 0, unknown), "{c:?}");
    match (c.estimated_usd, usd) {
        (Some(a), Some(e)) => assert!(close(a, e), "{c:?}: not ${e}"),
        (a, e) => assert_eq!(a, e, "{c:?}"),
    }
}

fn call(model: Option<&str>, input: u64, cache_read: u64, output: u64) -> AgyCall {
    AgyCall { conversation_id: "c".into(), model: model.map(Into::into), input, cache_read, output, ..Default::default() }
}

/// SplitMix64: random cases that are the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

const EFFORTS: [&str; 5] = ["-low", "-medium", "-high", "-xhigh", "-max"];

// ---- model names ---------------------------------------------------------------------------------

/// One effort suffix comes off the end of an agy name, and only one; a name that is a suffix, or
/// ends in a longer word, stays. Other sources' names are not agy's: `pricing::normalize` (Claude's,
/// and the Usage view's) keeps `-max` / `-high`, and Codex's exact ids are priced as they are.
#[test]
fn an_agy_name_loses_one_effort_suffix_and_other_sources_names_keep_theirs() {
    for (name, base) in [
        ("gemini-4-neon-high", "gemini-4-neon"),
        ("gemini-4-neon-xhigh", "gemini-4-neon"),
        ("gemini-3.8-flash-low", "gemini-3.8-flash"),
        ("claude-opus-5-5-high", "claude-opus-5-5"),
        ("claude-sonnet-5-5-medium", "claude-sonnet-5-5"),
        ("gpt-oss-120b-medium", "gpt-oss-120b"),
        ("gemini-4-hydrogen-tiered-high", "gemini-4-hydrogen-tiered"),
        ("model-max", "model"),
        ("gemini-4-neon-high-low", "gemini-4-neon-high"),
        ("gemini-4-neon", "gemini-4-neon"),
        ("gemini-4-neon-highest", "gemini-4-neon-highest"),
        ("gemini-4-hydrogen-sonar", "gemini-4-hydrogen-sonar"),
        ("gemini-pro-orchestrator", "gemini-pro-orchestrator"),
        ("claude-opus-4-6-thinking", "claude-opus-4-6-thinking"),
        ("-high", "-high"),
        ("", ""),
    ] {
        assert_eq!(agy_base_model(name), base, "{name}");
    }
    // a name without a suffix, with one added, comes back to itself
    let mut rng = Rng(0x5eed_a9e1);
    let alphabet: Vec<char> = "abcdefghijklmnopqrstuvwxyz0123456789.-".chars().collect();
    for _ in 0..2000 {
        let len = 1 + rng.below(16) as usize;
        let base: String = (0..len).map(|_| *rng.pick(&alphabet)).collect();
        if EFFORTS.iter().any(|s| base.ends_with(s) && base.len() > s.len()) {
            continue;
        }
        let suffix = rng.pick(&EFFORTS);
        assert_eq!(agy_base_model(&format!("{base}{suffix}")), base);
        assert_eq!(agy_base_model(&base), base);
    }
    // Claude's and Codex's names are no agy names (decision 24)
    for name in ["gpt-6.2-sol-max", "gpt-6.2-astra-high", "claude-opus-5-5-high"] {
        assert_eq!(pricing::normalize(name), name);
    }
    assert_eq!(pricing::price("claude-opus-5-5-high"), None, "a Claude transcript's name is priced as it is");
    assert_eq!(pricing::openai_price(Some("openai"), "gpt-6.2-sol-max"), None, "an unpublished Codex id stays unpriced");
    let max = CodexCall {
        model_provider: Some("openai".into()),
        model: Some("gpt-6.2-sol-max".into()),
        tokens: CodexTokens { input: Some(1000), cached: Some(0), cache_write: Some(0), output: Some(10), reasoning: Some(0), total: Some(1010) },
        ..CodexCall::default()
    };
    let sol = CodexCall { model: Some("gpt-6.2-sol".into()), ..max.clone() };
    assert_eq!(agent_session_core::cost::codex_call_cost(&max).1.total(), None);
    assert!(agent_session_core::cost::codex_call_cost(&sol).1.total().is_some());
    assert_eq!(compare_codex(&[max], "gpt-6.2-sol"), None, "nothing priced to compare");
}

// ---- rates ---------------------------------------------------------------------------------------

/// A million tokens of each kind at each priced model's Standard rate; Carbon, Argon and 3.8 Flash
/// at the doubled prices (decision 26); Claude's names as agy writes them at Claude's own prices.
#[test]
fn each_priced_agy_model_bills_its_standard_rates() {
    const M: u64 = 1_000_000;
    for (model, input, cache_read, output) in [
        ("gemini-4-neon-high", 3.00, 0.15, 15.00),
        ("gemini-4-neon-low", 3.00, 0.15, 15.00),
        ("gemini-4-hydrogen-medium", 1.50, 0.075, 7.50),
        ("gemini-4-carbon-medium", 4.00, 0.20, 20.00),
        ("gemini-4-argon-high", 4.00, 0.20, 20.00),
        ("gemini-3.8-flash-low", 1.50, 0.15, 7.50),
        ("gemini-3.5-flash-lite", 0.30, 0.03, 2.50),
        ("claude-opus-5-5-high", 4.00, 0.20, 20.00),
        ("claude-sonnet-5-5-low", 2.00, 0.10, 10.00),
        ("claude-haiku-5-5-medium", 0.10, 0.01, 0.50),
    ] {
        // a million of each kind alone (Haiku's long tier aside: under 100,000 for its input)
        let small = if model.starts_with("claude-haiku") { 100_000 } else { M };
        let scale = M as f64 / small as f64;
        assert_usd(agy_call_cost(&call(Some(model), small, 0, 0)).map(|c| c * scale), input);
        assert_usd(agy_call_cost(&call(Some(model), 0, small, 0)).map(|c| c * scale), cache_read);
        assert_usd(agy_call_cost(&call(Some(model), 0, 0, M)), output);
        assert_eq!(agy_price(model).map(|p| p.long_prompt.is_some()), Some(model.starts_with("claude-haiku")), "{model}: only Haiku 5.5 has a tier");
    }
    // the Claude names hit Claude's table as it is
    for (agy, claude) in [("claude-opus-5-5-high", "claude-opus-5-5"), ("claude-sonnet-5-5-medium", "claude-sonnet-5-5"), ("claude-haiku-5-5-low", "claude-haiku-5-5")] {
        assert_eq!(agy_price(agy), pricing::price(claude));
        assert_eq!(agy_window(agy), pricing::builtin_window(claude));
    }
    // the Gemini models a session can be compared as: every Gemini base name agy runs or lists
    // (pricing.md §1) that has a price, and no other (a priced one missing from the list could not
    // be picked as a target)
    let gemini = [
        "gemini-4-neon",
        "gemini-4-hydrogen",
        "gemini-4-carbon",
        "gemini-4-argon",
        "gemini-3.8-flash",
        "gemini-3.5-flash-lite",
        "gemini-pro-orchestrator",
        "gemini-4-hydrogen-sonar",
        "gemini-4-hydrogen-tiered",
    ];
    let priced: BTreeSet<&str> = gemini.into_iter().filter(|m| agy_price(m).is_some()).collect();
    assert_eq!(GEMINI_MODELS.iter().copied().collect::<BTreeSet<_>>(), priced);
    assert_eq!(priced.len(), 6);
    assert_eq!(GEMINI_MODELS.len(), 6, "each once");
    assert!(GEMINI_MODELS.iter().all(|m| agy_base_model(m) == *m), "base names");
}

/// Decision 31: a `claude-*` base name is priced and windowed by Claude's table as it is, not only
/// Claude 5.5's (Sonnet 4.6 at $3 / $0.30 / $15, Opus 4.5's 200,000 window); one the table lacks
/// has neither.
#[test]
fn a_claude_name_outside_claude_5_5_takes_claude_s_table_too() {
    assert_eq!(agy_price("claude-sonnet-4-6-high"), pricing::price("claude-sonnet-4-6"));
    assert!(agy_price("claude-sonnet-4-6-high").is_some());
    assert_usd(agy_call_cost(&call(Some("claude-sonnet-4-6-high"), 1_000, 10_000, 1_000)), 0.003 + 0.003 + 0.015);
    assert_eq!(agy_window("claude-sonnet-4-6-high"), pricing::builtin_window("claude-sonnet-4-6"));
    assert_eq!(agy_window("claude-sonnet-4-6-high"), Some(1_000_000));
    assert_eq!(agy_window("claude-opus-4-5-medium"), Some(200_000));
    assert_eq!(agy_price("claude-foo-high"), None);
    assert_eq!(agy_window("claude-foo-high"), None);
    assert_eq!(agy_call_cost(&call(Some("claude-foo-high"), 1_000, 10_000, 1_000)), None);
}

/// Uncached input and cache reads at their own rates: 20,000 + 3,000 uncached and 43,000 read
/// from the cache at Neon's are 23,000 × $3 + 43,000 × $0.15 + 500 × $15 per million.
#[test]
fn uncached_input_and_cache_reads_are_priced_apart() {
    let neon = call(Some("gemini-4-neon-high"), 23_000, 43_000, 500);
    assert_usd(agy_call_cost(&neon), 0.069 + 0.00645 + 0.0075);
    // the same input all uncached costs more
    assert_usd(agy_call_cost(&call(Some("gemini-4-neon-high"), 66_000, 0, 500)), 0.198 + 0.0075);
}

/// Haiku 5.5's long-prompt tier is Claude's rule (a prompt over 100,000, input and cache reads
/// together, pays five times for all of it); Gemini lists none, so a Neon prompt of any size is
/// priced the same; a model ASM knows no tier of has none.
#[test]
fn gemini_has_no_long_prompt_tier_and_claude_keeps_its_own() {
    let haiku = "claude-haiku-5-5-low";
    assert!(!agy_long_prompt(haiku, 100_000) && agy_long_prompt(haiku, 100_001));
    assert_usd(agy_call_cost(&call(Some(haiku), 1_000, 99_000, 1_000)), 0.0001 + 0.00099 + 0.0005);
    assert_usd(agy_call_cost(&call(Some(haiku), 1_000, 100_000, 1_000)), 0.0005 + 0.005 + 0.0025);
    // Opus 5.5 has a long flag as Claude's groups do, and the same price either side of it
    assert!(agy_long_prompt("claude-opus-5-5-high", 100_001));
    assert_usd(agy_call_cost(&call(Some("claude-opus-5-5-high"), 0, 200_000, 0)), 0.04);
    for model in ["gemini-4-neon-high", "gemini-3.8-flash-low", "gemini-4-carbon-medium", "gpt-oss-120b-medium", "gemini-pro-orchestrator", ""] {
        assert!(!agy_long_prompt(model, 900_000), "{model}");
    }
    assert_usd(agy_call_cost(&call(Some("gemini-4-neon-high"), 0, 900_000, 0)), 0.135);
}

/// A model without a public price (GPT-OSS 120B, the orchestrator, Hydrogen's sonar and tiered
/// models, Claude's thinking ones, a call without a model) has no cost, not $0; a priced model's
/// call of no tokens is a known $0.
#[test]
fn a_model_without_a_public_price_is_unpriced_never_free() {
    for model in [
        Some("gpt-oss-120b-medium"),
        Some("gemini-pro-orchestrator"),
        Some("gemini-pro-orchestrator-high"),
        Some("gemini-4-hydrogen-sonar"),
        Some("gemini-4-hydrogen-tiered-high"),
        Some("claude-opus-4-6-thinking"),
        Some("gemini-4-neon-highest"),
        Some(""),
        None,
    ] {
        assert_eq!(agy_call_cost(&call(model, 1_000, 2_000, 300)), None, "{model:?}");
        assert_eq!(agy_call_cost(&call(model, 0, 0, 0)), None, "{model:?}: no tokens is still no price");
    }
    assert_eq!(agy_call_cost(&call(Some("gemini-4-neon-high"), 0, 0, 0)), Some(0.0));
}

/// Windows apart from prices: Neon's and 3.8 Flash's are agy's own (decisions 24, 29), the other
/// Gemini 4 models' and GPT-OSS's the public ones, Claude's Claude's; a model with a price can have
/// none known (3.5 Flash-Lite), one without a price can have one (GPT-OSS).
#[test]
fn windows_are_known_apart_from_prices() {
    for (model, window) in [
        ("gemini-4-neon-high", Some(512_000)),
        ("gemini-4-neon-xhigh", Some(512_000)),
        ("gemini-3.8-flash-low", Some(256_000)),
        ("gemini-4-hydrogen-high", Some(1_048_576)),
        ("gemini-4-carbon-medium", Some(1_048_576)),
        ("gemini-4-argon-low", Some(1_048_576)),
        ("claude-opus-5-5-high", Some(1_000_000)),
        ("claude-sonnet-5-5-low", Some(1_000_000)),
        ("gpt-oss-120b-medium", Some(131_072)),
        ("gemini-3.5-flash-lite", None),
        ("gemini-pro-orchestrator", None),
        ("gemini-4-hydrogen-tiered-high", None),
        ("", None),
    ] {
        assert_eq!(agy_window(model), window, "{model}");
    }
}

// ---- comparisons ---------------------------------------------------------------------------------

/// The main model is the base model that cost the most (its effort levels together); its calls
/// are priced as the target at the target's own tier (a Neon prompt of 120,100 is past Haiku's
/// 100,000), every other call keeps its price, and a call without one stays unknown on both sides.
#[test]
fn a_comparison_reprices_the_main_model_s_calls_and_says_what_it_covers() {
    let calls = [
        call(Some("gemini-4-neon-high"), 1_000, 0, 100),
        call(Some("gemini-4-neon-low"), 100, 120_000, 60),
        call(Some("gemini-3.8-flash-low"), 500, 0, 50),
        call(Some("claude-sonnet-5-5-low"), 300, 0, 30),
        call(Some("gpt-oss-120b-medium"), 2_000, 0, 500),
    ];
    let c = compare_agy(&calls, "claude-haiku-5-5").unwrap();
    assert_eq!((c.source.as_str(), c.target.as_str(), c.switched_responses), ("gemini-4-neon", "claude-haiku-5-5", 2));
    // actual: Neon 0.0045 + 0.0192, Flash 0.001125, Sonnet 0.0009; GPT-OSS unknown
    assert_eq!((c.actual.complete, c.actual.partial, c.actual.unknown), (4, 0, 1));
    assert_usd(c.actual.estimated_usd, 0.0045 + 0.0192 + 0.001125 + 0.0009);
    assert_eq!(c.actual.complete_usd(), None, "an estimated subtotal, not the whole");
    // predicted: Neon's two at Haiku 0.00015 and 0.0062 (its long tier), the rest as they were
    assert_eq!((c.predicted.complete, c.predicted.partial, c.predicted.unknown), (4, 0, 1));
    assert_usd(c.predicted.estimated_usd, 0.00015 + 0.0062 + 0.001125 + 0.0009);
    // an unpriced target leaves the switched calls unknown
    let oss = compare_agy(&calls, "gpt-oss-120b").unwrap();
    assert_eq!((oss.predicted.complete, oss.predicted.unknown), (2, 3));
    assert_usd(oss.predicted.estimated_usd, 0.001125 + 0.0009);
    // a Gemini target, its effort suffix taken off
    let carbon = compare_agy(&calls, "gemini-4-carbon-high").unwrap();
    assert_eq!(carbon.target, "gemini-4-carbon-high");
    assert_usd(carbon.predicted.estimated_usd, (0.004 + 0.002) + (0.0004 + 0.024 + 0.0012) + 0.001125 + 0.0009);
    // nothing priced: no main model, no comparison
    assert_eq!(compare_agy(&[call(Some("gpt-oss-120b-medium"), 1, 1, 1), call(None, 1, 1, 1)], "claude-opus-5-5"), None);
    assert_eq!(compare_agy(&[], "claude-opus-5-5"), None);
}

/// D4 (agy-p4-review): the main model `asm` and the app show for an agy row
/// (`cost::session_model`) is the Cost tab's comparison source (`compare_agy`) whenever a call is
/// priced: a priced model beats an unpriced one at the same known $0, more calls breaking a tie
/// only after that; nothing priced, the one with the most calls; no usage, the base name of the
/// first model its log named.
#[test]
fn an_agy_row_s_main_model_is_its_comparison_s_source() {
    use agent_session_core::cost::{agy_primary_model, session_model};
    let group = |model: &str, responses, cost_usd| ModelUsage { model: model.into(), responses, cost_usd, ..Default::default() };
    let calls = [call(Some("gemini-4-neon-high"), 0, 0, 0), call(Some("gpt-oss-120b-medium"), 10, 0, 1), call(Some("gpt-oss-120b-medium"), 10, 0, 1)];
    assert_eq!(compare_agy(&calls, "claude-opus-5-5").unwrap().source, "gemini-4-neon");
    for usage in [
        [group("gemini-4-neon-high", 1, Some(0.0)), group("gpt-oss-120b-medium", 2, None)],
        [group("gpt-oss-120b-medium", 2, None), group("gemini-4-neon-high", 1, Some(0.0))],
    ] {
        assert_eq!(agy_primary_model(&usage), Some("gemini-4-neon"), "{usage:?}");
    }
    assert_eq!(agy_primary_model(&[group("gpt-oss-120b-medium", 2, None), group("gemini-pro-orchestrator", 1, None), group("", 3, None)]), Some("gpt-oss-120b"));
    assert_eq!(agy_primary_model(&[group("", 3, None)]), None, "an unknown model is no main model");
    let mut s = SessionSummary::agy("a1", None, Default::default());
    assert_eq!(session_model(&s), None);
    s.models = ["gemini-4-neon-high".to_string(), "gpt-oss-120b-medium".to_string()].into();
    assert_eq!(session_model(&s), Some("gemini-4-neon"), "no usage: the first named model's base name");
    s.model_usage = vec![group("gpt-oss-120b-medium", 1, None)];
    assert_eq!(session_model(&s), Some("gpt-oss-120b"), "usage first");
}

/// Two base models that cost the same: the main one is the one with more calls (as Claude's and
/// Codex's `primary_model`), whichever came first. Neon's one call of 2,000 output tokens and
/// Opus 5.5's two of 750 each are $0.03 either way.
#[test]
fn a_tie_in_cost_goes_to_the_model_with_more_calls() {
    let neon = call(Some("gemini-4-neon-high"), 0, 0, 2_000);
    let opus = call(Some("claude-opus-5-5-high"), 0, 0, 750);
    assert_eq!(agy_call_cost(&neon), Some(agy_call_cost(&opus).unwrap() + agy_call_cost(&opus).unwrap()), "an exact tie");
    for calls in [[neon.clone(), opus.clone(), opus.clone()], [opus.clone(), opus.clone(), neon.clone()]] {
        let c = compare_agy(&calls, "gemini-4-carbon").unwrap();
        assert_eq!((c.source.as_str(), c.switched_responses), ("claude-opus-5-5", 2), "{calls:?}");
    }
}

/// Compared as its own main model, a session's estimate does not change; whatever the calls, the
/// coverage counts every call once, and the session's priced calls sum to its estimate.
#[test]
fn compared_as_itself_a_session_costs_the_same_and_every_call_counts_once() {
    let models = [
        Some("gemini-4-neon-high"),
        Some("gemini-4-neon-low"),
        Some("gemini-3.8-flash-low"),
        Some("gemini-4-carbon-medium"),
        Some("claude-opus-5-5-high"),
        Some("claude-haiku-5-5-low"),
        Some("gpt-oss-120b-medium"),
        Some("gemini-pro-orchestrator"),
        None,
    ];
    let mut rng = Rng(0xa9e1_c057);
    for _ in 0..500 {
        let calls: Vec<AgyCall> = (0..1 + rng.below(12))
            .map(|_| call(*rng.pick(&models), rng.below(300_000), rng.below(300_000), rng.below(20_000)))
            .collect();
        let known: Vec<f64> = calls.iter().filter_map(agy_call_cost).collect();
        let Some(c) = compare_agy(&calls, "claude-opus-5-5") else {
            assert!(known.is_empty());
            continue;
        };
        let n = calls.len() as u64;
        assert_eq!(c.actual.complete + c.actual.partial + c.actual.unknown, n);
        assert_eq!(c.predicted.complete + c.predicted.partial + c.predicted.unknown, n);
        assert_eq!(c.actual.complete, known.len() as u64);
        assert!(close(c.actual.estimated_usd.unwrap(), known.iter().sum()));
        let itself = compare_agy(&calls, &c.source).unwrap();
        assert_eq!(itself.predicted, itself.actual);
        assert_eq!(itself.actual, c.actual);
    }
}

// ---- the index -----------------------------------------------------------------------------------

struct Home {
    _tmp: tempfile::TempDir,
    db: Db,
}

fn home() -> Home {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("claude/projects")).unwrap();
    let agy = agy_copy("agy_pricing", &tmp.path().join("agy"));
    let mut db = Db::open(&tmp.path().join("index.sqlite")).unwrap();
    Indexer::new(ClaudeDir::new(tmp.path().join("claude")), None).with_agy(agy).scan(&mut db, &mut |_| {}).unwrap();
    Home { _tmp: tmp, db }
}

fn row(db: &Db, native: &str) -> SessionSummary {
    db.session(&SessionId::agy(native)).unwrap().unwrap_or_else(|| panic!("no agy row for {native}"))
}

fn names(models: &[&str]) -> BTreeSet<String> {
    models.iter().map(|m| m.to_string()).collect()
}

/// (model, long prompt, responses, cost) of each group, by model.
fn group_costs(s: &SessionSummary) -> Vec<(String, bool, u64, Option<f64>)> {
    let mut g: Vec<_> = s.model_usage.iter().map(|g| (g.model.clone(), g.long_prompt, g.responses, g.cost_usd)).collect();
    g.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    g
}

#[track_caller]
fn assert_groups(s: &SessionSummary, expected: &[(&str, bool, u64, Option<f64>)]) {
    let actual = group_costs(s);
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (a, e) in actual.iter().zip(expected) {
        assert_eq!((a.0.as_str(), a.1, a.2), (e.0, e.1, e.2), "{actual:?}");
        match (a.3, e.3) {
            (Some(a), Some(e)) => assert!(close(a, e), "{actual:?}"),
            (a, e) => assert_eq!(a, e, "{actual:?}"),
        }
    }
}

/// A row's cost is its priced calls' (worked out in the fixture), its unpriced models listed by
/// the names agy wrote (`""` for no model: decision 29); its groups keep the raw names, each with
/// its own cost or none; Ctx is the last call's whole input over its model's window.
#[test]
fn a_row_s_cost_is_its_priced_calls_and_its_unpriced_models_are_listed() {
    let h = home();
    let catalog = ModelCatalog::default();
    let mixed = row(&h.db, &p_mixed());
    assert_usd(mixed.cost_usd, 0.1299);
    assert_eq!(mixed.unpriced_models, names(&["", "gemini-pro-orchestrator", "gpt-oss-120b-medium"]));
    assert_eq!((mixed.tokens_in, mixed.tokens_cache_read, mixed.tokens_out, mixed.tokens_cache_write), (17_500, 286_000, 3_650, 0));
    assert_groups(
        &mixed,
        &[
            ("", false, 1, None),
            ("gemini-4-neon-high", false, 1, Some(0.0735)),
            ("gemini-4-neon-low", false, 1, Some(0.0564)),
            ("gemini-pro-orchestrator", false, 1, None),
            ("gpt-oss-120b-medium", false, 1, None),
        ],
    );
    assert_coverage(agy_coverage(&mixed.model_usage), Some(0.0735 + 0.0564), 2, 3);
    // the last call names no model: no window, the tokens still known
    assert_eq!((mixed.context_tokens, mixed.context_peak, mixed.context_model.as_deref()), (Some(500), Some(200_000), None));
    assert_eq!(mixed.context_ratio(&catalog), None);

    let claude = row(&h.db, &p_claude());
    assert_usd(claude.cost_usd, 0.03939);
    assert!(claude.unpriced_models.is_empty());
    assert_groups(
        &claude,
        &[
            ("claude-haiku-5-5-low", false, 1, Some(0.00159)),
            ("claude-haiku-5-5-low", true, 1, Some(0.008)),
            ("claude-opus-5-5-high", false, 1, Some(0.0158)),
            ("claude-sonnet-5-5-medium", false, 1, Some(0.014)),
        ],
    );
    assert_eq!(claude.context_ratio(&catalog), Some(2_000.0 / 1_000_000.0));
    assert_eq!(agy_coverage(&claude.model_usage).complete_usd().map(|u| (u * 1e8).round()), Some(3_939_000.0));

    let new = row(&h.db, &p_new());
    assert_usd(new.cost_usd, 0.2275);
    assert_eq!(new.unpriced_models, names(&["gemini-4-hydrogen-sonar", "gemini-4-hydrogen-tiered-high"]));
    assert_groups(
        &new,
        &[
            ("gemini-3.8-flash-high", false, 1, Some(0.0375)),
            ("gemini-4-argon-high", false, 1, Some(0.08)),
            ("gemini-4-carbon-medium", false, 1, Some(0.08)),
            ("gemini-4-hydrogen-sonar", false, 1, None),
            ("gemini-4-hydrogen-tiered-high", false, 1, None),
            ("gemini-4-hydrogen-xhigh", false, 1, Some(0.03)),
        ],
    );
    assert_eq!(new.context_ratio(&catalog), Some(110_000.0 / 256_000.0));

    let oss = row(&h.db, &p_oss());
    assert_eq!(oss.cost_usd, None, "no price is no amount, not $0");
    assert_eq!(oss.unpriced_models, names(&["gpt-oss-120b-medium"]));
    assert_eq!(oss.context_ratio(&catalog), Some(0.5), "a window without a price");
    assert_coverage(agy_coverage(&oss.model_usage), None, 0, 1);

    let lite = row(&h.db, &p_lite());
    assert_usd(lite.cost_usd, 0.0055);
    assert_eq!((lite.context_tokens, lite.context_ratio(&catalog)), (Some(10_000), None), "a price without a window");

    let neon = row(&h.db, &p_neon());
    assert_usd(neon.cost_usd, 0.1005);
    assert_eq!(neon.context_ratio(&catalog), Some(0.5), "256,000 of Neon's 512,000");
}

/// What a row's groups and the agy ledger's hours say prices to the row's cost again: each group
/// at its model's price (`pricing::price_tokens` with its long-prompt flag) is its stored cost, and
/// the ledger's hours at `pricing::agy_price` (`usage::hour_totals`) sum to the rows' costs with
/// the same unpriced calls. Neon's 200,000 prompt is no long prompt; Haiku's 101,000 is.
#[test]
fn groups_and_ledger_hours_price_again_to_the_row_s_cost() {
    let h = home();
    let rows: Vec<SessionSummary> =
        [p_mixed(), p_claude(), p_new(), p_oss(), p_lite(), p_neon()].iter().map(|id| row(&h.db, id)).collect();
    for s in &rows {
        for g in &s.model_usage {
            let again = agy_price(&g.model).map(|p| pricing::price_tokens(&p, &g.tokens, g.fast, g.long_prompt).total());
            match (again, g.cost_usd) {
                (Some(a), Some(b)) => assert!(close(a, b), "{} {}: {a} vs {b}", s.id, g.model),
                (a, b) => assert_eq!(a, b, "{} {}", s.id, g.model),
            }
        }
    }
    let ledger = h.db.agy_ledger_usage(None).unwrap().unwrap();
    for s in &rows {
        let hours = &ledger.iter().find(|u| u.session.id == s.id.row_key()).unwrap_or_else(|| panic!("{} not in the ledger", s.id)).hours;
        let mut total = usage::Totals::default();
        for h in hours {
            total.add(&usage::hour_totals(h, &agy_price));
        }
        let unpriced: u64 = s.model_usage.iter().filter(|g| g.cost_usd.is_none()).map(|g| g.responses).sum();
        assert_eq!(total.unpriced_responses, unpriced, "{}", s.id);
        assert!(close(total.cost.total(), s.cost_usd.unwrap_or(0.0)), "{}: {} vs {:?}", s.id, total.cost.total(), s.cost_usd);
        let long: Vec<(&str, bool)> = hours.iter().map(|h| (h.model.as_str(), h.long_prompt)).filter(|(_, l)| *l).collect();
        let expected: &[(&str, bool)] = if s.id == SessionId::agy(p_claude()) { &[("claude-haiku-5-5-low", true)] } else { &[] };
        assert_eq!(long, expected, "{}", s.id);
    }
}

/// The index's calls of a row compare as Codex's do (`Db::agy_counted_calls`): Neon's two effort
/// levels are one main model, priced as Opus 5.5; the calls without a price stay unknown on both
/// sides, so the comparison is an estimated subtotal.
#[test]
fn a_row_s_calls_compare_as_another_model() {
    let h = home();
    let calls = h.db.agy_counted_calls(&SessionId::agy(p_mixed())).unwrap();
    let c = compare_agy(&calls, "claude-opus-5-5").unwrap();
    assert_eq!((c.source.as_str(), c.switched_responses), ("gemini-4-neon", 2));
    assert_coverage(c.actual, Some(0.0735 + 0.0564), 2, 3);
    assert_coverage(c.predicted, Some((0.04 + 0.018 + 0.04) + (0.016 + 0.0392 + 0.02)), 2, 3);
    assert_eq!(c.predicted.complete_usd(), None);
    // Claude's own: Opus is the main model; as Neon
    let calls = h.db.agy_counted_calls(&SessionId::agy(p_claude())).unwrap();
    let c = compare_agy(&calls, "gemini-4-neon").unwrap();
    assert_eq!((c.source.as_str(), c.switched_responses), ("claude-opus-5-5", 1));
    assert_eq!(c.actual.complete_usd().map(|u| (u * 1e8).round()), Some(3_939_000.0));
    assert_usd(c.predicted.complete_usd(), 0.003 + 0.00135 + 0.0075 + 0.008 + 0.00159 + 0.014);
    // nothing priced
    let calls = h.db.agy_counted_calls(&SessionId::agy(p_oss())).unwrap();
    assert_eq!(compare_agy(&calls, "claude-opus-5-5"), None);
}

/// A group of the index is Claude's `ModelUsage` with agy's raw model name; a table of groups
/// without one priced call has no amount at all (not $0).
#[test]
fn coverage_of_groups_without_a_priced_call_has_no_amount() {
    let unpriced = ModelUsage { model: "gpt-oss-120b-medium".into(), responses: 3, tokens: Tokens { input: 10, ..Default::default() }, ..Default::default() };
    assert_eq!(agy_coverage(&[unpriced.clone()]), CostCoverage { estimated_usd: None, complete: 0, partial: 0, unknown: 3 });
    assert_eq!(agy_coverage(&[]), CostCoverage::default());
    let priced = ModelUsage { model: "gemini-4-neon-high".into(), responses: 2, cost_usd: Some(0.0), ..Default::default() };
    assert_eq!(agy_coverage(&[unpriced, priced]), CostCoverage { estimated_usd: Some(0.0), complete: 2, partial: 0, unknown: 3 });
}

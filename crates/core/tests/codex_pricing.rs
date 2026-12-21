use agent_session_core::cost::compare_codex;
use agent_session_core::model::{CodexCall, CodexTokens};
use agent_session_core::pricing::{self, CacheRetention, PromptTier};

fn usage(input: u64, cached: u64, write: u64, output: u64, reasoning: u64) -> CodexTokens {
    CodexTokens { input: Some(input), cached: Some(cached), cache_write: Some(write), output: Some(output), reasoning: Some(reasoning), total: Some(input + output) }
}

fn call(provider: &str, model: &str, tokens: CodexTokens) -> CodexCall {
    CodexCall { model_provider: Some(provider.into()), model: Some(model.into()), tokens, ..CodexCall::default() }
}

#[test]
fn codex_bills_each_input_bucket_and_output_includes_reasoning() {
    let tokens = usage(1_000, 600, 100, 200, 80);
    assert_eq!(tokens.normal_input(), Some(300));
    assert_eq!(tokens.cache_hit_ratio(), Some(0.6));
    let price = pricing::openai_price(Some("openai"), "gpt-6.2-sol").unwrap();
    let cost = pricing::price_openai_tokens(price, &tokens, Some(CacheRetention::Minutes30));
    assert_eq!(cost.input, Some(0.0006));
    assert_eq!(cost.cache_read, Some(0.00006));
    assert_eq!(cost.cache_write, Some(0.00025));
    assert_eq!(cost.output, Some(0.002));
    assert!((cost.total().unwrap() - 0.00291).abs() < 1e-12);
    let cost = pricing::price_openai_tokens(price, &tokens, None);
    assert_eq!(cost.cache_write, None);
    assert!(!cost.complete());
    assert!((cost.total().unwrap() - 0.00266).abs() < 1e-12);
}

#[test]
fn astra_63_is_first_in_the_menu_and_billed_only_for_openai() {
    let model = "gpt-6.3-astra";
    assert_eq!(pricing::OPENAI_MODELS[0], model);
    for provider in [None, Some(""), Some("third-party")] {
        assert!(pricing::openai_price(provider, model).is_none());
    }
    let price = pricing::openai_price(Some("openai"), model).unwrap();
    for (prompt, input, read, output, total, write) in [
        (272_000, 0.016, 0.108, 0.008, 0.132, 0.001),
        (273_000, 0.048, 0.216, 0.012, 0.276, 0.002),
    ] {
        let tokens = usage(prompt, 270_000, 0, 200, 80);
        let cost = pricing::price_openai_tokens(price, &tokens, None);
        assert_eq!((cost.input, cost.cache_read, cost.output), (Some(input), Some(read), Some(output)));
        assert!((cost.total().unwrap() - total).abs() < 1e-12);
        let written = usage(prompt, 270_000, 100, 200, 80);
        for (ttl, expected) in [(CacheRetention::Minutes30, write), (CacheRetention::Hours12, write * 2.0)] {
            assert_eq!(pricing::price_openai_tokens(price, &written, Some(ttl)).cache_write, Some(expected));
        }
    }
}

#[test]
fn codex_long_prompt_rates_apply_to_the_whole_request_at_each_models_threshold() {
    for &model in pricing::OPENAI_MODELS {
        let price = pricing::openai_price(Some("openai"), model).unwrap();
        assert_eq!(price.tier(Some(272_000)), PromptTier::Standard);
        assert_eq!(price.tier(Some(272_001)), PromptTier::Long);
    }
    let price = pricing::openai_price(Some("openai"), "gpt-6.2-sol").unwrap();
    let exact = pricing::price_openai_tokens(price, &usage(272_000, 271_900, 0, 200, 80), None);
    let long = pricing::price_openai_tokens(price, &usage(272_001, 271_901, 0, 200, 80), None);
    assert_eq!((exact.input, exact.cache_read, exact.output), (Some(0.0002), Some(0.02719), Some(0.002)));
    assert_eq!((long.input, long.output), (Some(0.0004), Some(0.003)));
    assert!((long.cache_read.unwrap() - 0.0543802).abs() < 1e-12);
}

#[test]
fn unknown_or_unpublished_codex_prices_never_become_free() {
    for (provider, model) in [
        (Some("example"), "gpt-6.2-sol"),
        (None, "gpt-6.2-sol"),
        (Some("openai"), "gpt-6.2-sol-20990101"),
        (Some("openai"), "gpt-6-preview"),
    ] {
        assert!(pricing::openai_price(provider, model).is_none());
    }
    let price = pricing::openai_price(Some("openai"), "gpt-6.2-sol").unwrap();
    let incomplete = CodexTokens { input: Some(1000), cached: Some(0), cache_write: None, output: Some(0), ..Default::default() };
    let zero = usage(0, 0, 0, 0, 0);
    assert_eq!(pricing::price_openai_tokens(price, &incomplete, None).total(), None);
    assert_eq!(pricing::price_openai_tokens(price, &zero, None).total(), Some(0.0));
    let contradicts = usage(10, 9, 2, 3, 1);
    let lines = pricing::price_openai_tokens(price, &contradicts, None);
    assert_eq!((lines.input, lines.cache_read, lines.cache_write, lines.output), (None, None, None, Some(0.00003)));
}

#[test]
fn codex_comparison_keeps_other_calls_and_reports_incomplete_buckets_and_targets() {
    let calls = [
        call("openai", "gpt-6.2-sol", usage(272_001, 271_901, 100, 200, 80)),
        call("openai", "gpt-6.1-terra", usage(1000, 0, 0, 200, 80)),
        call("third-party", "gpt-6.2-sol", usage(999_000, 0, 0, 300, 11)),
    ];
    let compare = compare_codex(&calls, "gpt-6.2-astra").unwrap();
    assert_eq!(compare.source, "gpt-6.2-sol");
    assert_eq!(compare.switched_responses, 1);
    assert_eq!((compare.actual.complete, compare.actual.partial, compare.actual.unknown), (1, 1, 1));
    assert!((compare.actual.estimated_usd.unwrap() - 0.0593802).abs() < 1e-12);
    assert_eq!((compare.predicted.complete, compare.predicted.partial, compare.predicted.unknown), (1, 1, 1));
    assert!((compare.predicted.estimated_usd.unwrap() - 0.2315208).abs() < 1e-12);
    assert_eq!(compare.predicted.complete_usd(), None);
    let missing = compare_codex(&calls, "gpt-unknown").unwrap();
    assert_eq!((missing.predicted.complete, missing.predicted.partial, missing.predicted.unknown), (1, 0, 2));
    assert_eq!(missing.predicted.estimated_usd, Some(0.002));
    assert_eq!(missing.predicted.complete_usd(), None);
    let cross = compare_codex(&calls, "claude-haiku-5-5").unwrap();
    assert_eq!(cross.predicted.complete_usd(), None);
    assert!((cross.predicted.estimated_usd.unwrap() - 0.01609505).abs() < 1e-12);

    let standard_at_source = [call("openai", "gpt-6.2-sol", usage(120_000, 119_900, 0, 200, 80))];
    let long_at_target = compare_codex(&standard_at_source, "claude-haiku-5-5").unwrap();
    assert!((long_at_target.actual.complete_usd().unwrap() - 0.01419).abs() < 1e-12);
    assert!((long_at_target.predicted.complete_usd().unwrap() - 0.006545).abs() < 1e-12);
}

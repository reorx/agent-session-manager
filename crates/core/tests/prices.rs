use agent_session_core::{config, model::Provider::*, prices::*, pricing::{self, PriceSource::*, Rejected::*}};
use std::collections::BTreeSet;
use serde_json::json;

const OPEN: &[u8] = include_bytes!("fixtures/prices/openai");
const GOOGLE: &[u8] = include_bytes!("fixtures/prices/google");
const CLAUDE: &[u8] = include_bytes!("fixtures/prices/anthropic");
const BACKUP: &[u8] = include_bytes!("fixtures/prices/modelsdev.json");

#[test]
fn published_catalogs_agree_except_known_price_differences() {
    let backup = parse_models_dev(BACKUP).unwrap();
    let mut common = 0;
    for (provider, bytes) in [("openai", OPEN), ("anthropic", CLAUDE), ("google", GOOGLE)] {
        for (name, price) in parse_pi(bytes).unwrap() {
            if let Some(other) = backup[provider].get(&name) {
                common += 1;
                if name == "gpt-5.6-sol" {
                    assert_eq!((price.input, other.input), (4., 5.));
                    assert_eq!((price.tiers[0].input, other.tiers[0].input), (8.,10.));
                } else if matches!(name.as_str(),"gemini-3.8-flash"|"gemini-3.7-flash"|"gemini-3.6-flash"|"gemini-flash-latest"|"gemini-2.5-pro") {
                    assert_eq!((price.input, other.input), (0.75, 1.5));
                } else {
                    assert_eq!(&price, other, "{name}");
                }
            }
        }
    }
    assert!(common >= 25);
    assert_eq!(parse_pi(OPEN).unwrap()["gpt-6.3-astra"].tiers[0].above, 272000);
    assert_eq!(parse_pi(CLAUDE).unwrap()["claude-haiku-5-5"].tiers[0].above, 100000);
    let g = parse_pi(GOOGLE).unwrap();
    assert!(g["gemini-helium"].tiers.is_empty());
    assert_eq!(g["gemini-3.1-pro-preview"].tiers[0].above, 200000);
    assert_eq!(g["gemma-4-26b-a4b-it"].input, 0.);
}

#[test]
fn formats_and_arbitrary_input() {
    let row = json!({"id":"x","cost":{"input":1,"output":5,"cacheRead":0.1}});
    for v in [json!([row]), json!({"models":[row]}), json!({"x":row})] {
        assert_eq!(parse_pi(v.to_string().as_bytes()).unwrap()["x"].input, 1.);
    }
    let mut seed = 1729u64;
    let mut next = || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1); seed };
    for _ in 0..1000 {
        let bytes = (0..next()%128).map(|_| next() as u8).collect::<Vec<_>>();
        let mut v = json!(next());
        for _ in 0..next()%12 {
            v = match next()%5 {
                0 => json!([v]), 1 => json!({"models":v}), 2 => json!({"x":{"cost":v}}),
                3 => json!({"tiers":[v]}), _ => json!({"input":v,"output":1,"cacheRead":1}),
            };
        }
        for data in [bytes, serde_json::to_vec(&v).unwrap()] {
            let _ = parse_pi(&data);
            let _ = parse_models_dev(&data);
        }
        let rate = f64::from_bits(next());
        let mut file = PriceFile::default();
        let mut pi = Catalog::default();
        pi.models.insert("claude-new".into(), CatalogPrice {input:rate,output:1.,cache_read:0.1,..Default::default()});
        file.providers.entry("anthropic".into()).or_default().pi = Some(pi);
        let effective = file.overlay().price("claude-new");
        assert_eq!(effective.is_some(), (f64::MIN_POSITIVE..=10000.).contains(&rate));
        if let Some(p) = effective {
            assert!(!p.fast_known);
            assert!(p.input > 0. && p.input <= 10000.);
            assert_eq!(p.input, rate);
        }
    }
}

struct Fake(&'static str);
impl Fetch for Fake {
    fn get(&self, url: &str, etag: Option<&str>, limit: u64) -> anyhow::Result<Response> {
        if self.0 == "offline" { anyhow::bail!("timeout") }
        if self.0 == "cached" {
            assert_eq!(etag, Some("\"tag\""));
            return Ok(Response::NotModified)
        }
        let body: &[u8] = match url.rsplit('/').next().unwrap() {
            "openai" => OPEN,
            "anthropic" => CLAUDE,
            "google" => match self.0 {
                "timeout" => anyhow::bail!("timeout"),
                "bad" => b"!",
                "empty" => br#"{"models":[]}"#,
                "big" => return Ok(Response::Data(vec![1;limit as usize + 1], None)),
                _ => GOOGLE,
            },
            _ => { assert!(matches!(self.0,"timeout"|"bad"|"big")); BACKUP }
        };
        Ok(Response::Data(body.to_vec(), Some("\"tag\"".into())))
    }
}

#[test]
fn fallback_only_for_failed_provider_and_never_replaces_pi() {
    let missing = BTreeSet::from(["gemini-helium-high".into(), "other".into()]);
    let (empty, outcome) = update(PriceFile::default(), &Fake("empty"), &missing, 1);
    assert!(empty.providers["google"].pi.as_ref().unwrap().models.is_empty());
    assert!(empty.providers["google"].backup.is_none());
    assert!(!matches!(outcome, Outcome::Failed { .. }));
    for mode in ["timeout","bad","big"] {
        let (file, _) = update(PriceFile::default(), &Fake(mode), &missing, 1);
        assert!(file.providers["openai"].backup.is_none());
        assert_eq!(file.overlay().origin(Agy,"gemini-helium-high"), (Some(Backup),None));
        let (file, _) = update(file, &Fake("ok"), &missing, 2);
        assert_eq!(file.overlay().origin(Agy,"gemini-helium-high"), (Some(Pi),None));
        let (file, _) = update(file, &Fake(mode), &missing, 3);
        assert_eq!(file.overlay().agy_price("gemini-3.8-flash").unwrap().input, 0.75);
        let (file, _) = update(file, &Fake("cached"), &missing, 4);
        assert_eq!(file.providers["google"].pi.as_ref().unwrap().fetched_at_ms, 2);
        let old = file.providers.clone();
        let (file, outcome) = update(file, &Fake("offline"), &missing, 5);
        assert!(matches!(outcome, Outcome::Failed{..}));
        assert_eq!(file.providers,old);
    }
}

#[test]
fn rates_and_rejections() {
    let (mut f, _) = update(PriceFile::default(), &Fake("ok"), &BTreeSet::new(), 0);
    let o = f.overlay();
    assert_eq!(o.origin(Agy,"gemini-3.1-pro-preview"),(None,Some(UnsupportedTiers)));
    assert_eq!(o.origin(Agy,"gemma-4-26b-a4b-it"),(None,Some(Zero)));
    assert_eq!(o.price("claude-haiku-5-5-20261001[1m]").unwrap().long_prompt,Some(5.));
    assert_eq!(o.price("claude-opus-5-5").unwrap().fast_mult,2.);
    assert_eq!(o.openai_price(Some("other"),"gpt-6.3-astra"),None);
    let p = f.providers.get_mut("anthropic").unwrap().pi.as_mut().unwrap();
    let mut bad = p.models["claude-haiku-5-5"].clone();
    bad.tiers[0].output *= 2.;
    p.models.insert("claude-wrong".into(),bad);
    p.models.get_mut("claude-opus-5-5").unwrap().input *= 100.;
    p.models.get_mut("claude-sonnet-5").unwrap().output = -1.;
    let o = f.overlay();
    assert_eq!(o.origin(Claude,"claude-wrong"),(None,Some(UnsupportedTiers)));
    assert_eq!(o.origin(Claude,"claude-opus-5-5"),(Some(BuiltIn),Some(FarFromBuiltIn)));
    assert_eq!(o.origin(Claude,"claude-sonnet-5"),(Some(BuiltIn),Some(OutOfRange)));
}

// v1.4.1 prices, independent of the implementation. Exercise both sides of every
// prompt threshold with reproducible token splits.
#[test]
fn builtin_amounts_and_groups_survive_an_empty_catalog() {
    use agent_session_core::model::{CodexTokens, Tokens};
    use pricing::{PromptTier, price_openai_tokens, price_tokens};
    let book = pricing::Overlay::default();
    let mut seed = 20261221u64;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) % 100_000 + 1
    };
    for (names, input, read, output, fast, long) in [
        ("fable-5-2 mythos-5-2", 8., 0.2, 40., 2., 1.),
        ("fable-5-1 mythos-5-1", 10., 0.25, 50., 1., 1.),
        ("fable-5 mythos-5", 10., 1., 50., 1., 1.),
        ("opus-5-5", 4., 0.2, 20., 2., 1.),
        ("opus-5 opus-4-8", 5., 0.5, 25., 2., 1.),
        ("opus-4-7 opus-4-6 opus-4-5", 5., 0.5, 25., 1., 1.),
        ("opus-4-1 opus-4", 15., 1.5, 75., 1., 1.),
        ("sonnet-5-5", 2., 0.1, 10., 1., 1.),
        ("sonnet-5", 2., 0.2, 10., 1., 1.),
        ("sonnet-4-6 sonnet-4-5 sonnet-4", 3., 0.3, 15., 1., 1.),
        ("haiku-5-5", 0.1, 0.01, 0.5, 1., 5.),
        ("haiku-4-5", 1., 0.1, 5., 1., 1.),
        ("3-5-haiku", 0.8, 0.08, 4., 1., 1.),
        ("gemini-4-neon", 3., 0.15, 15., 1., 1.),
        ("gemini-4-hydrogen", 1.5, 0.075, 7.5, 1., 1.),
        ("gemini-4-carbon gemini-4-argon", 4., 0.2, 20., 1., 1.),
        ("gemini-3.8-flash", 1.5, 0.15, 7.5, 1., 1.),
        ("gemini-3.5-flash-lite", 0.3, 0.03, 2.5, 1., 1.),
    ] {
        for name in names.split_whitespace() {
            let claude = !name.starts_with("gemini");
            let id = if claude { format!("claude-{name}-20261222[1m]") } else { name.to_owned() };
            let model = format!("{id}-high");
            let p = book.agy_price(&model).unwrap();
            if claude { assert_eq!(Some(p), book.price(&id)); }
            assert_eq!((p.input, p.cache_read, p.output, p.fast_mult), (input, read, output, fast));
            for i in 0..32 {
                let t = Tokens { input: next(), cache_read: next(), output: next(), ..Default::default() };
                let above = pricing::agy_long_prompt(&model, t.input_total());
                assert_eq!(above, claude && t.input_total() > 100_000);
                let factor = if above { long } else { 1. } * if i%2 == 0 { fast } else { 1. };
                let expected = (input*t.input as f64 + read*t.cache_read as f64 + output*t.output as f64) * factor / 1e6;
                assert!((price_tokens(&p, &t, i%2 == 0, above).total() - expected).abs() < 1e-12);
            }
        }
    }
    for &model in pricing::OPENAI_MODELS {
        let p = book.openai_price(Some("openai"), model).unwrap();
        let (input, read, output) = match model {
            "gpt-6-astra" => (10., 1., 50.),
            "gpt-6.2-astra" | "gpt-6.3-astra" => (8., 0.4, 40.),
            "gpt-6.1-sol" | "gpt-6.2-sol" => (2., 0.1, 10.),
            "gpt-6.1-terra" => (1., 0.05, 5.),
            _ => panic!("missing baseline for {model}"),
        };
        for _ in 0..64 {
            let (prompt, cached, out) = (200_000 + next()*2, next(), next());
            let t = CodexTokens {input:Some(prompt), cached:Some(cached), output:Some(out), cache_write:Some(0), ..Default::default()};
            let long = prompt > 272_000;
            assert_eq!(p.tier(t.input), if long { PromptTier::Long } else { PromptTier::Standard });
            let expected = (input*(prompt-cached) as f64 + read*cached as f64) * if long { 2. } else { 1. }
                + output*out as f64 * if long { 1.5 } else { 1. };
            assert!((price_openai_tokens(p, &t, None).total().unwrap() - expected/1e6).abs() < 1e-12);
        }
    }
}

#[test]
fn invalid_primary_never_exposes_a_backup_or_a_zero_price() {
    let base = CatalogPrice {input: 4., cache_read: 0.2, output: 20., ..Default::default()};
    for (input, why) in [
        (0., Zero), (-1., OutOfRange), (f64::NAN, OutOfRange),
        (f64::INFINITY, OutOfRange), (10_001., OutOfRange),
        (40., FarFromBuiltIn), (0.4, FarFromBuiltIn),
    ] {
        let mut file = PriceFile::default();
        let id = "claude-opus-5-5";
        let entry = file.providers.entry("anthropic".into()).or_default();
        let catalog = |input| Catalog {
            models: Models::from([(id.into(), CatalogPrice {input, ..base.clone()})]),
            ..Default::default()
        };
        entry.pi = Some(catalog(input));
        entry.backup = Some(catalog(5.));
        let book = file.overlay();
        assert_eq!(book.origin(Claude, id), (Some(BuiltIn), Some(why)));
        assert_eq!(book.price(id).unwrap().input, 4.);
    }
}

#[test]
fn long_openai_rates_are_explicit_and_fast_requires_builtin_evidence() {
    use agent_session_core::model::CodexTokens;
    let (mut f, _) = update(PriceFile::default(), &Fake("ok"), &BTreeSet::new(), 0);
    let models = &mut f.providers.get_mut("openai").unwrap().pi.as_mut().unwrap().models;
    let mut custom = models["gpt-6.3-astra"].clone();
    custom.tiers[0] = Tier { above: 50, input: 9., output: 43., cache_read: 0.6, cache_write: 11. };
    models.insert("test".into(),custom);
    let models = &mut f.providers.get_mut("anthropic").unwrap().pi.as_mut().unwrap().models;
    models.insert("claude-future-20261222".into(),models["claude-sonnet-5"].clone());
    let o = f.overlay();
    assert!(o.price("claude-future[1m]").unwrap().for_speed(true).is_none());
    assert!(o.agy_price("claude-future-high").unwrap().for_speed(false).is_some());
    let p = o.openai_price(Some("openai"),"test").unwrap();
    assert!(o.openai_price(Some("openai"),"test-20261222").is_none());
    assert_eq!(p.cache_write_12h,None);
    let t = CodexTokens {input:Some(100), cached:Some(20), cache_write:Some(10), output:Some(30), ..Default::default()};
    let lines = pricing::price_openai_tokens(p, &t, Some(pricing::CacheRetention::Minutes30));
    assert_eq!(lines.input,Some(70.*9./1e6));
    assert_eq!(lines.cache_write,Some(10.*11./1e6));
    assert_eq!(lines.output,Some(30.*43./1e6));
    assert_eq!(pricing::price_openai_tokens(p,&t,Some(pricing::CacheRetention::Hours12)).cache_write,None);
}

#[test]
fn clock_and_disk() {
    let unknown = BTreeSet::from(["unknown".to_string()]);
    let (mut file, _) = update(PriceFile::default(), &Fake("ok"), &unknown, 100);
    let due = |f: &PriceFile, now| should_fetch(f,&unknown,now,false,true);
    assert!(!due(&file, 200));
    assert!(due(&file, 86400100));
    file.misses.clear();
    assert!(due(&file, 200));
    file.failed_at_ms = Some(100);
    assert!(!due(&file, 600099));
    assert!(due(&file, 600100));
    assert!(!should_fetch(&file,&unknown,90000000,false,false));
    assert!(should_fetch(&file,&unknown,101,true,false));
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("index");
    save(&db,&file).unwrap();
    assert_eq!(load(&db),file);
    for invalid in ["{",r#"{"version":2,"providers":{}}"#] {
        std::fs::write(db.with_file_name("model-prices.json"), invalid).unwrap();
        assert_eq!(load(&db), PriceFile::default());
    }
    assert_eq!(config::price_updates(&db).unwrap(), std::env::var_os("ASM_NO_PRICE_UPDATE").is_none());
    std::fs::write(db.with_file_name("config.json"),r#"{"price_updates":false}"#).unwrap();
    config::write_favorites_dir(&db,Some(tmp.path())).unwrap();
    assert!(!config::price_updates(&db).unwrap());
}

#[test]
fn environment_disables_automatic_updates_even_with_an_old_config() {
    // Don't mutate the test process environment while other tests are running.
    if let Some(path) = std::env::var_os("ASM_TEST_PRICE_CONFIG") {
        let db = std::path::Path::new(&path);
        assert!(!config::price_updates(db).unwrap());
        assert_eq!(config::favorites_dir(db).unwrap(), db.with_file_name("favorites"));
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("config.json"), r#"{"favorites_dir":null}"#).unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env("ASM_TEST_PRICE_CONFIG", tmp.path().join("index"))
        .env_remove("ASM_FAVORITES_DIR")
        .env("ASM_NO_PRICE_UPDATE", "1")
        .args(["--exact", "environment_disables_automatic_updates_even_with_an_old_config"])
        .status().unwrap();
    assert!(status.success());
}

#[test]
#[ignore = "real network"]
fn curl_pi() {
    let (file,_) = update(PriceFile::default(), &Curl, &BTreeSet::new(), 1);
    assert_eq!(file.overlay().origin(Codex,"gpt-6.3-astra").0,Some(Pi));
}

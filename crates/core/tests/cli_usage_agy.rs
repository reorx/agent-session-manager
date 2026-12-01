//! `asm cost`, `cache`, the favorites commands, `index` and `stats` across three sources, with
//! Antigravity CLI (`agy`) sessions (P4 agy-p4-usage). The fixtures' numbers are worked out by
//! hand in `gen_fixtures.py` (`agy_pricing_main`, `agy_cache_main`, `agy_conv_main`).
mod common;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use agent_session_core::agy::AgyDir;
use agent_session_core::index::Db;
use common::*;
use serde_json::{Value, json};

fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

// agy_pricing
fn p_mixed() -> String { aid(0x61) }
fn p_claude() -> String { aid(0x62) }
fn p_new() -> String { aid(0x63) }
fn p_oss() -> String { aid(0x64) }
fn p_lite() -> String { aid(0x65) }
fn p_neon() -> String { aid(0x66) }
// agy_cache
fn c_main() -> String { aid(0x71) }
fn c_child() -> String { aid(0x72) }
fn c_orphan() -> String { aid(0x73) }
fn c_deep() -> String { aid(0x74) }
fn c_steady() -> String { aid(0x75) }
fn c_single() -> String { aid(0x76) }
fn c_nocall() -> String { aid(0x77) }
// agy_conv
fn v_rich() -> String { aid(0x31) }
fn v_hist() -> String { aid(0x36) }
fn v_nolog() -> String { aid(0x37) }
fn v_retry() -> String { aid(0x39) }

const CODEX_THREAD: &str = "019a0041-c0de-7000-8000-000000000041";

/// A Claude fixture tree, an agy fixture copy and, for some tests, a Codex one. Every `asm` run
/// names each root, the index, the favorites and the trash, and drops the variables an agy, Codex
/// or Claude Code shell sets (`ANTIGRAVITY_*`, `CODEX_THREAD_ID`, `CLAUDE_CODE_SESSION_ID`): the
/// results are the same in any shell.
struct Home {
    sb: Sandbox,
    codex: Option<PathBuf>,
    agy: AgyDir,
}

impl Home {
    fn new(agy: &str) -> Self {
        let sb = sandbox();
        let agy = agy_copy(agy, &sb.tmp.path().join("agy"));
        Self { sb, codex: None, agy }
    }

    fn with_codex(agy: &str) -> Self {
        let mut h = Self::new(agy);
        let codex = h.sb.tmp.path().join("codex");
        codex_copy("codex_history", &codex);
        h.codex = Some(codex);
        h
    }

    fn trash(&self) -> PathBuf { self.sb.tmp.path().join("trash") }

    fn asm(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_asm"));
        cmd.env("ASM_CLAUDE_DIR", self.sb.root())
            .env("ASM_CODEX_DIR", self.codex.as_deref().unwrap_or(Path::new(NO_CODEX)))
            .env("ASM_AGY_DIR", self.agy.root())
            .env("ASM_DB", self.sb.db_path())
            .env("ASM_FAVORITES_DIR", self.sb.fav_root())
            .env("ASM_TRASH_DIR", self.trash())
            .env("NO_COLOR", "1")
            .env("TZ", "UTC")
            .env_remove("CODEX_SQLITE_HOME")
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_APP_DATA_DIR");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.asm().args(args).output().unwrap()
    }

    fn log(&self, id: &str) -> PathBuf {
        self.agy.root().join("brain").join(id).join(".system_generated/logs/transcript_full.jsonl")
    }

    /// A Claude session `id` in alpha with one prompt.
    fn claude(&self, id: &str, text: &str) {
        let prompt = json!({
            "type": "user", "uuid": format!("usage-agy-{id}"), "cwd": "/Users/me/Code/alpha", "sessionId": id,
            "timestamp": "2026-11-20T10:00:00Z", "message": {"role": "user", "content": text}
        });
        fs::write(self.sb.transcript(ALPHA, id), format!("{prompt}\n")).unwrap();
    }
}

fn checked(out: Output, code: i32) -> (String, String) {
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(code), "stdout={stdout}\nstderr={stderr}");
    (stdout, stderr)
}

fn json_out(out: Output, code: i32) -> Value {
    let (stdout, stderr) = checked(out, code);
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}\nstderr={stderr}"))
}

fn approx(v: &Value, want: f64) {
    let got = v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"));
    assert!((got - want).abs() < 1e-9, "{got} != {want}");
}

fn ids(results: &Value) -> Vec<String> {
    results.as_array().unwrap().iter().map(|r| r["session_id"].as_str().unwrap().to_string()).collect()
}

fn by_id(results: &Value) -> HashMap<String, Value> {
    results.as_array().unwrap().iter().map(|r| (r["session_id"].as_str().unwrap().to_string(), r.clone())).collect()
}

fn line_of<'a>(text: &'a str, id: &str) -> &'a str {
    text.lines().find(|l| l.contains(id)).unwrap_or_else(|| panic!("no line with {id}:\n{text}"))
}

// ---- cost ------------------------------------------------------------------------------------

/// agy rows are priced as the app prices them: the priced calls' subtotal, `*` when some calls
/// have no price, `—` when none has; coverage counts calls (never partly priced) and each row and
/// the totals name the unpriced models with their calls.
#[test]
fn cost_prices_agy_rows_and_names_their_unpriced_models() {
    let h = Home::new("agy_pricing");
    let v = json_out(h.run(&["cost", "--provider", "agy", "--json"]), 0);
    assert_eq!((v["meta"]["provider"].as_str(), v["meta"]["total"].as_u64()), (Some("agy"), Some(6)));
    assert_eq!(ids(&v["results"]), [p_new(), p_mixed(), p_neon(), p_claude(), p_lite(), p_oss()]);
    let rows = by_id(&v["results"]);
    let mixed = &rows[&p_mixed()];
    approx(&mixed["estimated_usd"], 0.1299);
    assert_eq!((&mixed["provider"], &mixed["model"], &mixed["partial"]), (&json!("agy"), &json!("gemini-4-neon"), &json!(true)));
    assert_eq!((&mixed["agy_coverage"]["complete"], &mixed["agy_coverage"]["partial"], &mixed["agy_coverage"]["unknown"]), (&json!(2), &json!(0), &json!(3)));
    approx(&mixed["agy_coverage"]["estimated_usd"], 0.1299);
    assert_eq!(mixed["unpriced_models"], json!([
        {"model": "gemini-pro-orchestrator", "calls": 1}, {"model": "gpt-oss-120b-medium", "calls": 1}, {"model": null, "calls": 1},
    ]));
    assert_eq!((&mixed["codex_coverage"], &mixed["client_recorded_usd"], &mixed["as_agy_coverage"]), (&Value::Null, &Value::Null, &Value::Null));
    let neon = &rows[&p_neon()];
    approx(&neon["estimated_usd"], 0.1005);
    approx(&neon["context_ratio"], 0.5);
    assert_eq!((&neon["partial"], &neon["unpriced_models"]), (&json!(false), &json!([])));
    // the costliest base model, Claude's as agy names them, effort suffix off
    assert_eq!(rows[&p_claude()]["model"], "claude-opus-5-5");
    approx(&rows[&p_claude()]["estimated_usd"], 0.03939);
    approx(&rows[&p_new()]["estimated_usd"], 0.2275);
    approx(&rows[&p_lite()]["estimated_usd"], 0.0055);
    assert_eq!(rows[&p_lite()]["context_ratio"], Value::Null, "Flash-Lite has a price and no known window");
    // nothing priced: unknown, never $0
    let oss = &rows[&p_oss()];
    assert_eq!((&oss["estimated_usd"], &oss["partial"], &oss["model"]), (&Value::Null, &json!(true), &json!("gpt-oss-120b")));
    assert_eq!(oss["agy_coverage"], json!({"estimated_usd": null, "complete": 0, "partial": 0, "unknown": 1}));
    approx(&oss["context_ratio"], 0.5);

    let t = &v["totals"];
    approx(&t["estimated_usd"], 0.50279);
    assert_eq!((&t["partial"], &t["sessions_without_estimate"]), (&json!(true), &json!(1)));
    assert_eq!((&t["agy_coverage"]["complete"], &t["agy_coverage"]["unknown"]), (&json!(12), &json!(6)));
    approx(&t["agy_coverage"]["estimated_usd"], 0.50279);
    assert_eq!(t["agy_unpriced_models"], json!([
        {"model": "gpt-oss-120b-medium", "calls": 2}, {"model": "gemini-4-hydrogen-sonar", "calls": 1},
        {"model": "gemini-4-hydrogen-tiered-high", "calls": 1}, {"model": "gemini-pro-orchestrator", "calls": 1}, {"model": null, "calls": 1},
    ]));
    assert_eq!((&t["as_agy_coverage"], &t["codex_coverage"]), (&Value::Null, &Value::Null));

    let (text, _) = checked(h.run(&["cost", "--provider", "agy"]), 0);
    assert_eq!(text.lines().next(), Some("API-equivalent estimates (USD)"));
    let mixed = line_of(&text, &p_mixed());
    assert!(mixed.starts_with(&format!("$0.13* · Ctx — · agy · {} · 2026-11-24T10:00:00+00:00 · gemini-4-neon · alpha · Go", p_mixed())), "{mixed}");
    assert!(mixed.ends_with(" · calls 2 priced / 3 unpriced · unpriced: gemini-pro-orchestrator (1 call), gpt-oss-120b-medium (1 call), unknown model (1 call)"), "{mixed}");
    let oss = line_of(&text, &p_oss());
    assert!(oss.starts_with(&format!("— · Ctx 50% · agy · {}", p_oss())), "{oss}");
    assert!(oss.ends_with(" · gpt-oss-120b · alpha · Go · calls 0 priced / 1 unpriced · unpriced: gpt-oss-120b-medium (1 call) · no priceable calls"), "{oss}");
    let neon = line_of(&text, &p_neon());
    assert!(neon.starts_with("$0.10 · Ctx 50% · agy · ") && neon.ends_with(" · gemini-4-neon · alpha · Go · calls 1 priced / 0 unpriced"), "{neon}");
    let tail: Vec<_> = text.lines().skip_while(|l| !l.is_empty()).skip(1).collect();
    assert_eq!(tail, [
        "6 sessions · estimated $0.50* · 1 sessions without an estimate · agy calls: 12 priced / 6 unpriced",
        "agy not priced: gpt-oss-120b-medium (2 calls), gemini-4-hydrogen-sonar (1 call), gemini-4-hydrogen-tiered-high (1 call), gemini-pro-orchestrator (1 call), unknown model (1 call)",
        "* Partial estimate",
    ]);

    // one row by its ID; an agy row without any call has no coverage (none to count)
    let one = json_out(h.run(&["cost", &p_neon()[..8], "--provider", "agy", "--json", "--no-scan"]), 0);
    assert_eq!(ids(&one["results"]), [p_neon()]);
    let (text, _) = checked(h.run(&["cost", &p_neon(), "--no-scan"]), 0);
    assert!(line_of(&text, &p_neon()).ends_with(" · calls 1 priced / 0 unpriced"), "{text}");
}

/// Without `--provider`, the totals are every source's, and agy's own parts are added; with
/// `--provider claude` the output is the same whether agy's sessions are in the index or not.
#[test]
fn cost_totals_cover_all_three_sources_and_claude_alone_is_unchanged() {
    let h = Home::with_codex("agy_pricing");
    let all = json_out(h.run(&["cost", "--json", "-n", "100"]), 0);
    let providers: Vec<_> = all["results"].as_array().unwrap().iter().map(|r| r["provider"].as_str().unwrap()).collect();
    assert!(providers.contains(&"claude") && providers.contains(&"codex") && providers.contains(&"agy"), "{providers:?}");
    let agy_only = json_out(h.run(&["cost", "--provider", "agy", "--json", "--no-scan"]), 0);
    let claude = json_out(h.run(&["cost", "--provider", "claude", "--json", "--no-scan"]), 0);
    let codex = json_out(h.run(&["cost", "--provider", "codex", "--json", "--no-scan"]), 0);
    let sum = |v: &Value| v["totals"]["estimated_usd"].as_f64().unwrap_or(0.0);
    approx(&all["totals"]["estimated_usd"], sum(&agy_only) + sum(&claude) + sum(&codex));
    assert_eq!(all["totals"]["agy_coverage"], agy_only["totals"]["agy_coverage"]);
    assert_eq!(all["totals"]["codex_coverage"], codex["totals"]["codex_coverage"]);
    for r in all["results"].as_array().unwrap() {
        assert_eq!(r.get("agy_coverage").is_some(), r["provider"] == "agy", "{r}");
    }
    // agy's parts appear only with agy in scope
    for v in [&claude, &codex] {
        assert!(v["totals"].get("agy_coverage").is_none() && v["totals"].get("agy_unpriced_models").is_none(), "{v}");
    }

    let without = Home::with_codex("agy_pricing");
    let none = without.sb.tmp.path().join("none/index.sqlite");
    let run = |h: &Home, db: Option<&Path>, agy: &Path, args: &[&str]| -> String {
        let mut cmd = h.asm();
        cmd.env("ASM_AGY_DIR", agy);
        if let Some(db) = db {
            cmd.env("ASM_DB", db);
        }
        let (out, err) = checked(cmd.args(args).output().unwrap(), 0);
        format!("{out}{err}").replace(&h.sb.tmp.path().to_string_lossy().into_owned(), "<TMP>")
    };
    for args in [
        &["cost", "--provider", "claude"][..],
        &["cost", "--provider", "claude", "--json"],
        &["cost", "--provider", "codex", "--json"],
        &["cost", "--provider", "claude", "--compare"],
        &["cost", "--provider", "claude", "--as", "opus-5-5", "--json"],
    ] {
        assert_eq!(run(&without, Some(&none), Path::new(NO_AGY), args), run(&without, None, without.agy.root(), args), "asm {args:?}");
    }
}

/// `--as` switches only the main model's calls: a Gemini target (accepted with agy in scope)
/// reprices agy's and leaves Claude's and Codex's hypothetical amounts unavailable; a Claude target
/// reprices every source; the other calls keep their price or stay unknown.
#[test]
fn cost_as_reprices_the_main_model_of_agy_rows() {
    let h = Home::new("agy_pricing");
    let v = json_out(h.run(&["cost", "--provider", "agy", "--as", "gemini-3.8-flash-high", "--json"]), 0);
    assert_eq!(v["meta"]["target_model"], "gemini-3.8-flash");
    let rows = by_id(&v["results"]);
    // Neon 6,000 × 1.50 + 250,000 × 0.15 + 3,000 × 7.50 a million = $0.069
    approx(&rows[&p_neon()]["as_estimated_usd"], 0.069);
    assert_eq!(rows[&p_neon()]["as_partial"], false);
    // both Neon calls switched (an effort level is the same model): $0.0435 + $0.0429; three unknown
    let mixed = &rows[&p_mixed()];
    approx(&mixed["as_estimated_usd"], 0.0864);
    assert_eq!((&mixed["as_partial"], &mixed["as_agy_coverage"]["complete"], &mixed["as_agy_coverage"]["unknown"]), (&json!(true), &json!(2), &json!(3)));
    // no priced call: nothing to switch, all unknown
    assert_eq!(rows[&p_oss()]["as_agy_coverage"], json!({"estimated_usd": null, "complete": 0, "partial": 0, "unknown": 1}));
    assert_eq!(rows[&p_oss()]["as_estimated_usd"], Value::Null);
    let (text, _) = checked(h.run(&["cost", "--provider", "agy", "--as", "gemini-3.8-flash", "--no-scan"]), 0);
    assert!(line_of(&text, &p_neon()).starts_with("$0.10 · as gemini-3.8-flash $0.07 · Ctx 50% · agy · "), "{text}");
    assert!(text.lines().any(|l| l.starts_with("as gemini-3.8-flash: ") && l.contains(" · agy calls: ")), "{text}");

    // a Claude target: 10,000 × 4 + 1,000 × 20 a million = $0.06 for Flash-Lite's one call
    let opus = json_out(h.run(&["cost", "--as", "opus-5-5", "--json", "--no-scan"]), 0);
    let rows = by_id(&opus["results"]);
    approx(&rows[&p_lite()]["as_estimated_usd"], 0.06);
    assert!(rows[S1]["as_estimated_usd"].is_number(), "Claude's rows are repriced too");
    // a Gemini target cannot price Claude's calls
    let gemini = json_out(h.run(&["cost", "--as", "gemini-4-neon", "--json", "--no-scan"]), 0);
    assert_eq!(by_id(&gemini["results"])[S1]["as_estimated_usd"], Value::Null);
    // and is no target without agy in scope (as before agy)
    let (_, err) = checked(h.run(&["cost", "--provider", "claude", "--as", "gemini-4-neon", "--no-scan"]), 1);
    assert!(err.contains("no price for model `gemini-4-neon`"), "{err}");
    let fail = json_out(h.run(&["cost", "--provider", "claude", "--as", "gemini-4-neon", "--json", "--no-scan"]), 1);
    assert!(fail["error"]["message"].as_str().unwrap().contains("no price for model"), "{fail}");
}

/// agy records no cost of its own: `--compare` counts its rows as missing a record.
#[test]
fn cost_compare_counts_agy_rows_as_missing_a_recorded_cost() {
    let h = Home::new("agy_pricing");
    let v = json_out(h.run(&["cost", "--provider", "agy", "--compare", "--json"]), 0);
    assert_eq!(v["comparison"], json!({"matched": 0, "missing_recorded": 6, "zero_recorded": 0, "missing_estimate": 1, "estimated_usd": null, "recorded_usd": null}));
    let (text, _) = checked(h.run(&["cost", "--provider", "agy", "--compare", "--no-scan"]), 0);
    assert_eq!(text, "0 sessions with both an API estimate and a recorded cost\n\
        6 without a recorded cost (Codex and agy supply none) · 0 with a recorded cost of $0.00 · 1 without an API estimate\n\
        total: — API estimate vs — recorded\n");
    let all = json_out(h.run(&["cost", "--compare", "--json", "--no-scan"]), 0);
    assert_eq!(all["comparison"]["matched"], 1, "Claude's S1 has a recorded cost");
    assert!(all["comparison"]["missing_recorded"].as_u64().unwrap() >= 6);
}

/// `--model` and `--project` select agy rows as `asm search` does; `--windows` skips them.
#[test]
fn cost_filters_and_windows_cover_agy_rows() {
    let h = Home::new("agy_pricing");
    for want in ["gemini-4-neon", "gemini-4-neon-high"] {
        let v = json_out(h.run(&["cost", "--provider", "agy", "--model", want, "--json"]), 0);
        assert_eq!(ids(&v["results"]), [p_mixed(), p_neon()], "{want}");
    }
    let claude_models = json_out(h.run(&["cost", "--provider", "agy", "--model", "claude-opus-5-5-high", "--json", "--no-scan"]), 0);
    assert_eq!(ids(&claude_models["results"]), [p_claude()]);
    let alpha = json_out(h.run(&["cost", "--provider", "agy", "-p", "alpha", "--json", "--no-scan"]), 0);
    assert_eq!(alpha["meta"]["total"], 6);
    let mixed = json_out(h.run(&["cost", "-p", "alpha", "--json", "-n", "100", "--no-scan"]), 0);
    let agy_rows = mixed["results"].as_array().unwrap().iter().filter(|r| r["provider"] == "agy").count();
    assert_eq!(agy_rows, 6, "Claude's alpha and agy's alpha together");
    let (_, err) = checked(h.run(&["cost", "--provider", "agy", "-p", "nowhere", "--no-scan"]), 1);
    assert!(err.contains("no agy project matches 'nowhere'"), "{err}");

    // no Codex part without Codex's sessions (as in `cache` and `stats`)
    let (text, _) = checked(h.run(&["cost", "--windows", "--no-scan"]), 0);
    assert!(text.starts_with("6 agy sessions skipped (window comparison is available for Claude)\n"), "{text}");
    let (text, _) = checked(h.run(&["cost", "--windows", "--provider", "agy", "--no-scan"]), 0);
    assert_eq!(text, "6 agy sessions skipped (window comparison is available for Claude)\n");

    let both = Home::with_codex("agy_pricing");
    let codex = json_out(both.run(&["cost", "--provider", "codex", "-n", "1000", "--json"]), 0)["meta"]["total"].as_u64().unwrap();
    assert!(codex > 0);
    let (text, _) = checked(both.run(&["cost", "--windows", "--no-scan"]), 0);
    assert!(text.starts_with(&format!("{codex} Codex sessions and 6 agy sessions skipped (window comparison is available for Claude)\n")), "{text}");
    let (text, _) = checked(both.run(&["cost", "--windows", "--provider", "agy", "--no-scan"]), 0);
    assert_eq!(text, "6 agy sessions skipped (window comparison is available for Claude)\n", "Codex is not in scope");
}

/// A subagent's calls count once: under the conversation that owns them (`usage_owner`), whose
/// row shows them with its own; the subagent's row lists its own and stays out of the totals.
#[test]
fn cost_counts_a_subagent_s_calls_once_under_its_parent() {
    let h = Home::new("agy_cache");
    let v = json_out(h.run(&["cost", "--provider", "agy", "-n", "100", "--json"]), 0);
    let rows = by_id(&v["results"]);
    let calls = |c: &Value| c["complete"].as_u64().unwrap() + c["unknown"].as_u64().unwrap();
    assert_eq!((calls(&rows[&c_child()]["agy_coverage"]), &rows[&c_child()]["included_in_totals"]), (2, &json!(false)));
    assert_eq!(calls(&rows[&c_main()]["agy_coverage"]), 13, "its own 11 and the subagent's 2");
    let included: Vec<&Value> = v["results"].as_array().unwrap().iter().filter(|r| r["included_in_totals"] == true).collect();
    assert_eq!(included.len(), 6);
    let totals = &v["totals"]["agy_coverage"];
    assert_eq!((totals["complete"].clone(), totals["unknown"].clone()), (json!(20), json!(1)), "21 calls, each once");
    approx(&v["totals"]["estimated_usd"], included.iter().filter_map(|r| r["estimated_usd"].as_f64()).sum());
    let (text, _) = checked(h.run(&["cost", "--provider", "agy", "-n", "100", "--no-scan"]), 0);
    assert!(text.contains("7 sessions · estimated ") && text.contains(" · agy calls: 20 priced / 1 unpriced\n"), "{text}");
}

/// An ID or prefix in two sources is ambiguous (with `--provider` to choose); `--provider agy`
/// resolves it.
#[test]
fn cost_and_cache_ids_resolve_across_three_sources() {
    let h = Home::with_codex("agy_cache");
    h.claude(&c_main(), "claude side of the collision");
    for args in [&["cost", &c_main()][..], &["cache", &c_main()], &["cost", &c_main()[..6]]] {
        let (_, err) = checked(h.run(args), 1);
        assert!(err.contains(&format!("  claude  {}", c_main())) && err.contains(&format!("  agy  {}", c_main())), "{args:?}: {err}");
        assert!(err.contains("--provider"), "{err}");
    }
    let v = json_out(h.run(&["cache", &c_main(), "--json", "--no-scan"]), 1);
    assert_eq!(v["error"]["code"], "ambiguous");
    let cost = json_out(h.run(&["cost", &c_main(), "--provider", "agy", "--json", "--no-scan"]), 0);
    assert_eq!((cost["results"][0]["provider"].as_str(), cost["results"][0]["session_id"].as_str()), (Some("agy"), Some(c_main().as_str())));
    let cache = json_out(h.run(&["cache", &c_main(), "--provider", "agy", "--json", "--no-scan"]), 0);
    assert_eq!(cache["session"]["provider"], "agy");
    let (_, err) = checked(h.run(&["cost", "a1009999", "--provider", "agy", "--no-scan"]), 1);
    assert!(err.contains("a1009999"), "{err}");
}

// ---- cache -----------------------------------------------------------------------------------

fn agy_stats(calls: u64, input: u64, read: u64, pairs: u64, drops: Option<u64>, switches: u64) -> Value {
    json!({"calls": calls, "input_tokens": input, "cache_read_tokens": read, "hit_rate": read as f64 / input as f64,
        "comparable_pairs": pairs, "read_drops": drops, "model_switch_drops": switches})
}

/// `v` with every fraction rounded to 12 places: serde_json's parser may land a float one ulp off.
fn r(v: &Value) -> Value {
    match v {
        Value::Number(n) if n.is_f64() => json!((n.as_f64().unwrap() * 1e12).round() / 1e12),
        Value::Array(a) => Value::Array(a.iter().map(r).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), r(v))).collect()),
        v => v.clone(),
    }
}

/// The overview counts each agy conversation's own calls (a subagent's under its own row, never
/// compared), its read drops and their pairs; agy ranks after known rebuild costs; text says
/// "read drop", never "rebuild".
#[test]
fn cache_overview_reports_agy_hits_and_read_drops() {
    let h = Home::new("agy_cache");
    let v = json_out(h.run(&["cache", "--provider", "agy", "-d", "0", "--json"]), 0);
    assert_eq!(r(&v["agy"]["totals"]), r(&agy_stats(21, 418_900, 358_501, 12, Some(3), 1)));
    assert_eq!((&v["agy"]["main"], &v["agy"]["read_drops"], &v["agy"]["calls"]), (&Value::Null, &json!([]), &json!([])));
    assert_eq!((&v["totals"], &v["meta"]["provider"]), (&Value::Null, &json!("agy")), "no Claude part with --provider agy");
    assert!(v.get("codex").is_none());
    // no rebuild cost to rank by: by update, the one without calls left out
    assert_eq!(ids(&v["results"]), [c_single(), c_steady(), c_deep(), c_orphan(), c_child(), c_main()]);
    assert_eq!(v["meta"]["total"], 6);
    let rows = by_id(&v["results"]);
    assert_eq!(r(&rows[&c_main()]["stats"]), r(&agy_stats(11, 263_000, 206_001, 10, Some(3), 1)));
    assert_eq!(r(&rows[&c_child()]["stats"]), r(&agy_stats(2, 50_200, 50_000, 0, None, 0)), "a subagent is not compared");
    assert_eq!(r(&rows[&c_steady()]["stats"]), r(&agy_stats(3, 4_500, 2_500, 2, Some(0), 0)));
    assert_eq!(rows[&c_main()]["provider"], "agy");
    assert!(!rows.contains_key(&c_nocall()));
    let hit = json_out(h.run(&["cache", "--provider", "agy", "-d", "0", "--sort", "hit", "--json", "--no-scan"]), 0);
    assert_eq!(ids(&hit["results"]), [c_single(), c_steady(), c_main(), c_deep(), c_orphan(), c_child()]);
    let tokens = json_out(h.run(&["cache", "--provider", "agy", "-d", "0", "--sort", "tokens", "-n", "2", "--json", "--no-scan"]), 0);
    assert_eq!((ids(&tokens["results"]), &tokens["meta"]["truncated"]), (vec![c_main(), c_deep()], &json!(true)));

    let (text, _) = checked(h.run(&["cache", "--provider", "agy", "-d", "0", "--no-scan"]), 0);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "all time · 6 sessions");
    assert_eq!(lines[1], "agy · hit 85.5% · 358,501 read / 418,900 input · 21 calls · read drops 3 (12 comparable pairs) · 1 after a model change");
    assert_eq!(lines[2], "top sessions by rebuild-cost:");
    assert!(line_of(&text, &c_main()).ends_with(" · hit 78.3% · 206,001 read / 263,000 input · 11 calls · read drops 3 (10 comparable pairs) · 1 after a model change  Look around"), "{text}");
    assert!(line_of(&text, &c_child()).contains(" · hit 99.6% · 50,000 read / 50,200 input · 2 calls · read drops — (0 comparable pairs)  "), "{text}");
    assert!(!text.contains("rebuilds"), "agy has no rebuilds: {text}");

    // groups by local day, by base model (null: a call without one), by project
    let day = json_out(h.run(&["cache", "--provider", "agy", "-d", "0", "--by", "day", "--json", "--no-scan"]), 0);
    assert_eq!(r(&day["agy"]["groups"]), r(&json!([
        {"key": "2026-11-23", "stats": agy_stats(17, 413_600, 356_001, 10, Some(3), 1)},
        {"key": "2026-11-24", "stats": agy_stats(4, 5_300, 2_500, 2, Some(0), 0)},
    ])));
    let model = json_out(h.run(&["cache", "--provider", "agy", "-d", "0", "--by", "model", "--json", "--no-scan"]), 0);
    let groups: Vec<_> = model["agy"]["groups"].as_array().unwrap().iter()
        .map(|g| (g["key"].clone(), g["stats"]["calls"].clone(), g["stats"]["comparable_pairs"].clone(), g["stats"]["read_drops"].clone())).collect();
    assert_eq!(groups, [
        (json!("gemini-3.8-flash"), json!(7), json!(1), json!(1)),
        (json!("gemini-4-neon"), json!(13), json!(10), json!(1)),
        (Value::Null, json!(1), json!(1), json!(1)),
    ]);
    let (text, _) = checked(h.run(&["cache", "--provider", "agy", "-d", "0", "--by", "model", "--no-scan"]), 0);
    assert!(text.contains("\nagy · gemini-4-neon · hit "), "{text}");
    assert!(text.contains("\nagy · — · hit 66.6% · 1,000 read / 1,500 input · 1 call · read drops 1 (1 comparable pair)\n"), "{text}");
    // --model by base name, any effort level of it
    for want in ["gemini-4-neon", "gemini-4-neon-low"] {
        let v = json_out(h.run(&["cache", "--provider", "agy", "-d", "0", "--model", want, "--json", "--no-scan"]), 0);
        assert_eq!(v["agy"]["totals"]["calls"], 13, "{want}");
    }
    // a model none of agy's calls ran: nothing read, nothing input, as Codex writes it
    let none = json_out(h.run(&["cache", "--provider", "agy", "-d", "0", "--model", "gemini-4-carbon", "--json", "--no-scan"]), 0);
    assert_eq!(r(&none["agy"]["totals"]), r(&json!({"calls": 0, "input_tokens": 0, "cache_read_tokens": 0, "hit_rate": null,
        "comparable_pairs": 0, "read_drops": null, "model_switch_drops": 0})));
    let (text, _) = checked(h.run(&["cache", "--provider", "agy", "-d", "0", "--model", "gemini-4-carbon", "--no-scan"]), 0);
    assert_eq!(text.lines().nth(1), Some("agy · hit — · — read / — input · 0 calls · read drops — (0 comparable pairs)"), "{text}");
}

/// One session's cache report has its own source's part only, with Codex's data in the index
/// too: a Claude session's no Codex or agy part, an agy conversation's no Codex part.
#[test]
fn cache_for_one_session_has_its_own_source_s_part_only() {
    let h = Home::with_codex("agy_cache");
    checked(h.run(&["index"]), 0);
    let claude = json_out(h.run(&["cache", S1, "--json", "--no-scan"]), 0);
    assert_eq!((claude.get("codex"), claude.get("agy")), (None, None), "{claude}");
    let (text, _) = checked(h.run(&["cache", S1, "--no-scan"]), 0);
    assert!(!text.contains("Codex ·") && !text.contains("agy ·"), "{text}");
    let agy = json_out(h.run(&["cache", &c_main(), "--json", "--no-scan"]), 0);
    assert_eq!((agy.get("codex"), agy["agy"]["main"].clone()), (None, json!(true)), "{agy}");
    let (text, _) = checked(h.run(&["cache", &c_main(), "--no-scan"]), 0);
    assert!(!text.contains("Codex ·") && text.contains("agy · main conversation · "), "{text}");
}

/// A Claude model agy ran is matched by every name `asm` takes for it: with or without
/// `claude-`, at any effort level.
#[test]
fn cache_matches_agy_s_claude_calls_by_any_name_of_the_model() {
    let h = Home::new("agy_pricing");
    checked(h.run(&["index"]), 0);
    // p_claude ran claude-opus-5-5-high once, claude-haiku-5-5-low twice, claude-sonnet-5-5-medium once
    for (want, calls) in [("opus-5-5", 1), ("claude-opus-5-5", 1), ("claude-opus-5-5-high", 1), ("opus-5-5-low", 1), ("haiku-5-5", 2), ("claude-haiku-5-5", 2)] {
        let v = json_out(h.run(&["cache", "--provider", "agy", "-d", "0", "--model", want, "--json", "--no-scan"]), 0);
        assert_eq!((&v["agy"]["totals"]["calls"], ids(&v["results"])), (&json!(calls), vec![p_claude()]), "{want}");
    }
}

/// One conversation: was it compared, each drop with its call number, turn and step, its cause
/// (a model change, else unknown), the model changes one call away, and with `--calls` every call.
#[test]
fn cache_of_one_agy_conversation_lists_its_drops_and_nearby_model_changes() {
    let h = Home::new("agy_cache");
    let v = json_out(h.run(&["cache", &c_main(), "--calls", "--json"]), 0);
    assert_eq!(v["meta"]["provider"], Value::Null);
    assert_eq!((&v["session"]["provider"], &v["session"]["session_id"]), (&json!("agy"), &json!(c_main())));
    assert_eq!((&v["totals"], &v["rebuilds"], &v["calls"]), (&Value::Null, &json!([]), &json!([])), "no Claude part");
    let agy = &v["agy"];
    assert_eq!((&agy["main"], r(&agy["totals"])), (&json!(true), r(&agy_stats(11, 263_000, 206_001, 10, Some(3), 1))));
    let drops = agy["read_drops"].as_array().unwrap();
    assert_eq!(drops.len(), 3);
    assert_eq!(drops[0], json!({
        "conversation_id": c_main(), "step_index": 7, "conversation_call": 4, "turn": 2, "time": "2026-11-23T09:10:00+00:00",
        "model": "gemini-4-neon-high", "tokens": {"input": 3000, "cache_read": 40000, "output": 60},
        "comparable": true, "dropped": 10000, "cause": "unknown", "model_changed_from": null, "nearby_observations": [],
    }));
    assert_eq!((&drops[1]["conversation_call"], &drops[1]["step_index"], &drops[1]["dropped"], &drops[1]["cause"], &drops[1]["model_changed_from"]),
        (&json!(7), &json!(15), &json!(29000), &json!("model_switch"), &json!("gemini-4-neon-low")));
    assert_eq!(drops[1]["nearby_observations"], json!([
        {"conversation_call": 8, "model_changed_from": "gemini-3.8-flash-low", "model": "gemini-4-neon-high"},
    ]), "the change before call 8, one call away; none before call 6 (an effort level is no change)");
    assert_eq!((&drops[2]["conversation_call"], &drops[2]["model"], &drops[2]["cause"], &drops[2]["turn"]), (&json!(10), &Value::Null, &json!("unknown"), &json!(4)));
    let calls = agy["calls"].as_array().unwrap();
    assert_eq!(calls.len(), 11);
    assert_eq!(calls[0]["comparable"], false);
    assert_eq!((&calls[7]["conversation_call"], &calls[7]["model_changed_from"], &calls[7]["dropped"], &calls[7]["cause"]),
        (&json!(8), &json!("gemini-3.8-flash-low"), &Value::Null, &Value::Null));
    assert_eq!((&calls[10]["turn"], &calls[10]["step_index"], &calls[10]["model_changed_from"]), (&json!(4), &json!(22), &Value::Null));
    assert!(calls.iter().all(|c| c.get("nearby_observations").is_none()));
    let without_calls = json_out(h.run(&["cache", &c_main(), "--json", "--no-scan"]), 0);
    assert_eq!((without_calls["agy"]["calls"].as_array().unwrap().len(), without_calls["agy"]["read_drops"].as_array().unwrap().len()), (0, 3));

    let (text, _) = checked(h.run(&["cache", &c_main(), "--calls", "--no-scan"]), 0);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "all time · 1 session");
    assert!(lines[1].starts_with(&format!("{} · agy  ", c_main())), "{text}");
    assert_eq!(lines[3], "agy · main conversation · hit 78.3% · 206,001 read / 263,000 input · 11 calls · read drops 3 (10 comparable pairs) · 1 after a model change");
    assert_eq!(&lines[4..8], [
        "conversation call 4 · turn 2 · step 7 · 2026-11-23 09:10 · gemini-4-neon-high · cache read drop · 10,000 fewer tokens · cause unknown",
        "conversation call 7 · turn 3 · step 15 · 2026-11-23 09:20 · gemini-3.8-flash-low · cache read drop · 29,000 fewer tokens · after a model change from gemini-4-neon-low",
        "  before conversation call 8 · model changed from gemini-3.8-flash-low to gemini-4-neon-high",
        "conversation call 10 · turn 4 · step 20 · 2026-11-23 09:32 · — · cache read drop · 25,000 fewer tokens · cause unknown",
    ]);
    assert_eq!(lines[8], "conversation call 1 · 2026-11-23 09:00 · turn 1 · step 1 · gemini-4-neon-high · uncached 1,000 · read 0 · output 100");
    assert_eq!(lines[11], "conversation call 4 · 2026-11-23 09:10 · turn 2 · step 7 · gemini-4-neon-high · uncached 3,000 · read 40,000 · output 60 · cache read drop");
    assert_eq!(lines[14], "conversation call 7 · 2026-11-23 09:20 · turn 3 · step 15 · gemini-3.8-flash-low · uncached 20,000 · read 0 · output 30 · model changed from gemini-4-neon-low before this call · cache read drop");
    assert_eq!(lines.len(), 19);
    assert!(!text.contains("rebuil"), "{text}");

    // a subagent's conversation: its calls, not compared
    let child = json_out(h.run(&["cache", &c_child(), "--calls", "--json", "--no-scan"]), 0);
    assert_eq!((&child["agy"]["main"], &child["agy"]["read_drops"], &child["agy"]["totals"]["read_drops"]), (&json!(false), &json!([]), &Value::Null));
    assert_eq!(child["agy"]["calls"].as_array().unwrap().len(), 2);
    assert_eq!(child["agy"]["calls"][0]["turn"], Value::Null, "before any prompt");
    let (text, _) = checked(h.run(&["cache", &c_child(), "--no-scan"]), 0);
    assert!(text.contains("\nagy · subagent conversation, not compared · hit 99.6% · 50,000 read / 50,200 input · 2 calls · read drops — (0 comparable pairs)\n"), "{text}");
    // a conversation without calls
    let none = json_out(h.run(&["cache", &c_nocall(), "--json", "--no-scan"]), 0);
    assert_eq!((&none["agy"]["main"], &none["agy"]["totals"]["calls"], &none["agy"]["totals"]["hit_rate"]), (&json!(true), &json!(0), &Value::Null));
}

/// Without `--provider`, Claude's part and agy's are both there; `--provider claude` is the same
/// with or without agy's sessions in the index.
#[test]
fn cache_shows_claude_and_agy_together_and_claude_alone_is_unchanged() {
    let h = Home::new("agy_cache");
    let v = json_out(h.run(&["cache", "-d", "0", "--json"]), 0);
    assert!(v["totals"].is_object() && v["agy"]["totals"]["calls"] == 21, "{v}");
    let providers: Vec<_> = v["results"].as_array().unwrap().iter().map(|r| r["provider"].as_str().unwrap()).collect();
    assert!(providers.contains(&"claude") && providers.contains(&"agy"), "{providers:?}");
    let (text, _) = checked(h.run(&["cache", "-d", "0", "--no-scan"]), 0);
    assert!(text.contains("\nagy · hit 85.5% · "), "{text}");
    assert!(text.lines().next().unwrap().contains(" · Claude "), "{text}");
    assert!(!text.contains("Codex · ") && v.get("codex").is_none(), "no Codex part without Codex sessions: {text}");
    let codex = json_out(h.run(&["cache", "--provider", "codex", "-d", "0", "--json", "--no-scan"]), 0);
    assert!(codex["codex"].is_object() && codex.get("agy").is_none(), "{codex}");

    let none = h.sb.tmp.path().join("none/index.sqlite");
    let run = |db: Option<&Path>, agy: &Path, args: &[&str]| -> String {
        let mut cmd = h.asm();
        cmd.env("ASM_AGY_DIR", agy);
        if let Some(db) = db {
            cmd.env("ASM_DB", db);
        }
        let (out, err) = checked(cmd.args(args).output().unwrap(), 0);
        let text = format!("{out}{err}").replace(&h.sb.tmp.path().to_string_lossy().into_owned(), "<TMP>");
        regex::Regex::new(r#""elapsed_ms": \d+"#).unwrap().replace_all(&text, r#""elapsed_ms": <T>"#).into_owned()
    };
    for args in [
        &["cache", "--provider", "claude", "-d", "0"][..],
        &["cache", "--provider", "claude", "-d", "0", "--json"],
        &["cache", "--provider", "claude", "-d", "0", "--by", "model"],
        &["cache", "--provider", "claude", "-d", "0", "--by", "day", "--json"],
        &["cache", "--provider", "claude", S1, "--calls", "--json"],
    ] {
        assert_eq!(run(Some(&none), Path::new(NO_AGY), args), run(None, h.agy.root(), args), "asm {args:?}");
    }
}

/// K2 (agy-p3-review): a call exactly at the end of the range is out of it (`--until` is the next
/// local midnight, not included); days are local days; a call without a time counts only when the
/// range is unbounded, under no day.
#[test]
fn cache_ranges_and_days_follow_each_agy_call_s_own_local_time() {
    let h = Home::new("agy_cache");
    let input = |step: u32, at: &str| json!({"step_index": step, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
        "created_at": at, "content": "<USER_REQUEST>\nOnce\n</USER_REQUEST>"});
    let call = |step: u32, at: Option<&str>| {
        let mut v = json!({"step_index": step, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high",
            "content": format!("call {step}"), "input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 1});
        if let Some(at) = at {
            v["created_at"] = json!(at);
        }
        v
    };
    let lines = [
        input(0, "2026-11-24T10:00:00Z"),
        call(1, Some("2026-11-24T15:30:00Z")),   // 23:30 in Shanghai, 11-24
        call(3, Some("2026-11-24T16:30:00Z")),   // 00:30 in Shanghai, 11-25
        call(5, Some("2026-11-25T00:00:00Z")),   // UTC midnight: --until 2026-11-24's end, not in it
        call(7, None),                            // no time: 0
    ];
    fs::write(h.log(&c_single()), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    let single = |v: &Value| by_id(&v["results"]).get(&c_single()).map(|r| r["stats"]["calls"].clone());

    let utc = json_out(h.run(&["cache", "--provider", "agy", "--since", "2026-11-24", "--until", "2026-11-24", "--json"]), 0);
    assert_eq!(single(&utc), Some(json!(2)), "steps 1 and 3; step 5 is at the range's end, step 7 has no time");
    let next = json_out(h.run(&["cache", "--provider", "agy", "--since", "2026-11-25", "--until", "2026-11-25", "--json", "--no-scan"]), 0);
    assert_eq!(single(&next), Some(json!(1)), "step 5 opens the next day");
    let all = json_out(h.run(&["cache", "--provider", "agy", "-d", "0", "--by", "day", "--json", "--no-scan"]), 0);
    assert_eq!(single(&all), Some(json!(4)), "unbounded: the call without a time too");
    let day = |v: &Value, key: Value| v["agy"]["groups"].as_array().unwrap().iter().find(|g| g["key"] == key).map(|g| g["stats"]["calls"].clone());
    assert_eq!((day(&all, json!("2026-11-24")), day(&all, json!("2026-11-25")), day(&all, Value::Null)), (Some(json!(5)), Some(json!(1)), Some(json!(1))));

    let shanghai = |args: &[&str]| json_out(h.asm().env("TZ", "Asia/Shanghai").args(args).output().unwrap(), 0);
    let local = shanghai(&["cache", "--provider", "agy", "-d", "0", "--by", "day", "--json", "--no-scan"]);
    // 2026-11-24 in Shanghai: c_steady's three (17:00), step 1 (23:30); 11-25: steps 3 and 5
    assert_eq!((day(&local, json!("2026-11-24")), day(&local, json!("2026-11-25")), day(&local, Value::Null)), (Some(json!(4)), Some(json!(2)), Some(json!(1))));
    let local_range = shanghai(&["cache", "--provider", "agy", "--since", "2026-11-24", "--until", "2026-11-24", "--json", "--no-scan"]);
    assert_eq!(single(&local_range), Some(json!(1)), "the local day ends at 16:00 UTC");
}

/// The overview leaves out the conversation the agy shell runs in (`ANTIGRAVITY_CONVERSATION_ID`;
/// in an agy subagent, that subagent's), as `search` does, and says so in `meta`.
#[test]
fn cache_leaves_out_the_current_agy_conversation_as_search_does() {
    let h = Home::new("agy_cache");
    json_out(h.run(&["cache", "-d", "0", "--json"]), 0);
    let shell = |id: &str, args: &[&str]| json_out(h.asm().env("ANTIGRAVITY_CONVERSATION_ID", id).args(args).output().unwrap(), 0);
    let excluded = json!([{"provider": "agy", "session_id": c_main()}]);
    let v = shell(&c_main(), &["cache", "-d", "0", "--json", "--no-scan"]);
    assert_eq!(v["meta"]["excluded_sessions"], excluded);
    assert!(!ids(&v["results"]).contains(&c_main()));
    assert_eq!(v["agy"]["totals"]["calls"], 10);
    let search = shell(&c_main(), &["search", "Look", "-d", "0", "--json", "--no-scan"]);
    assert_eq!(search["meta"]["excluded_sessions"], v["meta"]["excluded_sessions"]);
    let agy_only = shell(&c_main(), &["cache", "--provider", "agy", "-d", "0", "--json", "--no-scan"]);
    assert_eq!(agy_only["meta"]["excluded_sessions"], excluded);
    let claude_only = shell(&c_main(), &["cache", "--provider", "claude", "-d", "0", "--json", "--no-scan"]);
    assert_eq!(claude_only["meta"]["excluded_sessions"], json!([]));
    let with_self = shell(&c_main(), &["cache", "-d", "0", "--include-self", "--json", "--no-scan"]);
    assert_eq!((&with_self["meta"]["excluded_sessions"], &with_self["agy"]["totals"]["calls"]), (&json!([]), &json!(21)));
    // asked by ID: answered, nothing left out
    let one = shell(&c_main(), &["cache", &c_main(), "--json", "--no-scan"]);
    assert_eq!((one["meta"].get("excluded_sessions"), &one["agy"]["totals"]["calls"]), (None, &json!(11)));
    // inside a subagent the variable names the subagent: it is left out, its parent is not
    let sub = shell(&c_child(), &["cache", "-d", "0", "--json", "--no-scan"]);
    assert_eq!(sub["meta"]["excluded_sessions"], json!([{"provider": "agy", "session_id": c_child()}]));
    assert!(ids(&sub["results"]).contains(&c_main()) && !ids(&sub["results"]).contains(&c_child()));
}

// ---- favorites -------------------------------------------------------------------------------

fn agy_package(h: &Home, id: &str) -> PathBuf {
    h.sb.fav_root().join("agy").join(id)
}

/// `favorite` / `unfavorite` save and trash an agy package; a conversation without a log cannot be
/// favorited; the last copy (agy no longer has the log) needs `--yes`.
#[test]
fn favorites_of_agy_conversations_save_and_trash_packages() {
    let h = Home::new("agy_conv");
    let (out, _) = checked(h.run(&["favorite", &v_rich()[..8], "--provider", "agy"]), 0);
    assert_eq!(out, format!("Favorited {} · agy\n", v_rich()));
    assert!(agy_package(&h, &v_rich()).join("manifest.json").is_file());
    let card = json_out(h.run(&["session", &v_rich(), "--json", "--no-scan"]), 0);
    assert_eq!(card["session"]["favorite"], true);
    let (_, err) = checked(h.run(&["favorite", &v_rich()]), 1);
    assert!(err.contains("already a favorite"), "{err}");
    let (out, _) = checked(h.run(&["unfavorite", &v_rich()]), 0);
    assert_eq!(out, format!("Unfavorited {} · agy\n", v_rich()));
    assert!(!agy_package(&h, &v_rich()).exists());
    assert!(fs::read_dir(h.trash()).unwrap().count() > 0, "moved to ASM_TRASH_DIR");
    let (_, err) = checked(h.run(&["unfavorite", &v_rich()]), 1);
    assert!(err.contains("not an agy favorite"), "{err}");

    // no log to save
    for id in [v_hist(), v_nolog()] {
        let (_, err) = checked(h.run(&["favorite", &id]), 1);
        assert!(err.contains("no transcript log"), "{id}: {err}");
        assert!(!agy_package(&h, &id).exists());
    }

    // the last copy: agy deleted the log after the favorite was saved
    checked(h.run(&["favorite", &v_retry()]), 0);
    fs::remove_file(h.log(&v_retry())).unwrap();
    let (_, err) = checked(h.run(&["unfavorite", &v_retry()]), 1);
    assert!(err.contains("original is gone; use --yes to trash the last copy"), "{err}");
    assert!(agy_package(&h, &v_retry()).join("manifest.json").is_file(), "kept");
    let (out, _) = checked(h.run(&["unfavorite", &v_retry(), "--yes"]), 0);
    assert_eq!(out, format!("Unfavorited {} · agy\n", v_retry()));
    assert!(!agy_package(&h, &v_retry()).exists());
}

/// The same ID in Claude and agy is ambiguous for the favorites commands too; `--provider` picks.
#[test]
fn favorites_resolve_ids_across_three_sources() {
    let h = Home::with_codex("agy_conv");
    h.claude(&v_rich(), "claude side");
    for args in [&["favorite", &v_rich()][..], &["unfavorite", &v_rich()], &["favorite", &v_rich()[..8]]] {
        let (_, err) = checked(h.run(args), 1);
        assert!(err.contains(&format!("  claude  {}", v_rich())) && err.contains(&format!("  agy  {}", v_rich())) && err.contains("--provider"), "{args:?}: {err}");
    }
    assert!(!agy_package(&h, &v_rich()).exists());
    checked(h.run(&["favorite", &v_rich(), "--provider", "agy"]), 0);
    checked(h.run(&["favorite", &v_rich(), "--provider", "claude"]), 0);
    assert!(agy_package(&h, &v_rich()).join("manifest.json").is_file());
    let (out, _) = checked(h.run(&["unfavorite", &v_rich(), "--provider", "agy"]), 0);
    assert_eq!(out, format!("Unfavorited {} · agy\n", v_rich()));
    let claude = json_out(h.run(&["session", &v_rich(), "--provider", "claude", "--json", "--no-scan"]), 0);
    assert_eq!(claude["session"]["favorite"], true, "the Claude favorite stays");
    let (_, err) = checked(h.run(&["favorite", CODEX_THREAD, "--provider", "agy"]), 1);
    assert!(err.contains(CODEX_THREAD), "{err}");
}

/// `favorites-dir` moves `claude/`, `codex/` and `agy/` together and counts them all.
#[test]
fn favorites_dir_moves_and_counts_all_three_namespaces() {
    let h = Home::with_codex("agy_conv");
    let root = h.sb.tmp.path().join("favs");
    let asm = || {
        let mut cmd = h.asm();
        cmd.env_remove("ASM_FAVORITES_DIR");
        cmd
    };
    checked(asm().args(["favorites-dir", root.to_str().unwrap()]).output().unwrap(), 0);
    checked(asm().args(["favorite", &v_rich()]).output().unwrap(), 0);
    checked(asm().args(["favorite", S1]).output().unwrap(), 0);
    checked(asm().args(["favorite", CODEX_THREAD]).output().unwrap(), 0);
    let new = h.sb.tmp.path().join("favs-moved");
    let (out, _) = checked(asm().args(["favorites-dir", new.to_str().unwrap()]).output().unwrap(), 0);
    assert_eq!(out, format!("{} (moved 3, skipped 0)\n", new.canonicalize().unwrap().display()));
    for ns in ["agy", "codex", "claude"] {
        assert!(fs::read_dir(new.join(ns)).unwrap().count() > 0, "{ns}");
    }
    let card = json_out(asm().args(["session", &v_rich(), "--json", "--no-scan"]).output().unwrap(), 0);
    assert_eq!(card["session"]["favorite"], true);
}

// ---- index / stats ---------------------------------------------------------------------------

/// `stats` and `index` give agy's counts on a line of their own: sessions, history-only rows,
/// rows without a log, messages, projects and logs.
#[test]
fn index_and_stats_report_agy_counts() {
    let h = Home::new("agy_conv");
    let (out, _) = checked(h.run(&["index"]), 0);
    let lines: Vec<_> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    assert!(lines[2].starts_with("claude: "), "{out}");
    let agy_line = lines[3];
    let db = Db::open_read_only(&h.sb.db_path()).unwrap();
    let agy = db.stats_for(Some(agent_session_core::model::Provider::Agy)).unwrap();
    assert_eq!(agy.sessions, 9, "eight in agy's database, one in history.jsonl alone");
    assert_eq!(agy_line, format!("agy: 9 sessions, {} history only, 2 missing records, {} messages, 1 projects, 7 files", agy.history_only, agy.messages));
    assert!(agy.messages > 0);

    let (stats, _) = checked(h.run(&["stats"]), 0);
    assert!(stats.ends_with(&format!("{agy_line}\n")), "{stats}");
    assert!(stats.contains("\nclaude: ") && !stats.contains("\ncodex: "), "no Codex line without Codex sessions: {stats}");
    let (codex, _) = checked(h.run(&["stats", "--provider", "codex"]), 0);
    assert!(codex.ends_with("\ncodex: 0 sessions, 0 history only, 0 missing records, 0 messages, 0 projects, 0 files\n"), "{codex}");
    let (only, _) = checked(h.run(&["stats", "--provider", "agy"]), 0);
    let only: Vec<_> = only.lines().filter(|l| !l.starts_with("db: ") && !l.starts_with("size: ")).collect();
    assert_eq!(only, [
        "sessions: 9".to_string(), format!("history only: {}", agy.history_only), format!("messages: {}", agy.messages),
        "projects: 1".into(), "files: 7".into(), agy_line.to_string(),
    ]);
}

/// When agy's records could not all be read, `index` says so on agy's line, which then appears
/// even before any agy row: its summary database unreadable, or its folder gone.
#[test]
fn index_reports_how_agy_s_records_were_read() {
    let h = Home::new("agy_conv");
    checked(h.run(&["index"]), 0);
    fs::write(h.agy.summary_db(), b"not a database").unwrap();
    let (out, _) = checked(h.run(&["index"]), 0);
    let agy_line = out.lines().last().unwrap();
    assert!(agy_line.starts_with("agy: 9 sessions, ") && agy_line.contains(" · not fully read (read from transcript logs only: "), "{out}");

    let moved = h.sb.tmp.path().join("agy-moved");
    fs::rename(h.agy.root(), &moved).unwrap();
    let (out, _) = checked(h.run(&["index"]), 0);
    assert!(out.lines().last().unwrap().ends_with(" files · its folder is missing; agy rows kept as they were"), "{out}");

    // a fresh index while agy's database is unreadable: the line is there with what brain/ gave
    fs::rename(&moved, h.agy.root()).unwrap();
    let fresh = h.sb.tmp.path().join("fresh/index.sqlite");
    let (out, _) = checked(h.asm().env("ASM_DB", &fresh).arg("index").output().unwrap(), 0);
    assert!(out.lines().last().unwrap().starts_with("agy: ") && out.contains(" · not fully read (read from transcript logs only: "), "{out}");

    // no agy folder and no agy rows: no agy line, as before agy
    let plain = Home::new("agy_conv");
    let (out, _) = checked(plain.asm().env("ASM_AGY_DIR", NO_AGY).arg("index").output().unwrap(), 0);
    assert_eq!(out.lines().count(), 2, "{out}");
}

/// Decision 40: an agy root that holds none of agy's records (an empty folder; one with only an
/// empty `brain/` beside folders agy keeps nothing of a conversation in) counts as no agy root.
/// With Claude's data alone, and with Claude's and Codex's, `index` and `stats` say word for word
/// what they say without one.
#[test]
fn an_agy_root_without_any_of_agy_s_records_is_no_agy_root() {
    let times = regex::Regex::new(r"\d+\.\d{3}s").unwrap();
    for codex in [false, true] {
        let h = if codex { Home::with_codex("agy_minimal") } else { Home::new("agy_minimal") };
        let tmp = h.sb.tmp.path();
        let empty = tmp.join("agy-empty");
        fs::create_dir_all(&empty).unwrap();
        let brain_only = tmp.join("agy-brain-only");
        for dir in ["brain", "presence", "cache"] {
            fs::create_dir_all(brain_only.join(dir)).unwrap();
        }
        let answers = |name: &str, root: &Path| -> Vec<(String, String)> {
            let db = tmp.join(name).join("index.sqlite");
            let run = |args: &[&str]| {
                let (out, err) = checked(h.asm().env("ASM_AGY_DIR", root).env("ASM_DB", &db).args(args).output().unwrap(), 0);
                (times.replace_all(&out.replace(db.to_str().unwrap(), "<DB>"), "<T>s").into_owned(), err)
            };
            [&["index"][..], &["stats"], &["index"], &["stats", "--provider", "claude"], &["stats", "--provider", "agy"]]
                .into_iter().map(run).collect()
        };
        let without = answers("idx-without", Path::new(NO_AGY));
        assert!(!without[0].0.contains("agy:"), "{}", without[0].0);
        assert_eq!(answers("idx-empty", &empty), without, "an empty agy folder (Codex: {codex})");
        assert_eq!(answers("idx-brain-only", &brain_only), without, "an empty brain/ (Codex: {codex})");
    }
}

/// Decision 40's other side: a root without agy's summary database that still has some of agy's
/// records is read from them, and `index` says it was not read in full: conversation logs under
/// `brain/` (rows from them), or `history.jsonl` alone.
#[test]
fn an_agy_root_with_only_some_of_agy_s_records_is_read_from_what_it_has() {
    let h = Home::new("agy_conv");
    let tmp = h.sb.tmp.path();
    let brain = tmp.join("agy-brain");
    fs::create_dir_all(&brain).unwrap();
    fs::rename(h.agy.root().join("brain"), brain.join("brain")).unwrap();
    let history = tmp.join("agy-history");
    fs::create_dir_all(&history).unwrap();
    fs::rename(h.agy.history_file(), history.join("history.jsonl")).unwrap();
    for (name, root, rows) in [("idx-brain", &brain, "agy: 7 sessions, "), ("idx-history", &history, "agy: ")] {
        let db = tmp.join(name).join("index.sqlite");
        let (out, _) = checked(h.asm().env("ASM_AGY_DIR", root).env("ASM_DB", &db).arg("index").output().unwrap(), 0);
        let line = out.lines().last().unwrap();
        assert!(line.starts_with(rows) && line.contains(" · not fully read (read from transcript logs only: no summary database at "), "{name}: {out}");
    }
}

/// Decision 40 with agy rows in the index: agy's folder emptied is as if it were gone (the rows
/// kept as they were), and `index` says which of the two it is.
#[test]
fn index_says_when_agy_s_folder_holds_none_of_its_records_any_more() {
    let h = Home::new("agy_conv");
    checked(h.run(&["index"]), 0);
    let before = json_out(h.run(&["cost", "--provider", "agy", "-n", "100", "--json", "--no-scan"]), 0);
    fs::rename(h.agy.root(), h.sb.tmp.path().join("agy-moved")).unwrap();
    fs::create_dir_all(h.agy.root().join("brain")).unwrap();
    let (out, _) = checked(h.run(&["index"]), 0);
    assert!(out.lines().last().unwrap().starts_with("agy: 9 sessions, "), "{out}");
    assert!(out.lines().last().unwrap().ends_with(" files · its folder holds no agy records; agy rows kept as they were"), "{out}");
    let after = json_out(h.run(&["cost", "--provider", "agy", "-n", "100", "--json", "--no-scan"]), 0);
    assert_eq!(after["results"], before["results"], "rows kept as they were");
}

/// The other two ways agy's records can go unread, on `index`'s agy line: its summary database
/// held locked by another process, and its folder out of reach.
#[test]
fn index_says_when_agy_s_records_are_locked_or_out_of_reach() {
    let h = Home::new("agy_conv");
    checked(h.run(&["index"]), 0);
    let locker = rusqlite::Connection::open(h.agy.summary_db()).unwrap();
    let mode: String = locker.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "delete");
    locker.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let locked = h.run(&["index"]);
    locker.execute_batch("COMMIT").unwrap();
    let (out, _) = checked(locked, 0);
    assert!(out.lines().last().unwrap().starts_with("agy: 9 sessions, "), "{out}");
    assert!(out.lines().last().unwrap().ends_with(" files · not fully read (its database or the agy ledger is locked); agy rows kept as they were"), "{out}");

    use std::os::unix::fs::PermissionsExt;
    let sb = sandbox();
    let gate = sb.tmp.path().join("gate");
    let far = Home { agy: agy_copy("agy_conv", &gate.join("agy")), sb, codex: None };
    checked(far.run(&["index"]), 0);
    fs::set_permissions(&gate, fs::Permissions::from_mode(0o000)).unwrap();
    let blocked = far.run(&["index"]);
    fs::set_permissions(&gate, fs::Permissions::from_mode(0o755)).unwrap();
    let (out, _) = checked(blocked, 0);
    let line = out.lines().last().unwrap();
    assert!(line.starts_with("agy: 9 sessions, ") && line.contains(" files · not fully read (its folder cannot be read: "), "{out}");
    assert!(line.ends_with("Permission denied (os error 13)); agy rows kept as they were"), "{out}");
}

/// `asm cache --sort cost` over three sources: all time, each source's rows add up to what
/// `asm cost` totals for that source (every call is counted once), and the rows come in
/// descending amounts, the ones without an estimate last.
#[test]
fn cache_sort_cost_ranks_three_sources_by_what_asm_cost_estimates() {
    let mut h = Home::new("agy_pricing");
    let codex = h.sb.tmp.path().join("codex");
    codex_copy("codex_usage", &codex);
    h.codex = Some(codex);
    h.claude(&p_claude(), "a Claude row without calls");
    let all = json_out(h.run(&["cache", "-d", "0", "--sort", "cost", "-n", "0", "--json"]), 0);
    assert_eq!(all["meta"]["sort"], "cost");
    let providers: std::collections::BTreeSet<_> =
        all["results"].as_array().unwrap().iter().map(|r| r["provider"].as_str().unwrap().to_string()).collect();
    assert!(providers.contains("agy") && providers.contains("codex"), "{providers:?}");
    let amounts: Vec<Option<f64>> = all["results"].as_array().unwrap().iter().map(|r| r["estimated_usd"].as_f64()).collect();
    let known = amounts.iter().take_while(|a| a.is_some()).count();
    assert!(amounts[known..].iter().all(Option::is_none), "unpriced rows last: {amounts:?}");
    assert!(amounts[..known].windows(2).all(|w| w[0] >= w[1]), "descending: {amounts:?}");
    for provider in ["agy", "codex"] {
        let cache = json_out(h.run(&["cache", "-d", "0", "--sort", "cost", "-n", "0", "--provider", provider, "--json", "--no-scan"]), 0);
        let rows = cache["results"].as_array().unwrap();
        assert!(!rows.is_empty(), "{provider}");
        let sum: f64 = rows.iter().filter_map(|r| r["estimated_usd"].as_f64()).sum();
        let cost = json_out(h.run(&["cost", "--provider", provider, "--json", "--no-scan"]), 0);
        approx(&json!(sum), cost["totals"]["estimated_usd"].as_f64().unwrap());
    }
    let (text, _) = checked(h.run(&["cache", "-d", "0", "--sort", "cost", "--no-scan"]), 0);
    assert!(text.contains("top sessions by cost:"), "{text}");
    let ranked = text.split("top sessions by cost:\n").nth(1).unwrap();
    assert!(ranked.lines().take_while(|l| !l.starts_with("showing")).all(|l| l.contains(" · cost in range ")), "{text}");
    let (plain, _) = checked(h.run(&["cache", "-d", "0", "--no-scan"]), 0);
    assert!(!plain.contains("cost in range"), "{plain}");
}

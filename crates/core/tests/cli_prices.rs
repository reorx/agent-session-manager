mod common;
use common::*;
use std::process::Command;

#[test]
fn update_then_use_file_without_network_and_fall_back_on_corruption() {
    let sb = sandbox();
    std::fs::write(sb.transcript(ALPHA,S1),include_str!("fixtures/cache_store.jsonl")).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_asm"))
            .env("ASM_DB",sb.db_path()).env("ASM_CLAUDE_DIR",sb.root())
            .env("ASM_AGY_DIR",NO_AGY).env("ASM_CODEX_DIR",NO_CODEX)
            .env("ASM_PRICES_URL",format!("file://{}/tests/fixtures/prices",env!("CARGO_MANIFEST_DIR")))
            .env("ASM_PRICES_BACKUP_URL","file:///nonexistent")
            .args(args).output().unwrap();
        assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    let old = run(&["prices","--json"]);
    assert!(old.contains("built-in"));
    assert!(run(&["prices","--update"]).contains("pi.dev"));
    assert!(run(&["prices","--json"]).contains("pi.dev"));
    std::fs::write(sb.db_path().with_file_name("model-prices.json"),"bad").unwrap();
    assert_eq!(run(&["prices","--json"]),old);
}

#[test]
fn catalog_only_fast_calls_are_unpriced_and_the_normal_subtotal_is_marked() {
    let sb = sandbox();
    let fixture = include_str!("fixtures/cache_store.jsonl").replace("claude-sonnet-5","claude-new")
        .replacen("\"output_tokens\":10","\"speed\":\"fast\",\"output_tokens\":10",1);
    std::fs::write(sb.transcript(ALPHA,S1),fixture).unwrap();
    std::fs::write(sb.db_path().with_file_name("model-prices.json"), r#"{
        "version":1, "providers":{"anthropic":{"pi":{"fetched_at_ms":1,
        "models":{"claude-new":{"input":4,"output":20,"cache_read":0.2}}}}}}"#).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_asm"))
            .env("ASM_DB",sb.db_path()).env("ASM_CLAUDE_DIR",sb.root())
            .env("ASM_AGY_DIR",NO_AGY).env("ASM_CODEX_DIR",NO_CODEX)
            .args(args).output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let text = run(&["cost"]);
    assert!(text.lines().any(|line|line.contains("11111111") && line.contains('*')), "{text}");
    let json: serde_json::Value = serde_json::from_str(&run(&["cost","--json"])).unwrap();
    let session = json["results"].as_array().unwrap().iter().find(|s|s["session_id"]==S1).unwrap();
    assert_eq!(session["partial"], true);
    assert!(session["estimated_usd"].as_f64().unwrap()>0.);
}

#[test]
#[ignore = "compare with the previous release supplied in ASM_BASELINE_BIN"]
fn no_catalog_matches_previous_release_byte_for_byte() {
    let old = std::env::var("ASM_BASELINE_BIN").unwrap();
    let sb = sandbox();
    let codex = codex_copy("codex_usage",&sb.tmp.path().join("codex"));
    let agy = agy_copy("agy_pricing",&sb.tmp.path().join("agy"));
    let run = |bin: &str, args: &[&str]| {
        let out = Command::new(bin)
            .env("ASM_DB",sb.tmp.path().join(if bin==old {"old.sqlite"} else {"new.sqlite"}))
            .env("ASM_CLAUDE_DIR",sb.root()).env("ASM_AGY_DIR",agy.root()).env("ASM_CODEX_DIR",codex.root())
            .env("TZ","UTC").env("NO_COLOR","1").env_remove("CODEX_SQLITE_HOME")
            .env_remove("CLAUDE_CODE_SESSION_ID").env_remove("CODEX_THREAD_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID").args(args).output().unwrap();
        assert!(out.status.success(),"{args:?}: {}",String::from_utf8_lossy(&out.stderr));
        // Only hide the measured duration, preserving every other byte.
        let timing = regex::bytes::Regex::new(r#"(?m)"elapsed_ms": \d+| · \d+\.\d\d?s$"#).unwrap();
        timing.replace_all(&out.stdout,b"<duration>".as_slice()).into_owned()
    };
    for cmd in ["cost","cost --provider claude","cost --as claude-sonnet-5","cost --compare",
        "cache -d 0","projects","session 11111111","search -d 0 alpha","list alpha","session-old 11111111","transcript 11111111-aaaa-4bbb-8ccc-000000000001"] {
        let mut args = cmd.split_whitespace().collect::<Vec<_>>();
        for json in [false,true] {
            if json {
                if matches!(args[0],"list"|"session-old"|"transcript") {continue;}
                args.push("--json");
            }
            let first = run(&old, &args);
            let second = run(env!("CARGO_BIN_EXE_asm"), &args);
            assert!(first==second,"{args:?}, first difference {:?}",first.iter().zip(second).position(|(a,b)|*a!=b));
        }
    }
}

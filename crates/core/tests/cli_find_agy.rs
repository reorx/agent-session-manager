//! Three-source agent CLI (`search`, `projects`, `session`, `transcript`) with Antigravity CLI (`agy`).
mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use agent_session_core::agy::{AgyDir, conversation as agy_conv, snapshot as agy_snapshot};
use agent_session_core::codex::CodexDir;
use agent_session_core::index::{Db, Indexer};
use agent_session_core::model::SessionId;
use agent_session_core::search::Matcher;
use agent_session_core::search::regex::MatchRole;
use common::*;
use serde_json::{Value, json};

const CODEX_THREAD: &str = "019a0041-c0de-7000-8000-000000000041";

fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

fn c_rich() -> String { aid(0x31) }
fn c_sub() -> String { aid(0x32) }
fn c_empty() -> String { aid(0x34) }
fn c_gone() -> String { aid(0x35) }
fn c_hist() -> String { aid(0x36) }
fn c_nolog() -> String { aid(0x37) }
fn c_retry() -> String { aid(0x39) }
fn u_main() -> String { aid(0x51) }

struct Three {
    sb: Sandbox,
    codex: CodexDir,
    agy: AgyDir,
}

impl Three {
    fn new(agy_fixture_name: &str) -> Self {
        let sb = sandbox();
        let codex = codex_copy("codex_history", &sb.tmp.path().join("codex"));
        let agy = agy_copy(agy_fixture_name, &sb.tmp.path().join("agy"));
        Self { sb, codex, agy }
    }

    fn asm(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_asm"));
        cmd.env("ASM_CLAUDE_DIR", self.sb.root())
            .env("ASM_CODEX_DIR", self.codex.root())
            .env("ASM_AGY_DIR", self.agy.root())
            .env("ASM_DB", self.sb.db_path())
            .env("ASM_FAVORITES_DIR", self.sb.fav_root())
            .env("NO_COLOR", "1")
            .env_remove("CODEX_SQLITE_HOME")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_APP_DATA_DIR");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.asm().args(args).output().unwrap()
    }

    fn claude(&self, id: &str, project: &str, text: &str) -> PathBuf {
        let path = self.sb.transcript(ALPHA, id);
        let prompt = json!({
            "type": "user", "uuid": format!("cli-agy-{id}"), "cwd": project, "sessionId": id,
            "timestamp": "2026-11-20T10:00:00Z", "message": {"role": "user", "content": text}
        });
        fs::write(&path, format!("{prompt}\n")).unwrap();
        path
    }

    fn agy_log(&self, id: &str) -> PathBuf {
        self.agy.root().join("brain").join(id).join(".system_generated/logs/transcript_full.jsonl")
    }
}

fn checked(out: Output, code: i32) -> (String, String) {
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(code), "stdout={stdout}\nstderr={stderr}");
    (stdout, stderr)
}

fn json_out(out: Output, code: i32) -> Value {
    serde_json::from_str(&checked(out, code).0).unwrap()
}

fn identities(value: &Value) -> Vec<(&str, &str)> {
    value.as_array().unwrap().iter().map(|s| {
        (s["provider"].as_str().unwrap(), s["session_id"].as_str().unwrap())
    }).collect()
}

#[test]
fn three_source_search_filters_by_provider_and_scans_agy_tools_and_regex() {
    let f = Three::new("agy_conv");
    let shared_claude = "c1000001-a999-4000-8000-000000000001";
    f.claude(shared_claude, "/Users/me/Code/alpha", "Fix the parser please");

    // Default FTS search finds all three providers (`parser` is in Claude, Codex, and agy c_rich).
    let mixed = json_out(f.run(&["search", "parser", "-d", "0", "-n", "0", "--json"]), 0);
    let ids = identities(&mixed["results"]);
    assert!(ids.contains(&("claude", shared_claude)), "{ids:?}");
    assert!(ids.contains(&("codex", CODEX_THREAD)), "{ids:?}");
    assert!(ids.contains(&("agy", c_rich().as_str())), "{ids:?}");
    assert_eq!(mixed["meta"]["provider"], Value::Null);

    // --provider agy isolates agy results before total & limit.
    let agy_only = json_out(f.run(&["search", "parser", "--provider", "agy", "-d", "0", "-n", "1", "--json"]), 0);
    assert_eq!(agy_only["meta"]["provider"], "agy");
    assert_eq!(agy_only["results"].as_array().unwrap().len(), 1);
    assert_eq!(agy_only["results"][0]["provider"], "agy");
    assert_eq!(agy_only["results"][0]["session_id"], c_rich());

    // Global --agy-dir overrides ASM_AGY_DIR.
    let no_agy_db = f.sb.tmp.path().join("no-agy/index.sqlite");
    let overridden = json_out(
        f.asm().args(["--agy-dir", NO_AGY, "--db", no_agy_db.to_str().unwrap(), "search", "parser", "--provider", "agy", "-d", "0", "--json"])
            .output().unwrap(),
        0,
    );
    assert_eq!(overridden["meta"]["total"], 0);

    // Regex scan on text kinds matches FTS counts & turns for agy.
    let fts = json_out(f.run(&["search", "parser", "--in", "prompt,reply,thinking,other", "--provider", "agy", "-d", "0", "-n", "0", "--json"]), 0);
    let scan = json_out(f.run(&["search", "pars.r", "--regex", "--in", "prompt,reply,thinking,other", "--provider", "agy", "-d", "0", "-n", "0", "--json"]), 0);
    assert_eq!(fts["results"], scan["results"]);
    assert!(scan["meta"]["scan"]["agy_files"].as_u64().unwrap() > 0);

    // Tool search on agy: tool-input, tool-output, --tool filter, --same-message.
    let tool_in = json_out(f.run(&["search", "cargo test parse", "--tool", "RUN_COMMAND", "--provider", "agy", "-d", "0", "--json"]), 0);
    assert_eq!(identities(&tool_in["results"]), [("agy", c_rich().as_str())]);
    assert_eq!(tool_in["results"][0]["snippets"][0]["kind"], "tool-input");
    assert_eq!(tool_in["results"][0]["snippets"][0]["tool"], "run_command");
    assert_eq!(tool_in["results"][0]["snippets"][0]["turn"], 1);

    // Retried API error is searchable in tool-output; terminal API error (quota exceeded) is NOT searched.
    let retried = json_out(f.run(&["search", "503 overloaded", "--in", "tool-output", "--provider", "agy", "-d", "0", "--json"]), 0);
    assert_eq!(identities(&retried["results"]), [("agy", c_rich().as_str())]);
    let terminal = json_out(f.run(&["search", "quota exceeded", "--in", "all", "--provider", "agy", "-d", "0", "--json"]), 0);
    assert_eq!(terminal["meta"]["total"], 0);

    // Agy wrappers are never matched.
    let wrapper = json_out(f.run(&["search", "USER_REQUEST|ADDITIONAL_METADATA|USER_SETTINGS_CHANGE", "--in", "all", "--provider", "agy", "-d", "0", "--json"]), 0);
    assert_eq!(wrapper["meta"]["total"], 0);

    // Hit count on agy equals core `agy::conversation::hit_places` (what the detail panel steps through).
    let all_hits = json_out(f.run(&["search", "parser", "--in", "all", "--provider", "agy", "-d", "0", "--json"]), 0);
    let cli_total = all_hits["results"][0]["hits"]["total"].as_u64().unwrap() as usize;
    let matcher = Matcher::regex("parser", false);
    let conv = agy_conv::read_conversation_scoped(&f.agy_log(&c_rich()), &matcher, &|_, _, _| true).unwrap();
    let (places, _) = agy_conv::hit_places(&conv);
    assert_eq!(cli_total, places.len(), "CLI hit count must match detail panel hit_places");

    // Text-only (non-tool) hit count also equals detail panel hit_places scoped to user+assistant (no thinking).
    let text_hits = json_out(f.run(&["search", "parser", "--in", "prompt,reply,other", "--provider", "agy", "-d", "0", "--json"]), 0);
    let cli_text_total = text_hits["results"][0]["hits"]["total"].as_u64().unwrap() as usize;
    let conv_text = agy_conv::read_conversation_scoped(&f.agy_log(&c_rich()), &matcher, &|role, label, _| {
        role != MatchRole::Tool && label != "thinking"
    }).unwrap();
    assert_eq!(cli_text_total, agy_conv::hit_places(&conv_text).0.len());
}

/// A `SYSTEM_MESSAGE` agy adds in the middle of a turn (c_rich turn 1: "Reminder: keep edits
/// small.") is `other`, never `reply`, in the index (FTS) and in both scan paths (`--regex`, and
/// any search with a tool kind), each kind asked alone.
#[test]
fn a_mid_turn_system_message_is_other_not_reply_in_the_index_and_the_scan() {
    let f = Three::new("agy_conv");
    let search = |term: &str, regex: bool, kinds: &str| {
        let mut args = vec!["search", term, "--in", kinds, "--provider", "agy", "-d", "0", "-n", "0", "--json"];
        if regex {
            args.push("--regex");
        }
        json_out(f.run(&args), 0)
    };
    for (path, term, regex, extra) in [
        ("index", "keep edits small", false, ""),
        ("regex scan", "keep edits smal+", true, ""),
        ("tool-kind scan", "keep edits small", false, ",tool-input"),
    ] {
        let other = search(term, regex, &format!("other{extra}"));
        assert_eq!(identities(&other["results"]), [("agy", c_rich().as_str())], "{path}: {other}");
        let hit = &other["results"][0];
        assert_eq!(hit["hits"]["total"], 1, "{path}: {hit}");
        assert_eq!(hit["snippets"][0]["kind"], "other", "{path}: {hit}");
        assert_eq!(hit["snippets"][0]["turn"], 1, "{path}: {hit}");
        if path != "index" {
            assert!(other["meta"]["scan"]["agy_files"].as_u64().unwrap() > 0, "{path} must scan: {other}");
        }
        let reply = search(term, regex, &format!("reply{extra}"));
        assert_eq!(reply["meta"]["total"], 0, "{path}: a system message is not a reply: {reply}");
    }
}

#[test]
fn three_source_projects_merge_real_paths_and_count_agy() {
    let f = Three::new("agy_conv");
    let project = "/Users/me/Code/alpha";
    f.claude("c2000001-a999-4000-8000-000000000001", project, "hello");

    let mixed = json_out(f.run(&["projects", "-d", "0", "-n", "0", "--json"]), 0);
    let alpha: Vec<_> = mixed["results"].as_array().unwrap().iter().filter(|p| p["project_path"] == project).collect();
    assert_eq!(alpha.len(), 1);
    let counts = &alpha[0]["sessions_by_provider"];
    assert!(counts["claude"].as_u64().unwrap() > 0);
    assert!(counts["codex"].as_u64().unwrap() > 0);
    assert!(counts["agy"].as_u64().unwrap() > 0);
    assert_eq!(
        alpha[0]["sessions"].as_u64().unwrap(),
        counts["claude"].as_u64().unwrap() + counts["codex"].as_u64().unwrap() + counts["agy"].as_u64().unwrap()
    );

    let (text, _) = checked(f.run(&["projects", "-d", "0", "-n", "0"]), 0);
    assert!(text.contains(", agy "), "{text}");

    let only_agy = json_out(f.run(&["projects", "--provider", "agy", "-d", "0", "-n", "0", "--json"]), 0);
    assert!(only_agy["results"].as_array().unwrap().iter().all(|p| {
        p["sessions_by_provider"]["claude"] == 0
            && p["sessions_by_provider"]["codex"] == 0
            && p["sessions_by_provider"]["agy"].as_u64().unwrap() > 0
    }));

    // Without agy data, `sessions_by_provider` keeps Claude+Codex shape (no `agy` key).
    let no_agy_db = f.sb.tmp.path().join("no-agy-proj/index.sqlite");
    let no_agy = json_out(
        f.asm().env("ASM_AGY_DIR", NO_AGY).env("ASM_DB", &no_agy_db).args(["projects", "-d", "0", "-n", "0", "--json"]).output().unwrap(),
        0,
    );
    assert!(no_agy["results"][0]["sessions_by_provider"].get("agy").is_none());
}

#[test]
fn current_session_exclusion_handles_agy_and_all_three_env_vars_independently() {
    let f = Three::new("agy_conv");
    // Give Claude and agy a session with the SAME native ID as CODEX_THREAD!
    f.claude(CODEX_THREAD, "/Users/me/Code/alpha", "Fix the 解析器 bug");
    let conn = rusqlite::Connection::open(f.agy.summary_db()).unwrap();
    conn.execute("UPDATE conversation_summaries SET conversation_id = ?1 WHERE conversation_id = ?2", [CODEX_THREAD, &c_rich()]).unwrap();
    drop(conn);
    fs::rename(f.agy.brain_session_dir(&c_rich()), f.agy.brain_session_dir(CODEX_THREAD)).unwrap();
    // Append the same search phrase to the agy log so all three match.
    append(&f.agy_log(CODEX_THREAD), &format!("{}\n", json!({
        "step_index": 99, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
        "created_at": "2026-11-20T10:05:00Z", "content": "<USER_REQUEST>\nFix the 解析器 bug\n</USER_REQUEST>"
    })));

    for (claude, codex, agy) in [(false, false, true), (true, true, true)] {
        for include in [false, true] {
            for args in [&["search", "解析器 bug", "-d", "0", "-n", "0", "--json"][..], &["projects", "-d", "0", "-n", "0", "--json"][..]] {
                let mut cmd = f.asm();
                cmd.args(args);
                if claude { cmd.env("CLAUDE_CODE_SESSION_ID", CODEX_THREAD); }
                if codex { cmd.env("CODEX_THREAD_ID", CODEX_THREAD); }
                if agy { cmd.env("ANTIGRAVITY_CONVERSATION_ID", CODEX_THREAD); }
                if include { cmd.arg("--include-self"); }
                let v = json_out(cmd.output().unwrap(), 0);
                let expected: Vec<_> = [("claude", claude), ("codex", codex), ("agy", agy)].into_iter()
                    .filter(|(_, set)| *set && !include)
                    .map(|(p, _)| (p, CODEX_THREAD))
                    .collect();
                assert_eq!(identities(&v["meta"]["excluded_sessions"]), expected);
                assert_eq!(v["meta"]["excluded_session"], if claude && !include { json!(CODEX_THREAD) } else { Value::Null });
                if args[0] == "search" {
                    let ids = identities(&v["results"]);
                    assert_eq!(ids.contains(&("claude", CODEX_THREAD)), !claude || include);
                    assert_eq!(ids.contains(&("codex", CODEX_THREAD)), !codex || include);
                    assert_eq!(ids.contains(&("agy", CODEX_THREAD)), !agy || include);
                }
            }
        }
    }

    // Explicit `session` and `transcript` ignore ANTIGRAVITY_CONVERSATION_ID.
    let card = json_out(
        f.asm().env("ANTIGRAVITY_CONVERSATION_ID", CODEX_THREAD).args(["session", CODEX_THREAD, "--provider", "agy", "--json"]).output().unwrap(),
        0,
    );
    assert_eq!(card["session"]["provider"], "agy");
    assert_eq!(card["session"]["session_id"], CODEX_THREAD);
    let (txt, _) = checked(
        f.asm().env("ANTIGRAVITY_CONVERSATION_ID", CODEX_THREAD).args(["transcript", CODEX_THREAD, "--provider", "agy", "--outline"]).output().unwrap(),
        0,
    );
    assert!(txt.contains("Fix the parser"), "{txt}");
}

#[test]
fn three_source_id_and_prefix_ambiguity_in_session_and_transcript() {
    let f = Three::new("agy_conv");
    // Collide all three providers on CODEX_THREAD.
    f.claude(CODEX_THREAD, "/claude/project", "hello");
    let conn = rusqlite::Connection::open(f.agy.summary_db()).unwrap();
    conn.execute("UPDATE conversation_summaries SET conversation_id = ?1 WHERE conversation_id = ?2", [CODEX_THREAD, &c_rich()]).unwrap();
    drop(conn);
    fs::rename(f.agy.brain_session_dir(&c_rich()), f.agy.brain_session_dir(CODEX_THREAD)).unwrap();

    // `transcript` (before any index exists!) reports 3-way exact & prefix ambiguity, suggests --provider, and does not create -o.
    for query in [CODEX_THREAD, "019a0041"] {
        let out_file = f.sb.tmp.path().join(format!("amb-{query}.txt"));
        let (stdout, stderr) = checked(f.asm().args(["transcript", query, "-o"]).arg(&out_file).output().unwrap(), 1);
        assert!(stdout.is_empty() && !out_file.exists());
        assert!(stderr.contains("claude") && stderr.contains("codex") && stderr.contains("agy"), "{stderr}");
        assert!(stderr.contains("--provider"), "should suggest --provider: {stderr}");
    }
    assert!(!f.sb.db_path().exists(), "transcript must not create ASM index");

    // `session` reports 3-way ambiguity in both text and JSON.
    for query in [CODEX_THREAD, "019a0041"] {
        let v = json_out(f.run(&["session", query, "--json"]), 1);
        assert_eq!(v["error"]["code"], "ambiguous");
        let ids = identities(&v["error"]["candidates"]);
        assert!(ids.contains(&("claude", CODEX_THREAD)) && ids.contains(&("codex", CODEX_THREAD)) && ids.contains(&("agy", CODEX_THREAD)), "{ids:?}");
        let (_, stderr) = checked(f.run(&["session", query]), 1);
        assert!(stderr.contains("claude") && stderr.contains("codex") && stderr.contains("agy") && stderr.contains("--provider"), "{stderr}");
    }

    // Disambiguating with --provider agy succeeds.
    let card = json_out(f.run(&["session", "019a0041", "--provider", "agy", "--json"]), 0);
    assert_eq!(card["session"]["provider"], "agy");
    assert_eq!(card["session"]["session_id"], CODEX_THREAD);

    // History-only agy conversation also participates in transcript ambiguity (F1 parity).
    let hist_id = c_hist();
    f.claude(&hist_id, "/claude/hist-collision", "claude side");
    let (_, err) = checked(f.run(&["transcript", &hist_id]), 1);
    assert!(err.contains("claude") && err.contains("agy"), "{err}");
}

#[test]
fn agy_session_card_covers_resume_usage_models_tools_and_no_log_notes() {
    let f = Three::new("agy_usage");
    // u_main has priced + unpriced calls (gemini-4-neon-high, gemini-3.8-flash-low, claude-opus-5-5-high, gpt-oss-120b, null).
    let card = json_out(f.run(&["session", &u_main(), "--provider", "agy", "--json"]), 0);
    let s = &card["session"];
    assert_eq!(s["provider"], "agy");
    assert_eq!(s["session_id"], u_main());
    assert_eq!(s["kind"], "cli");
    assert_eq!(s["main_model"], "gemini-4-neon");
    let models: Vec<&str> = s["models"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(!models.contains(&""), "unknown empty model must not appear in models: {models:?}");
    assert!(models.contains(&"gemini-4-neon-high"), "{models:?}");
    assert!(s["cost_usd"].as_f64().unwrap() > 0.0);
    assert!(s["cost_coverage"]["unknown"].as_u64().unwrap() > 0);
    // u_main's last call is gemini-3.8-flash-low -> 256,000 window; main_model is gemini-4-neon (costliest).
    assert_eq!(s["context"]["window"], 256_000);
    // Non-default root -> resume is null, text explains why.
    assert_eq!(s["resume"], Value::Null);
    let (text, _) = checked(f.run(&["session", &u_main(), "--provider", "agy", "--no-scan"]), 0);
    assert!(text.contains('*'), "partial cost should carry *: {text}");
    assert!(text.contains("default data directory"), "non-default root blocker: {text}");
    assert!(!text.contains("cache write"), "agy text tokens should omit cache write: {text}");

    // --model filter matches agy by base model (with or without effort suffix).
    for model_arg in ["gemini-4-neon", "gemini-4-neon-high"] {
        let m = json_out(f.run(&["search", "files", "--model", model_arg, "--provider", "agy", "-d", "0", "--json"]), 0);
        assert!(identities(&m["results"]).contains(&("agy", u_main().as_str())), "model={model_arg}: {m}");
    }

    // u_parent's last call is gemini-4-neon-high -> 512,000 window.
    let parent_card = json_out(f.run(&["session", &aid(0x52), "--provider", "agy", "--no-scan", "--json"]), 0);
    assert_eq!(parent_card["session"]["context"]["window"], 512_000);

    // ANTIGRAVITY_APP_DATA_DIR fallback works when ASM_AGY_DIR is unset.
    let fallback_db = f.sb.tmp.path().join("fallback/index.sqlite");
    let fb = json_out(
        f.asm()
            .env_remove("ASM_AGY_DIR")
            .env("ANTIGRAVITY_APP_DATA_DIR", f.agy.root())
            .env("ASM_DB", &fallback_db)
            .args(["session", &u_main(), "--provider", "agy", "--json"])
            .output().unwrap(),
        0,
    );
    assert_eq!(fb["session"]["session_id"], u_main());

    // Default root (via fake HOME): resumable agy conversation gets `agy --resume <id>`.
    let fake_home = f.sb.tmp.path().join("fake-home");
    let default_agy = fake_home.join(".gemini/antigravity-cli");
    let _ = agy_copy("agy_conv", &default_agy);
    let def_db = f.sb.tmp.path().join("default-root/index.sqlite");
    let conv_card = json_out(
        f.asm()
            .env("HOME", &fake_home)
            .env("ASM_AGY_DIR", &default_agy)
            .env("ASM_DB", &def_db)
            .args(["session", &c_rich(), "--provider", "agy", "--json"])
            .output().unwrap(),
        0,
    );
    assert!(conv_card["session"]["resume"].as_str().unwrap().contains(&format!("agy --resume {}", c_rich())));
    assert!(conv_card["session"]["tools"]["run_command"].as_u64().unwrap() >= 2);

    // Readable agy log with 0 tool calls (c_retry) shows `{}` in JSON and `0 calls` in text.
    let retry_card = json_out(
        f.asm().env("HOME", &fake_home).env("ASM_AGY_DIR", &default_agy).env("ASM_DB", &def_db)
            .args(["session", &c_retry(), "--provider", "agy", "--no-scan", "--json"]).output().unwrap(),
        0,
    );
    assert_eq!(retry_card["session"]["tools"], json!({}));
    let (retry_text, _) = checked(
        f.asm().env("HOME", &fake_home).env("ASM_AGY_DIR", &default_agy).env("ASM_DB", &def_db)
            .args(["session", &c_retry(), "--provider", "agy", "--no-scan"]).output().unwrap(),
        0,
    );
    assert!(retry_text.lines().any(|l| l.trim_start().starts_with("tools:") && l.ends_with("0 calls")), "{retry_text}");

    // No-log, history-only, and deleted agy conversations in `agy_conv`.
    let nolog = json_out(
        f.asm().env("HOME", &fake_home).env("ASM_AGY_DIR", &default_agy).env("ASM_DB", &def_db)
            .args(["session", &c_nolog(), "--provider", "agy", "--json"]).output().unwrap(),
        0,
    );
    assert_eq!(nolog["session"]["tools"], Value::Null);
    assert_eq!(nolog["session"]["tokens"]["input"], Value::Null);
    assert_eq!(nolog["session"]["transcript"], Value::Null);
    let (nolog_text, _) = checked(
        f.asm().env("HOME", &fake_home).env("ASM_AGY_DIR", &default_agy).env("ASM_DB", &def_db)
            .args(["session", &c_nolog(), "--provider", "agy", "--no-scan"]).output().unwrap(),
        0,
    );
    assert!(nolog_text.contains("Antigravity has no transcript log"), "{nolog_text}");

    let (hist_text, _) = checked(
        f.asm().env("HOME", &fake_home).env("ASM_AGY_DIR", &default_agy).env("ASM_DB", &def_db)
            .args(["session", &c_hist(), "--provider", "agy", "--no-scan"]).output().unwrap(),
        0,
    );
    assert!(hist_text.contains("history.jsonl"), "history-only note: {hist_text}");
    assert!(hist_text.contains("Antigravity deleted") || hist_text.contains("no transcript log"), "{hist_text}");

    // Delete c_gone from summary DB + disk after it was indexed: it becomes a deleted History row from the ledger.
    let conn = rusqlite::Connection::open(default_agy.join("conversation_summaries.db")).unwrap();
    conn.execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [c_gone()]).unwrap();
    drop(conn);
    fs::remove_dir_all(default_agy.join("brain").join(c_gone())).unwrap();
    let _ = fs::remove_file(default_agy.join("conversations").join(format!("{}.db", c_gone())));
    let (gone_text, _) = checked(
        f.asm().env("HOME", &fake_home).env("ASM_AGY_DIR", &default_agy).env("ASM_DB", &def_db)
            .args(["session", &c_gone(), "--provider", "agy"]).output().unwrap(),
        0,
    );
    assert!(gone_text.contains("Antigravity deleted this conversation; its log is gone"), "{gone_text}");
    assert!(gone_text.contains("Antigravity deleted this conversation; it can no longer be resumed"), "{gone_text}");
}

#[test]
fn agy_transcript_direct_paths_snapshots_reading_options_and_gui_parity() {
    let f = Three::new("agy_conv");
    let log = f.agy_log(&c_rich());
    let log_str = log.to_str().unwrap();

    // 1. Full export by ID and by direct path matches GUI's `agy::conversation::read_transcript` byte-for-byte.
    let gui_export = agy_conv::read_transcript(&log, &c_rich()).unwrap();
    let (by_id, warn_id) = checked(f.run(&["transcript", "--provider", "agy", &c_rich()]), 0);
    let (by_path, warn_path) = checked(f.run(&["transcript", log_str]), 0);
    assert_eq!(by_id, gui_export.text);
    assert_eq!(by_path, gui_export.text);
    assert!(warn_id.contains("skipped 1 malformed"), "{warn_id}");
    assert!(warn_path.contains("skipped 1 malformed"), "{warn_path}");

    // 2. Copied/renamed agy log outside `.system_generated/logs/` is recognized by content (P2 verify suggestion ②).
    let renamed = f.sb.tmp.path().join("copied-agy.jsonl");
    fs::copy(&log, &renamed).unwrap();
    let (by_renamed, _) = checked(f.run(&["transcript", renamed.to_str().unwrap()]), 0);
    assert!(by_renamed.contains("Fix the parser") && by_renamed.contains("Fixed: the parser now handles empty input."), "{by_renamed}");

    // 3. Empty agy log under `.system_generated/logs/` is recognized as agy (not Claude).
    let empty_log = f.agy_log(&c_empty());
    let (empty_out, _) = checked(f.run(&["transcript", empty_log.to_str().unwrap(), "--provider", "agy"]), 0);
    assert!(empty_out.contains(&format!("session_id=\"{}\"", c_empty())), "{empty_out}");
    assert!(checked(f.run(&["transcript", empty_log.to_str().unwrap(), "--provider", "claude"]), 2).1.contains("agy"));

    // 4. --provider conflict with explicit path exits 2.
    assert!(checked(f.run(&["transcript", log_str, "--provider", "claude"]), 2).1.contains("agy"));
    assert!(checked(f.run(&["transcript", log_str, "--provider", "codex"]), 2).1.contains("agy"));
    let claude_path = f.claude("c3000001-a999-4000-8000-000000000001", "/Users/me/Code/alpha", "claude msg");
    assert!(checked(f.run(&["transcript", claude_path.to_str().unwrap(), "--provider", "agy"]), 2).1.contains("claude"));

    // 5. Reading options: --outline, --turns, --grep, --thinking, --tools, -o, turn out of range.
    let (outline, _) = checked(f.run(&["transcript", "--provider", "agy", &c_rich(), "--outline"]), 0);
    assert!(outline.contains("4 turns") && outline.contains("Fix the parser") && outline.contains("Ship it"), "{outline}");

    let (turn1, _) = checked(f.run(&["transcript", "--provider", "agy", &c_rich(), "--turns", "1", "--thinking", "--tools"]), 0);
    assert!(turn1.contains("turn=\"1\"") && turn1.contains("<thinking>") && turn1.contains("Need to look at the parser first"), "{turn1}");
    assert!(turn1.contains("<tool name=\"run_command\">") && turn1.contains("$ cargo test parse") && turn1.contains("exit status 101"), "{turn1}");
    assert!(!turn1.contains("Now add tests"), "{turn1}");

    // --grep on tool-output without --tools prints note; with --tools shows it.
    let (hidden, note) = checked(f.run(&["transcript", "--provider", "agy", &c_rich(), "--turns", "1", "--grep", "exit status 101"]), 0);
    assert!(hidden.contains("matched=\"0\"") && note.contains("only in tool calls"), "{hidden}\n{note}");
    let (shown, _) = checked(f.run(&["transcript", "--provider", "agy", &c_rich(), "--turns", "1", "--tools", "--grep", "exit status 101"]), 0);
    assert!(shown.contains("matched=\"1\"") && shown.contains("exit status 101"), "{shown}");

    // Pre-turn automatic content (`turn: null`, F2 parity): `Session started in /Users/me/Code/alpha` in c_rich and `You are a subagent` in c_sub.
    let (auto_rich, _) = checked(f.run(&["transcript", "--provider", "agy", &c_rich(), "--grep", "Session started in"]), 0);
    assert!(auto_rich.contains("turns=\"4\" matched=\"1\"") && auto_rich.contains("<automatic") && auto_rich.contains("Session started in"), "{auto_rich}");
    let (auto_sub, _) = checked(f.run(&["transcript", "--provider", "agy", &c_sub(), "--grep", "You are a subagent"]), 0);
    assert!(auto_sub.contains("turns=\"0\" matched=\"1\"") && auto_sub.contains("<automatic") && auto_sub.contains("You are a subagent"), "{auto_sub}");

    // Retried API error with text-only reply (c_retry): full export & --turns show `pong`.
    let (retry_out, _) = checked(f.run(&["transcript", "--provider", "agy", &c_retry()]), 0);
    assert!(retry_out.contains("<agent>\npong\n</agent>"), "{retry_out}");

    // Out-of-range turn exits 1.
    assert!(checked(f.run(&["transcript", "--provider", "agy", &c_rich(), "--turns", "99"]), 1).1.contains("beyond the last turn (4)"));

    // -o writes file and refuses overwrite.
    let out_file = f.sb.tmp.path().join("agy-export.txt");
    checked(f.run(&["transcript", "--provider", "agy", &c_rich(), "-o", out_file.to_str().unwrap()]), 0);
    assert_eq!(fs::read_to_string(&out_file).unwrap(), gui_export.text);
    assert!(checked(f.run(&["transcript", "--provider", "agy", &c_rich(), "-o", out_file.to_str().unwrap()]), 1).1.contains("must not already exist"));

    // 6. No-log and history-only agy conversations exit 1 with clear explanation.
    let (_, nolog_err) = checked(f.run(&["transcript", "--provider", "agy", &c_nolog()]), 1);
    assert!(nolog_err.contains("no transcript log"), "{nolog_err}");
    let (_, hist_err) = checked(f.run(&["transcript", "--provider", "agy", &c_hist()]), 1);
    assert!(hist_err.contains("history.jsonl"), "{hist_err}");

    // 7. Agy favorite snapshot directory, manifest, and packaged log (even after live log is removed!).
    assert!(!f.sb.db_path().exists(), "no ASM index created yet");
    let setup_db_path = f.sb.tmp.path().join("setup/index.sqlite");
    let mut setup_db = Db::open(&setup_db_path).unwrap();
    Indexer::new(f.sb.claude.clone(), None).with_agy(f.agy.clone()).scan(&mut setup_db, &mut |_| {}).unwrap();
    let row = setup_db.session(&SessionId::agy(c_rich())).unwrap().unwrap();
    drop(setup_db);
    agy_snapshot::save(&f.sb.fav_root(), &f.agy, &row).unwrap();
    let pkg = f.sb.fav_root().join("agy").join(c_rich());
    // Remove live agy brain dir so only snapshot has the log.
    fs::remove_dir_all(f.agy.brain_session_dir(&c_rich())).unwrap();
    for path in [pkg.clone(), pkg.join("manifest.json"), pkg.join("transcript_full.jsonl")] {
        let (snap_out, _) = checked(f.run(&["transcript", path.to_str().unwrap()]), 0);
        assert_eq!(snap_out, gui_export.text);
        assert!(checked(f.run(&["transcript", path.to_str().unwrap(), "--provider", "claude"]), 2).1.contains("agy"));
    }
    // Lookup by ID also finds the favorite snapshot when live log is gone!
    let (by_id_snap, _) = checked(f.run(&["transcript", "--provider", "agy", &c_rich()]), 0);
    assert_eq!(by_id_snap, gui_export.text);
    assert!(!f.sb.db_path().exists(), "transcript must never create ASM index");
    assert!(!f.sb.db_path().with_file_name("usage-ledger-agy.sqlite").exists(), "nor an agy ledger");

    // 8. Legacy plain file named `agy` in favorites root does not break Claude-only transcript lookup (F3 parity).
    let legacy_fav = f.sb.tmp.path().join("legacy-fav");
    fs::create_dir_all(&legacy_fav).unwrap();
    fs::write(legacy_fav.join("agy"), "legacy file").unwrap();
    let (legacy_out, _) = checked(
        f.asm()
            .env("ASM_CODEX_DIR", NO_CODEX)
            .env("ASM_AGY_DIR", NO_AGY)
            .env("ASM_FAVORITES_DIR", &legacy_fav)
            .args(["transcript", S1, "--outline"])
            .output().unwrap(),
        0,
    );
    assert!(legacy_out.contains(S1), "{legacy_out}");
}

/// After a favorite is saved its original goes on: an ID or a prefix reads the favorite's
/// snapshot (what the app's favorite row shows), the original's own path reads the original.
#[test]
fn a_favorite_snapshot_wins_over_its_changed_original_for_ids_and_prefixes() {
    let f = Three::new("agy_conv");
    let setup_db_path = f.sb.tmp.path().join("setup/index.sqlite");
    let mut setup_db = Db::open(&setup_db_path).unwrap();
    Indexer::new(f.sb.claude.clone(), None).with_agy(f.agy.clone()).scan(&mut setup_db, &mut |_| {}).unwrap();
    let row = setup_db.session(&SessionId::agy(c_rich())).unwrap().unwrap();
    drop(setup_db);
    agy_snapshot::save(&f.sb.fav_root(), &f.agy, &row).unwrap();
    let log = f.agy_log(&c_rich());
    let saved = agy_conv::read_transcript(&log, &c_rich()).unwrap().text;
    append(&log, concat!(
        r#"{"step_index":40,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-11-20T10:01:00Z","content":"Only the original has this turn"}"#,
        "\n",
        r#"{"step_index":41,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-20T10:01:01Z","model":"gemini-3-flash","content":"Added after the favorite."}"#,
        "\n",
    ));
    let original = agy_conv::read_transcript(&log, &c_rich()).unwrap().text;
    assert!(original.contains("Only the original has this turn") && !saved.contains("Only the original has this turn"));

    let id = c_rich();
    for query in [id.as_str(), &id[..8]] {
        for provider in [&[][..], &["--provider", "agy"][..]] {
            let (text, _) = checked(f.asm().args(["transcript", query]).args(provider).output().unwrap(), 0);
            assert_eq!(text, saved, "{query} {provider:?} must read the favorite's snapshot");
        }
        let (outline, _) = checked(f.run(&["transcript", query, "--outline"]), 0);
        assert!(outline.contains("4 turns") && !outline.contains("Only the original"), "{query}: {outline}");
    }
    let (by_path, _) = checked(f.run(&["transcript", log.to_str().unwrap()]), 0);
    assert_eq!(by_path, original);
}

/// Decision 14 keeps a conversation agy deleted as a History row from ASM's agy ledger alone.
/// `transcript` must see that identity too, also with agy's root gone: a Claude session with the
/// same ID or prefix is ambiguous as in `session`, and `--provider agy` says why it cannot be read.
#[test]
fn deleted_agy_rows_only_the_ledger_keeps_take_part_in_transcript_ids_and_prefixes() {
    let f = Three::new("agy_conv");
    let gone = c_gone();
    // A scan records c_gone in the agy ledger; then agy deletes it everywhere (history.jsonl never
    // had a follow-up prompt for it), and the next scan keeps it from the ledger alone.
    json_out(f.run(&["session", &gone, "--provider", "agy", "--json"]), 0);
    let conn = rusqlite::Connection::open(f.agy.summary_db()).unwrap();
    conn.execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [&gone]).unwrap();
    drop(conn);
    fs::remove_dir_all(f.agy.brain_session_dir(&gone)).unwrap();
    fs::remove_file(f.agy.root().join("conversations").join(format!("{gone}.db"))).unwrap();
    assert!(!fs::read_to_string(f.agy.root().join("history.jsonl")).unwrap().contains(&gone));
    let card = json_out(f.run(&["session", &gone, "--provider", "agy", "--json"]), 0);
    assert_eq!(card["session"]["kind"], "history", "{card}");
    f.claude(&gone, "/Users/me/Code/collide", "claude side of the collision");
    json_out(f.run(&["session", &gone, "--provider", "claude", "--json"]), 0);

    // `transcript` reads that ledger beside ASM_DB without an index, and creates neither.
    let fresh = f.sb.tmp.path().join("ledger-only");
    fs::create_dir_all(&fresh).unwrap();
    for suffix in ["", "-wal"] {
        let from = f.sb.db_path().with_file_name(format!("usage-ledger-agy.sqlite{suffix}"));
        if from.exists() {
            fs::copy(&from, fresh.join(format!("usage-ledger-agy.sqlite{suffix}"))).unwrap();
        }
    }
    let fresh_db = fresh.join("index.sqlite");
    let transcript = |args: &[&str]| f.asm().env("ASM_DB", &fresh_db).arg("transcript").args(args).output().unwrap();
    let prefix = &gone[..8];
    for root_gone in [false, true] {
        if root_gone {
            fs::rename(f.agy.root(), f.sb.tmp.path().join("agy-moved")).unwrap();
        }
        for query in [gone.as_str(), prefix] {
            let (_, session_err) = checked(f.run(&["session", query, "--no-scan"]), 1);
            let out_file = f.sb.tmp.path().join(format!("collide-{root_gone}-{query}.txt"));
            let (stdout, err) = checked(transcript(&[query, "-o", out_file.to_str().unwrap()]), 1);
            assert!(stdout.is_empty() && !out_file.exists(), "root_gone={root_gone} {query}");
            assert!(err.contains(&format!("  claude  {gone}  ")) && err.contains(&format!("  agy  {gone}  ")), "{err}");
            // the same candidates as `session`; transcript's Claude rows do not read the prompt
            // (`claude_transcript_candidates`, since Codex P4), so their title is left out
            let comparable = |text: &str| -> Vec<String> {
                text.lines().map(|l| match l.strip_prefix("  claude  ") {
                    Some(rest) => rest.splitn(3, "  ").take(2).collect::<Vec<_>>().join("  "),
                    None => l.to_string(),
                }).collect()
            };
            assert_eq!(comparable(&err), comparable(&session_err), "root_gone={root_gone} {query}");

            let (stdout, err) = checked(transcript(&[query, "--provider", "agy", "-o", out_file.to_str().unwrap()]), 1);
            assert!(stdout.is_empty() && !out_file.exists());
            assert!(err.contains("Antigravity deleted this conversation; its log is gone"), "root_gone={root_gone} {query}: {err}");

            let (text, _) = checked(transcript(&[query, "--provider", "claude"]), 0);
            assert!(text.contains("claude side of the collision"), "{text}");
        }
    }
    assert!(!fresh_db.exists(), "transcript must not create an ASM index");
}

#[test]
fn unrelated_manifest_does_not_turn_a_claude_file_into_an_agy_snapshot() {
    let f = Three::new("agy_conv");
    let claude = f.claude("c4000001-a999-4000-8000-000000000001", "/Users/me/Code/alpha", "Claude body text");
    let dir = f.sb.tmp.path().join("unrelated");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("manifest.json"), r#"{"name":"unrelated","version":1}"#).unwrap();
    let path = dir.join("transcript_full.jsonl");
    fs::copy(claude, &path).unwrap();
    let (text, err) = checked(f.run(&["transcript", path.to_str().unwrap(), "--provider", "claude"]), 0);
    assert!(err.is_empty());
    assert!(text.contains("Claude body text"), "{text}");
}

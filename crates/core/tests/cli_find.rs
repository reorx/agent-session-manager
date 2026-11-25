//! The agent CLI reads both providers, including through its index-free transcript entry point.
mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use agent_session_core::codex::{CodexDir, snapshot};
use agent_session_core::index::{Db, Indexer};
use agent_session_core::model::SessionId;
use common::*;
use serde_json::{Value, json};

const THREAD: &str = "019a0041-c0de-7000-8000-000000000041";
const FORK: &str = "019a0042-c0de-7000-8000-000000000042";

struct Fixture {
    sb: Sandbox,
    codex: CodexDir,
}

impl Fixture {
    fn new() -> Self {
        let sb = sandbox();
        let codex = codex_copy("codex_history", &sb.tmp.path().join("codex"));
        Self { sb, codex }
    }

    fn asm(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_asm"));
        cmd.env("ASM_CLAUDE_DIR", self.sb.root())
            .env("ASM_CODEX_DIR", self.codex.root())
            .env("ASM_DB", self.sb.db_path())
            .env("ASM_FAVORITES_DIR", self.sb.fav_root())
            .env_remove("CODEX_SQLITE_HOME")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CODEX_THREAD_ID");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.asm().args(args).output().unwrap()
    }

    fn claude(&self, id: &str, project: &str) -> PathBuf {
        let path = self.sb.transcript(ALPHA, id);
        let prompt = json!({
            "type": "user", "uuid": "cli-find-test", "cwd": project, "sessionId": id,
            "timestamp": "2026-10-11T00:00:00Z", "message": {"role": "user", "content": "Fix the 解析器 bug"}
        });
        fs::write(&path, format!("{prompt}\n")).unwrap();
        path
    }

    fn rollout(&self) -> PathBuf {
        self.codex.root().join("sessions/2026/10/01").join(format!("rollout-2026-10-01T09-00-00-{THREAD}.jsonl"))
    }
}

fn checked(out: Output, code: i32) -> (String, String) {
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(code), "stdout={stdout}\nstderr={stderr}");
    (stdout, stderr)
}

fn result(out: Output, code: i32) -> Value {
    serde_json::from_str(&checked(out, code).0).unwrap()
}

fn identities(value: &Value) -> Vec<(&str, &str)> {
    value.as_array().unwrap().iter().map(|s| {
        (s["provider"].as_str().unwrap(), s["session_id"].as_str().unwrap())
    }).collect()
}

#[test]
fn claude_only_json_keeps_session_id_first() {
    let f = Fixture::new();
    f.claude(THREAD, "/claude/project");
    let session = ["session", THREAD, "--json"];
    let search = ["search", "解析器 bug", "-d", "0", "--json"];
    for args in [session.as_slice(), search.as_slice()] {
        let stdout = checked(f.asm().env("ASM_CODEX_DIR", NO_CODEX).args(args).output().unwrap(), 0).0;
        let (_, card) = stdout.split_once(if args[0] == "session" { "\"session\": {" } else { "\"results\": [\n    {" }).unwrap();
        assert!(card.trim_start().starts_with("\"session_id\":"));
    }
}

#[test]
fn mixed_search_uses_native_ids_and_filters_before_tally_and_limit() {
    let f = Fixture::new();
    f.claude(THREAD, "/Users/me/Code/alpha");
    let mixed = result(f.run(&["search", "解析器 bug", "--days", "0", "-n", "0", "--json"]), 0);
    let ids = identities(&mixed["results"]);
    assert!(ids.contains(&("claude", THREAD)) && ids.contains(&("codex", THREAD)));
    assert_eq!(mixed["meta"]["provider"], Value::Null);
    let codex = result(f.run(&["search", "解析器 bug", "--provider", "codex", "--days", "0", "--json", "-n", "1"]), 0);
    assert_eq!(codex["meta"]["total"].as_u64().unwrap() as usize, ids.iter().filter(|(p, _)| *p == "codex").count());
    assert_eq!(codex["results"][0]["provider"], "codex");
    assert_eq!(codex["results"].as_array().unwrap().len(), 1);
    let claude = result(f.run(&["search", "解析器 bug", "--provider", "claude", "--days", "0", "--json"]), 0);
    assert_eq!(identities(&claude["results"]), [("claude", THREAD)]);

    let tools = result(f.run(&["search", "src/parser.rs", "fn parse", "--same-message", "--regex", "--tool",
        "COMMANDEXECUTION", "--provider", "codex", "--days", "0", "--json", "-n", "0"]), 0);
    let hit = tools["results"].as_array().unwrap().iter().find(|s| s["session_id"] == THREAD).unwrap();
    assert_eq!(hit["snippets"][0]["kind"], "tool-output");
    assert_eq!(hit["snippets"][0]["turn"], 1);
    let text = result(f.run(&["search", "解析. bug", "--regex", "--provider", "codex", "--days", "0", "--json", "-n", "0"]), 0);
    assert!(identities(&text["results"]).contains(&("codex", THREAD)));
    assert_eq!(text["results"], codex_results(&mixed["results"]));
    assert!(tools["meta"]["scan"]["codex_threads"].as_u64().unwrap() > 0);

    let split = ["search", "Looking at parser.rs", "src/parser.rs:10", "--in", "thinking,tool-output",
        "--provider", "codex", "-d", "0", "-n", "0", "--json"];
    assert!(identities(&result(f.run(&split), 0)["results"]).contains(&("codex", THREAD)));
    assert_eq!(result(f.asm().args(split).arg("--same-message").output().unwrap(), 0)["meta"]["total"], 0);
}

fn codex_results(rows: &Value) -> Value {
    json!(rows.as_array().unwrap().iter().filter(|s| s["provider"] == "codex").collect::<Vec<_>>())
}

#[test]
fn codex_scan_reads_history_tail_and_matches_the_refreshed_index() {
    let f = Fixture::new();
    checked(f.run(&["index"]), 0);
    let history = rusqlite::Connection::open(f.codex.root().join("thread_history_1.sqlite")).unwrap();
    history.execute(
        "INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status) VALUES (?1, 't9', 55, 'completed')",
        [THREAD],
    ).unwrap();
    for (ordinal, id, kind, payload) in [
        (56, "u9", "userMessage", json!({"type":"userMessage", "content":[{"type":"text", "text":"tailonly prompt"}]})),
        (57, "a9", "agentMessage", json!({"type":"agentMessage", "text":"tailonly reply"})),
    ] {
        history.execute(
            "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
             VALUES (?1, 't9', ?2, ?3, 1790000055000, ?4, ?5, ?3)",
            rusqlite::params![THREAD, id, ordinal, payload.to_string(), kind],
        ).unwrap();
    }
    history.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = 58 WHERE thread_id = ?1", [THREAD]).unwrap();
    let base = ["search", "tailonly", "--provider", "codex", "-d", "0", "--json"];
    let scan = result(f.asm().args(base).args(["--regex", "--no-scan"]).output().unwrap(), 0);
    assert_eq!(scan["results"][0]["turns"], 9);
    assert_eq!(scan["results"][0]["snippets"][0]["turn"], 9);
    assert_eq!(scan["results"][0]["hits"]["total"], 2);
    assert_eq!(scan["results"], result(f.run(&base), 0)["results"]);
    assert!(checked(f.run(&["transcript", THREAD, "--turns", "9"]), 0).0.contains("tailonly reply"));
}

#[test]
fn mixed_projects_merge_paths_and_count_only_selected_sources() {
    let f = Fixture::new();
    let project = "/Users/me/Code/alpha";
    f.claude(THREAD, project);
    let mixed = result(f.run(&["projects", "--json", "-n", "0"]), 0);
    let alpha: Vec<_> = mixed["results"].as_array().unwrap().iter().filter(|p| p["project_path"] == project).collect();
    assert_eq!(alpha.len(), 1);
    let count = &alpha[0]["sessions_by_provider"];
    assert!(count["claude"].as_u64().unwrap() > 0 && count["codex"].as_u64().unwrap() > 0);
    assert_eq!(alpha[0]["project_key"], project);
    let only = result(f.run(&["projects", "--provider", "codex", "--json", "-n", "1"]), 0);
    assert_eq!(only["results"][0]["sessions_by_provider"]["claude"], 0);
    assert!(only["results"][0]["sessions_by_provider"]["codex"].as_u64().unwrap() > 0);
}

#[test]
fn current_ids_are_excluded_independently_and_include_self_restores_them() {
    let f = Fixture::new();
    f.claude(THREAD, "/Users/me/Code/alpha");
    for (claude, codex) in [(true, false), (false, true), (true, true)] {
        for include in [false, true] {
            for args in [&["search", "解析器 bug", "-d", "0", "-n", "0", "--json"][..], &["projects", "--json", "-n", "0"][..]] {
                let mut cmd = f.asm();
                cmd.args(args);
                if claude { cmd.env("CLAUDE_CODE_SESSION_ID", THREAD); }
                if codex { cmd.env("CODEX_THREAD_ID", THREAD); }
                if include { cmd.arg("--include-self"); }
                let v = result(cmd.output().unwrap(), 0);
                let expected: Vec<_> = [("claude", claude), ("codex", codex)].into_iter()
                    .filter(|(_, set)| *set && !include).map(|(p, _)| (p, THREAD)).collect();
                assert_eq!(identities(&v["meta"]["excluded_sessions"]), expected);
                assert_eq!(v["meta"]["excluded_session"], if claude && !include { json!(THREAD) } else { Value::Null });
                if args[0] == "search" {
                    let ids = identities(&v["results"]);
                    assert_eq!(ids.contains(&("claude", THREAD)), !claude || include);
                    assert_eq!(ids.contains(&("codex", THREAD)), !codex || include);
                }
            }
        }
    }
}

#[test]
fn session_resolves_exact_ids_and_reports_cross_source_prefix_and_id_ambiguity() {
    let f = Fixture::new();
    f.claude(THREAD, "/claude/project");
    for id in [THREAD, "019a004"] {
        let v = result(f.run(&["session", id, "--json"]), 1);
        assert_eq!(v["error"]["code"], "ambiguous");
        let candidates = &v["error"]["candidates"];
        assert!(identities(candidates).contains(&("claude", THREAD)));
        assert!(identities(candidates).contains(&("codex", THREAD)));
        assert!(candidates.as_array().unwrap().iter().any(|c| c["project_path"] == "/claude/project"));
    }
    let mut cmd = f.asm();
    let card = result(cmd.env("CODEX_THREAD_ID", THREAD).args(["session", THREAD, "--provider", "codex", "--json"]).output().unwrap(), 0);
    assert_eq!(card["session"]["session_id"], THREAD);
    assert_eq!(card["session"]["provider"], "codex");
    assert_eq!(card["session"]["turns"], 8);
    assert_eq!(card["session"]["tokens"]["input"], Value::Null);
    assert_eq!(result(f.run(&["session", "absent", "--provider", "codex", "--json"]), 1)["error"]["code"], "not_found");
    assert!(checked(f.run(&["session", THREAD, "--provider", "other", "--json"]), 2).0.is_empty());
    let (root, _) = checked(f.asm().args(["--codex-dir", NO_CODEX, "--db"])
        .arg(f.sb.tmp.path().join("other/index.sqlite")).args(["search", "解析器 bug", "--json"])
        .output().unwrap(), 0);
    assert!(serde_json::from_str::<Value>(&root).unwrap()["results"][0].get("provider").is_none());
}

#[test]
fn transcript_reads_both_direct_paths_and_codex_turns_without_an_asm_index() {
    let f = Fixture::new();
    let path = f.claude(THREAD, "/claude/project");
    let rollout = f.rollout();
    let r = rollout.to_str().unwrap();
    let args = ["transcript", "--provider", "codex", THREAD, "--turns", "1", "--thinking", "--tools"];
    let (turn, _) = checked(f.run(&args), 0);
    for needle in ["turn=\"1\"", "Looking at parser.rs", "<tool name=\"commandExecution\">", "src/parser.rs:10:fn parse()"] {
        assert!(turn.contains(needle), "{needle}: {turn}");
    }
    assert!(!turn.contains("run the tests"));
    let outline = checked(f.run(&["transcript", r, "--outline", "--turns", "2"]), 0).0;
    assert!(outline.contains("8 turns") && outline.contains("run the tests") && !outline.contains("Fix the 解析器 bug"));
    let grep = checked(f.run(&["transcript", r, "--grep", "Looking at parser.rs"]), 0).0;
    assert!(grep.contains("matched=\"1\"") && grep.contains("<thinking>") && !grep.contains("run the tests"));
    let (grep, warn) = checked(f.run(&["transcript", r, "--turns", "1", "--grep", "src/parser.rs:10"]), 0);
    assert!(grep.contains("matched=\"0\"") && warn.contains("only in tool calls"));
    let (grep, _) = checked(f.run(&["transcript", r, "--tools", "--grep", "src/parser.rs:10", "--context", "1"]), 0);
    assert!(grep.contains("matched=\"1\"") && grep.contains("context=\"1\"") && grep.contains("src/parser.rs:10"));
    assert!(checked(f.run(&["transcript", r, "--turns", "99"]), 1).1.contains("beyond the last turn (8)"));
    assert!(checked(f.run(&["transcript", r, "--provider", "claude"]), 2).1.contains("codex"));
    assert!(checked(f.run(&["transcript", path.to_str().unwrap(), "--provider", "codex"]), 2).1.contains("claude"));
    assert!(checked(f.run(&["transcript", path.to_str().unwrap()]), 0).0.contains("Fix the 解析器 bug"));
    assert!(checked(f.run(&["transcript", FORK, "--outline"]), 0).0.contains("Fix the 解析器 bug"));
    let error = checked(f.run(&["transcript", THREAD]), 1).1;
    assert!(error.contains("claude") && error.contains("codex") && error.contains("/claude/project"));
    let compressed = f.sb.tmp.path().join("renamed-record");
    fs::write(&compressed, zstd::encode_all(fs::File::open(&rollout).unwrap(), 0).unwrap()).unwrap();
    assert_eq!(checked(f.run(&["transcript", compressed.to_str().unwrap(), "--outline", "--turns", "2"]), 0).0, outline);
    let output = f.sb.tmp.path().join("handoff.txt");
    let mut cmd = args.to_vec();
    cmd.extend(["-o", output.to_str().unwrap()]);
    assert!(checked(f.run(&cmd), 0).0.is_empty());
    assert!(checked(f.run(&cmd), 1).1.contains("must not already exist"));
    assert_eq!(fs::read_to_string(output).unwrap(), turn);
    assert!(!f.sb.db_path().exists());
}

#[test]
fn transcript_finds_snapshots_and_explains_unavailable_codex_history() {
    let f = Fixture::new();
    let rollout = f.rollout();
    let r = rollout.to_str().unwrap();
    let history = f.codex.root().join("thread_history_1.sqlite");
    let mut db = Db::open(&f.sb.tmp.path().join("setup/index.sqlite")).unwrap();
    Indexer::new(f.sb.claude.clone(), None).with_codex(f.codex.clone()).scan(&mut db, &mut |_| {}).unwrap();
    let row = db.session(&SessionId::codex(THREAD)).unwrap().unwrap();
    snapshot::save(&f.sb.fav_root(), &f.codex, &row, &[]).unwrap();
    let package = f.sb.fav_root().join("codex").join(THREAD);
    for input in [package.clone(), package.join("manifest.json"), package.join("conversation.json"), package.join("rollout.jsonl")] {
        let text = checked(f.run(&["transcript", input.to_str().unwrap(), "--turns", "1"]), 0).0;
        assert!(text.contains("Fix the 解析器 bug"));
    }
    let saved = f.sb.tmp.path().join("saved-package");
    fs::rename(&package, &saved).unwrap();
    fs::rename(&history, f.codex.root().join("history-hidden")).unwrap();
    assert!(checked(f.run(&["transcript", saved.to_str().unwrap(), "--turns", "1"]), 0).0.contains("Fix the 解析器 bug"));
    let (_, err) = checked(f.run(&["transcript", r]), 1);
    assert!(err.contains("history database"), "{err}");
    fs::write(&history, "not a SQLite database").unwrap();
    let (_, err) = checked(f.run(&["transcript", THREAD, "--provider", "codex"]), 1);
    assert!(err.contains("database"), "{err}");
    fs::rename(&saved, &package).unwrap();
    assert!(checked(f.run(&["transcript", THREAD, "--provider", "codex"]), 0).0.contains("Fix the 解析器 bug"));
    assert!(!f.sb.db_path().exists());
}

#[test]
fn an_unrelated_manifest_does_not_turn_a_claude_file_into_a_codex_snapshot() {
    let f = Fixture::new();
    let claude = f.claude(THREAD, "/claude/project");
    let dir = f.sb.tmp.path();
    fs::write(dir.join("manifest.json"), r#"{"name":"unrelated","version":1}"#).unwrap();
    let path = dir.join("rollout.jsonl");
    fs::copy(claude, &path).unwrap();
    let (text, err) = checked(f.run(&["transcript", path.to_str().unwrap(), "--provider", "claude"]), 0);
    assert!(err.is_empty());
    assert!(text.contains("Fix the 解析器 bug"));
}

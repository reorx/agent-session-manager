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
            .env("ASM_AGY_DIR", NO_AGY)
            .env("ASM_DB", self.sb.db_path())
            .env("ASM_FAVORITES_DIR", self.sb.fav_root())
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
        // Without agy data the text keeps the 92e8312 wording: candidates only, no `--provider` line.
        let (out, err) = checked(f.run(&["session", id]), 1);
        assert!(out.is_empty() && err.contains(&format!("codex  {THREAD}")) && !err.contains("--provider"), "{err}");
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
fn transcript_counts_history_only_claude_in_exact_and_prefix_ambiguities() {
    let project = "/claude/history-only";
    for (id, claude_id) in [(THREAD, THREAD), ("019a0041-", "019a0041-c0de-7000-8000-000000000099")] {
        let f = Fixture::new();
        let row = json!({"sessionId": claude_id, "project": project, "display": "remember this", "timestamp": 1790000000000_i64});
        let path = f.sb.claude.history_file();
        let before = fs::read_to_string(&path).unwrap();
        fs::write(path, format!("{before}\n{row}\n")).unwrap();
        let target = f.sb.tmp.path().join("new.txt");
        let (out, err) = checked(f.asm().args(["transcript", id, "-o"]).arg(&target).output().unwrap(), 1);
        assert!(out.is_empty() && !target.exists());
        assert!(err.contains(&format!("claude  {claude_id}  {project}")), "{err}");
        assert!(err.contains(&format!("codex  {THREAD}")), "{err}");
        assert!(!err.contains("--provider"), "no agy data: no source hint, as in 92e8312: {err}");
        let (out, err) = checked(f.run(&["transcript", id, "--provider", "claude"]), 1);
        assert!(out.is_empty() && err.contains("history-only") && err.contains("cannot be exported"), "{err}");
        assert!(checked(f.run(&["transcript", id, "--provider", "codex", "--turns", "1"]), 0).0.contains("Fix the 解析器 bug"));
        assert!(!f.sb.db_path().exists());
        let card = result(f.run(&["session", id, "--json"]), 1);
        assert_eq!(card["error"]["code"], "ambiguous");
        let mut ids = identities(&card["error"]["candidates"]);
        ids.sort_unstable();
        assert_eq!(ids, [("claude", claude_id), ("codex", THREAD)]);
    }
}

#[test]
fn codex_transcript_grep_reads_hits_before_any_numbered_turn() {
    for all_automatic in [true, false] {
        let f = Fixture::new();
        let history = rusqlite::Connection::open(f.codex.root().join("thread_history_1.sqlite")).unwrap();
        let keep = if all_automatic { "" } else { " AND item_id = 'u1'" };
        history.execute(&format!("DELETE FROM thread_items WHERE thread_id = ?1 AND item_type = 'userMessage'{keep}"), [THREAD]).unwrap();
        drop(history);
        for (term, kind, role) in [("Fixed the 解析器 bug", "reply", "reply"), ("src/parser.rs:10", "tool-output", "tool_output")] {
            let v = result(f.run(&["search", term, "--in", kind, "--provider", "codex", "-d", "0", "--json"]), 0);
            let hit = v["results"].as_array().unwrap().iter().find(|s| s["session_id"] == THREAD).unwrap();
            assert!(hit["hits"][role].as_u64().unwrap() > 0);
            assert_eq!(hit["snippets"][0]["turn"], Value::Null);
            let turns = if all_automatic { 0 } else { 7 };
            assert_eq!(hit["turns"], turns);
            let mut args = vec!["transcript", THREAD, "--provider", "codex", "--grep", term];
            if kind == "tool-output" {
                let (hidden, note) = checked(f.run(&args), 0);
                assert!(hidden.contains("matched=\"0\"") && note.contains("only in tool calls"), "{hidden}\n{note}");
                args.push("--tools");
            }
            let (body, _) = checked(f.run(&args), 0);
            assert!(body.contains(&format!("turns=\"{turns}\" matched=\"1\"")), "{body}");
            assert!(body.contains("<automatic") && body.contains("</automatic>") && body.contains(term), "{body}");
            assert!(!body.contains("<user"), "{body}");
            args.push("--outline");
            assert!(checked(f.run(&args), 0).0.lines().any(|line| line.trim_start().starts_with("auto ")));
        }
        if !all_automatic {
            let (body, _) = checked(f.run(&["transcript", THREAD, "--provider", "codex", "--turns", "1"]), 0);
            assert!(body.contains("turn=\"1\"") && body.contains("run the tests") && !body.contains("<automatic"), "{body}");
        }
        let (outline, _) = checked(f.run(&["transcript", THREAD, "--provider", "codex", "--outline"]), 0);
        assert_eq!(outline.lines().skip(1).count(), if all_automatic { 0 } else { 7 });
    }
}

fn append_usage(f: &Fixture, id: &str, usage: Value) {
    use std::io::Write;
    let record = json!({"type":"token_usage_record", "payload":{"thread_id":THREAD, "response_id":id, "usage":usage}});
    writeln!(fs::OpenOptions::new().append(true).open(f.rollout()).unwrap(), "{record}").unwrap();
}

#[test]
fn codex_session_tokens_preserve_unknown_zero_and_incomplete_sums() {
    for output in [Value::Null, json!(0)] {
        let f = Fixture::new();
        let mut usage = json!({"input_tokens":100, "cached_input_tokens":25, "cache_write_input_tokens":0});
        if !output.is_null() {
            usage["output_tokens"] = output.clone();
        }
        append_usage(&f, "first", usage);
        let args = ["session", THREAD, "--provider", "codex"];
        let read = || result(f.asm().args(args).arg("--json").output().unwrap(), 0);
        let assert_tokens = |tokens: &Value, output: &Value| {
            assert_eq!(tokens, &json!({"input":75, "output":output, "cache_read":25, "cache_write":0, "hit_rate":0.25}));
        };
        let card = read();
        assert_eq!(card["session"]["tokens"]["output"], output);
        assert_tokens(&card["session"]["tokens"], &output);
        let (text, _) = checked(f.run(&args), 0);
        let expected = if output.is_null() { "out —" } else { "out 0" };
        assert!(text.lines().any(|line| line.trim_start().starts_with("tokens:") && line.contains(expected)), "{text}");

        append_usage(&f, "partial", json!({"output_tokens":4}));
        assert_eq!(read()["session"]["tokens"], json!({
            "input":null, "output": if output.is_null() { Value::Null } else { json!(4) },
            "cache_read":null, "cache_write":null, "hit_rate":null
        }));
    }
    let f = Fixture::new();
    append_usage(&f, "unsplit", json!({"input_tokens":100, "cached_input_tokens":25, "output_tokens":0}));
    let card = result(f.run(&["session", THREAD, "--provider", "codex", "--json"]), 0);
    assert_eq!(card["session"]["tokens"], json!({"input":100, "output":0, "cache_read":null, "cache_write":null, "hit_rate":null}));
    let text = checked(f.run(&["session", THREAD, "--provider", "codex", "--no-scan"]), 0).0;
    assert!(text.contains("input total 100 · out 0 · cache split —"), "{text}");
}

#[test]
fn codex_session_uses_null_for_an_unknown_update_date() {
    let f = Fixture::new();
    let id = "unknown-history-date";
    fs::write(f.codex.history_file(), format!("{}\n", json!({"session_id":id, "text":"history prompt"}))).unwrap();
    let card = result(f.run(&["session", id, "--provider", "codex", "--json"]), 0);
    assert_eq!(card["session"]["updated_at"], Value::Null);
    let (text, _) = checked(f.run(&["session", id, "--provider", "codex", "--no-scan"]), 0);
    assert!(text.lines().any(|line| line.trim_start().starts_with("updated:") && line.ends_with('—')), "{text}");
}

#[test]
fn codex_session_counts_tools_from_history_and_saved_history() {
    let f = Fixture::new();
    let id = SessionId::codex(THREAD);
    let args = ["session", THREAD, "--provider", "codex"];
    let read = |args: &[&str]| result(f.asm().args(args).arg("--json").output().unwrap(), 0);
    let tools = read(&args)["session"]["tools"].clone();
    assert_eq!(tools["commandExecution"], 7);
    assert_eq!(tools["search_issues"], 1);
    assert_eq!(tools["fileChange"], 2);
    let text = checked(f.run(&args), 0).0;
    assert!(text.lines().any(|line| line.trim_start().starts_with("tools:") && line.contains("commandExecution 7")));
    let fork = ["session", FORK, "--provider", "codex", "--no-scan"];
    assert_eq!(read(&fork)["session"]["tools"], json!({}));
    assert!(checked(f.run(&fork), 0).0.lines().any(|line| line.trim_start().starts_with("tools:") && line.ends_with("0 calls")));
    let db = Db::open_read_only(&f.sb.db_path()).unwrap();
    let row = db.session(&id).unwrap().unwrap();
    drop(db);
    snapshot::save(&f.sb.fav_root(), &f.codex, &row, &[]).unwrap();
    fs::rename(f.codex.root().join("thread_history_1.sqlite"), f.codex.root().join("hidden-history")).unwrap();
    assert_eq!(read(&["session", THREAD, "--provider", "codex", "--no-scan"])["session"]["tools"], Value::Null);
    assert!(checked(f.run(&fork), 0).0.lines().any(|line| line.trim_start().starts_with("tools:") && line.ends_with('—')));
    assert_eq!(read(&args)["session"]["tools"], tools);
}

#[test]
fn codex_session_lists_state_and_counted_response_models() {
    use std::io::Write;
    let f = Fixture::new();
    for (model, input) in [("gpt-6.1-sol", 10), ("gpt-6-astra", 10000)] {
        let context = json!({"type":"turn_context", "payload":{"model":model}});
        writeln!(fs::OpenOptions::new().append(true).open(f.rollout()).unwrap(), "{context}").unwrap();
        append_usage(&f, model, json!({"input_tokens":input, "output_tokens":10, "cached_input_tokens":0,
            "cache_write_input_tokens":0, "reasoning_output_tokens":0}));
    }
    let args = ["session", THREAD, "--provider", "codex"];
    let card = result(f.asm().args(args).arg("--json").output().unwrap(), 0);
    assert_eq!(card["session"]["main_model"], "gpt-6-astra");
    assert_eq!(card["session"]["models"], json!(["gpt-5.5", "gpt-6-astra", "gpt-6.1-sol"]));
    let text = checked(f.run(&args), 0).0;
    assert!(text.lines().any(|line| line.trim_start().starts_with("models:") && line.contains("gpt-6-astra (main), gpt-5.5, gpt-6.1-sol")));
    let search = result(f.run(&["search", "解析器 bug", "--model", "gpt-6-astra", "--provider", "codex", "-d", "0", "--json"]), 0);
    assert!(identities(&search["results"]).contains(&("codex", THREAD)));
}

#[test]
fn transcript_ignores_a_legacy_codex_file_in_claude_favorites_root() {
    let f = Fixture::new();
    fs::create_dir_all(f.sb.fav_root()).unwrap();
    fs::write(f.sb.fav_root().join("codex"), "legacy file").unwrap();
    let args = ["transcript", S1, "--outline"];
    let run = |source: &[&str]| checked(f.asm().env("ASM_CODEX_DIR", NO_CODEX).args(args).args(source).output().unwrap(), 0);
    assert_eq!(run(&[]), run(&["--provider", "claude"]));
    assert!(!f.sb.db_path().exists());
}

#[test]
fn transcript_uses_source_aware_lookup_errors_in_mixed_homes() {
    let f = Fixture::new();
    let second = "1111-other";
    f.claude(second, "/claude/other");
    let (_, err) = checked(f.run(&["transcript", "1111"]), 1);
    assert!(err.contains(&format!("claude  {S1}")) && err.contains(&format!("claude  {second}")), "{err}");
    let (_, err) = checked(f.run(&["transcript", "absent"]), 1);
    assert!(err.contains("no session matches 'absent'"), "{err}");
    assert!(!f.sb.db_path().exists());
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

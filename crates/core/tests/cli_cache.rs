//! Cache command contracts: independent billing/cache facts, lifetime detail and call ranges.
use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;

struct Data { tmp: TempDir }
impl Data {
    fn new() -> Self {
        let d = Self { tmp: tempfile::tempdir().unwrap() };
        std::fs::create_dir_all(d.tmp.path().join("claude/projects/-Users-me-Code-homehub")).unwrap();
        let now = chrono::Utc::now();
        let old = now - chrono::Duration::days(90);
        for id in ["aaa-one", "aaa-two"] {
            let records = [
                json!({"type":"user","uuid":"u","message":{"role":"user","content":"hello"},"timestamp":old.to_rfc3339(),"cwd":"/Users/me/Code/homehub"}),
                call("a", "u", old, "claude-sonnet-4-5", 30000, 0),
                call("b", "a", now, "claude-sonnet-4-5", 30000, 0),
                call("c", "b", now, "mystery", 30000, 0),
            ];
            d.write(id, &records);
        }
        let sub = d.tmp.path().join("claude/projects/-Users-me-Code-homehub/aaa-one/subagents");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("agent-x.jsonl"), format!("{}\n", call("sub", "u", now, "claude-haiku-4-5", 0, 10000))).unwrap();
        d.write("zero", &[call("z", "missing", now, "mystery", 0, 0)]);
        d
    }
    fn write(&self, id: &str, records: &[Value]) {
        let text = records.iter().map(|r| format!("{r}\n")).collect::<String>();
        std::fs::write(self.tmp.path().join(format!("claude/projects/-Users-me-Code-homehub/{id}.jsonl")), text).unwrap();
    }
    fn cmd(&self) -> Command {
        let mut c = Command::cargo_bin("asm").unwrap();
        c.env("ASM_CLAUDE_DIR", self.tmp.path().join("claude"))
            .env("ASM_CODEX_DIR", self.tmp.path().join("no-codex"))
            .env("ASM_AGY_DIR", self.tmp.path().join("no-agy"))
            .env("ASM_DB", self.tmp.path().join("index.sqlite"))
            .env("ASM_STATE", self.tmp.path().join("state.json"))
            .env("ASM_FAVORITES_DIR", self.tmp.path().join("favorites"))
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_APP_DATA_DIR")
            .env("TZ", "UTC");
        c
    }
    fn json(&self, args: &[&str]) -> Value {
        let o = self.cmd().args(args).arg("--json").output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice(&o.stdout).unwrap()
    }
}
fn call(id: &str, parent: &str, time: chrono::DateTime<chrono::Utc>, model: &str, write: u64, read: u64) -> Value {
    json!({"type":"assistant","uuid":id,"parentUuid":parent,"timestamp":time.to_rfc3339(),
        "message":{"id":id,"role":"assistant","model":model,"content":[{"type":"text","text":"ok"}],
        "usage":{"input_tokens":0,"output_tokens":1,"cache_creation_input_tokens":write,"cache_read_input_tokens":read}}})
}

#[test]
fn overview_defaults_to_call_time_last_week_and_subagents_only_add_tokens() {
    let d = Data::new();
    let v = d.json(&["cache"]);
    assert_eq!(v["meta"]["range"]["label"], "last 7 days (default)");
    assert_eq!(v["totals"]["calls"], 6);
    assert_eq!(v["totals"]["main_thread_calls"], 5);
    assert_eq!(v["totals"]["input_tokens"], 130000);
    assert_eq!(v["totals"]["rebuilds"], 4);
    assert!(v["totals"]["cost_usd"].is_null());
    assert_eq!(v["totals"]["unpriced_rebuilds"], 2);
    assert_eq!(v["meta"]["total"], 3);
    let all = d.json(&["cache", "--days", "0", "--limit", "1", "--by", "model"]);
    assert_eq!(all["totals"]["calls"], 8);
    assert_eq!(all["totals"]["input_tokens"], 190000);
    assert_eq!(all["results"].as_array().unwrap().len(), 1);
    assert_eq!(all["meta"]["total"], 3);
    assert_eq!(all["meta"]["truncated"], true);
    assert_eq!(all["groups"].as_array().unwrap().len(), 3);
}

#[test]
fn models_filter_calls_not_primary_models_and_groups_do_not_multiply_facts() {
    let d = Data::new();
    let v = d.json(&["cache", "--model", "haiku-4-5", "--by", "model"]);
    assert_eq!(v["totals"]["input_tokens"], 10000);
    assert_eq!(v["totals"]["main_thread_calls"], 0);
    assert_eq!(v["totals"]["rebuilds"], 0);
    assert_eq!(v["totals"]["cost_usd"], 0.0);
    assert_eq!(v["groups"][0]["key"], "claude-haiku-4-5");
    assert_eq!(v["groups"][0]["stats"], v["totals"]);
    for by in ["day", "project"] {
        let v = d.json(&["cache", "--by", by, "--project", "homehub"]);
        assert_eq!(v["groups"].as_array().unwrap().len(), 1);
        assert_eq!(v["groups"][0]["stats"], v["totals"]);
    }
    let empty = d.json(&["cache", "--project", "no-such-project"]);
    assert_eq!(empty["meta"]["total"], 0);
    assert!(empty["totals"]["hit_rate"].is_null());
}

#[test]
fn lifetime_detail_matches_session_hit_and_keeps_nullable_turns_and_calls() {
    let d = Data::new();
    let v = d.json(&["cache", "aaa-one", "--calls"]);
    let s = d.json(&["session", "aaa-one"]);
    assert_eq!(v["totals"]["hit_rate"], s["session"]["tokens"]["hit_rate"]);
    assert_eq!(v["calls"].as_array().unwrap().len(), 3);
    assert_eq!(v["rebuilds"].as_array().unwrap().len(), 2);
    assert_eq!(v["calls"][1]["turn"], 1);
    assert_eq!(v["calls"][1]["rebuild"], true);
    assert_eq!(v["rebuilds"][1]["cause"]["kind"], "model_switch");
    let z = d.json(&["cache", "zero", "--calls"]);
    assert!(z["calls"][0]["turn"].is_null());
    assert!(z["totals"]["hit_rate"].is_null());
    assert!(d.json(&["cache", "aaa-one"])["calls"].as_array().unwrap().is_empty());
}

#[test]
fn lookup_errors_invalid_combinations_and_empty_ranges_have_exact_statuses() {
    let d = Data::new();
    for (id, code) in [("aaa", "ambiguous"), ("missing", "not_found")] {
        let o = d.cmd().args(["cache", id, "--json"]).output().unwrap();
        assert_eq!(o.status.code(), Some(1));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(v["error"]["code"], code);
    }
    for flags in [vec!["--days", "0"], vec!["--since", "2026-01-01"], vec!["--until", "2026-01-01"],
        vec!["--by", "model"], vec!["--model", "mystery"], vec!["--project", "homehub"],
        vec!["--sort", "rebuild-cost"], vec!["--limit", "10"], vec!["--include-self"]] {
        let o = d.cmd().args(["cache", "aaa-one"]).args(flags).output().unwrap();
        assert_eq!(o.status.code(), Some(2));
    }
    assert_eq!(d.cmd().args(["cache", "--calls"]).output().unwrap().status.code(), Some(2));
    let v = d.json(&["cache", "--until", "2000-01-01"]);
    assert_eq!(v["totals"]["calls"], 0);
    let o = d.cmd().args(["cache", "--until", "2000-01-01"]).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("0 calls in range"));
}

#[test]
fn ranking_limit_self_exclusion_and_refresh_fallback() {
    let d = Data::new();
    d.json(&["cache"]);
    let db = rusqlite::Connection::open(d.tmp.path().join("index.sqlite")).unwrap();
    db.execute("UPDATE sessions SET updated_at=1", []).unwrap();
    for sort in ["hit", "tokens"] {
        let v = d.json(&["cache", "--sort", sort, "--no-scan"]);
        let ids: Vec<_> = v["results"].as_array().unwrap().iter().map(|r| r["session_id"].as_str().unwrap()).collect();
        let expected = if sort == "hit" { vec!["aaa-two", "aaa-one", "zero"] } else { vec!["aaa-one", "aaa-two", "zero"] };
        assert_eq!(ids, expected);
        assert_eq!(v["meta"]["index_refresh"], "skipped");
    }
    let o = d.cmd().env("CLAUDE_CODE_SESSION_ID", "aaa-one").args(["cache", "--json", "--no-scan"]).output().unwrap();
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["meta"]["total"], 2);
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let v = d.json(&["cache"]);
    assert_eq!(v["meta"]["index_refresh"], "busy");
    db.execute_batch("ROLLBACK").unwrap();
}

#[test]
fn local_day_boundaries_unknown_times_and_ties_are_stable() {
    let d = Data::new();
    d.json(&["cache"]);
    let db = rusqlite::Connection::open(d.tmp.path().join("index.sqlite")).unwrap();
    // Billing timestamps: unknown, exactly midnight, and exactly the next midnight.
    db.execute("UPDATE api_usage SET ts=0", []).unwrap();
    let midnight = 1788220800000_i64; // 2026-09-01 UTC
    db.execute("UPDATE api_usage SET ts=?1 WHERE msg_id='b'", [midnight]).unwrap();
    db.execute("UPDATE api_usage SET ts=?1 WHERE msg_id='c'", [midnight + 86400000]).unwrap();
    let v = d.json(&["cache", "--since", "2026-09-01", "--until", "2026-09-01", "--by", "day", "--no-scan"]);
    assert_eq!(v["totals"]["calls"], 2);
    assert_eq!(v["groups"][0]["key"], "2026-09-01");
    let all = d.json(&["cache", "--days", "0", "--by", "day", "--no-scan"]);
    assert_eq!(all["totals"]["calls"], 8);
    assert!(all["groups"].as_array().unwrap().last().unwrap()["key"].is_null());
    // Exact ranking ties, including metadata time, fall back to ID ascending.
    db.execute("DELETE FROM api_usage WHERE agent != ''", []).unwrap();
    db.execute("UPDATE sessions SET updated_at=1", []).unwrap();
    for sort in ["tokens", "hit", "rebuild-cost"] {
        let v = d.json(&["cache", "--days", "0", "--sort", sort, "--no-scan"]);
        let ids: Vec<_> = v["results"].as_array().unwrap().iter().map(|r| r["session_id"].as_str().unwrap()).collect();
        let expected = if sort == "rebuild-cost" { vec!["zero", "aaa-one", "aaa-two"] } else { vec!["aaa-one", "aaa-two", "zero"] };
        assert_eq!(ids, expected);
    }
}

#[test]
fn absent_transcripts_history_and_no_scan_cold_start_still_have_defined_results() {
    let d = Data::new();
    let initial = d.json(&["cache", "aaa-one", "--calls", "--no-scan"]);
    assert_eq!(initial["meta"]["index_refresh"], "done");
    std::fs::remove_file(d.tmp.path().join("claude/projects/-Users-me-Code-homehub/aaa-one.jsonl")).unwrap();
    let missing = d.json(&["cache", "aaa-one", "--calls"]);
    assert_eq!(missing["totals"], initial["totals"]);
    assert_eq!(missing["rebuilds"], initial["rebuilds"]);
    let db = rusqlite::Connection::open(d.tmp.path().join("index.sqlite")).unwrap();
    db.execute("INSERT INTO sessions(id, native_id, project_id, source) SELECT 'history-test', 'history-test', project_id, 'history' FROM sessions LIMIT 1", []).unwrap();
    let h = d.json(&["cache", "history-test", "--calls", "--no-scan"]);
    assert_eq!(h["totals"]["calls"], 0);
    assert!(h["calls"].as_array().unwrap().is_empty());
    assert!(h["rebuilds"].as_array().unwrap().is_empty());
    let o = d.cmd().env("ASM_DB", d.tmp.path()).args(["cache", "--json"]).output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["error"]["code"], "failed");
}

#[test]
fn include_self_and_project_union_do_not_change_lifetime_or_duplicate_totals() {
    let d = Data::new();
    let expected = d.json(&["cache", "--project", "homehub"]);
    let union = d.json(&["cache", "--project", "homehub", "--project", "/Users/me/Code/homehub"]);
    assert_eq!(union["totals"], expected["totals"]);
    let o = d.cmd().env("CLAUDE_CODE_SESSION_ID", "aaa-one").args(["cache", "--include-self", "--json"]).output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["totals"], expected["totals"]);
    let o = d.cmd().env("CLAUDE_CODE_SESSION_ID", "aaa-one").args(["cache", "aaa-one", "--json"]).output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["totals"]["calls"], 4);
}

#[test]
fn auto_calls_never_inherit_the_previous_numbered_turn() {
    let d = Data::new();
    let now = chrono::Utc::now();
    d.write("auto", &[
        json!({"type":"user","uuid":"u","message":{"content":"prompt"}}),
        call("a", "u", now, "claude-sonnet-4-5", 30000, 0),
        json!({"type":"user","uuid":"auto","parentUuid":"a","message":{"content":"<local-command-stdout>done</local-command-stdout>"}}),
        call("b", "auto", now, "claude-sonnet-4-5", 30000, 0),
    ]);
    let v = d.json(&["cache", "auto", "--calls"]);
    assert_eq!(v["calls"][0]["turn"], 1);
    assert!(v["calls"][1]["turn"].is_null());
    assert!(v["rebuilds"][0]["turn"].is_null());
    let text = d.cmd().args(["cache", "auto", "--calls"]).output().unwrap();
    assert_eq!(text.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&text.stdout).contains("turn —"));
}

fn format_data() -> Data {
    let d = Data::new();
    let ts = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc);
    let time = ts("2026-11-13T09:00:00Z");
    let mut missing = call("missing", "d", time, "mystery", 30000, 0);
    missing.as_object_mut().unwrap().remove("timestamp");
    d.write("format", &[
        json!({"type":"user","uuid":"u","timestamp":"2026-11-13T09:00:00Z","message":{"content":"format example"}}),
        call("a", "u", time, "claude-sonnet-4-5", 30000, 0),
        call("b", "a", ts("2026-11-13T09:05:00Z"), "claude-sonnet-4-5", 2000, 30000),
        call("c", "a", ts("2026-11-13T09:10:25Z"), "claude-opus-4-5", 40000, 0),
        call("d", "c", ts("2026-11-13T11:10:55Z"), "claude-opus-4-5", 45000, 0),
        missing,
    ]);
    d
}
fn cache_text(d: &Data, args: &[&str]) -> String {
    let o = d.cmd().args(args).output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}
#[test]
fn cache_text_uses_local_dates_while_json_keeps_rfc3339() {
    let d = format_data();
    let text = cache_text(&d, &["cache", "format", "--calls"]);
    assert!(text.contains("2026-11-13 09:10"), "{text}");
    assert!(!text.contains("2026-11-13T"));
    let local = d.cmd().env("TZ", "Asia/Singapore").args(["cache", "format", "--calls"]).output().unwrap();
    assert!(local.status.success());
    assert!(String::from_utf8_lossy(&local.stdout).contains("2026-11-13 17:10"));
    let v = d.json(&["cache", "format", "--calls"]);
    assert_eq!(v["calls"][2]["time"], "2026-11-13T09:10:25+00:00");
    assert!(v["rebuilds"][0].get("gap_ms").is_none(), "no new JSON fields");
}
#[test]
fn cache_text_groups_token_counts_but_json_keeps_numbers() {
    let d = format_data();
    let text = cache_text(&d, &["cache", "format", "--calls"]);
    assert!(text.contains("input 177,000 tokens"), "{text}");
    assert!(text.contains("dropped 30,000 · written 40,000"));
    assert!(text.contains("prompt 32,000 · read 30,000 · write 5m 2,000 / 1h 0"));
    let v = d.json(&["cache", "format", "--calls"]);
    assert_eq!(v["totals"]["input_tokens"], 177000);
    assert_eq!(v["calls"][1]["tokens"]["cache_read"], 30000);
}
#[test]
fn cache_text_formats_idle_gap_ttl_and_median_as_durations() {
    let d = format_data();
    let text = cache_text(&d, &["cache", "format"]);
    assert!(text.contains("idle · gap 2h 0m / TTL 5m 0s"), "{text}");
    assert!(text.contains("median gap 2h 0m"));
    assert!(!text.contains("7230000ms"));
    let v = d.json(&["cache", "format"]);
    assert_eq!(v["rebuilds"][1]["cause"]["gap_ms"], 7230000);
    assert_eq!(v["rebuilds"][1]["cause"]["ttl_ms"], 300000);
}
#[test]
fn cache_text_uses_singular_session_and_call_labels() {
    let d = Data::new();
    let text = cache_text(&d, &["cache", "zero"]);
    assert!(text.starts_with("all time · 1 session · 1 main-thread call\n"), "{text}");
}
#[test]
fn every_rebuild_shows_the_ancestor_reply_gap_without_requesting_calls() {
    let d = format_data();
    let text = cache_text(&d, &["cache", "format"]);
    assert!(text.contains("model_switch from claude-sonnet-4-5 · reply gap 10m 25s"), "rewind must use a, not b: {text}");
    assert!(text.contains("model_switch from claude-opus-4-5 · reply gap —"));
    assert!(!text.contains(" · prompt "), "loading facts for gaps must not enable --calls");
}

#[test]
fn cache_and_session_truncate_percentages_without_changing_json() {
    let d = Data::new();
    let mut record = call("rate", "u", chrono::Utc::now(), "claude-sonnet-4-5", 3316, 96684);
    record["message"]["usage"]["cache_creation"] = json!({"ephemeral_5m_input_tokens":110,"ephemeral_1h_input_tokens":3206});
    d.write("rates", &[record]);
    for command in ["session", "cache"] {
        let out = d.cmd().args([command, "rates"]).output().unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        let label = if command == "session" { "hit" } else { "cache read" };
        assert!(text.contains(&format!("{label} 96.6%")), "{command}: {text}");
        if command == "cache" {
            assert!(text.contains("write 3.3%"), "{text}");
            assert!(text.contains("(1h 96.6%)"), "{text}");
        }
    }
    assert_eq!(d.json(&["cache", "rates"])["totals"]["hit_rate"], json!(0.96684));
}

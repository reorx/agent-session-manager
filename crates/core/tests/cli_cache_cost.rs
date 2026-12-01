//! `asm cache --sort cost`: the sessions of a range ranked by what their calls in the range cost.
mod common;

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
        let (s, h, m) = ("claude-sonnet-4-5", "claude-haiku-4-5", "mystery");
        // dearest as a whole, cheap in the last day
        d.write("big", &[call("b1", "u", old, s, 1_000_000), call("b2", "b1", now, s, 10_000)]);
        d.write("mid", &[call("m1", "u", now, s, 100_000)]);
        d.write("parent", &[call("p1", "u", now, h, 10_000)]);
        d.subagent("parent", "agent-x", call("p2", "u", now, s, 20_000));
        // its own call is old: only the subagent's is in the range
        d.write("subonly", &[call("s1", "u", old, s, 1_000)]);
        d.subagent("subonly", "agent-y", call("s2", "u", now, s, 50_000));
        d.write("nopricing", &[call("n1", "u", now, m, 10_000)]);
        d.write("partial", &[call("q1", "u", now, s, 5_000), call("q2", "q1", now, m, 10_000)]);
        d
    }
    fn dir(&self) -> std::path::PathBuf { self.tmp.path().join("claude/projects/-Users-me-Code-homehub") }
    fn write(&self, id: &str, records: &[Value]) {
        let text = records.iter().map(|r| format!("{r}\n")).collect::<String>();
        std::fs::write(self.dir().join(format!("{id}.jsonl")), text).unwrap();
    }
    fn subagent(&self, id: &str, agent: &str, record: Value) {
        let sub = self.dir().join(id).join("subagents");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(format!("{agent}.jsonl")), format!("{record}\n")).unwrap();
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
    fn text(&self, args: &[&str]) -> String {
        let o = self.cmd().args(args).output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    }
}

/// `write` tokens written to the 5-minute cache and one output token.
fn call(id: &str, parent: &str, time: chrono::DateTime<chrono::Utc>, model: &str, write: u64) -> Value {
    json!({"type":"assistant","uuid":id,"parentUuid":parent,"timestamp":time.to_rfc3339(),
        "message":{"id":id,"role":"assistant","model":model,"content":[{"type":"text","text":"ok"}],
        "usage":{"input_tokens":0,"output_tokens":1,"cache_creation_input_tokens":write,"cache_read_input_tokens":0}}})
}

fn ids(v: &Value) -> Vec<&str> {
    v["results"].as_array().unwrap().iter().map(|r| r["session_id"].as_str().unwrap()).collect()
}
fn usd(v: &Value, id: &str) -> Option<f64> {
    v["results"].as_array().unwrap().iter().find(|r| r["session_id"] == id).unwrap()["estimated_usd"].as_f64()
}
fn near(got: Option<f64>, want: f64) {
    let got = got.expect("an amount");
    assert!((got - want).abs() < 1e-6, "{got} != {want}");
}

#[test]
fn the_range_decides_the_ranking_not_the_whole_session() {
    let d = Data::new();
    let v = d.json(&["cache", "-d", "1", "--sort", "cost", "-n", "0"]);
    assert_eq!(v["meta"]["sort"], "cost");
    // `big` cost $3.75 over its life, $0.0375 in the last day
    assert_eq!(ids(&v), ["mid", "subonly", "parent", "big", "partial", "nopricing"]);
    near(usd(&v, "mid"), 0.1 * 3.75 + 15e-6);
    near(usd(&v, "big"), 0.01 * 3.75 + 15e-6);
    let all = d.json(&["cache", "-d", "0", "--sort", "cost", "-n", "0"]);
    assert_eq!(ids(&all)[0], "big");
    near(usd(&all, "big"), 1.01 * 3.75 + 30e-6);
}

#[test]
fn subagent_calls_count_toward_the_parent_and_can_be_all_that_is_in_range() {
    let d = Data::new();
    let v = d.json(&["cache", "-d", "1", "--sort", "cost", "-n", "0"]);
    // haiku 10,000 × $1.25/M + sonnet 20,000 × $3.75/M, plus their output
    near(usd(&v, "parent"), 0.0125 + 0.075 + 5e-6 + 15e-6);
    near(usd(&v, "subonly"), 0.05 * 3.75 + 15e-6);
}

#[test]
fn unpriced_calls_rank_last_and_a_partial_amount_is_marked() {
    let d = Data::new();
    let v = d.json(&["cache", "-d", "1", "--sort", "cost", "-n", "0"]);
    assert!(v["results"][5]["estimated_usd"].is_null());
    assert_eq!(v["results"][5]["partial"], true);
    let partial = v["results"].as_array().unwrap().iter().find(|r| r["session_id"] == "partial").unwrap();
    near(partial["estimated_usd"].as_f64(), 5_000.0 * 3.75e-6 + 15e-6);
    assert_eq!(partial["partial"], true);
    assert_eq!(v["results"][0]["partial"], false);
    let text = d.text(&["cache", "-d", "1", "--sort", "cost", "-n", "0"]);
    assert!(text.contains("top sessions by cost:"), "{text}");
    let line = |id: &str| text.lines().find(|l| l.starts_with(id)).unwrap().to_string();
    assert!(line("nopricing").ends_with("cost in range —"), "{}", line("nopricing"));
    assert!(line("partial").ends_with('*'), "{}", line("partial"));
    assert!(line("mid").contains("cost in range $") && !line("mid").ends_with('*'), "{}", line("mid"));
}

#[test]
fn model_filter_prices_only_that_models_calls() {
    let d = Data::new();
    let v = d.json(&["cache", "-d", "1", "--sort", "cost", "--model", "claude-haiku-4-5"]);
    assert_eq!(ids(&v), ["parent"]);
    near(usd(&v, "parent"), 0.0125 + 5e-6);
}

#[test]
fn other_sorts_print_what_they_always_did() {
    let d = Data::new();
    for sort in ["hit", "tokens", "rebuild-cost"] {
        let v = d.json(&["cache", "-d", "1", "--sort", sort, "-n", "0"]);
        for r in v["results"].as_array().unwrap() {
            assert!(r.get("estimated_usd").is_none() && r.get("partial").is_none(), "{r}");
        }
        assert!(!d.text(&["cache", "-d", "1", "--sort", sort]).contains("cost in range"));
    }
    assert!(!d.text(&["cache", "-d", "1"]).contains("cost in range"));
}

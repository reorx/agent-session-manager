//! Cross-source usage, management, and root changes through the installed CLI's entry points.
mod common;

use std::{fs, io::Write, path::PathBuf, process::{Command, Output}};

use common::*;
use serde_json::{Value, json};

const MAIN: &str = "019a0061-c0de-7000-8000-000000000061";
const STATE: &str = "019a0062-c0de-7000-8000-000000000062";
const UNKNOWN: &str = "019a0063-c0de-7000-8000-000000000063";
const PARENT: &str = "019a0064-c0de-7000-8000-000000000064";
const CHILD: &str = "019a0065-c0de-7000-8000-000000000065";
const STATE_WITHOUT_ROLLOUT: &str = "019a006c-c0de-7000-8000-00000000006c";
const HISTORY: &str = "019a0041-c0de-7000-8000-000000000041";

struct Data {
    sb: Sandbox,
    codex: PathBuf,
}

impl Data {
    fn new(fixture: &str, shared_id: &str) -> Self {
        let sb = sandbox();
        let codex = sb.tmp.path().join("codex");
        codex_copy(fixture, &codex);
        fs::copy(sb.transcript(ALPHA, S1), sb.transcript(ALPHA, shared_id)).unwrap();
        Self { sb, codex }
    }

    fn asm(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_asm"));
        cmd.env("ASM_CLAUDE_DIR", self.sb.root()).env("ASM_CODEX_DIR", &self.codex).env("ASM_AGY_DIR", NO_AGY)
            .env("ASM_DB", self.sb.db_path()).env("ASM_TRASH_DIR", self.sb.tmp.path().join("trash"))
            .env("TZ", "UTC").env_remove("ASM_FAVORITES_DIR").env_remove("CODEX_SQLITE_HOME")
            .env_remove("CLAUDE_CODE_SESSION_ID").env_remove("CODEX_THREAD_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID").env_remove("ANTIGRAVITY_APP_DATA_DIR");
        cmd
    }

    fn run(&self, args: &[&str], code: i32) -> (String, String) {
        check(self.asm().args(args).output().unwrap(), code)
    }

    fn json(&self, args: &[&str], code: i32) -> Value {
        serde_json::from_str(&check(self.asm().args(args).arg("--json").output().unwrap(), code).0).unwrap()
    }

    fn rollout(&self, id: &str) -> PathBuf {
        let state = rusqlite::Connection::open(self.codex.join("state_5.sqlite")).unwrap();
        state.query_row("SELECT rollout_path FROM threads WHERE id = ?", [id], |row| row.get::<_, String>(0))
            .unwrap().into()
    }
}

fn check(out: Output, code: i32) -> (String, String) {
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(code), "stdout={stdout}\nstderr={stderr}");
    (stdout, stderr)
}

#[test]
fn cost_filters_before_matching_and_distinguishes_unknown_and_partial_estimates() {
    let d = Data::new("codex_usage", MAIN);
    let v = d.json(&["cost"], 0);
    let rows = v["results"].as_array().unwrap();
    assert!(rows.iter().any(|r| r["provider"] == "claude"));
    assert!(rows.iter().any(|r| r["provider"] == "codex"));
    assert_eq!(d.json(&["cost", MAIN], 1)["error"]["code"], "ambiguous");
    let v = d.json(&["cost", MAIN, "--provider", "codex", "--as", "gpt-6.2-astra"], 0);
    let row = &v["results"][0];
    assert_eq!(row["session_id"], MAIN);
    assert!(row["estimated_usd"].as_f64().unwrap() > 0.0);
    assert!(row["as_estimated_usd"].as_f64().unwrap() > 0.0);
    assert_eq!(row["codex_coverage"]["complete"], 4);
    assert_eq!(row["codex_coverage"]["partial"], 4);
    assert_eq!(row["codex_coverage"]["unknown"], 0);
    assert_eq!(row["partial"], true);
    assert!(d.run(&["cost", MAIN, "--provider", "codex"], 0).0.contains("* Partial estimate"));
    let v = d.json(&["cost", UNKNOWN, "--provider", "codex"], 0);
    assert_eq!(v["results"][0]["session_id"], UNKNOWN);
    assert!(v["results"][0]["estimated_usd"].is_null());
    assert!(v["totals"]["estimated_usd"].is_null());
    let v = d.json(&["cost", "--provider", "codex", "--compare"], 0);
    assert_eq!(v["comparison"]["matched"], 0);
    assert!(v["comparison"]["missing_recorded"].as_u64().unwrap() > 0);
    assert!(v["comparison"]["recorded_usd"].is_null());
    let (text, _) = d.run(&["cost", "--provider", "codex", "--windows"], 0);
    assert!(text.contains("Codex sessions skipped"));
}

#[test]
fn cost_keeps_child_estimates_partial_when_parent_only_has_client_tokens() {
    let d = Data::new("codex_usage", MAIN);
    fs::remove_file(d.rollout(PARENT)).unwrap();
    let args = ["cost", PARENT, "--provider", "codex", "--as", "gpt-6.2-astra"];
    let child = d.json(&["cost", CHILD, "--provider", "codex", "--as", "gpt-6.2-astra"], 0);
    let child = &child["results"][0];
    let parent = d.json(&args, 0);
    for estimate in [&parent["results"][0], &parent["totals"]] {
        for key in ["estimated_usd", "as_estimated_usd", "codex_coverage", "as_codex_coverage"] {
            assert_eq!(estimate[key], child[key], "{key}");
        }
        for key in ["codex_coverage", "as_codex_coverage"] {
            assert_eq!(estimate[key]["complete"], 2);
            assert_eq!(estimate[key]["partial"], 0);
            assert_eq!(estimate[key]["unknown"], 0);
        }
        assert_eq!(estimate["partial"], true);
        assert_eq!(estimate["as_partial"], true);
    }
    let actual = child["estimated_usd"].as_f64().unwrap();
    let alternate = child["as_estimated_usd"].as_f64().unwrap();
    assert!(actual > 0.01 && alternate > 0.01 && actual != alternate);
    let (text, _) = d.run(&args, 0);
    assert!(text.contains(&format!("\n${actual:.2}* · as gpt-6.2-astra ${alternate:.2}* ·")), "{text}");
    assert!(text.contains(&format!("\n1 sessions · estimated ${actual:.2}* ·")), "{text}");
    assert!(text.contains(&format!("\nas gpt-6.2-astra: ${alternate:.2}* ·")), "{text}");
}

#[test]
fn cost_formats_subcent_partial_unknown_and_complete_zero_amounts() {
    let d = Data::new("codex_usage", MAIN);
    let path = d.rollout(MAIN);
    let source = fs::read_to_string(&path).unwrap();
    let prefix: Vec<_> = source.lines().take(4).collect();
    fs::write(path, prefix.join("\n") + "\n").unwrap();
    let args = ["cost", MAIN, "--provider", "codex", "--as", "gpt-6.1-terra"];
    let report = d.json(&args, 0);
    for estimate in [&report["results"][0], &report["totals"]] {
        assert!((estimate["estimated_usd"].as_f64().unwrap() - 0.00266).abs() < 1e-12);
        assert!((estimate["as_estimated_usd"].as_f64().unwrap() - 0.00133).abs() < 1e-12);
    }
    let (text, _) = d.run(&args, 0);
    assert!(text.contains("\n<$0.01* · as gpt-6.1-terra <$0.01* ·"), "{text}");
    assert!(text.contains("\n1 sessions · estimated <$0.01* ·"), "{text}");
    assert!(text.contains("\nas gpt-6.1-terra: <$0.01* ·"), "{text}");

    let (text, _) = d.run(&["cost", UNKNOWN, "--provider", "codex", "--as", "gpt-6.1-terra"], 0);
    assert!(text.contains("\n— · as gpt-6.1-terra — ·"), "{text}");
    assert!(text.contains("\n1 sessions · estimated — ·"), "{text}");
    assert!(text.contains("\nas gpt-6.1-terra: — ·"), "{text}");

    let zero = Data::new("codex_usage", MAIN);
    let mut record: Value = serde_json::from_str(prefix[3]).unwrap();
    for key in ["usage", "turn_token_usage", "thread_token_usage"] {
        for tokens in record["payload"][key].as_object_mut().unwrap().values_mut() {
            *tokens = json!(0);
        }
    }
    fs::write(zero.rollout(MAIN), format!("{}\n{record}\n", prefix[..3].join("\n"))).unwrap();
    let report = zero.json(&args, 0);
    assert_eq!(report["results"][0]["codex_coverage"]["complete"], 1);
    assert_eq!(report["results"][0]["estimated_usd"], 0.0);
    let (text, _) = zero.run(&args, 0);
    assert!(text.contains("\n$0.00 · as gpt-6.1-terra $0.00 ·"), "{text}");
    assert!(text.contains("\n1 sessions · estimated $0.00 ·"), "{text}");
    assert!(text.contains("\nas gpt-6.1-terra: $0.00 ·"), "{text}");
}

#[test]
fn cost_compare_distinguishes_missing_zero_and_positive_recorded_amounts() {
    let d = Data::new("codex_usage", MAIN);
    let mut transcript = fs::OpenOptions::new().append(true).open(d.sb.transcript(ALPHA, S2)).unwrap();
    writeln!(transcript, "{}", json!({"type":"cost-state","sessionId":S2,"totalCostUSD":0.0})).unwrap();
    let report = d.json(&["cost", "--limit", "100"], 0);
    let rows = report["results"].as_array().unwrap();
    let missing = rows.iter().filter(|row| row["client_recorded_usd"].is_null()).count();
    let zero = rows.iter().find(|row| row["session_id"] == S2).unwrap();
    assert_eq!(zero["client_recorded_usd"], 0.0);
    assert!(missing > 0);

    let compared = d.json(&["cost", "--compare", "--no-scan"], 0);
    assert_eq!(compared["comparison"]["missing_recorded"], missing);
    assert_eq!(compared["comparison"]["zero_recorded"], 1);
    assert_eq!(compared["comparison"]["matched"], 2);
    assert!(compared["results"].as_array().unwrap().iter().all(|r| r["client_recorded_usd"] == 1.2345));
    let (text, _) = d.run(&["cost", "--compare", "--no-scan"], 0);
    assert!(text.contains(&format!("{missing} without a recorded cost")), "{text}");
    assert!(text.contains("1 with a recorded cost of $0.00"), "{text}");
}

#[test]
fn cost_without_priceable_calls_has_no_partial_amount_footnote() {
    let d = Data::new("codex_usage", MAIN);
    for id in [STATE_WITHOUT_ROLLOUT, UNKNOWN] {
        let args = ["cost", id, "--provider", "codex", "--as", "gpt-6.1-terra"];
        let report = d.json(&args, 0);
        assert!(report["results"][0]["estimated_usd"].is_null());
        assert!(report["results"][0]["as_estimated_usd"].is_null());
        assert_eq!(report["results"][0]["partial"], true);
        assert_eq!(report["totals"]["sessions_without_estimate"], 1);
        let (text, _) = d.run(&args, 0);
        assert!(!text.contains("* Partial estimate"), "{text}");
        assert!(text.lines().any(|line| line.contains(id) && line.contains("no priceable calls")), "{text}");
        assert!(text.contains("estimated —"), "{text}");
    }
}

#[test]
fn codex_cache_drop_shows_only_neighboring_call_boundaries() {
    let d = Data::new("codex_usage", MAIN);
    let mut sample = include_str!("fixtures/codex_cache.jsonl").lines();
    let mut rollout = format!("{}\n{}\n", sample.next().unwrap(), sample.next().unwrap()).into_bytes();
    let response: Value = serde_json::from_str(sample.next().unwrap()).unwrap();
    let ts = &response["timestamp"];
    let mut total_cached = 0;
    for n in 1..=53 {
        if n == 9 || n == 52 {
            writeln!(rollout, "{}", json!({"timestamp": ts, "type":"compacted", "payload":{"message":"summary"}})).unwrap();
        }
        if n == 11 {
            writeln!(rollout, "{}", json!({"timestamp": ts, "type":"turn_context", "payload":{"turn_id":"t1","model":"gpt-6-astra"}})).unwrap();
        }
        let cached = if n < 10 { 40_000 } else { 20_000 };
        total_cached += cached;
        let usage = |input, read, output| json!({"input_tokens":input,"cached_input_tokens":read,
            "cache_write_input_tokens":0,"output_tokens":output,"reasoning_output_tokens":0,"total_tokens":input + output});
        let mut call = response.clone();
        call["payload"]["response_id"] = json!(format!("response-{n}"));
        call["payload"]["usage"] = usage(50_000, cached, 1);
        let totals = usage(50_000 * n, total_cached, n);
        call["payload"]["turn_token_usage"] = totals.clone();
        call["payload"]["thread_token_usage"] = totals;
        writeln!(rollout, "{call}").unwrap();
    }
    fs::write(d.rollout(MAIN), rollout).unwrap();

    let args = ["cache", MAIN, "--provider", "codex"];
    let report = d.json(&args, 0);
    let drops = report["codex"]["read_drops"].as_array().unwrap();
    assert_eq!(drops.len(), 1);
    assert_eq!(drops[0]["seq"], 9);
    assert_eq!(drops[0]["dropped"], 20_000);
    let text = d.run(&args, 0).0;
    assert!(text.lines().any(|line| line.contains("thread call 10 ·") && line.contains("20,000 fewer tokens")), "{text}");
    assert!(text.contains("before thread call 9 · context compacted"), "{text}");
    assert!(text.contains("before thread call 11 · model changed"), "{text}");
    assert!(!text.contains("thread call 52"), "{text}");

    assert_eq!(drops[0]["thread_call"], 10);
    let observations = drops[0]["nearby_observations"].as_array().unwrap();
    assert_eq!(observations.len(), 2);
    assert_eq!((observations[0]["thread_call"].as_u64(), observations[0]["context"]["compacted"].as_bool()), (Some(9), Some(true)));
    assert_eq!((observations[1]["thread_call"].as_u64(), observations[1]["context"]["model_changed"].as_bool()), (Some(11), Some(true)));
    assert_eq!(report["codex"]["calls"], json!([]));

    let verbose = ["cache", MAIN, "--provider", "codex", "--calls"];
    let report = d.json(&verbose, 0);
    assert_eq!(report["codex"]["read_drops"], json!(drops));
    let compacted = &report["codex"]["calls"][51];
    assert_eq!(compacted["thread_call"], 52);
    assert_eq!(compacted["context"]["compacted"], true);
    assert_eq!(compacted["comparable"], false);
    let text = d.run(&verbose, 0).0;
    assert!(text.lines().any(|line| line.contains("thread call 52 ·") && line.contains("context compacted before this call")), "{text}");
}

#[test]
fn cache_keeps_codex_read_drops_separate_and_distinguishes_zero_from_no_pairs() {
    let d = Data::new("codex_usage", MAIN);
    let fixture = include_str!("fixtures/codex_cache.jsonl")
        .replace("2026-10-10T03:50:00.000Z", "2026-10-09T23:59:00.000Z")
        .replacen("2026-10-10T09:00:00.000Z", "2026-10-09T23:59:00.000Z", 7);
    fs::write(d.rollout(MAIN), fixture).unwrap();

    let mixed = d.json(&["cache", "-d", "0", "-n", "0", "--sort", "tokens"], 0);
    assert!(mixed["totals"]["rebuilds"].is_number());
    assert_eq!(mixed["codex"]["totals"]["read_drops"], 1);
    assert!(mixed["codex"]["totals"].get("rebuilds").is_none());
    assert_eq!(d.json(&["cache", MAIN], 1)["error"]["code"], "ambiguous");
    let one = d.json(&["cache", MAIN, "--provider", "codex", "--calls"], 0);
    assert_eq!(one["session"]["session_id"], MAIN);
    assert_eq!(one["codex"]["read_drops"][0]["dropped"], 10_000);
    assert_eq!(one["codex"]["read_drops"][0]["response_id"], "drop");
    assert_eq!(one["codex"]["totals"]["comparable_pairs"], 5);
    assert!(one["codex"]["totals"]["hit_rate"].is_null());
    let query = ["cache", "--provider", "codex", "--since", "2026-10-10", "--until", "2026-10-10",
        "--model", "gpt-6.2-sol", "--by", "day"];
    let day = d.json(&query, 0);
    assert!(day["totals"].is_null());
    assert_eq!(day["codex"]["groups"][0]["key"], "2026-10-10");
    assert_eq!(day["codex"]["groups"][0]["stats"]["read_drops"], 1);
    let no_pairs = d.json(&["cache", STATE, "--provider", "codex"], 0);
    assert!(no_pairs["codex"]["totals"]["calls"].as_u64().unwrap() > 0);
    assert!(no_pairs["codex"]["totals"]["read_drops"].is_null());
    let no_calls = d.json(&["cache", "--provider", "codex", "--since", "2040-01-01"], 0);
    assert_eq!(no_calls["codex"]["totals"]["calls"], 0);
    assert!(no_calls["codex"]["totals"]["read_drops"].is_null());
    let (stdout, _) = check(d.asm().env("CODEX_THREAD_ID", MAIN).args(["cache", "--provider", "codex", "-d", "0", "--json"]).output().unwrap(), 0);
    let excluded: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(excluded["meta"]["excluded_sessions"], json!([{"provider":"codex","session_id":MAIN}]));
    assert_eq!(excluded["codex"]["totals"]["read_drops"], 0);
}

#[test]
fn favorites_resolve_source_and_migrate_as_one_operation() {
    let d = Data::new("codex_history", HISTORY);
    for cmd in ["favorite", "unfavorite"] {
        let (_, error) = d.run(&[cmd, HISTORY], 1);
        assert!(error.contains("claude") && error.contains("codex"));
    }
    d.run(&["favorite", HISTORY, "--provider", "claude"], 0);
    d.run(&["favorite", HISTORY, "--provider", "codex"], 0);
    let target = d.sb.tmp.path().join("migrated");
    let target_arg = target.to_str().unwrap();
    let collision = target.join("codex").join(HISTORY);
    fs::create_dir_all(&collision).unwrap();
    d.run(&["favorites-dir", target_arg], 1);
    assert!(d.sb.fav_root().join("codex").join(HISTORY).is_dir());
    assert!(d.sb.fav_root().join("claude/projects").join(ALPHA).join(format!("{HISTORY}.jsonl")).is_file());
    fs::remove_dir(&collision).unwrap();
    let (stdout, _) = d.run(&["favorites-dir", target_arg], 0);
    assert!(stdout.contains("moved 2, skipped 0"));
    assert!(target.join("codex").join(HISTORY).is_dir());
    assert!(target.join("claude/projects").join(ALPHA).join(format!("{HISTORY}.jsonl")).is_file());

    fs::remove_file(d.codex.join("thread_history_1.sqlite")).unwrap();
    let (_, error) = d.run(&["unfavorite", HISTORY, "--provider", "codex"], 1);
    assert!(error.contains("use --yes"));
    d.run(&["unfavorite", HISTORY, "--provider", "codex", "--yes"], 0);
    d.run(&["unfavorite", HISTORY, "--provider", "claude"], 0);
    assert!(!target.join("codex").join(HISTORY).exists());
}

#[test]
fn index_and_stats_report_each_source_and_stats_does_not_scan() {
    let d = Data::new("codex_usage", MAIN);
    let (stdout, _) = d.run(&["index"], 0);
    assert!(stdout.contains("claude:") && stdout.contains("codex:"));
    assert!(d.run(&["index", "--rebuild"], 0).0.contains("codex:"));
    let (mixed, _) = d.run(&["stats"], 0);
    let (codex, _) = d.run(&["stats", "--provider", "codex"], 0);
    assert!(mixed.contains("missing records") && mixed.contains("claude:"));
    assert!(codex.contains("codex:") && !codex.contains("claude:"));
    let empty = d.sb.tmp.path().join("empty.sqlite");
    let (stats, _) = check(d.asm().env("ASM_DB", &empty).args(["stats", "--provider", "codex"]).output().unwrap(), 0);
    assert!(stats.contains("sessions: 0"));
    let db = rusqlite::Connection::open(empty).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM sessions", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn only_a_favorites_root_change_rebuilds_automatically() {
    let d = Data::new("codex_history", HISTORY);
    fs::create_dir_all(d.sb.fav_root()).unwrap();
    d.run(&["index"], 0);
    let copied = d.sb.tmp.path().join("changed-favorites");
    fs::rename(d.sb.fav_root(), &copied).unwrap();
    fs::write(d.sb.tmp.path().join("config.json"), json!({"favorites_dir":copied}).to_string()).unwrap();
    assert_eq!(d.json(&["session", HISTORY, "--provider", "codex", "--no-scan"], 0)["meta"]["index_refresh"], "skipped");
    let (_, error) = check(d.asm().env("ASM_CODEX_DIR", NO_CODEX).args(["index"]).output().unwrap(), 1);
    assert!(error.contains("RootsChanged"));

    d.run(&["session", HISTORY, "--provider", "codex"], 0);
    let db = rusqlite::Connection::open(d.sb.db_path()).unwrap();
    let favorite: String = db.query_row("SELECT value FROM meta WHERE key = 'favorites_root'", [], |r| r.get(0)).unwrap();
    assert_eq!(PathBuf::from(favorite), copied.canonicalize().unwrap().join("claude"));
    let (_, error) = check(d.asm().env("ASM_CLAUDE_DIR", d.sb.tmp.path().join("other-claude")).args(["index"]).output().unwrap(), 1);
    assert!(error.contains("RootsChanged"));
}

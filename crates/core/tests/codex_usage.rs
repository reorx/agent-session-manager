//! Codex usage in the ledger and the index (plan `2026-11-23-codex-integration`, P3
//! `usage-cache.md`, cdx-p3-ingest): every response a rollout's `token_usage_record` tells,
//! split as the plan counts it, its model and turn, the session it counts under, read on from
//! where the last scan stopped, and kept in `usage-ledger-codex.sqlite` through deletions,
//! rebuilds and damage. The fixture is `fixtures/codex_usage` (gen_fixtures.py, usage_rollouts);
//! every expected number below is worked out by hand from it.

mod common;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use agent_session_core::claude::paths::codex_ledger_path;
use agent_session_core::codex::CodexDir;
use agent_session_core::codex::ledger::{CODEX_LEDGER_VERSION, CodexLedger};
use agent_session_core::codex::usage::{Check, read_calls};
use agent_session_core::index::{CodexScanReport, Db, Indexer, ListFilter, SCHEMA_VERSION};
use agent_session_core::model::{CodexCall, CodexTokens, ModelSource, Provider, RolloutForm, SessionId};
use agent_session_core::usage::{self, ClientTotalSource, CodexUsageData, Span, UsageData};
use common::*;
use rusqlite::Connection;

fn cid(n: u32) -> String {
    format!("019a{n:04x}-c0de-7000-8000-{n:012x}")
}

fn u_main() -> String { cid(0x61) }
fn u_state() -> String { cid(0x62) }
fn u_unknown() -> String { cid(0x63) }
fn u_parent() -> String { cid(0x64) }
fn u_child() -> String { cid(0x65) }
fn u_waits() -> String { cid(0x66) }
fn u_late() -> String { cid(0x67) }
fn u_edgeless() -> String { cid(0x68) }
fn u_fork() -> String { cid(0x69) }
fn u_fork2() -> String { cid(0x6a) }
fn u_scalar() -> String { cid(0x6b) }
fn u_nofile() -> String { cid(0x6c) }

/// The calls of the fixture's first scan, by thread.
const CALLS: usize = 20;

#[test]
fn usage_updates_match_full_reads_after_owner_moves_and_child_deletion() {
    let home = Home::new();
    let mut db = home.open();
    home.scan(&mut db);
    let mut view = CodexUsageData::default();
    let apply = |view: &mut CodexUsageData, db: &Db| {
        let changed = db.codex_ledger_usage_update().unwrap().map(|update| {
            let keys = update.sessions.iter().map(|s| s.id.clone()).collect::<HashSet<_>>();
            if update.full { view.replace_all(update.sessions) } else { view.apply(update.sessions) }
            (update.full, keys)
        });
        let mut full = CodexUsageData::default();
        full.replace_all(db.codex_ledger_usage(None).unwrap().unwrap());
        assert_eq!(view.sessions, full.sessions);
        changed
    };
    assert!(apply(&mut view, &db).unwrap().0);
    assert!(db.codex_ledger_usage_update().unwrap().is_none());

    home.add_to_state(&u_late(), &u_parent());
    home.scan(&mut db);
    let (full, keys) = apply(&mut view, &db).unwrap();
    assert!(!full, "a local scan can update just the affected owners");
    assert!(keys.contains(&u_waits()) && keys.contains(&u_late()));
    assert!(!view.sessions.contains_key(&u_waits()));

    let child = u_child();
    let parent = u_parent();
    let old = u_main();
    let ledger_path = codex_ledger_path(&home.sb.db_path());
    let other = CodexLedger::open(&ledger_path).unwrap();
    let edge = |owner: &str| agent_session_core::codex::ledger::OwnerEdge {
        thread_id: child.clone(), owner_id: owner.into(), parent_id: Some(owner.into()), relation_from: None,
    };
    let batch = |owner: &str| agent_session_core::codex::ledger::UsageBatch {
        owners: vec![edge(owner)], ..Default::default()
    };
    use agent_session_core::codex::ledger::Record;
    other.record_usage(&batch(&old), Record::Read).unwrap();
    assert!(apply(&mut view, &db).unwrap().0, "a different writer triggers a full refresh");
    other.record_usage(&batch(&parent), Record::Read).unwrap();
    apply(&mut view, &db);

    let before = view.sessions[&parent].hours.clone();
    delete_child(&home, &mut db);
    apply(&mut view, &db);
    assert_eq!(view.sessions[&parent].hours, before);
}

fn ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso).unwrap().timestamp_millis()
}

fn tokens(input: u64, cached: u64, write: u64, output: u64, reasoning: u64) -> CodexTokens {
    CodexTokens {
        input: Some(input),
        cached: Some(cached),
        cache_write: Some(write),
        output: Some(output),
        reasoning: Some(reasoning),
        total: Some(input + output),
    }
}

struct Home {
    sb: Sandbox,
    codex: CodexDir,
}

impl Home {
    fn new() -> Home {
        let sb = sandbox();
        let codex = codex_copy("codex_usage", &sb.tmp.path().join("codex"));
        Home { sb, codex }
    }

    fn root(&self) -> PathBuf {
        self.codex.root().to_path_buf()
    }

    fn indexer(&self) -> Indexer {
        Indexer::new(self.sb.claude.clone(), None).with_codex(self.codex.clone())
    }

    fn open(&self) -> Db {
        Db::open(&self.sb.db_path()).unwrap()
    }

    fn open_at(&self, name: &str) -> Db {
        Db::open(&self.sb.tmp.path().join(name)).unwrap()
    }

    fn scan(&self, db: &mut Db) -> CodexScanReport {
        self.indexer().scan(db, &mut |_| {}).unwrap().codex.unwrap()
    }

    fn state(&self) -> Connection {
        Connection::open(self.root().join("state_5.sqlite")).unwrap()
    }

    /// The thread's rollout as the state database records it (plain), or as the fixture has it.
    fn rollout(&self, native: &str) -> PathBuf {
        let found = std::fs::read_dir(self.root().join("sessions/2026/10")).unwrap().flat_map(|day| {
            std::fs::read_dir(day.unwrap().path()).unwrap().map(|f| f.unwrap().path()).collect::<Vec<_>>()
        });
        found.into_iter().find(|p| p.to_string_lossy().contains(native)).unwrap_or_else(|| panic!("no rollout of {native}"))
    }

    fn ledger(&self) -> Connection {
        Connection::open(codex_ledger_path(&self.sb.db_path())).unwrap()
    }

    /// Add thread `native` to the state database, as a copy of `like`'s row with its own rollout.
    fn add_to_state(&self, native: &str, like: &str) {
        let rollout = self.rollout(native).to_string_lossy().into_owned();
        self.state()
            .execute_batch(&format!(
                "CREATE TEMP TABLE added AS SELECT * FROM threads WHERE id = '{like}';
                 UPDATE added SET id = '{native}', rollout_path = '{rollout}', name = NULL, source = 'cli', thread_source = 'user';
                 INSERT INTO threads SELECT * FROM added;"
            ))
            .unwrap();
    }
}

fn calls(db: &Db, native: &str) -> Vec<CodexCall> {
    db.codex_calls(&SessionId::codex(native)).unwrap()
}

const CACHE_ROLLOUT: &str = include_str!("fixtures/codex_cache.jsonl");

#[test]
fn codex_cache_compares_only_continuous_same_model_calls_with_split_input() {
    let home = Home::new();
    std::fs::write(home.rollout(&u_main()), CACHE_ROLLOUT).unwrap();
    let mut db = home.open();
    home.scan(&mut db);

    let cache = db.codex_cache(&SessionId::codex(u_main())).unwrap();
    let drops: Vec<_> = cache.iter().filter_map(|entry| {
        Some((entry.call.turn_id.as_deref()?, entry.call.turn_seq?, entry.call.seq, entry.dropped?))
    }).collect();
    assert_eq!(drops, [("t2", 0, 2, 10_000)]);
    let compared: Vec<_> = cache.iter().filter(|entry| entry.comparable)
        .map(|entry| entry.call.response_id.as_str()).collect();
    assert_eq!(compared, ["below-threshold", "drop", "gain", "new-high", "another-high"]);
    let observations: Vec<_> = cache.iter().filter(|entry| entry.context.compacted || entry.context.model_changed)
        .map(|entry| (entry.call.response_id.as_str(), entry.context.compacted, entry.context.model_changed)).collect();
    assert_eq!(observations, [("switch", false, true), ("compact", true, false), ("switched-back", false, true)]);

    assert!(db.codex_cache(&SessionId::claude(u_main())).unwrap().is_empty());
    let state_only = db.codex_cache(&SessionId::codex(u_state())).unwrap();
    assert_eq!(state_only.len(), 2);
    assert!(state_only.iter().all(|entry| !entry.comparable));
}

#[test]
fn codex_cache_starts_a_new_baseline_after_rollback_in_full_and_incremental_scans() {
    let id = SessionId::codex(u_main());
    let head = CACHE_ROLLOUT.lines().take(2).collect::<Vec<_>>().join("\n");
    let call = |response, cached| serde_json::json!({
        "type": "token_usage_record",
        "payload": {
            "thread_id": id.native(), "turn_id": "t1", "response_id": response,
            "usage": {"input_tokens": 50000, "cached_input_tokens": cached, "cache_write_input_tokens": 0}
        },
    });
    let rollback = serde_json::json!({"type": "event_msg", "payload": {"type": "thread_rolled_back", "num_turns": 1}});
    let prefix = format!("{head}\n{}\n{rollback}\n", call("before", 40_000));
    let first = format!("{}\n", call("after", 29_000));
    let noop = serde_json::json!({"type": "event_msg", "payload": {"type": "thread_rolled_back", "num_turns": 0}});
    let second = format!("{noop}\n{}\n", call("continuous", 18_000));

    let full = Home::new();
    std::fs::write(full.rollout(id.native()), format!("{prefix}{first}{second}")).unwrap();
    let mut db = full.open();
    full.scan(&mut db);
    let expected = db.codex_cache(&id).unwrap();

    let incremental = Home::new();
    let path = incremental.rollout(id.native());
    std::fs::write(&path, prefix).unwrap();
    let mut db = incremental.open();
    incremental.scan(&mut db);
    assert_eq!(db.codex_cache(&id).unwrap(), expected[..1]);
    append(&path, &first);
    incremental.scan(&mut db);
    assert_eq!(db.codex_cache(&id).unwrap(), expected[..2]);
    append(&path, &second);
    incremental.scan(&mut db);
    assert_eq!(db.codex_cache(&id).unwrap(), expected);

    let observed: Vec<_> = expected.iter().map(|entry| {
        (entry.call.tokens.cache_read_tokens(), entry.comparable, entry.dropped, entry.context.rolled_back)
    }).collect();
    assert_eq!(observed, [
        (Some(40_000), false, None, false),
        (Some(29_000), false, None, true),
        (Some(18_000), true, Some(11_000), false),
    ]);
}

#[test]
fn codex_cache_observations_leave_usage_timestamp_fallback_unchanged() {
    let home = Home::new();
    let native = u_main();
    let path = home.rollout(&native);
    let (head, _) = CACHE_ROLLOUT.split_once('\n').unwrap();
    let timestamp = "2026-10-10T04:00:01Z";
    let context = serde_json::json!({"timestamp": timestamp, "type": "turn_context", "payload": {"model": "model-a"}});
    let nested = serde_json::json!({"timestamp": "2026-10-10T05:00:01Z", "type": "event_msg", "payload": {"type": "compacted"}});
    let compact = serde_json::json!({"timestamp": "2026-10-10T06:00:01Z", "type": "compacted"});
    let rollback = serde_json::json!({"timestamp": "2026-10-10T07:00:01Z", "type": "event_msg", "payload": {"type": "thread_rolled_back", "num_turns": 1}});
    let usage = serde_json::json!({"type": "token_usage_record", "payload": {"thread_id": native, "response_id": "no-ts"}});
    std::fs::write(&path, format!("{head}\n{context}\n{nested}\n{compact}\n{rollback}\n{usage}\n")).unwrap();
    let mut db = home.open();
    home.scan(&mut db);
    assert_eq!(calls(&db, &native)[0].ts, ms(timestamp));
}

#[test]
fn codex_cache_matches_a_full_scan_at_every_byte_cut_between_records() {
    let whole = Home::new();
    std::fs::write(whole.rollout(&u_main()), CACHE_ROLLOUT).unwrap();
    let mut db = whole.open();
    whole.scan(&mut db);
    let id = SessionId::codex(u_main());
    let expected = db.codex_cache(&id).unwrap();
    assert_eq!(expected.iter().filter(|entry| entry.dropped.is_some()).count(), 1);

    for (cut, _) in CACHE_ROLLOUT.match_indices('\n').filter(|(cut, _)| cut + 1 < CACHE_ROLLOUT.len()) {
        // Include the beginning of the next JSON record, which must wait for its newline.
        let cut = cut + 2;
        let split = Home::new();
        let path = split.rollout(id.native());
        std::fs::write(&path, &CACHE_ROLLOUT[..cut]).unwrap();
        let mut db = split.open();
        split.scan(&mut db);
        append(&path, &CACHE_ROLLOUT[cut..]);
        split.scan(&mut db);
        let read = Db::open_read_only(&split.sb.db_path()).unwrap();
        assert_eq!(read.codex_cache(&id).unwrap(), expected, "cut at byte {cut}");
    }
}

#[test]
fn codex_cache_parent_stays_the_same_when_a_child_moves_or_is_deleted() {
    let home = Home::new();
    let parent = SessionId::codex(u_main());
    let child = SessionId::codex(u_edgeless());
    std::fs::write(home.rollout(parent.native()), CACHE_ROLLOUT).unwrap();
    let path = home.rollout(child.native());
    std::fs::write(&path, CACHE_ROLLOUT.replace(parent.native(), child.native())).unwrap();
    let mut db = home.open();
    home.scan(&mut db);
    let expected = db.codex_cache(&parent).unwrap();
    assert_eq!(expected.iter().filter(|entry| entry.dropped.is_some()).count(), 1);
    assert!(db.codex_cache(&child).unwrap().iter().any(|entry| entry.dropped.is_some()));

    let state = home.state();
    state.execute("INSERT INTO thread_spawn_edges VALUES (?1, ?2, 'open')", [parent.native(), child.native()]).unwrap();
    home.scan(&mut db);
    assert_eq!(db.codex_cache(&parent).unwrap(), expected);
    let child_cache = db.codex_cache(&child).unwrap();
    assert_eq!(child_cache.len(), expected.len());
    assert!(child_cache.iter().all(|entry| !entry.comparable && entry.dropped.is_none()));
    assert_eq!(db.codex_counted_calls(&parent).unwrap().len(), expected.len() * 2);

    state.execute("DELETE FROM thread_spawn_edges WHERE child_thread_id = ?1", [child.native()]).unwrap();
    state.execute("DELETE FROM threads WHERE id = ?1", [child.native()]).unwrap();
    std::fs::remove_file(path).unwrap();
    home.scan(&mut db);
    assert_eq!(db.codex_cache(&parent).unwrap(), expected);
    assert_eq!(db.codex_counted_calls(&parent).unwrap().len(), expected.len() * 2);
    assert!(db.codex_cache(&child).unwrap().is_empty());
}

fn call<'a>(all: &'a [CodexCall], response: &str) -> &'a CodexCall {
    all.iter().find(|c| c.response_id == response).unwrap_or_else(|| panic!("no call {response}"))
}

type LedgerCall = (String, String, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>, i64, Option<String>);

/// Every call the ledger has: thread, response, the five parts as written, time, model.
fn ledger_calls(ledger: &Connection) -> Vec<LedgerCall> {
    ledger
        .prepare("SELECT thread_id, response_id, input, cached, cache_write, output, reasoning, ts, model FROM responses ORDER BY 1, 2")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

type Hour = (String, i64, String, bool, i64, i64, i64, i64, i64, i64, i64);

/// The ledger's hourly rows: owner, hour, model, sub, responses, input, cache read, cache write,
/// output, reasoning, unsplit.
fn ledger_hours(ledger: &Connection) -> Vec<Hour> {
    ledger
        .prepare(
            "SELECT owner_id, hour, model, sub, responses, input, cache_read, cache_write, output, reasoning, unsplit
             FROM usage_hourly ORDER BY 1, 2, 3, 4",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn hour_of(iso: &str) -> i64 {
    ms(iso) / 3_600_000
}

fn hour(owner: &str, iso: &str, model: &str, sub: bool, n: [i64; 7]) -> Hour {
    (owner.to_string(), hour_of(iso), model.to_string(), sub, n[0], n[1], n[2], n[3], n[4], n[5], n[6])
}

fn hours_of(all: &[Hour], owner: &str) -> Vec<Hour> {
    all.iter().filter(|h| h.0 == owner).cloned().collect()
}

/// A `token_usage_record` line and the `token_count` after it, as Codex writes them.
fn record_lines(thread: &str, session: &str, turn: &str, response: &str, ts: &str, t: [u64; 5]) -> String {
    let usage = serde_json::json!({
        "input_tokens": t[0], "cached_input_tokens": t[1], "cache_write_input_tokens": t[2],
        "output_tokens": t[3], "reasoning_output_tokens": t[4], "total_tokens": t[0] + t[3],
    });
    let record = serde_json::json!({"timestamp": ts, "ordinal": 900, "type": "token_usage_record", "payload": {
        "thread_id": thread, "turn_id": turn, "session_id": session, "root_turn_id": turn, "response_id": response,
        "usage": usage, "turn_token_usage": usage, "thread_token_usage": usage,
    }});
    let count = serde_json::json!({"timestamp": ts, "ordinal": 901, "type": "event_msg", "payload": {"type": "token_count",
        "info": {"total_token_usage": usage, "last_token_usage": usage, "model_context_window": 258400}}});
    format!("{record}\n{count}\n")
}

// ---- what each call is ---------------------------------------------------------------------

/// The plan's example and the rest of U_MAIN: normal input = input − cache read − cache write,
/// the output with its reasoning in it; a field the record lacks stays unknown, apart from an
/// explicit 0; parts that contradict each other are kept as written and not split. The index and
/// the ledger keep the same.
#[test]
fn each_call_is_split_as_the_plan_counts_it_and_missing_parts_stay_missing() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let main = calls(&db, &u_main());
    let responses: Vec<&str> = main.iter().map(|c| c.response_id.as_str()).collect();
    assert_eq!(responses, ["resp_m1", "resp_m2", "resp_m3", "resp_m4", "resp_m5", "resp_m6", "resp_m7", "resp_m8"]);
    let m1 = call(&main, "resp_m1");
    assert_eq!(m1.tokens, tokens(1000, 600, 100, 200, 80));
    assert_eq!(m1.tokens.normal_input(), Some(300), "1000 − 600 − 100");
    assert!(m1.tokens.splits());
    let m5 = call(&main, "resp_m5");
    assert_eq!((m5.tokens.cached, m5.tokens.cache_write, m5.tokens.normal_input()), (Some(0), Some(0), Some(3000)));
    let m7 = call(&main, "resp_m7");
    assert_eq!((m7.tokens.input, m7.tokens.cached, m7.tokens.cache_write, m7.tokens.reasoning), (Some(500), Some(0), None, None));
    assert!(!m7.tokens.splits(), "no cache write written: the input does not split");
    let m8 = call(&main, "resp_m8");
    assert_eq!(m8.tokens, tokens(100, 90, 20, 10, 30), "kept as written");
    assert!(!m8.tokens.splits(), "90 + 20 read and written out of 100");
    assert_eq!(m8.tokens.normal_input(), None);

    let ledger = ledger_calls(&h.ledger());
    let row = |response: &str| ledger.iter().find(|c| c.1 == response).unwrap().clone();
    assert_eq!(row("resp_m1"), (u_main(), "resp_m1".into(), Some(1000), Some(600), Some(100), Some(200), Some(80), ms("2026-10-10T03:59:00Z"), Some("gpt-6.2-sol".into())));
    let m7 = row("resp_m7");
    assert_eq!((m7.2, m7.3, m7.4, m7.5, m7.6), (Some(500), Some(0), None, Some(20), None), "NULL is not 0");

    // the session row: the split parts, and the raw input of the calls that do not split
    let s = db.session(&SessionId::codex(&u_main())).unwrap().unwrap();
    assert_eq!(s.tokens_in, 300 + 300 + 500 + 500 + 3000 + 200 + 500 + 100);
    assert_eq!(s.tokens_cache_read, 600 + 600 + 1500 + 2000 + 2900);
    assert_eq!(s.tokens_cache_write, 200);
    assert_eq!(s.tokens_out, 200 + 200 + 300 + 100 + 50 + 60 + 20 + 10);
    assert!(s.cost_usd.is_some(), "known buckets are priced");
    assert_eq!((s.context_tokens, s.context_peak, s.context_model.as_deref()), (Some(100), Some(3100), Some("gpt-6-astra")));
    assert_eq!(s.usage_owner, None, "counted under itself");
}

/// Where each call is in its thread and its turn, its window and whether the token_count after it
/// told the same usage: what the cache diagnostics and Ctx read later, without the rollout.
#[test]
fn each_call_keeps_its_place_in_the_turn_its_window_and_its_check() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let main = calls(&db, &u_main());
    let places: Vec<(u32, Option<&str>, Option<u32>, Option<u64>, Option<bool>)> =
        main.iter().map(|c| (c.seq, c.turn_id.as_deref(), c.turn_seq, c.window, c.matched)).collect();
    assert_eq!(
        places,
        [
            (0, Some("t1"), Some(0), Some(258400), Some(true)),
            (1, Some("t1"), Some(1), Some(258400), Some(true)),
            (2, Some("t2"), Some(0), Some(258400), Some(true)),
            (3, Some("t2"), Some(1), Some(258400), Some(true)),
            (4, Some("t3"), Some(0), Some(258400), Some(true)),
            (5, Some("t3"), Some(1), Some(475000), Some(true)),
            (6, Some("t3"), Some(2), Some(475000), Some(true)),
            (7, Some("t3"), Some(3), Some(475000), Some(true)),
        ]
    );
    assert_eq!(call(&main, "resp_m1").ordinal, Some(3));
    assert_eq!(call(&main, "resp_m1").session_id.as_deref(), Some(u_main().as_str()));
    assert_eq!(call(&main, "resp_m1").thread_id, u_main());
}

/// Two calls of the very same tokens are two calls (U_MAIN's m1 and m2, and the first calls of
/// two forks of U_MAIN with the same inherited totals); a record written again, rescans and a
/// rebuild count each response once.
#[test]
fn two_calls_with_the_same_tokens_are_both_counted_and_a_response_read_again_once() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let main = calls(&db, &u_main());
    assert_eq!(call(&main, "resp_m1").tokens, call(&main, "resp_m2").tokens);
    assert_eq!(main.len(), 8, "the replayed record of m1 is not a ninth call");
    assert_eq!(calls(&db, &u_fork())[0].tokens, calls(&db, &u_fork2())[0].tokens);
    let ledger = ledger_calls(&h.ledger());
    let hours = ledger_hours(&h.ledger());
    assert_eq!(ledger.len(), CALLS);
    assert_eq!(hours.iter().map(|h| h.4).sum::<i64>(), CALLS as i64, "each call in one hourly row");
    let rescan = h.scan(&mut db);
    assert_eq!((rescan.usage.full, rescan.usage.appended, rescan.usage.calls), (0, 0, 0), "nothing changed: {:?}", rescan.usage);
    h.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(ledger_calls(&h.ledger()), ledger);
    assert_eq!(ledger_hours(&h.ledger()), hours);
    assert_eq!(calls(&db, &u_main()), main);
}

/// A call just before 04:00 and one just after count on their own usage days, and each in its
/// own hour (UTC here).
#[test]
fn calls_either_side_of_four_count_on_their_own_usage_day_and_hour() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let hours = hours_of(&ledger_hours(&h.ledger()), &u_main());
    assert_eq!(
        hours,
        [
            hour(&u_main(), "2026-10-10T03:00:00Z", "gpt-6.2-sol", false, [2, 600, 1200, 200, 400, 160, 0]),
            hour(&u_main(), "2026-10-10T04:00:00Z", "gpt-6.1-sol", false, [1, 500, 2000, 0, 100, 40, 0]),
            hour(&u_main(), "2026-10-10T04:00:00Z", "gpt-6.2-sol", false, [1, 500, 1500, 0, 300, 0, 0]),
            hour(&u_main(), "2026-10-10T05:00:00Z", "gpt-6-astra", false, [3, 800, 2900, 0, 90, 40, 2]),
            hour(&u_main(), "2026-10-10T05:00:00Z", "gpt-6.1-sol", false, [1, 3000, 0, 0, 50, 0, 0]),
        ]
    );
    let mut codex = CodexUsageData::default();
    codex.replace_all(db.codex_ledger_usage(Some(&[SessionId::codex(&u_main())])).unwrap().unwrap());
    let day = |d: &str| {
        let day = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap();
        Span { from_ms: usage::day_start_ms(day, &chrono::Utc), until_ms: usage::day_start_ms(day.succ_opt().unwrap(), &chrono::Utc) }
    };
    assert_eq!(usage::usage_day(ms("2026-10-10T03:59:59Z"), &chrono::Utc).to_string(), "2026-10-09");
    let before = codex.totals(day("2026-10-09"));
    assert_eq!((before.responses, before.input, before.cache_read, before.output), (2, 600, 1200, 400));
    let after = codex.totals(day("2026-10-10"));
    assert_eq!((after.responses, after.input, after.unsplit), (6, 500 + 500 + 3000 + 800, 2));
}

/// A call's model: its turn's latest turn_context before it (the model can change within a
/// turn), else the latest turn_context before it, else the state database's model of the thread,
/// else not known, its tokens and time kept all the same.
#[test]
fn a_call_takes_its_turn_s_model_then_the_previous_turn_s_then_the_state_database_s() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let main = calls(&db, &u_main());
    let model = |c: &CodexCall| (c.model.clone(), c.model_from);
    assert_eq!(model(call(&main, "resp_m3")), (Some("gpt-6.2-sol".into()), ModelSource::Turn));
    assert_eq!(model(call(&main, "resp_m4")), (Some("gpt-6.1-sol".into()), ModelSource::Turn), "changed within t2");
    assert_eq!(model(call(&main, "resp_m5")), (Some("gpt-6.1-sol".into()), ModelSource::Previous), "before t3's turn_context");
    assert_eq!(model(call(&main, "resp_m6")), (Some("gpt-6-astra".into()), ModelSource::Turn));
    let state = calls(&db, &u_state());
    assert_eq!(model(call(&state, "resp_s1")), (Some("gpt-6.2-astra".into()), ModelSource::State));
    assert_eq!(model(call(&state, "resp_s2")), (Some("gpt-6.1-terra".into()), ModelSource::Turn));
    let unknown = calls(&db, &u_unknown());
    assert_eq!(model(&unknown[0]), (None, ModelSource::Unknown));
    assert_eq!((unknown[0].tokens.clone(), unknown[0].ts), (tokens(700, 0, 0, 70, 0), ms("2026-10-10T07:01:00Z")));
    let hours = hours_of(&ledger_hours(&h.ledger()), &u_unknown());
    assert_eq!(hours, [hour(&u_unknown(), "2026-10-10T07:00:00Z", "", false, [1, 700, 0, 0, 70, 0, 0])]);
}

// ---- whose usage it is -----------------------------------------------------------------------

/// A subagent's calls (its records' session_id is the parent, as the spawn edge says) count under
/// the parent once: the parent's totals hold them, the child's row shows its own and says where
/// they are counted, and the ledger's hours count every call once, the child's as sub rows.
#[test]
fn a_subagent_s_calls_count_under_its_parent_once_and_its_row_keeps_its_own() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let parent = db.session(&SessionId::codex(&u_parent())).unwrap().unwrap();
    assert_eq!((parent.tokens_in, parent.tokens_cache_read, parent.tokens_out), (1000 + 200 + 800 + 200, 1000 + 700, 100 + 120 + 80 + 90));
    let child = db.session(&SessionId::codex(&u_child())).unwrap().unwrap();
    assert_eq!(child.usage_owner, Some(SessionId::codex(&u_parent())));
    assert_eq!((child.tokens_in, child.tokens_cache_read, child.tokens_out), (800 + 200, 700, 80 + 90), "its own");
    let own: Vec<String> = calls(&db, &u_child()).into_iter().map(|c| c.response_id).collect();
    assert_eq!(own, ["resp_c1", "resp_c2"]);
    let counted: Vec<String> = db.codex_counted_calls(&SessionId::codex(&u_parent())).unwrap().into_iter().map(|c| c.response_id).collect();
    assert_eq!(counted, ["resp_p1", "resp_c1", "resp_p2", "resp_c2"], "by time");
    let hours = ledger_hours(&h.ledger());
    assert_eq!(
        hours_of(&hours, &u_parent()),
        [
            hour(&u_parent(), "2026-10-11T09:00:00Z", "gpt-6-astra", true, [1, 800, 0, 0, 80, 0, 0]),
            hour(&u_parent(), "2026-10-11T09:00:00Z", "gpt-6.2-sol", false, [2, 1200, 1000, 0, 220, 0, 0]),
            hour(&u_parent(), "2026-10-11T10:00:00Z", "gpt-6-astra", true, [1, 200, 700, 0, 90, 0, 0]),
        ]
    );
    assert!(hours_of(&hours, &u_child()).is_empty(), "nothing counted under the child");
    // the session table adds up the rows counted under themselves: each call once
    let rows = db.list_sessions(&ListFilter { provider: Some(Provider::Codex), ..Default::default() }).unwrap();
    let table: u64 = rows.iter().filter(|s| s.usage_owner.is_none()).map(|s| s.tokens_in).sum();
    let all: u64 = hours.iter().map(|h| h.5 as u64).sum();
    assert_eq!(table, all);
}

/// A subagent whose parent the state database does not have yet keeps its usage; once the parent
/// turns up, only that subagent's hours and the parent's change.
#[test]
fn a_parent_seen_late_moves_only_its_subagent_s_calls_and_hours() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let before = ledger_hours(&h.ledger());
    assert_eq!(hours_of(&before, &u_waits()), [hour(&u_waits(), "2026-10-12T08:00:00Z", "gpt-6-astra", false, [1, 600, 0, 0, 60, 0, 0])]);
    assert_eq!(db.session(&SessionId::codex(&u_waits())).unwrap().unwrap().usage_owner, None);
    h.add_to_state(&u_late(), &u_parent());
    h.scan(&mut db);
    let after = ledger_hours(&h.ledger());
    assert!(hours_of(&after, &u_waits()).is_empty());
    assert_eq!(
        hours_of(&after, &u_late()),
        [
            hour(&u_late(), "2026-10-12T07:00:00Z", "gpt-6.2-sol", false, [1, 300, 0, 0, 30, 0, 0]),
            hour(&u_late(), "2026-10-12T08:00:00Z", "gpt-6-astra", true, [1, 600, 0, 0, 60, 0, 0]),
        ]
    );
    let others = |hours: &[Hour]| hours.iter().filter(|h| h.0 != u_waits() && h.0 != u_late()).cloned().collect::<Vec<_>>();
    assert_eq!(others(&after), others(&before), "no other hour moved");
    assert_eq!(db.session(&SessionId::codex(&u_waits())).unwrap().unwrap().usage_owner, Some(SessionId::codex(&u_late())));
    assert_eq!(db.session(&SessionId::codex(&u_late())).unwrap().unwrap().tokens_in, 300 + 600);
}

#[test]
fn a_child_append_refreshes_its_existing_parent() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let parent = SessionId::codex(u_parent());
    let child = SessionId::codex(u_child());
    let before = db.session(&parent).unwrap().unwrap().tokens_out;
    let packed = h.rollout(&u_child());
    let mut bytes = zstd::decode_all(std::fs::File::open(&packed).unwrap()).unwrap();
    bytes.extend(record_lines(&u_child(), &u_parent(), "ct2", "resp_c3", "2026-10-11T11:00:00.000Z", [50, 0, 0, 203, 0]).bytes());
    std::fs::write(&packed, zstd::encode_all(bytes.as_slice(), 3).unwrap()).unwrap();
    let change = h.scan(&mut db);
    assert_eq!((change.usage.appended, change.usage.calls, change.usage.regrouped), (1, 1, 0));
    assert_eq!(db.session(&child).unwrap().unwrap().tokens_out, 170 + 203);
    assert_eq!(db.session(&parent).unwrap().unwrap().tokens_out, before + 203);
    let counted: u64 = db.codex_counted_calls(&parent).unwrap().iter().filter_map(|c| c.tokens.output).sum();
    assert_eq!(counted, before + 203);
    assert_eq!(hours_of(&ledger_hours(&h.ledger()), parent.native()).iter().map(|h| h.8).sum::<i64>(), counted as i64);
    assert!(!h.scan(&mut db).usage.changed());
    assert_eq!(db.session(&parent).unwrap().unwrap().tokens_out, counted);
}

#[test]
fn a_deleted_child_still_counts_once_in_its_parent_cost_and_comparison() {
    let h = Home::new();
    let mut db = h.open();
    let parent = SessionId::codex(u_parent());
    let child = SessionId::codex(u_child());
    h.scan(&mut db);
    let before = db.codex_counted_calls(&parent).unwrap();
    assert_eq!(before.len(), 4);
    assert_eq!(before.iter().filter(|call| call.thread_id == child.native()).count(), 2);
    let expected = agent_session_core::cost::compare_codex(&before, "gpt-6.2-astra").unwrap();
    let check = |db: &Db, stage| {
        assert!(db.session(&child).unwrap().is_none(), "{stage}");
        let row = db.session(&parent).unwrap().unwrap();
        let calls = db.codex_counted_calls(&parent).unwrap();
        assert_eq!(calls, before, "{stage}: compare sees the same unique calls and providers");
        assert_eq!(agent_session_core::cost::compare_codex(&calls, "gpt-6.2-astra").unwrap(), expected, "{stage}");
        let ledger = db.codex_ledger_usage(Some(std::slice::from_ref(&parent))).unwrap().unwrap();
        let cost = row.codex_usage.unwrap().cost;
        let mut totals = agent_session_core::model::CodexTotals::default();
        for hour in &ledger[0].hours {
            totals.add(hour.totals);
        }
        assert_eq!((cost.complete, cost.partial, cost.unknown), (4, 0, 0), "{stage}");
        assert_eq!(cost.complete, totals.responses, "{stage}");
        assert!((row.cost_usd.unwrap() - totals.cost.complete_usd().unwrap()).abs() < 1e-12, "{stage}");
        assert_eq!((row.context_tokens, row.context_peak), (Some(1200), Some(1200)), "{stage}");
    };

    let state = h.state();
    state.execute("DELETE FROM thread_spawn_edges WHERE child_thread_id = ?1", [child.native()]).unwrap();
    state.execute("DELETE FROM threads WHERE id = ?1", [child.native()]).unwrap();
    let path = h.rollout(child.native());
    let original = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    h.scan(&mut db);
    check(&db, "incremental");
    let read_only = Db::open_read_only(&h.sb.db_path()).unwrap();
    assert_eq!(read_only.codex_counted_calls(&parent).unwrap(), before);
    assert_eq!(h.scan(&mut db).usage.retained_updated, 0, "unchanged scan");
    let mut second = h.open_at("second.sqlite");
    h.scan(&mut second);
    check(&second, "second index");
    h.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    check(&db, "rebuild");

    std::fs::write(path, original).unwrap();
    h.add_to_state(child.native(), parent.native());
    h.scan(&mut db);
    assert!(db.session(&child).unwrap().is_some());
    assert_eq!(db.codex_counted_calls(&parent).unwrap(), before, "the restored child counts once");
}

#[test]
fn an_incremental_usage_update_removes_an_owner_that_lost_its_last_hour() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let waits = SessionId::codex(u_waits());
    let late = SessionId::codex(u_late());
    let mut incremental = CodexUsageData::default();
    incremental.replace_all(db.codex_ledger_usage(None).unwrap().unwrap());
    assert!(incremental.sessions.contains_key(waits.native()));
    h.add_to_state(late.native(), &u_parent());
    h.scan(&mut db);
    db.delete_session(&waits).unwrap();
    incremental.apply(db.codex_ledger_usage(Some(&[waits, late])).unwrap().unwrap());
    let mut full = CodexUsageData::default();
    full.replace_all(db.codex_ledger_usage(None).unwrap().unwrap());
    let span = Span { from_ms: ms("2026-10-12T07:00:00Z"), until_ms: ms("2026-10-12T09:00:00Z") };
    assert_eq!((full.totals(span).responses, full.totals(span).input), (2, 900));
    assert_eq!(incremental.totals(span), full.totals(span));
    assert_eq!(incremental.sessions, full.sessions);
}

#[test]
fn a_foreign_record_cannot_claim_usage_or_consume_a_local_response_key() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let path = h.rollout(&u_state());
    let before = ledger_calls(&h.ledger());
    let check_for = |db: &Db| db.codex_usage_checks().unwrap().into_iter().find(|(id, _)| id == &u_state()).unwrap().1;
    let mut expected_check = check_for(&db);
    let foreign = record_lines(&u_parent(), &u_parent(), "pt1", "resp_p1", "2026-10-11T11:00:00.000Z", [1000, 0, 0, 100, 0]);
    append(&path, &foreign);
    let count = calls(&db, &u_state()).len();
    h.scan(&mut db);
    expected_check.foreign += 1;
    assert_eq!(check_for(&db), expected_check);
    assert_eq!(calls(&db, &u_state()).len(), count);
    assert_eq!(ledger_calls(&h.ledger()), before);
    assert_eq!(db.session(&SessionId::codex(u_state())).unwrap().unwrap().usage_owner, None);
    let local = record_lines(&u_state(), &u_state(), "new", "resp_p1", "2026-10-11T12:00:00.000Z", [50, 0, 0, 5, 0]);
    append(&path, &local);
    h.scan(&mut db);
    let own = calls(&db, &u_state());
    let local = own.last().unwrap();
    assert_eq!((&local.tokens, local.seq, local.turn_seq), (&tokens(50, 0, 0, 5, 0), count as u32, Some(0)));
    assert_eq!(ledger_calls(&h.ledger()).len(), before.len() + 1);
    let check = check_for(&db);
    assert_eq!((check.foreign, check.repeated), (1, 0));
    assert_eq!(check.counted.output, Some(own.iter().filter_map(|c| c.tokens.output).sum()));
}

/// A thread nothing says is a subagent keeps its own usage; when the relation turns up (a spawn
/// edge), its calls go under the parent.
#[test]
fn a_relation_that_turns_up_later_regroups_the_calls() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    assert_eq!(db.session(&SessionId::codex(&u_edgeless())).unwrap().unwrap().usage_owner, None);
    let before = ledger_hours(&h.ledger());
    assert_eq!(hours_of(&before, &u_edgeless()).len(), 1);
    h.state().execute("INSERT INTO thread_spawn_edges VALUES (?1, ?2, 'open')", [u_parent(), u_edgeless()]).unwrap();
    h.scan(&mut db);
    let after = ledger_hours(&h.ledger());
    assert!(hours_of(&after, &u_edgeless()).is_empty());
    assert_eq!(
        hours_of(&after, &u_parent())[0],
        hour(&u_parent(), "2026-10-11T09:00:00Z", "gpt-6-astra", true, [2, 1000, 0, 0, 100, 0, 0]),
        "c1 and e1"
    );
    assert_eq!(db.session(&SessionId::codex(&u_edgeless())).unwrap().unwrap().usage_owner, Some(SessionId::codex(&u_parent())));
}

/// A fork's records count from its parent's totals on; only each response's own usage counts, and
/// its totals agree with the difference of the counts Codex kept.
#[test]
fn a_fork_counts_its_own_usage_and_agrees_with_the_difference_of_codex_s_totals() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let fork = db.session(&SessionId::codex(&u_fork())).unwrap().unwrap();
    assert_eq!((fork.tokens_in, fork.tokens_cache_read, fork.tokens_out), (500 + 200, 3500 + 4000, 150));
    let checks: BTreeMap<String, _> = db.codex_usage_checks().unwrap().into_iter().collect();
    let check = &checks[&u_fork()];
    assert_eq!(check.counted, tokens(8200, 7500, 0, 150, 0), "f1 + f2");
    assert_eq!(check.agrees, Some(true), "{check:?}");
    assert!(check.inherited.as_ref().and_then(|t| t.input).unwrap() > 13_000, "U_MAIN's totals");
    assert_eq!(checks[&u_main()].agrees, Some(true));
    assert_eq!(checks.values().filter(|c| c.agrees == Some(false)).count(), 0);
}

// ---- reading on --------------------------------------------------------------------------

/// A record still being written (no newline yet) waits; the next scan reads it once it is whole.
#[test]
fn only_newline_complete_records_are_read_and_the_rest_waits() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let path = h.rollout(&u_parent());
    let p3 = record_lines(&u_parent(), &u_parent(), "pt2", "resp_p3", "2026-10-11T11:00:00.000Z", [50, 0, 0, 5, 0]);
    let p4 = record_lines(&u_parent(), &u_parent(), "pt2", "resp_p4", "2026-10-11T11:05:00.000Z", [60, 0, 0, 6, 0]);
    let (first, rest) = p4.split_at(40);
    append(&path, &format!("{p3}{first}"));
    let report = h.scan(&mut db);
    assert_eq!((report.usage.appended, report.usage.full, report.usage.calls), (1, 0, 1), "{:?}", report.usage);
    assert_eq!(calls(&db, &u_parent()).len(), 3);
    append(&path, rest);
    let report = h.scan(&mut db);
    assert_eq!((report.usage.appended, report.usage.calls), (1, 1));
    let all = calls(&db, &u_parent());
    assert_eq!(all.iter().map(|c| (c.response_id.as_str(), c.seq, c.turn_seq)).collect::<Vec<_>>(),
        [("resp_p1", 0, Some(0)), ("resp_p2", 1, Some(1)), ("resp_p3", 2, Some(0)), ("resp_p4", 3, Some(1))]);
    assert_eq!(ledger_calls(&h.ledger()).len(), CALLS + 2);
}

/// A rollout replaced by one of the same length, cut short, or written anew as another file (a
/// new inode) is read again from the start. The ledger keeps every response it was told.
#[test]
fn a_replaced_truncated_or_recreated_rollout_is_read_again() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let path = h.rollout(&u_parent());
    // the same length, another number
    let text = std::fs::read_to_string(&path).unwrap();
    let changed = text.replacen(r#""response_id":"resp_p2","usage":{"input_tokens":1200"#, r#""response_id":"resp_p2","usage":{"input_tokens":1300"#, 1);
    assert_eq!((changed.len(), changed != text), (text.len(), true));
    std::fs::write(&path, &changed).unwrap();
    set_mtime(&path, ms("2026-10-20T00:00:00Z"));
    let report = h.scan(&mut db);
    assert_eq!((report.usage.full, report.usage.appended), (1, 0), "{:?}", report.usage);
    assert_eq!(call(&calls(&db, &u_parent()), "resp_p2").tokens.input, Some(1300));
    let ledger = ledger_calls(&h.ledger());
    assert_eq!(ledger.iter().find(|c| c.1 == "resp_p2").unwrap().2, Some(1300));
    assert_eq!(ledger.len(), CALLS);
    // cut short: the index has what is left, the ledger every response
    let first: String = changed.lines().take(5).map(|l| format!("{l}\n")).collect();
    std::fs::write(&path, &first).unwrap();
    let report = h.scan(&mut db);
    assert_eq!(report.usage.full, 1);
    assert_eq!(calls(&db, &u_parent()).iter().map(|c| c.response_id.as_str()).collect::<Vec<_>>(), ["resp_p1"]);
    assert_eq!(ledger_calls(&h.ledger()).len(), CALLS, "the ledger forgets nothing");
    // the whole file again, as another file put in its place
    let copy = h.sb.tmp.path().join("copy.jsonl");
    std::fs::write(&copy, &changed).unwrap();
    std::fs::rename(&copy, &path).unwrap();
    let report = h.scan(&mut db);
    assert_eq!(report.usage.full, 1, "a new inode");
    assert_eq!(calls(&db, &u_parent()).len(), 2);
    assert_eq!(ledger_calls(&h.ledger()).len(), CALLS);
}

fn compress(path: &Path, bytes: &[u8]) -> PathBuf {
    let zst = PathBuf::from(format!("{}.zst", path.display()));
    std::fs::write(&zst, zstd::encode_all(bytes, 3).unwrap()).unwrap();
    zst
}

#[test]
fn a_failed_resume_check_restarts_without_the_previous_response_keys() {
    for packed in [false, true] {
        let h = Home::new();
        let mut db = h.open();
        h.scan(&mut db);
        let path = h.rollout(&u_main());
        let text = std::fs::read_to_string(&path).unwrap();
        let last = text.lines().last().unwrap();
        let changed = format!("{}{},\"rewrite\":true}}\n", &text[..text.len() - last.len() - 1], last.strip_suffix('}').unwrap());
        if packed {
            compress(&path, changed.as_bytes());
            std::fs::remove_file(&path).unwrap();
        } else {
            // Same inode and more bytes: the tail check, rather than the stamp, rejects it.
            std::fs::write(&path, &changed).unwrap();
        }
        let mut clean = h.open_at("clean.sqlite");
        h.scan(&mut clean);
        let report = h.scan(&mut db);
        assert_eq!((report.usage.full, report.usage.appended), (1, 0));
        let id = SessionId::codex(u_main());
        assert_eq!(db.codex_calls(&id).unwrap(), clean.codex_calls(&id).unwrap(), "compressed: {packed}");
        assert_eq!(db.codex_usage_checks().unwrap(), clean.codex_usage_checks().unwrap());
        let summary = |db: &Db| {
            let s = db.session(&id).unwrap().unwrap();
            (s.tokens_in, s.tokens_cache_read, s.tokens_cache_write, s.tokens_out, s.context_tokens, s.context_peak)
        };
        assert_eq!(summary(&db), summary(&clean));
        assert!(!h.scan(&mut db).usage.changed());
        assert_eq!(summary(&db), summary(&clean));
    }
}

#[test]
fn a_weaker_rollout_preserves_known_usage_on_reread_and_in_the_shared_ledger() {
    let h = Home::new();
    let mut first = h.open();
    h.scan(&mut first);
    let thread = u_parent();
    let before = call(&calls(&first, &thread), "resp_p1").clone();
    let hours = ledger_hours(&h.ledger());
    let path = h.rollout(&thread);
    let replacement = h.sb.tmp.path().join("replacement.jsonl");
    let text = std::fs::read_to_string(&path).unwrap();
    let weak = text.lines().filter(|line| !line.contains("\"type\":\"turn_context\"")).map(|line| {
        let mut record: serde_json::Value = serde_json::from_str(line).unwrap();
        if record["type"] == "token_usage_record" && record["payload"]["response_id"] == "resp_p1" {
            let usage = record["payload"]["usage"].as_object_mut().unwrap();
            usage.remove("output_tokens").unwrap();
            usage.remove("cached_input_tokens").unwrap();
            usage.insert("input_tokens".into(), 0.into());
        }
        format!("{record}\n")
    }).collect::<String>();
    std::fs::write(&replacement, weak).unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    h.state().execute("UPDATE threads SET model = 'state-fallback' WHERE id = ?1", [&thread]).unwrap();
    let compare_ledger = || {
        let ledger = CodexLedger::open(&codex_ledger_path(&h.sb.db_path())).unwrap();
        let got = ledger.calls(std::slice::from_ref(&thread)).unwrap();
        let got = call(&got, "resp_p1");
        assert_eq!(got.tokens, before.tokens);
        assert_eq!((&got.model, got.model_from), (&before.model, before.model_from));
        assert_eq!(ledger_hours(&h.ledger()), hours);
    };
    h.scan(&mut first);
    compare_ledger();
    let reread = calls(&first, &thread);
    let reread = call(&reread, "resp_p1");
    assert_eq!(reread.tokens, before.tokens);
    assert_eq!((&reread.model, reread.model_from), (&before.model, before.model_from));
    let mut second = h.open_at("second.sqlite");
    h.scan(&mut second);
    compare_ledger();
}

#[test]
fn equal_length_model_correction_reaches_both_indexes_and_the_ledger_without_salvage_rollback() {
    let h = Home::new();
    let mut hot = h.open();
    h.scan(&mut hot);
    let native = u_parent();
    let before = calls(&hot, &native);
    let mut backup = h.open_at("before.sqlite");
    h.scan(&mut backup);
    let path = h.rollout(&native);
    let old = std::fs::read_to_string(&path).unwrap();
    let new = old.replace(r#""model":"gpt-6.2-sol""#, r#""model":"gpt-6.1-sol""#);
    assert_eq!(old.len(), new.len());
    assert_ne!(old, new);
    std::fs::write(&path, new).unwrap();
    set_mtime(&path, ms("2026-10-21T00:00:00Z"));
    h.scan(&mut hot);
    h.scan(&mut hot);
    let mut second = h.open_at("second.sqlite");
    h.scan(&mut second);
    let cold_dir = h.sb.tmp.path().join("independent");
    std::fs::create_dir(&cold_dir).unwrap();
    let cold_path = cold_dir.join("fresh.sqlite");
    let mut cold = Db::open(&cold_path).unwrap();
    h.scan(&mut cold);
    let updated = calls(&cold, &native);
    for (old, new) in before.iter().zip(&updated) {
        assert_eq!(old.response_id, new.response_id);
        assert_eq!(old.tokens, new.tokens);
        assert_eq!(new.model.as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(new.model_from, ModelSource::Turn);
    }
    assert_eq!(calls(&hot, &native), updated, "warm index");
    assert_eq!(calls(&second, &native), updated, "second entry point");

    let ledger = CodexLedger::open(&codex_ledger_path(&h.sb.db_path())).unwrap();
    ledger.salvage_from(backup.conn()).unwrap();
    assert!(ledger.calls(std::slice::from_ref(&native)).unwrap().iter().all(|c| c.model.as_deref() == Some("gpt-6.1-sol")));
    let cold_ledger = Connection::open(codex_ledger_path(&cold_path)).unwrap();
    let hours = ledger_hours(&h.ledger());
    assert_eq!(hours_of(&hours, &native), hours_of(&ledger_hours(&cold_ledger), &native));
    assert!(hours_of(&hours, &native).iter().all(|h| h.3 || h.2 == "gpt-6.1-sol"));
}

#[test]
fn codex_session_cost_is_partial_and_context_uses_the_last_own_call() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let session = db.session(&SessionId::codex(u_main())).unwrap().unwrap();
    assert!(session.cost_usd.is_some(), "published buckets still count");
    let catalog = agent_session_core::claude::model_catalog::ModelCatalog::default();
    assert_eq!(session.context_ratio(&catalog), Some(100.0 / 475_000.0));
    assert_eq!(session.context_peak, Some(3100));
    let cost = session.codex_usage.unwrap();
    assert_eq!((cost.cost.complete, cost.cost.partial, cost.cost.unknown), (4, 4, 0));
    assert_eq!(cost.primary_model().unwrap().model.as_deref(), Some("gpt-6.2-sol"));
    let owner = db.codex_ledger_usage(Some(&[session.id])).unwrap().unwrap().pop().unwrap();
    let mut usage = CodexUsageData::default();
    usage.replace_all(vec![owner]);
    let hours = usage.totals(Span { from_ms: ms("2026-10-10T03:00:00Z"), until_ms: ms("2026-10-10T06:00:00Z") });
    assert!((hours.cost.estimated_usd.unwrap() - session.cost_usd.unwrap()).abs() < 1e-12);
    assert_eq!((hours.cost.complete, hours.cost.partial, hours.cost.unknown), (4, 4, 0));
}

#[test]
fn codex_hour_and_session_group_each_call_at_its_model_threshold() {
    use agent_session_core::pricing::PromptTier;
    let h = Home::new();
    let thread = u_parent();
    let path = h.rollout(&thread);
    let original = std::fs::read_to_string(&path).unwrap();
    let extra = [("under", 120_000), ("at", 272_000), ("over", 272_001)]
        .map(|(key, input)| record_lines(&thread, &thread, "pt1", key, "2026-10-11T09:01:00Z", [input, 0, 0, 1, 0]))
        .concat();
    std::fs::write(path, format!("{original}{extra}")).unwrap();
    let mut db = h.open();
    h.scan(&mut db);
    let id = SessionId::codex(thread);
    let session = db.session(&id).unwrap().unwrap();
    let sol = session.codex_usage.as_ref().unwrap().models.iter().find(|m| m.model.as_deref() == Some("gpt-6.2-sol")).unwrap();
    assert_eq!(sol.tiers[&PromptTier::Standard].responses, 4);
    assert_eq!(sol.tiers[&PromptTier::Long].responses, 1);
    let hours = db.codex_ledger_usage(Some(&[id])).unwrap().unwrap().pop().unwrap().hours;
    assert_eq!(hours.iter().find(|h| h.tier == PromptTier::Long).unwrap().totals.responses, 1);
    let standard = hours.iter().find(|h| h.tier == PromptTier::Standard && !h.sub).unwrap();
    assert_eq!(standard.totals.responses, 4);
}

#[test]
fn codex_prices_the_executing_provider_even_when_a_child_counts_under_an_openai_parent() {
    let h = Home::new();
    let mut db = h.open();
    let owner = SessionId::codex(u_parent());
    let child = u_child();
    h.scan(&mut db);
    let before = db.session(&owner).unwrap().unwrap().codex_usage.unwrap();
    h.state().execute("UPDATE threads SET model_provider = 'other' WHERE id = ?", [&child]).unwrap();
    h.scan(&mut db);
    let after = db.session(&owner).unwrap().unwrap().codex_usage.unwrap();
    let calls = db.codex_counted_calls(&owner).unwrap();
    let child_calls: Vec<_> = calls.iter().filter(|call| call.thread_id == child).collect();
    assert!(!child_calls.is_empty());
    assert!(child_calls.iter().all(|call| call.model_provider.as_deref() == Some("other")));
    assert_eq!(after.cost.unknown, before.cost.unknown + child_calls.len() as u64);
    assert!(after.cost.estimated_usd.unwrap() < before.cost.estimated_usd.unwrap());
    let ledger = db.codex_ledger_usage(Some(&[owner])).unwrap().unwrap().pop().unwrap();
    let child_hours: Vec<_> = ledger.hours.iter().filter(|hour| hour.sub).collect();
    assert!(!child_hours.is_empty());
    assert!(child_hours.iter().all(|hour| hour.model_provider.as_deref() == Some("other") && hour.totals.cost.estimated_usd.is_none()));
}

#[test]
fn codex_uses_rollout_provider_across_scans_when_state_has_no_provider() {
    let h = Home::new();
    let mut db = h.open();
    let native = u_parent();
    let id = SessionId::codex(&native);
    let state = h.state();
    for provider in ["", "", "other", ""] {
        state.execute("UPDATE threads SET model_provider = ? WHERE id = ?", [provider, &native]).unwrap();
        h.scan(&mut db);
        let actual = if provider.is_empty() { "openai" } else { provider };
        let calls = db.codex_calls(&id).unwrap();
        assert!(!calls.is_empty());
        assert!(calls.iter().all(|call| call.model_provider.as_deref() == Some(actual)), "state provider {provider:?}: {calls:?}");
        let ledger = db.codex_ledger_usage(Some(std::slice::from_ref(&id))).unwrap().unwrap().pop().unwrap();
        let parent_hours: Vec<_> = ledger.hours.iter().filter(|hour| !hour.sub).collect();
        assert!(!parent_hours.is_empty());
        assert!(parent_hours.iter().all(|hour| hour.model_provider.as_deref() == Some(actual)));
    }
}

#[test]
fn a_rollout_provider_survives_deletion_without_pricing_unknown_or_third_party_providers() {
    let h = Home::new();
    let mut db = h.open();
    let known = SessionId::codex(u_parent());
    let unknown = SessionId::codex(u_state());
    let third_party = SessionId::codex(u_main());
    let state = h.state();
    for (id, provider) in [(&known, ""), (&unknown, ""), (&third_party, "third-party")] {
        state.execute("UPDATE threads SET model_provider = ?1 WHERE id = ?2", [provider, id.native()]).unwrap();
    }
    let unknown_path = h.rollout(unknown.native());
    let bytes = std::fs::read_to_string(&unknown_path).unwrap();
    let redacted = bytes.replacen(r#""model_provider":"openai","#, "", 1);
    assert_ne!(bytes, redacted);
    std::fs::write(unknown_path, redacted).unwrap();
    h.scan(&mut db);
    let before = db.session(&known).unwrap().unwrap().codex_usage.unwrap().cost;
    assert_eq!((before.complete, before.partial, before.unknown), (4, 0, 0));
    let check = |db: &Db, stage| {
        for (id, provider, complete, unknown) in [(&known, Some("openai"), 4, 0), (&unknown, None, 0, 2), (&third_party, Some("third-party"), 0, 8)] {
            let row = db.session(id).unwrap().unwrap();
            assert_eq!(row.codex.unwrap().model_provider.as_deref(), provider, "{stage}: {id:?}");
            let calls = db.codex_calls(id).unwrap();
            assert!(!calls.is_empty());
            assert!(calls.iter().all(|call| call.model_provider.as_deref() == provider), "{stage}: {id:?}");
            let cost = row.codex_usage.unwrap().cost;
            assert_eq!((cost.complete, cost.partial, cost.unknown), (complete, 0, unknown), "{stage}: {id:?}");
            let ledger = db.codex_ledger_usage(Some(std::slice::from_ref(id))).unwrap().unwrap();
            let mut hours = agent_session_core::model::CodexTotals::default();
            for hour in &ledger[0].hours {
                hours.add(hour.totals);
            }
            assert_eq!((hours.cost.complete, hours.cost.unknown), (complete, unknown), "{stage}: {id:?}");
            if id == &known {
                assert_eq!(cost, before, "{stage}");
                assert!((cost.complete_usd().unwrap() - hours.cost.complete_usd().unwrap()).abs() < 1e-12, "{stage}");
            } else {
                assert_eq!((cost.estimated_usd, hours.cost.estimated_usd), (None, None), "{stage}: {id:?}");
            }
        }
    };
    check(&db, "rollout readable");
    std::fs::remove_file(h.rollout(known.native())).unwrap();
    h.scan(&mut db);
    check(&db, "rollout deleted");
    h.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    check(&db, "rebuilt");
    let mut second = h.open_at("provider-second.sqlite");
    h.scan(&mut second);
    check(&second, "second index");
}

#[test]
fn codex_context_falls_back_to_the_effective_catalog_window_and_refreshes_on_catalog_changes() {
    let h = Home::new();
    let native = u_parent();
    let path = h.rollout(&native);
    let original = std::fs::read_to_string(&path).unwrap();
    let no_window = original.lines().filter(|line| !line.contains(r#""type":"token_count""#)).collect::<Vec<_>>().join("\n");
    std::fs::write(path, format!("{no_window}\n")).unwrap();
    let mut db = h.open();
    let id = SessionId::codex(native);
    let empty = agent_session_core::claude::model_catalog::ModelCatalog::default();
    h.scan(&mut db);
    let row = db.session(&id).unwrap().unwrap();
    assert_eq!(row.context_tokens, Some(1200));
    assert_eq!(row.context_ratio(&empty), None);
    let catalog = h.root().join("models_cache.json");
    std::fs::write(&catalog, r#"{"models":[{"slug":"gpt-6.2-sol","context_window":4000,"effective_context_window_percent":95}]}"#).unwrap();
    h.scan(&mut db);
    assert_eq!(db.session(&id).unwrap().unwrap().context_ratio(&empty), Some(1200.0 / 3800.0));
    std::fs::write(&catalog, r#"{"models":[{"slug":"gpt-6.2-sol","context_window":4000}]}"#).unwrap();
    h.scan(&mut db);
    assert_eq!(db.session(&id).unwrap().unwrap().context_ratio(&empty), None);
}

/// A plain rollout read part way and then compressed (the same bytes, plus what was written
/// since) is read on from where the scan stopped, not again from the start; a compressed file
/// whose start differs from what was read is read again.
#[test]
fn a_rollout_compressed_after_a_partial_read_goes_on_from_its_offset() {
    let h = Home::new();
    let path = h.rollout(&u_parent());
    let whole = std::fs::read(&path).unwrap();
    let cut = whole.iter().enumerate().filter(|(_, b)| **b == b'\n').nth(4).unwrap().0 + 1;
    std::fs::write(&path, &whole[..cut]).unwrap();
    let mut db = h.open();
    h.scan(&mut db);
    assert_eq!(calls(&db, &u_parent()).len(), 1);
    compress(&path, &whole);
    std::fs::remove_file(&path).unwrap();
    let report = h.scan(&mut db);
    assert_eq!((report.usage.appended, report.usage.full, report.usage.calls), (1, 0, 1), "{:?}", report.usage);
    let fresh = {
        let other = Home::new();
        let mut db = other.open();
        other.scan(&mut db);
        calls(&db, &u_parent())
    };
    assert_eq!(calls(&db, &u_parent()), fresh);
    assert_eq!(ledger_calls(&h.ledger()).len(), CALLS);

    // the start changed under the compression: read from the start
    let zst = PathBuf::from(format!("{}.zst", path.display()));
    let text = String::from_utf8(whole.clone()).unwrap().replacen("resp_p1", "resp_px", 1);
    std::fs::write(&zst, zstd::encode_all(text.as_bytes(), 3).unwrap()).unwrap();
    let report = h.scan(&mut db);
    assert_eq!((report.usage.full, report.usage.appended), (1, 0));
    assert_eq!(calls(&db, &u_parent())[0].response_id, "resp_px");
}

/// Reading a rollout in two pieces at any line, the second piece from where the first stopped
/// (checking the end of the first; or, compressed, all of it), gives the calls of one read.
#[test]
fn reading_a_rollout_in_two_pieces_gives_the_calls_of_one_read() {
    let h = Home::new();
    let whole = std::fs::read(h.rollout(&u_main())).unwrap();
    let dir = h.sb.tmp.path().join("pieces");
    std::fs::create_dir_all(&dir).unwrap();
    let once = {
        let path = dir.join("whole.jsonl");
        std::fs::write(&path, &whole).unwrap();
        read_calls(&path, RolloutForm::Plain, &u_main(), Some("gpt-6.2-sol"), None, &HashSet::new()).unwrap()
    };
    assert_eq!(once.calls.len(), 8);
    let ends: Vec<usize> = whole.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1).collect();
    for (n, cut) in std::iter::once(0).chain(ends.iter().copied()).enumerate() {
        for compressed in [false, true] {
            let path = dir.join(format!("piece-{n}-{compressed}.jsonl"));
            std::fs::write(&path, &whole[..cut]).unwrap();
            let first = read_calls(&path, RolloutForm::Plain, &u_main(), Some("gpt-6.2-sol"), None, &HashSet::new()).unwrap();
            let known: HashSet<String> = first.calls.iter().map(|c| c.response_id.clone()).collect();
            let (path, form, check) = match compressed {
                false => {
                    append(&path, std::str::from_utf8(&whole[cut..]).unwrap());
                    (path, RolloutForm::Plain, Check::Tail)
                }
                true => (compress(&path, &whole), RolloutForm::Compressed, Check::Prefix),
            };
            let second = read_calls(&path, form, &u_main(), Some("gpt-6.2-sol"), Some((&first.end, check)), &known).unwrap();
            assert!(second.continued, "cut {n}, compressed {compressed}");
            let mut joined = first.calls.clone();
            for u in &second.updates {
                let c = joined.iter_mut().find(|c| c.response_id == u.response_id).unwrap();
                (c.window, c.matched) = (u.window, u.matched);
            }
            joined.extend(second.calls);
            assert_eq!(joined, once.calls, "cut {n}, compressed {compressed}");
            assert_eq!(second.end, once.end, "cut {n}, compressed {compressed}");
        }
    }
}

// ---- what is not per response --------------------------------------------------------------

/// A thread whose rollout has no per-response records, or that has no rollout, has the client's
/// own total apart, with where it came from; it is in no hour and no model. A thread with calls
/// has none.
#[test]
fn a_thread_without_per_response_records_has_the_client_s_total_apart() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let usage: BTreeMap<String, usage::CodexSessionUsage> =
        db.codex_ledger_usage(None).unwrap().unwrap().into_iter().map(|u| (u.id.clone(), u)).collect();
    for (id, total) in [(u_scalar(), 4321), (u_nofile(), 999)] {
        let u = &usage[&id];
        assert!(u.hours.is_empty(), "{id}");
        let client = u.client_total.as_ref().unwrap();
        assert_eq!((client.tokens, client.source), (total, ClientTotalSource::StateDatabase));
    }
    assert_eq!(usage[&u_main()].client_total, None);
    let mut codex = CodexUsageData::default();
    codex.replace_all(usage.into_values().collect());
    let all = codex.totals(Span { from_ms: 0, until_ms: i64::MAX / 2 });
    assert_eq!(all.responses, CALLS as u64);
    assert_eq!(codex.client_totals().iter().map(|(_, t)| t.tokens).sum::<u64>(), 4321 + 999);
}

/// The core gives each source's totals apart: Claude's as before, Codex's beside them.
#[test]
fn usage_totals_come_by_source() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let mut claude = UsageData::default();
    claude.replace_all(db.ledger_usage(None).unwrap().unwrap());
    let mut codex = CodexUsageData::default();
    codex.replace_all(db.codex_ledger_usage(None).unwrap().unwrap());
    let span = Span { from_ms: 0, until_ms: i64::MAX / 2 };
    let both = usage::source_totals(&claude, &codex, span);
    assert_eq!(both.claude, claude.totals(span.from_ms, span.until_ms));
    assert_eq!(both.codex, codex.totals(span));
    assert_eq!(both.codex.responses, CALLS as u64);
    assert!(both.claude.responses > 0);
}

// ---- the ledger ----------------------------------------------------------------------------

/// Two indexes (the app's and `asm`'s) scanning the same calls at once, and a retry after the
/// ledger committed but the index did not, count each call once.
#[test]
fn two_entrances_at_once_and_a_retry_after_a_partial_commit_count_each_call_once() {
    let h = Home::new();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    std::thread::scope(|scope| {
        let handles: Vec<_> = ["index-multi.sqlite", "index-cli-multi.sqlite"]
            .into_iter()
            .map(|name| {
                let (barrier, h) = (barrier.clone(), &h);
                scope.spawn(move || {
                    let mut db = h.open_at(name);
                    barrier.wait();
                    h.indexer().scan(&mut db, &mut |_| {}).map(|_| ())
                })
            })
            .collect();
        for handle in handles {
            // one may find the other holding the ledger: busy, and the next scan records
            if let Err(e) = handle.join().unwrap() {
                assert!(agent_session_core::index::is_busy(&e), "{e:#}");
            }
        }
    });
    let mut app = h.open_at("index-multi.sqlite");
    let mut cli = h.open_at("index-cli-multi.sqlite");
    h.scan(&mut app);
    h.scan(&mut cli);
    let ledger = Connection::open(codex_ledger_path(&h.sb.tmp.path().join("index-multi.sqlite"))).unwrap();
    let once = (ledger_calls(&ledger), ledger_hours(&ledger));
    assert_eq!(once.0.len(), CALLS);
    assert_eq!(once.1.iter().map(|h| h.4).sum::<i64>(), CALLS as i64);

    // the ledger committed, the index did not: the index file as it was before the scan
    let h = Home::new();
    let before = h.sb.tmp.path().join("before.sqlite");
    drop(h.open());
    std::fs::copy(h.sb.db_path(), &before).unwrap();
    let mut db = h.open();
    h.scan(&mut db);
    drop(db);
    let after = (ledger_calls(&h.ledger()), ledger_hours(&h.ledger()));
    std::fs::copy(&before, h.sb.db_path()).unwrap();
    let mut db = h.open();
    let report = h.scan(&mut db);
    assert_eq!(report.usage.calls, CALLS, "read again");
    assert_eq!((ledger_calls(&h.ledger()), ledger_hours(&h.ledger())), after);
    assert_eq!(after.0, once.0);
}

/// Saving a favorite, compressing and archiving rollouts, deleting threads in Codex and
/// rebuilding the index leave the ledger's calls and hours as they were.
#[test]
fn favorites_compression_archiving_deletion_and_rebuilds_leave_the_ledger_s_calls_alone() {
    let h = Home::new();
    let favorites = h.sb.fav_root();
    let indexer = || h.indexer().with_favorite_packages(favorites.clone());
    let mut db = h.open();
    indexer().scan(&mut db, &mut |_| {}).unwrap();
    let once = (ledger_calls(&h.ledger()), ledger_hours(&h.ledger()));
    let check = |db: &mut Db, step: &str| {
        let report = indexer().scan(db, &mut |_| {}).unwrap().codex.unwrap();
        assert!(report.usage.unread.is_empty(), "{step}: {:?}", report.usage);
        assert_eq!((ledger_calls(&h.ledger()), ledger_hours(&h.ledger())), once, "{step}");
    };
    let parent = db.session(&SessionId::codex(&u_parent())).unwrap().unwrap();
    agent_session_core::codex::snapshot::save(&favorites, &h.codex, &parent, &db.list_sessions(&Default::default()).unwrap()).unwrap();
    check(&mut db, "favorite");
    let main = h.rollout(&u_main());
    let bytes = std::fs::read(&main).unwrap();
    compress(&main, &bytes);
    std::fs::remove_file(&main).unwrap();
    check(&mut db, "compressed");
    let state = h.rollout(&u_state());
    let archived = h.root().join("archived_sessions").join(state.file_name().unwrap());
    std::fs::create_dir_all(archived.parent().unwrap()).unwrap();
    std::fs::rename(&state, &archived).unwrap();
    h.state().execute("UPDATE threads SET archived = 1, rollout_path = ?1 WHERE id = ?2", [archived.to_string_lossy().into_owned(), u_state()]).unwrap();
    check(&mut db, "archived");
    for id in [u_parent(), u_fork()] {
        std::fs::remove_file(h.rollout(&id)).unwrap();
        h.state().execute("DELETE FROM threads WHERE id = ?1", [&id]).unwrap();
    }
    check(&mut db, "deleted in Codex");
    indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    check(&mut db, "rebuilt");
    let fork = db.codex_ledger_usage(Some(&[SessionId::codex(&u_fork())])).unwrap().unwrap();
    assert_eq!(fork[0].hours.iter().map(|h| h.totals.responses).sum::<u64>(), 2, "a deleted thread's usage stays");
}

/// The ledger's schema is what its migrations build, from nothing and from P1's version 1, which
/// keeps its threads.
#[test]
fn the_codex_ledger_schema_is_what_its_migrations_build() {
    let h = Home::new();
    let fresh = h.sb.tmp.path().join("fresh.sqlite");
    drop(CodexLedger::open(&fresh).unwrap());
    let v1 = h.sb.tmp.path().join("v1.sqlite");
    {
        let conn = Connection::open(&v1).unwrap();
        conn.execute_batch(include_str!("fixtures/codex_ledger_v1.sql")).unwrap();
        conn.execute(
            "INSERT INTO threads (id, first_prompt, updated_at, facts, facts_from, seen_at) VALUES ('t', 'p', 1, '{}', 'state', 1)",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
    }
    let migrated = CodexLedger::open(&v1).unwrap();
    assert_eq!(migrated.threads().unwrap()["t"].first_prompt, "p");
    drop(migrated);
    let schema = |path: &Path| {
        let c = Connection::open(path).unwrap();
        let rows: Vec<(String, String, Option<String>)> = c
            .prepare("SELECT type, name, sql FROM sqlite_master ORDER BY name")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        (rows, c.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0)).unwrap())
    };
    assert_eq!(schema(&v1), schema(&fresh));
    assert_eq!(schema(&fresh).1, CODEX_LEDGER_VERSION);
    assert_eq!(CODEX_LEDGER_VERSION, 2);
}

/// A damaged Codex ledger is moved aside and filled again from the index's calls; the index is
/// not touched.
#[test]
fn a_corrupt_codex_ledger_is_moved_aside_and_refilled_from_the_index() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let once = ledger_calls(&h.ledger());
    let index_calls = calls(&db, &u_main());
    drop(db);
    std::fs::write(codex_ledger_path(&h.sb.db_path()), b"garbage that is no database").unwrap();
    let mut db = h.open();
    h.scan(&mut db);
    assert_eq!(ledger_calls(&h.ledger()), once);
    assert_eq!(calls(&db, &u_main()), index_calls);
    let names: Vec<String> = std::fs::read_dir(h.sb.tmp.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().any(|n| n.starts_with("usage-ledger-codex.corrupt-")), "{names:?}");
}

/// Calls the ledger lacks (it was deleted, or another index wrote them) are copied from the index
/// at the next scan.
#[test]
fn calls_the_codex_ledger_lacks_are_copied_from_the_index() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let once = (ledger_calls(&h.ledger()), ledger_hours(&h.ledger()));
    drop(db);
    std::fs::remove_file(codex_ledger_path(&h.sb.db_path())).unwrap();
    let mut db = h.open();
    h.scan(&mut db);
    assert_eq!(ledger_calls(&h.ledger()), once.0);
    assert_eq!(ledger_hours(&h.ledger()), once.1);
}

/// Before an index of another version is rebuilt, its Codex calls go to the ledger.
#[test]
fn an_index_of_another_version_hands_its_codex_calls_to_the_ledger_before_it_is_rebuilt() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let once = ledger_calls(&h.ledger());
    db.set_user_version_for_test(SCHEMA_VERSION - 1);
    drop(db);
    h.ledger().execute_batch("DELETE FROM responses; DELETE FROM usage_hourly; DELETE FROM owners;").unwrap();
    let db = h.open();
    assert_eq!(ledger_calls(&h.ledger()), once);
    assert!(calls(&db, &u_main()).is_empty(), "the index was rebuilt");
}

#[test]
fn an_explicit_rebuild_salvages_calls_before_clearing_the_index() {
    for damaged in [false, true] {
        let h = Home::new();
        let mut db = h.open();
        h.scan(&mut db);
        let id = u_parent();
        let expected = calls(&db, &id);
        let hours = ledger_hours(&h.ledger());
        drop(db);
        std::fs::remove_file(h.rollout(&id)).unwrap();
        let ledger_path = codex_ledger_path(&h.sb.db_path());
        std::fs::remove_file(&ledger_path).unwrap();
        if damaged {
            std::fs::write(&ledger_path, b"damaged ledger").unwrap();
        }
        let mut db = h.open();
        h.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
        assert_eq!(calls(&db, &id), expected, "damaged: {damaged}");
        assert_eq!(ledger_hours(&h.ledger()), hours);
    }
}

fn delete_child(h: &Home, db: &mut Db) -> Vec<CodexCall> {
    h.scan(db);
    let child = u_child();
    let state = h.state();
    state.execute("DELETE FROM thread_spawn_edges WHERE child_thread_id = ?1", [&child]).unwrap();
    state.execute("DELETE FROM threads WHERE id = ?1", [&child]).unwrap();
    std::fs::remove_file(h.rollout(&child)).unwrap();
    h.scan(db);
    assert!(db.session(&SessionId::codex(child)).unwrap().is_none());
    db.codex_counted_calls(&SessionId::codex(u_parent())).unwrap()
}

fn check_deleted_child_recovery(rebuild: bool, damaged: bool, retained_only: bool) {
    let h = Home::new();
    let child = u_child();
    if retained_only {
        let sibling = cid(0xa0);
        let rollout = h.rollout(&child);
        let packed_name = rollout.file_name().unwrap().to_str().unwrap();
        let new_name = packed_name.strip_suffix(".zst").unwrap().replace(&child, &sibling);
        let bytes = zstd::stream::decode_all(std::fs::File::open(&rollout).unwrap()).unwrap();
        let body = String::from_utf8(bytes).unwrap().replace(&child, &sibling);
        std::fs::write(rollout.with_file_name(new_name), body).unwrap();
        h.add_to_state(&sibling, &child);
    }
    let mut db = h.open();
    let before = delete_child(&h, &mut db);
    let expected_responses = if retained_only { 6 } else { 4 };
    assert_eq!(before.len(), expected_responses);
    let parent = SessionId::codex(u_parent());
    let backup_responses: Vec<_> = ledger_calls(&h.ledger()).into_iter().filter(|call| call.0 == child).collect();
    let expected = db.session(&parent).unwrap().unwrap();
    let comparison = agent_session_core::cost::compare_codex(&before, "gpt-6.2-astra");
    if retained_only {
        db.conn().execute("DELETE FROM codex_calls", []).unwrap();
    }
    drop(db);

    let ledger_path = codex_ledger_path(&h.sb.db_path());
    std::fs::remove_file(&ledger_path).unwrap();
    if damaged {
        std::fs::write(&ledger_path, b"damaged ledger").unwrap();
    }
    let mut db = h.open();
    if rebuild {
        h.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    } else {
        h.scan(&mut db);
    }
    for stage in ["recovered", "rescanned"] {
        let responses: Vec<_> = ledger_calls(&h.ledger()).into_iter().filter(|call| call.0 == child).collect();
        assert_eq!(responses, backup_responses, "{stage}: response keys and tokens");
        let ledger = CodexLedger::open(&ledger_path).unwrap();
        assert_eq!(ledger.owners().unwrap()[&child], parent.native(), "{stage}");
        assert_eq!(ledger.threads().unwrap()[&child].facts.model_provider.as_deref(), Some("openai"), "{stage}");
        let row = db.session(&parent).unwrap().unwrap();
        let read_only = Db::open_read_only(&h.sb.db_path()).unwrap();
        let calls = read_only.codex_counted_calls(&parent).unwrap();
        assert_eq!(calls, before, "{stage}");
        assert_eq!(agent_session_core::cost::compare_codex(&calls, "gpt-6.2-astra"), comparison, "{stage}");
        assert_eq!(row.cost_usd, expected.cost_usd, "{stage}");
        assert_eq!(row.context_tokens, expected.context_tokens, "{stage}");
        let hours = ledger.usage(Some(&[parent.native().to_owned()])).unwrap();
        let mut total = agent_session_core::model::CodexTotals::default();
        for hour in hours[0].hours.iter() {
            total.add(hour.totals);
        }
        let cost = row.codex_usage.unwrap().cost;
        assert_eq!(total.responses as usize, expected_responses, "{stage}: ledger hours include living and deleted children");
        assert_eq!((cost.complete as usize, cost.partial, cost.unknown), (expected_responses, 0, 0), "{stage}");
        assert!((total.cost.complete_usd().unwrap() - cost.complete_usd().unwrap()).abs() < 1e-12, "{stage}");
        if stage == "recovered" {
            h.scan(&mut db);
        }
    }
    if damaged {
        let names: Vec<_> = std::fs::read_dir(h.sb.tmp.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert!(names.iter().any(|name| name.starts_with("usage-ledger-codex.corrupt-")), "{names:?}");
    }
}

#[test]
fn deleted_child_ledger_recovery_on_scan() {
    check_deleted_child_recovery(false, false, false);
}

#[test]
fn deleted_child_ledger_recovery_on_rebuild() {
    check_deleted_child_recovery(true, false, false);
}

#[test]
fn deleted_child_ledger_recovery_after_quarantine() {
    check_deleted_child_recovery(false, true, false);
}

#[test]
fn deleted_child_ledger_recovery_rechecks_counts_after_write_time_quarantine() {
    use std::os::unix::fs::FileExt;

    let home = Home::new();
    let parent = SessionId::codex(u_parent());
    let child = u_child();
    let ledger_path = codex_ledger_path(&home.sb.db_path());
    let mut db = home.open();
    let expected_calls = delete_child(&home, &mut db);
    let expected_hours = db.codex_ledger_usage(Some(std::slice::from_ref(&parent))).unwrap().unwrap().remove(0).hours;
    let expected_child: Vec<_> = ledger_calls(&home.ledger()).into_iter().filter(|call| call.0 == child).collect();
    assert_eq!(expected_calls.len(), 4);
    assert_eq!(expected_child.len(), 2);
    drop(db);

    // Leave the response and owner tables readable. The first recovery write is the
    // one that touches the damaged hourly table.
    let ledger = home.ledger();
    let page: i64 = ledger.query_row("SELECT rootpage FROM sqlite_master WHERE name = 'usage_hourly'", [], |r| r.get(0)).unwrap();
    let page_size: i64 = ledger.pragma_query_value(None, "page_size", |r| r.get(0)).unwrap();
    drop(ledger);
    std::fs::OpenOptions::new().write(true).open(&ledger_path).unwrap()
        .write_all_at(&[0], ((page - 1) * page_size) as u64).unwrap();
    let damaged = CodexLedger::open(&ledger_path).unwrap();
    assert_eq!(damaged.response_counts().unwrap()[parent.native()], 2);
    assert_eq!(damaged.response_counts().unwrap()[&child], 2);
    drop(damaged);

    let mut db = home.open();
    for stage in ["first scan", "same connection"] {
        home.scan(&mut db);
        assert_eq!(db.codex_counted_calls(&parent).unwrap(), expected_calls, "{stage}");
        let hours = db.codex_ledger_usage(Some(std::slice::from_ref(&parent))).unwrap().unwrap().remove(0).hours;
        assert_eq!(hours, expected_hours, "{stage}: all calls and their costs must be back");
        let responses: Vec<_> = ledger_calls(&home.ledger()).into_iter().filter(|call| call.0 == child).collect();
        assert_eq!(responses, expected_child, "{stage}");
        let ledger = CodexLedger::open(&ledger_path).unwrap();
        assert_eq!(ledger.owners().unwrap()[&child], parent.native(), "{stage}");
        assert_eq!(ledger.threads().unwrap()[&child].facts.model_provider.as_deref(), Some("openai"), "{stage}");
    }
    assert!(std::fs::read_dir(home.sb.tmp.path()).unwrap().any(|entry| {
        entry.unwrap().file_name().to_string_lossy().starts_with("usage-ledger-codex.corrupt-")
    }));
}

#[test]
fn deleted_child_ledger_recovery_with_only_retained_calls() {
    check_deleted_child_recovery(true, false, true);
}

#[test]
fn deleted_child_ledger_recovery_on_schema_rebuild() {
    let h = Home::new();
    let mut db = h.open();
    delete_child(&h, &mut db);
    let expected: Vec<_> = ledger_calls(&h.ledger()).into_iter().filter(|call| call.0 == u_child()).collect();
    db.conn().execute("DELETE FROM codex_calls", []).unwrap();
    db.set_user_version_for_test(SCHEMA_VERSION - 1);
    drop(db);
    std::fs::remove_file(codex_ledger_path(&h.sb.db_path())).unwrap();
    let _db = h.open();
    assert_eq!(ledger_calls(&h.ledger()), expected, "salvaged before the index is rebuilt");
}

#[test]
fn deleted_child_ledger_recovery_fills_gaps_without_replacing_evidence() {
    let h = Home::new();
    let mut db = h.open();
    let child = u_child();
    let before = delete_child(&h, &mut db);
    let mut calls = before.iter().filter(|call| call.thread_id == child);
    let existing = calls.next().unwrap();
    let missing = calls.next().unwrap();
    drop(db);
    let input = existing.tokens.input.unwrap() + 1;
    let ts = existing.ts + 1;
    let seq = existing.seq + 10;
    {
        let ledger = h.ledger();
        ledger.execute(
            "UPDATE responses SET input = ?3, output = NULL, ts = ?4, seq = ?5, model = 'existing-model', model_from = 'turn'
             WHERE thread_id = ?1 AND response_id = ?2",
            rusqlite::params![child, existing.response_id, input as i64, ts, seq],
        ).unwrap();
        ledger.execute("UPDATE responses SET response_id = 'ledger-only' WHERE thread_id = ?1 AND response_id = ?2",
            rusqlite::params![child, missing.response_id]).unwrap();
        ledger.execute("UPDATE owners SET owner_id = ?2 WHERE thread_id = ?1", [&child, &u_main()]).unwrap();
        ledger.execute("UPDATE threads SET facts = json_set(facts, '$.model_provider', 'third-party') WHERE id = ?1", [&child]).unwrap();
    }
    let mut db = h.open();
    h.scan(&mut db);
    let ledger = CodexLedger::open(&codex_ledger_path(&h.sb.db_path())).unwrap();
    let restored = ledger.calls(std::slice::from_ref(&child)).unwrap();
    assert_eq!(restored.len(), 3, "recover the missing key even when the response count matched");
    assert_eq!(call(&restored, &missing.response_id).tokens, missing.tokens);
    let kept = call(&restored, &existing.response_id);
    assert_eq!(kept.tokens.input, Some(input));
    assert_eq!(kept.tokens.output, existing.tokens.output);
    assert_eq!((kept.ts, kept.seq, kept.model.as_deref()), (ts, seq, Some("existing-model")));
    assert_eq!(ledger.owners().unwrap()[&child], u_main());
    assert_eq!(ledger.threads().unwrap()[&child].facts.model_provider.as_deref(), Some("third-party"));
}

#[test]
fn an_explicit_rebuild_keeps_the_index_when_ledger_salvage_is_locked() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let id = u_parent();
    let expected = calls(&db, &id);
    let root = db.meta("codex_root").unwrap();
    std::fs::remove_file(h.rollout(&id)).unwrap();
    db.set_busy_timeout(std::time::Duration::ZERO).unwrap();
    let held = h.ledger();
    held.execute_batch("DELETE FROM responses; DELETE FROM usage_hourly; BEGIN IMMEDIATE").unwrap();
    let err = h.indexer().rebuild(&mut db, &mut |_| {}).unwrap_err();
    assert!(agent_session_core::index::is_busy(&err), "{err:#}");
    assert_eq!(calls(&db, &id), expected);
    assert_eq!(db.meta("codex_root").unwrap(), root);
    held.execute_batch("ROLLBACK").unwrap();
    h.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(calls(&db, &id), expected);
}

/// A read-only copy of an index (a backup) gives its Codex calls to a ledger without being changed.
#[test]
fn a_read_only_index_backup_s_codex_calls_can_be_imported() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let once = (ledger_calls(&h.ledger()), ledger_hours(&h.ledger()));
    drop(db);
    let before = std::fs::read(h.sb.db_path()).unwrap();
    let source = Connection::open_with_flags(h.sb.db_path(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let target = h.sb.tmp.path().join("imported/usage-ledger-codex.sqlite");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    let ledger = CodexLedger::open(&target).unwrap();
    ledger.salvage_from(&source).unwrap();
    ledger.salvage_from(&source).unwrap();
    drop(ledger);
    let imported = Connection::open(&target).unwrap();
    assert_eq!((ledger_calls(&imported), ledger_hours(&imported)), once);
    drop(source);
    assert_eq!(std::fs::read(h.sb.db_path()).unwrap(), before);
}

/// A Codex ledger another process holds when a scan comes to record new calls in it: the scan
/// fails as busy (the app skips it, `asm` says busy) and the index stays as it was, so the next
/// scan reads those calls again; a real error says it is the Codex ledger's and deletes nothing.
#[test]
fn a_codex_ledger_held_when_calls_are_recorded_fails_the_scan_as_busy() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    db.set_busy_timeout(std::time::Duration::from_millis(50)).unwrap();
    append(&h.rollout(&u_parent()), &record_lines(&u_parent(), &u_parent(), "pt2", "resp_p3", "2026-10-11T11:00:00.000Z", [50, 0, 0, 5, 0]));
    {
        // the index has the ledger open already (a process opening it anew finds it locked at
        // once and reads no Codex: `CodexState::Locked`, P1)
        let held = h.ledger();
        held.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let err = h.indexer().scan(&mut db, &mut |_| {}).unwrap_err();
        assert!(agent_session_core::index::is_busy(&err), "{err:#}");
        assert_eq!(calls(&db, &u_parent()).len(), 2, "the index as it was");
    }
    let report = h.scan(&mut db);
    assert_eq!(report.usage.calls, 1);
    assert_eq!(ledger_calls(&h.ledger()).len(), CALLS + 1);
    // a failure of the ledger's own: reported as the ledger's, both files stay
    h.ledger().execute_batch("CREATE TRIGGER fail BEFORE INSERT ON responses BEGIN SELECT RAISE(ABORT, 'deliberate ledger failure'); END;").unwrap();
    append(&h.rollout(&u_parent()), &record_lines(&u_parent(), &u_parent(), "pt2", "resp_p4", "2026-10-11T11:05:00.000Z", [60, 0, 0, 6, 0]));
    let err = h.indexer().scan(&mut db, &mut |_| {}).unwrap_err();
    assert!(format!("{err:#}").contains("deliberate ledger failure"), "{err:#}");
    assert!(format!("{err:#}").contains("Codex ledger"), "{err:#}");
    drop(db);
    assert_eq!(calls(&h.open(), &u_parent()).len(), 3);
    assert_eq!(ledger_calls(&h.ledger()).len(), CALLS + 1);
}

// ---- the app and asm as before ---------------------------------------------------------------

fn asm_with(sb: &Sandbox, codex: &Path, db: &Path) -> assert_cmd::Command {
    let mut cmd = assert_cmd::Command::cargo_bin("asm").unwrap();
    cmd.env("ASM_CLAUDE_DIR", sb.root())
        .env("ASM_CODEX_DIR", codex)
        .env("ASM_AGY_DIR", NO_AGY)
        .env("ASM_DB", db)
        .env("TZ", "UTC")
        .env("NO_COLOR", "1")
        .env_remove("CODEX_SQLITE_HOME")
        .env_remove("ASM_FAVORITES_DIR")
        .env("ASM_TRASH_DIR", sb.tmp.path().join("trash"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CODEX_THREAD_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_APP_DATA_DIR");
    cmd
}

/// A Claude query ignores Codex usage even when the index holds both sources.
#[test]
fn asm_can_scope_usage_and_cost_to_claude_alone() {
    let h = Home::new();
    let with = h.sb.tmp.path().join("with/index.sqlite");
    let without = h.sb.tmp.path().join("without/index.sqlite");
    for args in [
        vec!["cost", "--provider", "claude"],
        vec!["cost", "--provider", "claude", "--compare"],
        vec!["cache", "--provider", "claude", "--since", "2026-01-01"],
    ] {
        let a = asm_with(&h.sb, &h.root(), &with).args(&args).output().unwrap();
        let b = asm_with(&h.sb, Path::new(NO_CODEX), &without).args(&args).output().unwrap();
        let seconds = regex::Regex::new(r"\d+\.\d+s\b").unwrap();
        let clean = |out: &[u8]| {
            let text = String::from_utf8_lossy(out)
                .replace(without.parent().unwrap().to_str().unwrap(), "<D>")
                .replace(with.parent().unwrap().to_str().unwrap(), "<D>");
            seconds.replace_all(&text, "<T>").into_owned()
        };
        assert_eq!(a.status.code(), Some(0), "{args:?}: {:?}", a.stderr);
        assert_eq!(b.status.code(), Some(0), "{args:?}: {:?}", b.stderr);
        assert_eq!(clean(&a.stdout), clean(&b.stdout), "{args:?}");
    }
}

// ---- real data (ignored) ---------------------------------------------------------------------

/// Export diagnostics through the same read-only API as the app, for expected_cache.py.
#[test]
#[ignore = "exports a populated frozen Codex index; see scripts/codex-usage/expected_cache.py"]
fn real_codex_cache() {
    use std::io::{BufWriter, Write};

    let db = Db::open_read_only(Path::new(&std::env::var("ASM_CACHE_CODEX_DB").unwrap())).unwrap();
    let mut out = BufWriter::new(std::fs::File::create_new(std::env::var_os("ASM_CACHE_CODEX_OUT").unwrap()).unwrap());
    let mut sessions = db.conn().prepare("SELECT DISTINCT session_id FROM codex_calls ORDER BY session_id").unwrap();
    let blank = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_default();
    writeln!(out, "thread\tturn\tturn_call\tseq\tresponse\tcomparable\tdropped\tcompacted\tmodel_changed\trolled_back").unwrap();
    for key in sessions.query_map([], |row| row.get::<_, String>(0)).unwrap() {
        let id = SessionId::from_row_key(&key.unwrap());
        for observation in db.codex_cache(&id).unwrap() {
            let c = observation.call;
            writeln!(out, "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                c.thread_id, c.turn_id.as_deref().unwrap_or_default(), blank(c.turn_seq.map(u64::from)), c.seq, c.response_id,
                u8::from(observation.comparable), blank(observation.dropped),
                u8::from(observation.context.compacted), u8::from(observation.context.model_changed), u8::from(observation.context.rolled_back),
            ).unwrap();
        }
    }
    out.flush().unwrap();
}

/// A real Codex home (a frozen copy): a cold scan of it alone and three rescans with nothing
/// changed, timed; the index's and the Codex ledger's sizes; and the calls per thread, with how
/// many rollouts were compressed and how long their reads took, for `scripts/codex-usage/` to
/// compare against the ledger left in `ASM_RECON_OUT`.
///
/// `ASM_RECON_CODEX=<codex home> ASM_RECON_OUT=<new directory> cargo test --release -p agent-session-core --test codex_usage real_codex_usage -- --ignored --nocapture`
#[test]
#[ignore = "reads a real Codex home; see the doc comment"]
fn real_codex_usage() {
    use agent_session_core::claude::paths::ClaudeDir;
    use std::time::Instant;

    let codex = CodexDir::new(std::env::var("ASM_RECON_CODEX").unwrap());
    let out = PathBuf::from(std::env::var("ASM_RECON_OUT").unwrap());
    let claude = out.join("no-claude");
    std::fs::create_dir_all(&claude).unwrap();
    let path = out.join("index-codex-only.sqlite");
    assert!(!path.exists(), "a new directory for each run");
    let indexer = Indexer::new(ClaudeDir::new(claude), None).with_codex(codex.clone());
    let mut db = Db::open(&path).unwrap();
    let started = Instant::now();
    let c = indexer.scan(&mut db, &mut |_| {}).unwrap().codex.unwrap();
    println!(
        "cold: wall {:.3}s · codex {:.3}s (read {:.3}s, write {:.3}s) · rows written {} · {:?}",
        started.elapsed().as_secs_f64(),
        c.elapsed.as_secs_f64(),
        c.read.as_secs_f64(),
        c.write.as_secs_f64(),
        c.written,
        c.usage
    );
    for i in 1..=3 {
        let started = Instant::now();
        let again = indexer.scan(&mut db, &mut |_| {}).unwrap().codex.unwrap();
        println!(
            "rescan {i}: wall {:.3}s · codex {:.3}s (read {:.3}s, write {:.3}s) · {:?}",
            started.elapsed().as_secs_f64(),
            again.elapsed.as_secs_f64(),
            again.read.as_secs_f64(),
            again.write.as_secs_f64(),
            again.usage
        );
        assert!(!again.usage.changed(), "nothing changed: {:?}", again.usage);
    }
    db.conn().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    let ledger_path = codex_ledger_path(&path);
    Connection::open(&ledger_path).unwrap().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    println!("index (Codex only): {} bytes · Codex ledger: {} bytes", std::fs::metadata(&path).unwrap().len(), std::fs::metadata(&ledger_path).unwrap().len());
    let count = |sql: &str| db.conn().query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    println!(
        "calls {} in {} threads · owners other than self {} · rollouts read {} ({} compressed)",
        count("SELECT count(*) FROM codex_calls"),
        count("SELECT count(DISTINCT session_id) FROM codex_calls"),
        count("SELECT count(*) FROM sessions WHERE usage_owner IS NOT NULL"),
        count("SELECT count(*) FROM codex_rollouts WHERE path IS NOT NULL"),
        count("SELECT count(*) FROM codex_rollouts WHERE form = 'compressed'"),
    );
    let checks = db.codex_usage_checks().unwrap();
    let tally = |want: Option<bool>| checks.iter().filter(|(_, c)| c.agrees == want && c.counted.input.is_some()).count();
    println!("thread totals agree {} · differ {} · no totals {}", tally(Some(true)), tally(Some(false)), tally(None));
    for (id, c) in checks.iter().filter(|(_, c)| c.agrees == Some(false)) {
        println!("  differs {id}: {c:?}");
    }
    let sums: (i64, i64, i64) = Connection::open(&ledger_path)
        .unwrap()
        .query_row("SELECT count(*), sum(input), sum(output) FROM responses", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    println!("ledger responses {} · input {} · output {}", sums.0, sums.1, sums.2);
    // reading each compressed rollout alone, and each plain one, from the start
    let rollouts: Vec<(String, PathBuf, String)> = db
        .conn()
        .prepare("SELECT s.native_id, r.path, r.form FROM codex_rollouts r JOIN sessions s ON s.id = r.session_id WHERE r.path IS NOT NULL")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?), r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for form in ["plain", "compressed"] {
        let started = Instant::now();
        let mut bytes = 0u64;
        for (id, path, _) in rollouts.iter().filter(|r| r.2 == form) {
            let f = if form == "plain" { RolloutForm::Plain } else { RolloutForm::Compressed };
            bytes += read_calls(path, f, id, None, None, &HashSet::new()).unwrap().end.offset;
        }
        println!("read {form} rollouts one after another: {:.3}s, {} MB of text", started.elapsed().as_secs_f64(), bytes / 1_000_000);
    }
}

//! agy usage (plan `2026-11-24-agy-integration`, P3 `usage-cache.md`, agy-p3-ingest): each
//! `PLANNER_RESPONSE` with usage is one call, read in the same pass over the log as the messages,
//! summed into its row (and its owner's: the top of the parents agy names), and kept in ASM's agy
//! ledger (version 2) through agy's cleanup, rebuilds and a damaged or deleted ledger.
//! Fixture: `fixtures/agy_usage/` (`gen_fixtures.py::agy_usage_main`), worked out by hand there.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_session_core::agy::AgyDir;
use agent_session_core::claude::paths::{ClaudeDir, agy_ledger_path, codex_ledger_path, ledger_path};
use agent_session_core::index::{AgyScanReport, AgyState, Db, Indexer, SCHEMA_VERSION, is_busy};
use agent_session_core::model::{ModelUsage, SessionId, SessionSummary, SessionUsage, Tokens};
use agent_session_core::usage::{UsageData, day_start_ms};
use chrono::{NaiveDate, Utc};
use common::*;

fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

fn u_main() -> String { aid(0x51) }
fn u_parent() -> String { aid(0x52) }
fn u_child() -> String { aid(0x53) }
fn u_grand() -> String { aid(0x54) }
fn u_orphan() -> String { aid(0x55) }
fn u_cycle_a() -> String { aid(0x56) }
fn u_cycle_b() -> String { aid(0x57) }
/// The parent `u_orphan` names, which agy does not have.
fn u_missing() -> String { aid(0x5F) }

const NEON: &str = "gemini-4-neon-high";
const FLASH: &str = "gemini-3.8-flash-low";
const OPUS: &str = "claude-opus-5-5-high";
const SONNET: &str = "claude-sonnet-5-5-low";
/// The fixture's calls: u_main 6, the parent 2, the child 2, the grandchild 1, the orphan 1, the
/// two of the cycle 1 each.
const CALLS: usize = 14;

/// An index of the `agy_usage` root alone (no Claude session, no Codex home), its agy ledger
/// beside it.
struct Home {
    tmp: tempfile::TempDir,
    agy: AgyDir,
}

impl Home {
    fn new() -> Home {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("claude/projects")).unwrap();
        let agy = agy_copy("agy_usage", &tmp.path().join("agy"));
        Home { tmp, agy }
    }

    fn index_path(&self) -> PathBuf {
        self.tmp.path().join("index.sqlite")
    }

    fn fav_root(&self) -> PathBuf {
        self.tmp.path().join("favorites")
    }

    fn indexer(&self) -> Indexer {
        Indexer::new(ClaudeDir::new(self.tmp.path().join("claude")), None).with_agy(self.agy.clone())
    }

    fn fav_indexer(&self) -> Indexer {
        Indexer::new(ClaudeDir::new(self.tmp.path().join("claude")), Some(ClaudeDir::new(self.fav_root().join("claude"))))
            .with_agy(self.agy.clone())
            .with_favorite_packages(self.fav_root())
    }

    fn open(&self) -> Db {
        Db::open(&self.index_path()).unwrap()
    }

    fn scan(&self, db: &mut Db) -> AgyScanReport {
        self.indexer().scan(db, &mut |_| {}).unwrap().agy.unwrap()
    }

    /// The agy ledger, opened beside the index as another process would.
    fn ledger(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(agy_ledger_path(&self.index_path())).unwrap()
    }

    fn log(&self, id: &str) -> PathBuf {
        self.agy.root().join("brain").join(id).join(".system_generated/logs/transcript_full.jsonl")
    }

    fn summary_db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.agy.summary_db()).unwrap()
    }

    /// What agy's cleanup leaves of conversation `id`: no summary row, no brain directory, no
    /// conversation database.
    fn clean_up(&self, id: &str) {
        self.summary_db().execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [id]).unwrap();
        std::fs::rename(self.agy.brain_session_dir(id), self.tmp.path().join(format!("cleaned-{id}"))).unwrap();
        std::fs::remove_file(self.agy.conv_db(id)).unwrap();
    }

    /// Give agy a summary row for `id`, a copy of `like`'s with `parent` as its parent.
    fn add_summary(&self, id: &str, like: &str, parent: &str) {
        let conn = self.summary_db();
        conn.execute_batch("CREATE TEMP TABLE copy AS SELECT * FROM conversation_summaries WHERE 0").unwrap();
        conn.execute("INSERT INTO copy SELECT * FROM conversation_summaries WHERE conversation_id = ?1", [like]).unwrap();
        conn.execute("UPDATE copy SET conversation_id = ?1, parent_conversation_id = ?2", [id, parent]).unwrap();
        conn.execute_batch("INSERT INTO conversation_summaries SELECT * FROM copy; DROP TABLE copy;").unwrap();
    }
}

fn row(db: &Db, native: &str) -> SessionSummary {
    db.session(&SessionId::agy(native)).unwrap().unwrap_or_else(|| panic!("no agy row for {native}"))
}

/// A row's usage: uncached input, cache read, output, cache write.
fn tokens(s: &SessionSummary) -> (u64, u64, u64, u64) {
    (s.tokens_in, s.tokens_cache_read, s.tokens_out, s.tokens_cache_write)
}

fn t(input: u64, cache_read: u64, output: u64) -> Tokens {
    Tokens { input, cache_read, output, ..Default::default() }
}

fn group(model: &str, long_prompt: bool, responses: u64, tokens: Tokens) -> ModelUsage {
    ModelUsage { model: model.into(), fast: false, long_prompt, responses, tokens, cost_usd: None }
}

/// A row's groups by model, their costs left out (`tests/agy_pricing.rs` checks those).
fn groups(s: &SessionSummary) -> Vec<ModelUsage> {
    let mut g: Vec<ModelUsage> = s.model_usage.iter().map(|g| ModelUsage { cost_usd: None, ..g.clone() }).collect();
    g.sort_by(|a, b| (&a.model, a.long_prompt).cmp(&(&b.model, b.long_prompt)));
    g
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-12
}

/// A call as (step, turn, model, input, cache read, output).
type Call = (i64, Option<u32>, Option<String>, u64, u64, u64);

fn calls(db: &Db, native: &str) -> Vec<Call> {
    db.agy_calls(&SessionId::agy(native))
        .unwrap()
        .into_iter()
        .map(|c| (c.step_index, c.turn, c.model, c.input, c.cache_read, c.output))
        .collect()
}

/// Every response the agy ledger has: (conversation, step) → (turn, ts, model, input, cache read, output).
type Responses = BTreeMap<(String, i64), (Option<u32>, i64, Option<String>, i64, i64, i64)>;

fn responses(ledger: &rusqlite::Connection) -> Responses {
    let mut stmt = ledger.prepare("SELECT conversation_id, step_index, turn, ts, model, input, cache_read, output FROM responses").unwrap();
    stmt.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// The ledger's owners: conversation → owner.
fn owners(ledger: &rusqlite::Connection) -> BTreeMap<String, String> {
    let mut stmt = ledger.prepare("SELECT conversation_id, owner_id FROM owners").unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
}

/// The ledger's hourly rows: (owner, hour, model, sub) → (responses, input, cache read, output).
fn hourly(ledger: &rusqlite::Connection) -> BTreeMap<(String, i64, String, bool), (i64, i64, i64, i64)> {
    let mut stmt = ledger.prepare("SELECT owner_id, hour, model, sub, responses, input, cache_read, output FROM usage_hourly").unwrap();
    stmt.query_map([], |r| Ok(((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?), (r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn ledger_usage(db: &Db, ids: Option<&[SessionId]>) -> BTreeMap<String, SessionUsage> {
    db.agy_ledger_usage(ids).unwrap().unwrap().into_iter().map(|s| (s.session.id.clone(), s)).collect()
}

fn sum(hours: &[agent_session_core::model::HourlyUsage]) -> (u64, Tokens) {
    let mut tokens = Tokens::default();
    let mut n = 0;
    for h in hours {
        n += h.responses;
        tokens.add(&h.tokens);
    }
    (n, tokens)
}

fn hour_of(day: (i32, u32, u32), hour: u32) -> i64 {
    NaiveDate::from_ymd_opt(day.0, day.1, day.2).unwrap().and_hms_opt(hour, 0, 0).unwrap().and_utc().timestamp_millis() / 3_600_000
}

fn agy_key(native: &str) -> String {
    SessionId::agy(native).row_key().to_string()
}

/// A `PLANNER_RESPONSE` line of step `step` with usage.
fn planner_line(step: i64, at: &str, model: &str, (input, cache_read, output): (u64, u64, u64)) -> String {
    format!(
        "{}\n",
        serde_json::json!({
            "step_index": step, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": at,
            "model": model, "content": format!("step {step}"), "input_tokens": input, "cache_read_tokens": cache_read,
            "output_tokens": output,
        })
    )
}

// ---- one conversation's usage --------------------------------------------------------------------

/// Uncached input and cache reads mixed: a row's input is the uncached part, its cache read the
/// rest, no cache write; `"model": null` and no `model` key keep their tokens with the model not
/// known; a response without usage or without a step is no call. The priced calls (agy-p3-price,
/// `tests/agy_pricing.rs`): Neon 1,000 × $3 + 100 × $15 and 200 × $3 + 1,500 × $0.15 + 50 × $15,
/// Opus 5.5 300 × $4 + 1,700 × $0.20 + 80 × $20, 3.8 Flash 400 × $1.50 + 40 × $7.50 per million;
/// the two without a model are unpriced, listed as `""`.
#[test]
fn a_conversation_s_usage_is_its_calls_with_uncached_input_and_cache_reads_apart() {
    let h = Home::new();
    let mut db = h.open();
    let report = h.scan(&mut db);
    assert_eq!(report.state, AgyState::Read);
    assert_eq!(report.usage.calls, CALLS);
    let main = row(&db, &u_main());
    assert_eq!(tokens(&main), (2020, 5200, 297, 0));
    let cost = main.cost_usd.unwrap();
    assert!(close(cost, 0.0045 + 0.001575 + 0.00314 + 0.0009), "{cost}");
    assert_eq!(main.unpriced_models, BTreeSet::from(["".to_string()]));
    assert_eq!(main.context_ratio(&Default::default()), Some(400.0 / 256_000.0), "3.8 Flash's window in agy (decision 29)");
    // the context is the last call's whole input; the peak the largest
    assert_eq!((main.context_tokens, main.context_peak, main.context_model.as_deref()), (Some(400), Some(2050), Some(FLASH)));
    assert_eq!(main.usage_owner, None);
    assert_eq!(
        groups(&main),
        [group("", false, 2, t(120, 2000, 27)), group(OPUS, false, 1, t(300, 1700, 80)), group(FLASH, false, 1, t(400, 0, 40)), group(NEON, false, 2, t(1200, 1500, 150))]
    );
    let s = |m: &str| Some(m.to_string());
    assert_eq!(
        calls(&db, &u_main()),
        [
            (1, Some(1), s(NEON), 1000, 0, 100),
            (3, Some(1), s(NEON), 200, 1500, 50),
            (5, Some(2), s(OPUS), 300, 1700, 80),
            (7, Some(2), None, 50, 2000, 20),
            (9, Some(2), None, 70, 0, 7),
            (11, Some(3), s(FLASH), 400, 0, 40),
        ]
    );
    // the ledger has the same calls, with their times
    let ledger = responses(&h.ledger());
    let main_steps: Vec<(i64, i64)> = ledger.iter().filter(|((c, _), _)| *c == u_main()).map(|((_, s), v)| (*s, v.1)).collect();
    let at = |hms: &str| chrono::DateTime::parse_from_rfc3339(&format!("2026-11-20T{hms}Z")).unwrap().timestamp_millis();
    assert_eq!(main_steps, [(1, at("03:41:00")), (3, at("03:59:30")), (5, at("04:10:30")), (7, at("04:20:00")), (9, at("05:00:00")), (11, at("05:31:00"))]);
    assert_eq!(ledger.len(), CALLS);
    // step 8 has none of the token fields: no call in the index or the ledger (decision 30)
    assert!(!ledger.contains_key(&(u_main(), 8)) && calls(&db, &u_main()).iter().all(|c| c.0 != 8));
}

/// The usage day starts at 04:00: calls at 03:41 and 03:59:30 count on the day before, those from
/// 04:10:30 on the day itself. The ledger keeps them by UTC hour and model.
#[test]
fn calls_either_side_of_four_count_on_the_usage_day_they_were_made() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let main = ledger_usage(&db, Some(&[SessionId::agy(u_main())]));
    let hours: Vec<(i64, &str, u64, Tokens)> =
        main[&agy_key(&u_main())].hours.iter().map(|h| (h.hour, h.model.as_str(), h.responses, h.tokens)).collect();
    let at = |hour| hour_of((2026, 11, 20), hour);
    assert_eq!(
        hours,
        [
            (at(3), NEON, 2, t(1200, 1500, 150)),
            (at(4), "", 1, t(50, 2000, 20)),
            (at(4), OPUS, 1, t(300, 1700, 80)),
            (at(5), "", 1, t(70, 0, 7)),
            (at(5), FLASH, 1, t(400, 0, 40)),
        ]
    );
    // priced at agy's prices (`pricing::agy_price`): Neon's two the day before, Opus's and Flash's
    // on the day, the two without a model unpriced
    let mut data = UsageData::default();
    data.apply(main.into_values().collect());
    let day = |d: u32| day_start_ms(NaiveDate::from_ymd_opt(2026, 11, d).unwrap(), &Utc);
    let before = data.totals_with(day(19), day(20), agent_session_core::pricing::agy_price);
    assert_eq!((before.responses, before.tokens, before.unpriced_responses), (2, t(1200, 1500, 150), 0));
    assert!(close(before.cost.total(), 0.0045 + 0.001575), "{:?}", before.cost);
    let on = data.totals_with(day(20), day(21), agent_session_core::pricing::agy_price);
    assert_eq!((on.responses, on.tokens, on.unpriced_responses), (4, t(820, 3700, 147), 2));
    assert!(close(on.cost.total(), 0.00314 + 0.0009), "{:?}", on.cost);
}

/// A token count past 2^40 (Codex's cap: sums of counts that large still fit SQLite's integers) is
/// no count, as the field missing: the scan goes on, a Claude session new at the same time is
/// written, the call keeps its other counts, one with none left is no call; the next scan too.
#[test]
fn a_token_count_past_two_to_the_forty_is_no_count_and_the_scan_goes_on() {
    const MAX: u64 = 1 << 40;
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    append(&h.log(&u_main()), &planner_line(12, "2026-11-20T06:00:00Z", FLASH, (i64::MAX as u64, 0, 1)));
    append(&h.log(&u_main()), &planner_line(13, "2026-11-20T06:00:01Z", FLASH, (MAX, MAX + 1, 2)));
    append(&h.log(&u_main()), &planner_line(14, "2026-11-20T06:00:02Z", FLASH, (i64::MAX as u64, u64::MAX, MAX * 2)));
    let claude = h.tmp.path().join("claude/projects").join(BETA);
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::copy(fixture_root().join("projects").join(BETA).join(format!("{S3}.jsonl")), claude.join(format!("{S3}.jsonl"))).unwrap();

    let report = h.indexer().scan(&mut db, &mut |_| {}).map(|r| r.agy.unwrap()).unwrap_or_else(|e| panic!("the scan failed: {e:#}"));
    assert_eq!(report.usage.calls, 2, "{report:?}");
    assert!(db.session(&SessionId::claude(S3)).unwrap().is_some(), "the new Claude session is written");
    let s = |m: &str| Some(m.to_string());
    assert_eq!(calls(&db, &u_main())[6..], [(12, Some(3), s(FLASH), 0, 0, 1), (13, Some(3), s(FLASH), MAX, 0, 2)]);
    assert_eq!(tokens(&row(&db, &u_main())), (2020 + MAX, 5200, 297 + 3, 0));
    assert_eq!(responses(&h.ledger()).len(), CALLS + 2);
    let again = h.indexer().scan(&mut db, &mut |_| {}).map(|r| r.agy.unwrap()).unwrap_or_else(|e| panic!("the next scan failed: {e:#}"));
    assert_eq!((again.usage.calls, again.written), (0, 0), "{again:?}");
}

/// A row agy rewrote without a new call (renamed it) keeps its context: writing the row empties its
/// usage columns, the scan sums them again.
#[test]
fn a_row_agy_renamed_without_a_new_call_keeps_its_usage_and_context() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let before = row(&db, &u_main());
    assert_eq!(before.context_tokens, Some(400));
    h.summary_db().execute("UPDATE conversation_summaries SET title = 'Renamed' WHERE conversation_id = ?1", [u_main()]).unwrap();
    let report = h.scan(&mut db);
    assert_eq!((report.written, report.usage.calls), (1, 0), "{report:?}");
    let after = row(&db, &u_main());
    assert_eq!(after.title.as_deref(), Some("Renamed"));
    assert_eq!((tokens(&after), groups(&after)), (tokens(&before), groups(&before)));
    assert_eq!((after.context_tokens, after.context_peak, after.context_model), (before.context_tokens, before.context_peak, before.context_model));
}

// ---- parents and subagents -----------------------------------------------------------------------

/// A subagent's log read on while its parent's is not: the parent's row counts the new call too.
#[test]
fn a_subagent_s_new_call_counts_in_its_parent_s_row_too() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    append(&h.log(&u_child()), &planner_line(5, "2026-11-21T09:03:30Z", FLASH, (7, 0, 3)));
    let report = h.scan(&mut db);
    assert_eq!(report.usage.calls, 1, "{report:?}");
    assert_eq!(tokens(&row(&db, &u_child())), (550 + 7, 600, 80 + 3, 0));
    assert_eq!(tokens(&row(&db, &u_parent())), (1950 + 7, 120_600, 270 + 3, 0), "the parent follows its subagent");
}

/// The context is the row's own last call's even when a subagent's call is later: the subagent's
/// counts in the parent's totals, not in its context.
#[test]
fn the_context_is_the_row_s_own_last_call_even_after_a_subagent_s_later_one() {
    let h = Home::new();
    append(&h.log(&u_child()), &planner_line(5, "2026-11-21T09:30:00Z", FLASH, (9_000, 1_000, 3)));
    let mut db = h.open();
    h.scan(&mut db);
    let (parent, child) = (row(&db, &u_parent()), row(&db, &u_child()));
    assert_eq!(tokens(&parent), (1950 + 9_000, 120_600 + 1_000, 270 + 3, 0));
    assert_eq!((parent.context_tokens, parent.context_peak, parent.context_model.as_deref()), (Some(120_100), Some(120_100), Some(NEON)));
    assert_eq!((child.context_tokens, child.context_peak), (Some(10_000), Some(10_000)));
}

/// What the Usage view reads of a conversation's hours (`agy_ledger_usage`) tells its subagents'
/// calls from its own; one without subagents has only its own.
#[test]
fn the_ledger_s_hours_tell_a_subagent_s_calls_from_the_conversation_s_own() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let usage = ledger_usage(&db, Some(&[SessionId::agy(u_parent()), SessionId::agy(u_main())]));
    let hours = |id: &str, sub: bool| -> (u64, Tokens) {
        sum(&usage[&agy_key(id)].hours.iter().filter(|h| h.sub == sub).cloned().collect::<Vec<_>>())
    };
    assert_eq!(hours(&u_parent(), false), (2, t(1100, 120_000, 160)), "the parent's own");
    assert_eq!(hours(&u_parent(), true), (3, t(850, 600, 110)), "its child's and grandchild's");
    assert_eq!((hours(&u_main(), false).0, hours(&u_main(), true).0), (6, 0));
}

/// A subagent's calls count once, under the top of the parents agy names (its summary's
/// `parent_conversation_id`, `conversation_parents`): the parent's row has its own calls and its
/// subagents'; a subagent's row keeps its own; the ledger has each call once, under the parent.
#[test]
fn a_subagent_s_calls_count_once_under_the_conversation_at_the_top() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let (parent, child, grand) = (row(&db, &u_parent()), row(&db, &u_child()), row(&db, &u_grand()));
    assert_eq!(parent.usage_owner, None);
    assert_eq!(child.usage_owner, Some(SessionId::agy(u_parent())));
    assert_eq!(grand.usage_owner, Some(SessionId::agy(u_parent())), "a grandchild counts under the top");
    assert_eq!(tokens(&parent), (1950, 120_600, 270, 0));
    assert_eq!(
        groups(&parent),
        [
            group(SONNET, false, 1, t(300, 0, 30)),
            group(FLASH, false, 2, t(550, 600, 80)),
            group(NEON, false, 2, t(1100, 120_000, 160)),
        ],
        "Gemini has no long-prompt tier: Neon's prompt past 100,000 is in the same group (agy-p3-price)"
    );
    // the context is the row's own last call's, not a subagent's
    assert_eq!((parent.context_tokens, parent.context_peak, parent.context_model.as_deref()), (Some(120_100), Some(120_100), Some(NEON)));
    assert_eq!((tokens(&child), child.context_tokens, child.context_peak), ((550, 600, 80, 0), Some(650), Some(650)));
    assert_eq!((tokens(&grand), grand.context_tokens), ((300, 0, 30, 0), Some(300)));

    let ledger = h.ledger();
    let owners = owners(&ledger);
    assert_eq!((owners[&u_child()].as_str(), owners[&u_grand()].as_str(), owners[&u_parent()].as_str()), (u_parent().as_str(), u_parent().as_str(), u_parent().as_str()));
    let nine = hour_of((2026, 11, 21), 9);
    let parent_hours: BTreeMap<(String, bool), (i64, i64, i64, i64)> =
        hourly(&ledger).into_iter().filter(|((o, ..), _)| *o == u_parent()).map(|((_, hour, m, sub), v)| { assert_eq!(hour, nine); ((m, sub), v) }).collect();
    assert_eq!(
        parent_hours,
        BTreeMap::from([
            ((SONNET.into(), true), (1, 300, 0, 30)),
            ((FLASH.into(), true), (2, 550, 600, 80)),
            ((NEON.into(), false), (2, 1100, 120_000, 160)),
        ])
    );
    // the ledger has no usage of its own for a subagent; what it has of the parent is the parent's row
    let usage = ledger_usage(&db, None);
    assert!(!usage.contains_key(&agy_key(&u_child())) && !usage.contains_key(&agy_key(&u_grand())), "{:?}", usage.keys());
    let (n, total) = sum(&usage[&agy_key(&u_parent())].hours);
    assert_eq!((n, total), (5, t(1950, 120_600, 270)));
    // each call once over the whole ledger
    let all: (u64, Tokens) = usage.values().map(|s| sum(&s.hours)).fold((0, Tokens::default()), |(n, mut t), (m, u)| { t.add(&u); (n + m, t) });
    assert_eq!(all, (CALLS as u64, t(2020 + 1950 + 600 + 300, 5200 + 120_600, 297 + 270 + 60 + 30)));
}

/// A parent agy does not have leaves its subagent counting under itself; once agy has it, the
/// subagent counts under it (the row is regrouped, the ledger's hours move with it).
#[test]
fn a_parent_that_turns_up_later_takes_its_subagent_s_usage() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    assert_eq!(row(&db, &u_orphan()).usage_owner, None);
    assert_eq!(owners(&h.ledger())[&u_orphan()], u_orphan());
    h.add_summary(&u_missing(), &u_main(), "");
    let report = h.scan(&mut db);
    assert_eq!(report.usage.regrouped, 1, "{report:?}");
    assert_eq!(row(&db, &u_orphan()).usage_owner, Some(SessionId::agy(u_missing())));
    assert_eq!(tokens(&row(&db, &u_missing())), (600, 0, 60, 0), "the parent counts its subagent's calls");
    assert_eq!(tokens(&row(&db, &u_orphan())), (600, 0, 60, 0), "the subagent keeps its own");
    let ledger = h.ledger();
    assert_eq!(owners(&ledger)[&u_orphan()], u_missing());
    let moved: Vec<(String, bool)> = hourly(&ledger).into_keys().filter(|(o, ..)| *o == u_orphan() || *o == u_missing()).map(|(o, _, _, sub)| (o, sub)).collect();
    assert_eq!(moved, [(u_missing(), true)]);
}

/// Two conversations naming each other (one through `raw_summary`) count under each other, as
/// Codex's (decision 25): each call is in the ledger once, under the other one; each row has its
/// own calls and the other's.
#[test]
fn two_conversations_naming_each_other_count_each_call_once() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let (a, b) = (row(&db, &u_cycle_a()), row(&db, &u_cycle_b()));
    assert_eq!((a.usage_owner.clone(), b.usage_owner.clone()), (Some(SessionId::agy(u_cycle_b())), Some(SessionId::agy(u_cycle_a()))));
    assert_eq!((tokens(&a), tokens(&b)), ((300, 0, 30, 0), (300, 0, 30, 0)));
    let ledger = h.ledger();
    let owners = owners(&ledger);
    assert_eq!((owners[&u_cycle_a()].clone(), owners[&u_cycle_b()].clone()), (u_cycle_b(), u_cycle_a()));
    let usage = ledger_usage(&db, Some(&[SessionId::agy(u_cycle_a()), SessionId::agy(u_cycle_b())]));
    assert_eq!(sum(&usage[&agy_key(&u_cycle_a())].hours), (1, t(200, 0, 20)), "b's call");
    assert_eq!(sum(&usage[&agy_key(&u_cycle_b())].hours), (1, t(100, 0, 10)), "a's call");
    // a scan again changes nothing
    let again = h.scan(&mut db);
    assert_eq!((again.usage.regrouped, again.usage.refreshed), (0, 0));
}

// ---- reading again, reading on ---------------------------------------------------------------------

/// A scan with nothing new writes no usage; a log read on counts only its new calls, one read from
/// the start (rewritten under a new inode) counts its calls once; a second index on the same agy
/// ledger records nothing it has.
#[test]
fn scanning_again_or_reading_on_counts_each_call_once() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let again = h.scan(&mut db);
    assert_eq!((again.usage.calls, again.usage.refreshed, again.written), (0, 0, 0), "{again:?}");
    assert_eq!(tokens(&row(&db, &u_main())), (2020, 5200, 297, 0));

    append(&h.log(&u_main()), &planner_line(12, "2026-11-20T06:00:00Z", FLASH, (10, 20, 5)));
    let on = h.scan(&mut db);
    assert_eq!((on.transcripts_appended, on.transcripts_full, on.usage.calls), (1, 0, 1), "{on:?}");
    assert_eq!(tokens(&row(&db, &u_main())), (2030, 5220, 302, 0));
    assert_eq!(calls(&db, &u_main()).last().unwrap().1, Some(3), "the turn carries on from the mark");
    assert_eq!(row(&db, &u_main()).context_tokens, Some(30));

    // rewritten: a new file with the same lines
    let bytes = std::fs::read(h.log(&u_main())).unwrap();
    let new = h.log(&u_main()).with_extension("new");
    std::fs::write(&new, &bytes).unwrap();
    std::fs::rename(&new, h.log(&u_main())).unwrap();
    let whole = h.scan(&mut db);
    assert_eq!((whole.transcripts_full, whole.usage.calls), (1, 7), "{whole:?}");
    assert_eq!(tokens(&row(&db, &u_main())), (2030, 5220, 302, 0));
    assert_eq!(responses(&h.ledger()).len(), CALLS + 1);

    let before = (responses(&h.ledger()), hourly(&h.ledger()));
    let mut other = Db::open(&h.tmp.path().join("other.sqlite")).unwrap();
    h.scan(&mut other);
    assert_eq!(tokens(&row(&other, &u_main())), (2030, 5220, 302, 0));
    assert_eq!((responses(&h.ledger()), hourly(&h.ledger())).1, before.1);
    assert_eq!(responses(&h.ledger()).keys().collect::<Vec<_>>(), before.0.keys().collect::<Vec<_>>());
}

/// The index read on in pieces (cut anywhere, mid-line too) has the calls and totals a whole read
/// of the same log has.
#[test]
fn the_usage_read_on_in_pieces_is_a_whole_read_s() {
    let whole = Home::new();
    let mut db_whole = whole.open();
    whole.scan(&mut db_whole);

    let pieces = Home::new();
    let bytes = std::fs::read(pieces.log(&u_main())).unwrap();
    let mut db = pieces.open();
    let cuts = [0, 1, bytes.len() / 3, bytes.len() / 3 + 7, bytes.len() / 2, bytes.len() - 2, bytes.len()];
    std::fs::write(pieces.log(&u_main()), b"").unwrap();
    for w in cuts.windows(2) {
        append(&pieces.log(&u_main()), std::str::from_utf8(&bytes[w[0]..w[1]]).unwrap());
        pieces.scan(&mut db);
    }
    assert_eq!(calls(&db, &u_main()), calls(&db_whole, &u_main()));
    let (a, b) = (row(&db, &u_main()), row(&db_whole, &u_main()));
    assert_eq!((tokens(&a), a.context_tokens, a.context_peak, groups(&a)), (tokens(&b), b.context_tokens, b.context_peak, groups(&b)));
    assert_eq!(responses(&pieces.ledger()).into_iter().map(|(k, v)| (k, (v.0, v.2, v.3, v.4, v.5))).collect::<Vec<_>>(),
        responses(&whole.ledger()).into_iter().map(|(k, v)| (k, (v.0, v.2, v.3, v.4, v.5))).collect::<Vec<_>>());
}

// ---- after agy's cleanup, a rebuild, a damaged ledger ---------------------------------------------

/// A conversation agy cleaned up keeps its usage: its row (a deleted one, decision 14) keeps its
/// calls, a rebuild and a new index give them back from the ledger, turns too; a parent whose
/// subagents agy cleaned up still counts them.
#[test]
fn a_conversation_agy_cleaned_up_keeps_its_usage_through_a_rebuild() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let main_calls = calls(&db, &u_main());
    for id in [u_main(), u_child(), u_grand()] {
        h.clean_up(&id);
    }
    h.scan(&mut db);
    assert!(row(&db, &u_main()).agy.unwrap().transcript_path.is_none(), "agy has no log of it");
    assert_eq!(tokens(&row(&db, &u_main())), (2020, 5200, 297, 0));
    assert_eq!(calls(&db, &u_main()), main_calls);

    // a rebuild empties every row's calls: the ledger gives them all back, the logs agy still has
    // are read over them
    let report = h.indexer().rebuild(&mut db, &mut |_| {}).unwrap().agy.unwrap();
    assert_eq!((report.usage.restored, report.usage.calls), (CALLS, CALLS - 6 - 2 - 1), "{report:?}");
    assert_eq!(calls(&db, &u_main()), main_calls, "the turns too");
    assert_eq!(tokens(&row(&db, &u_main())), (2020, 5200, 297, 0));
    assert_eq!(row(&db, &u_child()).usage_owner, Some(SessionId::agy(u_parent())), "the ledger knows its parent");
    assert_eq!(tokens(&row(&db, &u_parent())), (1950, 120_600, 270, 0));

    let mut fresh = Db::open(&h.tmp.path().join("fresh.sqlite")).unwrap();
    h.scan(&mut fresh);
    assert_eq!(calls(&fresh, &u_main()), main_calls);
    assert_eq!(tokens(&row(&fresh, &u_parent())), (1950, 120_600, 270, 0));
    assert_eq!(responses(&h.ledger()).len(), CALLS);
}

/// A rebuild hands the index's agy calls to the ledger before it empties the index: a ledger that
/// lacks some of them (an older copy put back while ASM ran) still gives them back.
#[test]
fn a_rebuild_hands_the_index_s_agy_calls_to_the_ledger_before_emptying_the_index() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    h.clean_up(&u_main());
    h.scan(&mut db);
    h.ledger().execute("DELETE FROM responses WHERE conversation_id = ?1", [u_main()]).unwrap();
    h.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(calls(&db, &u_main()).len(), 6);
    assert_eq!(tokens(&row(&db, &u_main())), (2020, 5200, 297, 0));
    assert_eq!(responses(&h.ledger()).len(), CALLS);
}

/// agy's whole root gone (agy uninstalled): a rebuild still gives a favorite the calls the ledger
/// has of it besides its package's copy's (its original's read after the favorite was saved).
#[test]
fn a_favorite_keeps_the_ledger_s_calls_through_a_rebuild_with_agy_s_root_gone() {
    let h = Home::new();
    let mut db = h.open();
    h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    agent_session_core::agy::snapshot::save(&h.fav_root(), &h.agy, &row(&db, &u_main())).unwrap();
    h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    append(&h.log(&u_main()), &planner_line(12, "2026-11-20T06:00:00Z", FLASH, (10, 20, 5)));
    h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(tokens(&row(&db, &u_main())), (2030, 5220, 302, 0));
    std::fs::rename(h.agy.root(), h.tmp.path().join("agy-uninstalled")).unwrap();
    let gone = h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap().agy.unwrap();
    assert_eq!(gone.state, AgyState::NoRoot);
    assert_eq!(tokens(&row(&db, &u_main())), (2030, 5220, 302, 0), "a scan without agy's root");

    // every row the rebuild keeps gets the ledger's calls back: the favorite's, and those of the
    // rows a scan without agy's root leaves as they were
    let report = h.fav_indexer().rebuild(&mut db, &mut |_| {}).unwrap().agy.unwrap();
    assert_eq!(report.usage.restored, CALLS + 1, "{report:?}");
    assert!(row(&db, &u_main()).favorite);
    assert_eq!((calls(&db, &u_main()).len(), tokens(&row(&db, &u_main()))), (7, (2030, 5220, 302, 0)), "after the rebuild");
    assert_eq!((calls(&db, &u_parent()).len(), tokens(&row(&db, &u_parent()))), (2, (1950, 120_600, 270, 0)));
    assert_eq!(responses(&h.ledger()).len(), CALLS + 1);
}

/// A subagent agy cleaned up, with its parent, still counts under the parent once the ledger lost
/// what it kept of the two (damaged, made again from the index: the owners come back, the
/// conversations' metadata does not), its grandchild too. Its row is a favorite's (the package
/// names the parent) or what `history.jsonl` keeps of it (nothing names the parent but the
/// ledger's owners, which come before the parent a row names).
#[test]
fn a_subagent_agy_cleaned_up_counts_under_its_parent_after_the_ledger_lost_their_metadata() {
    for favorite in [true, false] {
        let h = Home::new();
        let follow_up = serde_json::json!({ "display": "go on", "timestamp": 1_795_251_800_000_i64, "workspace": "/Users/me/Code/alpha", "conversationId": u_child() });
        std::fs::write(h.agy.root().join("history.jsonl"), format!("{follow_up}\n")).unwrap();
        let mut db = h.open();
        h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
        if favorite {
            agent_session_core::agy::snapshot::save(&h.fav_root(), &h.agy, &row(&db, &u_child())).unwrap();
            h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
        }
        h.clean_up(&u_child());
        h.clean_up(&u_parent());
        h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
        assert_eq!(row(&db, &u_child()).usage_owner, Some(SessionId::agy(u_parent())), "favorite: {favorite}");
        drop(db);
        let path = agy_ledger_path(&h.index_path());
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(PathBuf::from(format!("{}{suffix}", path.display())));
        }
        std::fs::write(&path, b"this is not an SQLite database, only bytes long enough to look like one").unwrap();

        let mut db = h.open();
        for scan in ["the scan that makes the ledger again", "the one after"] {
            let at = format!("favorite: {favorite}, {scan}");
            h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
            let child = row(&db, &u_child());
            assert_eq!(child.favorite, favorite, "{at}");
            assert_eq!((child.usage_owner.clone(), tokens(&child)), (Some(SessionId::agy(u_parent())), (550, 600, 80, 0)), "{at}");
            assert_eq!(owners(&h.ledger())[&u_child()], u_parent(), "{at}");
            assert_eq!(row(&db, &u_grand()).usage_owner, Some(SessionId::agy(u_parent())), "{at}");
            let usage = ledger_usage(&db, None);
            assert_eq!(sum(&usage[&agy_key(&u_parent())].hours), (5, t(1950, 120_600, 270)), "{at}");
        }
    }
}

/// The ledger's owners first: the ledger is damaged (made again: the owners come back from the
/// index, the conversations' metadata does not), then the index is made anew (another version's,
/// a new `ASM_DB`: no agy row, no owner of its own; `rebuild` would keep both). A subagent agy
/// cleaned up that only `history.jsonl` names (its row names no parent) keeps its parent as owner,
/// and its grandchild, which agy still has, keeps counting under that parent in the ledger. That
/// owner is then all that tells the child is a subagent (no parent named, not nested): its calls
/// are still not compared for cache read drops (decision 25, `Db::agy_cache`, agy-p3-cache r1).
#[test]
fn a_subagent_only_history_names_keeps_its_owner_after_a_damaged_ledger_and_a_new_index() {
    let h = Home::new();
    let follow_up = serde_json::json!({ "display": "go on", "timestamp": 1_795_251_800_000_i64, "workspace": "/Users/me/Code/alpha", "conversationId": u_child() });
    std::fs::write(h.agy.root().join("history.jsonl"), format!("{follow_up}\n")).unwrap();
    let mut db = h.open();
    h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    h.clean_up(&u_child());
    h.clean_up(&u_parent());
    h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(row(&db, &u_child()).usage_owner, Some(SessionId::agy(u_parent())));
    drop(db);
    let path = agy_ledger_path(&h.index_path());
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(PathBuf::from(format!("{}{suffix}", path.display())));
    }
    std::fs::write(&path, b"this is not an SQLite database, only bytes long enough to look like one").unwrap();
    let mut db = h.open();
    h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(owners(&h.ledger())[&u_child()], u_parent(), "the ledger made again");
    db.set_user_version_for_test(SCHEMA_VERSION - 1);
    drop(db);
    let mut db = h.open();
    assert!(db.session(&SessionId::agy(u_child())).unwrap().is_none(), "the index was made anew");
    h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(row(&db, &u_child()).agy.and_then(|a| a.parent_id), None, "nothing but the ledger's owners names the parent");
    for scan in ["the new index's first scan", "the scan after"] {
        let ledger = owners(&h.ledger());
        assert_eq!((ledger[&u_child()].as_str(), ledger[&u_grand()].as_str()), (u_parent().as_str(), u_parent().as_str()), "{scan}: the ledger's owners");
        assert_eq!(sum(&ledger_usage(&db, None)[&agy_key(&u_parent())].hours).0, 5, "{scan}: the parent's calls in the ledger");
        assert_eq!(row(&db, &u_child()).usage_owner, Some(SessionId::agy(u_parent())), "{scan}: the child's row");
        assert_eq!(row(&db, &u_grand()).usage_owner, Some(SessionId::agy(u_parent())), "{scan}: the grandchild's row");
        let marks = row(&db, &u_child()).agy.map(|a| (a.parent_id, a.nesting_depth));
        assert_eq!(marks, Some((None, 0)), "{scan}: only the owner tells the child is a subagent");
        let cache = db.agy_cache(&SessionId::agy(u_child())).unwrap();
        assert_eq!((cache.main, cache.calls.len(), cache.comparable_pairs()), (false, 2, 0), "{scan}: the child's calls, not compared");
        h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    }
}

/// A conversation agy cleaned up counts under the owner the ledger recorded when the index has
/// another (an older ledger put back, another index's ledger: set here in the ledger itself). The
/// owner the index had sums again without its calls although nothing else of it changed.
#[test]
fn the_owner_the_index_had_sums_again_when_a_cleaned_up_conversation_counts_under_the_ledger_s() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    assert_eq!(row(&db, &u_grand()).usage_owner, Some(SessionId::agy(u_parent())));
    h.ledger().execute("UPDATE owners SET owner_id = ?1 WHERE conversation_id = ?2", [u_main(), u_grand()]).unwrap();
    h.clean_up(&u_grand());
    let report = h.scan(&mut db);
    assert_eq!(report.usage.regrouped, 1, "{report:?}");
    assert_eq!(row(&db, &u_grand()).usage_owner, Some(SessionId::agy(u_main())));
    assert_eq!(tokens(&row(&db, &u_main())), (2020 + 300, 5200, 297 + 30, 0), "the ledger's owner counts it");
    assert_eq!(tokens(&row(&db, &u_parent())), (1950 - 300, 120_600, 270 - 30, 0), "the index's owner no longer does");
    assert_eq!(owners(&h.ledger())[&u_grand()], u_main());
}

/// A count past 2^40 an index of version 27 recorded in the ledger is none when the ledger gives
/// the call back (the log is gone): the index has what a read of the log would have now; a
/// response with every count past it stays a call, as the ledger counts it, with none of them.
#[test]
fn a_count_past_two_to_the_forty_the_ledger_kept_is_none_when_it_gives_the_call_back() {
    const HUGE: i64 = 1 << 50;
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    h.clean_up(&u_main());
    h.scan(&mut db);
    let ledger = h.ledger();
    ledger.execute("UPDATE responses SET input = ?1 WHERE conversation_id = ?2 AND step_index = 11", rusqlite::params![HUGE, u_main()]).unwrap();
    ledger.execute("UPDATE responses SET input = ?1, cache_read = ?1, output = ?1 WHERE conversation_id = ?2 AND step_index = 9", rusqlite::params![HUGE, u_main()]).unwrap();
    let report = h.indexer().rebuild(&mut db, &mut |_| {}).unwrap().agy.unwrap();
    assert_eq!(report.usage.restored, CALLS, "{report:?}");
    let s = |m: &str| Some(m.to_string());
    let restored = calls(&db, &u_main());
    assert_eq!((restored.len(), &restored[4..]), (6, &[(9, Some(2), None, 0, 0, 0), (11, Some(3), s(FLASH), 0, 0, 40)][..]));
    assert_eq!(tokens(&row(&db, &u_main())), (2020 - 70 - 400, 5200, 297 - 7, 0));
    let again = h.scan(&mut db);
    assert_eq!((again.usage.restored, again.usage.refreshed), (0, 0), "{again:?}");
}

/// A version 1 agy ledger (P1, P2) gets the usage tables in place: its conversations stay (a
/// conversation agy cleaned up before the upgrade still has its row), and its schema is a new
/// ledger's.
#[test]
fn a_version_1_agy_ledger_gets_the_usage_tables_and_keeps_its_conversations() {
    let h = Home::new();
    let root = agent_session_core::config::canonical_root(h.agy.root()).unwrap().to_string_lossy().into_owned();
    {
        let v1 = h.ledger();
        v1.execute_batch(include_str!("fixtures/agy_ledger_v1.sql")).unwrap();
        v1.pragma_update(None, "user_version", 1).unwrap();
        v1.execute(
            "INSERT INTO conversations (source_root, id, project_path, title, first_prompt, started_at, updated_at, user_msg_count, facts, facts_from, seen_at)
             VALUES (?1, ?2, '/Users/me/Code/alpha', 'Kept from version 1', 'hello', 1795000000000, 1795000000000, 1, '{\"facts_from\":\"SummaryDb\"}', 'SummaryDb', 1)",
            [&root, &aid(0x5E)],
        )
        .unwrap();
        v1.execute("INSERT INTO meta (key, value) VALUES ('observed', '3')", []).unwrap();
    }
    let mut db = h.open();
    h.scan(&mut db);
    assert_eq!(row(&db, &aid(0x5E)).title.as_deref(), Some("Kept from version 1"));
    let ledger = h.ledger();
    assert_eq!(ledger.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0)).unwrap(), 2);
    assert_eq!(responses(&ledger).len(), CALLS);
    let kept: String = ledger.query_row("SELECT title FROM conversations WHERE id = ?1", [aid(0x5E)], |r| r.get(0)).unwrap();
    assert_eq!(kept, "Kept from version 1");
    let observed: String = ledger.query_row("SELECT value FROM meta WHERE key = 'observed'", [], |r| r.get(0)).unwrap();
    assert_eq!(observed, "4", "the scan recorded after the 3 before it");

    let fresh = Home::new();
    let mut other = fresh.open();
    fresh.scan(&mut other);
    let schema = |c: &rusqlite::Connection| -> Vec<(String, Option<String>)> {
        let mut stmt = c.prepare("SELECT name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name").unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    };
    let strip = |rows: Vec<(String, Option<String>)>| -> Vec<(String, Option<String>)> {
        rows.into_iter().map(|(n, s)| (n, s.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")))).collect()
    };
    assert_eq!(strip(schema(&ledger)), strip(schema(&fresh.ledger())));
}

/// A damaged agy ledger is moved aside (`usage-ledger-agy.corrupt-<ts>.sqlite`) and made again,
/// and gets the index's calls back; so does one that was deleted.
#[test]
fn a_damaged_or_deleted_agy_ledger_is_filled_again_from_the_index() {
    for damaged in [true, false] {
        let h = Home::new();
        let mut db = h.open();
        h.scan(&mut db);
        let before = (responses(&h.ledger()), owners(&h.ledger()), hourly(&h.ledger()));
        drop(db);
        let path = agy_ledger_path(&h.index_path());
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(PathBuf::from(format!("{}{suffix}", path.display())));
        }
        match damaged {
            true => std::fs::write(&path, b"this is not an SQLite database, only bytes long enough to look like one").unwrap(),
            false => std::fs::remove_file(&path).unwrap(),
        }
        let mut db = h.open();
        h.scan(&mut db);
        let quarantined = std::fs::read_dir(h.tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().starts_with("usage-ledger-agy.corrupt-"));
        assert_eq!(quarantined, damaged);
        let after = (responses(&h.ledger()), owners(&h.ledger()), hourly(&h.ledger()));
        assert_eq!(after.0.keys().collect::<Vec<_>>(), before.0.keys().collect::<Vec<_>>(), "damaged: {damaged}");
        assert_eq!((&after.1, &after.2), (&before.1, &before.2), "damaged: {damaged}");
    }
}

/// Before an index of another version is rebuilt, its agy calls go to the agy ledger.
#[test]
fn an_index_of_another_version_hands_its_agy_calls_to_the_ledger_before_it_is_rebuilt() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    let once: Vec<(String, i64)> = responses(&h.ledger()).into_keys().collect();
    db.set_user_version_for_test(SCHEMA_VERSION - 1);
    drop(db);
    h.ledger().execute_batch("DELETE FROM responses; DELETE FROM usage_hourly; DELETE FROM owners;").unwrap();
    let db = h.open();
    assert_eq!(responses(&h.ledger()).into_keys().collect::<Vec<_>>(), once);
    assert!(calls(&db, &u_main()).is_empty(), "the index was rebuilt");
}

/// A ledger held by another process when the scan records its calls fails the scan as busy (the
/// index stays as it was); the next scan records them.
#[test]
fn an_agy_ledger_held_when_calls_are_recorded_fails_the_scan_as_busy() {
    let h = Home::new();
    let mut db = h.open();
    h.scan(&mut db);
    db.set_busy_timeout(std::time::Duration::from_millis(50)).unwrap();
    append(&h.log(&u_main()), &planner_line(12, "2026-11-20T06:00:00Z", FLASH, (10, 20, 5)));
    let path = agy_ledger_path(&h.index_path());
    let held: Arc<std::sync::Mutex<Option<rusqlite::Connection>>> = Arc::default();
    let hold = held.clone();
    let indexer = h.indexer().with_agy_after_prepare(Arc::new(move || {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
        *hold.lock().unwrap() = Some(conn);
    }));
    let err = indexer.scan(&mut db, &mut |_| {}).unwrap_err();
    assert!(is_busy(&err), "{err:#}");
    assert_eq!(calls(&db, &u_main()).len(), 6, "the index as it was");
    held.lock().unwrap().take();
    let report = h.scan(&mut db);
    assert_eq!(report.usage.calls, 1);
    assert_eq!(responses(&h.ledger()).len(), CALLS + 1);
}

// ---- the other sources ---------------------------------------------------------------------------

/// agy's usage is in its own ledger: Claude's ledger and Codex's, and the Claude and Codex rows,
/// are the same with agy's conversations scanned or not.
#[test]
fn claude_s_and_codex_s_ledgers_are_the_same_with_agy_s_usage_or_without() {
    let scan = |agy: bool| {
        let sb = sandbox();
        let codex = codex_copy("codex", &sb.tmp.path().join("codex"));
        let indexer = Indexer::new(sb.claude.clone(), None).with_codex(codex);
        let indexer = match agy {
            true => indexer.with_agy(agy_copy("agy_usage", &sb.tmp.path().join("agy"))),
            false => indexer.with_agy(AgyDir::new(NO_AGY)),
        };
        let mut db = Db::open(&sb.db_path()).unwrap();
        indexer.scan(&mut db, &mut |_| {}).unwrap();
        let rows: Vec<(String, Option<String>, u64, u64, u64)> = db
            .list_sessions(&Default::default())
            .unwrap()
            .into_iter()
            .filter(|s| s.id.provider() != agent_session_core::model::Provider::Agy)
            .map(|s| (s.id.row_key().to_string(), s.cost_usd.map(|c| format!("{c:.6}")), s.tokens_in, s.tokens_cache_read, s.tokens_out))
            .collect();
        let tmp = sb.tmp.path().to_string_lossy().into_owned();
        let claude = format!("{:?}", db.ledger_usage(None).unwrap()).replace(&tmp, "<TMP>");
        let codex = format!("{:?}", db.codex_ledger_usage(None).unwrap()).replace(&tmp, "<TMP>");
        let files = (ledger_path(&sb.db_path()).exists(), codex_ledger_path(&sb.db_path()).exists(), agy_ledger_path(&sb.db_path()).exists());
        (rows, claude, codex, files)
    };
    let (with, without) = (scan(true), scan(false));
    assert_eq!((&with.0, &with.1, &with.2), (&without.0, &without.1, &without.2));
    assert_eq!((with.3, without.3), ((true, true, true), (true, true, false)));
}

/// `asm` scoped to Claude answers as before agy (decision 8; P4 agy-p4-usage added agy's usage to
/// the unscoped output, `cli_usage_agy.rs`): the same with or without agy's calls in the index.
#[test]
fn asm_output_is_the_same_with_or_without_agy_s_usage() {
    let sb = sandbox();
    let agy = agy_copy("agy_usage", &sb.tmp.path().join("agy"));
    let run = |db: &Path, agy: &Path, args: &[&str]| -> (i32, String, String) {
        let out = assert_cmd::cargo::cargo_bin_cmd!("asm")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_APP_DATA_DIR")
            .env("ASM_CLAUDE_DIR", sb.root())
            .env("ASM_CODEX_DIR", NO_CODEX)
            .env("ASM_AGY_DIR", agy)
            .env("ASM_DB", db)
            .env("ASM_FAVORITES_DIR", sb.tmp.path().join("fav"))
            .env("NO_COLOR", "1")
            .env("TZ", "UTC")
            .args(args)
            .output()
            .unwrap();
        let norm = |b: Vec<u8>| {
            let s = String::from_utf8_lossy(&b).replace(&db.to_string_lossy().into_owned(), "<DB>");
            let s = regex::Regex::new(r" · \d+\.\d+s").unwrap().replace_all(&s, " · <T>s").into_owned();
            let s = regex::Regex::new(r#""elapsed_ms": \d+"#).unwrap().replace_all(&s, r#""elapsed_ms": <T>"#).into_owned();
            regex::Regex::new(r"size: [0-9.]+[BKMG]").unwrap().replace_all(&s, "size: <SZ>").into_owned()
        };
        (out.status.code().unwrap_or(-1), norm(out.stdout), norm(out.stderr))
    };
    let (a, b) = (sb.tmp.path().join("a/index.sqlite"), sb.tmp.path().join("b/index.sqlite"));
    assert_eq!(run(&a, Path::new(NO_AGY), &["index"]).0, 0);
    assert_eq!(run(&b, agy.root(), &["index"]).0, 0);
    assert!(!Db::open_read_only(&b).unwrap().agy_calls(&SessionId::agy(u_main())).unwrap().is_empty(), "b has agy's calls");
    for args in [
        &["cost", "--provider", "claude", "--no-scan"][..],
        &["cost", "--provider", "claude", "--json", "--no-scan"],
        &["cost", "--provider", "claude", "--compare", "--no-scan"],
        &["cache", "--provider", "claude", "-d", "0", "--no-scan"],
        &["cache", "--provider", "claude", "-d", "0", "--json", "--no-scan"],
    ] {
        assert_eq!(run(&a, Path::new(NO_AGY), args), run(&b, agy.root(), args), "asm {args:?}");
    }
}

// ---- favorites -----------------------------------------------------------------------------------

/// A favorite's usage is its original's while agy has it, read on from a mark of its own (the
/// row's mark is the package's copy's); once agy cleaned the original up, its calls stay, and a
/// rebuild has them from the package and the ledger.
#[test]
fn a_favorite_s_usage_is_its_original_s_read_on_then_the_ledger_s() {
    let h = Home::new();
    let mut db = h.open();
    h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    agent_session_core::agy::snapshot::save(&h.fav_root(), &h.agy, &row(&db, &u_main())).unwrap();
    let first = h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap().agy.unwrap();
    assert!(row(&db, &u_main()).favorite);
    assert_eq!((first.originals_read, first.originals_appended), (1, 0), "{first:?}");
    assert_eq!(tokens(&row(&db, &u_main())), (2020, 5200, 297, 0));

    append(&h.log(&u_main()), &planner_line(12, "2026-11-20T06:00:00Z", FLASH, (10, 20, 5)));
    let on = h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap().agy.unwrap();
    assert_eq!((on.originals_read, on.originals_appended, on.usage.calls), (0, 1, 1), "{on:?}");
    assert_eq!(tokens(&row(&db, &u_main())), (2030, 5220, 302, 0), "the original's new call, not in the package");
    let quiet = h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap().agy.unwrap();
    assert_eq!((quiet.originals_read, quiet.originals_appended, quiet.usage.calls), (0, 0, 0), "{quiet:?}");

    h.clean_up(&u_main());
    h.fav_indexer().scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(tokens(&row(&db, &u_main())), (2030, 5220, 302, 0));
    h.fav_indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert!(row(&db, &u_main()).favorite);
    assert_eq!(tokens(&row(&db, &u_main())), (2030, 5220, 302, 0), "the package's calls and the ledger's");
    assert_eq!(calls(&db, &u_main()).len(), 7);
}

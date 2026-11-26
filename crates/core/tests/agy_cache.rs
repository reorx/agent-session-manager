//! agy cache read drops (plan `2026-11-24-agy-integration`, P3 `usage-cache.md` §3, agy-p3-cache):
//! in step order, adjacent calls of a main conversation are compared; one that read 10,000 or more
//! tokens fewer from the cache than the call before is a drop, its cause `model_switch` when both
//! models are known and their base names (`pricing::agy_base_model`) differ, else unknown (agy logs
//! no cache writes, TTL or request settings). A subagent's calls (a parent, an orphan's too,
//! `nesting_depth > 0`, or usage counted under another row) are not compared (decision 25); a
//! response without usage is no call (decision 30). The detail panel's cards and the cache report
//! read the same diagnosis
//! (`agy::cache::diagnose` through `Db::agy_cache`). Fixture: `fixtures/agy_cache/`
//! (`gen_fixtures.py::agy_cache_main`), worked out by hand there.

mod common;

use std::path::PathBuf;

use agent_session_core::agy::AgyDir;
use agent_session_core::agy::cache::{AgyCache, DropCause, MIN_DROP, diagnose};
use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::index::{Db, Indexer, ListFilter};
use agent_session_core::model::{AgyCall, CacheGroup, CacheQuery, ConvItem, Provider, SessionId, SessionSummary};
use common::*;

fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

fn c_main() -> String { aid(0x71) }
fn c_child() -> String { aid(0x72) }
fn c_orphan() -> String { aid(0x73) }
fn c_deep() -> String { aid(0x74) }
fn c_steady() -> String { aid(0x75) }
fn c_single() -> String { aid(0x76) }
fn c_nocall() -> String { aid(0x77) }

const NEON: &str = "gemini-4-neon-high";
const NEON_LOW: &str = "gemini-4-neon-low";
const FLASH: &str = "gemini-3.8-flash-low";

fn call(step: i64, model: Option<&str>, input: u64, cache_read: u64) -> AgyCall {
    AgyCall { conversation_id: "c".into(), step_index: step, model: model.map(Into::into), input, cache_read, output: 1, ..Default::default() }
}

/// (step, compared, dropped, cause, the model changed from) of each call.
type Seen = (i64, bool, Option<u64>, Option<DropCause>, Option<String>);

fn seen(d: &AgyCache) -> Vec<Seen> {
    d.calls.iter().map(|c| (c.call.step_index, c.comparable, c.dropped, c.drop_cause(), c.model_changed_from.clone())).collect()
}

fn s(step: i64, compared: bool, dropped: Option<u64>, cause: Option<DropCause>, from: Option<&str>) -> Seen {
    (step, compared, dropped, cause, from.map(Into::into))
}

// ---- the rule ----------------------------------------------------------------------------------

/// A drop is the call before reading 10,000 tokens or more from the cache than this call: the
/// threshold itself is one, 9,999 is not, a gain is not; the first call has nothing to compare.
#[test]
fn a_drop_is_ten_thousand_or_more_tokens_fewer_read_than_the_call_before() {
    assert_eq!(MIN_DROP, 10_000);
    let d = diagnose(
        vec![
            call(1, Some(NEON), 1_000, 0),
            call(3, Some(NEON), 500, 30_000),
            call(5, Some(NEON), 2_000, 20_000),
            call(7, Some(NEON), 1_000, 10_001),
            call(9, Some(NEON), 1_000, 10_001),
            call(11, Some(NEON), 9_000, 0),
        ],
        true,
    );
    assert!(d.main);
    assert_eq!(
        seen(&d),
        vec![
            s(1, false, None, None, None),
            s(3, true, None, None, None),
            s(5, true, Some(10_000), Some(DropCause::Unknown), None),
            s(7, true, None, None, None),
            s(9, true, None, None, None),
            s(11, true, Some(10_001), Some(DropCause::Unknown), None),
        ]
    );
    assert_eq!((d.comparable_pairs(), d.drops()), (5, 2));
}

/// The model changed when both are known and their base names differ: another effort of the same
/// model is none, a call without a model is none. A drop after a model change has that as its
/// cause; a model change without a drop is still observed.
#[test]
fn a_model_change_is_another_base_model_and_is_a_drop_s_cause() {
    let d = diagnose(
        vec![
            call(1, Some(NEON), 1_000, 40_000),
            call(2, Some(NEON_LOW), 1_000, 41_000),
            call(3, Some(FLASH), 20_000, 0),
            call(4, Some(NEON), 25_000, 0),
            call(5, None, 1_000, 30_000),
            call(6, Some(FLASH), 1_000, 0),
            call(7, Some("claude-opus-5-5-high"), 1_000, 0),
            call(8, Some("claude-opus-5-5-low"), 1_000, 0),
        ],
        true,
    );
    assert_eq!(
        seen(&d),
        vec![
            s(1, false, None, None, None),
            s(2, true, None, None, None),
            s(3, true, Some(41_000), Some(DropCause::ModelSwitch), Some(NEON_LOW)),
            s(4, true, None, None, Some(FLASH)),
            s(5, true, None, None, None),
            s(6, true, Some(30_000), Some(DropCause::Unknown), None),
            s(7, true, None, None, Some(FLASH)),
            s(8, true, None, None, None),
        ]
    );
}

/// A subagent's conversation is not compared at all: no pair, no drop, no model change, its calls
/// kept as they are.
#[test]
fn a_subagent_s_calls_are_not_compared() {
    let calls = vec![call(1, Some(NEON), 100, 50_000), call(3, Some(FLASH), 100, 0)];
    let d = diagnose(calls.clone(), false);
    assert!(!d.main);
    assert_eq!(seen(&d), vec![s(1, false, None, None, None), s(3, false, None, None, None)]);
    assert_eq!(d.calls.iter().map(|c| c.call.clone()).collect::<Vec<_>>(), calls);
    assert_eq!((d.comparable_pairs(), d.drops()), (0, 0));
}

/// SplitMix64: random cases that are the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// For any calls, in any order: they are diagnosed in step order; each but the first of a main
/// conversation is compared with the one before it, a drop exactly when it read at least 10,000
/// fewer, the model changed exactly when both base names are known and differ; a subagent's are
/// never compared.
#[test]
fn any_calls_are_diagnosed_by_the_rule_in_step_order() {
    let models = [Some(NEON), Some(NEON_LOW), Some(FLASH), Some("gemini-3.8-flash-high"), Some("claude-opus-5-5-high"), None];
    let reads = [0, 1, 9_999, 10_000, 10_001, 30_000, 39_999, 40_000, 120_000];
    let mut rng = Rng(0xa9e1_cace);
    for _ in 0..500 {
        let n = rng.below(12) as usize;
        let mut calls: Vec<AgyCall> = (0..n)
            .map(|i| {
                let model = models[rng.below(models.len() as u64) as usize];
                let read = reads[rng.below(reads.len() as u64) as usize] + rng.below(3);
                call(2 * i as i64 + 1, model, rng.below(5_000), read)
            })
            .collect();
        let ordered = calls.clone();
        for i in (1..calls.len()).rev() {
            calls.swap(i, rng.below(i as u64 + 1) as usize);
        }
        let main = diagnose(calls.clone(), true);
        assert_eq!(main.calls.iter().map(|c| c.call.clone()).collect::<Vec<_>>(), ordered);
        for (i, c) in main.calls.iter().enumerate() {
            let Some(prev) = i.checked_sub(1).map(|p| &ordered[p]) else {
                assert_eq!((c.comparable, c.dropped, c.model_changed_from.as_deref()), (false, None, None));
                continue;
            };
            assert!(c.comparable);
            let lost = prev.cache_read.saturating_sub(c.call.cache_read);
            assert_eq!(c.dropped, (prev.cache_read >= c.call.cache_read + 10_000).then_some(lost));
            let changed = match (&prev.model, &c.call.model) {
                (Some(a), Some(b)) => agent_session_core::pricing::agy_base_model(a) != agent_session_core::pricing::agy_base_model(b),
                _ => false,
            };
            assert_eq!(c.model_changed_from.as_deref(), changed.then(|| prev.model.as_deref().unwrap()));
            let cause = c.dropped.map(|_| if changed { DropCause::ModelSwitch } else { DropCause::Unknown });
            assert_eq!(c.drop_cause(), cause);
        }
        let sub = diagnose(calls, false);
        assert!(sub.calls.iter().all(|c| !c.comparable && c.dropped.is_none() && c.model_changed_from.is_none()));
    }
}

// ---- the index -----------------------------------------------------------------------------------

/// An index of the `agy_cache` root alone (no Claude session, no Codex home), its agy ledger
/// beside it.
struct Home {
    tmp: tempfile::TempDir,
    agy: AgyDir,
}

impl Home {
    fn new() -> Home {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("claude/projects")).unwrap();
        let agy = agy_copy("agy_cache", &tmp.path().join("agy"));
        Home { tmp, agy }
    }

    fn indexer(&self) -> Indexer {
        Indexer::new(ClaudeDir::new(self.tmp.path().join("claude")), None).with_agy(self.agy.clone())
    }

    fn open(&self) -> Db {
        Db::open(&self.tmp.path().join("index.sqlite")).unwrap()
    }

    fn scanned(&self) -> Db {
        let mut db = self.open();
        self.indexer().scan(&mut db, &mut |_| {}).unwrap();
        db
    }

    fn log(&self, id: &str) -> PathBuf {
        self.agy.root().join("brain").join(id).join(".system_generated/logs/transcript_full.jsonl")
    }

    /// What agy's cleanup leaves of conversation `id`: no summary row, no brain directory, no
    /// conversation database.
    fn clean_up(&self, id: &str) {
        rusqlite::Connection::open(self.agy.summary_db())
            .unwrap()
            .execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [id])
            .unwrap();
        std::fs::rename(self.agy.brain_session_dir(id), self.tmp.path().join(format!("cleaned-{id}"))).unwrap();
        std::fs::remove_file(self.agy.conv_db(id)).unwrap();
    }
}

fn cache(db: &Db, native: &str) -> AgyCache {
    db.agy_cache(&SessionId::agy(native)).unwrap()
}

/// c_main's calls as the fixture works them out: drops at step 7 (10,000, the threshold, cause
/// unknown), 15 (29,000 after neon-low to flash-low: model_switch) and 20 (25,000, a call without a
/// model: unknown); step 9's 9,999 is none; step 11 has no usage and is no call (as 0 it would be
/// a drop); neon-high to neon-low (13) is no model change; flash-low back to neon-high (17) is one,
/// without a drop.
fn c_main_seen() -> Vec<Seen> {
    use DropCause::*;
    vec![
        s(1, false, None, None, None),
        s(3, true, None, None, None),
        s(5, true, None, None, None),
        s(7, true, Some(10_000), Some(Unknown), None),
        s(9, true, None, None, None),
        s(13, true, None, None, None),
        s(15, true, Some(29_000), Some(ModelSwitch), Some(NEON_LOW)),
        s(17, true, None, None, Some(FLASH)),
        s(18, true, None, None, None),
        s(20, true, Some(25_000), Some(Unknown), None),
        s(22, true, None, None, None),
    ]
}

#[test]
fn a_main_conversation_s_drops_and_model_changes_are_where_the_fixture_says() {
    let db = Home::new().scanned();
    let d = cache(&db, &c_main());
    assert!(d.main);
    assert_eq!(seen(&d), c_main_seen());
    assert_eq!((d.comparable_pairs(), d.drops()), (10, 3));
    // the calls are the index's, with their turns: step 22 follows four inputs (on an AUTO card)
    assert_eq!(d.calls.iter().map(|c| c.call.turn).collect::<Vec<_>>(), [1, 1, 2, 2, 2, 2, 3, 4, 4, 4, 4].map(Some));
    assert_eq!(d.calls.iter().map(|c| c.call.clone()).collect::<Vec<_>>(), db.agy_calls(&SessionId::agy(c_main())).unwrap());
}

/// A subagent's conversation is not diagnosed, whichever of decision 25's marks it has: a parent
/// that counts its usage (0x72, nested too), only a parent agy does not have (the orphan 0x73,
/// which counts under itself and is not nested), only `nesting_depth > 0` (0x74, no parent named).
/// Each has a 50,000 drop, none is reported; its calls are still there to show its cache reads.
/// The third mark, usage counted under another row with neither of the others, is a conversation
/// agy cleaned up whose metadata is lost: `tests/agy_usage.rs::a_subagent_only_history_names_keeps_its_owner_after_a_damaged_ledger_and_a_new_index`.
#[test]
fn a_subagent_s_conversation_is_not_diagnosed_and_keeps_its_calls() {
    let db = Home::new().scanned();
    // (id, parent named, nesting_depth, owner): each mark alone
    let marks = [
        (c_child(), Some(c_main()), 1, Some(SessionId::agy(c_main()))),
        (c_orphan(), Some(aid(0x7F)), 0, None),
        (c_deep(), None, 1, None),
    ];
    for (id, parent, depth, owner) in marks {
        let row = db.session(&SessionId::agy(&id)).unwrap().unwrap();
        let agy = row.agy.as_ref().unwrap();
        assert_eq!((agy.parent_id.clone(), agy.nesting_depth, row.usage_owner.clone()), (parent, depth, owner), "{id}'s marks");
        let d = cache(&db, &id);
        assert!(!d.main, "{id}");
        assert_eq!(seen(&d), vec![s(1, false, None, None, None), s(3, false, None, None, None)], "{id}");
        assert_eq!(d.calls.iter().map(|c| c.call.cache_read).collect::<Vec<_>>(), [50_000, 0], "{id}");
    }
}

/// No drop across compared pairs, nothing to compare (one call) and no call at all are three
/// answers; a row that is not agy's, or not there, has no calls and is no main conversation.
#[test]
fn zero_drops_one_call_and_no_call_are_told_apart() {
    let db = Home::new().scanned();
    let steady = cache(&db, &c_steady());
    assert!(steady.main);
    assert_eq!((steady.calls.len(), steady.comparable_pairs(), steady.drops()), (3, 2, 0));
    let single = cache(&db, &c_single());
    assert!(single.main);
    assert_eq!((single.calls.len(), single.comparable_pairs(), single.drops()), (1, 0, 0));
    let none = cache(&db, &c_nocall());
    assert!(none.main && none.calls.is_empty());
    for id in [SessionId::claude(S1), SessionId::codex(c_main()), SessionId::agy(aid(0x7E))] {
        let d = db.agy_cache(&id).unwrap();
        assert!(!d.main && d.calls.is_empty(), "{id}");
    }
}

/// The diagnosis comes from the index's calls: the log read on in pieces (cut anywhere, mid-line
/// too) gives a whole read's, and after agy cleaned the conversations up (the ledger kept their
/// calls) a rebuild and a new index give it again; its subagent stays undiagnosed.
#[test]
fn the_diagnosis_is_a_whole_read_s_read_in_pieces_and_after_agy_cleans_up() {
    let h = Home::new();
    let bytes = std::fs::read(h.log(&c_main())).unwrap();
    let mut db = h.open();
    let lines: Vec<usize> = bytes.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1).collect();
    let mut cuts = vec![0, 1, lines[2], lines[2] + 9, lines[9], lines[14] - 3, bytes.len() - 1, bytes.len()];
    cuts.sort_unstable();
    std::fs::write(h.log(&c_main()), b"").unwrap();
    for w in cuts.windows(2) {
        append(&h.log(&c_main()), std::str::from_utf8(&bytes[w[0]..w[1]]).unwrap());
        h.indexer().scan(&mut db, &mut |_| {}).unwrap();
    }
    assert_eq!(seen(&cache(&db, &c_main())), c_main_seen());

    h.clean_up(&c_main());
    h.clean_up(&c_child());
    h.indexer().scan(&mut db, &mut |_| {}).unwrap();
    h.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert!(db.session(&SessionId::agy(c_main())).unwrap().unwrap().agy.unwrap().transcript_path.is_none(), "agy has no log of it");
    assert_eq!(seen(&cache(&db, &c_main())), c_main_seen());
    assert!(!cache(&db, &c_child()).main, "the ledger knows its parent");
    let mut fresh = Db::open(&h.tmp.path().join("fresh.sqlite")).unwrap();
    h.indexer().scan(&mut fresh, &mut |_| {}).unwrap();
    assert_eq!(seen(&cache(&fresh, &c_main())), c_main_seen());
    assert!(!cache(&fresh, &c_child()).main);
}

/// Every call of c_main is on the card of its response: its turn's, the automatic card's for the
/// call after a system message between turns (whose `turn` still says 4).
#[test]
fn every_call_is_on_the_card_of_its_response() {
    let h = Home::new();
    let conv = agent_session_core::agy::conversation::read_conversation(&h.log(&c_main()), None).unwrap();
    let reading = conv.agy.as_ref().expect("an agy log's reading");
    let label = |item: usize| match &conv.items[item] {
        ConvItem::Turn(t) => t.number.map_or("AUTO".to_string(), |n| format!("TURN {n}")),
        ConvItem::Compact(_) => "compact".into(),
    };
    let placed: Vec<(i64, String)> = [1, 3, 5, 7, 9, 13, 15, 17, 18, 20, 22]
        .into_iter()
        .map(|step| (step, label(reading.card_for_step(step).unwrap_or_else(|| panic!("step {step} on no card")))))
        .collect();
    let expected = [
        (1, "TURN 1"), (3, "TURN 1"), (5, "TURN 2"), (7, "TURN 2"), (9, "TURN 2"), (13, "TURN 2"),
        (15, "TURN 3"), (17, "TURN 4"), (18, "TURN 4"), (20, "TURN 4"), (22, "AUTO"),
    ];
    assert_eq!(placed, expected.map(|(s, l)| (s, l.to_string())));
    assert_eq!(reading.card_for_step(0), None, "an input is no response");
    assert_eq!(reading.card_for_step(99), None);
    // a conversation of which only the history is left has no log to place calls on
    let claude = agent_session_core::claude::conversation::conversation_from_history(&[], None);
    assert!(claude.agy.is_none());
}

// ---- the cache report ----------------------------------------------------------------------------

fn listed(db: &Db) -> Vec<SessionSummary> {
    db.list_sessions(&ListFilter::default()).unwrap()
}

fn ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso).unwrap().timestamp_millis()
}

/// The cache report counts agy's calls apart from Claude's rebuilds: agy's cache reads, its
/// compared pairs and drops (`None` without a compared pair: no data is not zero), by row, by
/// group, filtered by the time of the later call of a pair and by base model. Claude's part is the
/// same with agy's rows given or not.
#[test]
fn the_cache_report_counts_agy_s_drops_apart_from_claude_s_rebuilds() {
    let sb = sandbox();
    let agy = agy_copy("agy_cache", &sb.tmp.path().join("agy"));
    let mut db = Db::open(&sb.db_path()).unwrap();
    Indexer::new(sb.claude.clone(), None).with_agy(agy).scan(&mut db, &mut |_| {}).unwrap();
    let all = listed(&db);
    let claude: Vec<SessionSummary> = all.iter().filter(|s| s.id.provider() == Provider::Claude).cloned().collect();
    assert!(!claude.is_empty() && claude.len() < all.len());

    let everything = CacheQuery { since_ms: None, until_ms: None, model: None, group: Some(CacheGroup::Model) };
    let report = db.query_cache(&everything, &all).unwrap();
    let alone = db.query_cache(&everything, &claude).unwrap();
    assert!(alone.totals.calls > 0 && alone.totals.rebuilds > 0, "the Claude fixture has calls and rebuilds");
    assert_eq!(json(&report.totals), json(&alone.totals), "Claude's totals");
    assert_eq!(json(&report.sessions), json(&alone.sessions), "Claude's sessions");
    let groups = |r: &agent_session_core::model::CacheReport| r.groups.iter().map(|(k, v)| (k.clone(), json(v))).collect::<Vec<_>>();
    assert_eq!(groups(&report), groups(&alone), "Claude's groups");
    assert_eq!(alone.agy.totals.calls, 0);

    // c_main 11 calls, the three subagents 2 each, steady 3, single 1: 21 calls; 10 + 2 pairs
    let t = &report.agy.totals;
    let input = 1_000 + 500 + 2_000 + 3_000 + 1_000 + 999 + 20_000 + 25_000 + 1_000 + 500 + 2_000 + 3 * 200 + 2_000 + 800;
    let read = 30_000 + 50_000 + 40_000 + 30_001 + 29_000 + 26_000 + 1_000 + 3 * 50_000 + 2_500;
    assert_eq!((t.calls, t.input_tokens, t.cache_read_tokens), (21, input + read, read));
    assert!((t.hit_rate.unwrap() - read as f64 / (input + read) as f64).abs() < 1e-12);
    assert_eq!((t.comparable_pairs, t.read_drops, t.model_switch_drops), (12, Some(3), 1));
    let by = |native: &str| &report.agy.sessions[SessionId::agy(native).row_key()];
    assert_eq!((by(&c_main()).calls, by(&c_main()).comparable_pairs, by(&c_main()).read_drops), (11, 10, Some(3)));
    assert_eq!((by(&c_steady()).comparable_pairs, by(&c_steady()).read_drops), (2, Some(0)), "zero drops");
    assert_eq!((by(&c_single()).calls, by(&c_single()).read_drops), (1, None), "nothing compared");
    assert_eq!((by(&c_child()).calls, by(&c_child()).cache_read_tokens, by(&c_child()).read_drops), (2, 50_000, None), "a subagent");
    assert!(!report.agy.sessions.contains_key(SessionId::agy(c_nocall()).row_key()), "no call");
    // groups by base model: neon's two efforts are one; the call without a model has no key
    let keys: Vec<Option<&str>> = report.agy.groups.keys().map(Option::as_deref).collect();
    assert_eq!(keys, [None, Some("gemini-3.8-flash"), Some("gemini-4-neon")]);
    assert_eq!(report.agy.groups[&Some("gemini-4-neon".into())].calls, 13);
    assert_eq!(report.agy.groups[&Some("gemini-3.8-flash".into())].read_drops, Some(1), "step 15, after the model change");
    assert_eq!(report.agy.groups[&None].read_drops, Some(1), "step 20");

    // the later call's time: from 09:15 on c_main's steps 15–22 (two drops), the orphan's and the
    // nested one's calls, and the next day's
    let since = CacheQuery { since_ms: Some(ms("2026-11-23T09:15:00Z")), until_ms: Some(ms("2026-11-24T00:00:00Z")), model: None, group: Some(CacheGroup::Day) };
    let r = db.query_cache(&since, &all).unwrap();
    assert_eq!((r.agy.totals.calls, r.agy.totals.comparable_pairs, r.agy.totals.read_drops), (5 + 3 * 2, 5, Some(2)));
    // local days of the calls in range (the machine's zone, as `asm cache --by day`)
    let days: std::collections::BTreeSet<Option<String>> = ["2026-11-23T09:20:10Z", "2026-11-23T09:40:10Z", "2026-11-23T10:30:30Z"]
        .into_iter()
        .map(|t| Some(chrono::DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()))
        .collect();
    assert_eq!(r.agy.groups.keys().cloned().collect::<std::collections::BTreeSet<_>>(), days);
    assert_eq!(r.agy.groups.values().map(|g| g.calls).sum::<u64>(), 11);
    // a base model, as `asm cache --model` gives it: every effort of it
    let neon = CacheQuery { model: Some("gemini-4-neon".into()), group: None, ..since };
    let r = db.query_cache(&neon, &all).unwrap();
    assert_eq!((r.agy.totals.calls, r.agy.totals.read_drops), (3, Some(0)));
    let flash = CacheQuery { model: Some("gemini-3.8-flash".into()), since_ms: None, until_ms: None, group: None };
    let r = db.query_cache(&flash, &all).unwrap();
    assert_eq!((r.agy.totals.calls, r.agy.totals.comparable_pairs, r.agy.totals.read_drops, r.agy.totals.model_switch_drops), (7, 1, Some(1), 1));
}

fn json(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).unwrap()
}

/// `asm cache` scoped to Claude prints nothing of agy (decision 8; P4 agy-p4-usage shows agy's
/// drops unscoped and with `--provider agy`, `cli_usage_agy.rs`): the same with this root's drops
/// in the index as without agy.
#[test]
fn asm_cache_is_the_same_with_or_without_agy_s_drops() {
    let sb = sandbox();
    let agy = agy_copy("agy_cache", &sb.tmp.path().join("agy"));
    let run = |db: &std::path::Path, agy: &std::path::Path, args: &[&str]| -> (i32, String, String) {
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
            regex::Regex::new(r#""elapsed_ms": \d+"#).unwrap().replace_all(&s, r#""elapsed_ms": <T>"#).into_owned()
        };
        (out.status.code().unwrap_or(-1), norm(out.stdout), norm(out.stderr))
    };
    let (a, b) = (sb.tmp.path().join("a/index.sqlite"), sb.tmp.path().join("b/index.sqlite"));
    assert_eq!(run(&a, std::path::Path::new(NO_AGY), &["index"]).0, 0);
    assert_eq!(run(&b, agy.root(), &["index"]).0, 0);
    assert_eq!(Db::open_read_only(&b).unwrap().agy_cache(&SessionId::agy(c_main())).unwrap().drops(), 3, "b has agy's drops");
    for args in [
        &["cache", "--provider", "claude", "-d", "0", "--no-scan"][..],
        &["cache", "--provider", "claude", "-d", "0", "--json", "--no-scan"],
        &["cache", "--provider", "claude", "-d", "0", "--by", "model", "--no-scan"],
        &["cache", "--provider", "claude", "-d", "0", "--by", "day", "--json", "--no-scan"],
        &["cache", "--provider", "claude", "-d", "0", "--sort", "hit", "-n", "0", "--no-scan"],
        &["cache", "--provider", "claude", &c_main(), "--no-scan"],
        &["cache", "--provider", "claude", S1, "--calls", "--json", "--no-scan"],
    ] {
        assert_eq!(run(&a, std::path::Path::new(NO_AGY), args), run(&b, agy.root(), args), "asm {args:?}");
    }
}

/// For the reconciliation with `scripts/agy-usage/expected_usage.py` on a frozen copy: an index
/// `asm index` built of it (`ASM_AGY_DROPS_DB`, opened read only) gives, in `ASM_AGY_DROPS_OUT`
/// (a directory under tmp/), `drops.tsv` in the columns of the ref's and `pairs.tsv`
/// (conversation, main, calls, comparable, drops) of every agy row, both sorted.
/// `ASM_AGY_DROPS_DB=… ASM_AGY_DROPS_OUT=… cargo test -p agent-session-core --test agy_cache real_index_drops -- --ignored`
#[test]
#[ignore = "needs an index of a frozen agy copy and an output directory under tmp/"]
fn real_index_drops() {
    let db = Db::open_read_only(std::path::Path::new(&std::env::var("ASM_AGY_DROPS_DB").expect("set ASM_AGY_DROPS_DB"))).unwrap();
    let out = PathBuf::from(std::env::var("ASM_AGY_DROPS_OUT").expect("set ASM_AGY_DROPS_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    let rows = db.list_sessions(&ListFilter { provider: Some(Provider::Agy), ..Default::default() }).unwrap();
    let (mut drops, mut pairs) = (Vec::new(), Vec::new());
    for s in &rows {
        let cache = db.agy_cache(&s.id).unwrap();
        let id = s.id.native();
        pairs.push(format!("{id}\t{}\t{}\t{}\t{}", u8::from(cache.main), cache.calls.len(), cache.comparable_pairs(), cache.drops()));
        for (prev, c) in cache.calls.iter().zip(cache.calls.iter().skip(1)) {
            let (Some(dropped), Some(cause)) = (c.dropped, c.drop_cause()) else { continue };
            let reason = serde_json::to_value(cause).unwrap();
            let opt = |m: &Option<String>| m.clone().unwrap_or_default();
            drops.push(format!(
                "{id}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{dropped}\t{}",
                c.call.turn.map(|t| t.to_string()).unwrap_or_default(),
                prev.call.step_index,
                c.call.step_index,
                opt(&prev.call.model),
                opt(&c.call.model),
                prev.call.cache_read,
                c.call.cache_read,
                reason.as_str().unwrap()
            ));
        }
    }
    drops.sort();
    pairs.sort();
    let header = "conversation\tturn\tprev_step\tstep\tprev_model\tmodel\tprev_cache_read\tcache_read\tdropped\treason";
    std::fs::write(out.join("drops.tsv"), format!("{header}\n{}", drops.iter().map(|l| format!("{l}\n")).collect::<String>())).unwrap();
    std::fs::write(out.join("pairs.tsv"), format!("conversation\tmain\tcalls\tcomparable\tdrops\n{}", pairs.iter().map(|l| format!("{l}\n")).collect::<String>())).unwrap();
    println!("{} rows, {} drops", rows.len(), drops.len());
}

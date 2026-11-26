//! Behavior (Codex P0): sessions are told apart by their source and native id, projects by their
//! real path. Claude's row keys stay the bare ids, its encoded project directory names become
//! aliases of the path-keyed projects, and a row of another source never passes for Claude's.

mod common;

use std::path::Path;

use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::claude::history::history_prompts;
use agent_session_core::favorites::{self, Trash};
use agent_session_core::index::{Db, IndexState, Indexer, ListFilter};
use agent_session_core::model::{
    CacheBreak, CacheBreakCause, CacheCallFacts, CacheQuery, Carrier, IndexedCacheBreak, IndexedCacheCall, MessageRow, Origin,
    Provider, Reader, Resumable, Role, SessionId, SessionSummary, TextKind, Tokens, UsageRow,
};
use agent_session_core::session::resume_command;
use agent_session_core::search::fts::{self, FtsQuery, FtsRoles};
use agent_session_core::search::query::Query;
use agent_session_core::search::sessions::{Engine, KindSet, SearchOptions};
use common::*;

fn scan(claude: &ClaudeDir, db: &mut Db) {
    Indexer::new(claude.clone(), None).scan(db, &mut |_| {}).unwrap();
}

fn claude(id: &str) -> SessionId {
    SessionId::claude(id)
}

// ---------------------------------------------------------------------------------------------
// Identity and row keys

#[test]
fn a_claude_session_keeps_its_bare_id_as_its_row_key() {
    let id = claude(S1);
    assert_eq!(id.provider(), Provider::Claude);
    assert_eq!((id.native(), id.row_key()), (S1, S1));
    assert_eq!(SessionId::from_row_key(S1), id);
    let anonymous = "history:-Users-me-Code-beta:1788000000000";
    let id = SessionId::from_row_key(anonymous);
    assert_eq!((id.provider(), id.native(), id.row_key()), (Provider::Claude, anonymous, anonymous), "a made-up history id is Claude's too");
}

#[test]
fn a_codex_thread_has_the_reserved_prefix_and_is_read_back_from_it() {
    let id = SessionId::codex(S1);
    assert_eq!(id.provider(), Provider::Codex);
    assert_eq!(id.row_key(), format!("codex:{S1}"));
    assert_eq!(id.native(), S1, "the id handed to the client is the original one");
    assert_eq!(SessionId::from_row_key(&format!("codex:{S1}")), id);
    assert_ne!(id, claude(S1), "the same native id of two sources is two sessions");
    assert_eq!(SessionId::new(Provider::Codex, S1), id);
}

#[test]
fn an_identity_is_written_and_read_as_its_row_key() {
    assert_eq!(serde_json::to_string(&claude(S1)).unwrap(), format!("\"{S1}\""));
    assert_eq!(serde_json::to_string(&SessionId::codex(S1)).unwrap(), format!("\"codex:{S1}\""));
    let back: SessionId = serde_json::from_str(&format!("\"codex:{S1}\"")).unwrap();
    assert_eq!(back, SessionId::codex(S1));
    assert_eq!(claude(S1).to_string(), S1);
}

// ---------------------------------------------------------------------------------------------
// Projects by real path, encoded directory names as aliases

/// A Claude data directory written by hand: one user record per transcript, with or without a
/// working directory.
struct Tree {
    tmp: tempfile::TempDir,
}

impl Tree {
    fn new() -> Tree {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("claude/projects")).unwrap();
        Tree { tmp }
    }

    fn claude(&self) -> ClaudeDir {
        ClaudeDir::new(self.tmp.path().join("claude"))
    }

    fn db_path(&self) -> std::path::PathBuf {
        self.tmp.path().join("index.sqlite")
    }

    fn session(&self, dir: &str, sid: &str, cwd: Option<&str>) {
        let cwd = cwd.map(|c| format!(r#","cwd":"{c}""#)).unwrap_or_default();
        let line = format!(
            r#"{{"parentUuid":null,"isSidechain":false,"type":"user","message":{{"role":"user","content":"hello from {sid}"}},"uuid":"u-{sid}","timestamp":"2026-09-06T00:00:00.000Z","sessionId":"{sid}"{cwd},"version":"2.1.261"}}"#
        );
        let path = self.tmp.path().join("claude/projects").join(dir).join(format!("{sid}.jsonl"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{line}\n")).unwrap();
    }

    /// `session`, with one billed reply.
    fn session_with_call(&self, dir: &str, sid: &str, cwd: &str) {
        self.session(dir, sid, Some(cwd));
        let line = format!(
            r#"{{"parentUuid":"u-{sid}","isSidechain":false,"type":"assistant","cwd":"{cwd}","sessionId":"{sid}","version":"2.1.261","uuid":"a-{sid}","timestamp":"2026-09-06T00:00:05.000Z","requestId":"req-{sid}","message":{{"model":"claude-haiku-4-5-20251001","id":"msg-{sid}","type":"message","role":"assistant","content":[{{"type":"text","text":"hi"}}],"stop_reason":"end_turn","usage":{{"input_tokens":1000,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":100}}}}}}"#
        );
        append(&self.tmp.path().join("claude/projects").join(dir).join(format!("{sid}.jsonl")), &format!("{line}\n"));
    }

    fn history(&self, rows: &[(&str, &str)]) {
        let text: String = rows
            .iter()
            .enumerate()
            .map(|(i, (sid, project))| format!(r#"{{"display":"typed in {sid}","pastedContents":{{}},"timestamp":{},"project":"{project}","sessionId":"{sid}"}}"#, 1_788_000_000_000i64 + i as i64) + "\n")
            .collect();
        std::fs::write(self.tmp.path().join("claude/history.jsonl"), text).unwrap();
    }
}

fn project_of(db: &Db, id: &str) -> (String, Option<String>, Option<String>) {
    let s = db.session(&claude(id)).unwrap().unwrap();
    (s.project_key, s.project_path, s.encoded_dir)
}

fn owned(key: &str, path: Option<&str>, dir: &str) -> (String, Option<String>, Option<String>) {
    (key.into(), path.map(Into::into), Some(dir.into()))
}

#[test]
fn a_project_is_keyed_by_its_real_path() {
    let tree = Tree::new();
    tree.session("-Users-me-Code-alpha", "a1", Some("/Users/me/Code/alpha"));
    tree.session("-Users-me-Code-alpha", "a2", Some("/Users/me/Code/alpha"));
    let mut db = Db::open(&tree.db_path()).unwrap();
    scan(&tree.claude(), &mut db);
    assert_eq!(project_of(&db, "a1"), owned("/Users/me/Code/alpha", Some("/Users/me/Code/alpha"), "-Users-me-Code-alpha"));
    assert_eq!(project_of(&db, "a2").0, "/Users/me/Code/alpha");
    let projects = db.projects().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!((projects[0].key.as_str(), projects[0].session_count), ("/Users/me/Code/alpha", 2));
    assert_eq!(db.project_keys_for_alias("-Users-me-Code-alpha").unwrap(), ["/Users/me/Code/alpha"]);
}

/// `/a/b_c` and `/a/b.c` both encode to `-a-b-c`: one directory of Claude's, two projects.
#[test]
fn two_paths_behind_one_encoded_name_stay_two_projects() {
    let tree = Tree::new();
    tree.session("-a-b-c", "under", Some("/a/b_c"));
    tree.session("-a-b-c", "dot", Some("/a/b.c"));
    let mut db = Db::open(&tree.db_path()).unwrap();
    scan(&tree.claude(), &mut db);
    assert_eq!(project_of(&db, "under"), owned("/a/b_c", Some("/a/b_c"), "-a-b-c"));
    assert_eq!(project_of(&db, "dot"), owned("/a/b.c", Some("/a/b.c"), "-a-b-c"));
    assert_eq!(db.projects().unwrap().len(), 2);
    assert_eq!(db.project_keys_for_alias("-a-b-c").unwrap(), ["/a/b.c", "/a/b_c"], "the alias names both");
    let listed = db.list_sessions(&ListFilter { encoded_dirs: Some(vec!["-a-b-c".into()]), ..Default::default() }).unwrap();
    assert_eq!(listed.len(), 2, "the old commands still select by the directory name");
}

#[test]
fn a_session_without_a_known_path_is_keyed_by_its_encoded_name() {
    let tree = Tree::new();
    tree.session("-tmp-probe", "lonely", None);
    let mut db = Db::open(&tree.db_path()).unwrap();
    scan(&tree.claude(), &mut db);
    assert_eq!(project_of(&db, "lonely"), ("-tmp-probe".into(), None, Some("-tmp-probe".into())));
    assert_eq!(db.project_keys_for_alias("-tmp-probe").unwrap(), ["-tmp-probe"]);
}

/// The path of a directory can turn up only with a later session: the earlier ones without a
/// working directory move into the project with the path, as they shared it before.
#[test]
fn sessions_without_a_path_join_the_project_their_directory_gets_a_path_for() {
    let tree = Tree::new();
    tree.session("-Users-me-Code-alpha", "empty", None);
    let mut db = Db::open(&tree.db_path()).unwrap();
    scan(&tree.claude(), &mut db);
    assert_eq!(project_of(&db, "empty").0, "-Users-me-Code-alpha");

    tree.session("-Users-me-Code-alpha", "real", Some("/Users/me/Code/alpha"));
    scan(&tree.claude(), &mut db);
    assert_eq!(project_of(&db, "real").0, "/Users/me/Code/alpha");
    assert_eq!(project_of(&db, "empty"), owned("/Users/me/Code/alpha", Some("/Users/me/Code/alpha"), "-Users-me-Code-alpha"));
    assert_eq!(db.projects().unwrap().len(), 1, "the project keyed by the name is gone");
    assert_eq!(db.project_keys_for_alias("-Users-me-Code-alpha").unwrap(), ["/Users/me/Code/alpha"]);

    // and the other way round: a session without a path written after its siblings
    tree.session("-Users-me-Code-alpha", "late", None);
    scan(&tree.claude(), &mut db);
    assert_eq!(project_of(&db, "late").0, "/Users/me/Code/alpha");
}

/// Sessions of one path whose rows came under two names (a transcript directory and the name
/// encoded from the history's path) are one project; each keeps its own name.
#[test]
fn one_path_under_two_names_is_one_project_with_two_aliases() {
    let tree = Tree::new();
    tree.session("-Users-me-Code-alpha-old", "t1", Some("/Users/me/Code/alpha"));
    tree.history(&[("h1", "/Users/me/Code/alpha")]);
    let mut db = Db::open(&tree.db_path()).unwrap();
    scan(&tree.claude(), &mut db);
    assert_eq!(project_of(&db, "t1"), owned("/Users/me/Code/alpha", Some("/Users/me/Code/alpha"), "-Users-me-Code-alpha-old"));
    assert_eq!(project_of(&db, "h1"), owned("/Users/me/Code/alpha", Some("/Users/me/Code/alpha"), "-Users-me-Code-alpha"));
    assert_eq!(db.projects().unwrap().len(), 1);
    for alias in ["-Users-me-Code-alpha", "-Users-me-Code-alpha-old"] {
        assert_eq!(db.project_keys_for_alias(alias).unwrap(), ["/Users/me/Code/alpha"], "{alias}");
    }
    assert!(db.project_keys_for_alias("-Users-me-Code-zeta").unwrap().is_empty());
}

#[test]
fn the_fixture_projects_are_keyed_by_path_with_their_directory_names_as_aliases() {
    let sb = sandbox();
    let mut db = Db::open(&sb.db_path()).unwrap();
    scan(&sb.claude, &mut db);
    assert_eq!(project_of(&db, S1), owned("/Users/me/Code/alpha", Some("/Users/me/Code/alpha"), ALPHA));
    assert_eq!(project_of(&db, S4), owned("/Users/me/Code/alpha", Some("/Users/me/Code/alpha"), ALPHA), "a history session of the same path");
    assert_eq!(db.project_keys_for_alias(GAMMA).unwrap(), ["/Users/me/Code/gamma"]);
    let s4 = db.session(&claude(S4)).unwrap().unwrap();
    assert_eq!((s4.origin, s4.locator().carrier), (Origin::History, Carrier::History));
    let s1 = db.session(&claude(S1)).unwrap().unwrap();
    assert_eq!((s1.origin, s1.locator().carrier), (Origin::Transcript, Carrier::Transcript));
    assert_eq!(s1.locator().record_file(), Some(sb.transcript(ALPHA, S1).as_path()));
}

// ---------------------------------------------------------------------------------------------
// A row of another source never passes for Claude's

const CODEX_TEXT: &str = "zebracorn only in the codex thread";

fn codex_usage() -> UsageRow {
    UsageRow { msg_id: "resp-codex".into(), model: "gpt-5.5".into(), ts: 1_788_274_000_000, input: 9_000_000, cache_write_5m: 0, cache_write_1h: 0, cache_read: 0, output: 1_000, web_search: 0, fast: false, cost_usd: Some(99.0) }
}

/// A Codex thread with the same native id as S1, written through the same entry points the
/// Claude indexer uses: its row, a message, a response and cache results.
fn add_codex_twin(db: &Db) -> SessionId {
    add_codex_twin_at(db, Path::new("/codex/sessions/rollout-x.jsonl"))
}

/// `add_codex_twin`, its record file at `rollout`.
fn add_codex_twin_at(db: &Db, rollout: &Path) -> SessionId {
    let id = SessionId::codex(S1);
    let mut s = SessionSummary::transcript(S1, ALPHA, rollout);
    s.id = id.clone();
    s.encoded_dir = None;
    s.title = Some("codex thread".into());
    s.first_prompt = CODEX_TEXT.into();
    s.user_msg_count = 1;
    let message = MessageRow {
        uuid: "codex-u1".into(),
        parent_uuid: None,
        role: Role::User,
        kind: TextKind::Prompt,
        ts: 1_788_274_000_000,
        text: CODEX_TEXT.into(),
        is_meta: false,
        byte_offset: 0,
        byte_len: 10,
        model: None,
        input_tokens: None,
        output_tokens: None,
        at: Default::default(),
    };
    let facts = CacheCallFacts {
        msg_id: "resp-codex".into(),
        ts: Some(1_788_274_000_000),
        model: "gpt-5.5".into(),
        effort: None,
        speed: None,
        request_id: None,
        tokens: Tokens::default(),
        prompt: 9_000_000,
        read: 0,
    };
    let call = IndexedCacheCall { byte_offset: 0, turn: Some(1), parent_msg_id: None, facts };
    let rebuilt = CacheBreak { ts: Some(1_788_274_000_000), dropped: 1, written: 1, cost_usd: Some(1.0), cause: CacheBreakCause::Unknown };
    let brk = IndexedCacheBreak { msg_id: "resp-codex".into(), byte_offset: 0, turn: Some(1), model: "gpt-5.5".into(), rebuilt };
    db.transaction(|db| {
        let project = db.upsert_project(None, Some("/Users/me/Code/alpha"))?;
        db.upsert_session(&s, project)?;
        db.insert_messages(&id, &[message])?;
        db.insert_usage(&id, "", &[codex_usage()])?;
        db.replace_cache_results(&id, &[call], &[brk])?;
        db.refresh_session_usage(&id)?;
        Ok(())
    })
    .unwrap();
    id
}

fn ledger_rows(sb: &Sandbox, sql: &str) -> i64 {
    let c = rusqlite::Connection::open(agent_session_core::claude::paths::ledger_path(&sb.db_path())).unwrap();
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn every_query_entry_keeps_a_codex_row_apart_from_the_claude_session_of_the_same_id() {
    let sb = sandbox();
    let mut db = Db::open(&sb.db_path()).unwrap();
    scan(&sb.claude, &mut db);
    let s1 = claude(S1);
    let before = db.session(&s1).unwrap().unwrap();
    let (messages, usage) = (db.messages(&s1).unwrap(), db.usage(&s1).unwrap());
    let (calls, breaks) = (db.cache_calls(&s1).unwrap(), db.cache_breaks(&s1).unwrap());
    let uuids = db.user_uuids(&s1).unwrap();
    let listed = db.list_sessions(&ListFilter::default()).unwrap().len();
    let ledger_before = ledger_rows(&sb, &format!("SELECT count(*) FROM responses WHERE session_id = '{S1}'"));

    let codex = add_codex_twin(&db);

    // the session, its texts, usage and cache results
    assert_eq!(db.session(&s1).unwrap().unwrap(), before, "Claude's S1 is what it was");
    let twin = db.session(&codex).unwrap().unwrap();
    assert_eq!((twin.id.clone(), twin.title.as_deref(), twin.cost_usd), (codex.clone(), Some("codex thread"), Some(99.0)));
    assert_eq!(twin.project_key, "/Users/me/Code/alpha", "one project per path, whatever the source");
    assert_eq!(db.messages(&s1).unwrap(), messages);
    assert_eq!(db.messages(&codex).unwrap().len(), 1);
    assert_eq!(db.usage(&s1).unwrap(), usage);
    assert_eq!(db.cache_calls(&s1).unwrap(), calls);
    assert_eq!(db.cache_breaks(&s1).unwrap(), breaks);
    assert_eq!(db.user_uuids(&s1).unwrap(), uuids);

    // lists and lookups by prefix
    let all = db.list_sessions(&ListFilter::default()).unwrap();
    assert_eq!(all.len(), listed + 1);
    let of_s1: Vec<&SessionSummary> = all.iter().filter(|s| s.id.native() == S1).collect();
    assert_eq!(of_s1.len(), 2);
    assert!(of_s1.iter().any(|s| s.id == s1 && **s == before));
    let alpha = db.list_sessions(&ListFilter { encoded_dirs: Some(vec![ALPHA.into()]), ..Default::default() }).unwrap();
    assert!(alpha.iter().all(|s| s.id.provider() == Provider::Claude), "a Claude directory lists Claude sessions only");
    let found = db.find_by_prefix(&S1[..8]).unwrap();
    assert_eq!(found.len(), 2);
    for s in &found {
        match s.id.provider() {
            Provider::Claude => assert_eq!(*s, before),
            Provider::Codex => assert_eq!(s.title.as_deref(), Some("codex thread")),
            Provider::Agy => unreachable!("no agy row in this test"),
        }
    }
    let sources = db.session_sources().unwrap();
    assert_eq!((sources.get(&s1), sources.get(&codex)), (Some(&Origin::Transcript), Some(&Origin::Transcript)));

    // full-text search names the thread, not the Claude session
    let hits = fts::search_sessions(&db, &FtsQuery { text: "zebracorn".into(), roles: FtsRoles::both(), project: None, since_ms: None, sessions: None, provider: None, limit: 10 }).unwrap();
    assert_eq!(hits.iter().map(|h| h.session_id.clone()).collect::<Vec<_>>(), [codex.clone()]);
    let query = Query::parse(&["zebracorn".into()], false, false).unwrap();
    let candidates = db.list_sessions(&ListFilter::default()).unwrap();
    let found = agent_session_core::search::sessions::search(&db, &candidates, &query, &KindSet::default(), &SearchOptions::default()).unwrap();
    assert_eq!(found.sessions.iter().map(|h| h.session_id.clone()).collect::<Vec<_>>(), [codex.clone()]);

    // cache checks count Claude's calls only
    let report = db.query_cache(&CacheQuery::default(), std::slice::from_ref(&before)).unwrap();
    assert_eq!(report.totals.calls as usize, usage.len());
    assert_eq!(report.totals.main_thread_calls as usize, calls.len());
    assert_eq!(report.totals.rebuilds as usize, breaks.len());

    // the Claude ledger never takes the thread's usage: not when written, reconciled on open,
    // or salvaged before a rebuild
    let codex_responses = "SELECT count(*) FROM responses WHERE msg_id = 'resp-codex'";
    assert_eq!(ledger_rows(&sb, codex_responses), 0);
    assert_eq!(ledger_rows(&sb, &format!("SELECT count(*) FROM responses WHERE session_id = '{S1}'")), ledger_before);
    drop(db);
    let db = Db::open(&sb.db_path()).unwrap();
    assert_eq!(ledger_rows(&sb, codex_responses), 0, "reconciling on open");
    db.set_user_version_for_test(agent_session_core::index::SCHEMA_VERSION - 1);
    drop(db);
    let mut db = Db::open(&sb.db_path()).unwrap();
    assert_eq!(ledger_rows(&sb, codex_responses), 0, "salvage before a rebuild");
    assert_eq!(ledger_rows(&sb, "SELECT count(*) FROM sessions WHERE id LIKE 'codex:%'"), 0);
    assert_eq!(ledger_rows(&sb, &format!("SELECT count(*) FROM responses WHERE session_id = '{S1}'")), ledger_before);

    // a rescan leaves a row it did not find on disk alone
    scan(&sb.claude, &mut db);
    let codex = add_codex_twin(&db);
    scan(&sb.claude, &mut db);
    assert!(db.session(&codex).unwrap().is_some());
    assert_eq!(db.session(&s1).unwrap().unwrap(), before);
}

// ---------------------------------------------------------------------------------------------
// Rework 1: the twin with a record file of its own, reading, scanning, the CLI

/// A word only the twin's record file holds.
const ROLLOUT_MARKER: &str = "quokkafeather";

/// A record file for the twin that a Claude reader could read: a copy of S1's transcript with one
/// more prompt holding `ROLLOUT_MARKER`. Any entry that reads it as Claude's shows the marker.
fn codex_rollout(sb: &Sandbox) -> std::path::PathBuf {
    let path = sb.tmp.path().join("codex/sessions/rollout-x.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::copy(sb.transcript(ALPHA, S1), &path).unwrap();
    let line = format!(
        r#"{{"parentUuid":null,"isSidechain":false,"type":"user","message":{{"role":"user","content":"{ROLLOUT_MARKER} in the rollout"}},"uuid":"u-rollout","timestamp":"2026-09-01T09:00:00.000Z","sessionId":"{S1}","cwd":"/Users/me/Code/alpha","version":"2.1.261"}}"#
    );
    append(&path, &format!("{line}\n"));
    path
}

/// The twin with `rollout` as its record file, tracked by the scan state the way its own scanner
/// will (a main file and a subagent file).
fn add_tracked_twin(db: &Db, rollout: &Path) -> SessionId {
    let codex = add_codex_twin_at(db, rollout);
    let sub = rollout.with_file_name("rollout-x-worker.jsonl");
    std::fs::write(&sub, "{}\n").unwrap();
    db.transaction(|db| {
        for (path, agent) in [(rollout, ""), (sub.as_path(), "worker")] {
            let size = std::fs::metadata(path)?.len();
            let state = IndexState { session_id: codex.clone(), agent: agent.into(), size, mtime_ns: 1, inode: None, indexed_offset: size };
            db.set_index_state(path, &state)?;
        }
        let mut worker = codex_usage();
        worker.msg_id = "resp-worker".into();
        db.insert_usage(&codex, "worker", &[worker])?;
        db.refresh_session_usage(&codex)?;
        Ok(())
    })
    .unwrap();
    codex
}

type TwinState = (Option<SessionSummary>, Vec<MessageRow>, Vec<UsageRow>, Option<IndexState>, Option<IndexState>);
fn twin_state(db: &Db, codex: &SessionId, rollout: &Path) -> TwinState {
    (
        db.session(codex).unwrap(),
        db.messages(codex).unwrap(),
        db.usage(codex).unwrap(),
        db.index_state(rollout).unwrap(),
        db.index_state(&rollout.with_file_name("rollout-x-worker.jsonl")).unwrap(),
    )
}

/// R6: Claude's scan looks for Claude's files; another source's files it did not find are not
/// gone, and their scan state, messages and usage stay.
#[test]
fn a_claude_scan_leaves_the_scan_state_of_another_source_alone() {
    let sb = sandbox();
    let mut db = Db::open(&sb.db_path()).unwrap();
    scan(&sb.claude, &mut db);
    let rollout = codex_rollout(&sb);
    let codex = add_tracked_twin(&db, &rollout);
    let before = twin_state(&db, &codex, &rollout);
    assert!(before.3.is_some() && before.4.is_some() && !before.1.is_empty() && before.2.len() == 2);
    scan(&sb.claude, &mut db);
    assert_eq!(twin_state(&db, &codex, &rollout), before);
    assert!(!db.session(&codex).unwrap().unwrap().transcript_missing);
}

/// R5: what a session can be read through is worked out from its source and carrier together.
/// Claude's reader is not Codex's: the twin is neither read, exported, revealed nor resumed.
#[test]
fn a_codex_row_is_not_read_exported_or_resumed_as_claude_s() {
    let sb = sandbox();
    let mut db = Db::open(&sb.db_path()).unwrap();
    scan(&sb.claude, &mut db);
    let rollout = codex_rollout(&sb);
    let codex = add_codex_twin_at(&db, &rollout);
    let twin = db.session(&codex).unwrap().unwrap();
    let at = twin.locator();
    assert_eq!(at.reader(), Reader::Unsupported);
    assert_eq!((at.record_file(), at.reads_history(), at.can_export(), at.can_reveal(), at.resumable()), (None, false, false, false, Resumable::No));
    let s1 = db.session(&claude(S1)).unwrap().unwrap();
    assert_eq!((s1.locator().reader(), s1.locator().record_file()), (Reader::Transcript, Some(sb.transcript(ALPHA, S1).as_path())));
    let s4 = db.session(&claude(S4)).unwrap().unwrap();
    assert_eq!(s4.locator().reader(), Reader::History);
}

/// R8: the twin, with a record file of its own and a scan state, through the entries the first
/// test leaves out: history prompts, favorites, the scan path of the session search, resume.
#[test]
fn the_twin_stays_apart_in_history_favorites_scans_and_resume() {
    let sb = sandbox();
    let mut db = Db::open(&sb.db_path()).unwrap();
    scan(&sb.claude, &mut db);
    let rollout = codex_rollout(&sb);
    let codex = add_tracked_twin(&db, &rollout);

    // history prompts belong to Claude's sessions
    assert!(!history_prompts(&sb.claude, ALPHA, &claude(S4)).unwrap().is_empty());
    assert!(history_prompts(&sb.claude, ALPHA, &SessionId::codex(S4)).unwrap().is_empty());

    // favorites refuse the twin and write nothing; S1's file is not its original
    let root = sb.fav_root();
    let trash = Trash::Dir(sb.tmp.path().join("trash"));
    assert!(favorites::save(&root, &rollout, ALPHA, &codex).is_err());
    assert!(favorites::remove(&root, ALPHA, &codex, &trash).is_err());
    assert!(!root.exists(), "nothing was written for it");
    assert!(!favorites::original_exists(&sb.claude, ALPHA, &codex));
    assert!(favorites::original_exists(&sb.claude, ALPHA, &claude(S1)));

    // the session search's scan reads Claude's transcripts only
    let candidates = db.list_sessions(&ListFilter::default()).unwrap();
    assert!(candidates.iter().any(|s| s.id == codex));
    let query = Query::parse(&[ROLLOUT_MARKER.into()], false, false).unwrap();
    let opts = SearchOptions { engine: Some(Engine::Scan), ..Default::default() };
    let found = agent_session_core::search::sessions::search(&db, &candidates, &query, &KindSet::default(), &opts).unwrap();
    assert!(found.sessions.is_empty(), "the rollout was read as a Claude transcript");

    // no resume command for it
    assert_eq!(resume_command(&codex, "/Users/me/Code/alpha", true), None);

    // a rescan changes nothing of it (R6), and it stays unreadable (R5)
    let before = twin_state(&db, &codex, &rollout);
    scan(&sb.claude, &mut db);
    assert_eq!(twin_state(&db, &codex, &rollout), before);
    assert_eq!(db.session(&codex).unwrap().unwrap().locator().reader(), Reader::Unsupported);
}

fn asm_on(sb: &Sandbox) -> assert_cmd::Command {
    let mut cmd = assert_cmd::Command::cargo_bin("asm").unwrap();
    cmd.env("ASM_CLAUDE_DIR", sb.root())
        .env("ASM_CODEX_DIR", NO_CODEX)
        .env("ASM_AGY_DIR", NO_AGY)
        .env_remove("CODEX_SQLITE_HOME")
        .env("ASM_DB", sb.db_path())
        .env_remove("ASM_FAVORITES_DIR")
        .env("ASM_TRASH_DIR", sb.tmp.path().join("trash"))
        .env("TZ", "UTC")
        .env("NO_COLOR", "1")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CODEX_THREAD_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_APP_DATA_DIR");
    cmd
}

/// R8: find commands distinguish the indexed twin, and Claude-only commands take Claude's row.
#[test]
fn the_cli_never_takes_the_twin_for_claude_s_session() {
    let sb = sandbox();
    asm_on(&sb).arg("index").assert().success();
    let db = Db::open(&sb.db_path()).unwrap();
    let rollout = codex_rollout(&sb);
    let codex = add_tracked_twin(&db, &rollout);
    drop(db);
    let twin_key = codex.row_key();

    let mixed = asm_on(&sb).args(["session", S1, "--json", "--no-scan"]).output().unwrap();
    assert_eq!(mixed.status.code(), Some(1));
    let error: serde_json::Value = serde_json::from_slice(&mixed.stdout).unwrap();
    assert_eq!(error["error"]["code"], "ambiguous");
    let candidates = error["error"]["candidates"].as_array().unwrap();
    for provider in ["claude", "codex"] {
        assert!(candidates.iter().any(|s| s["session_id"] == S1 && s["provider"] == provider));
    }

    for args in [vec!["session", S1, "--provider", "claude"], vec!["session", &S1[..8], "--provider", "claude"], vec!["cache", S1, "--provider", "claude"]] {
        let out = asm_on(&sb).args(&args).output().unwrap();
        let (text, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{args:?}: {err}");
        assert!(text.contains(S1) && !text.contains(&*twin_key), "{args:?}: {text}");
    }

    let old = asm_on(&sb).args(["session-old", S1]).output().unwrap();
    let text = String::from_utf8_lossy(&old.stdout);
    assert!(old.status.success() && text.contains(&format!("  {S1}  ")) && !text.contains(&*twin_key), "{text}");

    // Selecting Claude excludes text that belongs to Codex's twin.
    let out = asm_on(&sb).args(["search", "zebracorn", "--provider", "claude", "--json", "--include-self"]).output().unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["results"].as_array().unwrap_or_else(|| panic!("{json}")).len(), 0, "{json}");

    // The index-free transcript reader sees only Claude's actual record in this fixture.
    let out = asm_on(&sb).args(["transcript", S1]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && !text.contains(ROLLOUT_MARKER), "{text}");

    let out = asm_on(&sb).args(["favorite", S1, "--provider", "claude"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(sb.fav_root().join("claude").exists());
    let db = Db::open(&sb.db_path()).unwrap();
    assert!(db.session(&SessionId::claude(S1)).unwrap().unwrap().favorite);
    assert!(!db.session(&codex).unwrap().unwrap().favorite);
}

/// R3: two paths behind one directory name share the ledger's project row; Usage still counts
/// each session under its own path, also after the index is opened again.
#[test]
fn usage_counts_each_session_under_its_own_path_when_two_paths_share_a_directory_name() {
    use agent_session_core::usage::{Span, UsageData, UsageFilter};
    let tree = Tree::new();
    tree.session_with_call("-a-b-c", "under", "/a/b_c");
    tree.session_with_call("-a-b-c", "dot", "/a/b.c");
    let mut db = Db::open(&tree.db_path()).unwrap();
    scan(&tree.claude(), &mut db);
    let check = |db: &Db| {
        let usage = db.ledger_usage(None).unwrap().unwrap();
        let paths: Vec<(&str, Option<&str>)> = usage.iter().map(|u| (u.session.id.as_str(), u.session.project_path.as_deref())).collect();
        assert_eq!(paths, [("dot", Some("/a/b.c")), ("under", Some("/a/b_c"))]);
        let mut data = UsageData::default();
        data.replace_all(usage);
        let all = Span { from_ms: 0, until_ms: 4_000_000_000_000 };
        let filter = |project: Option<&str>| UsageFilter { project: project.map(str::to_string), cli: true, sdk: true, bg: true, model: None };
        let mut projects: Vec<(String, usize)> = data.summary(all, &filter(None)).by_project.iter().map(|p| (p.key.clone(), p.sessions)).collect();
        projects.sort();
        assert_eq!(projects, [("/a/b.c".to_string(), 1), ("/a/b_c".to_string(), 1)]);
        for (path, id) in [("/a/b.c", "dot"), ("/a/b_c", "under")] {
            let picked = data.summary(all, &filter(Some(path)));
            assert_eq!(picked.by_session.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), [id], "{path}");
            assert!(picked.totals.cost.total() > 0.0);
        }
    };
    check(&db);
    drop(db);
    check(&Db::open(&tree.db_path()).unwrap());
}

/// R7: the root directory has no last component; its sessions are named by Claude's directory
/// name, as before projects were keyed by path. The project key is the path.
#[test]
fn a_session_in_the_root_directory_is_named_by_its_directory_name() {
    let tree = Tree::new();
    tree.session("-", "rooted", Some("/"));
    let mut db = Db::open(&tree.db_path()).unwrap();
    scan(&tree.claude(), &mut db);
    let s = db.session(&claude("rooted")).unwrap().unwrap();
    assert_eq!((s.project_key.as_str(), s.encoded_dir.as_deref()), ("/", Some("-")));
    assert_eq!(agent_session_core::session::project_name(&s), "-");
    drop(db);

    let asm = || {
        let mut cmd = assert_cmd::Command::cargo_bin("asm").unwrap();
        cmd.env("ASM_CLAUDE_DIR", tree.claude().root()).env("ASM_CODEX_DIR", NO_CODEX).env("ASM_AGY_DIR", NO_AGY).env_remove("CODEX_SQLITE_HOME")
            .env("ASM_DB", tree.tmp.path().join("cli.sqlite")).env("TZ", "UTC").env("NO_COLOR", "1")
            .env_remove("ASM_FAVORITES_DIR").env("ASM_TRASH_DIR", tree.tmp.path().join("trash"))
            .env_remove("CLAUDE_CONFIG_DIR").env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CODEX_THREAD_ID").env_remove("ANTIGRAVITY_CONVERSATION_ID").env_remove("ANTIGRAVITY_APP_DATA_DIR");
        cmd
    };
    let out = asm().args(["session", "rooted", "--json"]).output().unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["session"]["project"], "-", "{json}");
    let out = asm().args(["search", "hello", "--json", "--include-self", "--since", "2026-01-01"]).output().unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["results"][0]["project"], "-", "{json}");
}

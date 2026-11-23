//! Behavior (Codex P0): sessions are told apart by their source and native id, projects by their
//! real path. Claude's row keys stay the bare ids, its encoded project directory names become
//! aliases of the path-keyed projects, and a row of another source never passes for Claude's.

mod common;

use std::path::Path;

use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::index::{Db, Indexer, ListFilter};
use agent_session_core::model::{
    CacheBreak, CacheBreakCause, CacheCallFacts, CacheQuery, Carrier, IndexedCacheBreak, IndexedCacheCall, MessageRow, Origin,
    Provider, Role, SessionId, SessionSummary, TextKind, Tokens, UsageRow,
};
use agent_session_core::search::fts::{self, FtsQuery, FtsRoles};
use agent_session_core::search::query::Query;
use agent_session_core::search::sessions::{KindSet, SearchOptions};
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
    let id = SessionId::codex(S1);
    let mut s = SessionSummary::transcript(S1, ALPHA, Path::new("/codex/sessions/rollout-x.jsonl"));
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
        }
    }
    let sources = db.session_sources().unwrap();
    assert_eq!((sources.get(&s1), sources.get(&codex)), (Some(&Origin::Transcript), Some(&Origin::Transcript)));

    // full-text search names the thread, not the Claude session
    let hits = fts::search_sessions(&db, &FtsQuery { text: "zebracorn".into(), roles: FtsRoles::both(), project: None, since_ms: None, sessions: None, limit: 10 }).unwrap();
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

//! Antigravity CLI (agy) conversations in the index (plan `2026-11-24-agy-integration`, P1
//! `sessions.md`): discovery from `conversation_summaries.db`, projects shared with Claude and
//! Codex, Kind, resume commands and blockers, incremental scans, read-only connections, degraded
//! reads, and deleted conversations preserved via `usage-ledger-agy.sqlite` (S1–S5, core parts).

mod common;

use std::path::{Path, PathBuf};

use agent_session_core::agy::AgyDir;
use agent_session_core::claude::paths::agy_ledger_path;
use agent_session_core::codex::CodexDir;
use agent_session_core::index::{AgyState, Db, Indexer, ListFilter, Order, RootsChanged, ScanEvent, ScanReport};
use agent_session_core::model::{
    AgySource, Carrier, Origin, Provider, Reader, Resumable, ResumeBlocker, SessionId, SessionSummary, Unreadable,
    UNKNOWN_PROJECT,
};
use agent_session_core::session::{SessionKind, agy_resume_command, project_name};
use common::*;

fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

const ALPHA_PATH: &str = "/Users/me/Code/alpha";
const BETA_PATH: &str = "/Users/me/Code/beta";
const WORK_ALPHA: &str = "/Users/me/Work/alpha";
const AGY_ONLY_PATH: &str = "/Users/me/Code/agy-only";
const QUOTED_PATH: &str = "/Users/me/My Code/O'Brien";

fn a_plain() -> String { aid(1) }
fn a_running() -> String { aid(2) }
fn a_agent() -> String { aid(3) }
fn a_sub() -> String { aid(4) }
fn a_empty() -> String { aid(5) }
fn a_nolog() -> String { aid(6) }
fn a_noconv() -> String { aid(7) }
fn a_quoted() -> String { aid(8) }
fn a_multiws() -> String { aid(9) }
fn a_nocwd() -> String { aid(10) }
fn a_hist_only() -> String { aid(0x20) }

const SUMMARY_ROWS: usize = 11; // aid(1..=10) + S1 twin

fn ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso).unwrap().timestamp_millis()
}

struct Three {
    sb: Sandbox,
    codex: CodexDir,
    agy: AgyDir,
}

impl Three {
    fn new() -> Three {
        let sb = sandbox();
        let codex = codex_copy("codex", &sb.tmp.path().join("codex"));
        let agy = agy_copy("agy", &sb.tmp.path().join("agy"));
        Three { sb, codex, agy }
    }

    fn agy_root(&self) -> PathBuf {
        self.agy.root().to_path_buf()
    }

    fn indexer(&self) -> Indexer {
        Indexer::new(self.sb.claude.clone(), None)
            .with_codex(self.codex.clone())
            .with_agy(self.agy.clone())
    }

    fn open(&self) -> Db {
        Db::open(&self.sb.db_path()).unwrap()
    }

    fn scan(&self, db: &mut Db) -> ScanReport {
        self.indexer().scan(db, &mut |_| {}).unwrap()
    }

    fn scan_events(&self, db: &mut Db) -> (ScanReport, Vec<SessionSummary>) {
        let mut rows = Vec::new();
        let report = self
            .indexer()
            .scan_streaming(db, &mut |ev| {
                if let ScanEvent::Session(s) = ev {
                    rows.push(s);
                }
            })
            .unwrap();
        (report, rows)
    }

    fn summary_db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.agy_root().join("conversation_summaries.db")).unwrap()
    }
}

fn row(db: &Db, native: &str) -> SessionSummary {
    db.session(&SessionId::agy(native)).unwrap().unwrap_or_else(|| panic!("no agy row for {native}"))
}

fn rows_of(db: &Db, provider: Provider) -> Vec<SessionSummary> {
    db.list_sessions(&ListFilter { provider: Some(provider), order: Order::UpdatedDesc, ..Default::default() }).unwrap()
}

fn natives(rows: &[SessionSummary]) -> Vec<String> {
    let mut ids: Vec<String> = rows.iter().map(|s| s.id.native().to_string()).collect();
    ids.sort();
    ids
}

fn kind(db: &Db, native: &str) -> &'static str {
    SessionKind::of(&row(db, native)).as_str()
}

// ---- S1: three sources in one index, project merging & identity isolation -----------------------

#[test]
fn every_agy_conversation_and_history_row_joins_claude_and_codex() {
    let t = Three::new();
    let mut db = t.open();
    let report = t.scan(&mut db);
    let agy = report.agy.as_ref().unwrap();
    assert_eq!(agy.state, AgyState::Read);
    assert_eq!((agy.conversations, agy.history_only, agy.written), (SUMMARY_ROWS, 1, SUMMARY_ROWS + 1));

    let rows = rows_of(&db, Provider::Agy);
    let mut want: Vec<String> = (1..=10).map(aid).chain([S1.to_string(), a_hist_only()]).collect();
    want.sort();
    assert_eq!(natives(&rows), want);
    assert!(rows.iter().all(|s| s.id.row_key() == format!("agy:{}", s.id.native())));
    assert!(rows.iter().all(|s| s.id.provider() == Provider::Agy));
    assert!(!SessionId::is_claude_native(&format!("agy:{}", a_plain())));

    let claude = rows_of(&db, Provider::Claude);
    let codex = rows_of(&db, Provider::Codex);
    assert!(!claude.is_empty() && !codex.is_empty());
    assert_eq!(db.list_sessions(&ListFilter::default()).unwrap().len(), claude.len() + codex.len() + rows.len());
}

#[test]
fn same_path_across_three_providers_shares_project_and_namesake_stays_apart() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);

    let claude_s1 = db.session(&SessionId::claude(S1)).unwrap().unwrap();
    let codex_s1 = db.session(&SessionId::codex(S1)).unwrap().unwrap();
    let agy_plain = row(&db, &a_plain());
    assert_eq!(claude_s1.project_key, ALPHA_PATH);
    assert_eq!(codex_s1.project_key, ALPHA_PATH);
    assert_eq!(agy_plain.project_key, ALPHA_PATH);
    assert_eq!(agy_plain.project_path.as_deref(), Some(ALPHA_PATH));
    assert_eq!(agy_plain.encoded_dir, None);

    // Namesake `/Users/me/Work/alpha` stays separate from `/Users/me/Code/alpha`
    let nolog = row(&db, &a_nolog());
    assert_eq!(nolog.project_key, WORK_ALPHA);
    assert_eq!((project_name(&agy_plain).as_str(), project_name(&nolog).as_str()), ("alpha", "alpha"));

    // One project row per path across all three providers
    let projects = db.projects().unwrap();
    let alpha = projects.iter().find(|p| p.key == ALPHA_PATH).unwrap();
    let c_cnt = rows_of(&db, Provider::Claude).iter().filter(|s| s.project_key == ALPHA_PATH).count();
    let x_cnt = rows_of(&db, Provider::Codex).iter().filter(|s| s.project_key == ALPHA_PATH).count();
    let a_cnt = rows_of(&db, Provider::Agy).iter().filter(|s| s.project_key == ALPHA_PATH).count();
    assert_eq!(alpha.session_count, c_cnt + x_cnt + a_cnt);
    assert!(c_cnt >= 3 && x_cnt >= 8 && a_cnt >= 5);
    assert!(projects.iter().any(|p| p.key == AGY_ONLY_PATH), "project only agy has");

    // Unknown path (empty workspace_uris and history-only without workspace) -> UNKNOWN_PROJECT
    let nocwd = row(&db, &a_nocwd());
    assert_eq!(nocwd.project_key, UNKNOWN_PROJECT);
    assert_eq!(nocwd.project_path, None);
    let hist = row(&db, &a_hist_only());
    assert_eq!(hist.project_key, UNKNOWN_PROJECT);
    assert_eq!(hist.project_path, None);
}

#[cfg(unix)]
#[test]
fn symlinked_directory_joins_real_project() {
    let t = Three::new();
    let real = t.sb.tmp.path().join("real-agy-proj");
    std::fs::create_dir_all(&real).unwrap();
    let real = real.canonicalize().unwrap();
    let link = t.sb.tmp.path().join("link-agy-proj");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let uri_real = format!(r#"["file://{}"]"#, real.to_string_lossy());
    let uri_link = format!(r#"["file://{}"]"#, link.to_string_lossy());
    let conn = t.summary_db();
    conn.execute("UPDATE conversation_summaries SET workspace_uris = ?1 WHERE conversation_id = ?2", [&uri_real, &a_plain()]).unwrap();
    conn.execute("UPDATE conversation_summaries SET workspace_uris = ?1 WHERE conversation_id = ?2", [&uri_link, &a_running()]).unwrap();
    drop(conn);

    let mut db = t.open();
    t.scan(&mut db);
    let r_plain = row(&db, &a_plain());
    let r_run = row(&db, &a_running());
    assert_eq!(r_plain.project_key, real.to_string_lossy());
    assert_eq!(r_run.project_key, real.to_string_lossy());
    assert_eq!(r_run.cwd.as_deref(), link.to_str());
}

#[test]
fn agy_twin_of_claude_and_codex_same_native_id_never_collides() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);
    let claude = db.session(&SessionId::claude(S1)).unwrap().unwrap();
    let codex = db.session(&SessionId::codex(S1)).unwrap().unwrap();
    let agy = row(&db, S1);
    assert_eq!((claude.id.provider(), codex.id.provider(), agy.id.provider()), (Provider::Claude, Provider::Codex, Provider::Agy));
    assert_eq!(agy.id.row_key(), format!("agy:{S1}"));
    assert_eq!(agy.display_title(), "agy twin of a claude session");
    assert_ne!(claude.title, agy.title);
    assert_ne!(codex.title, agy.title);

    let all_matches = db.find_by_prefix_in(None, &S1[..8]).unwrap();
    assert_eq!(all_matches.len(), 3);
    let agy_only = db.find_by_prefix_in(Some(Provider::Agy), &S1[..8]).unwrap();
    assert_eq!(agy_only.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), [SessionId::agy(S1)]);
}

// ---- S2: seven session shapes, metadata, missing/locked/degraded sources ------------------------

#[test]
fn all_agy_session_shapes_and_metadata_are_indexed() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);

    // 1. Plain CLI conversation
    let plain = row(&db, &a_plain());
    assert_eq!(kind(&db, &a_plain()), "cli");
    assert_eq!(plain.title.as_deref(), Some("Fix the agy parser"));
    assert_eq!(plain.first_prompt, "Fix the parser bug\nwith details");
    assert_eq!(plain.last_prompt.as_deref(), Some("Ship it"));
    assert_eq!(plain.user_msg_count, 2, "slash commands and no-id lines excluded; 2 follow-up history prompts");
    assert_eq!(plain.git_branch.as_deref(), Some("feat/agy-p1"));
    assert_eq!(plain.started_at, Some(ms("2026-11-20T10:00:00Z") + 250));
    assert_eq!(plain.updated_at, ms("2026-11-20T10:05:30Z") + 123);
    assert_eq!(plain.subagent_count, 1);
    let pf = plain.agy.as_ref().unwrap();
    assert_eq!(pf.status.as_deref(), Some("CASCADE_RUN_STATUS_IDLE"));
    assert_eq!(pf.step_count, 6);
    assert!(pf.has_conv_db);
    assert!(pf.transcript_path.as_ref().unwrap().ends_with("transcript_full.jsonl"));
    assert_eq!(pf.facts_from, AgySource::SummaryDb);
    assert_eq!(plain.locator().reader(), Reader::Unsupported);
    assert_eq!(plain.locator().unreadable(), None);
    assert_eq!(plain.locator().reveal_path(), pf.transcript_path.as_deref());
    assert_eq!(plain.locator().resumable(), Resumable::Yes);
    // Usage is empty/zero in P1
    assert_eq!(plain.cost_usd, None);
    assert_eq!((plain.tokens_in, plain.tokens_out, plain.tokens_cache_read), (0, 0, 0));

    // 2. Running conversation with title from annotations/*.pbtxt (unescaped)
    let running = row(&db, &a_running());
    assert_eq!(kind(&db, &a_running()), "cli");
    assert_eq!(running.title.as_deref(), Some(r#"Running "quoted" task"#));
    assert_eq!(running.first_prompt, "Run the build");
    assert_eq!(running.user_msg_count, 0);
    let rf = running.agy.as_ref().unwrap();
    assert_eq!(rf.status.as_deref(), Some("CASCADE_RUN_STATUS_RUNNING"));
    assert!(rf.not_fully_idle);
    assert_eq!(running.updated_at, ms("2026-11-21T08:02:10Z") + 500);

    // 3. Custom agent_name, title fallback to preview, transcript.jsonl fallback
    let agent = row(&db, &a_agent());
    assert_eq!(kind(&db, &a_agent()), "cli");
    assert_eq!(agent.title, None);
    assert_eq!(agent.display_title(), "Check MCP tools");
    let af = agent.agy.as_ref().unwrap();
    assert_eq!(af.agent_name.as_deref(), Some("mcponly"));
    assert_eq!(af.group_id.as_deref(), Some("grp-1"));
    assert!(af.transcript_path.as_ref().unwrap().ends_with("transcript.jsonl"));

    // 4. Subagent (parent_conversation_id & nesting_depth, empty conversation_parents)
    let sub = row(&db, &a_sub());
    assert_eq!(kind(&db, &a_sub()), "subagent");
    let sf = sub.agy.as_ref().unwrap();
    assert_eq!(sf.parent_id.as_deref(), Some(a_plain().as_str()));
    assert_eq!(sf.nesting_depth, 1);
    assert_eq!(sf.agent_name.as_deref(), Some("self"));
    assert_eq!(sf.agent_role.as_deref(), Some("Shell Command Runner"));

    // 5. 0-step empty session: 0001-01-01 zero time falls back to raw_summary field 7
    let empty = row(&db, &a_empty());
    assert_eq!(kind(&db, &a_empty()), "cli");
    assert_eq!(empty.first_prompt, "");
    assert_eq!(empty.user_msg_count, 0);
    assert_eq!(empty.agy.as_ref().unwrap().step_count, 0);
    assert_eq!(empty.started_at, Some(ms("2026-11-18T05:00:00Z")));
    assert_eq!(empty.updated_at, ms("2026-11-18T05:00:00Z"));
    assert_eq!(empty.agy.as_ref().unwrap().transcript_path, None);
    assert_eq!(empty.locator().reveal_path(), None);
    assert_eq!(empty.locator().unreadable(), Some(Unreadable::NoTranscript));

    // 6. No transcript log (early 2-step conversation)
    let nolog = row(&db, &a_nolog());
    assert_eq!(nolog.title.as_deref(), Some("Early greeting"));
    assert_eq!(nolog.agy.as_ref().unwrap().transcript_path, None);
    assert_eq!(nolog.file_path, None);
    assert_eq!(nolog.locator().unreadable(), Some(Unreadable::NoTranscript));
    assert!(nolog.locator().unreadable().unwrap().reason_for(Provider::Agy).contains("Antigravity"));

    // 7. Missing conversations/<id>.db -> ResumeBlocker::NoRecord
    let noconv = row(&db, &a_noconv());
    assert!(!noconv.agy.as_ref().unwrap().has_conv_db);
    assert_eq!(noconv.agy.as_ref().unwrap().resume_blocker, Some(ResumeBlocker::NoRecord));
    assert_eq!(noconv.locator().resumable(), Resumable::No);

    // 8. Percent-encoded path with space & single quote (deleted cwd on disk)
    let quoted = row(&db, &a_quoted());
    assert_eq!(quoted.cwd.as_deref(), Some(QUOTED_PATH));
    assert_eq!(quoted.project_key, QUOTED_PATH);
    assert_eq!(quoted.git_branch.as_deref(), Some("fix/quote"));

    // 9. Multi-workspace -> git_branch is None, workspaces.len() == 2
    let multi = row(&db, &a_multiws());
    assert_eq!(multi.git_branch, None);
    assert_eq!(multi.agy.as_ref().unwrap().workspaces, vec![ALPHA_PATH.to_string(), BETA_PATH.to_string()]);

    // 10. Malformed raw_summary -> degrades cleanly, row still indexed
    let nocwd = row(&db, &a_nocwd());
    assert_eq!(nocwd.git_branch, None);
    assert_eq!(nocwd.updated_at, ms("2026-11-15T08:00:00Z"));

    // 11. History-only conversation (from history.jsonl, never in summaries DB)
    let hist = row(&db, &a_hist_only());
    assert_eq!(kind(&db, &a_hist_only()), "history");
    assert_eq!(hist.origin, Origin::History);
    assert_eq!(hist.locator().carrier, Carrier::History);
    assert_eq!(hist.first_prompt, "Lost conversation prompt 1");
    assert_eq!(hist.last_prompt.as_deref(), Some("Lost conversation prompt 2"));
    assert_eq!(hist.user_msg_count, 2, "invalid timestamp still counts the prompt");
    assert_eq!(hist.started_at, Some(ms("2026-11-10T09:00:00Z")));
    assert_eq!(hist.updated_at, ms("2026-11-10T09:00:00Z"));
    assert_eq!(hist.agy.as_ref().unwrap().facts_from, AgySource::History);
    assert_eq!(hist.agy.as_ref().unwrap().resume_blocker, Some(ResumeBlocker::Deleted));
    assert_eq!(hist.locator().unreadable(), Some(Unreadable::Deleted));
}

#[test]
fn missing_agy_root_is_quietly_skipped_and_does_not_open_ledger() {
    let sb = sandbox();
    let codex = codex_copy("codex", &sb.tmp.path().join("codex"));
    let absent = AgyDir::new(sb.tmp.path().join("no-such-agy"));
    let mut db = Db::open(&sb.db_path()).unwrap();
    let report = Indexer::new(sb.claude.clone(), None)
        .with_codex(codex)
        .with_agy(absent)
        .scan(&mut db, &mut |_| {})
        .unwrap();
    assert_eq!(report.agy.as_ref().unwrap().state, AgyState::NoRoot);
    assert!(rows_of(&db, Provider::Agy).is_empty());
    assert!(!rows_of(&db, Provider::Claude).is_empty());
    assert!(!rows_of(&db, Provider::Codex).is_empty());
    assert!(!agy_ledger_path(&sb.db_path()).exists(), "no agy root must not create agy ledger");
}

#[test]
fn locked_summary_db_keeps_existing_agy_rows_and_leaves_claude_and_codex_intact() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);
    let before = rows_of(&db, Provider::Agy);
    let claude_before = rows_of(&db, Provider::Claude);
    let codex_before = rows_of(&db, Provider::Codex);

    let locker = t.summary_db();
    let mode: String = locker.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "delete");
    locker.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let report = t.scan(&mut db);
    assert_eq!(report.agy.as_ref().unwrap().state, AgyState::Locked);
    assert_eq!(rows_of(&db, Provider::Agy), before);
    assert_eq!(rows_of(&db, Provider::Claude).len(), claude_before.len());
    assert_eq!(rows_of(&db, Provider::Codex).len(), codex_before.len());
    locker.execute_batch("COMMIT").unwrap();
}

#[test]
fn unreadable_summary_db_falls_back_to_brain_transcripts_and_keeps_existing_rows() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);
    let plain_before = row(&db, &a_plain());

    // Add a brand-new brain transcript not in the index, then corrupt summaries DB
    let new_id = aid(0x99);
    let logs = t.agy_root().join("brain").join(&new_id).join(".system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("transcript_full.jsonl"), "{\"type\":\"USER_INPUT\",\"text\":\"degraded\"}\n").unwrap();
    std::fs::write(t.agy_root().join("conversations").join(format!("{new_id}.db")), b"placeholder").unwrap();
    std::fs::write(t.agy_root().join("conversation_summaries.db"), b"not a sqlite db").unwrap();

    let report = t.scan(&mut db);
    assert!(matches!(report.agy.as_ref().unwrap().state, AgyState::Degraded(_)));
    // Existing row stays untouched
    assert_eq!(row(&db, &a_plain()), plain_before);
    // New transcript row was added from brain/
    let added = row(&db, &new_id);
    assert_eq!(added.agy.as_ref().unwrap().facts_from, AgySource::Transcript);
    assert!(added.agy.as_ref().unwrap().has_conv_db);
    assert!(added.agy.as_ref().unwrap().transcript_path.as_ref().unwrap().ends_with("transcript_full.jsonl"));
}

#[test]
fn minimal_summary_db_missing_columns_still_lists_conversations() {
    let sb = sandbox();
    let agy = agy_copy("agy_minimal", &sb.tmp.path().join("agy_minimal"));
    let mut db = Db::open(&sb.db_path()).unwrap();
    let report = Indexer::new(sb.claude.clone(), None).with_agy(agy).scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(report.agy.as_ref().unwrap().state, AgyState::Read);
    let r = row(&db, &a_plain());
    assert_eq!(r.first_prompt, "Minimal table row");
    assert_eq!(r.project_key, UNKNOWN_PROJECT);
}

#[cfg(unix)]
#[test]
fn readonly_connections_cover_clean_closed_live_wal_and_readonly_dir() {
    use std::os::unix::fs::PermissionsExt;

    let t = Three::new();
    let mut db = t.open();

    // 1. Clean closed WAL (only .db, no -wal / -shm)
    assert!(!t.agy_root().join("conversation_summaries.db-wal").exists());
    let r1 = t.scan(&mut db);
    assert_eq!(r1.agy.as_ref().unwrap().state, AgyState::Read);

    // 2. Live WAL: agy holds a WAL transaction open with a new committed row not checkpointed yet
    let writer = t.summary_db();
    writer.execute_batch("PRAGMA wal_autocheckpoint = 0;").unwrap();
    let live_id = aid(0x55);
    writer
        .execute(
            "INSERT INTO conversation_summaries (conversation_id, title, preview, step_count, last_modified_time, workspace_uris, status, last_user_input_time)
             VALUES (?1, 'Live WAL title', 'Live prompt', 2, '2026-11-23 10:00:00.000000+00:00', ?2, 'CASCADE_RUN_STATUS_RUNNING', '2026-11-23 10:00:00.000000+00:00')",
            [live_id.as_str(), &format!(r#"["file://{ALPHA_PATH}"]"#)],
        )
        .unwrap();
    assert!(t.agy_root().join("conversation_summaries.db-wal").exists());
    let r2 = t.scan(&mut db);
    assert_eq!(r2.agy.as_ref().unwrap().state, AgyState::Read);
    assert_eq!(row(&db, &live_id).title.as_deref(), Some("Live WAL title"));
    drop(writer); // clean close checkpoints and removes -wal / -shm

    // 3. Read-only directory without -wal: falls back to immutable=1 and reads cleanly
    let ro_dir = t.sb.tmp.path().join("agy-ro");
    let ro_agy = agy_copy("agy", &ro_dir);
    let _ = std::fs::remove_file(ro_dir.join("conversation_summaries.db-wal"));
    let _ = std::fs::remove_file(ro_dir.join("conversation_summaries.db-shm"));
    std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let mut ro_db = Db::open(&t.sb.tmp.path().join("ro-index.sqlite")).unwrap();
    let r3 = Indexer::new(t.sb.claude.clone(), None).with_agy(ro_agy.clone()).scan(&mut ro_db, &mut |_| {}).unwrap();
    assert_eq!(r3.agy.as_ref().unwrap().state, AgyState::Read);
    assert_eq!(rows_of(&ro_db, Provider::Agy).len(), SUMMARY_ROWS + 1);
    assert!(!ro_dir.join("conversation_summaries.db-shm").exists());

    // 4. Read-only directory WITH a -wal file and no -shm: must NOT use immutable=1
    std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(ro_dir.join("conversation_summaries.db-wal"), b"uncheckpointed").unwrap();
    std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let r4 = Indexer::new(t.sb.claude.clone(), None).with_agy(ro_agy).scan(&mut ro_db, &mut |_| {}).unwrap();
    assert!(matches!(r4.agy.as_ref().unwrap().state, AgyState::Degraded(_)), "must refuse immutable when -wal exists: {:?}", r4.agy);
    std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn unreachable_agy_root_leaves_claude_and_codex_alone() {
    use std::os::unix::fs::PermissionsExt;

    let t = Three::new();
    let gate = t.sb.tmp.path().join("gate");
    std::fs::create_dir_all(&gate).unwrap();
    let nested = agy_copy("agy", &gate.join("agy"));
    let indexer = Indexer::new(t.sb.claude.clone(), None)
        .with_codex(t.codex.clone())
        .with_agy(nested);
    let mut db = t.open();
    indexer.scan(&mut db, &mut |_| {}).unwrap();
    let before_agy = rows_of(&db, Provider::Agy);
    let before_claude = rows_of(&db, Provider::Claude).len();

    std::fs::set_permissions(&gate, std::fs::Permissions::from_mode(0o000)).unwrap();
    let report = indexer.scan(&mut db, &mut |_| {});
    let agy_after_blocked = rows_of(&db, Provider::Agy);
    let claude_after_blocked = rows_of(&db, Provider::Claude).len();
    std::fs::set_permissions(&gate, std::fs::Permissions::from_mode(0o755)).unwrap();

    let report = report.unwrap();
    assert!(matches!(report.agy.as_ref().unwrap().state, AgyState::Unreachable(_)), "{:?}", report.agy);
    assert_eq!(agy_after_blocked, before_agy);
    assert_eq!(claude_after_blocked, before_claude);
}

#[test]
fn locked_agy_ledger_leaves_claude_and_codex_alone() {
    let t = Three::new();
    let mut db = t.open();
    db.set_busy_timeout(std::time::Duration::from_millis(150)).unwrap();
    t.scan(&mut db);
    let before_agy = rows_of(&db, Provider::Agy);

    // Hold exclusive write lock on usage-ledger-agy.sqlite from another connection
    let ledger_path = agy_ledger_path(&t.sb.db_path());
    let locker = rusqlite::Connection::open(&ledger_path).unwrap();
    locker.execute_batch("BEGIN EXCLUSIVE").unwrap();

    // Another index process opening with NoRoot must not touch the locked agy ledger at all
    let mut no_root_db = Db::open_with(&t.sb.tmp.path().join("no-root-idx.sqlite"), std::time::Duration::from_millis(150)).unwrap();
    let r_no_root = Indexer::new(t.sb.claude.clone(), None)
        .with_codex(t.codex.clone())
        .with_agy(AgyDir::new(NO_AGY))
        .scan(&mut no_root_db, &mut |_| {})
        .unwrap();
    assert_eq!(r_no_root.agy.as_ref().unwrap().state, AgyState::NoRoot);
    assert!(!rows_of(&no_root_db, Provider::Claude).is_empty());

    // An index reading agy while ledger is locked gets either Locked (reading) or ledger_locked (recording)
    // and Claude + Codex still succeed cleanly
    let r_locked = t.scan(&mut db);
    let ar = r_locked.agy.as_ref().unwrap();
    assert!(ar.state == AgyState::Locked || ar.ledger_locked, "expected lock notice: {ar:?}");
    assert_eq!(rows_of(&db, Provider::Agy), before_agy);
    locker.execute_batch("COMMIT").unwrap();
}

#[test]
fn missing_history_and_annotations_preserve_existing_rows_and_zero_time_falls_back_to_brain_mtime() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);

    // Remove annotations/ and history.jsonl temporarily: existing annotated title & history-only row stay
    let ann_backup = t.sb.tmp.path().join("ann-bak");
    std::fs::rename(t.agy_root().join("annotations"), &ann_backup).unwrap();
    let hist_backup = t.sb.tmp.path().join("hist-bak");
    std::fs::rename(t.agy_root().join("history.jsonl"), &hist_backup).unwrap();

    t.scan(&mut db);
    assert_eq!(row(&db, &a_running()).title.as_deref(), Some(r#"Running "quoted" task"#));
    assert!(db.session(&SessionId::agy(a_hist_only())).unwrap().is_some(), "history-only row must not be deleted while history.jsonl is missing");

    // Restore both
    std::fs::rename(&ann_backup, t.agy_root().join("annotations")).unwrap();
    std::fs::rename(&hist_backup, t.agy_root().join("history.jsonl")).unwrap();

    // Clear raw_summary on a_empty (which has 0001-01-01 timestamps) -> updated_at falls back to brain/<id> mtime
    let brain_dir = t.agy_root().join("brain").join(a_empty());
    let brain_mtime = i64::try_from(
        std::fs::metadata(&brain_dir)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let conn = t.summary_db();
    conn.execute("UPDATE conversation_summaries SET raw_summary = NULL WHERE conversation_id = ?1", [a_empty()]).unwrap();
    drop(conn);

    t.scan(&mut db);
    assert_eq!(row(&db, &a_empty()).updated_at, brain_mtime);
}

// ---- S3: agy_resume_command & ResumeBlocker -----------------------------------------------------

#[test]
fn agy_resume_command_covers_quoting_roots_workspaces_and_blockers() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);

    let fake_home = Path::new("/Users/me");
    let default_dir = AgyDir::new("/Users/me/.gemini/antigravity-cli").with_home(fake_home);
    let non_default_dir = AgyDir::new("/Users/me/custom-agy").with_home(fake_home);
    assert!(default_dir.is_default());
    assert!(!non_default_dir.is_default());

    // Default root + single workspace + dir exists -> cd '<cwd>' && agy --resume <id>
    let plain = row(&db, &a_plain());
    assert_eq!(
        agy_resume_command(&plain, true, &default_dir),
        Ok(format!("cd '{ALPHA_PATH}' && agy --resume {}", a_plain()))
    );

    // Spaces and single quotes in cwd
    let quoted = row(&db, &a_quoted());
    assert_eq!(
        agy_resume_command(&quoted, true, &default_dir),
        Ok(format!(r"cd '/Users/me/My Code/O'\''Brien' && agy --resume {}", a_quoted()))
    );

    // Missing cwd on disk does NOT block resume -> omits `cd`
    assert_eq!(
        agy_resume_command(&quoted, false, &default_dir),
        Ok(format!("agy --resume {}", a_quoted()))
    );

    // No cwd recorded at all -> omits `cd`
    let nocwd = row(&db, &a_nocwd());
    assert_eq!(
        agy_resume_command(&nocwd, false, &default_dir),
        Ok(format!("agy --resume {}", a_nocwd()))
    );

    // Multi-workspace -> omits `cd` even if dir_exists is true
    let multi = row(&db, &a_multiws());
    assert_eq!(
        agy_resume_command(&multi, true, &default_dir),
        Ok(format!("agy --resume {}", a_multiws()))
    );

    // Non-default root -> NotDefaultRoot
    let err = agy_resume_command(&plain, true, &non_default_dir).unwrap_err();
    assert_eq!(err, ResumeBlocker::NotDefaultRoot);
    assert!(err.reason_for(Provider::Agy).contains("default"));

    // Missing conversations/<id>.db -> NoRecord
    let noconv = row(&db, &a_noconv());
    let err = agy_resume_command(&noconv, true, &default_dir).unwrap_err();
    assert_eq!(err, ResumeBlocker::NoRecord);
    assert!(err.reason_for(Provider::Agy).contains("conversations/"));

    // History-only / deleted -> Deleted
    let hist = row(&db, &a_hist_only());
    let err = agy_resume_command(&hist, true, &default_dir).unwrap_err();
    assert_eq!(err, ResumeBlocker::Deleted);
    assert!(err.reason_for(Provider::Agy).contains("Antigravity"));

    // Non-UUID ID -> NotAThreadId
    let mut bad_id = plain.clone();
    bad_id.id = SessionId::agy("not-a-uuid; rm -rf /");
    assert_eq!(agy_resume_command(&bad_id, true, &default_dir), Err(ResumeBlocker::NotAThreadId));
}

// ---- S4: incremental scans, concurrency counts, rebuild, root check -----------------------------

#[test]
fn rescan_without_changes_writes_zero_agy_rows_and_updates_only_changed() {
    let t = Three::new();
    let mut db = t.open();
    let r1 = t.scan(&mut db);
    assert_eq!(r1.agy.as_ref().unwrap().written, SUMMARY_ROWS + 1);

    let (r2, events) = t.scan_events(&mut db);
    let agy2 = r2.agy.as_ref().unwrap();
    assert_eq!((agy2.written, agy2.removed), (0, 0));
    assert!(events.iter().all(|s| s.id.provider() != Provider::Agy));

    // Modify one conversation in summaries DB
    let conn = t.summary_db();
    conn.execute(
        "UPDATE conversation_summaries SET title = 'Renamed title', last_modified_time = '2026-11-24 12:00:00.000000+00:00' WHERE conversation_id = ?1",
        [a_plain()],
    )
    .unwrap();
    drop(conn);

    let (r3, events3) = t.scan_events(&mut db);
    assert_eq!(r3.agy.as_ref().unwrap().written, 1);
    let agy_events: Vec<_> = events3.iter().filter(|s| s.id.provider() == Provider::Agy).collect();
    assert_eq!(agy_events.len(), 1);
    assert_eq!(agy_events[0].id, SessionId::agy(a_plain()));
    assert_eq!(agy_events[0].title.as_deref(), Some("Renamed title"));
}

#[test]
fn interleaved_scans_use_agy_version_and_ledger_observed_counts() {
    let t = Three::new();
    let mut db1 = t.open();
    let mut db2 = Db::open(&t.sb.tmp.path().join("second-index.sqlite")).unwrap();
    t.scan(&mut db1);
    t.scan(&mut db2);

    // Bump AGY_VERSION directly in db1 to simulate another scan committing while a scan was reading
    let v_before: i64 = db1.meta(agent_session_core::index::AGY_VERSION).unwrap().unwrap().parse().unwrap();
    assert!(v_before >= 1);

    // Also verify ledger observed counter increments on every scan even with no row changes
    let obs1 = db1.agy_ledger_observed().unwrap().unwrap();
    t.scan(&mut db1);
    let obs2 = db1.agy_ledger_observed().unwrap().unwrap();
    assert_eq!(obs2, obs1 + 1);

    // Direct ledger write with stale read_before must be rejected (returns false)
    let recorded = db1.record_agy_conversations(&[], obs1).unwrap();
    assert!(!recorded, "stale observed count must not write");
    assert_eq!(db1.agy_ledger_observed().unwrap().unwrap(), obs2);
}

#[test]
fn clear_all_rebuild_preserves_and_reproduces_identical_agy_rows() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);
    let before = rows_of(&db, Provider::Agy);

    // Rebuild while agy DB is locked must keep existing agy rows
    let locker = t.summary_db();
    let mode: String = locker.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "delete");
    locker.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let report = t.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(report.agy.as_ref().unwrap().state, AgyState::Locked);
    assert_eq!(rows_of(&db, Provider::Agy), before);
    locker.execute_batch("COMMIT").unwrap();

    // Normal rebuild produces identical rows
    let report = t.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(report.agy.as_ref().unwrap().state, AgyState::Read);
    assert_eq!(rows_of(&db, Provider::Agy), before);
}

#[test]
fn index_built_from_one_agy_root_refuses_another_and_rebuild_switches_cleanly() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);

    let other_agy = agy_copy("agy_minimal", &t.sb.tmp.path().join("other-agy"));
    let other_indexer = Indexer::new(t.sb.claude.clone(), None)
        .with_codex(t.codex.clone())
        .with_agy(other_agy);
    let err = other_indexer.scan(&mut db, &mut |_| {}).unwrap_err();
    assert!(err.downcast_ref::<RootsChanged>().is_some(), "expected RootsChanged, got: {err:#}");

    // Rebuild switches to the new agy root and drops old agy rows
    other_indexer.rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(natives(&rows_of(&db, Provider::Agy)), [a_plain()]);
}

// ---- S5: deleted conversations preserved via ledger (with AND without history.jsonl) ------------

#[test]
fn deleted_agy_conversations_keep_project_and_title_with_or_without_history_lines() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);

    // a_plain has follow-up prompts in history.jsonl; a_running only ever sent its first prompt (no line with conversationId in history.jsonl)
    let plain_before = row(&db, &a_plain());
    let running_before = row(&db, &a_running());
    assert_eq!(plain_before.user_msg_count, 2);
    assert_eq!(running_before.user_msg_count, 0);

    // Delete both from conversation_summaries.db and delete their conversations/<id>.db + brain/<id>/
    let conn = t.summary_db();
    conn.execute("DELETE FROM conversation_summaries WHERE conversation_id IN (?1, ?2)", [&a_plain(), &a_running()]).unwrap();
    drop(conn);
    for id in [&a_plain(), &a_running()] {
        let _ = std::fs::remove_file(t.agy_root().join("conversations").join(format!("{id}.db")));
        let _ = std::fs::remove_dir_all(t.agy_root().join("brain").join(id));
        let _ = std::fs::remove_file(t.agy_root().join("annotations").join(format!("{id}.pbtxt")));
    }

    // Rescan: both become History/Deleted rows keeping project, title, and timestamps
    t.scan(&mut db);
    for (id, orig_title, orig_proj, want_prompts) in [
        (a_plain(), Some("Fix the agy parser"), ALPHA_PATH, 2),
        (a_running(), Some(r#"Running "quoted" task"#), ALPHA_PATH, 0),
    ] {
        let r = row(&db, &id);
        assert_eq!(kind(&db, &id), "history", "{id}");
        assert_eq!(r.origin, Origin::History, "{id}");
        assert_eq!(r.project_key, orig_proj, "{id}");
        assert_eq!(r.title.as_deref(), orig_title, "{id}");
        assert_eq!(r.user_msg_count, want_prompts, "{id}");
        assert_eq!(r.agy.as_ref().unwrap().facts_from, AgySource::Ledger, "{id}");
        assert_eq!(r.agy.as_ref().unwrap().resume_blocker, Some(ResumeBlocker::Deleted), "{id}");
    }

    // Rebuild index from scratch: both STILL stay as History/Deleted rows with project & title!
    t.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    for (id, orig_title, orig_proj) in [
        (a_plain(), Some("Fix the agy parser"), ALPHA_PATH),
        (a_running(), Some(r#"Running "quoted" task"#), ALPHA_PATH),
    ] {
        let r = row(&db, &id);
        assert_eq!(kind(&db, &id), "history", "after rebuild: {id}");
        assert_eq!(r.project_key, orig_proj, "after rebuild: {id}");
        assert_eq!(r.title.as_deref(), orig_title, "after rebuild: {id}");
    }

    // A conversation ASM never saw and absent from history.jsonl does NOT appear
    assert!(db.session(&SessionId::agy(aid(0xee))).unwrap().is_none());
}

// ---- Read-only guarantee ------------------------------------------------------------------------

#[test]
fn scan_never_modifies_agy_fixture_files() {
    let t = Three::new();
    let before = tree_snapshot(&t.agy_root());
    let mut db = t.open();
    t.scan(&mut db);
    t.scan(&mut db);
    let after = tree_snapshot(&t.agy_root());
    assert_eq!(before, after);
}

// ---- Decision 8: asm CLI does not expose agy in P1 ----------------------------------------------

#[test]
fn cli_output_is_identical_with_or_without_agy_data() {
    let t = Three::new();
    let db_a = t.sb.tmp.path().join("cli-no-agy.sqlite");
    let db_b = t.sb.tmp.path().join("cli-with-agy.sqlite");
    let fav_a = t.sb.tmp.path().join("fav-a");
    let fav_b = t.sb.tmp.path().join("fav-b");

    let run = |db: &Path, agy: &Path, fav: &Path, args: &[&str]| -> (i32, String, String) {
        let out = assert_cmd::cargo::cargo_bin_cmd!("asm")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_APP_DATA_DIR")
            .env("ASM_CLAUDE_DIR", t.sb.root())
            .env("ASM_CODEX_DIR", t.codex.root())
            .env("ASM_AGY_DIR", agy)
            .env("ASM_DB", db)
            .env("ASM_FAVORITES_DIR", fav)
            .env("NO_COLOR", "1")
            .env("TZ", "UTC")
            .args(args)
            .output()
            .unwrap();
        let norm = |b: Vec<u8>| {
            let s = String::from_utf8_lossy(&b).into_owned();
            let s = s.replace(&db.to_string_lossy().into_owned(), "<DB>");
            let re_time = regex::Regex::new(r" · \d+\.\d+s").unwrap();
            let s = re_time.replace_all(&s, " · <T>s").into_owned();
            let re_ms = regex::Regex::new(r#""elapsed_ms": \d+"#).unwrap();
            let s = re_ms.replace_all(&s, r#""elapsed_ms": <T>"#).into_owned();
            let re_size = regex::Regex::new(r"size: [0-9.]+[BKMG]").unwrap();
            re_size.replace_all(&s, "size: <SZ>").into_owned()
        };
        (out.status.code().unwrap_or(-1), norm(out.stdout), norm(out.stderr))
    };

    // Index both
    assert_eq!(run(&db_a, Path::new(NO_AGY), &fav_a, &["index"]).0, 0);
    assert_eq!(run(&db_b, &t.agy_root(), &fav_b, &["index"]).0, 0);

    // Verify agy rows WERE indexed into db_b
    let opened_b = Db::open_read_only(&db_b).unwrap();
    assert_eq!(rows_of(&opened_b, Provider::Agy).len(), SUMMARY_ROWS + 1);

    // Compare CLI outputs across agent commands
    for args in [
        &["projects", "-d", "0", "--no-scan"][..],
        &["projects", "-d", "0", "--json", "--no-scan"],
        &["search", "parser", "-d", "0", "--no-scan"],
        &["search", "parser", "-d", "0", "--json", "--no-scan"],
        &["session", S1, "--provider", "claude", "--no-scan"],
        &["session", &a_plain(), "--no-scan"],
        &["cost", "--no-scan"],
        &["cost", "--json", "--no-scan"],
        &["cache", "-d", "0", "--no-scan"],
        &["stats"],
    ] {
        let a = run(&db_a, Path::new(NO_AGY), &fav_a, args);
        let b = run(&db_b, &t.agy_root(), &fav_b, args);
        assert_eq!(a, b, "mismatch for asm {args:?}");
    }
}

// ---- Real frozen agy reconciliation (ignored by default) ----------------------------------------

/// Run against a frozen copy of `~/.gemini/antigravity-cli`:
/// `ASM_REAL_AGY=<path> cargo test -p agent-session-core --test agy_sessions real_agy_reconciliation -- --ignored --nocapture`
#[test]
#[ignore]
fn real_agy_reconciliation() {
    let root = PathBuf::from(std::env::var("ASM_REAL_AGY").expect("set ASM_REAL_AGY"));
    let tmp = tempfile::tempdir().unwrap();
    let claude = tmp.path().join("empty-claude");
    std::fs::create_dir_all(claude.join("projects")).unwrap();
    let db_path = tmp.path().join("reconcile.sqlite");
    let mut db = Db::open(&db_path).unwrap();
    let agy = AgyDir::new(&root);
    let report = Indexer::new(agent_session_core::claude::paths::ClaudeDir::new(claude), None)
        .with_agy(agy.clone())
        .scan(&mut db, &mut |_| {})
        .unwrap();
    let ar = report.agy.as_ref().unwrap();
    assert_eq!(ar.state, AgyState::Read, "expected Read, got {:?}", ar.state);

    let rows = rows_of(&db, Provider::Agy);
    let conn = agent_session_core::agy::store::open(&agy.summary_db()).unwrap();
    let state = agent_session_core::agy::store::read_summaries(&conn).unwrap().unwrap();
    assert_eq!(rows.len(), state.conversations.len() + ar.history_only);
    println!("Reconciled {} summary rows + {} history-only = {} total rows in {:?}", state.conversations.len(), ar.history_only, rows.len(), ar.elapsed);
    for c in &state.conversations {
        let r = row(&db, &c.id);
        let af = r.agy.as_ref().unwrap();
        let default_dir = AgyDir::new(agent_session_core::claude::paths::home_dir().join(".gemini/antigravity-cli"));
        let res = agy_resume_command(&r, r.cwd.as_deref().is_some_and(|p| Path::new(p).is_dir()), &default_dir);
        println!(
            "{} | kind={} | status={} | steps={} | prompts={} | branch={:?} | proj={} | title={:?} | log={} | resume={}",
            c.id,
            SessionKind::of(&r).as_str(),
            af.status.as_deref().unwrap_or("-"),
            af.step_count,
            r.user_msg_count,
            r.git_branch,
            r.project_key,
            r.display_title(),
            af.transcript_path.is_some(),
            res.is_ok(),
        );
    }
}

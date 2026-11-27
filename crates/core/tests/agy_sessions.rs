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
    assert_eq!(plain.user_msg_count, 3, "counts USER_INPUT lines in transcript_full.jsonl");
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
    // P2: its log is read (tests/agy_conversation.rs)
    assert_eq!(plain.locator().reader(), Reader::AgyTranscript);
    assert_eq!(plain.locator().unreadable(), None);
    assert_eq!(plain.locator().reveal_path(), pf.transcript_path.as_deref());
    // Three::new() scans a non-default root (tmp/agy), so Locator::resumable agrees with agy_resume_command
    assert_eq!(plain.locator().resumable(), Resumable::No);
    assert_eq!(pf.resume_blocker, Some(ResumeBlocker::NotDefaultRoot));
    // Usage is empty/zero in P1
    assert_eq!(plain.cost_usd, None);
    assert_eq!((plain.tokens_in, plain.tokens_out, plain.tokens_cache_read), (0, 0, 0));

    // 2. Running conversation with title from annotations/*.pbtxt (unescaped)
    let running = row(&db, &a_running());
    assert_eq!(kind(&db, &a_running()), "cli");
    assert_eq!(running.title.as_deref(), Some(r#"Running "quoted" task"#));
    assert_eq!(running.first_prompt, "Run the build");
    assert_eq!(running.user_msg_count, 1, "single-prompt session counts USER_INPUT from transcript_full.jsonl");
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

/// Decision 40's boundaries (usage review R2), one agy root layout per row: a root that holds
/// none of agy's records is no root (`NoRoot`: no agy row, no agy ledger opened); any one of
/// them — the summary database, its `-wal` alone, `history.jsonl`, a folder under `brain/`, an
/// entry in `conversations/` or `annotations/` — makes it a root that is read. Files under
/// `brain/` and entries starting with `.` are not records; a place that cannot be looked at counts
/// as one that has something (reading it is what says what is wrong).
#[cfg(unix)]
#[test]
fn agy_root_layouts_with_and_without_any_of_agy_s_records() {
    use std::os::unix::fs::PermissionsExt;

    enum Put {
        Dir(&'static str),
        File(&'static str),
        Link(&'static str, &'static str),
        /// a folder nobody can list (mode 000), opened up again after the scan
        Sealed(&'static str),
    }
    use Put::*;
    let no_root = true;
    let rows: &[(&str, &[Put], bool)] = &[
        ("an empty folder", &[], no_root),
        ("empty brain/, presence/ and cache/", &[Dir("brain"), Dir("presence"), Dir("cache")], no_root),
        ("empty conversations/ and annotations/", &[Dir("conversations"), Dir("annotations")], no_root),
        ("files where agy keeps nothing of a conversation", &[File("presence/p.json"), File("cache/c.bin"), File("settings.json")], no_root),
        ("only files under brain/", &[File("brain/notes.txt"), File("brain/.DS_Store")], no_root),
        ("only entries starting with a dot",
            &[File(".DS_Store"), Dir("brain/.tmp"), File("conversations/.DS_Store"), File("annotations/.x.pbtxt")], no_root),
        ("conversation_summaries.db", &[File("conversation_summaries.db")], !no_root),
        ("only the summary database's -wal", &[File("conversation_summaries.db-wal")], !no_root),
        ("a summary database link to nothing", &[Link("conversation_summaries.db", "gone.db")], !no_root),
        ("history.jsonl", &[File("history.jsonl")], !no_root),
        ("an empty history.jsonl", &[File("history.jsonl.empty")], !no_root),
        ("a conversation folder under brain/", &[Dir("brain/a1000099-a999-4000-8000-000000000099")], !no_root),
        ("a file under conversations/", &[File("conversations/c.db")], !no_root),
        ("a file under annotations/", &[File("annotations/x.pbtxt")], !no_root),
        ("brain/ that cannot be listed", &[Sealed("brain")], !no_root),
        ("conversations/ that cannot be listed", &[Sealed("conversations")], !no_root),
        ("annotations/ that cannot be listed", &[Sealed("annotations")], !no_root),
    ];

    let sb = sandbox();
    let mut wrong = Vec::new();
    for (i, (what, puts, want_no_root)) in rows.iter().enumerate() {
        let root = sb.tmp.path().join(format!("agy-{i}"));
        std::fs::create_dir_all(&root).unwrap();
        for put in puts.iter() {
            match put {
                Dir(rel) | Sealed(rel) => std::fs::create_dir_all(root.join(rel)).unwrap(),
                // `history.jsonl.empty`: a history.jsonl of 0 bytes
                File(rel) => {
                    let (rel, body) = rel.strip_suffix(".empty").map_or((*rel, &b"x\n"[..]), |rel| (rel, &b""[..]));
                    std::fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
                    std::fs::write(root.join(rel), body).unwrap();
                }
                Link(rel, to) => std::os::unix::fs::symlink(root.join(to), root.join(rel)).unwrap(),
            }
        }
        let sealed: Vec<PathBuf> = puts.iter().filter_map(|p| match p { Sealed(rel) => Some(root.join(rel)), _ => None }).collect();
        for path in &sealed {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let db_path = sb.tmp.path().join(format!("index-{i}")).join("index.sqlite");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let mut db = Db::open(&db_path).unwrap();
        let scanned = Indexer::new(sb.claude.clone(), None).with_agy(AgyDir::new(&root)).scan(&mut db, &mut |_| {});
        for path in &sealed {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let state = scanned.unwrap().agy.unwrap().state;
        let is_no_root = state == AgyState::NoRoot;
        let quiet = rows_of(&db, Provider::Agy).is_empty() && !agy_ledger_path(&db_path).exists();
        if is_no_root != *want_no_root || (is_no_root && !quiet) {
            wrong.push(format!("{what}: {state:?} (agy rows or agy ledger: {})", !quiet));
        }
    }
    assert!(wrong.is_empty(), "layouts read the wrong way:\n{}", wrong.join("\n"));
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

/// git carries no empty directory: a fixture directory a test needs (`brain/<id>` of a
/// conversation without a log, an empty `annotations/`) is missing from a fresh checkout, as in
/// the release CI, unless the generator puts a file in it (`.gitkeep`). A directory with its own
/// `.gitignore` (a tool's cache) is no part of the fixtures.
#[test]
fn the_fixtures_have_no_empty_directory_a_fresh_checkout_would_lack() {
    fn empty_dirs(dir: &Path, out: &mut Vec<PathBuf>) {
        if dir.join(".gitignore").exists() {
            return;
        }
        let entries: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        if entries.is_empty() {
            out.push(dir.to_path_buf());
        }
        for entry in entries {
            if entry.file_type().unwrap().is_dir() {
                empty_dirs(&entry.path(), out);
            }
        }
    }
    let mut found = Vec::new();
    empty_dirs(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"), &mut found);
    assert!(found.is_empty(), "empty fixture directories (gen_fixtures.py should put a .gitkeep in them): {found:#?}");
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

/// Runs a scan on `index` that pauses right after `agy::prepare` (before entering the write
/// transaction) via a deterministic channel gate (no sleep), runs `meanwhile`, then releases it.
fn with_agy_scan_paused(t: &Three, index: PathBuf, meanwhile: impl FnOnce()) -> ScanReport {
    use std::sync::{Arc, Mutex, mpsc};
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let indexer = t.indexer().with_agy_after_prepare(Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx.lock().unwrap().recv().unwrap();
    }));
    let paused = std::thread::spawn(move || {
        let mut db = Db::open(&index).unwrap();
        indexer.scan(&mut db, &mut |_| {}).unwrap()
    });
    entered_rx.recv().unwrap();
    meanwhile();
    release_tx.send(()).unwrap();
    paused.join().unwrap()
}

fn rename_agy(t: &Three, id: &str, title: &str) {
    let conn = t.summary_db();
    conn.execute(
        "UPDATE conversation_summaries SET title = ?1, last_modified_time = '2026-11-25 09:00:00.000000+00:00' WHERE conversation_id = ?2",
        rusqlite::params![title, id],
    )
    .unwrap();
}

fn delete_agy(t: &Three, id: &str) {
    let conn = t.summary_db();
    conn.execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [id]).unwrap();
    let _ = std::fs::remove_file(t.agy_root().join("conversations").join(format!("{id}.db")));
    let _ = std::fs::remove_dir_all(t.agy_root().join("brain").join(id));
    let _ = std::fs::remove_file(t.agy_root().join("annotations").join(format!("{id}.pbtxt")));
}

/// C1: two interleaved scans of the same index — the scan that read later commits first, so the
/// earlier scan hits `superseded` and writes nothing over the index or ledger.
#[test]
fn interleaved_scans_on_same_index_reject_older_read_via_superseded() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);
    drop(db);

    let index = t.sb.db_path();
    let r1 = with_agy_scan_paused(&t, index.clone(), || {
        rename_agy(&t, &a_plain(), "Fresh agy title");
        let mut db2 = Db::open(&index).unwrap();
        let r2 = t.scan(&mut db2);
        let a2 = r2.agy.as_ref().unwrap();
        assert!(!a2.superseded && a2.written == 1, "{a2:?}");
        assert_eq!(row(&db2, &a_plain()).display_title(), "Fresh agy title");
    });
    let a1 = r1.agy.as_ref().unwrap();
    assert!(a1.superseded && a1.written == 0, "earlier scan must be superseded: {a1:?}");

    let mut db = t.open();
    assert_eq!(row(&db, &a_plain()).display_title(), "Fresh agy title");
    delete_agy(&t, &a_plain());
    t.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    let deleted = row(&db, &a_plain());
    assert_eq!((deleted.origin, deleted.display_title()), (Origin::History, "Fresh agy title"));
}

/// C1: two interleaved scans on two indexes sharing `usage-ledger-agy.sqlite` — the earlier read
/// commits last, gets `ledger_superseded`, and the ledger retains the later read's title.
#[test]
fn interleaved_scans_on_two_indexes_keep_later_read_in_shared_ledger() {
    let t = Three::new();
    let other = t.sb.tmp.path().join("other-index.sqlite");
    let mut db1 = t.open();
    let mut db2 = Db::open(&other).unwrap();
    t.scan(&mut db1);
    t.scan(&mut db2);
    drop((db1, db2));

    let r1 = with_agy_scan_paused(&t, t.sb.db_path(), || {
        rename_agy(&t, &a_plain(), "Fresh agy title");
        let mut db2 = Db::open(&other).unwrap();
        t.scan(&mut db2);
        assert_eq!(row(&db2, &a_plain()).display_title(), "Fresh agy title");
    });
    let a1 = r1.agy.as_ref().unwrap();
    assert!(!a1.superseded && a1.ledger_superseded, "expected ledger_superseded: {a1:?}");

    delete_agy(&t, &a_plain());
    for index in [t.sb.db_path(), other] {
        let mut db = Db::open(&index).unwrap();
        t.scan(&mut db);
        let s = row(&db, &a_plain());
        assert_eq!((s.origin, s.display_title()), (Origin::History, "Fresh agy title"), "{}", index.display());
    }
}

/// C1: even when the later scan sees no change vs the ledger (0 rows to upsert), `observed` still
/// advances and stops an earlier scan from writing its intermediate title to the ledger.
#[test]
fn interleaved_later_read_with_no_ledger_row_changes_still_blocks_earlier_read() {
    let t = Three::new();
    let other = t.sb.tmp.path().join("other-index.sqlite");
    let mut db2 = Db::open(&other).unwrap();
    t.scan(&mut db2);
    let original = row(&db2, &a_plain()).display_title().to_string();
    drop(db2);

    rename_agy(&t, &a_plain(), "Intermediate");
    let r1 = with_agy_scan_paused(&t, t.sb.db_path(), || {
        rename_agy(&t, &a_plain(), &original);
        let mut db2 = Db::open(&other).unwrap();
        t.scan(&mut db2);
        assert_eq!(row(&db2, &a_plain()).display_title(), original);
    });
    assert!(r1.agy.as_ref().unwrap().ledger_superseded);

    delete_agy(&t, &a_plain());
    let mut db1 = t.open();
    t.indexer().rebuild(&mut db1, &mut |_| {}).unwrap();
    let mut db2 = Db::open(&other).unwrap();
    t.scan(&mut db2);
    for (label, db) in [("db1 rebuilt", &db1), ("db2", &db2)] {
        let s = row(db, &a_plain());
        assert_eq!((s.origin, s.display_title()), (Origin::History, original.as_str()), "{label}");
    }
}

/// C2: invalid UTF-8 TEXT cells and type mismatches in `conversation_summaries` or
/// `conversation_parents` degrade only that field, record `degraded_fields`, and never block
/// scanning the damaged row or any other row.
#[test]
fn invalid_utf8_and_type_mismatch_cells_degrade_only_that_field_and_never_block_other_rows() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);

    let conn = t.summary_db();
    conn.execute(
        "UPDATE conversation_summaries
         SET preview = CAST(x'E4B8' AS TEXT),
             title = CAST(x'61E4' AS TEXT),
             status = CAST(x'FF' AS TEXT),
             step_count = 'abc',
             nesting_depth = -5,
             workspace_uris = 'not json [',
             last_modified_time = 'garbage'
         WHERE conversation_id = ?1",
        [a_plain()],
    )
    .unwrap();
    conn.execute(
        "UPDATE conversation_summaries SET title = x'C3' WHERE conversation_id = ?1",
        [a_agent()],
    )
    .unwrap();
    conn.execute(
        "UPDATE conversation_summaries SET title = 'B RENAMED AFTER DAMAGE' WHERE conversation_id = ?1",
        [a_running()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO conversation_parents (conversation_id, parent_id) VALUES (CAST(x'FF' AS TEXT), ?1)",
        [a_plain()],
    )
    .unwrap();
    drop(conn);

    let report = t.scan(&mut db);
    let agy = report.agy.as_ref().unwrap();
    assert_eq!(agy.state, AgyState::Read, "bad cells must never degrade the entire agy source: {agy:?}");
    assert!(agy.degraded_fields >= 7, "expected degraded_fields to count every bad cell: {agy:?}");
    // Unrelated row B received its update normally
    assert_eq!(row(&db, &a_running()).title.as_deref(), Some("B RENAMED AFTER DAMAGE"));
    // Damaged row A is still indexed with degraded fields cleared/fallback
    let damaged = row(&db, &a_plain());
    assert_eq!(damaged.agy.as_ref().unwrap().status, None);
    assert_eq!(damaged.agy.as_ref().unwrap().step_count, 0);
    assert_eq!(damaged.agy.as_ref().unwrap().nesting_depth, 0);
    assert_eq!(damaged.project_key, UNKNOWN_PROJECT);
    // Row with BLOB title degrades title field cleanly instead of keeping binary garbage
    let blob_row = row(&db, &a_agent());
    assert_eq!(blob_row.title, None);
}

/// C5: two different agy roots containing the same conversation ID share one `usage-ledger-agy.sqlite`
/// without overwriting each other's `source_root` or metadata (`PRIMARY KEY (source_root, id)`).
#[test]
fn shared_ledger_keeps_same_id_separate_per_source_root() {
    let sb = sandbox();
    let root_a = agy_copy("agy", &sb.tmp.path().join("agy-a"));
    let root_b = agy_copy("agy", &sb.tmp.path().join("agy-b"));

    // Give a_plain distinct titles in root_a and root_b
    for (dir, title) in [(&root_a, "Title from A"), (&root_b, "Title from B")] {
        let conn = rusqlite::Connection::open(dir.summary_db()).unwrap();
        conn.execute("UPDATE conversation_summaries SET title = ?1 WHERE conversation_id = ?2", [title, &a_plain()]).unwrap();
    }

    let idx_a_path = sb.tmp.path().join("idx-a.sqlite");
    let idx_b_path = sb.tmp.path().join("idx-b.sqlite");
    let mut db_a = Db::open(&idx_a_path).unwrap();
    let mut db_b = Db::open(&idx_b_path).unwrap();
    let ix_a = Indexer::new(sb.claude.clone(), None).with_agy(root_a.clone());
    let ix_b = Indexer::new(sb.claude.clone(), None).with_agy(root_b.clone());

    ix_a.scan(&mut db_a, &mut |_| {}).unwrap();
    ix_b.scan(&mut db_b, &mut |_| {}).unwrap();
    assert_eq!(row(&db_a, &a_plain()).title.as_deref(), Some("Title from A"));
    assert_eq!(row(&db_b, &a_plain()).title.as_deref(), Some("Title from B"));

    // Delete a_plain from root_a -> idx_a must still preserve it with "Title from A"!
    let conn_a = rusqlite::Connection::open(root_a.summary_db()).unwrap();
    conn_a.execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [a_plain()]).unwrap();
    drop(conn_a);
    let _ = std::fs::remove_file(root_a.root().join("annotations").join(format!("{}.pbtxt", a_plain())));
    ix_a.scan(&mut db_a, &mut |_| {}).unwrap();
    let del_a = row(&db_a, &a_plain());
    assert_eq!(del_a.origin, Origin::History);
    assert_eq!(del_a.title.as_deref(), Some("Title from A"));
    assert_eq!(del_a.agy.as_ref().unwrap().facts_from, AgySource::Ledger);

    // Delete a_plain from root_b -> idx_b preserves it independently with "Title from B"!
    let conn_b = rusqlite::Connection::open(root_b.summary_db()).unwrap();
    conn_b.execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [a_plain()]).unwrap();
    drop(conn_b);
    let _ = std::fs::remove_file(root_b.root().join("annotations").join(format!("{}.pbtxt", a_plain())));
    ix_b.scan(&mut db_b, &mut |_| {}).unwrap();
    let del_b = row(&db_b, &a_plain());
    assert_eq!(del_b.origin, Origin::History);
    assert_eq!(del_b.title.as_deref(), Some("Title from B"));
    assert_eq!(del_b.agy.as_ref().unwrap().facts_from, AgySource::Ledger);
}

/// C6: `Locator::resumable()` and `agy_resume_command` agree on every row across default root,
/// non-default root, non-UUID IDs, missing conversation DBs, and history/deleted rows;
/// `Locator::unreadable_reason()` uses source-aware wording while `.reason()` keeps Codex default.
#[test]
fn locator_resumable_matches_agy_resume_command_across_roots_ids_and_dbs() {
    let sb = sandbox();
    let codex = codex_copy("codex", &sb.tmp.path().join("codex"));

    // 1. Default root (<fake_home>/.gemini/antigravity-cli)
    let fake_home = sb.tmp.path().join("fake-home");
    let default_root = fake_home.join(".gemini/antigravity-cli");
    let default_agy = agy_copy("agy", &default_root).with_home(&fake_home);
    assert!(default_agy.is_default());

    // Insert a non-UUID conversation WITH a conversations/<id>.db to verify UUID enforcement in both places
    let bad_id = "not-a-uuid-id";
    let conn = rusqlite::Connection::open(default_agy.summary_db()).unwrap();
    conn.execute(
        "INSERT INTO conversation_summaries (conversation_id, title, preview, step_count, last_modified_time, workspace_uris, status, last_user_input_time)
         VALUES (?1, 'Bad ID', 'hi', 1, '2026-11-23 10:00:00.000000+00:00', ?2, 'CASCADE_RUN_STATUS_IDLE', '2026-11-23 10:00:00.000000+00:00')",
        [bad_id, &format!(r#"["file://{ALPHA_PATH}"]"#)],
    )
    .unwrap();
    drop(conn);
    std::fs::write(default_agy.conv_db(bad_id), b"placeholder").unwrap();

    let mut db_def = Db::open(&sb.tmp.path().join("idx-default.sqlite")).unwrap();
    Indexer::new(sb.claude.clone(), None)
        .with_codex(codex.clone())
        .with_agy(default_agy.clone())
        .scan(&mut db_def, &mut |_| {})
        .unwrap();

    for r in rows_of(&db_def, Provider::Agy) {
        let loc_ok = r.locator().resumable() == Resumable::Yes;
        let cmd_ok_t = agy_resume_command(&r, true, &default_agy).is_ok();
        let cmd_ok_f = agy_resume_command(&r, false, &default_agy).is_ok();
        assert_eq!(loc_ok, cmd_ok_t, "default root mismatch (dir_exists=true) for {}", r.id.native());
        assert_eq!(loc_ok, cmd_ok_f, "default root mismatch (dir_exists=false) for {}", r.id.native());
    }
    assert_eq!(row(&db_def, &a_plain()).locator().resumable(), Resumable::Yes);
    assert_eq!(row(&db_def, &a_noconv()).locator().resumable(), Resumable::No);
    assert_eq!(row(&db_def, &a_hist_only()).locator().resumable(), Resumable::No);
    let bad_row = row(&db_def, bad_id);
    assert_eq!(bad_row.locator().resumable(), Resumable::No);
    assert_eq!(agy_resume_command(&bad_row, true, &default_agy), Err(ResumeBlocker::NotAThreadId));

    // 2. Non-default root: Locator::resumable() must be No on every row, matching NotDefaultRoot
    let non_default_agy = agy_copy("agy", &sb.tmp.path().join("custom-agy")).with_home(&fake_home);
    assert!(!non_default_agy.is_default());
    let mut db_non = Db::open(&sb.tmp.path().join("idx-nondefault.sqlite")).unwrap();
    Indexer::new(sb.claude.clone(), None)
        .with_agy(non_default_agy.clone())
        .scan(&mut db_non, &mut |_| {})
        .unwrap();
    for r in rows_of(&db_non, Provider::Agy) {
        assert_eq!(r.locator().resumable(), Resumable::No, "non-default root row must not be resumable: {}", r.id.native());
        assert!(agy_resume_command(&r, true, &non_default_agy).is_err());
    }
    assert_eq!(agy_resume_command(&row(&db_non, &a_plain()), true, &non_default_agy), Err(ResumeBlocker::NotDefaultRoot));

    // 3. Source-aware unreadable_reason vs preserved Codex default wording
    let agy_nolog = row(&db_def, &a_nolog());
    assert!(agy_nolog.locator().unreadable_reason().unwrap().contains("Antigravity"));
    let agy_hist = row(&db_def, &a_hist_only());
    assert!(agy_hist.locator().unreadable_reason().unwrap().contains("Antigravity"));
    assert!(Unreadable::Deleted.reason().contains("Codex"));
    assert!(Unreadable::Deleted.to_string().contains("Codex"));
    assert!(ResumeBlocker::Deleted.reason().contains("Codex"));
}

/// Decision 15: P1 Prompts count reads `USER_INPUT` lines from `transcript_full.jsonl` (or
/// `transcript.jsonl`), caches by size + mtime so unchanged files are not re-read, updates on
/// growth, and falls back to `history.jsonl` / ledger when no transcript exists.
#[test]
fn prompts_count_reads_user_input_incrementally_and_falls_back_to_history_and_ledger() {
    let t = Three::new();
    let mut db = t.open();

    let r1 = t.scan(&mut db);
    let agy1 = r1.agy.as_ref().unwrap();
    assert_eq!(agy1.transcripts_counted, 9, "fixture has 9 conversations with transcript files");
    assert_eq!(row(&db, &a_plain()).user_msg_count, 3, "3 USER_INPUT lines, ignoring PLANNER_RESPONSE and malformed line");
    assert_eq!(row(&db, &a_running()).user_msg_count, 1, "single-prompt session has 1 USER_INPUT");
    assert_eq!(row(&db, &a_agent()).user_msg_count, 1, "transcript.jsonl fallback counts USER_INPUT");
    assert_eq!(row(&db, &a_nolog()).user_msg_count, 1, "no transcript and no follow-up: its first prompt (C11)");
    assert_eq!(row(&db, &a_hist_only()).user_msg_count, 2, "history-only falls back to history.jsonl");

    // Second scan without transcript changes must NOT re-read any transcript file
    #[cfg(unix)]
    let plain_log = row(&db, &a_plain()).agy.as_ref().unwrap().transcript_path.clone().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Make unreadable without changing size or mtime -> if scan tried to open it, count would fail/change
        std::fs::set_permissions(&plain_log, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    let r2 = t.scan(&mut db);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&plain_log, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let agy2 = r2.agy.as_ref().unwrap();
    assert_eq!(agy2.transcripts_counted, 0, "unchanged transcripts must not be re-read");
    assert_eq!(agy2.written, 0);
    assert_eq!(row(&db, &a_plain()).user_msg_count, 3);

    // Append one USER_INPUT line to a_plain's transcript -> only that 1 file is re-read
    use std::io::Write;
    let plain_path = row(&db, &a_plain()).agy.as_ref().unwrap().transcript_path.clone().unwrap();
    let mut f = std::fs::OpenOptions::new().append(true).open(&plain_path).unwrap();
    writeln!(f, r#"{{"type":"USER_INPUT","step_index":5,"content":"one more"}}"#).unwrap();
    drop(f);

    let r3 = t.scan(&mut db);
    let agy3 = r3.agy.as_ref().unwrap();
    assert_eq!(agy3.transcripts_counted, 1);
    assert_eq!(row(&db, &a_plain()).user_msg_count, 4);

    // Delete brain/<a_plain> while keeping summary row -> falls back to ledger's saved count (4)
    std::fs::remove_dir_all(t.agy_root().join("brain").join(a_plain())).unwrap();
    t.scan(&mut db);
    assert_eq!(row(&db, &a_plain()).user_msg_count, 4, "ledger preserves last prompt count when transcript disappears");
}

/// C11: without a transcript log the count falls back to `history.jsonl`, whose lines with a
/// `conversationId` are the follow-ups only: agy writes the first prompt without one. A known
/// first prompt (the summary's `preview`) is counted on top, so a one-prompt conversation without
/// a log is not 0 (and not an empty session); a 0-step one without a preview stays 0, and a
/// conversation ASM never saw (history follow-ups only, first prompt unknown) counts what it has.
/// The count the ledger keeps for a deleted conversation is the one with the first prompt.
#[test]
fn without_a_transcript_log_a_known_first_prompt_is_counted_with_the_follow_ups() {
    let t = Three::new();
    let mut db = t.open();
    t.scan(&mut db);
    assert_eq!(row(&db, &a_nolog()).user_msg_count, 1, "preview only: the first prompt");
    assert_eq!(row(&db, &a_empty()).user_msg_count, 0, "0 steps, no preview: nothing");
    assert_eq!(row(&db, &a_hist_only()).user_msg_count, 2, "never seen: the follow-ups history has");

    // two follow-ups of a_nolog in history.jsonl: first prompt + 2
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(t.agy_root().join("history.jsonl")).unwrap();
    for (n, at) in [(1, "2026-11-04T01:32:00Z"), (2, "2026-11-04T01:33:00Z")] {
        writeln!(f, r#"{{"display":"follow-up {n}","timestamp":{},"workspace":"{WORK_ALPHA}","conversationId":"{}"}}"#, ms(at), a_nolog()).unwrap();
    }
    drop(f);
    t.scan(&mut db);
    assert_eq!(row(&db, &a_nolog()).user_msg_count, 3);

    // deleted since: the ledger's count (with the first prompt) stays, history adds no more
    delete_agy(&t, &a_nolog());
    t.scan(&mut db);
    let gone = row(&db, &a_nolog());
    assert_eq!((kind(&db, &a_nolog()), gone.user_msg_count), ("history", 3));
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

    // a_plain has 3 USER_INPUT in transcript_full.jsonl (+ 2 follow-ups in history.jsonl);
    // a_running only ever sent its first prompt (1 USER_INPUT in transcript_full.jsonl, 0 in history.jsonl)
    let plain_before = row(&db, &a_plain());
    let running_before = row(&db, &a_running());
    assert_eq!(plain_before.user_msg_count, 3);
    assert_eq!(running_before.user_msg_count, 1);

    // Delete both from conversation_summaries.db and delete their conversations/<id>.db + brain/<id>/
    let conn = t.summary_db();
    conn.execute("DELETE FROM conversation_summaries WHERE conversation_id IN (?1, ?2)", [&a_plain(), &a_running()]).unwrap();
    drop(conn);
    for id in [&a_plain(), &a_running()] {
        let _ = std::fs::remove_file(t.agy_root().join("conversations").join(format!("{id}.db")));
        let _ = std::fs::remove_dir_all(t.agy_root().join("brain").join(id));
        let _ = std::fs::remove_file(t.agy_root().join("annotations").join(format!("{id}.pbtxt")));
    }

    // Rescan: both become History/Deleted rows keeping project, title, prompt count, and timestamps
    t.scan(&mut db);
    for (id, orig_title, orig_proj, want_prompts) in [
        (a_plain(), Some("Fix the agy parser"), ALPHA_PATH, 3),
        (a_running(), Some(r#"Running "quoted" task"#), ALPHA_PATH, 1),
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

    // Compare CLI outputs: every command scoped to Claude or Codex stays identical with or without
    // agy data in the index (P4: agy-p4-find migrated search/projects/session/transcript,
    // agy-p4-usage cost/cache/stats; their agy parts are in `cli_find_agy.rs` and
    // `cli_usage_agy.rs`).
    for args in [
        &["search", "parser", "--provider", "claude", "-d", "0", "--no-scan"][..],
        &["search", "parser", "--provider", "claude", "-d", "0", "--json", "--no-scan"],
        &["search", "pars.r", "--regex", "--provider", "claude", "-d", "0", "--no-scan"],
        &["session", S1, "--provider", "claude", "--no-scan"],
        &["cost", "--provider", "claude", "--no-scan"],
        &["cost", "--provider", "claude", "--json", "--no-scan"],
        &["cost", "--provider", "codex", "--json", "--no-scan"],
        &["cache", "--provider", "claude", "-d", "0", "--no-scan"],
        &["cache", "--provider", "codex", "-d", "0", "--json", "--no-scan"],
        &["stats", "--provider", "claude"],
        &["stats", "--provider", "codex"],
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

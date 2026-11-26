//! Codex threads in the index (plan `2026-11-23-codex-integration`, P1 `sessions.md`): discovery
//! from the state database, projects shared with Claude, Kind, where each thread's content is,
//! resume commands and why a row cannot be resumed, incremental scans, degraded reads, and the
//! rows of threads Codex deleted (S1–S5, the parts the core can check).

mod common;

use std::path::{Path, PathBuf};

use agent_session_core::codex::CodexDir;
use agent_session_core::index::{CodexState, Db, Indexer, ListFilter, Order, ScanEvent, ScanReport};
use agent_session_core::model::{
    Carrier, CodexHoldings, CodexSource, Origin, Provider, Resumable, ResumeBlocker, RolloutForm, SessionId, SessionSummary,
    UNKNOWN_PROJECT,
};
use agent_session_core::session::{SessionKind, codex_kind, codex_resume_command, project_name};
use common::*;

fn cid(n: u32) -> String {
    format!("019a{n:04x}-c0de-7000-8000-{n:012x}")
}

const ALPHA_PATH: &str = "/Users/me/Code/alpha";
const BETA_PATH: &str = "/Users/me/Code/beta";
const WORK_ALPHA: &str = "/Users/me/Work/alpha";
const DELTA: &str = "/Users/me/Code/delta";
const QUOTED: &str = "/Users/me/My Code/O'Brien";

// the fixture's threads (gen_fixtures.py, codex_threads)
fn c_cli() -> String { cid(1) }
fn c_vscode() -> String { cid(2) }
fn c_arch() -> String { cid(3) }
fn c_archz() -> String { cid(4) }
fn c_exec() -> String { cid(5) }
fn c_sub() -> String { cid(6) }
fn c_fork() -> String { cid(7) }
fn c_orphan() -> String { cid(8) }
fn c_subfork() -> String { cid(9) }
fn c_app() -> String { cid(10) }
fn c_probe() -> String { cid(11) }
fn c_odd() -> String { cid(12) }
fn c_nofile() -> String { cid(13) }
fn c_stale() -> String { cid(14) }
fn c_unzipped() -> String { cid(15) }
fn c_quote() -> String { cid(16) }
fn c_nocwd() -> String { cid(17) }
fn h_gone() -> String { cid(20) }
fn gone() -> String { cid(99) }

const STATE_THREADS: usize = 18;

fn ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso).unwrap().timestamp_millis()
}

struct Both {
    sb: Sandbox,
    codex: CodexDir,
}

impl Both {
    fn new() -> Both {
        let sb = sandbox();
        let codex = codex_copy("codex", &sb.tmp.path().join("codex"));
        Both { sb, codex }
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

    fn scan(&self, db: &mut Db) -> ScanReport {
        self.indexer().scan(db, &mut |_| {}).unwrap()
    }

    /// The scan, with the rows it hands out.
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

    fn state(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.root().join("state_5.sqlite")).unwrap()
    }

    fn rollout(&self, native: &str) -> PathBuf {
        self.state().query_row("SELECT rollout_path FROM threads WHERE id = ?1", [native], |r| r.get::<_, String>(0)).unwrap().into()
    }
}

fn row(db: &Db, native: &str) -> SessionSummary {
    db.session(&SessionId::codex(native)).unwrap().unwrap_or_else(|| panic!("no row for {native}"))
}

fn rows_of(db: &Db, provider: Provider) -> Vec<SessionSummary> {
    db.list_sessions(&ListFilter { provider: Some(provider), order: Order::UpdatedDesc, ..Default::default() }).unwrap()
}

fn natives(rows: &[SessionSummary]) -> Vec<String> {
    let mut ids: Vec<String> = rows.iter().map(|s| s.id.native().to_string()).collect();
    ids.sort();
    ids
}

fn holdings(s: &SessionSummary) -> CodexHoldings {
    s.locator().codex_holdings().unwrap()
}

fn kind(db: &Db, native: &str) -> &'static str {
    SessionKind::of(&row(db, native)).as_str()
}

/// The Claude rows of a Claude-only scan of the same sandbox, for comparing.
fn claude_only(sb: &Sandbox) -> Vec<SessionSummary> {
    let mut db = Db::open_in_memory().unwrap();
    Indexer::new(sb.claude.clone(), None).scan(&mut db, &mut |_| {}).unwrap();
    rows_of(&db, Provider::Claude)
}

// ---- S1: two sources in one index, one project per path -----------------------------------------

/// Every thread of the state database is a row, and so is each thread only `history.jsonl`
/// still has. Claude's rows are what a Claude-only scan gives.
#[test]
fn every_thread_and_every_history_only_thread_is_one_row_beside_claude_s() {
    let b = Both::new();
    let mut db = b.open();
    let report = b.scan(&mut db);
    let codex = report.codex.as_ref().unwrap();
    assert_eq!(codex.state, CodexState::Read);
    assert_eq!((codex.threads, codex.history_only, codex.written), (STATE_THREADS, 1, STATE_THREADS + 1));

    let rows = rows_of(&db, Provider::Codex);
    let mut want: Vec<String> = (1..=17).map(cid).chain([S1.to_string(), h_gone()]).collect();
    want.sort();
    assert_eq!(natives(&rows), want);
    assert!(rows.iter().all(|s| s.id.row_key() == format!("codex:{}", s.id.native())));

    let mut claude = rows_of(&db, Provider::Claude);
    let mut alone = claude_only(&b.sb);
    for s in claude.iter_mut().chain(alone.iter_mut()) {
        s.file_size = None; // same files; keeps the comparison about the rows
    }
    assert_eq!(claude, alone);
    // the default list holds both
    assert_eq!(db.list_sessions(&ListFilter::default()).unwrap().len(), claude.len() + rows.len());
}

/// A Codex thread in a Claude project's directory is in that project; a directory with the same
/// last component is another project, though both are named `alpha`.
#[test]
fn a_thread_joins_the_project_of_its_path_and_a_namesake_path_stays_apart() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let s1 = db.session(&SessionId::claude(S1)).unwrap().unwrap();
    let cli = row(&db, &c_cli());
    assert_eq!((s1.project_key.as_str(), cli.project_key.as_str()), (ALPHA_PATH, ALPHA_PATH));
    assert_eq!(cli.project_path.as_deref(), Some(ALPHA_PATH));
    assert_eq!(cli.encoded_dir, None);
    let archz = row(&db, &c_archz());
    assert_eq!(archz.project_key, WORK_ALPHA);
    assert_eq!((project_name(&cli).as_str(), project_name(&archz).as_str()), ("alpha", "alpha"));
    // one project row per path, whatever sources it has
    let projects = db.projects().unwrap();
    let alpha = projects.iter().find(|p| p.key == ALPHA_PATH).unwrap();
    let codex_in_alpha = rows_of(&db, Provider::Codex).iter().filter(|s| s.project_key == ALPHA_PATH).count();
    let claude_in_alpha = rows_of(&db, Provider::Claude).iter().filter(|s| s.project_key == ALPHA_PATH).count();
    assert_eq!(alpha.session_count, codex_in_alpha + claude_in_alpha);
    assert!(codex_in_alpha >= 8 && claude_in_alpha >= 3, "{codex_in_alpha} {claude_in_alpha}");
    assert!(projects.iter().any(|p| p.key == DELTA), "a project only Codex has");
}

/// A working directory reached through a symlink is the project of the real directory.
#[cfg(unix)]
#[test]
fn a_thread_in_a_symlinked_directory_joins_the_project_of_the_real_one() {
    let b = Both::new();
    let real = b.sb.tmp.path().join("real-project");
    std::fs::create_dir_all(&real).unwrap();
    let real = real.canonicalize().unwrap();
    let link = b.sb.tmp.path().join("link-project");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let state = b.state();
    state.execute("UPDATE threads SET cwd = ?1 WHERE id = ?2", [real.to_str().unwrap(), &c_exec()]).unwrap();
    state.execute("UPDATE threads SET cwd = ?1 WHERE id = ?2", [link.to_str().unwrap(), &c_fork()]).unwrap();
    drop(state);
    let mut db = b.open();
    b.scan(&mut db);
    let (exec, fork) = (row(&db, &c_exec()), row(&db, &c_fork()));
    assert_eq!(exec.project_key, real.to_str().unwrap());
    assert_eq!(fork.project_key, real.to_str().unwrap(), "the link resolves to the real directory's project");
    assert_eq!(fork.cwd.as_deref(), link.to_str(), "the row keeps the directory as recorded");
}

/// A Codex thread with the native id of a Claude session is a row of its own.
#[test]
fn the_codex_twin_of_a_claude_session_is_a_row_of_its_own() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let claude = db.session(&SessionId::claude(S1)).unwrap().unwrap();
    let twin = row(&db, S1);
    assert_eq!((claude.id.provider(), twin.id.provider()), (Provider::Claude, Provider::Codex));
    assert_eq!(twin.id.row_key(), format!("codex:{S1}"));
    assert_ne!(claude.title, twin.title);
    assert_eq!(twin.display_title(), "codex twin of a claude session");
}

/// The source filter of a session list: each source alone, both by default.
#[test]
fn a_list_filtered_by_source_has_that_source_only() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let claude = rows_of(&db, Provider::Claude);
    let codex = rows_of(&db, Provider::Codex);
    assert!(claude.iter().all(|s| s.id.provider() == Provider::Claude) && !claude.is_empty());
    assert!(codex.iter().all(|s| s.id.provider() == Provider::Codex) && !codex.is_empty());
    let by_prefix = db.find_by_prefix_in(Some(Provider::Claude), &S1[..8]).unwrap();
    assert_eq!(by_prefix.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), [SessionId::claude(S1)]);
    assert_eq!(db.find_by_prefix_in(None, &S1[..8]).unwrap().len(), 2);
    assert_eq!(db.find_by_prefix_in(Some(Provider::Codex), &c_cli()).unwrap().len(), 1);
}

// ---- Kind, titles, times ------------------------------------------------------------------------

/// Kind: subagent first (its thread_source, or a structured source; an empty thread_source does
/// not count), then exec, then the terminal client, then any other client, else Other. The raw
/// fields stay on the row.
#[test]
fn the_kind_follows_subagent_exec_terminal_and_other_clients_in_that_order() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    for (native, want) in [
        (c_cli(), "cli"),
        (c_vscode(), "cli"),
        (c_arch(), "cli"),
        (c_exec(), "exec"),
        (c_sub(), "subagent"),
        (c_subfork(), "subagent"),
        (c_fork(), "cli"),
        (c_app(), "app-server"),
        (c_probe(), "app-server"),
        (c_odd(), "other"),
        (h_gone(), "history"),
    ] {
        assert_eq!(kind(&db, &native), want, "{native}");
    }
    let app = row(&db, &c_app());
    let thread = app.codex.as_ref().unwrap();
    assert_eq!((thread.source.as_deref(), thread.originator.as_deref(), thread.thread_source.as_deref()), (Some("vscode"), Some("vibench_dispatcher"), None));
    let sub = row(&db, &c_sub());
    assert!(sub.codex.as_ref().unwrap().source.as_deref().unwrap().starts_with(r#"{"subagent":"#));

    // the rule on its own
    let structured = r#"{"subagent":{"thread_spawn":{"parent_thread_id":"p"}}}"#;
    assert_eq!(codex_kind(Some(structured), Some("vibench_dispatcher"), None), SessionKind::Subagent);
    assert_eq!(codex_kind(Some("cli"), Some("codex_exec"), Some("user")), SessionKind::Exec);
    assert_eq!(codex_kind(Some("exec"), None, None), SessionKind::Exec);
    assert_eq!(codex_kind(Some("vscode"), Some("codex-tui"), Some("")), SessionKind::Cli);
    assert_eq!(codex_kind(Some("cli"), None, None), SessionKind::Other);
    assert_eq!(codex_kind(Some(r#"{"custom":"atlas"}"#), Some(""), None), SessionKind::Other);
}

/// Title: the name the user gave (the state database, else `session_index.jsonl`, its last line),
/// else the client's title, else the first prompt; a subagent without any is named by its
/// nickname. First and last prompts and the prompt count come from the thread history database's
/// user input once it was read, else from `history.jsonl` (a deleted thread's).
#[test]
fn titles_prefer_the_user_s_name_then_the_client_s_title_then_the_first_prompt() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let cli = row(&db, &c_cli());
    assert_eq!(cli.display_title(), "Fix the parser");
    assert_eq!(cli.first_prompt, "fix the parser in alpha\nand add tests");
    assert_eq!(cli.last_prompt.as_deref(), Some("now run the tests"));
    assert_eq!(cli.user_msg_count, 2);
    assert_eq!(row(&db, &c_vscode()).display_title(), "Index only name");
    assert_eq!(row(&db, &c_exec()).display_title(), "summarize the changelog");
    assert_eq!(row(&db, &c_exec()).user_msg_count, 1, "the history database has its prompt; history.jsonl has none (exec types nothing there)");
    assert_eq!(row(&db, &c_sub()).display_title(), "Sagan");
    let gone = row(&db, &h_gone());
    assert_eq!(gone.display_title(), "a prompt of a deleted thread");
    assert_eq!((gone.user_msg_count, gone.last_prompt.as_deref()), (2, Some("its second prompt")));
}

/// The row's time is the client's activity (`recency_at`), not the state database's
/// `updated_at`, which archiving moves; it starts when the thread was created.
#[test]
fn a_row_is_dated_by_the_client_s_activity_not_by_archiving() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let arch = row(&db, &c_arch());
    assert_eq!(arch.started_at, Some(ms("2026-09-18T08:00:00Z")));
    assert_eq!(arch.updated_at, ms("2026-09-18T08:20:00Z"));
    assert_eq!(arch.codex.as_ref().unwrap().state_updated_at, Some(ms("2026-09-21T12:00:00Z")));
    let gone = row(&db, &h_gone());
    assert_eq!((gone.started_at, gone.updated_at), (Some(ms("2026-09-05T08:00:00Z")), ms("2026-09-05T08:10:00Z")));
}

/// Metadata the detail panel shows: version, branch, model and the rest the state database has.
#[test]
fn a_row_carries_the_thread_s_metadata() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let cli = row(&db, &c_cli());
    assert_eq!((cli.cwd.as_deref(), cli.git_branch.as_deref(), cli.cc_version.as_deref()), (Some(ALPHA_PATH), Some("main"), Some("0.171.0")));
    assert_eq!(cli.models.iter().collect::<Vec<_>>(), ["gpt-5.5"]);
    let t = cli.codex.as_ref().unwrap();
    assert_eq!((t.reasoning_effort.as_deref(), t.model_provider.as_deref(), t.tokens_used), (Some("high"), Some("openai"), Some(12345)));
    assert_eq!((t.git_sha.as_deref(), t.facts_from), (Some("abc123"), CodexSource::State));
    assert_eq!(cli.subagent_count, 2, "C_SUB and C_SUBFORK");
    let sub = row(&db, &c_sub());
    let t = sub.codex.as_ref().unwrap();
    assert_eq!((t.parent_id.as_deref(), t.agent_nickname.as_deref(), t.agent_path.as_deref()), (Some(&*c_cli()), Some("Sagan"), Some("/root/data")));
    // a subagent and a fork at once
    let both = row(&db, &c_subfork()).codex.unwrap();
    assert_eq!((both.parent_id, both.forked_from), (Some(c_cli()), Some(c_fork())));
    assert_eq!(row(&db, &c_fork()).codex.unwrap().forked_from, Some(c_cli()));
}

// ---- S2: where each thread's content is ----------------------------------------------------------

/// Plain, compressed, archived (plain and compressed), found by its uuid when the recorded path is
/// stale, decompressed since its path was recorded, nowhere at all; in the history database or
/// not; only prompts left.
#[test]
fn each_thread_says_what_its_content_is_kept_in() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let root = b.root();
    let h = |native: &str| holdings(&row(&db, native));
    let plain = CodexHoldings { rollout: Some(RolloutForm::Plain), history_db: true, ..Default::default() };
    assert_eq!(h(&c_cli()), CodexHoldings { input_history: true, ..plain });
    assert_eq!(h(&c_exec()), plain);
    assert_eq!(h(&c_vscode()), CodexHoldings { rollout: Some(RolloutForm::Compressed), input_history: true, ..plain });
    assert_eq!(h(&c_arch()), CodexHoldings { archived: true, ..plain });
    assert_eq!(h(&c_archz()), CodexHoldings { rollout: Some(RolloutForm::Compressed), archived: true, ..plain });
    assert_eq!(h(&c_stale()), plain);
    assert_eq!(h(&c_unzipped()), plain);
    assert_eq!(h(&c_odd()), CodexHoldings { history_db: false, ..plain });
    assert_eq!(h(&c_nofile()), CodexHoldings { rollout: None, ..plain });
    let gone = h(&h_gone());
    assert_eq!(gone, CodexHoldings { input_history: true, ..Default::default() });
    assert!(!gone.metadata_only() && CodexHoldings::default().metadata_only());

    // the files found, and the one the Finder action shows
    let file = |native: &str| row(&db, native).locator().original_file().map(Path::to_path_buf);
    let stale = file(&c_stale()).unwrap();
    assert!(stale.starts_with(root.join("sessions")) && stale.to_string_lossy().ends_with(&format!("{}.jsonl", c_stale())), "{stale:?}");
    assert!(file(&c_archz()).unwrap().starts_with(root.join("archived_sessions")));
    assert!(file(&c_vscode()).unwrap().to_string_lossy().ends_with(".jsonl.zst"));
    assert!(file(&c_unzipped()).unwrap().to_string_lossy().ends_with(&format!("{}.jsonl", c_unzipped())));
    assert_eq!((file(&c_nofile()), file(&h_gone())), (None, None));
    let cli = row(&db, &c_cli());
    assert_eq!(cli.file_path.as_deref(), cli.locator().original_file());
    assert!(cli.locator().can_reveal() && !row(&db, &c_nofile()).locator().can_reveal());

    // Codex history supports export even without a rollout. A rollout is never a Claude record.
    for s in rows_of(&db, Provider::Codex) {
        let locator = s.locator();
        assert_eq!(locator.record_file(), None, "{}", s.id);
        assert_eq!(locator.can_export(), h(s.id.native()).history_db, "{}", s.id);
    }
}

/// Looking a rollout up again before use: Codex compresses, decompresses and archives it.
#[test]
fn a_rollout_is_looked_up_again_in_either_form() {
    let b = Both::new();
    let recorded = b.rollout(&c_cli());
    let found = b.codex.locate_rollout(&c_cli(), Some(&recorded)).unwrap();
    assert_eq!(found, (recorded.clone(), RolloutForm::Plain));
    let zst = PathBuf::from(format!("{}.zst", recorded.display()));
    std::fs::rename(&recorded, &zst).unwrap();
    assert_eq!(b.codex.locate_rollout(&c_cli(), Some(&recorded)).unwrap(), (zst.clone(), RolloutForm::Compressed));
    let archived = b.root().join("archived_sessions").join(zst.file_name().unwrap());
    std::fs::rename(&zst, &archived).unwrap();
    assert_eq!(b.codex.locate_rollout(&c_cli(), Some(&recorded)).unwrap(), (archived, RolloutForm::Compressed), "by its uuid");
    assert_eq!(b.codex.locate_rollout(&c_nofile(), Some(&b.rollout(&c_nofile()))), None);
}

/// A thread compressed, then archived, since the last scan is still one row with the same key:
/// only its location changes, and only its row is written again.
#[test]
fn a_thread_compressed_or_archived_since_the_last_scan_stays_one_row() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let before = rows_of(&db, Provider::Codex).len();

    let plain = b.rollout(&c_exec());
    let zst = PathBuf::from(format!("{}.zst", plain.display()));
    std::fs::write(&zst, zstd_bytes(&std::fs::read(&plain).unwrap())).unwrap();
    std::fs::remove_file(&plain).unwrap();
    let (report, written) = b.scan_events(&mut db);
    assert_eq!(report.codex.unwrap().written, 1);
    assert_eq!(natives(&written), [c_exec()]);
    let exec = row(&db, &c_exec());
    assert_eq!((holdings(&exec).rollout, exec.file_path.as_deref()), (Some(RolloutForm::Compressed), Some(zst.as_path())));

    // archive it the way Codex does: the file moves, the state row says so
    let archived = b.root().join("archived_sessions").join(zst.file_name().unwrap());
    std::fs::rename(&zst, &archived).unwrap();
    b.state()
        .execute(
            "UPDATE threads SET archived = 1, archived_at = 1790000000, rollout_path = ?1, updated_at_ms = 1790000000000 WHERE id = ?2",
            [archived.to_str().unwrap(), &c_exec()],
        )
        .unwrap();
    let (_, written) = b.scan_events(&mut db);
    assert_eq!(natives(&written), [c_exec()]);
    let exec = row(&db, &c_exec());
    assert!(holdings(&exec).archived);
    assert_eq!(exec.locator().resumable(), Resumable::Yes, "Codex offers to unarchive it");
    assert_eq!(rows_of(&db, Provider::Codex).len(), before);
}

// ---- S3: resume -----------------------------------------------------------------------------------

/// `codex resume -C <cwd> <id>`, the directory quoted; the Codex home is named when it is not
/// the default one, and the database directory when it came from `CODEX_SQLITE_HOME`.
#[test]
fn the_resume_command_opens_the_thread_in_its_quoted_directory() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let quote = row(&db, &c_quote());
    assert_eq!((quote.cwd.as_deref(), quote.project_key.as_str()), (Some(QUOTED), QUOTED));
    let default = CodexDir::new(Path::new("/Users/me/.codex")).with_home(Path::new("/Users/me"));
    assert_eq!(
        codex_resume_command(&quote, true, &default).unwrap(),
        format!(r"codex resume -C '/Users/me/My Code/O'\''Brien' {}", c_quote())
    );
    let custom = CodexDir::new(Path::new("/tmp/My Codex")).with_home(Path::new("/Users/me"));
    assert_eq!(
        codex_resume_command(&quote, true, &custom).unwrap(),
        format!(r"CODEX_HOME='/tmp/My Codex' codex resume -C '/Users/me/My Code/O'\''Brien' {}", c_quote())
    );
    let env_db = CodexDir::new(Path::new("/Users/me/.codex")).with_home(Path::new("/Users/me")).with_sqlite_home_env(Some(PathBuf::from("/var/db x")));
    assert_eq!(
        codex_resume_command(&quote, true, &env_db).unwrap(),
        format!(r"CODEX_SQLITE_HOME='/var/db x' codex resume -C '/Users/me/My Code/O'\''Brien' {}", c_quote())
    );
    // archived and compressed threads resume too (Codex unarchives or decompresses them)
    for native in [c_arch(), c_archz(), c_vscode(), c_fork(), c_subfork(), c_stale()] {
        let s = row(&db, &native);
        assert!(codex_resume_command(&s, true, &default).is_ok(), "{native}");
        assert_eq!(s.locator().resumable(), Resumable::Yes, "{native}");
    }
    // Claude's command is unchanged
    assert_eq!(agent_session_core::session::resume_command(&SessionId::claude(S1), ALPHA_PATH, true).unwrap(), format!("cd '{ALPHA_PATH}' && claude --resume {S1}"));
}

/// The rows that cannot be resumed say why; the others still can.
#[test]
fn a_row_that_cannot_be_resumed_says_why() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let dir = CodexDir::new(Path::new("/Users/me/.codex")).with_home(Path::new("/Users/me"));
    let why = |native: &str, exists: bool| codex_resume_command(&row(&db, native), exists, &dir).unwrap_err();
    assert_eq!(why(&c_nofile(), true), ResumeBlocker::NoRecord);
    assert_eq!(why(&c_orphan(), true), ResumeBlocker::ForkAncestorMissing { ancestor: gone() });
    assert_eq!(why(&h_gone(), true), ResumeBlocker::Deleted);
    assert_eq!(why(&c_nocwd(), true), ResumeBlocker::NoDirectory);
    assert_eq!(why(&c_cli(), false), ResumeBlocker::DirectoryGone);
    for native in [c_nofile(), c_orphan(), h_gone()] {
        assert_eq!(row(&db, &native).locator().resumable(), Resumable::No, "{native}");
    }
    assert!(why(&c_orphan(), true).reason().contains(&gone()));
    assert!(codex_resume_command(&row(&db, &c_cli()), true, &dir).is_ok());
}

/// A fork can be resumed only while every thread up its chain still has its rollout.
#[test]
fn a_fork_cannot_be_resumed_once_an_ancestor_loses_its_record() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    std::fs::remove_file(b.rollout(&c_cli())).unwrap();
    b.scan(&mut db);
    let blocker = |native: &str| row(&db, native).codex.unwrap().resume_blocker;
    assert_eq!(blocker(&c_cli()), Some(ResumeBlocker::NoRecord));
    assert_eq!(blocker(&c_fork()), Some(ResumeBlocker::ForkAncestorMissing { ancestor: c_cli() }));
    assert_eq!(blocker(&c_subfork()), Some(ResumeBlocker::ForkAncestorMissing { ancestor: c_cli() }), "two levels up");
    assert_eq!(blocker(&c_sub()), None, "a subagent does not need its parent's record");
}

// ---- S4: scans ------------------------------------------------------------------------------------

/// A scan with nothing new writes nothing, and hands out no row.
#[test]
fn a_scan_without_changes_writes_no_codex_row() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let before = rows_of(&db, Provider::Codex);
    let (report, written) = b.scan_events(&mut db);
    assert_eq!(report.codex.unwrap().written, 0);
    assert!(written.iter().all(|s| s.id.provider() == Provider::Claude), "{:?}", natives(&written));
    assert_eq!(rows_of(&db, Provider::Codex), before);
}

/// Only the thread whose state changed is written again (a rename here).
#[test]
fn only_the_changed_thread_is_written_again() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    b.state().execute("UPDATE threads SET name = 'Renamed' WHERE id = ?1", [c_probe()]).unwrap();
    let (report, written) = b.scan_events(&mut db);
    assert_eq!(report.codex.unwrap().written, 1);
    assert_eq!(natives(&written.into_iter().filter(|s| s.id.provider() == Provider::Codex).collect::<Vec<_>>()), [c_probe()]);
    assert_eq!(row(&db, &c_probe()).display_title(), "Renamed");
}

/// What Codex has written only to the write-ahead log (not checkpointed into the database file)
/// is seen by the next scan.
#[test]
fn a_thread_still_in_the_write_ahead_log_is_seen_by_the_next_scan() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let writer = b.state();
    writer.execute_batch("PRAGMA wal_autocheckpoint = 0;").unwrap();
    writer
        .execute(
            "INSERT INTO threads (id, rollout_path, created_at, updated_at, source, model_provider, cwd, title, sandbox_policy,
                approval_mode, first_user_message, created_at_ms, recency_at_ms, originator, thread_source)
             VALUES (?1, '/nowhere/x.jsonl', 1790000000, 1790000000, 'cli', 'openai', ?2, 'new in the wal', '', '', 'new in the wal',
                1790000000000, 1790000000000, 'codex-tui', 'user')",
            [cid(40).as_str(), BETA_PATH],
        )
        .unwrap();
    let wal = std::fs::metadata(b.root().join("state_5.sqlite-wal")).unwrap().len();
    assert!(wal > 0, "the row is in the log only");
    b.scan(&mut db);
    let new = row(&db, &cid(40));
    assert_eq!((new.display_title(), new.project_key.as_str()), ("new in the wal", BETA_PATH));
    drop(writer);
}

/// A state database another process holds locked: the scan keeps every Codex row as it was and
/// says so; the next one catches up. (Codex's `migrate-nfs-db` leaves its databases in rollback
/// journal mode, where a writer blocks readers; that mode is read as well.)
#[test]
fn a_locked_state_database_keeps_the_rows_until_the_next_scan() {
    let b = Both::new();
    let locker = b.state();
    let mode: String = locker.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "delete");
    let mut db = b.open();
    b.scan(&mut db);
    let before = rows_of(&db, Provider::Codex);

    locker.execute_batch("BEGIN EXCLUSIVE; DELETE FROM threads WHERE id = '019a0005-c0de-7000-8000-000000000005';").unwrap();
    let report = b.scan(&mut db);
    assert_eq!(report.codex.unwrap().state, CodexState::Locked);
    assert_eq!(rows_of(&db, Provider::Codex), before);
    assert!(!rows_of(&db, Provider::Claude).is_empty(), "Claude's part of the scan went through");

    locker.execute_batch("COMMIT;").unwrap();
    let report = b.scan(&mut db);
    assert_eq!(report.codex.unwrap().state, CodexState::Read);
    assert!(db.session(&SessionId::codex(c_exec())).unwrap().is_none(), "gone from Codex and from history.jsonl");
}

/// A state database in a directory nobody may write, with no write-ahead log beside it, is read
/// as an immutable file, leaving no file behind.
#[cfg(unix)]
#[test]
fn a_state_database_in_a_read_only_directory_is_read_without_leaving_files() {
    use std::os::unix::fs::PermissionsExt;
    let b = Both::new();
    let root = b.root();
    let set_mode = |mode: u32| std::fs::set_permissions(&root, std::fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o555);
    let mut db = b.open();
    let report = b.indexer().scan(&mut db, &mut |_| {});
    let created: Vec<_> = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with("-wal") || n.ends_with("-shm")).collect();
    set_mode(0o755);
    let report = report.unwrap();
    assert_eq!(report.codex.unwrap().state, CodexState::Read);
    assert_eq!(rows_of(&db, Provider::Codex).len(), STATE_THREADS + 1);
    assert!(created.is_empty(), "{created:?}");
    assert!(row(&db, &c_cli()).codex.unwrap().in_history_db, "the history database too");
}

/// A state database that cannot be read: the scan lists what the rollouts' first lines tell, and
/// leaves the rows an earlier scan wrote as they were.
#[test]
fn an_unreadable_state_database_falls_back_to_the_rollouts() {
    let b = Both::new();
    std::fs::write(b.root().join("state_5.sqlite"), b"not a database at all, just bytes").unwrap();
    let mut db = b.open();
    let report = b.scan(&mut db);
    assert!(matches!(report.codex.as_ref().unwrap().state, CodexState::Degraded(_)), "{:?}", report.codex);
    let rows = rows_of(&db, Provider::Codex);
    // 17 rollouts (C_NOFILE has none) and the one thread only history.jsonl has
    assert_eq!(rows.len(), 17 + 1, "{:?}", natives(&rows));
    let cli = row(&db, &c_cli());
    assert_eq!((cli.project_key.as_str(), cli.display_title(), cli.started_at), (ALPHA_PATH, "Fix the parser", Some(ms("2026-09-20T10:00:00Z"))));
    assert_eq!(cli.codex.as_ref().unwrap().facts_from, CodexSource::Rollout);
    assert_eq!(kind(&db, &c_sub()), "subagent");
    assert_eq!(kind(&db, &c_exec()), "exec");
    assert_eq!(kind(&db, &c_app()), "app-server");
    assert!(holdings(&row(&db, &c_archz())).archived, "found in archived_sessions");
    assert_eq!(row(&db, &c_fork()).codex.unwrap().forked_from, Some(c_cli()));
}

/// The same, on an index that has the rows already: they stay as the state database told them.
#[test]
fn a_degraded_scan_keeps_the_rows_it_has() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let before = rows_of(&db, Provider::Codex);
    std::fs::write(b.root().join("state_5.sqlite"), b"garbage").unwrap();
    let report = b.scan(&mut db);
    assert!(matches!(report.codex.unwrap().state, CodexState::Degraded(_)));
    assert_eq!(rows_of(&db, Provider::Codex), before);
}

/// An older state database without most columns still lists its threads, with what it has; the
/// raw fields of a column it lacks come from the rollout's first line.
#[test]
fn a_state_database_missing_columns_still_lists_its_threads() {
    let sb = sandbox();
    let codex = codex_copy("codex_minimal", &sb.tmp.path().join("codex"));
    let mut db = Db::open_in_memory().unwrap();
    let report = Indexer::new(sb.claude.clone(), None).with_codex(codex).scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(report.codex.unwrap().state, CodexState::Read);
    let old = row(&db, &cid(31));
    assert_eq!((old.display_title(), old.project_key.as_str()), ("old schema thread", ALPHA_PATH));
    assert_eq!((old.started_at, old.updated_at), (Some(ms("2026-09-08T08:00:00Z")), ms("2026-09-08T09:00:00Z")));
    assert_eq!(SessionKind::of(&old), SessionKind::Cli, "no originator column: the rollout says codex-tui");
    assert_eq!(old.codex.as_ref().unwrap().originator.as_deref(), Some("codex-tui"));
    assert_eq!(kind(&db, &cid(32)), "exec");
    assert!(!holdings(&old).history_db);
    // the next scan finds nothing changed, though it reads no rollout again
    let rows = rows_of(&db, Provider::Codex);
    let report = Indexer::new(sb.claude.clone(), None).with_codex(CodexDir::new(sb.tmp.path().join("codex"))).scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!((report.codex.unwrap().written, rows_of(&db, Provider::Codex)), (0, rows));
}

/// Only one of the two clients installed: each works alone.
#[test]
fn each_source_works_without_the_other() {
    // Codex only
    let tmp = tempfile::tempdir().unwrap();
    let claude = agent_session_core::claude::paths::ClaudeDir::new(tmp.path().join("no-claude"));
    let codex = codex_copy("codex", &tmp.path().join("codex"));
    let mut db = Db::open_in_memory().unwrap();
    Indexer::new(claude, None).with_codex(codex).scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(rows_of(&db, Provider::Codex).len(), STATE_THREADS + 1);
    assert!(rows_of(&db, Provider::Claude).is_empty());

    // Claude only: no Codex directory
    let sb = sandbox();
    let mut db = Db::open_in_memory().unwrap();
    let report = Indexer::new(sb.claude.clone(), None).with_codex(CodexDir::new(sb.tmp.path().join("no-codex"))).scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(report.codex.unwrap().state, CodexState::NoRoot);
    assert!(rows_of(&db, Provider::Codex).is_empty());
    assert_eq!(rows_of(&db, Provider::Claude), claude_only(&sb));
}

/// Scanning reads the Codex directory and writes nothing to it (SQLite's own `-wal` / `-shm`
/// files aside, which a read-only connection may create).
#[test]
fn a_scan_never_writes_the_codex_directory() {
    let b = Both::new();
    let before = tree_snapshot(&b.root());
    let mut db = b.open();
    b.scan(&mut db);
    b.scan(&mut db);
    Indexer::rebuild(&b.indexer(), &mut db, &mut |_| {}).unwrap();
    assert_eq!(tree_snapshot(&b.root()), before);
}

/// The start-up list, a rescan and a rebuild give the same rows.
#[test]
fn a_rescan_and_a_rebuild_give_the_rows_of_the_first_scan() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let first = rows_of(&db, Provider::Codex);
    b.scan(&mut db);
    assert_eq!(rows_of(&db, Provider::Codex), first);
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(rows_of(&db, Provider::Codex), first);
    drop(db);
    assert_eq!(rows_of(&b.open(), Provider::Codex), first, "read back by another connection");
}

/// The index remembers the Codex directory it was built from, like Claude's.
#[test]
fn an_index_built_from_one_codex_directory_refuses_another() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let other = codex_copy("codex", &b.sb.tmp.path().join("other-codex"));
    let err = Indexer::new(b.sb.claude.clone(), None).with_codex(other).scan(&mut db, &mut |_| {}).unwrap_err();
    assert!(err.to_string().contains("RootsChanged"), "{err}");
    // a scan without Codex leaves the Codex rows alone
    let before = rows_of(&db, Provider::Codex);
    Indexer::new(b.sb.claude.clone(), None).scan(&mut db, &mut |_| {}).unwrap();
    assert_eq!(rows_of(&db, Provider::Codex), before);
}

// ---- S5: threads Codex deleted ------------------------------------------------------------------

/// Scan, then Codex deletes a thread (state row, history database rows, rollout, session_index
/// line; history.jsonl keeps its prompts), scan again, rebuild: the row is history only, in the
/// project and with the title it had. A thread ASM never saw is in the unknown project.
#[test]
fn a_thread_codex_deleted_keeps_its_project_and_title_as_a_history_row() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let seen = row(&db, &c_vscode());
    assert_eq!((seen.project_key.as_str(), seen.display_title()), (ALPHA_PATH, "Index only name"));
    assert!(agent_session_core::claude::paths::codex_ledger_path(&b.sb.db_path()).is_file(), "the Codex ledger beside the index");

    codex_delete(&b, &c_vscode());
    let check = |db: &Db, when: &str| {
        let s = row(db, &c_vscode());
        assert_eq!((s.project_key.as_str(), s.display_title()), (ALPHA_PATH, "Index only name"), "{when}");
        assert_eq!(s.locator().carrier, Carrier::History, "{when}");
        assert_eq!(SessionKind::of(&s), SessionKind::History, "{when}");
        assert_eq!((s.started_at, s.first_prompt.as_str()), (seen.started_at, "review the vscode flow"), "{when}");
        let t = s.codex.as_ref().unwrap();
        assert_eq!((t.facts_from, t.resume_blocker.clone(), t.rollout_form), (CodexSource::Ledger, Some(ResumeBlocker::Deleted), None), "{when}");
        assert_eq!((t.source.as_deref(), t.originator.as_deref()), (Some("vscode"), Some("codex-tui")), "{when}: the raw fields it had");
        assert_eq!(holdings(&s), CodexHoldings { input_history: true, ..Default::default() }, "{when}");
    };
    b.scan(&mut db);
    check(&db, "after the scan");
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    check(&db, "after a rebuild");
    drop(db);
    let mut fresh = Db::open(&b.sb.tmp.path().join("fresh-index.sqlite")).unwrap();
    // another index in the same directory shares the Codex ledger
    b.scan(&mut fresh);
    check(&fresh, "on another index beside it");

    let never = row(&fresh, &h_gone());
    assert_eq!((never.project_key.as_str(), never.project_path.as_deref()), (UNKNOWN_PROJECT, None));
    assert_eq!(never.codex.unwrap().facts_from, CodexSource::History);
}

/// Codex's `codex delete`, done by hand: everything but history.jsonl.
fn codex_delete(b: &Both, native: &str) {
    codex_delete_but_the_name(b, native);
    let index = b.root().join("session_index.jsonl");
    let kept: String = std::fs::read_to_string(&index).unwrap().lines().filter(|l| !l.contains(native)).map(|l| format!("{l}\n")).collect();
    std::fs::write(index, kept).unwrap();
}

/// `codex_delete` without the `session_index.jsonl` line.
fn codex_delete_but_the_name(b: &Both, native: &str) {
    let rollout = b.rollout(native);
    for path in [rollout.clone(), PathBuf::from(format!("{}.zst", rollout.display()))] {
        let _ = std::fs::remove_file(path);
    }
    b.state().execute("DELETE FROM threads WHERE id = ?1", [native]).unwrap();
    let history = rusqlite::Connection::open(b.root().join("thread_history_1.sqlite")).unwrap();
    for table in ["thread_turns", "thread_items", "thread_history_projection_state"] {
        history.execute(&format!("DELETE FROM {table} WHERE thread_id = ?1"), [native]).unwrap();
    }
}

/// A thread gone from the state database and from history.jsonl leaves no row.
#[test]
fn a_thread_gone_from_every_codex_file_leaves_no_row() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    codex_delete(&b, &c_exec());
    let report = b.scan(&mut db);
    assert_eq!(report.codex.unwrap().removed, 1);
    assert!(db.session(&SessionId::codex(c_exec())).unwrap().is_none());
}

// ---- what a scan keeps when Codex's files are odd, unreadable or change under it -----------------

/// Claude's rows are what a Claude-only scan of the same sandbox gives.
fn assert_claude_unchanged(db: &Db, sb: &Sandbox) {
    let strip = |rows: Vec<SessionSummary>| rows.into_iter().map(|mut s| { s.file_size = None; s }).collect::<Vec<_>>();
    assert_eq!(strip(rows_of(db, Provider::Claude)), strip(claude_only(sb)));
}

/// Sets a directory's mode, and puts the old one back when dropped (so a failing test still
/// leaves a directory its temp dir can remove).
#[cfg(unix)]
struct Mode(PathBuf, u32);

#[cfg(unix)]
impl Mode {
    fn set(path: &Path, mode: u32) -> Mode {
        use std::os::unix::fs::PermissionsExt;
        let old = std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        Mode(path.to_path_buf(), old)
    }
}

#[cfg(unix)]
impl Drop for Mode {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(self.1));
    }
}

/// A file under `sessions/` named like a rollout, with other characters before the id, is no
/// thread; the scan goes on, and Claude's rows and Codex's are all there.
#[test]
fn an_odd_rollout_file_name_is_skipped_and_the_scan_goes_on() {
    let b = Both::new();
    let odd = format!("rollout-x\u{e9}{}.jsonl", "x".repeat(35));
    std::fs::write(b.root().join("sessions").join(odd), b"").unwrap();
    let mut db = b.open();
    let report = b.scan(&mut db);
    assert_eq!(report.codex.unwrap().state, CodexState::Read);
    assert_eq!(rows_of(&db, Provider::Codex).len(), STATE_THREADS + 1);
    assert_claude_unchanged(&db, &b.sb);
}

/// A time no date can have (seconds that overflow as milliseconds) is not known: the history line
/// still counts for its thread, with no time; the state row falls back to its other time; the
/// scan goes on.
#[test]
fn a_time_out_of_range_is_not_known_and_the_scan_goes_on() {
    use std::io::Write;
    let b = Both::new();
    let mut history = std::fs::OpenOptions::new().append(true).open(b.root().join("history.jsonl")).unwrap();
    write!(history, "\n{{\"session_id\":\"{}\",\"ts\":{},\"text\":\"a time no clock has\"}}\n", cid(50), i64::MAX).unwrap();
    b.state().execute("UPDATE threads SET recency_at_ms = 0, recency_at = ?1 WHERE id = ?2", rusqlite::params![i64::MAX, c_probe()]).unwrap();
    let mut db = b.open();
    let report = b.scan(&mut db);
    assert_eq!(report.codex.unwrap().state, CodexState::Read);
    assert_eq!(rows_of(&db, Provider::Codex).len(), STATE_THREADS + 2, "the line with no time is a thread's prompt");
    let timeless = row(&db, &cid(50));
    assert_eq!((timeless.first_prompt.as_str(), timeless.started_at, timeless.updated_at), ("a time no clock has", None, 0));
    let probe = row(&db, &c_probe());
    assert_eq!(Some(probe.updated_at), probe.codex.as_ref().unwrap().state_updated_at, "the state database's other time");
    assert_claude_unchanged(&db, &b.sb);
}

/// A rollout whose first line was not there yet (Codex had only created the file) is read again
/// once it is: the next scan knows what the thread was forked from, as a rebuild does.
#[test]
fn a_rollout_first_line_read_too_early_is_read_again() {
    let b = Both::new();
    let rollout = b.rollout(&c_orphan());
    let bytes = std::fs::read(&rollout).unwrap();
    std::fs::write(&rollout, b"").unwrap();
    let mut db = b.open();
    b.scan(&mut db);
    assert_eq!(row(&db, &c_orphan()).codex.unwrap().forked_from, None, "nothing to tell yet");
    std::fs::write(&rollout, &bytes).unwrap();
    b.scan(&mut db);
    assert_eq!(row(&db, &c_orphan()).codex.unwrap().resume_blocker, Some(ResumeBlocker::ForkAncestorMissing { ancestor: gone() }));
    let scanned = rows_of(&db, Provider::Codex);
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(rows_of(&db, Provider::Codex), scanned);
}

/// C23: a first line that says it is the `session_meta` but holds no payload object (none, null,
/// a number, a string, an array) is not a first line read: the scan keeps nothing of it, and once
/// the rollout is whole again at the same path the next scan reads it, as a rebuild does: the
/// fork's missing ancestor blocks its resume.
#[test]
fn a_first_line_without_a_payload_object_is_read_again() {
    for payload in [None, Some("null"), Some("5"), Some(r#""x""#), Some("[1]")] {
        let b = Both::new();
        let rollout = b.rollout(&c_orphan());
        let bytes = std::fs::read(&rollout).unwrap();
        let line = match payload {
            None => r#"{"type":"session_meta"}"#.to_string(),
            Some(p) => format!(r#"{{"type":"session_meta","payload":{p}}}"#),
        };
        std::fs::write(&rollout, format!("{line}\n")).unwrap();
        let mut db = b.open();
        b.scan(&mut db);
        assert_eq!(row(&db, &c_orphan()).codex.unwrap().forked_from, None, "{payload:?}: nothing to tell");
        std::fs::write(&rollout, &bytes).unwrap();
        b.scan(&mut db);
        let missing = Some(ResumeBlocker::ForkAncestorMissing { ancestor: gone() });
        assert_eq!(row(&db, &c_orphan()).codex.unwrap().resume_blocker, missing, "{payload:?}: read again");
        let scanned = rows_of(&db, Provider::Codex);
        b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
        assert_eq!(rows_of(&db, Provider::Codex), scanned, "{payload:?}");
    }
}

/// C24: a key written twice in the first line counts with its last value, as a JSON reader of
/// the whole line takes it, and spoils no other field: a payload with two `cwd`s (and two
/// `type`s, two `forked_from_id`s) still says what the thread was forked from, the last one.
#[test]
fn a_repeated_key_in_the_first_line_keeps_its_last_value_and_the_other_fields() {
    let b = Both::new();
    let rollout = b.rollout(&c_orphan());
    let line = format!(
        r#"{{"type":"turn_context","type":"session_meta","payload":{{"id":"{id}","cwd":"/before","cwd":"/after","forked_from_id":"{first}","forked_from_id":"{gone}","source":"cli"}}}}"#,
        id = c_orphan(),
        // a thread that is there: taken, the fork would resume
        first = c_cli(),
        gone = gone()
    );
    let whole: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(whole["payload"]["forked_from_id"].as_str(), Some(gone().as_str()), "the last one, read whole");
    std::fs::write(&rollout, format!("{line}\n")).unwrap();
    let mut db = b.open();
    b.scan(&mut db);
    let thread = row(&db, &c_orphan()).codex.unwrap();
    assert_eq!((thread.forked_from, thread.resume_blocker), (Some(gone()), Some(ResumeBlocker::ForkAncestorMissing { ancestor: gone() })));
}

/// A relation table without the columns this build reads loses only the relations it held: every
/// thread of the state database is still a row, as with the table intact.
#[test]
fn a_relation_table_missing_a_column_loses_only_the_relations() {
    let b = Both::new();
    let mut intact = b.open();
    b.scan(&mut intact);
    b.state().execute_batch("ALTER TABLE thread_spawn_edges RENAME COLUMN child_thread_id TO child_id;").unwrap();
    let mut db = Db::open(&b.sb.tmp.path().join("other-index.sqlite")).unwrap();
    let report = b.scan(&mut db);
    assert_eq!(report.codex.unwrap().state, CodexState::Read);
    let unrelated = |rows: Vec<SessionSummary>| {
        rows.into_iter()
            .map(|mut s| {
                s.subagent_count = 0;
                s.codex.as_mut().unwrap().parent_id = None;
                s
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(unrelated(rows_of(&db, Provider::Codex)), unrelated(rows_of(&intact, Provider::Codex)));
    assert!(db.session(&SessionId::codex(c_nofile())).unwrap().is_some(), "a thread only the state database has");
    assert_eq!(row(&db, &c_sub()).codex.unwrap().parent_id, Some(c_cli()), "its structured source still names its parent");
}

/// `history.jsonl` gone for a while from a home whose prompts the index has removes no row and
/// changes none, through a rescan and a rebuild; once it is back the rows are as they were. A
/// first scan of a home without one lists the state database's threads as usual.
#[test]
fn a_history_file_gone_for_a_while_removes_and_changes_no_row() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let before = rows_of(&db, Provider::Codex);
    let history = b.root().join("history.jsonl");
    let away = b.root().join("history-away");
    std::fs::rename(&history, &away).unwrap();
    let report = b.scan(&mut db).codex.unwrap();
    assert_eq!((report.state, report.removed), (CodexState::Read, 0));
    assert_eq!(rows_of(&db, Provider::Codex), before, "the row only history.jsonl had, and every prompt count");
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(rows_of(&db, Provider::Codex), before, "after a rebuild too");
    std::fs::rename(&away, &history).unwrap();
    b.scan(&mut db);
    assert_eq!(rows_of(&db, Provider::Codex), before);

    let first = Both::new();
    std::fs::remove_file(first.root().join("history.jsonl")).unwrap();
    let mut db = first.open();
    assert_eq!(first.scan(&mut db).codex.unwrap().state, CodexState::Read);
    assert_eq!(rows_of(&db, Provider::Codex).len(), STATE_THREADS, "every thread of the state database");
}

/// A `session_index.jsonl` that cannot be read (a directory in its place) takes no name away: the
/// row keeps the name it gave, and so does the Codex ledger, so a thread Codex deletes meanwhile
/// is a history row with that name after a rebuild, and in another index beside it.
#[test]
fn a_names_file_that_cannot_be_read_takes_no_name_away() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    assert_eq!(row(&db, &c_vscode()).title.as_deref(), Some("Index only name"));
    let names = b.root().join("session_index.jsonl");
    std::fs::rename(&names, b.root().join("names-away")).unwrap();
    std::fs::create_dir(&names).unwrap();
    b.scan(&mut db);
    assert_eq!(row(&db, &c_vscode()).title.as_deref(), Some("Index only name"));
    codex_delete_but_the_name(&b, &c_vscode());
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    let s = row(&db, &c_vscode());
    assert_eq!((s.origin, s.title.as_deref()), (Origin::History, Some("Index only name")));
    let mut beside = Db::open(&b.sb.tmp.path().join("other-index.sqlite")).unwrap();
    b.scan(&mut beside);
    assert_eq!(row(&beside, &c_vscode()).title.as_deref(), Some("Index only name"), "from the Codex ledger");
}

/// A Codex home that cannot be reached (a directory above it nobody may enter) leaves Codex out
/// of the scan and Claude's part as it is: on a first scan, a rescan, a rebuild. Once it can be
/// reached it is read; a different home is still refused.
#[cfg(unix)]
#[test]
fn a_codex_home_that_cannot_be_reached_leaves_claude_s_scan_alone() {
    let b = Both::new();
    let parent = b.sb.tmp.path().join("closed");
    std::fs::create_dir(&parent).unwrap();
    let indexer = Indexer::new(b.sb.claude.clone(), None).with_codex(codex_copy("codex", &parent.join("codex")));
    let scan = |db: &mut Db, when: &str| indexer.scan(db, &mut |_| {}).unwrap_or_else(|e| panic!("{when}: {e:#}"));
    let mut db = b.open();
    {
        let _closed = Mode::set(&parent, 0o000);
        for when in ["a first scan", "a rescan"] {
            let state = scan(&mut db, when).codex.unwrap().state;
            assert!(matches!(&state, CodexState::Unreachable(why) if why.contains("Permission denied")), "{when}: {state:?}");
            assert_claude_unchanged(&db, &b.sb);
            assert!(rows_of(&db, Provider::Codex).is_empty(), "{when}");
        }
    }
    scan(&mut db, "once it can be reached");
    let rows = rows_of(&db, Provider::Codex);
    assert_eq!(rows.len(), STATE_THREADS + 1);
    {
        let _closed = Mode::set(&parent, 0o000);
        scan(&mut db, "a rescan with the rows");
        assert_eq!(rows_of(&db, Provider::Codex), rows, "a rescan keeps them");
        indexer.rebuild(&mut db, &mut |_| {}).unwrap();
        assert_eq!(rows_of(&db, Provider::Codex), rows, "and so does a rebuild");
        assert_claude_unchanged(&db, &b.sb);
    }
    scan(&mut db, "reached again");
    assert_eq!(rows_of(&db, Provider::Codex), rows);
    let err = Indexer::new(b.sb.claude.clone(), None).with_codex(b.codex.clone()).scan(&mut db, &mut |_| {}).unwrap_err();
    assert!(err.to_string().contains("RootsChanged"), "{err}");
}

/// A rebuild while Codex holds its state database locked keeps every Codex row, the ones only
/// history.jsonl has too, as a scan does; the next rebuild once it is free reads it again.
#[test]
fn a_rebuild_while_the_state_database_is_locked_keeps_the_codex_rows() {
    let b = Both::new();
    let locker = b.state();
    let mode: String = locker.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "delete");
    let mut db = b.open();
    b.scan(&mut db);
    let before = rows_of(&db, Provider::Codex);
    locker.execute_batch(&format!("BEGIN EXCLUSIVE; UPDATE threads SET name = 'renamed meanwhile' WHERE id = '{}';", c_probe())).unwrap();
    let report = b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(report.codex.unwrap().state, CodexState::Locked);
    assert_eq!(rows_of(&db, Provider::Codex), before);
    assert_claude_unchanged(&db, &b.sb);
    locker.execute_batch("COMMIT;").unwrap();
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(row(&db, &c_probe()).display_title(), "renamed meanwhile");
    let mut fresh = Db::open_in_memory().unwrap();
    b.scan(&mut fresh);
    assert_eq!(rows_of(&db, Provider::Codex), rows_of(&fresh, Provider::Codex));
}

/// A rebuild from another Codex home (how an index changes homes) keeps none of the old home's
/// rows, even while the new one's state database is locked; the new home is on record at once,
/// and its rows come with the next scan.
#[test]
fn a_rebuild_from_another_codex_home_keeps_none_of_the_old_home_s_rows() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let other = codex_copy("codex", &b.sb.tmp.path().join("other-codex"));
    let locker = rusqlite::Connection::open(other.root().join("state_5.sqlite")).unwrap();
    let _: String = locker.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).unwrap();
    locker.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    let indexer = Indexer::new(b.sb.claude.clone(), None).with_codex(other.clone());
    let report = indexer.rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(report.codex.unwrap().state, CodexState::Locked);
    assert!(rows_of(&db, Provider::Codex).is_empty(), "the old home's rows are not the new one's");
    let err = b.indexer().scan(&mut db, &mut |_| {}).unwrap_err();
    assert!(err.to_string().contains("RootsChanged"), "the new home is on record: {err}");
    locker.execute_batch("COMMIT;").unwrap();
    indexer.scan(&mut db, &mut |_| {}).unwrap();
    let rows = rows_of(&db, Provider::Codex);
    assert_eq!(rows.len(), STATE_THREADS + 1);
    assert!(rows.iter().filter_map(|s| s.file_path.as_deref()).all(|p| p.starts_with(other.root())), "every rollout in the new home");
}

/// When the state database cannot be read, a row from a rollout is dated by what the thread did:
/// its last prompt, else when it was created; never by the file's time, which compressing or
/// copying a rollout moves. A rollout that tells neither has no known time.
#[test]
fn a_row_from_a_rollout_is_dated_by_the_thread_not_by_the_file() {
    let b = Both::new();
    std::fs::File::options().write(true).open(b.rollout(&c_cli())).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
    std::fs::File::options().write(true).open(b.rollout(&c_exec())).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
    let blank = b.root().join("sessions/2026/09/30").join(format!("rollout-2026-09-30T00-00-00-{}.jsonl", cid(60)));
    std::fs::create_dir_all(blank.parent().unwrap()).unwrap();
    std::fs::write(&blank, b"").unwrap();
    std::fs::write(b.root().join("state_5.sqlite"), b"not a database at all, just bytes").unwrap();
    let mut db = b.open();
    assert!(matches!(b.scan(&mut db).codex.unwrap().state, CodexState::Degraded(_)));
    let cli = row(&db, &c_cli());
    assert_eq!((cli.started_at, cli.updated_at), (Some(ms("2026-09-20T10:00:00Z")), 1_789_900_200_000), "its last prompt");
    let exec = row(&db, &c_exec());
    assert_eq!(Some(exec.updated_at), exec.started_at, "no prompt: when it was created");
    let blank = row(&db, &cid(60));
    assert_eq!((blank.started_at, blank.updated_at), (None, 0), "no time known");
}

/// A read-only directory with the write-ahead log and its index file beside the database (Codex
/// wrote, the log is not checkpointed yet): an ordinary read-only connection reads it through
/// them, what only the log has included. The log without its index file cannot be read that way,
/// nor as an immutable file (which would miss the log): the database is reported unreadable.
#[cfg(unix)]
#[test]
fn a_read_only_directory_with_the_log_beside_the_database_is_read_through_it() {
    let b = Both::new();
    let writer = b.state();
    writer.execute_batch("PRAGMA wal_autocheckpoint = 0;").unwrap();
    writer.execute("UPDATE threads SET name = 'renamed in the log' WHERE id = ?1", [c_probe()]).unwrap();
    let wal = b.root().join("state_5.sqlite-wal");
    assert!(wal.metadata().unwrap().len() > 0 && b.root().join("state_5.sqlite-shm").is_file());
    let mut db = b.open();
    let report = {
        let _read_only = Mode::set(&b.root(), 0o555);
        b.scan(&mut db)
    };
    assert_eq!(report.codex.unwrap().state, CodexState::Read);
    assert_eq!(row(&db, &c_probe()).display_title(), "renamed in the log");

    let other = Both::new();
    std::fs::copy(b.root().join("state_5.sqlite"), other.root().join("state_5.sqlite")).unwrap();
    std::fs::copy(&wal, other.root().join("state_5.sqlite-wal")).unwrap();
    let mut db = other.open();
    let report = {
        let _read_only = Mode::set(&other.root(), 0o555);
        other.scan(&mut db)
    };
    assert!(matches!(report.codex.unwrap().state, CodexState::Degraded(_)));
    assert!(!other.root().join("state_5.sqlite-shm").exists());
    drop(writer);
}

/// A state database in rollback-journal mode that Codex left in the middle of a write (pages of
/// the unfinished transaction in the file, the journal that undoes them beside it), in a
/// directory that can be written: an ordinary read-only connection cannot roll it back, and it is
/// not read as an immutable file either, which ignores the journal and reads whatever pages the
/// file has. The scan reports it unreadable and keeps the rows it has.
#[test]
fn a_database_left_in_the_middle_of_a_write_is_not_read_as_immutable() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let before = rows_of(&db, Provider::Codex);
    leave_a_hot_journal(&b);
    let report = b.scan(&mut db);
    assert!(matches!(report.codex.as_ref().unwrap().state, CodexState::Degraded(_)), "{:?}", report.codex);
    assert_eq!(rows_of(&db, Provider::Codex), before);
}

/// The state database as Codex would leave it stopped in the middle of a write in rollback-journal
/// mode. Made on a copy, whose writer keeps its lock there, and copied over; the `-wal` / `-shm`
/// the first scan's connection left from the WAL-mode fixture go, as a database in this mode has
/// none.
fn leave_a_hot_journal(b: &Both) {
    let scratch = b.sb.tmp.path().join("mid-write");
    std::fs::create_dir_all(&scratch).unwrap();
    let copy = scratch.join("state_5.sqlite");
    std::fs::copy(b.root().join("state_5.sqlite"), &copy).unwrap();
    let writer = rusqlite::Connection::open(&copy).unwrap();
    let mode: String = writer.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "delete");
    writer.execute_batch("PRAGMA cache_size = 10; PRAGMA cache_spill = 1; BEGIN; UPDATE threads SET name = 'half written'; CREATE TABLE filler (x);").unwrap();
    for _ in 0..300 {
        writer.execute("INSERT INTO filler VALUES (randomblob(4000))", []).unwrap();
    }
    let size = |path: &Path| std::fs::metadata(path).unwrap().len();
    assert!(size(&copy) > size(&b.root().join("state_5.sqlite")), "the transaction spilled into the file");
    for leftover in ["state_5.sqlite-wal", "state_5.sqlite-shm"] {
        let _ = std::fs::remove_file(b.root().join(leftover));
    }
    std::fs::copy(&copy, b.root().join("state_5.sqlite")).unwrap();
    std::fs::copy(scratch.join("state_5.sqlite-journal"), b.root().join("state_5.sqlite-journal")).unwrap();
}

/// Runs a scan of the index at `index` that stops once it has read the state database (it waits
/// on `session_index.jsonl`, made a pipe), runs `meanwhile`, then lets it go on with the names
/// file as it is. Returns that scan's report.
#[cfg(unix)]
fn with_a_scan_paused(b: &Both, index: PathBuf, meanwhile: impl FnOnce()) -> ScanReport {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};
    let names = b.root().join("session_index.jsonl");
    let saved = b.root().join("names-saved");
    std::fs::rename(&names, &saved).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(&names).status().unwrap().success());
    let indexer = b.indexer();
    let paused = std::thread::spawn(move || {
        let mut db = Db::open(&index).unwrap();
        indexer.scan(&mut db, &mut |_| {}).unwrap()
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut pipe = loop {
        match std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&names) {
            Ok(pipe) => break pipe,
            Err(e) if e.raw_os_error() == Some(libc::ENXIO) && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("the scan never got to the names file: {e}"),
        }
    };
    std::fs::rename(&names, b.root().join("names-pipe")).unwrap();
    std::fs::rename(&saved, &names).unwrap();
    meanwhile();
    pipe.write_all(&std::fs::read(&names).unwrap()).unwrap();
    drop(pipe);
    paused.join().unwrap()
}

/// Codex's thread gets a new name, then a scan reads and writes it.
fn rename_and_scan(b: &Both, index: &Path) {
    b.state().execute("UPDATE threads SET name = 'Fresh name', updated_at_ms = updated_at_ms + 1000 WHERE id = ?1", [c_cli()]).unwrap();
    let mut db = Db::open(index).unwrap();
    b.scan(&mut db);
    assert_eq!(row(&db, &c_cli()).display_title(), "Fresh name");
}

/// Two scans of one index at once (the app and `asm`, two `asm`): one has read Codex's files when
/// the user renames a thread and the other reads and writes; then the first writes. The later
/// read, committed first, stands in the row and in the Codex ledger: the earlier one writes
/// nothing of Codex, and the thread deleted afterwards keeps the new name.
#[cfg(unix)]
#[test]
fn of_two_scans_at_once_the_later_read_stands() {
    let b = Both::new();
    let index = b.sb.db_path();
    let paused = with_a_scan_paused(&b, index.clone(), || rename_and_scan(&b, &index));
    let codex = paused.codex.unwrap();
    assert!(codex.superseded && codex.written == 0, "{codex:?}");
    let mut db = b.open();
    assert_eq!(row(&db, &c_cli()).display_title(), "Fresh name", "the earlier read wrote nothing over it");
    codex_delete(&b, &c_cli());
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    let s = row(&db, &c_cli());
    assert_eq!((s.origin, s.display_title()), (Origin::History, "Fresh name"));
}

/// The same with two indexes beside each other (the app's and `asm`'s), which share the Codex
/// ledger: the earlier read, committed last, records nothing there, and the thread deleted
/// afterwards has the newer name in both.
#[cfg(unix)]
#[test]
fn two_indexes_scanning_at_once_leave_the_ledger_with_the_later_read() {
    let b = Both::new();
    let other = b.sb.tmp.path().join("other-index.sqlite");
    with_a_scan_paused(&b, b.sb.db_path(), || rename_and_scan(&b, &other));
    codex_delete(&b, &c_cli());
    for index in [b.sb.db_path(), other] {
        let mut db = Db::open(&index).unwrap();
        b.scan(&mut db);
        let s = row(&db, &c_cli());
        assert_eq!((s.origin, s.display_title()), (Origin::History, "Fresh name"), "{}", index.display());
    }
}

fn rename(b: &Both, native: &str, name: &str) {
    b.state().execute("UPDATE threads SET name = ?1 WHERE id = ?2", rusqlite::params![name, native]).unwrap();
}

/// Two indexes beside each other, the Codex ledger already holding a thread's name. Index A reads
/// the thread renamed; index B reads it renamed back, the name the ledger has, and so writes no
/// row; then A writes. B's later read stops A's in the ledger all the same: the thread deleted
/// afterwards has the name B read, through either index.
#[cfg(unix)]
#[test]
fn a_later_read_that_changes_nothing_in_the_ledger_still_stops_an_earlier_one() {
    let b = Both::new();
    let other = b.sb.tmp.path().join("other-index.sqlite");
    let mut beside = Db::open(&other).unwrap();
    b.scan(&mut beside);
    let original = row(&beside, &c_cli()).display_title().to_string();
    drop(beside);
    rename(&b, &c_cli(), "Intermediate");
    with_a_scan_paused(&b, b.sb.db_path(), || {
        rename(&b, &c_cli(), &original);
        let mut beside = Db::open(&other).unwrap();
        b.scan(&mut beside);
        assert_eq!(row(&beside, &c_cli()).display_title(), original);
    });
    codex_delete(&b, &c_cli());
    let mut db = b.open();
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    let mut beside = Db::open(&other).unwrap();
    b.scan(&mut beside);
    for (index, db) in [("A, rebuilt", &db), ("B", &beside)] {
        let s = row(db, &c_cli());
        assert_eq!((s.origin, s.display_title()), (Origin::History, original.as_str()), "{index}");
    }
}

/// `session_index.jsonl` gone for a while from a home whose names the index has takes no name
/// away: the row and the Codex ledger keep it, so the thread deleted meanwhile is a history row
/// with that name after a rebuild, and in another index beside it. A first scan of a home that
/// never had one lists its threads as usual.
#[test]
fn a_names_file_gone_for_a_while_takes_no_name_away() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let rows = rows_of(&db, Provider::Codex);
    let ledger = db.codex_ledger_threads().unwrap();
    std::fs::rename(b.root().join("session_index.jsonl"), b.root().join("names-away")).unwrap();
    b.scan(&mut db);
    assert_eq!(row(&db, &c_vscode()).title.as_deref(), Some("Index only name"));
    assert_eq!(rows_of(&db, Provider::Codex), rows, "no row changed");
    assert_eq!(db.codex_ledger_threads().unwrap(), ledger, "nor the Codex ledger");
    codex_delete_but_the_name(&b, &c_vscode());
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    let s = row(&db, &c_vscode());
    assert_eq!((s.origin, s.title.as_deref()), (Origin::History, Some("Index only name")));
    let mut beside = Db::open(&b.sb.tmp.path().join("other-index.sqlite")).unwrap();
    b.scan(&mut beside);
    assert_eq!(row(&beside, &c_vscode()).title.as_deref(), Some("Index only name"), "from the Codex ledger");

    let first = Both::new();
    std::fs::remove_file(first.root().join("session_index.jsonl")).unwrap();
    let mut db = first.open();
    assert_eq!(first.scan(&mut db).codex.unwrap().state, CodexState::Read);
    assert_eq!(rows_of(&db, Provider::Codex).len(), STATE_THREADS + 1);
    assert_eq!(row(&db, &c_vscode()).title, None, "no name to keep");
}

/// An index that cannot read the names file, holding a name another index has since read newer,
/// writes no older name into the Codex ledger: the thread deleted afterwards keeps the newer one.
/// Its own row shows the ledger's name meanwhile.
#[test]
fn an_index_that_cannot_read_the_names_file_leaves_the_ledger_s_newer_name() {
    let b = Both::new();
    let mut older = b.open();
    b.scan(&mut older);
    let names = b.root().join("session_index.jsonl");
    let mut text = std::fs::read_to_string(&names).unwrap();
    text.push_str(&format!("{{\"id\":\"{}\",\"thread_name\":\"Updated label\",\"updated_at\":\"2026-09-25T00:00:00.000000Z\"}}\n", c_vscode()));
    std::fs::write(&names, text).unwrap();
    let other = b.sb.tmp.path().join("other-index.sqlite");
    b.scan(&mut Db::open(&other).unwrap());
    std::fs::rename(&names, b.root().join("names-away")).unwrap();
    std::fs::create_dir(&names).unwrap();
    b.scan(&mut older);
    assert_eq!(row(&older, &c_vscode()).title.as_deref(), Some("Updated label"), "the ledger's, newer than its own");
    codex_delete_but_the_name(&b, &c_vscode());
    let mut db = Db::open(&other).unwrap();
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    let s = row(&db, &c_vscode());
    assert_eq!((s.origin, s.title.as_deref()), (Origin::History, Some("Updated label")));
}

/// Scans made while the clock ran a day fast leave what they recorded dated a day ahead; once the
/// clock is set right, later scans, one after another, still write the index and the Codex
/// ledger: the thread deleted afterwards has its newest name.
#[test]
fn scans_after_the_clock_is_set_back_still_write() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let ahead = chrono::Utc::now().timestamp_millis() + 86_400_000;
    db.set_meta("codex_observed_at", &ahead.to_string()).unwrap();
    let ledger = rusqlite::Connection::open(agent_session_core::claude::paths::codex_ledger_path(&b.sb.db_path())).unwrap();
    ledger.execute("UPDATE threads SET seen_at = ?1", [ahead]).unwrap();
    drop(ledger);
    rename(&b, &c_cli(), "After clock correction");
    b.scan(&mut db);
    assert_eq!(row(&db, &c_cli()).display_title(), "After clock correction");
    codex_delete(&b, &c_cli());
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    let s = row(&db, &c_cli());
    assert_eq!((s.origin, s.display_title()), (Origin::History, "After clock correction"));
}

/// A read-only directory with a write left half done in rollback-journal mode (its journal beside
/// it, no `-wal`): not read as an immutable file either, which would take the unfinished pages
/// for Codex's. The scan reports the database unreadable; the rows and the Codex ledger keep what
/// they had.
#[cfg(unix)]
#[test]
fn a_read_only_directory_with_a_write_left_half_done_is_not_read_as_immutable() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let before = rows_of(&db, Provider::Codex);
    let ledger = db.codex_ledger_threads().unwrap();
    leave_a_hot_journal(&b);
    let report = {
        let _read_only = Mode::set(&b.root(), 0o555);
        b.scan(&mut db)
    };
    assert!(matches!(report.codex.as_ref().unwrap().state, CodexState::Degraded(_)), "{:?}", report.codex);
    assert_eq!(rows_of(&db, Provider::Codex), before);
    assert_eq!(db.codex_ledger_threads().unwrap(), ledger);
}

/// A thread whose every prompt in `history.jsonl` has a time out of range keeps its row: its
/// prompts count, with no time known, and every other row is as it was.
#[test]
fn a_thread_whose_prompt_times_are_out_of_range_keeps_its_row_and_prompts() {
    let b = Both::new();
    let mut db = b.open();
    b.scan(&mut db);
    let before = row(&db, &h_gone());
    let others = |db: &Db| rows_of(db, Provider::Codex).into_iter().filter(|s| s.id.native() != h_gone()).collect::<Vec<_>>();
    let unchanged = others(&db);
    let history = b.root().join("history.jsonl");
    let lines: Vec<String> = std::fs::read_to_string(&history)
        .unwrap()
        .lines()
        .map(|line| match serde_json::from_str::<serde_json::Value>(line) {
            Ok(mut v) if v["session_id"] == h_gone() => {
                v["ts"] = serde_json::json!(i64::MAX);
                v.to_string()
            }
            _ => line.to_string(),
        })
        .collect();
    std::fs::write(&history, lines.join("\n") + "\n").unwrap();
    let report = b.scan(&mut db).codex.unwrap();
    assert_eq!((report.state, report.removed), (CodexState::Read, 0));
    let gone = row(&db, &h_gone());
    assert_eq!(
        (gone.origin, gone.first_prompt.as_str(), gone.last_prompt.as_deref(), gone.user_msg_count),
        (Origin::History, before.first_prompt.as_str(), before.last_prompt.as_deref(), 2)
    );
    assert_eq!((gone.started_at, gone.updated_at), (None, 0), "no time known");
    assert_eq!(others(&db), unchanged);
    assert_claude_unchanged(&db, &b.sb);
}

/// Each `history.jsonl` line of thread `native` with its `ts` replaced (`None`: taken out), the
/// JSON number written as it is.
fn set_prompt_times(b: &Both, native: &str, ts: Option<&str>) {
    let history = b.root().join("history.jsonl");
    let lines: Vec<String> = std::fs::read_to_string(&history)
        .unwrap()
        .lines()
        .map(|line| match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) if v["session_id"] == native => {
                let text = serde_json::to_string(&v["text"]).unwrap();
                match ts {
                    Some(ts) => format!(r#"{{"session_id":"{native}","ts":{ts},"text":{text}}}"#),
                    None => format!(r#"{{"session_id":"{native}","text":{text}}}"#),
                }
            }
            _ => line.to_string(),
        })
        .collect();
    std::fs::write(&history, lines.join("\n") + "\n").unwrap();
}

/// A prompt time that is no whole number Codex could have written (past what i64 holds, a
/// fraction, a string, none at all) is a time not known, like one out of range: the line still
/// counts for its thread, which keeps its row, its prompts and their count, in a scan after one
/// that read the times and in a first scan alike.
#[test]
fn a_prompt_time_of_another_type_or_too_wide_is_not_known_and_the_prompt_counts() {
    for ts in [Some("9223372036854775808"), Some("1789900200.5"), Some(r#""1789900200""#), None] {
        let b = Both::new();
        let mut db = b.open();
        b.scan(&mut db);
        let before = row(&db, &h_gone());
        set_prompt_times(&b, &h_gone(), ts);
        let report = b.scan(&mut db).codex.unwrap();
        assert_eq!((report.state, report.removed), (CodexState::Read, 0), "{ts:?}");
        let mut first = Db::open(&b.sb.tmp.path().join("first-scan.sqlite")).unwrap();
        b.indexer().scan(&mut first, &mut |_| {}).unwrap();
        for (scan, db) in [("after one that read the times", &db), ("first", &first)] {
            let s = db.session(&SessionId::codex(h_gone())).unwrap().unwrap_or_else(|| panic!("{ts:?}, {scan} scan: no row"));
            assert_eq!(
                (s.origin, s.first_prompt.as_str(), s.last_prompt.as_deref(), s.user_msg_count, s.started_at, s.updated_at),
                (Origin::History, before.first_prompt.as_str(), before.last_prompt.as_deref(), 2, None, 0),
                "{ts:?}, {scan} scan"
            );
        }
    }
}

/// Each `session_index.jsonl` line with its `updated_at` replaced by `raw`, written as it is.
fn set_index_times(b: &Both, raw: &str) {
    let path = b.root().join("session_index.jsonl");
    let lines: Vec<String> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let (id, name) = (serde_json::to_string(&v["id"]).unwrap(), serde_json::to_string(&v["thread_name"]).unwrap());
            format!(r#"{{"id":{id},"thread_name":{name},"updated_at":{raw}}}"#)
        })
        .collect();
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
}

/// C22: a time field of `history.jsonl` (`ts`) or `session_index.jsonl` (`updated_at`) whatever
/// its value (a whole number no JSON reader holds, a fraction past f64, one in range, a negative,
/// a string, true, null, an array, an object) is only a time not known: the line's thread id,
/// text and name are taken as ever. The thread whose prompts carry it keeps its row, both
/// prompts and their count, with no time; every other input of the two files is still there (all
/// other Codex rows as they were); in a scan after one that read the times and in a first scan.
#[test]
fn a_time_field_of_any_value_is_only_a_time_not_known() {
    let wide = "9".repeat(310);
    let negative = format!("-{wide}");
    for raw in [wide.as_str(), negative.as_str(), "1e400", "1.5e3", r#""2026-09-20""#, "true", "null", "[1]", r#"{"s":1}"#] {
        let b = Both::new();
        let mut db = b.open();
        b.scan(&mut db);
        let before = row(&db, &h_gone());
        let others = |db: &Db| rows_of(db, Provider::Codex).into_iter().filter(|s| s.id.native() != h_gone()).collect::<Vec<_>>();
        let unchanged = others(&db);
        set_prompt_times(&b, &h_gone(), Some(raw));
        set_index_times(&b, raw);
        let report = b.scan(&mut db).codex.unwrap();
        assert_eq!((report.state, report.removed), (CodexState::Read, 0), "{raw:.20}");
        let mut first = Db::open(&b.sb.tmp.path().join("first-scan.sqlite")).unwrap();
        b.indexer().scan(&mut first, &mut |_| {}).unwrap();
        for (scan, db) in [("after one that read the times", &db), ("first", &first)] {
            let s = db.session(&SessionId::codex(h_gone())).unwrap().unwrap_or_else(|| panic!("{raw:.20}, {scan} scan: the row is gone"));
            assert_eq!(
                (s.origin, s.first_prompt.as_str(), s.last_prompt.as_deref(), s.user_msg_count, s.started_at, s.updated_at),
                (Origin::History, before.first_prompt.as_str(), before.last_prompt.as_deref(), 2, None, 0),
                "{raw:.20}, {scan} scan"
            );
            assert_eq!(others(db), unchanged, "{raw:.20}, {scan} scan: the other prompts and names");
        }
    }
}

// ---- ASM's Codex ledger held locked by another process ------------------------------------------

/// Another connection holding ASM's Codex ledger beside `index` (made if need be) in a
/// transaction for as long as it lives: `BEGIN EXCLUSIVE` keeps readers out of a new one (it is
/// in rollback-journal mode) and writers out of one already in WAL mode.
fn hold_codex_ledger(index: &Path) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(agent_session_core::claude::paths::codex_ledger_path(index)).unwrap();
    conn.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    conn
}

/// With no Codex home there is nothing of Codex to read, nor its ledger: another process holding
/// the ledger locked stops neither `asm`'s first build of a Claude index nor a refresh of it.
#[test]
fn with_no_codex_home_a_locked_codex_ledger_stops_no_claude_scan() {
    let sb = sandbox();
    let index = sb.tmp.path().join("index/index.sqlite");
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    let no_home = sb.tmp.path().join("no-codex");
    let _held = hold_codex_ledger(&index);
    for scan in ["first build", "refresh"] {
        let out = asm_with(&sb, &no_home, &index).arg("index").timeout(std::time::Duration::from_secs(30)).output().unwrap();
        assert!(out.status.success(), "{scan}: {}", String::from_utf8_lossy(&out.stderr));
        let db = Db::open_read_only(&index).unwrap();
        assert_eq!(rows_of(&db, Provider::Claude), claude_only(&sb), "{scan}");
        assert!(rows_of(&db, Provider::Codex).is_empty(), "{scan}");
    }
}

/// A Codex ledger another process holds locked past the wait, when a scan reads it: the Codex
/// part reports it locked and leaves every Codex row as it was, in a first build and in a
/// refresh; Claude's part goes on. The scan after the lock is gone reads Codex as usual.
#[test]
fn a_codex_ledger_locked_when_a_scan_reads_it_leaves_the_codex_rows_and_not_claude_s() {
    let b = Both::new();
    let index = b.sb.db_path();
    {
        let _held = hold_codex_ledger(&index);
        let mut db = b.open();
        let report = b.indexer().scan(&mut db, &mut |_| {}).expect("the first build goes on");
        assert_eq!(report.codex.unwrap().state, CodexState::Locked);
        assert!(rows_of(&db, Provider::Codex).is_empty());
        assert_claude_unchanged(&db, &b.sb);
    }
    let mut db = b.open();
    assert_eq!(b.scan(&mut db).codex.unwrap().state, CodexState::Read);
    let rows = rows_of(&db, Provider::Codex);
    assert_eq!(rows.len(), STATE_THREADS + 1);
    rename(&b, &c_cli(), "Renamed while locked");
    {
        let _held = hold_codex_ledger(&index);
        // a process of its own, opening the ledger anew (`asm`, or the app started again)
        let mut again = b.open();
        let report = b.indexer().scan(&mut again, &mut |_| {}).expect("the refresh goes on");
        assert_eq!(report.codex.unwrap().state, CodexState::Locked);
        assert_eq!(rows_of(&again, Provider::Codex), rows, "no Codex row changed");
        assert_claude_unchanged(&again, &b.sb);
    }
    b.scan(&mut db);
    assert_eq!(row(&db, &c_cli()).display_title(), "Renamed while locked");
}

/// A Codex ledger another process holds locked past the wait only when the scan records in it
/// (a long-lived index has it open already): the scan writes the Codex rows it read and Claude's
/// part, and records nothing in the ledger; the next scan records what it reads.
#[test]
fn a_codex_ledger_locked_when_a_scan_records_in_it_leaves_it_to_the_next_scan() {
    let b = Both::new();
    let index = b.sb.db_path();
    let mut db = b.open();
    b.scan(&mut db);
    let ledger = db.codex_ledger_threads().unwrap();
    rename(&b, &c_cli(), "Renamed while locked");
    {
        let _held = hold_codex_ledger(&index);
        let report = b.indexer().scan(&mut db, &mut |_| {}).expect("the scan goes on");
        let codex = report.codex.unwrap();
        assert_eq!((codex.state.clone(), codex.written), (CodexState::Read, 1), "{codex:?}");
        assert_eq!(row(&db, &c_cli()).display_title(), "Renamed while locked");
        assert_claude_unchanged(&db, &b.sb);
    }
    assert_eq!(db.codex_ledger_threads().unwrap(), ledger, "nothing recorded under the lock");
    b.scan(&mut db);
    assert_eq!(db.codex_ledger_threads().unwrap()[&c_cli()].title.as_deref(), Some("Renamed while locked"));
    codex_delete(&b, &c_cli());
    b.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!(row(&db, &c_cli()).display_title(), "Renamed while locked");
}

// ---- legacy CLI and source scoping ---------------------------------------------------------------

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

/// Legacy commands and explicit Claude scope produce the same answers with a mixed index.
#[test]
fn legacy_and_scoped_commands_answer_from_claude_s_sessions_only() {
    let b = Both::new();
    let with = b.sb.tmp.path().join("with/index.sqlite");
    let without = b.sb.tmp.path().join("without/index.sqlite");
    let none = b.sb.tmp.path().join("no-codex");
    for args in [
        vec!["list"],
        vec!["list", "alpha"],
        vec!["session-old", &S1[..8]],
        vec!["search-old", "parser"],
        vec!["cache", "--provider", "claude", "--json", "--since", "2026-01-01"],
        vec!["stats", "--provider", "claude"],
    ] {
        let a = asm_with(&b.sb, &b.root(), &with).args(&args).output().unwrap();
        let z = asm_with(&b.sb, &none, &without).args(&args).output().unwrap();
        let timing = regex::Regex::new(r#"\d+\.\d+s\b|"(elapsed|took)[a-z_]*": ?[0-9.]+"#).unwrap();
        let norm = |out: &std::process::Output, db: &Path| {
            let text = String::from_utf8_lossy(&out.stdout).replace(&db.display().to_string(), "<DB>");
            let text = timing.replace_all(&text, "<T>");
            // what may differ: how long it took, how big the index file is
            text.lines().filter(|l| !l.starts_with("size:")).collect::<Vec<_>>().join("\n")
        };
        assert_eq!((a.status.code(), norm(&a, &with)), (z.status.code(), norm(&z, &without)), "{args:?}");
        assert!(!String::from_utf8_lossy(&a.stdout).contains("codex:"), "{args:?}");
    }
    let db = Db::open(&with).unwrap();
    assert_eq!(rows_of(&db, Provider::Codex).len(), STATE_THREADS + 1, "the index has the Codex threads");
}

/// `zstd -3` of `data`, as Codex's compression leaves it.
fn zstd_bytes(data: &[u8]) -> Vec<u8> {
    zstd::encode_all(data, 3).unwrap()
}

/// Reconciliation on real data: an index built from a Codex home (`asm index` with
/// `ASM_CODEX_DIR`) against that home. A row per thread of the state database, a history row per
/// thread only `history.jsonl` has; prints the counts by Kind, holdings and why not resumable.
///
/// `ASM_RECON_CODEX=<codex home> ASM_RECON_DB=<index> cargo test -p agent-session-core --test codex_sessions real_codex_reconciliation -- --ignored --nocapture`
#[test]
#[ignore = "reads an index built from real data; see the doc comment"]
fn real_codex_reconciliation() {
    use agent_session_core::codex::{side, store};
    use agent_session_core::model::Origin;
    use std::collections::{BTreeMap, BTreeSet, HashSet};
    let codex = CodexDir::new(std::env::var("ASM_RECON_CODEX").unwrap());
    let db = Db::open_read_only(Path::new(&std::env::var("ASM_RECON_DB").unwrap())).unwrap();
    let (db_dir, _) = codex.db_dir();
    let conn = store::open(&store::find_db(&db_dir, "state").unwrap()).unwrap();
    let state = store::read_state(&conn).unwrap().unwrap();
    let history = side::read_history(&codex.history_file()).unwrap().unwrap_or_default();
    let in_state: HashSet<&str> = state.threads.iter().map(|t| t.id.as_str()).collect();
    let history_only: BTreeSet<&str> = history.keys().map(String::as_str).filter(|id| !in_state.contains(id)).collect();

    let rows = rows_of(&db, Provider::Codex);
    let state_rows: BTreeSet<&str> = rows.iter().filter(|s| s.origin == Origin::Transcript).map(|s| s.id.native()).collect();
    let history_rows: BTreeSet<&str> = rows.iter().filter(|s| s.origin == Origin::History).map(|s| s.id.native()).collect();
    println!("state threads {} · history.jsonl threads {} (in state {}) · history only {}", state.threads.len(), history.len(), history.len() - history_only.len(), history_only.len());
    println!("codex rows {} · from state {} · history only {}", rows.len(), state_rows.len(), history_rows.len());
    assert_eq!(state_rows, in_state.iter().copied().collect::<BTreeSet<_>>());
    assert_eq!(history_rows, history_only);

    let count = |label: &str, keys: Vec<String>| {
        let mut by: BTreeMap<String, usize> = BTreeMap::new();
        for k in keys {
            *by.entry(k).or_default() += 1;
        }
        println!("{label}: {by:?}");
    };
    count("kind", rows.iter().map(|s| SessionKind::of(s).as_str().to_string()).collect());
    count(
        "kind of state rows by originator",
        rows.iter()
            .filter(|s| s.origin == Origin::Transcript)
            .map(|s| format!("{} / {}", SessionKind::of(s).as_str(), s.codex.as_ref().unwrap().originator.clone().unwrap_or_default()))
            .collect(),
    );
    count(
        "rollout",
        rows.iter().map(|s| format!("{:?} archived={}", holdings(s).rollout, holdings(s).archived)).collect(),
    );
    count("history db", rows.iter().map(|s| holdings(s).history_db.to_string()).collect());
    count("facts from", rows.iter().map(|s| format!("{:?}", s.codex.as_ref().unwrap().facts_from)).collect());
    count(
        "not resumable",
        rows.iter().filter_map(|s| s.codex.as_ref().unwrap().resume_blocker.as_ref()).map(|b| format!("{b:?}").split([' ', '{']).next().unwrap().to_string()).collect(),
    );
    count("forks / subagents", rows.iter().map(|s| { let t = s.codex.as_ref().unwrap(); format!("fork={} subagent={}", t.forked_from.is_some(), t.parent_id.is_some()) }).collect());
    let claude_projects: HashSet<String> = rows_of(&db, Provider::Claude).into_iter().map(|s| s.project_key).collect();
    count(
        "project",
        rows.iter()
            .map(|s| match () {
                _ if s.project_key == UNKNOWN_PROJECT => "unknown".to_string(),
                _ if claude_projects.contains(&s.project_key) => "shared with Claude".to_string(),
                _ => "Codex only".to_string(),
            })
            .collect(),
    );
    let projects: BTreeSet<&str> = rows.iter().map(|s| s.project_key.as_str()).collect();
    println!("codex projects {} (shared with Claude {})", projects.len(), projects.iter().filter(|p| claude_projects.contains(**p)).count());
}

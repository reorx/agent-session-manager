//! R3: favorites of agy conversations (plan `2026-11-24-agy-integration`, P2
//! `conversation-search.md` §4): a self-contained package under `favorites/agy/<id>/` that is
//! staged and published at once, read, searched and exported once agy has cleaned the
//! conversation up, moved with the favorites folder and trashed apart from the other sources'.
//! Fixture: `fixtures/agy_conv/` (`gen_fixtures.py::agy_conv_main`, 7 conversations, 6 logs).
mod common;

use std::{fs, os::unix::fs::PermissionsExt, path::{Path, PathBuf}};

use agent_session_core::{
    agy::{AgyDir, conversation::{hit_places, read_conversation, read_conversation_scoped, read_transcript}, snapshot},
    claude::paths::ClaudeDir,
    codex::CodexDir,
    favorites::{self, Trash},
    index::{AgyState, Db, Indexer, ScanReport},
    model::{Carrier, ExportSource, Provider, Reader, ResumeBlocker, Resumable, SessionId, SessionSummary},
    search::{Matcher, fts::{self, FtsQuery, FtsRoles}, regex::{MatchRole, RegexOptions, RoleSet, ScanTarget, scan_targets}},
    session::SessionKind,
};
use common::*;

fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

/// The rich log: every record form, a media file (`step_18_media_0.png`), parser and cargo.
fn rich() -> String { aid(0x31) }
/// A plain conversation: one turn.
fn plain() -> String { aid(0x35) }
/// The Codex fixture's thread `0x41`: a UUID all three sources can have.
const SHARED: &str = "019a0041-c0de-7000-8000-000000000041";

struct Home {
    sb: Sandbox,
    agy: AgyDir,
    codex: Option<CodexDir>,
}

impl Home {
    fn new() -> Home {
        let sb = sandbox();
        let agy = agy_copy("agy_conv", &sb.tmp.path().join("agy"));
        Home { sb, agy, codex: None }
    }

    /// agy's root inside a folder (`gate`) a test can close, so that the root cannot be reached.
    fn gated() -> Home {
        let sb = sandbox();
        let agy = agy_copy("agy_conv", &sb.tmp.path().join("gate").join("agy"));
        Home { sb, agy, codex: None }
    }

    /// What agy's ledger keeps of conversation `native`: its title, prompts and last update.
    fn ledger(&self, db: &Db, native: &str) -> Option<(Option<String>, u32, i64)> {
        let canonical = agent_session_core::config::canonical_root(self.agy.root()).unwrap();
        [canonical.to_string_lossy().into_owned(), self.agy.root().to_string_lossy().into_owned()].iter()
            .find_map(|root| db.agy_ledger_conversations(root).unwrap().get(native).map(|c| (c.title.clone(), c.user_msg_count, c.updated_at)))
    }

    /// Put agy in a state the scan cannot read it in ("degraded": its summary database is not a
    /// database; "locked": another process holds it; "unreachable": its root cannot be reached);
    /// what `Unreadable::undo` takes back.
    fn unreadable(&self, case: &str) -> Unreadable {
        match case {
            "degraded" => {
                let bytes = fs::read(self.agy.summary_db()).unwrap();
                fs::write(self.agy.summary_db(), b"not a database at all, just bytes long enough to be read as a header").unwrap();
                Unreadable::Degraded(self.agy.summary_db(), bytes)
            }
            "locked" => {
                let locker = rusqlite::Connection::open(self.agy.summary_db()).unwrap();
                let mode: String = locker.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).unwrap();
                assert_eq!(mode, "delete");
                locker.execute_batch("BEGIN EXCLUSIVE").unwrap();
                Unreadable::Locked(locker)
            }
            "unreachable" => {
                let gate = self.agy.root().parent().unwrap().to_path_buf();
                mode(&gate, 0o000);
                Unreadable::Unreachable(gate)
            }
            _ => unreachable!("{case}"),
        }
    }
}

enum Unreadable {
    Degraded(PathBuf, Vec<u8>),
    Locked(rusqlite::Connection),
    Unreachable(PathBuf),
}

impl Unreadable {
    fn state_is(&self, state: &AgyState) -> bool {
        match self {
            Unreadable::Degraded(..) => matches!(state, AgyState::Degraded(_)),
            Unreadable::Locked(_) => *state == AgyState::Locked,
            Unreadable::Unreachable(_) => matches!(state, AgyState::Unreachable(_)),
        }
    }

    fn undo(self) {
        match self {
            Unreadable::Degraded(path, bytes) => fs::write(path, bytes).unwrap(),
            Unreadable::Locked(locker) => locker.execute_batch("COMMIT").unwrap(),
            Unreadable::Unreachable(gate) => mode(&gate, 0o755),
        }
    }
}

impl Home {
    fn root(&self) -> PathBuf { self.sb.fav_root() }

    fn package(&self, native: &str) -> PathBuf { self.root().join("agy").join(native) }

    fn indexer(&self, root: &Path) -> Indexer {
        let indexer = Indexer::new(self.sb.claude.clone(), Some(ClaudeDir::new(root.join("claude"))));
        let indexer = match &self.codex {
            Some(codex) => indexer.with_codex(codex.clone()),
            None => indexer,
        };
        indexer.with_agy(self.agy.clone()).with_favorite_packages(root.to_path_buf())
    }

    fn scan(&self, db: &mut Db, root: &Path) -> ScanReport {
        self.indexer(root).scan(db, &mut |_| {}).unwrap()
    }

    /// An index named `name` beside the others (one ledger for all of them), scanned with `root`.
    fn index(&self, name: &str, root: &Path) -> Db {
        let mut db = Db::open(&self.sb.tmp.path().join(name)).unwrap();
        self.scan(&mut db, root);
        db
    }

    fn save(&self, db: &Db, native: &str) -> anyhow::Result<()> {
        snapshot::save(&self.root(), &self.agy, &row(db, native))
    }

    fn log(&self, native: &str) -> PathBuf {
        self.agy.root().join("brain").join(native).join(".system_generated/logs/transcript_full.jsonl")
    }

    /// What agy's cleanup leaves of conversation `native`: no summary row, no brain directory, no
    /// conversation database (ASM's ledger still has it).
    fn clean_up(&self, native: &str) {
        let conn = rusqlite::Connection::open(self.agy.summary_db()).unwrap();
        conn.execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [native]).unwrap();
        drop(conn);
        fs::rename(self.agy.brain_session_dir(native), self.sb.tmp.path().join(format!("cleaned-{native}"))).unwrap();
        fs::remove_file(self.agy.conv_db(native)).unwrap();
    }

    /// Give agy conversation `from` the id `to` (its summary row, brain directory and database).
    fn rename(&self, from: &str, to: &str) {
        let conn = rusqlite::Connection::open(self.agy.summary_db()).unwrap();
        conn.execute("UPDATE conversation_summaries SET conversation_id = ?1 WHERE conversation_id = ?2", [to, from]).unwrap();
        drop(conn);
        fs::rename(self.agy.brain_session_dir(from), self.agy.brain_session_dir(to)).unwrap();
        fs::rename(self.agy.conv_db(from), self.agy.conv_db(to)).unwrap();
    }
}

fn row(db: &Db, native: &str) -> SessionSummary {
    db.session(&SessionId::agy(native)).unwrap().unwrap_or_else(|| panic!("no agy row for {native}"))
}

fn text_count(db: &Db, query: &str, id: &SessionId) -> Option<u32> {
    let q = FtsQuery { text: query.into(), roles: FtsRoles::both(), project: None, since_ms: None, sessions: None, provider: None, limit: 100 };
    fts::search(db, &q).unwrap().hits.into_iter().find(|h| &h.session_id == id).map(|h| h.count)
}

/// The regex scan's count for `row`, from the file the app's search gives it (`Locator::agy_log`).
fn regex_count(row: &SessionSummary, query: &str) -> Option<usize> {
    let path = row.locator().record_file().or(row.locator().agy_log())?.to_path_buf();
    let target = ScanTarget::Agy { session_id: row.id.clone(), path, updated_at: 0 };
    let o = RegexOptions { roles: RoleSet { user: true, assistant: true, tool: true }, limit: usize::MAX, ..Default::default() };
    let mut hits = Vec::new();
    scan_targets(query, &[target], None, &o, usize::MAX, &|| false, &mut |batch| hits.extend(batch));
    hits.first().map(|h| h.match_count)
}

/// How many places the detail panel marks for a text search of `query` in the log `path` (as the
/// app's `CodexScope::Text`: every word in one text, no thinking, no tools).
fn text_places(path: &Path, query: &str) -> usize {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let accepts = |role: MatchRole, label: &str, text: &str| {
        let in_scope = match role {
            MatchRole::User => true,
            MatchRole::Assistant => label.is_empty(),
            MatchRole::Tool => false,
        };
        in_scope && words.iter().all(|w| text.to_lowercase().contains(w.as_str()))
    };
    let conv = read_conversation_scoped(path, &Matcher::words(query).unwrap(), &accepts).unwrap();
    hit_places(&conv).0.len()
}

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir).map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    names.sort();
    names
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture";

/// A favorite that cannot be made leaves nothing behind (no package, no staging) and agy's files
/// as they were; it can be made once the cause is gone, by one writer only, and once. The copy of
/// the log ends at its last complete line, keeps the log's modification time, and has the media
/// file the log names beside it.
#[test]
fn a_failed_save_leaves_no_package_and_a_retry_publishes_one() {
    let h = Home::new();
    let native = rich();
    let log = h.log(&native);
    fs::create_dir_all(log.with_file_name("media")).unwrap();
    fs::write(log.with_file_name("media").join("step_18_media_0.png"), PNG).unwrap();
    let complete = fs::read(&log).unwrap();
    append(&log, r#"{"step_index":99,"type":"USER_IN"#);
    let db = h.index("index.sqlite", &h.root());
    let before = tree_snapshot(h.agy.root());
    let staging = h.root().join("agy/.staging");

    // the favorites folder cannot be made
    fs::write(h.root(), b"blocked").unwrap();
    assert!(h.save(&db, &native).is_err());
    fs::remove_file(h.root()).unwrap();
    assert!(!h.package(&native).exists());

    // the log cannot be read: the staging begun is taken away
    mode(&log, 0o000);
    let failed = h.save(&db, &native);
    mode(&log, 0o644);
    assert!(failed.is_err());
    assert_eq!(names(&staging), Vec::<String>::new());
    assert!(!h.package(&native).exists());

    // something is in the package's place: it stays as it was
    fs::create_dir_all(h.package(&native)).unwrap();
    assert!(h.save(&db, &native).is_err());
    assert_eq!(names(&h.package(&native)), Vec::<String>::new());
    fs::remove_dir(h.package(&native)).unwrap();

    let session = row(&db, &native);
    let root = h.root();
    let start = std::sync::Barrier::new(2);
    let save = || {
        start.wait();
        snapshot::save(&root, &h.agy, &session)
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(save);
        let ours = save();
        assert_ne!(ours.is_ok(), other.join().unwrap().is_ok(), "only one writer publishes");
    });
    assert!(h.save(&db, &native).is_err(), "already a favorite");
    let package = h.package(&native);
    assert_eq!(names(&package), ["manifest.json", "media", "transcript_full.jsonl"]);
    assert_eq!(fs::read(package.join("transcript_full.jsonl")).unwrap(), complete, "up to the last complete line");
    assert_eq!(fs::metadata(package.join("transcript_full.jsonl")).unwrap().modified().unwrap(), fs::metadata(&log).unwrap().modified().unwrap());
    assert_eq!(fs::read(package.join("media/step_18_media_0.png")).unwrap(), PNG);
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(package.join("manifest.json")).unwrap()).unwrap();
    assert_eq!((manifest["version"].as_u64(), manifest["log"].as_str()), (Some(1), Some("transcript_full.jsonl")));
    assert_eq!(manifest["summary"]["id"], serde_json::json!(format!("agy:{native}")));
    assert_eq!((manifest["media"].clone(), manifest["media_missing"].clone()), (serde_json::json!(["step_18_media_0.png"]), serde_json::json!([])));
    assert_eq!(names(&staging), Vec::<String>::new());
    assert_eq!(tree_snapshot(h.agy.root()), before, "agy's files are only read");
}

/// The media files a log names are kept when they are regular files in the conversation's own
/// `media/` folder; of the others the manifest says why, and nothing outside is read.
#[test]
fn a_favorite_keeps_the_media_its_log_names_and_says_why_of_the_rest() {
    let h = Home::new();
    let native = rich();
    let log = h.log(&native);
    let media = log.with_file_name("media");
    fs::create_dir_all(&media).unwrap();
    fs::write(media.join("step_18_media_0.png"), PNG).unwrap();
    let outside = h.sb.tmp.path().join("secret.png");
    fs::write(&outside, b"not agy's").unwrap();
    std::os::unix::fs::symlink(&outside, media.join("linked.png")).unwrap();
    let own = |name: &str| format!("file:///Users/me/.gemini/antigravity-cli/brain/{native}/.system_generated/logs/media/{name}");
    let line = serde_json::json!({"step_index": 98, "type": "GENERIC", "status": "DONE", "created_at": "2026-11-20T10:09:00Z", "content": "shots",
        "media": [{"mime_type": "image/png", "uri": own("linked.png")}, {"mime_type": "image/png", "uri": own("gone.png")},
                  {"mime_type": "image/png", "uri": format!("file://{}", outside.display())}, {"mime_type": "image/png", "uri": own("step_18_media_0.png")}]});
    append(&log, &format!("{line}\n"));
    let db = h.index("index.sqlite", &h.root());
    h.save(&db, &native).unwrap();
    let package = h.package(&native);
    assert_eq!(names(&package.join("media")), ["step_18_media_0.png"]);
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(package.join("manifest.json")).unwrap()).unwrap();
    let missing: Vec<(String, String)> = manifest["media_missing"].as_array().unwrap().iter()
        .map(|m| (m["uri"].as_str().unwrap().rsplit('/').next().unwrap().to_string(), m["why"].as_str().unwrap().to_string())).collect();
    assert_eq!(missing, [
        ("gone.png".to_string(), "gone".to_string()),
        ("linked.png".to_string(), "not a regular file".to_string()),
        ("secret.png".to_string(), "not in the conversation's media folder".to_string()),
    ]);
}

/// R3 in core: once agy has cleaned a favorite conversation up (or its whole root is gone), its
/// row is still the favorite's, by an incremental scan and in a new index: the same cards, export,
/// text and regex hits as from the original log, as many places as its row counts. Agy cannot
/// resume it. Taken out of the favorites, it is the row agy's ledger keeps, without its text.
#[test]
fn only_the_favorite_is_left_and_it_still_searches_reads_and_exports() {
    let h = Home::new();
    let native = rich();
    let id = SessionId::agy(&native);
    let mut db = h.index("index.sqlite", &h.root());
    let live = row(&db, &native);
    let live_log = live.locator().agy_log().unwrap().to_path_buf();
    let cards = format!("{:?}", read_conversation(&live_log, None).unwrap());
    let export = read_transcript(&live_log, &native).unwrap().text;
    let text = text_count(&db, "parser", &id);
    let regex = regex_count(&live, "cargo");
    let messages = db.messages(&id).unwrap();
    assert!(text.is_some() && regex.is_some() && !messages.is_empty());

    h.save(&db, &native).unwrap();
    let report = h.scan(&mut db, &h.root());
    assert!(report.agy.as_ref().unwrap().changed());
    let package = h.package(&native).canonicalize().unwrap();
    let favorite = row(&db, &native);
    let saved_log = package.join("transcript_full.jsonl");
    assert!(favorite.favorite);
    assert_eq!((favorite.locator().carrier, favorite.locator().reader()), (Carrier::Favorite, Reader::AgyTranscript));
    assert_eq!(favorite.locator().agy_log(), Some(saved_log.as_path()), "read from the favorite's own copy");
    assert_eq!(favorite.locator().export_source(), Some(ExportSource::Agy(saved_log.clone())));
    assert_eq!(favorite.locator().reveal_path(), Some(package.as_path()));
    assert_eq!((favorite.locator().resumable(), favorite.agy.as_ref().unwrap().resume_blocker.clone()), (live.locator().resumable(), live.agy.as_ref().unwrap().resume_blocker.clone()), "as agy can resume the original");
    assert_eq!(db.messages(&id).unwrap(), messages);
    assert_eq!((favorite.user_msg_count, favorite.first_prompt.as_str()), (live.user_msg_count, live.first_prompt.as_str()));

    h.clean_up(&native);
    let incremental = { h.scan(&mut db, &h.root()); db };
    let cold = h.index("cold.sqlite", &h.root());
    fs::rename(h.agy.root(), h.sb.tmp.path().join("agy-away")).unwrap();
    let rootless = h.index("rootless.sqlite", &h.root());
    for (case, db) in [("incremental", &incremental), ("cold", &cold), ("no agy root", &rootless)] {
        let r = row(db, &native);
        assert!(r.favorite, "{case}");
        assert_eq!(SessionKind::of(&r), SessionKind::Cli, "{case}: still the conversation it was");
        assert_eq!(r.agy.as_ref().unwrap().resume_blocker, Some(ResumeBlocker::Deleted), "{case}");
        assert_eq!(r.locator().resumable(), Resumable::No, "{case}");
        assert_eq!(r.locator().agy_log(), Some(saved_log.as_path()), "{case}");
        assert_eq!(format!("{:?}", read_conversation(&saved_log, None).unwrap()), cards, "{case}");
        assert_eq!(read_transcript(&saved_log, &native).unwrap().text, export, "{case}");
        assert_eq!(text_count(db, "parser", &id), text, "{case}");
        assert_eq!(text_count(db, "parser", &id).map(|n| n as usize), Some(text_places(&saved_log, "parser")), "{case}: as many as the detail marks");
        assert_eq!(regex_count(&r, "cargo"), regex, "{case}");
        assert_eq!(db.messages(&id).unwrap(), messages, "{case}");
    }
    fs::rename(h.sb.tmp.path().join("agy-away"), h.agy.root()).unwrap();

    let mut db = incremental;
    snapshot::remove(&h.root(), &id, &Trash::Dir(h.sb.tmp.path().join("trash"))).unwrap();
    h.scan(&mut db, &h.root());
    let kept = row(&db, &native);
    assert!(!kept.favorite);
    assert_eq!(kept.locator().carrier, Carrier::History, "agy deleted it: what the ledger keeps");
    assert_eq!(kept.title, live.title);
    assert!(db.messages(&id).unwrap().is_empty());
    assert_eq!(text_count(&db, "parser", &id), None);
    assert_eq!(names(&h.sb.tmp.path().join("trash")).len(), 1);
}

/// A favorite whose original is still in agy shows what agy can do with it now; a log agy keeps
/// writing after it was saved changes neither the favorite's text nor its row.
#[test]
fn a_favorite_keeps_its_copy_while_agy_writes_on() {
    let h = Home::new();
    let native = plain();
    let mut db = h.index("index.sqlite", &h.root());
    h.save(&db, &native).unwrap();
    h.scan(&mut db, &h.root());
    let saved = row(&db, &native);
    let messages = db.messages(&saved.id).unwrap();
    append(&h.log(&native), "{\"step_index\":90,\"type\":\"USER_INPUT\",\"created_at\":\"2026-11-21T10:00:00Z\",\"content\":\"<USER_REQUEST>later words</USER_REQUEST>\"}\n");
    fs::remove_file(h.agy.conv_db(&native)).unwrap();
    h.scan(&mut db, &h.root());
    let now = row(&db, &native);
    assert_eq!((now.user_msg_count, &now.last_prompt), (saved.user_msg_count, &saved.last_prompt));
    assert_eq!(db.messages(&now.id).unwrap(), messages);
    assert_eq!(now.locator().resumable(), Resumable::No, "its conversation database is gone");
    assert_eq!(now.agy.as_ref().unwrap().resume_blocker, Some(ResumeBlocker::NoRecord));
    assert!(!now.agy.as_ref().unwrap().has_conv_db, "as agy has the original now, not as it was saved");

    snapshot::remove(&h.root(), &now.id, &Trash::Dir(h.sb.tmp.path().join("trash"))).unwrap();
    h.scan(&mut db, &h.root());
    let back = row(&db, &native);
    assert!(!back.favorite);
    assert_eq!(back.last_prompt.as_deref(), Some("later words"), "the original again");
    assert_eq!(back.locator().agy_log(), Some(h.log(&native).as_path()));
}

/// Whether unfavoriting needs a confirmation: only while agy has the log the favorite was saved
/// from is there another copy (its `transcript.jsonl` is no copy of a `transcript_full.jsonl`).
#[test]
fn the_original_is_there_while_agy_has_the_log_the_favorite_was_saved_from() {
    let h = Home::new();
    let native = plain();
    let mut db = h.index("index.sqlite", &h.root());
    h.save(&db, &native).unwrap();
    h.scan(&mut db, &h.root());
    let favorite = row(&db, &native);
    let saved = favorite.locator().snapshot().unwrap().clone();
    assert!(snapshot::original_exists(&h.agy, &saved, &favorite.id));
    let short = h.log(&native).with_file_name("transcript.jsonl");
    fs::rename(h.log(&native), &short).unwrap();
    assert!(!snapshot::original_exists(&h.agy, &saved, &favorite.id), "only the short log is left");
    fs::remove_file(&short).unwrap();
    assert!(!snapshot::original_exists(&h.agy, &saved, &favorite.id));
    let elsewhere = snapshot::original_exists(&h.agy, &agent_session_core::model::SnapshotRef { path: h.sb.tmp.path().join("nothing"), generation: saved.generation.clone() }, &favorite.id);
    assert!(!elsewhere, "a package that cannot be read asks too");
}

/// One id, three sources: a Claude session, a Codex thread and an agy conversation all named
/// `SHARED` are favorites apart, move together with the folder (or not at all when the move
/// cannot be committed), and only the one taken out of the favorites goes to the trash.
#[test]
fn the_same_id_in_three_sources_is_favorited_moved_and_trashed_apart() {
    let mut h = Home::new();
    h.codex = Some(codex_copy("codex_history", &h.sb.tmp.path().join("codex")));
    h.rename(&rich(), SHARED);
    let claude_file = h.sb.transcript(ALPHA, SHARED);
    fs::copy(h.sb.transcript(ALPHA, S1), &claude_file).unwrap();
    let ids = [SessionId::claude(SHARED), SessionId::codex(SHARED), SessionId::agy(SHARED)];
    let mut db = h.index("index.sqlite", &h.root());
    let favorite_of = |db: &Db| ids.iter().map(|id| db.session(id).unwrap().unwrap().favorite).collect::<Vec<_>>();
    assert_eq!(favorite_of(&db), [false, false, false]);

    h.save(&db, SHARED).unwrap();
    h.scan(&mut db, &h.root());
    assert_eq!(favorite_of(&db), [false, false, true], "agy's alone");
    favorites::save(&h.root(), &claude_file, ALPHA, &ids[0]).unwrap();
    let codex = db.session(&ids[1]).unwrap().unwrap();
    agent_session_core::codex::snapshot::save(&h.root(), h.codex.as_ref().unwrap(), &codex, &db.list_sessions(&Default::default()).unwrap()).unwrap();
    h.scan(&mut db, &h.root());
    assert_eq!(favorite_of(&db), [true, true, true]);
    let agy_package = h.package(SHARED);
    assert!(agy_package.join("manifest.json").is_file() && h.root().join("codex").join(SHARED).join("manifest.json").is_file());

    let new = h.sb.tmp.path().join("moved");
    let failed = favorites::migrate_with_commit(&h.root(), &new, &h.sb.claude, || anyhow::bail!("config write failed"));
    assert!(failed.is_err());
    assert!(agy_package.join("manifest.json").is_file(), "moved back");
    assert!(!new.join("agy").join(SHARED).exists());
    let report = favorites::migrate(&h.root(), &new, &h.sb.claude).unwrap();
    assert_eq!((report.moved, report.skipped, report.agy_moved, report.agy_skipped), (3, 0, 1, 0));
    let mut moved = h.index("moved.sqlite", &new);
    assert_eq!(favorite_of(&moved), [true, true, true]);
    let agy_row = moved.session(&ids[2]).unwrap().unwrap();
    assert_eq!(agy_row.locator().snapshot().unwrap().path, new.canonicalize().unwrap().join("agy").join(SHARED));
    assert_eq!(read_transcript(agy_row.locator().agy_log().unwrap(), SHARED).unwrap().text, read_transcript(&h.log(SHARED), SHARED).unwrap().text);

    let trash = Trash::Dir(h.sb.tmp.path().join("trash"));
    assert!(snapshot::remove_generation(&new, &ids[2], "replaced-generation", &trash).is_err());
    assert!(snapshot::remove(&new, &ids[1], &trash).is_err(), "not an agy conversation");
    snapshot::remove(&new, &ids[2], &trash).unwrap();
    h.scan(&mut moved, &new);
    assert_eq!(favorite_of(&moved), [true, true, false]);
    let trashed = fs::read_dir(h.sb.tmp.path().join("trash")).unwrap().next().unwrap().unwrap().path();
    assert!(trashed.join(SHARED).join("transcript_full.jsonl").is_file(), "{}", trashed.display());
    assert!(new.join("codex").join(SHARED).join("manifest.json").is_file() && new.join("claude/projects").join(ALPHA).join(format!("{SHARED}.jsonl")).is_file());
}

/// A favorites folder that already has a whole copy of a favorite keeps it and moves the rest; one
/// whose copy is broken stops the move with nothing moved.
#[test]
fn a_whole_duplicate_is_kept_and_a_broken_one_stops_the_move() {
    let h = Home::new();
    let db = h.index("index.sqlite", &h.root());
    let new = h.sb.tmp.path().join("new");
    h.save(&db, &rich()).unwrap();
    h.save(&db, &plain()).unwrap();
    snapshot::save(&new, &h.agy, &row(&db, &plain())).unwrap();
    let report = favorites::migrate(&h.root(), &new, &h.sb.claude).unwrap();
    assert_eq!((report.moved, report.skipped, report.agy_moved, report.agy_skipped), (1, 1, 1, 1));
    assert!(new.join("agy").join(rich()).join("manifest.json").is_file());
    assert!(h.package(&plain()).is_dir(), "the source's copy stays where the new folder has one");

    let other = h.sb.tmp.path().join("other");
    snapshot::save(&other, &h.agy, &row(&db, &plain())).unwrap();
    fs::remove_file(other.join("agy").join(plain()).join("transcript_full.jsonl")).unwrap();
    let broken = favorites::migrate(&new, &other, &h.sb.claude);
    assert!(broken.is_err());
    assert!(new.join("agy").join(rich()).join("manifest.json").is_file(), "nothing moved");
    assert!(!other.join("agy").join(rich()).exists());

    // the same copy without a media file its source keeps is broken too
    let log = h.log(&rich());
    fs::create_dir_all(log.with_file_name("media")).unwrap();
    fs::write(log.with_file_name("media").join("step_18_media_0.png"), PNG).unwrap();
    let with_media = h.sb.tmp.path().join("with-media");
    snapshot::save(&with_media, &h.agy, &row(&db, &rich())).unwrap();
    let copy = h.sb.tmp.path().join("copy");
    copy_tree(&with_media.join("agy").join(rich()), &copy.join("agy").join(rich()));
    fs::remove_file(copy.join("agy").join(rich()).join("media/step_18_media_0.png")).unwrap();
    assert!(favorites::migrate(&with_media, &copy, &h.sb.claude).is_err(), "a copy without its media");
    assert!(with_media.join("agy").join(rich()).join("media/step_18_media_0.png").is_file());
}

/// Agy's favorites folder cannot be listed: the favorite rows and their text stay as they were
/// and the scan says why; once it can, they are read again. An ordinary file named `agy` in a
/// favorites folder from before is not agy's: Claude's favorites are still found and moved.
#[test]
fn an_unreadable_favorites_folder_keeps_the_agy_favorites() {
    let h = Home::new();
    let native = rich();
    let mut db = h.index("index.sqlite", &h.root());
    h.save(&db, &native).unwrap();
    h.scan(&mut db, &h.root());
    let favorite = row(&db, &native);
    let messages = db.messages(&favorite.id).unwrap();
    h.clean_up(&native);
    mode(&h.root().join("agy"), 0o000);
    let report = h.scan(&mut db, &h.root());
    mode(&h.root().join("agy"), 0o755);
    assert!(report.agy.as_ref().unwrap().favorites_unread.is_some(), "{:?}", report.agy);
    let kept = row(&db, &native);
    assert!(kept.favorite);
    assert_eq!(kept.locator().agy_log(), favorite.locator().agy_log());
    assert_eq!(db.messages(&favorite.id).unwrap(), messages);
    let report = h.scan(&mut db, &h.root());
    assert_eq!(report.agy.as_ref().unwrap().favorites_unread, None);
    assert!(row(&db, &native).favorite);

    let legacy = h.sb.tmp.path().join("legacy");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("agy"), b"someone's notes").unwrap();
    favorites::save(&legacy, &h.sb.transcript(ALPHA, S1), ALPHA, &SessionId::claude(S1)).unwrap();
    let mut other = Db::open(&h.sb.tmp.path().join("legacy.sqlite")).unwrap();
    let report = Indexer::new(h.sb.claude.clone(), Some(ClaudeDir::new(legacy.join("claude")))).with_agy(h.agy.clone())
        .with_favorite_packages(legacy.clone()).scan(&mut other, &mut |_| {}).unwrap();
    assert_eq!(report.agy.unwrap().favorites_unread, None);
    assert!(other.session(&SessionId::claude(S1)).unwrap().unwrap().favorite);
    let moved = favorites::migrate(&legacy, &h.sb.tmp.path().join("legacy-moved"), &h.sb.claude).unwrap();
    assert_eq!((moved.moved, moved.agy_moved), (1, 0));
    assert_eq!(fs::read(legacy.join("agy")).unwrap(), b"someone's notes");
}

/// `asm favorites-dir` moves agy's packages with the rest and counts them (P4 agy-p4-usage; before
/// it, decision 8 kept agy's out of the counts).
#[test]
fn asm_moves_agy_packages_and_counts_them() {
    let h = Home::new();
    let db = h.index("index.sqlite", &h.root());
    h.save(&db, &rich()).unwrap();
    favorites::save(&h.root(), &h.sb.transcript(ALPHA, S1), ALPHA, &SessionId::claude(S1)).unwrap();
    drop(db);
    let new = h.sb.tmp.path().join("cli-moved");
    let out = assert_cmd::Command::new(env!("CARGO_BIN_EXE_asm"))
        .env("ASM_CLAUDE_DIR", h.sb.root()).env("ASM_DB", h.sb.db_path()).env("ASM_CODEX_DIR", NO_CODEX)
        .env("ASM_AGY_DIR", h.agy.root()).env_remove("ASM_FAVORITES_DIR").env("ASM_TRASH_DIR", h.sb.tmp.path().join("trash"))
        .env_remove("CLAUDE_CODE_SESSION_ID").env_remove("CODEX_THREAD_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID").env_remove("ANTIGRAVITY_APP_DATA_DIR")
        .args(["favorites-dir", new.to_str().unwrap()]).assert().success().get_output().stdout.clone();
    assert_eq!(String::from_utf8(out).unwrap(), format!("{} (moved 2, skipped 0)\n", new.canonicalize().unwrap().display()));
    assert!(new.join("agy").join(rich()).join("manifest.json").is_file());
}

/// `ASM_XVOL_DIR=<a folder on another volume> cargo test -p agent-session-core --test agy_favorites
/// -- --ignored --nocapture`: a real move across volumes, which `favorites::move_package` copies
/// (its unit tests fake the rename that fails across volumes).
#[test]
#[ignore]
fn migrating_to_another_volume_moves_the_packages_whole() {
    let Some(dir) = std::env::var_os("ASM_XVOL_DIR").map(PathBuf::from) else { panic!("set ASM_XVOL_DIR") };
    let h = Home::new();
    let db = h.index("index.sqlite", &h.root());
    let log = h.log(&rich());
    fs::create_dir_all(log.with_file_name("media")).unwrap();
    fs::write(log.with_file_name("media").join("step_18_media_0.png"), PNG).unwrap();
    h.save(&db, &rich()).unwrap();
    let before = tree_snapshot(&h.package(&rich()));
    let new = dir.join(format!("asm-xvol-{}", std::process::id()));
    let report = favorites::migrate(&h.root(), &new, &h.sb.claude).unwrap();
    assert_eq!((report.moved, report.agy_moved), (1, 1));
    let after = tree_snapshot(&new.join("agy").join(rich()));
    println!("moved across volumes: {after:?}");
    assert_eq!(after, before, "bytes and modification times");
    assert!(!h.package(&rich()).exists());
    assert_eq!(names(&h.root().join("agy")), [".staging"], "nothing of the move left (the empty staging folder is the save's)");
    assert_eq!(names(&h.root().join("agy/.staging")), Vec::<String>::new());
    let moved = h.index("moved.sqlite", &new);
    assert!(row(&moved, &rich()).favorite);
    fs::remove_dir_all(new.join("agy")).unwrap();
    fs::remove_dir(new).ok();
}

/// A provider other than agy has no agy package.
#[test]
fn only_agy_conversations_are_saved_as_agy_packages() {
    let h = Home::new();
    let db = h.index("index.sqlite", &h.root());
    let claude = db.session(&SessionId::claude(S1)).unwrap().unwrap();
    assert!(snapshot::save(&h.root(), &h.agy, &claude).is_err());
    assert!(!h.root().join("agy").join(S1).exists());
    assert_eq!(claude.id.provider(), Provider::Claude);
}

// ---- agy-p2-fav r1 -----------------------------------------------------------------------------

/// F1: a favorite taken out of the favorites while agy cannot be read (its summary database is no
/// database, another process holds it, or its root cannot be reached) does not take the
/// conversation out of the index in that scan: its row is the original's again, with the
/// original's log when the scan can find it; once agy can be read, the row is as agy has it.
#[test]
fn a_favorite_taken_out_while_agy_cannot_be_read_leaves_its_original_in_the_index() {
    for case in ["degraded", "locked", "unreachable"] {
        let h = if case == "unreachable" { Home::gated() } else { Home::new() };
        let native = rich();
        let id = SessionId::agy(&native);
        let mut db = h.index("index.sqlite", &h.root());
        let live = row(&db, &native);
        let messages = db.messages(&id).unwrap();
        h.save(&db, &native).unwrap();
        h.scan(&mut db, &h.root());
        assert!(row(&db, &native).favorite, "{case}");

        let unreadable = h.unreadable(case);
        snapshot::remove(&h.root(), &id, &Trash::Dir(h.sb.tmp.path().join("trash"))).unwrap();
        let report = h.scan(&mut db, &h.root()).agy.unwrap();
        let kept = db.session(&id).unwrap();
        let kept_messages = db.messages(&id).unwrap();
        let state_matches = unreadable.state_is(&report.state);
        unreadable.undo();
        assert!(state_matches, "{case}: {:?}", report.state);
        let kept = kept.unwrap_or_else(|| panic!("{case}: the conversation is still in the index"));
        assert!(!kept.favorite, "{case}");
        match case {
            // agy's root cannot be listed: where its log is cannot be told yet
            "unreachable" => assert_eq!(kept.locator().agy_log(), None, "{case}"),
            _ => {
                assert_eq!(kept.locator().agy_log(), Some(h.log(&native).as_path()), "{case}: the original's log");
                assert_eq!(kept_messages, messages, "{case}: the original's text");
            }
        }

        h.scan(&mut db, &h.root());
        let back = row(&db, &native);
        assert_eq!((back.favorite, back.locator().agy_log()), (false, Some(h.log(&native).as_path())), "{case}");
        assert_eq!((back.title.as_deref(), back.user_msg_count), (live.title.as_deref(), live.user_msg_count), "{case}");
        assert_eq!(db.messages(&id).unwrap(), messages, "{case}");
        assert_eq!(text_count(&db, "parser", &id), text_count(&h.index(&format!("fresh-{case}.sqlite"), &h.root()), "parser", &id), "{case}");
    }
}

/// Without agy's root at all, the last copy taken out leaves no row: agy has no original.
#[test]
fn the_last_favorite_taken_out_without_agy_leaves_no_row() {
    let h = Home::new();
    let native = rich();
    let id = SessionId::agy(&native);
    let mut db = h.index("index.sqlite", &h.root());
    h.save(&db, &native).unwrap();
    fs::rename(h.agy.root(), h.sb.tmp.path().join("agy-away")).unwrap();
    let report = h.scan(&mut db, &h.root());
    assert_eq!(report.agy.unwrap().state, AgyState::NoRoot);
    assert!(row(&db, &native).favorite);
    snapshot::remove(&h.root(), &id, &Trash::Dir(h.sb.tmp.path().join("trash"))).unwrap();
    h.scan(&mut db, &h.root());
    assert!(db.session(&id).unwrap().is_none());
    assert!(db.messages(&id).unwrap().is_empty());
}

/// While agy cannot be read, what only the original can tell of a favorite (whether agy can resume
/// it, its conversation database, its status) is what the index last knew, not "agy deleted it";
/// a favorite made then is shown as one at once.
#[test]
fn favorites_while_agy_cannot_be_read_keep_what_agy_last_said() {
    let facts = |s: &SessionSummary| {
        let a = s.agy.as_ref().unwrap();
        (s.favorite, a.resume_blocker.clone(), a.has_conv_db, a.status.clone(), a.input_history)
    };
    for case in ["degraded", "locked", "unreachable"] {
        let h = if case == "unreachable" { Home::gated() } else { Home::new() };
        let mut db = h.index("index.sqlite", &h.root());
        h.save(&db, &plain()).unwrap();
        h.scan(&mut db, &h.root());
        let saved = facts(&row(&db, &plain()));
        assert!(saved.0 && saved.1 != Some(ResumeBlocker::Deleted) && saved.2, "{case}: {saved:?}");
        let new = (case != "unreachable").then(|| (facts(&row(&db, &rich())), h.save(&db, &rich())));

        let unreadable = h.unreadable(case);
        let report = h.scan(&mut db, &h.root()).agy.unwrap();
        let kept = facts(&row(&db, &plain()));
        let made = new.as_ref().map(|_| facts(&row(&db, &rich())));
        let state_matches = unreadable.state_is(&report.state);
        unreadable.undo();
        assert!(state_matches, "{case}: {:?}", report.state);
        assert_eq!(kept, saved, "{case}");
        if let (Some((live, saving)), Some(made)) = (new, made) {
            saving.unwrap();
            assert_eq!(made, (true, live.1, live.2, live.3, live.4), "{case}: made a favorite while agy could not be read");
        }
    }
}

/// F2: agy's ledger keeps recording a favorite's original as agy has it (as Codex's does): a title
/// agy gives it and a prompt its log gets after it was saved are in the ledger, while the favorite's
/// row stays the saved copy; once agy cleans it up and the last copy is taken out, the row agy's
/// ledger keeps has them. Each scan reads the original's log for it (`originals_read`).
#[test]
fn the_ledger_keeps_recording_a_favorites_original() {
    let h = Home::new();
    let native = plain();
    let id = SessionId::agy(&native);
    let mut db = h.index("index.sqlite", &h.root());
    let before = h.ledger(&db, &native).unwrap();
    h.save(&db, &native).unwrap();
    let report = h.scan(&mut db, &h.root());
    assert_eq!(h.ledger(&db, &native), Some(before.clone()), "saving a favorite is no new observation");
    assert_eq!(report.agy.unwrap().originals_read, 1);
    let saved = row(&db, &native);
    let messages = db.messages(&id).unwrap();

    append(&h.log(&native), "{\"step_index\":90,\"type\":\"USER_INPUT\",\"created_at\":\"2026-11-21T10:00:00Z\",\"content\":\"<USER_REQUEST>later words</USER_REQUEST>\"}\n");
    let conn = rusqlite::Connection::open(h.agy.summary_db()).unwrap();
    conn.execute("UPDATE conversation_summaries SET title = 'Renamed later', last_modified_time = '2026-11-21 10:00:00.000000+00:00' WHERE conversation_id = ?1", [&native]).unwrap();
    drop(conn);
    h.scan(&mut db, &h.root());
    let (title, prompts, updated) = h.ledger(&db, &native).unwrap();
    assert_eq!((title.as_deref(), prompts), (Some("Renamed later"), before.1 + 1));
    assert!(updated > before.2, "{updated} > {}", before.2);
    let favorite = row(&db, &native);
    assert_eq!((favorite.title.clone(), favorite.user_msg_count, favorite.last_prompt.clone()), (saved.title.clone(), saved.user_msg_count, saved.last_prompt.clone()), "the favorite is its copy");
    assert_eq!(db.messages(&id).unwrap(), messages);

    h.clean_up(&native);
    h.scan(&mut db, &h.root());
    snapshot::remove(&h.root(), &id, &Trash::Dir(h.sb.tmp.path().join("trash"))).unwrap();
    h.scan(&mut db, &h.root());
    let kept = row(&db, &native);
    assert_eq!((kept.favorite, kept.locator().carrier), (false, Carrier::History));
    assert_eq!((kept.title.as_deref(), kept.user_msg_count), (Some("Renamed later"), before.1 + 1), "what the ledger kept of the original");
}

/// A favorites folder that cannot be listed keeps the favorites found there, by whatever name it
/// is given; another such folder (a new favorites folder, which rebuilds the index) keeps none of
/// them: each row is its original again.
#[test]
fn an_unlisted_folder_keeps_only_its_own_favorites() {
    let h = Home::new();
    let native = rich();
    let mut db = h.index("index.sqlite", &h.root());
    h.save(&db, &native).unwrap();
    h.scan(&mut db, &h.root());
    let alias = h.sb.tmp.path().join("alias-to-favorites");
    std::os::unix::fs::symlink(h.root(), &alias).unwrap();
    mode(&h.root().join("agy"), 0o000);
    let by_alias = h.scan(&mut db, &alias);
    mode(&h.root().join("agy"), 0o755);
    assert!(by_alias.agy.unwrap().favorites_unread.is_some());
    assert!(row(&db, &native).favorite, "the same folder by another name");

    let other = h.sb.tmp.path().join("other-favorites");
    fs::create_dir_all(other.join("agy")).unwrap();
    mode(&other.join("agy"), 0o000);
    let elsewhere = h.indexer(&other).rebuild(&mut db, &mut |_| {});
    mode(&other.join("agy"), 0o755);
    assert!(elsewhere.unwrap().agy.unwrap().favorites_unread.is_some());
    let back = row(&db, &native);
    assert!(!back.favorite, "another folder's favorite");
    assert_eq!(back.locator().agy_log(), Some(h.log(&native).as_path()));
}

/// A rebuild that reads another agy root while the favorites folder cannot be listed keeps the
/// favorites (their packages may well be there) and drops the previous root's other rows.
#[test]
fn a_rebuild_of_another_agy_root_keeps_the_favorites_it_cannot_list() {
    let h = Home::new();
    let mut db = h.index("index.sqlite", &h.root());
    h.save(&db, &rich()).unwrap();
    h.scan(&mut db, &h.root());
    let other = Indexer::new(h.sb.claude.clone(), Some(ClaudeDir::new(h.root().join("claude"))))
        .with_agy(AgyDir::new(h.sb.tmp.path().join("other-agy"))).with_favorite_packages(h.root());
    mode(&h.root().join("agy"), 0o000);
    let rebuilt = other.rebuild(&mut db, &mut |_| {});
    mode(&h.root().join("agy"), 0o755);
    rebuilt.unwrap();
    assert!(row(&db, &rich()).favorite, "kept");
    assert!(db.session(&SessionId::agy(plain())).unwrap().is_none(), "the previous root's");
    other.scan(&mut db, &mut |_| {}).unwrap();
    assert!(row(&db, &rich()).favorite, "listed again");
}

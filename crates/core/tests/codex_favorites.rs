//! R3: durable, provider-scoped snapshots of Codex conversations.
mod common;

use std::{fs, path::{Path, PathBuf}};

use agent_session_core::{
    codex::{CodexDir, conversation::{read_conversation, read_transcript, read_transcript_turns}, snapshot},
    favorites::{self, Trash},
    index::{Db, Indexer},
    model::{ExportSource, Provider, SessionId, SessionSummary},
    search::{codex::search_thread, fts::{self, FtsQuery, FtsRoles}, regex::RegexOptions},
    transcript::TurnRange,
};
use common::*;

fn native(n: u32) -> String {
    format!("019a{n:04x}-c0de-7000-8000-{n:012x}")
}

struct Home {
    sandbox: Sandbox,
    codex: CodexDir,
}

impl Home {
    fn new() -> Self {
        let sandbox = sandbox();
        let codex = codex_copy("codex_history", &sandbox.tmp.path().join("codex"));
        Self { sandbox, codex }
    }

    fn root(&self) -> PathBuf { self.sandbox.fav_root() }

    fn package(&self, id: &SessionId) -> PathBuf { self.root().join("codex").join(id.native()) }

    fn scan(&self, db: &mut Db, root: &Path) {
        Indexer::new(self.sandbox.claude.clone(), Some(agent_session_core::claude::paths::ClaudeDir::new(root.join("claude"))))
            .with_codex(self.codex.clone())
            .with_codex_favorites(root.to_path_buf())
            .scan(db, &mut |_| {}).unwrap();
    }

    fn index(&self, root: &Path) -> Db {
        let mut db = Db::open_in_memory().unwrap();
        self.scan(&mut db, root);
        db
    }

    fn save(&self, db: &Db, id: &SessionId) -> anyhow::Result<()> {
        snapshot::save(&self.root(), &self.codex, &row(db, id), &db.list_sessions(&Default::default())?)
    }
}

fn row(db: &Db, id: &SessionId) -> SessionSummary { db.session(id).unwrap().unwrap() }

#[test]
fn staging_failure_and_existing_target_leave_no_partial_favorite_and_allow_retry() {
    let h = Home::new();
    let id = SessionId::codex(native(0x41));
    let db = h.index(&h.root());
    let source = row(&db, &id).file_path.unwrap();
    let expected = fs::read(&source).unwrap();
    let before = tree_snapshot(h.codex.root());

    // Make the destination a file (a directory cannot be created on this filesystem path).
    fs::write(h.root(), b"blocked").unwrap();
    assert!(h.save(&db, &id).is_err());
    assert!(!h.package(&id).exists());
    fs::remove_file(h.root()).unwrap();

    // A row pointing at a rollout that vanished must fail after starting the snapshot.
    fs::remove_file(&source).unwrap();
    assert!(h.save(&db, &id).is_err());
    assert!(!h.package(&id).exists());
    assert_eq!(fs::read_dir(h.root().join("codex/.staging")).unwrap().count(), 0);
    fs::write(&source, &expected).unwrap();

    let target = h.package(&id);
    fs::create_dir(&target).unwrap();
    assert!(h.save(&db, &id).is_err());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    fs::remove_dir(&target).unwrap();

    let sessions = db.list_sessions(&Default::default()).unwrap();
    let session = row(&db, &id);
    let root = h.root();
    let start = std::sync::Barrier::new(2);
    let save = || {
        start.wait();
        snapshot::save(&root, &h.codex, &session, &sessions)
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(save);
        let ours = save();
        assert_ne!(ours.is_ok(), other.join().unwrap().is_ok(), "only one writer publishes");
    });
    assert!(h.save(&db, &id).is_err());
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(target.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["version"], 1);
    assert_eq!(fs::read(target.join("rollout.jsonl")).unwrap(), expected);
    assert!(target.join("children").join(native(0x47)).join("conversation.json").is_file());
    assert_eq!(fs::read_dir(h.root().join("codex/.staging")).unwrap().count(), 0);
    assert_eq!(tree_snapshot(h.codex.root()).iter().map(|(p, n, _)| (p, n)).collect::<Vec<_>>(),
               before.iter().map(|(p, n, _)| (p, n)).collect::<Vec<_>>());
}

#[test]
fn favorites_with_the_same_native_id_migrate_and_trash_by_provider() {
    let h = Home::new();
    let id = SessionId::codex(native(0x41));
    let claude = SessionId::claude(id.native());
    let original = h.sandbox.transcript(ALPHA, id.native());
    fs::copy(h.sandbox.transcript(ALPHA, S1), &original).unwrap();
    let db = h.index(&h.root());
    h.save(&db, &id).unwrap();
    assert!(!row(&h.index(&h.root()), &claude).favorite);
    favorites::save(&h.root(), &original, ALPHA, &claude).unwrap();

    let new = h.sandbox.tmp.path().join("moved");
    let failed = favorites::migrate_with_commit(&h.root(), &new, &h.sandbox.claude, || anyhow::bail!("config write failed"));
    assert!(failed.is_err());
    assert!(h.package(&id).is_dir());
    assert!(row(&h.index(&h.root()), &claude).favorite);
    assert!(!new.join("codex").join(id.native()).exists());
    let report = favorites::migrate(&h.root(), &new, &h.sandbox.claude).unwrap();
    assert_eq!((report.moved, report.skipped), (2, 0));
    let mut reopened = h.index(&new);
    assert!(row(&reopened, &id).favorite);
    assert!(row(&reopened, &claude).favorite);
    assert_eq!(row(&reopened, &id).locator().snapshot().unwrap().path, new.join("codex").join(id.native()));

    let trash_dir = h.sandbox.tmp.path().join("trash");
    let trash = Trash::Dir(trash_dir.clone());
    assert!(snapshot::remove_generation(&new, &id, "replaced-generation", &trash).is_err());
    snapshot::remove(&new, &id, &trash).unwrap();
    h.scan(&mut reopened, &new);
    assert!(!row(&reopened, &id).favorite);
    assert!(row(&reopened, &claude).favorite);
    assert!(matches!(row(&reopened, &id).locator().export_source(), Some(ExportSource::Codex(v)) if v.snapshot.is_none()));
    let trashed = fs::read_dir(&trash_dir).unwrap().next().unwrap().unwrap().path();
    assert!(trashed.join(id.native()).join("manifest.json").is_file());

    h.save(&reopened, &id).unwrap();
    snapshot::save(&new, &h.codex, &row(&reopened, &id), &reopened.list_sessions(&Default::default()).unwrap()).unwrap();
    let conflict = favorites::migrate(&h.root(), &new, &h.sandbox.claude).unwrap();
    assert_eq!((conflict.moved, conflict.skipped), (0, 1));
    assert!(h.package(&id).is_dir());
    favorites::remove(&new, ALPHA, &claude, &trash).unwrap();
    h.scan(&mut reopened, &new);
    assert!(row(&reopened, &id).favorite);
    assert!(!row(&reopened, &claude).favorite);
}

#[test]
fn a_fork_favorite_keeps_the_same_cards_search_addresses_and_export_without_codex() {
    let h = Home::new();
    let id = SessionId::codex(native(0x42));
    let db = h.index(&h.root());
    let original = row(&db, &id);
    let view = original.history_view().unwrap();
    let before = read_conversation(&h.codex, &view, None).unwrap();
    assert!(before.codex.as_ref().unwrap().own_from > 0);
    let full = read_transcript(&h.codex, &view).unwrap().text;
    let range = TurnRange { first: 1, last: Some(1) };
    let first = read_transcript_turns(&h.codex, &view, range).unwrap().text;
    assert_ne!(full, first);
    let fts_query = FtsQuery {
        text: "解析器".into(), roles: FtsRoles::both(), project: None, since_ms: None,
        sessions: Some([id.clone()].into_iter().collect()), provider: Some(Provider::Codex), limit: 10,
    };
    let fts_before = fts::search_sessions(&db, &fts_query).unwrap();
    assert!(!fts_before.is_empty());
    let opts = RegexOptions { roles: agent_session_core::search::regex::RoleSet { user: true, assistant: true, tool: true }, ..Default::default() };
    let regex_before = search_thread(&h.codex, &view, "解析器|contents of", &opts).unwrap();
    assert!(regex_before.count > 2);
    h.save(&db, &id).unwrap();
    fs::rename(h.codex.root(), h.sandbox.tmp.path().join("removed-codex")).unwrap();

    let mut fresh = h.index(&h.root());
    let saved = row(&fresh, &id);
    let locator = saved.locator();
    assert!(saved.favorite);
    assert_eq!(saved.display_title(), original.display_title());
    assert_eq!(saved.project_path, original.project_path);
    assert_eq!(saved.user_msg_count, original.user_msg_count);
    assert!(locator.can_export() && locator.can_reveal());
    assert_eq!(locator.resumable(), agent_session_core::model::Resumable::No);
    let Some(ExportSource::Codex(frozen)) = locator.export_source() else { panic!("no export source") };
    assert_eq!(locator.reveal_path(), Some(h.package(&id).as_path()));
    assert_eq!(format!("{:?}", read_conversation(&h.codex, &frozen, None).unwrap()), format!("{before:?}"));
    assert_eq!(read_transcript(&h.codex, &frozen).unwrap().text, full);
    assert_eq!(read_transcript_turns(&h.codex, &frozen, range).unwrap().text, first);
    let fts_after = fts::search_sessions(&fresh, &fts_query).unwrap();
    assert_eq!((&fts_after[0].first_at, fts_after[0].count), (&fts_before[0].first_at, fts_before[0].count));
    let regex_after = search_thread(&h.codex, &frozen, "解析器|contents of", &opts).unwrap();
    assert_eq!(regex_after, regex_before);
    let unsupported = SessionId::codex(native(0x48));
    assert!(!row(&db, &unsupported).locator().can_export());
    assert!(row(&db, &unsupported).locator().export_source().is_none());

    snapshot::remove(&h.root(), &id, &Trash::Dir(h.sandbox.tmp.path().join("trash"))).unwrap();
    h.scan(&mut fresh, &h.root());
    assert!(fresh.session(&id).unwrap().is_none());
    assert!(fts::search_sessions(&fresh, &fts_query).unwrap().is_empty());
}

#[test]
fn asm_moves_codex_packages_but_favorite_commands_still_see_only_claude() {
    let h = Home::new();
    let id = SessionId::codex(native(0x41));
    let db = h.index(&h.root());
    h.save(&db, &id).unwrap();
    let asm = || {
        let mut cmd = assert_cmd::Command::new(env!("CARGO_BIN_EXE_asm"));
        cmd.env("ASM_CLAUDE_DIR", h.sandbox.root()).env("ASM_DB", h.sandbox.db_path())
            .env("ASM_CODEX_DIR", h.codex.root()).env_remove("CODEX_SQLITE_HOME")
            .env_remove("ASM_FAVORITES_DIR").env("ASM_TRASH_DIR", h.sandbox.tmp.path().join("trash"));
        cmd
    };
    for name in ["favorite", "unfavorite"] {
        asm().args([name, id.native()]).assert().failure();
        assert!(h.package(&id).is_dir());
    }
    let new = h.sandbox.tmp.path().join("shared-new");
    asm().arg("favorites-dir").arg(&new).assert().success().stdout(predicates::str::contains("moved 1, skipped 0"));
    assert!(new.join("codex").join(id.native()).join("manifest.json").is_file());
    asm().args(["list", "alpha", "--favorites"]).assert().success().stdout(predicates::str::contains("(0 sessions, 0 with transcript)"));
}

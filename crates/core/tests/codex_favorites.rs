//! R3: durable, provider-scoped snapshots of Codex conversations.
mod common;

use std::{fs, path::{Path, PathBuf}};

use agent_session_core::{
    codex::{CodexDir, conversation::{read_conversation, read_transcript, read_transcript_turns}, snapshot},
    favorites::{self, Trash},
    index::{Db, Indexer, ScanReport},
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

    fn scan(&self, db: &mut Db, root: &Path) -> ScanReport {
        Indexer::new(self.sandbox.claude.clone(), Some(agent_session_core::claude::paths::ClaudeDir::new(root.join("claude"))))
            .with_codex(self.codex.clone())
            .with_favorite_packages(root.to_path_buf())
            .scan(db, &mut |_| {}).unwrap()
    }

    fn index(&self, root: &Path) -> Db {
        let mut db = Db::open_in_memory().unwrap();
        self.scan(&mut db, root);
        db
    }

    fn save(&self, db: &Db, id: &SessionId) -> anyhow::Result<()> {
        snapshot::save(&self.root(), &self.codex, &row(db, id), &db.list_sessions(&Default::default())?)
    }

    fn asm(&self) -> assert_cmd::Command {
        let mut cmd = assert_cmd::Command::new(env!("CARGO_BIN_EXE_asm"));
        cmd.env("ASM_CLAUDE_DIR", self.sandbox.root()).env("ASM_DB", self.sandbox.db_path())
            .env("ASM_CODEX_DIR", self.codex.root()).env("ASM_AGY_DIR", NO_AGY).env_remove("CODEX_SQLITE_HOME")
            .env_remove("ASM_FAVORITES_DIR").env("ASM_TRASH_DIR", self.sandbox.tmp.path().join("trash"))
            .env_remove("CLAUDE_CODE_SESSION_ID").env_remove("CODEX_THREAD_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID").env_remove("ANTIGRAVITY_APP_DATA_DIR");
        cmd
    }

    fn retire_original(&self, db: &Db, id: &SessionId) {
        let rollout = row(db, id).file_path.unwrap();
        fs::rename(rollout, self.sandbox.tmp.path().join(id.native())).unwrap();
        let state = rusqlite::Connection::open(self.codex.root().join("state_5.sqlite")).unwrap();
        state.execute("DELETE FROM threads WHERE id = ?1", [id.native()]).unwrap();
        self.remove_history(id);
    }

    fn remove_history(&self, id: &SessionId) {
        let history = rusqlite::Connection::open(self.codex.root().join("thread_history_1.sqlite")).unwrap();
        for table in ["thread_items", "thread_turns", "thread_history_projection_state"] {
            history.execute(&format!("DELETE FROM {table} WHERE thread_id = ?1"), [id.native()]).unwrap();
        }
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
    assert_eq!(row(&reopened, &id).locator().snapshot().unwrap().path, new.canonicalize().unwrap().join("codex").join(id.native()));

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
    assert_eq!(locator.reveal_path(), Some(h.package(&id).canonicalize().unwrap().as_path()));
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
fn asm_favorites_and_moves_codex_packages_while_legacy_list_stays_claude_only() {
    let h = Home::new();
    let id = SessionId::codex(native(0x41));
    h.asm().args(["favorite", id.native()]).assert().success();
    h.asm().args(["unfavorite", id.native(), "--provider", "claude"]).assert().failure();
    assert!(h.package(&id).is_dir());
    let new = h.sandbox.tmp.path().join("shared-new");
    h.asm().arg("favorites-dir").arg(&new).assert().success().stdout(predicates::str::contains("moved 1, skipped 0"));
    assert!(new.join("codex").join(id.native()).join("manifest.json").is_file());
    h.asm().args(["list", "alpha", "--favorites"]).assert().success().stdout(predicates::str::contains("(0 sessions, 0 with transcript)"));
    h.asm().args(["unfavorite", id.native()]).assert().success();
    assert!(!new.join("codex").join(id.native()).exists());
}

#[test]
fn a_parent_favorite_keeps_an_existing_child_favorite_after_the_child_original_is_removed() {
    let h = Home::new();
    let parent = SessionId::codex(native(0x41));
    let child = SessionId::codex(native(0x47));
    let grandchild = SessionId::codex(native(0x49));
    let state = rusqlite::Connection::open(h.codex.root().join("state_5.sqlite")).unwrap();
    state.execute("INSERT INTO thread_spawn_edges VALUES (?1, ?2, 'open')", [child.native(), grandchild.native()]).unwrap();
    drop(state);
    let mut db = h.index(&h.root());
    h.save(&db, &child).unwrap();
    let rollout = fs::read(h.package(&child).join("rollout.jsonl")).unwrap();
    let grandchild_path = h.package(&child).join("children").join(grandchild.native());
    let grandchild_body = fs::read(grandchild_path.join("conversation.json")).unwrap();
    let grandchild_rollout = fs::read(grandchild_path.join("rollout.jsonl")).unwrap();
    h.retire_original(&db, &child);
    h.retire_original(&db, &grandchild);
    h.scan(&mut db, &h.root());
    let child_row = row(&db, &child);
    assert!(child_row.favorite);
    assert!(child_row.locator().original_file().is_none());
    let mut view = child_row.history_view().unwrap();
    let body = read_transcript(&h.codex, &view).unwrap().text;
    assert!(!body.is_empty());

    h.save(&db, &parent).unwrap();
    snapshot::remove(&h.root(), &child, &Trash::Dir(h.sandbox.tmp.path().join("trash"))).unwrap();
    assert!(!h.package(&child).exists());
    let parent_package = h.package(&parent);
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(parent_package.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["children"], serde_json::json!([child.native(), grandchild.native()]));
    let nested = parent_package.join("children").join(child.native());
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(nested.join("manifest.json")).unwrap()).unwrap();
    let identity: SessionId = serde_json::from_value(manifest["summary"]["id"].clone()).unwrap();
    assert_eq!(identity, child);
    let saved = view.snapshot.as_mut().unwrap();
    saved.path = nested.clone();
    saved.generation = manifest["generation"].as_str().unwrap().to_string();
    assert_eq!(read_transcript(&h.codex, &view).unwrap().text, body);
    assert_eq!(fs::read(nested.join("rollout.jsonl")).unwrap(), rollout);
    let saved_grandchild = parent_package.join("children").join(grandchild.native());
    assert_eq!(fs::read(saved_grandchild.join("conversation.json")).unwrap(), grandchild_body);
    assert_eq!(fs::read(saved_grandchild.join("rollout.jsonl")).unwrap(), grandchild_rollout);
}

#[test]
fn favorites_dir_skips_valid_duplicates_and_rejects_invalid_codex_destinations() {
    let h = Home::new();
    let parent = SessionId::codex(native(0x41));
    let child = SessionId::codex(native(0x47));
    let db = h.index(&h.root());
    h.save(&db, &parent).unwrap();
    h.save(&db, &child).unwrap();
    let before = tree_snapshot(&h.root());
    for kind in ["empty", "file", "wrong-id", "invalid-body", "missing-rollout", "missing-child"] {
        let new = h.sandbox.tmp.path().join(kind);
        let target = new.join("codex").join(if kind == "missing-child" { parent.native() } else { child.native() });
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        match kind {
            "empty" => fs::create_dir(&target).unwrap(),
            "file" => fs::write(&target, b"legacy file").unwrap(),
            "wrong-id" => copy_tree(&h.package(&parent), &target),
            "invalid-body" => {
                copy_tree(&h.package(&child), &target);
                fs::write(target.join("conversation.json"), b"corrupt body").unwrap();
            }
            "missing-rollout" => {
                copy_tree(&h.package(&child), &target);
                fs::remove_file(target.join("rollout.jsonl")).unwrap();
            }
            "missing-child" => {
                copy_tree(&h.package(&parent), &target);
                fs::remove_dir_all(target.join("children").join(child.native())).unwrap();
            }
            _ => unreachable!(),
        }
        let occupied = tree_snapshot(&new);
        h.asm().arg("favorites-dir").arg(&new).assert().failure()
            .stderr(predicates::str::contains(target.to_string_lossy().as_ref()));
        assert!(target.exists(), "keep the {kind} destination");
        assert_eq!(tree_snapshot(&new), occupied);
        assert_eq!(tree_snapshot(&h.root()), before);
        h.asm().arg("favorites-dir").assert().success().stdout(format!("{}\n", h.root().display()));
    }

    let new = h.sandbox.tmp.path().join("duplicates");
    let target = new.join("codex").join(parent.native());
    copy_tree(&h.package(&parent), &target);
    let duplicate = tree_snapshot(&target);
    h.asm().arg("favorites-dir").arg(&new).assert().success().stdout(predicates::str::contains("moved 1, skipped 1"));
    h.asm().arg("favorites-dir").assert().success().stdout(format!("{}\n", new.canonicalize().unwrap().display()));
    assert_eq!(tree_snapshot(&target), duplicate);
    assert!(h.package(&parent).is_dir());
    assert!(!h.package(&child).exists());
    assert!(new.join("codex").join(child.native()).is_dir());
}

#[test]
fn a_legacy_codex_file_in_the_favorites_root_does_not_block_a_claude_index() {
    let h = Home::new();
    let blocked = h.root().join("codex");
    fs::create_dir(&h.root()).unwrap();
    fs::write(&blocked, b"legacy file").unwrap();
    h.asm().env("ASM_CODEX_DIR", NO_CODEX).arg("index").assert().success()
        .stdout(predicates::str::contains("8 sessions, 18 messages"));
    assert_eq!(fs::read(&blocked).unwrap(), b"legacy file");
}

#[test]
fn a_failed_favorites_listing_preserves_indexed_snapshots_until_a_successful_listing() {
    let h = Home::new();
    let live = SessionId::codex(native(0x41));
    let removed = SessionId::codex(native(0x47));
    let mut db = h.index(&h.root());
    h.save(&db, &live).unwrap();
    h.save(&db, &removed).unwrap();
    h.retire_original(&db, &removed);
    h.scan(&mut db, &h.root());
    let saved = [&live, &removed].map(|id| (row(&db, id), db.messages(id).unwrap()));
    assert!(saved.iter().all(|(row, messages)| row.favorite && !messages.is_empty()));
    let mut rebuilt = h.index(&h.root());
    let other_home = Indexer::new(h.sandbox.claude.clone(), None)
        .with_codex(CodexDir::new(h.sandbox.tmp.path().join("other-codex")))
        .with_favorite_packages(h.root());

    let packages = h.root().join("codex");
    let offline = h.sandbox.tmp.path().join("offline");
    fs::rename(&packages, &offline).unwrap();
    fs::write(&packages, b"legacy file").unwrap();
    let alias = h.sandbox.tmp.path().join("alias-to-favorites");
    std::os::unix::fs::symlink(h.root(), &alias).unwrap();
    let report = h.scan(&mut db, &alias).codex.unwrap();
    assert!(report.conversations.unread.unwrap().contains(packages.canonicalize().unwrap().to_str().unwrap()));
    for (session, messages) in &saved {
        assert_eq!(&row(&db, &session.id), session);
        assert_eq!(&db.messages(&session.id).unwrap(), messages);
    }
    assert_eq!(fs::read(&packages).unwrap(), b"legacy file");
    other_home.rebuild(&mut rebuilt, &mut |_| {}).unwrap();
    assert!(row(&rebuilt, &removed).favorite);
    assert!(rebuilt.session(&SessionId::codex(native(0x43))).unwrap().is_none());

    fs::rename(&packages, h.sandbox.tmp.path().join("legacy")).unwrap();
    fs::rename(offline, &packages).unwrap();
    other_home.scan(&mut rebuilt, &mut |_| {}).unwrap();
    for (session, messages) in &saved {
        assert!(row(&rebuilt, &session.id).favorite);
        assert_eq!(&rebuilt.messages(&session.id).unwrap(), messages);
    }
    let trash = Trash::Dir(h.sandbox.tmp.path().join("trash"));
    snapshot::remove(&h.root(), &live, &trash).unwrap();
    snapshot::remove(&h.root(), &removed, &trash).unwrap();
    h.scan(&mut db, &h.root());
    assert!(!row(&db, &live).favorite);
    assert!(db.session(&removed).unwrap().is_none());
    assert!(db.messages(&removed).unwrap().is_empty());
}

#[test]
fn rebuilding_with_an_unreadable_new_favorites_root_forgets_the_previous_roots_snapshot() {
    let h = Home::new();
    let id = SessionId::codex(native(0x41));
    h.save(&h.index(&h.root()), &id).unwrap();
    let absent = CodexDir::new(h.sandbox.tmp.path().join("absent-codex"));
    let new = h.sandbox.tmp.path().join("new-root");
    fs::create_dir(&new).unwrap();
    fs::write(new.join("codex"), b"legacy file").unwrap();
    let term = "解析器";
    let query = FtsQuery {
        text: term.into(), roles: FtsRoles::both(), project: None, since_ms: None,
        sessions: Some([id.clone()].into_iter().collect()), provider: Some(Provider::Codex), limit: 10,
    };
    let opts = RegexOptions { roles: agent_session_core::search::regex::RoleSet { user: true, assistant: true, tool: false }, ..Default::default() };
    let availability = |db_path: &Path| {
        let db = Db::open(db_path).unwrap();
        let session = db.session(&id).unwrap();
        let indexed = fts::search_sessions(&db, &query).unwrap().len();
        let regex_hits = session.as_ref().and_then(SessionSummary::history_view)
            .map_or(0, |view| search_thread(&absent, &view, term, &opts).unwrap().count);
        let exported = session.as_ref().and_then(|s| s.locator().export_source()).is_some_and(|source| {
            let ExportSource::Codex(view) = source else { unreachable!() };
            read_transcript(&absent, &view).unwrap().text.contains(term)
        });
        (session.is_some(), indexed, regex_hits, exported)
    };

    for via_config in [false, true] {
        let db_path = h.sandbox.db_path().with_file_name(format!("switch-{via_config}.sqlite"));
        let asm = |root: &Path| {
            let mut cmd = h.asm();
            cmd.env("ASM_CODEX_DIR", absent.root()).env("ASM_DB", &db_path);
            if via_config {
                let config = serde_json::json!({"favorites_dir": root});
                fs::write(db_path.with_file_name("config.json"), config.to_string()).unwrap();
            } else {
                cmd.env("ASM_FAVORITES_DIR", root);
            }
            cmd
        };
        asm(&h.root()).arg("index").assert().success();
        let before = availability(&db_path);
        assert!(before.0 && before.1 == 1 && before.2 > 0 && before.3, "{before:?}");
        asm(&new).args(["index", "--rebuild"]).assert().success();
        let rebuilt = availability(&db_path);
        asm(&new).arg("index").assert().success();
        let incremented = availability(&db_path);
        assert_eq!([rebuilt, incremented], [(false, 0, 0, false); 2]);
    }
    assert!(h.package(&id).join("conversation.json").is_file());
}

#[test]
fn favorites_dir_migrates_claude_past_a_legacy_codex_file_but_not_an_unreadable_directory() {
    let h = Home::new();
    let asm = || {
        let mut cmd = h.asm();
        cmd.env("ASM_CODEX_DIR", NO_CODEX);
        cmd
    };
    let new = h.sandbox.tmp.path().join("moved-claude");
    let blocked = h.root().join("codex");
    asm().args(["favorite", S1]).assert().success();
    let relative = Path::new("claude/projects").join(ALPHA).join(format!("{S1}.jsonl"));
    let source = h.root().join(&relative);
    let bytes = fs::read(&source).unwrap();

    // A loop fails to enumerate even when the tests run with elevated permissions.
    std::os::unix::fs::symlink("codex", &blocked).unwrap();
    asm().arg("favorites-dir").arg(&new).assert().failure()
        .stderr(predicates::str::contains(blocked.to_string_lossy().as_ref()));
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert!(!new.join(&relative).exists());
    asm().arg("favorites-dir").assert().success().stdout(format!("{}\n", h.root().display()));

    fs::remove_file(&blocked).unwrap();
    fs::write(&blocked, b"legacy file").unwrap();
    let legacy = fs::metadata(&blocked).unwrap().modified().unwrap();
    asm().arg("favorites-dir").arg(&new).assert().success()
        .stdout(predicates::str::contains("moved 1, skipped 0"));
    asm().arg("favorites-dir").assert().success().stdout(format!("{}\n", new.canonicalize().unwrap().display()));
    assert!(!source.exists());
    assert_eq!(fs::read(new.join(relative)).unwrap(), bytes);
    assert_eq!(fs::read(&blocked).unwrap(), b"legacy file");
    assert_eq!(fs::metadata(&blocked).unwrap().modified().unwrap(), legacy);
}

#[test]
fn a_same_generation_duplicate_must_keep_the_source_child_body_when_it_had_one() {
    for with_body in [true, false] {
        let h = Home::new();
        let parent = SessionId::codex(native(0x41));
        let child = SessionId::codex(native(0x47));
        if !with_body {
            h.remove_history(&child);
        }
        h.save(&h.index(&h.root()), &parent).unwrap();
        let new = h.sandbox.tmp.path().join("duplicate");
        let target = new.join("codex").join(parent.native());
        copy_tree(&h.package(&parent), &target);
        let child_package = target.join("children").join(child.native());
        let body = child_package.join("conversation.json");
        assert_eq!(body.is_file(), with_body);
        assert!(child_package.join("rollout.jsonl").is_file());
        if with_body {
            fs::remove_file(&body).unwrap();
        }
        let original = tree_snapshot(&h.root());
        let copy = tree_snapshot(&new);
        let result = h.asm().arg("favorites-dir").arg(&new).assert();
        let installed = if with_body {
            result.failure().stderr(predicates::str::contains(target.to_string_lossy().as_ref()));
            h.root()
        } else {
            result.success().stdout(predicates::str::contains("moved 0, skipped 1"));
            new.canonicalize().unwrap()
        };
        assert_eq!(tree_snapshot(&h.root()), original);
        assert_eq!(tree_snapshot(&new), copy);
        h.asm().arg("favorites-dir").assert().success().stdout(format!("{}\n", installed.display()));
    }
}

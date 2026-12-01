//! Shared helpers for the behavior tests: a throw-away copy of the fixture `~/.claude` tree with
//! deterministic mtimes, so `updated` timestamps and sizes are stable.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use agent_session_core::claude::paths::ClaudeDir;
use tempfile::TempDir;

pub const S1: &str = "11111111-aaaa-4bbb-8ccc-000000000001";
pub const S2: &str = "22222222-aaaa-4bbb-8ccc-000000000002";
pub const S3: &str = "33333333-aaaa-4bbb-8ccc-000000000003";
pub const S4: &str = "44444444-aaaa-4bbb-8ccc-000000000004";
pub const S5: &str = "55555555-aaaa-4bbb-8ccc-000000000005";
pub const S6: &str = "66666666-aaaa-4bbb-8ccc-000000000006";

pub const ALPHA: &str = "-Users-me-Code-alpha";
pub const BETA: &str = "-Users-me-Code-beta";
pub const GAMMA: &str = "-Users-me-Code-gamma";

/// Transcript mtimes (unix ms, UTC) applied to the sandbox copy.
pub const MTIME_S1: i64 = 1788_274_800_000; // 2026-09-01T15:00:00Z
pub const MTIME_S2: i64 = 1788_627_630_000; // 2026-09-05T17:00:30Z
pub const MTIME_S3: i64 = 1789_027_200_000; // 2026-09-10T08:00:00Z
pub const MTIME_S5: i64 = 1788_408_000_000; // 2026-09-03T04:00:00Z

pub fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude")
}

pub struct Sandbox {
    pub tmp: TempDir,
    pub claude: ClaudeDir,
}

impl Sandbox {
    pub fn root(&self) -> PathBuf {
        self.tmp.path().join("claude")
    }

    pub fn transcript(&self, project: &str, sid: &str) -> PathBuf {
        self.root().join("projects").join(project).join(format!("{sid}.jsonl"))
    }

    pub fn fav_root(&self) -> PathBuf { self.tmp.path().join("favorites") }

    pub fn db_path(&self) -> PathBuf {
        self.tmp.path().join("index.sqlite")
    }
}

pub fn sandbox() -> Sandbox {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("claude");
    copy_tree(&fixture_root(), &root);
    for (project, sid, mtime) in [
        (ALPHA, S1, MTIME_S1),
        (ALPHA, S2, MTIME_S2),
        (ALPHA, S5, MTIME_S5),
        (BETA, S3, MTIME_S3),
    ] {
        set_mtime(&root.join("projects").join(project).join(format!("{sid}.jsonl")), mtime);
    }
    let claude = ClaudeDir::new(root);
    Sandbox { tmp, claude }
}

/// A Codex home no machine has: what `asm` in a test reads (`ASM_CODEX_DIR`) instead of the real
/// `~/.codex`, finding no Codex threads.
pub const NO_CODEX: &str = "/nonexistent/asm-tests/codex";

/// An agy home no machine has: what `asm` in a test reads (`ASM_AGY_DIR`) instead of the real
/// `~/.gemini/antigravity-cli`, finding no agy conversations.
pub const NO_AGY: &str = "/nonexistent/asm-tests/agy";

/// The fake `~/.gemini/antigravity-cli` trees (`gen_fixtures.py`): `agy` and `agy_minimal`.
pub fn agy_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// A copy of the fixture agy tree `name` at `to`, with `conversation_summaries.db` in WAL mode
/// and no `-wal` / `-shm` file, as agy leaves it when idle.
pub fn agy_copy(name: &str, to: &Path) -> agent_session_core::agy::AgyDir {
    copy_tree(&agy_fixture(name), to);
    let path = to.join("conversation_summaries.db");
    if path.exists() {
        let conn = rusqlite::Connection::open(&path).unwrap();
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0)).unwrap();
        assert_eq!(mode, "wal");
    }
    agent_session_core::agy::AgyDir::new(to)
}

/// The fake `~/.codex` trees (`gen_fixtures.py`): `codex` and the older layout `codex_minimal`.
pub fn codex_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// The placeholder the fixture's `rollout_path` values start with.
pub const CODEX_HOME_MARK: &str = "/CODEX_HOME";

/// A copy of the fixture Codex tree `name` at `to`, its rollout paths pointing into the copy and
/// its databases in WAL mode with no `-wal` / `-shm` file, as Codex leaves them when idle.
pub fn codex_copy(name: &str, to: &Path) -> agent_session_core::codex::CodexDir {
    copy_tree(&codex_fixture(name), to);
    for db in ["state_5.sqlite", "thread_history_1.sqlite"] {
        let path = to.join(db);
        if !path.exists() {
            continue;
        }
        let conn = rusqlite::Connection::open(&path).unwrap();
        if db.starts_with("state") {
            conn.execute("UPDATE threads SET rollout_path = replace(rollout_path, ?1, ?2)", [CODEX_HOME_MARK, &to.to_string_lossy()]).unwrap();
        }
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0)).unwrap();
        assert_eq!(mode, "wal");
    }
    agent_session_core::codex::CodexDir::new(to)
}

/// Every file under `root` (relative path, size, mtime), leaving out SQLite's `-wal` / `-shm`
/// files, which a read-only connection may create: what a scan must never change.
pub fn tree_snapshot(root: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            if meta.is_dir() {
                stack.push(entry.path());
            } else if !name.ends_with("-wal") && !name.ends_with("-shm") {
                let rel = entry.path().strip_prefix(root).unwrap().to_string_lossy().into_owned();
                out.push((rel, meta.len(), meta.modified().unwrap()));
            }
        }
    }
    out.sort();
    out
}

pub fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

pub fn set_mtime(path: &Path, unix_ms: i64) {
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(UNIX_EPOCH + Duration::from_millis(unix_ms as u64)).unwrap();
}

pub fn append(path: &Path, text: &str) {
    use std::io::Write;
    let mut f = fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

pub fn strip_ansi(s: &str) -> String {
    let re = regex::Regex::new("\x1b\\[[0-9;]*m").unwrap();
    re.replace_all(s, "").into_owned()
}

/// What `read_responses` and `read_sessions` touch of an index the installed 1.0 built (schema
/// version 9): sessions keyed by bare id, projects keyed by the encoded directory name.
pub const SCHEMA_9_SUBSET: &str = "
    CREATE TABLE projects (id INTEGER PRIMARY KEY, encoded_dir TEXT NOT NULL UNIQUE, path TEXT, agent TEXT NOT NULL DEFAULT 'claude-code');
    CREATE TABLE sessions (id TEXT PRIMARY KEY, id_known INTEGER NOT NULL DEFAULT 1, project_id INTEGER NOT NULL REFERENCES projects(id),
        file_path TEXT, source TEXT NOT NULL DEFAULT 'transcript', transcript_missing INTEGER NOT NULL DEFAULT 0, title TEXT,
        first_prompt TEXT NOT NULL DEFAULT '', entrypoint TEXT, is_background INTEGER NOT NULL DEFAULT 0, started_at INTEGER,
        updated_at INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE api_usage (session_id TEXT NOT NULL, agent TEXT NOT NULL DEFAULT '', msg_id TEXT NOT NULL, model TEXT NOT NULL,
        ts INTEGER NOT NULL, input INTEGER NOT NULL, cache_write_5m INTEGER NOT NULL, cache_write_1h INTEGER NOT NULL,
        cache_read INTEGER NOT NULL, output INTEGER NOT NULL, web_search INTEGER NOT NULL, fast INTEGER NOT NULL DEFAULT 0,
        cost_usd REAL, PRIMARY KEY (session_id, agent, msg_id)) WITHOUT ROWID;
    PRAGMA user_version = 9;";

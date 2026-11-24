//! Codex's SQLite databases, through read-only connections that never wait long: the state
//! database (`state_<n>.sqlite`: `threads`, `thread_spawn_edges`) and the thread history database
//! (`thread_history_<n>.sqlite`), of which only the thread ids are read here (its turns and
//! items: `codex::history`).
//!
//! Reading rules (probe `kb/sessions/2026-11-23-cdx-p1-probe.md`): only the top-level regular
//! files named `<prefix>_<n>.sqlite` count, the highest `n` wins; open with
//! `SQLITE_OPEN_READ_ONLY` and a short busy timeout. Only when that fails for another reason than
//! a lock, in a directory this process cannot write (where a WAL database cannot get its `-shm`
//! file, so nobody is writing it through SQLite), with no `-wal` file beside it and no rollback
//! journal holding a write to undo, is the file read as immutable. With a `-wal` file it is not:
//! what the log holds would be missed. With such a journal it is not: an immutable read ignores
//! the journal and takes the unfinished write's pages for the database's. Nor in a directory that
//! can be written: there a failed connection may mean a write in progress, which an immutable
//! read would see half done.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

/// How long a read waits for Codex's write lock.
const BUSY_TIMEOUT: Duration = Duration::from_millis(500);

/// The database `<prefix>_<n>.sqlite` with the highest `n` directly in `dir`: a regular file,
/// not a backup directory such as `state_5.sqlite_wal_migration_backup/`.
pub fn find_db(dir: &Path, prefix: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(n) = name.to_str().and_then(|n| n.strip_prefix(prefix)?.strip_prefix('_')?.strip_suffix(".sqlite")?.parse::<u64>().ok())
        else {
            continue;
        };
        if entry.file_type().is_ok_and(|t| t.is_file()) && best.as_ref().is_none_or(|(m, _)| n > *m) {
            best = Some((n, entry.path()));
        }
    }
    best.map(|(_, path)| path)
}

/// A read-only connection to a Codex database (see the module's reading rules).
pub fn open(path: &Path) -> Result<Connection> {
    match try_open(path, false) {
        Err(e)
            if !crate::index::is_busy(&e)
                && !writable(directory_of(path))
                && !suffixed(path, "-wal").exists()
                && !rollback_pending(path) =>
        {
            try_open(path, true).map_err(|again| again.context(format!("{e:#}")))
        }
        result => result,
    }
}

/// Whether a rollback journal beside the database at `path` holds a write to undo: its header
/// starts with the journal magic. A committed one is gone (`DELETE` mode), empty (`TRUNCATE`) or
/// has its header zeroed (`PERSIST`). One that cannot be read counts as holding a write.
fn rollback_pending(path: &Path) -> bool {
    use std::io::Read;
    const MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
    let mut journal = match std::fs::File::open(suffixed(path, "-journal")) {
        Ok(file) => file,
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    let mut head = [0u8; 8];
    match journal.read_exact(&mut head) {
        Ok(()) => head == MAGIC,
        Err(e) => e.kind() != std::io::ErrorKind::UnexpectedEof,
    }
}

fn directory_of(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// Whether this process may create files in `dir`.
#[cfg(unix)]
fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(dir) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
    // SAFETY: a NUL-terminated path that lives through the call
    unsafe { libc::access(dir.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable(dir: &Path) -> bool {
    std::fs::metadata(dir).is_ok_and(|m| !m.permissions().readonly())
}

fn try_open(path: &Path, immutable: bool) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI;
    let conn = match immutable {
        true => Connection::open_with_flags(immutable_uri(path), flags),
        false => Connection::open_with_flags(path, flags),
    }
    .with_context(|| format!("open {}", path.display()))?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())).with_context(|| format!("read {}", path.display()))?;
    Ok(conn)
}

/// `file:<path>?immutable=1`, the path percent-encoded where a URI needs it.
fn immutable_uri(path: &Path) -> String {
    let mut uri = String::from("file:");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => uri.push(b as char),
            _ => uri.push_str(&format!("%{b:02X}")),
        }
    }
    uri.push_str("?immutable=1");
    uri
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    s.into()
}

fn has_table(conn: &Connection, table: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", [table], |_| Ok(())).optional()?.is_some())
}

/// A row of `threads`, as far as its table has the columns (`StateRead::missing`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateThread {
    pub id: String,
    pub rollout_path: Option<String>,
    /// Unix ms: `created_at_ms`, else `created_at` (seconds).
    pub created_ms: Option<i64>,
    /// Unix ms of the client's last activity: `recency_at_ms`, else `recency_at`, else the
    /// `updated_at` pair. Unlike `updated_at`, archiving and unarchiving leave it alone.
    pub recency_ms: Option<i64>,
    /// Unix ms of `updated_at_ms`, else `updated_at`: archiving and resuming move it too.
    pub state_updated_ms: Option<i64>,
    pub source: Option<String>,
    pub model_provider: Option<String>,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub tokens_used: Option<u64>,
    pub archived: bool,
    pub git_sha: Option<String>,
    pub git_branch: Option<String>,
    pub git_origin_url: Option<String>,
    pub cli_version: Option<String>,
    pub first_user_message: Option<String>,
    pub agent_nickname: Option<String>,
    pub agent_role: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub agent_path: Option<String>,
    pub thread_source: Option<String>,
    pub name: Option<String>,
    pub originator: Option<String>,
}

/// What the state database holds of its threads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateRead {
    pub threads: Vec<StateThread>,
    /// (parent, child) of `thread_spawn_edges`.
    pub edges: Vec<(String, String)>,
    /// The columns of `COLUMNS` the table lacks (an older Codex).
    pub missing: BTreeSet<&'static str>,
}

/// The columns of `threads` read, in `StateThread`'s terms.
const COLUMNS: &[&str] = &[
    "id",
    "rollout_path",
    "created_at",
    "created_at_ms",
    "updated_at",
    "updated_at_ms",
    "recency_at",
    "recency_at_ms",
    "source",
    "model_provider",
    "cwd",
    "title",
    "tokens_used",
    "archived",
    "git_sha",
    "git_branch",
    "git_origin_url",
    "cli_version",
    "first_user_message",
    "agent_nickname",
    "agent_role",
    "model",
    "reasoning_effort",
    "agent_path",
    "thread_source",
    "name",
    "originator",
];

/// Every thread of the state database, with the columns its `threads` table has. `None` when it
/// is not a state database: no `threads` table with an `id`.
pub fn read_state(conn: &Connection) -> Result<Option<StateRead>> {
    if !has_table(conn, "threads")? {
        return Ok(None);
    }
    let have: HashSet<String> =
        conn.prepare("SELECT name FROM pragma_table_info('threads')")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    if !have.contains("id") {
        return Ok(None);
    }
    let missing: BTreeSet<&'static str> = COLUMNS.iter().copied().filter(|c| !have.contains(*c)).collect();
    let select: Vec<String> = COLUMNS.iter().map(|c| if missing.contains(c) { "NULL".to_string() } else { format!("\"{c}\"") }).collect();
    let sql = format!("SELECT {} FROM threads ORDER BY id", select.join(", "));
    let mut stmt = conn.prepare(&sql)?;
    let threads = stmt
        .query_map([], |r| {
            let values: Vec<Value> = (0..COLUMNS.len()).map(|i| r.get::<_, Value>(i)).collect::<rusqlite::Result<_>>()?;
            Ok(thread_of(&values))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let threads = threads.into_iter().filter(|t| !t.id.is_empty()).collect();
    Ok(Some(StateRead { threads, edges: read_edges(conn)?, missing }))
}

/// The (parent, child) pairs of `thread_spawn_edges`; none when the table, or a column of the two,
/// is missing (the threads are read all the same).
fn read_edges(conn: &Connection) -> Result<Vec<(String, String)>> {
    let have: HashSet<String> =
        conn.prepare("SELECT name FROM pragma_table_info('thread_spawn_edges')")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    if !have.contains("parent_thread_id") || !have.contains("child_thread_id") {
        return Ok(Vec::new());
    }
    let edges = conn
        .prepare("SELECT parent_thread_id, child_thread_id FROM thread_spawn_edges")?
        .query_map([], |r| Ok((text(&r.get(0)?).unwrap_or_default(), text(&r.get(1)?).unwrap_or_default())))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(edges)
}

fn thread_of(values: &[Value]) -> StateThread {
    let get = |name: &str| &values[COLUMNS.iter().position(|c| *c == name).unwrap()];
    let s = |name: &str| text(get(name));
    let n = |name: &str| int(get(name));
    // a time that is no date (0, or seconds past what milliseconds can hold) is not known
    let ms = |millis: &str, secs: &str| n(millis).and_then(super::date_ms).or_else(|| n(secs).and_then(super::date_ms_of_secs));
    let state_updated_ms = ms("updated_at_ms", "updated_at");
    StateThread {
        id: s("id").unwrap_or_default(),
        rollout_path: s("rollout_path"),
        created_ms: ms("created_at_ms", "created_at"),
        recency_ms: ms("recency_at_ms", "recency_at").or(state_updated_ms),
        state_updated_ms,
        source: s("source"),
        model_provider: s("model_provider"),
        cwd: s("cwd"),
        title: s("title"),
        tokens_used: n("tokens_used").map(|v| v.max(0) as u64),
        archived: n("archived").unwrap_or(0) != 0,
        git_sha: s("git_sha"),
        git_branch: s("git_branch"),
        git_origin_url: s("git_origin_url"),
        cli_version: s("cli_version"),
        first_user_message: s("first_user_message"),
        agent_nickname: s("agent_nickname"),
        agent_role: s("agent_role"),
        model: s("model"),
        reasoning_effort: s("reasoning_effort"),
        agent_path: s("agent_path"),
        thread_source: s("thread_source"),
        name: s("name"),
        originator: s("originator"),
    }
}

/// A column's text, whatever type SQLite kept it as.
fn text(v: &Value) -> Option<String> {
    match v {
        Value::Text(s) => Some(s.clone()),
        Value::Integer(n) => Some(n.to_string()),
        Value::Real(f) => Some(f.to_string()),
        Value::Blob(b) => Some(String::from_utf8_lossy(b).into_owned()),
        Value::Null => None,
    }
}

fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(n) => Some(*n),
        Value::Real(f) => Some(*f as i64),
        Value::Text(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The threads the thread history database has turns of; `None` when it has no `thread_turns`.
pub fn history_threads(conn: &Connection) -> Result<Option<HashSet<String>>> {
    if !has_table(conn, "thread_turns")? {
        return Ok(None);
    }
    // an id of another type is its text: one row does not fail the set
    let ids = conn
        .prepare("SELECT DISTINCT thread_id FROM thread_turns")?
        .query_map([], |r| Ok(text(&r.get::<_, Value>(0)?).unwrap_or_default()))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(ids))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A journal holds a write to undo once its header is SQLite's (written when the journal is
    /// synced, before the database file is changed); a committed one is gone, empty (`TRUNCATE`)
    /// or zeroed (`PERSIST`).
    #[test]
    fn a_journal_holds_a_write_to_undo_only_with_its_header() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("state_5.sqlite");
        let journal = tmp.path().join("state_5.sqlite-journal");
        assert!(!rollback_pending(&db), "none");
        std::fs::write(&journal, b"").unwrap();
        assert!(!rollback_pending(&db), "truncated");
        std::fs::write(&journal, [0u8; 512]).unwrap();
        assert!(!rollback_pending(&db), "zeroed");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("PRAGMA journal_mode = DELETE; CREATE TABLE t (x); PRAGMA cache_size = 10; PRAGMA cache_spill = 1; BEGIN;").unwrap();
        for _ in 0..300 {
            conn.execute("INSERT INTO t VALUES (randomblob(4000))", []).unwrap();
        }
        assert!(rollback_pending(&db), "a write that reached the database file");
        conn.execute_batch("ROLLBACK;").unwrap();
        assert!(!rollback_pending(&db), "rolled back");
    }

    #[test]
    fn the_highest_numbered_regular_file_is_the_database() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["state_4.sqlite", "state_12.sqlite", "state_x.sqlite", "logs_2.sqlite", "state_5.sqlite-wal"] {
            std::fs::write(tmp.path().join(name), b"").unwrap();
        }
        std::fs::create_dir(tmp.path().join("state_99.sqlite")).unwrap();
        assert_eq!(find_db(tmp.path(), "state"), Some(tmp.path().join("state_12.sqlite")));
        assert_eq!(find_db(tmp.path(), "thread_history"), None);
    }

    #[test]
    fn an_immutable_uri_encodes_what_a_uri_would_misread() {
        assert_eq!(immutable_uri(Path::new("/a b/c?d#e%f")), "file:/a%20b/c%3Fd%23e%25f?immutable=1");
    }
}

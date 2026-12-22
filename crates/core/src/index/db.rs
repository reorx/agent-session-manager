//! The SQLite index and its separate durable usage ledger, owned by one indexing thread.
//! Schema in `schema.sql`; a version mismatch or an unreadable index rebuilds only the index.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, TransactionBehavior, params};

use crate::agy::ledger::{AgyLedger, LedgerConversation, NewerAgyLedger, UsageBatch as AgyUsageBatch};
use crate::ledger::{self, Ledger, LedgerBatch, LedgerFailure, NewerVersion, ProviderBatches};
use crate::claude::paths::{agy_ledger_path, codex_ledger_path, ledger_path, legacy_index};
use crate::codex::ledger::{CodexLedger, LedgerThread, NewerCodexLedger, UsageBatch};
use crate::model::{
    AgySession, CodexThread, ItemAddress, MessageAt, MessageRow, ModelUsage, Origin, Provider, Role, SessionId, SessionSummary,
    SessionUsage, TextKind, Tokens, UNKNOWN_PROJECT, UsageRow,
};

/// Also bump this when a price in `pricing.rs` changes: stored costs are computed at index time.
/// Likewise when the parser derives something else from the same records (6: which user records
/// are prompts, brief decisions 24 and 25; 7: bill usage.iterations, including compaction).
/// 8: persist ordered cache facts, first response snapshots and replayed rebuilds.
// 9: drop persisted cache events; recompute results from changed main-file prefixes.
// 10: sessions keyed by provider and native id, projects by real path with name aliases.
// 11: Codex threads (codex_threads).
// 12: Codex conversations: messages.address and logical addresses, codex_history.
// 13: Codex items with an empty type column are indexed by their JSON's type; a mark keeps
//     each fork ancestor's part (counts, projection) instead of its projection alone.
// 14: Codex items and turns whose ordinal is no whole number (2.5) are left out.
// 15: a Codex turn without a row (or a whole ordinal) is placed at its first item of any type.
// 16: Codex rows keyed by their turn's place among the part's turns (tied ordinals: a placed
//     turn first), not by the turn's ordinal, so a turn's rows stay together.
// 17: Codex usage: codex_calls, codex_rollouts, sessions.usage_owner (index::codex_usage).
// 18: restart failed rollout resumes and exclude usage records belonging to another thread.
// 19: Codex API-equivalent pricing, usage groups and effective context windows.
// 20: Retained Codex subagent calls for visible owners.
// 21: Codex cache context boundaries in the rollout carry.
// 22: Codex thread rollbacks also reset the cache comparison baseline.
// 23: Antigravity CLI conversations (agy_sessions).
// 24: Antigravity CLI transcript prompt-count cache (size + mtime_ns) in agy_sessions.
// 25: an agy conversation without a transcript log counts its known first prompt (C11).
// 26: agy conversation logs read into messages (agy_transcripts); the log's turns, prompts and
//     tools make the row's facts.
// 27: agy usage: agy_calls, agy_original_marks, sessions.usage_owner of agy rows (index::agy_usage).
// 28: an agy token count past 2^40 is the field missing (agy_calls, messages): an index of 27 read
//     it as it was, so its logs are read again.
// 29: agy calls priced (pricing::agy_price: effort suffix off, Gemini's Standard rates), groups
//     split at each model's long-prompt threshold (pricing::agy_long_prompt).
// 30: reprice indexed Codex calls and session totals with GPT-6.3 Astra rates.
// 31: apply published prices and track the rates used by this index.
pub const SCHEMA_VERSION: i32 = 31;

/// Client, raw model id, and (for Codex) the recorded API provider.
pub type UsedModel = (Provider, String, Option<String>);
/// The `meta` key under which `Db::clear_all` keeps the Codex home the Codex rows it kept came
/// from, until the next scan that reads Codex settles them.
pub const CODEX_ROOT_BEFORE_REBUILD: &str = "codex_root_before_rebuild";
/// The `meta` key of how many times the index's Codex rows were written: a scan reads it before
/// it reads Codex's files and writes no Codex row if it changed by then (`index::codex`). Only
/// grows: `Db::clear_all` keeps it, and counts the rebuild.
pub const CODEX_VERSION: &str = "codex_version";
/// The `meta` key under which `Db::clear_all` keeps the agy root the agy rows it kept came from,
/// until the next scan that reads agy settles them.
pub const AGY_ROOT_BEFORE_REBUILD: &str = "agy_root_before_rebuild";
/// The `meta` key of how many times the index's agy rows were written (`index::agy`). Only grows:
/// `Db::clear_all` keeps it, and counts the rebuild.
pub const AGY_VERSION: &str = "agy_version";

/// What the index has of a Codex row besides its session columns (`codex_threads`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodexStored {
    pub fingerprint: String,
    pub thread: CodexThread,
    /// The rollout whose first line gave the facts; `None` until one was read.
    pub meta_path: Option<PathBuf>,
}

/// What the index has of an Antigravity CLI row besides its session columns (`agy_sessions`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgyStored {
    pub fingerprint: String,
    pub session: AgySession,
}

/// rusqlite's own default, kept for `Db::open`.
const DEFAULT_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const SCHEMA: &str = include_str!("schema.sql");

pub struct Db {
    pub(super) conn: Connection,
    path: Option<PathBuf>,
    ledger: RefCell<Option<Ledger>>,
    ledger_required: bool,
    pending: RefCell<ProviderBatches>,
    /// ASM's Codex ledger, opened the first time a scan of Codex needs it.
    codex_ledger: RefCell<CodexLedgerSlot>,
    /// ASM's Antigravity CLI ledger, opened the first time a scan of agy needs it.
    agy_ledger: RefCell<AgyLedgerSlot>,
    /// Codex usage this transaction recorded, for the Codex ledger (`index::codex_usage`).
    pub(super) codex_usage: RefCell<UsageBatch>,
    /// The Codex ledger was given what it lacked of the index's Codex calls since it was opened.
    pub(super) codex_reconciled: Cell<bool>,
    /// agy usage this transaction recorded, for the agy ledger (`index::agy_usage`).
    pub(super) agy_usage: RefCell<AgyUsageBatch>,
    /// The agy ledger was given what it lacked of the index's agy calls since it was opened.
    pub(super) agy_reconciled: Cell<bool>,
    /// How long the Codex/agy ledgers' connections wait for a lock: the index's.
    busy_timeout: Cell<std::time::Duration>,
}

enum CodexLedgerSlot {
    Unopened,
    /// A read-only connection, or a ledger of a newer version: not used.
    Off,
    Open(CodexLedger),
}

enum AgyLedgerSlot {
    Unopened,
    /// A read-only connection, or a ledger of a newer version: not used.
    Off,
    Open(AgyLedger),
}

/// True when `error` comes from SQLite finding the database locked by another connection
/// (`SQLITE_BUSY` / `SQLITE_LOCKED`), e.g. the CLI scanning while the app writes the index.
pub fn is_busy(error: &anyhow::Error) -> bool {
    has_sqlite_code(error, busy_code)
}

fn busy_code(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
}

/// The file is not an SQLite database, or a damaged one.
fn is_corrupt(error: &anyhow::Error) -> bool {
    error.downcast_ref::<LedgerFailure>().is_none()
        && has_sqlite_code(error, |code| matches!(code, ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt))
}

fn has_sqlite_code(error: &anyhow::Error, matches: impl Fn(ErrorCode) -> bool) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<rusqlite::Error>().and_then(rusqlite::Error::sqlite_error_code).is_some_and(&matches))
}

/// Per-file bookkeeping for incremental scans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexState {
    pub session_id: SessionId,
    /// Empty for a session transcript, else the subagent file stem (`session_id` is its parent).
    pub agent: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub inode: Option<u64>,
    /// Bytes parsed so far (always at a line boundary).
    pub indexed_offset: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectInfo {
    /// The real path, else the encoded directory name (see `SessionSummary::project_key`).
    pub key: String,
    pub path: Option<String>,
    pub session_count: usize,
    pub last_updated: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexStats {
    pub sessions: usize,
    pub history_only: usize,
    /// Text messages as counted before the index had kinds: no thinking rows, no rows of user
    /// records without text (images, documents). A user record with empty text is left out as
    /// well, which the old count included; real transcripts have none.
    pub messages: usize,
    pub projects: usize,
    pub files: usize,
    pub db_bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    /// The reference script's list order: first prompt time, newest first, no-prompt last.
    #[default]
    StartedDesc,
    UpdatedDesc,
}

#[derive(Clone, Debug, Default)]
pub struct ListFilter {
    /// Only this source's sessions (`None`: every source's).
    pub provider: Option<Provider>,
    pub favorites_only: bool,
    /// Only sessions in these Claude project directories (the reference script's projects).
    pub encoded_dirs: Option<Vec<String>>,
    /// Keep sessions with `updated_at >= since_ms`.
    pub since_ms: Option<i64>,
    /// Keep sessions with `updated_at < until_ms`.
    pub until_ms: Option<i64>,
    pub order: Order,
}

/// What `stats` counts as messages: no thinking rows, no user rows without text (records with only
/// images), as before text kinds were indexed. The expression is the one the index
/// `messages_counted` (schema.sql) stores, written the same way, so counting searches that index
/// only: `stats` runs before the app reports a finished scan, and user rows can carry long text in
/// overflow pages. A partial index with this condition is not enough: SQLite would still read the
/// rows to test it again. `?1`: only rows of this address type (`address_of`), all when NULL.
const COUNT_MESSAGES: &str =
    "SELECT count(*) FROM messages WHERE (kind <> 'thinking' AND NOT (role = 'user' AND text = '')) = 1 AND (?1 IS NULL OR address = ?1)";

/// The agy messages `stats` counts. `CROSS JOIN` starts from the few agy sessions via
/// `UNIQUE (provider, native_id)` instead of scanning every counted message in `messages_counted`;
/// writing the filter without `= 1` keeps SQLite on `messages_session_ts (session_id=?)` instead
/// of re-scanning `messages_counted` once per agy session.
const COUNT_AGY_MESSAGES: &str = "SELECT count(*) FROM sessions s CROSS JOIN messages m \
    WHERE m.session_id = s.id AND s.provider = 'agy' AND m.kind <> 'thinking' AND NOT (m.role = 'user' AND m.text = '')";

/// Where a `messages` row's text is, from its `address, turn_id, item_id, part` columns starting
/// at column `first` (also for the full-text search's first hit).
pub(crate) fn message_at(r: &Row, first: usize) -> rusqlite::Result<MessageAt> {
    Ok(match r.get::<_, String>(first)?.as_str() {
        "item" => MessageAt::Item(ItemAddress {
            turn_id: r.get::<_, Option<String>>(first + 1)?.unwrap_or_default(),
            item_id: r.get::<_, Option<String>>(first + 2)?.unwrap_or_default(),
            part: r.get::<_, Option<u32>>(first + 3)?.unwrap_or(0),
        }),
        _ => MessageAt::Offset,
    })
}

/// The address type of a source's message rows: Claude's are lines of a record file, Codex's
/// items of its thread history database.
fn address_of(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude | Provider::Agy => "offset",
        Provider::Codex => "item",
    }
}

/// The columns `row_to_session` reads, in its order, from `SESSION_FROM`.
const SESSION_COLUMNS: &str = "s.provider, s.native_id, s.id_known, p.key, s.encoded_dir, p.path, s.file_path, s.source, \
     s.transcript_missing, s.title, s.title_rank, s.first_prompt, s.last_prompt, s.last_message, s.started_at, s.updated_at, \
     s.git_branch, s.cwd, s.cc_version, s.entrypoint, s.permission_mode, s.is_background, \
     s.user_msg_count, s.assistant_msg_count, s.tool_use_count, s.subagent_count, s.file_size, \
     s.total_cost_usd, s.duration_ms, s.lines_added, s.lines_removed, s.pr_url, s.models, \
     s.cost_usd, s.tokens_in, s.tokens_out, s.tokens_cache_read, s.tokens_cache_write, s.unpriced_models, \
     s.context_tokens, s.context_peak, s.context_model, s.favorite, ct.data, s.usage_owner, s.codex_usage, s.codex_context_window, \
     CASE WHEN s.provider = 'codex' AND s.codex_usage IS NOT NULL THEN \
         EXISTS (SELECT 1 FROM codex_calls c WHERE c.session_id = s.id) ELSE 0 END, \
     agy.data";
/// The tables `SESSION_COLUMNS` are read from.
const SESSION_FROM: &str = "sessions s JOIN projects p ON p.id = s.project_id LEFT JOIN codex_threads ct ON ct.session_id = s.id LEFT JOIN agy_sessions agy ON agy.session_id = s.id";

impl Db {
    /// Open (or create) the index at `path`. A file that is not an SQLite database, or a damaged
    /// one, is deleted and recreated; an index of another schema version is emptied and rebuilt,
    /// so callers must rescan afterwards. Connections that open an index needing a build at the
    /// same time build it once: the first to take the write lock builds it, the others wait and
    /// find it built. One that waits longer than the busy timeout fails as busy and changes nothing.
    pub fn open(path: &Path) -> Result<Db> {
        Self::open_with(path, DEFAULT_BUSY_TIMEOUT)
    }

    /// `open`, waiting at most `busy_timeout` for another connection's lock, from the schema
    /// check on.
    pub fn open_with(path: &Path, busy_timeout: std::time::Duration) -> Result<Db> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        match Self::open_checked(path, busy_timeout) {
            // Nobody can use such a file. Every other failure (another process holding the lock,
            // a full disk, permissions) leaves the file alone: another process may be using it.
            Err(e) if is_corrupt(&e) => {
                remove_db_files(path);
                Self::open_checked(path, busy_timeout)
            }
            result => result,
        }
    }

    /// A second, query-only connection to an index another thread maintains (WAL lets it read
    /// while that thread writes). Never creates, repairs or migrates anything. The file itself is
    /// opened read-write: a `SQLITE_OPEN_READ_ONLY` connection cannot open a WAL database whose
    /// `-shm` file is gone (the last writer closed cleanly).
    pub fn open_read_only(path: &Path) -> Result<Db> {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags).with_context(|| format!("open {}", path.display()))?;
        conn.execute_batch(
            "PRAGMA query_only = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA mmap_size = 268435456;
             PRAGMA cache_size = -65536;",
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        Ok(Db {
            conn,
            path: Some(path.to_path_buf()),
            ledger: RefCell::new(None),
            ledger_required: false,
            pending: RefCell::default(),
            codex_ledger: RefCell::new(CodexLedgerSlot::Off),
            agy_ledger: RefCell::new(AgyLedgerSlot::Off),
            codex_usage: RefCell::default(),
            codex_reconciled: Cell::new(false),
            agy_usage: RefCell::default(),
            agy_reconciled: Cell::new(false),
            busy_timeout: Cell::new(std::time::Duration::from_secs(2)),
        })
    }

    pub fn open_in_memory() -> Result<Db> {
        let conn = Connection::open_in_memory()?;
        let mut db = Db {
            conn,
            path: None,
            ledger: RefCell::new(Some(Ledger::open_in_memory()?)),
            ledger_required: true,
            pending: RefCell::default(),
            codex_ledger: RefCell::new(CodexLedgerSlot::Unopened),
            agy_ledger: RefCell::new(AgyLedgerSlot::Unopened),
            codex_usage: RefCell::default(),
            codex_reconciled: Cell::new(false),
            agy_usage: RefCell::default(),
            agy_reconciled: Cell::new(false),
            busy_timeout: Cell::new(DEFAULT_BUSY_TIMEOUT),
        };
        db.configure()?;
        db.ensure_schema()?;
        Ok(db)
    }

    fn open_checked(path: &Path, busy_timeout: std::time::Duration) -> Result<Db> {
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        conn.busy_timeout(busy_timeout)?;
        let mut db = Db {
            conn,
            path: Some(path.to_path_buf()),
            ledger: RefCell::new(None),
            ledger_required: false,
            pending: RefCell::default(),
            codex_ledger: RefCell::new(CodexLedgerSlot::Unopened),
            agy_ledger: RefCell::new(AgyLedgerSlot::Unopened),
            codex_usage: RefCell::default(),
            codex_reconciled: Cell::new(false),
            agy_usage: RefCell::default(),
            agy_reconciled: Cell::new(false),
            busy_timeout: Cell::new(busy_timeout),
        };
        db.use_wal(busy_timeout).map_err(|e| match is_busy(&e) {
            true => e.context(format!("{}: another connection kept it locked", path.display())),
            // a read-only file, a full disk, an I/O error: report it as it is
            false => e.context(format!("open {}", path.display())),
        })?;
        db.configure()?;
        let ledger = match Ledger::open(&ledger_path(path)) {
            Ok(ledger) => Some(ledger),
            Err(e) if e.downcast_ref::<NewerVersion>().is_some() => { eprintln!("{e}"); None }
            Err(e) => return Err(e.context(LedgerFailure).context("open usage ledger")),
        };
        db.ledger_required = ledger.is_some();
        db.ledger.replace(ledger);
        db.ensure_schema()?;
        db.salvage_pending_legacy(busy_timeout);
        db.reconcile_ledger()?;
        Ok(db)
    }

    /// Switch the file to WAL (nothing to do once it is). Connections opening a new file at the
    /// same moment all try to; SQLite fails those that lose as busy at once instead of waiting
    /// (they would deadlock), so they wait here, as long as the busy timeout.
    fn use_wal(&self, busy_timeout: std::time::Duration) -> Result<()> {
        let started = std::time::Instant::now();
        loop {
            match self.conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0)) {
                Err(e) if e.sqlite_error_code().is_some_and(busy_code) && started.elapsed() < busy_timeout => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                result => return Ok(result.map(drop)?),
            }
        }
    }

    fn configure(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA mmap_size = 268435456;
             PRAGMA cache_size = -65536;
             PRAGMA foreign_keys = ON;",
        )?;
        Ok(())
    }

    /// Keep the index only if both its version and its schema are this build's. The version covers
    /// what the schema can't show (prices, parsing); comparing the schema catches a development
    /// build that stamped the current version on an older one.
    ///
    /// Several connections may find the index needs building at once (two `asm` started together
    /// on a new index, or the app and `asm` after a schema change). The build happens in one
    /// write transaction that looks again once it holds the lock, so the first one builds and the
    /// others find its build instead of dropping it halfway.
    fn ensure_schema(&mut self) -> Result<()> {
        let Some(why) = schema_mismatch(&self.conn)? else { return Ok(()) };
        let why = why.to_string();
        let path = self.path.as_deref().map_or_else(|| ":memory:".into(), |p| p.display().to_string());
        // dropping tables with foreign keys on deletes their rows one by one; the pragma is a
        // no-op inside a transaction
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        self.build_schema().map_err(|e| match is_busy(&e) {
            true => e.context(format!("{path} {why}, but another connection is writing it")),
            false => e.context(format!("{path} {why}")),
        })?;
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        Ok(())
    }

    /// Build the schema in one write transaction, unless another connection built it while this
    /// one waited for the lock.
    fn build_schema(&mut self) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if let Some(why) = schema_mismatch(&tx)? {
            // a copy still owed survives a rebuild of the new index; the note is the old file's
            // name, found beside the index whatever directory it is opened from
            let legacy = match why {
                Mismatch::New => self
                    .path
                    .as_deref()
                    .and_then(legacy_index)
                    .filter(|p| p.is_file())
                    .and_then(|p| p.file_name().map(|name| name.to_string_lossy().into_owned())),
                _ => pending_legacy(&tx)?,
            };
            self.salvage_into_ledger(&tx)?;
            self.salvage_codex_usage(&tx)?;
            self.salvage_agy_usage(&tx)?;
            reset_schema(&tx)?;
            if let Some(legacy) = legacy {
                tx.execute("INSERT INTO meta VALUES (?1, ?2)", params![LEGACY_SALVAGE, legacy])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// A new default index starts empty beside the one an older version keeps using
    /// (`paths::legacy_index`); building it notes that the usage only that one may still hold
    /// (its transcripts can be gone) is owed to the ledger they share. This copies it: only the
    /// responses the ledger lacks (`Ledger::add_missing`: the old index can be behind the ledger),
    /// reading the old file and never changing it. Once the copy succeeds the old file and its journal files are deleted (`delete_old_index`); a file that cannot be read is given up on but kept. The note names the old file, which is
    /// looked for beside the index as this open names it, so the directory an open runs from does
    /// not matter. Until a copy succeeds the note stays and every open tries again; an old file
    /// that is no database, or certainly no longer there, is given up. Failures are reported,
    /// never fatal: they only cost that copy.
    fn salvage_pending_legacy(&self, busy_timeout: std::time::Duration) {
        if let Err(e) = self.try_salvage_pending_legacy(busy_timeout) {
            eprintln!("salvage usage from the older index: {e:#} (tried again on the next open)");
        }
    }

    fn try_salvage_pending_legacy(&self, busy_timeout: std::time::Duration) -> Result<()> {
        let Some(note) = self.meta(LEGACY_SALVAGE)? else { return Ok(()) };
        // an index opened without a path has no old file beside it; the note waits
        let Some(legacy) = self.path.as_deref().and_then(|index| beside(index, &note)) else { return Ok(()) };
        // a ledger of a newer version is that version's business; the note waits for this one's
        if self.ledger.borrow().is_none() { return Ok(()); }
        let there = legacy.try_exists().with_context(|| format!("look for {}", legacy.display()))?;
        let copied = match there {
            true => open_query_only(&legacy, busy_timeout).and_then(|old| self.add_missing_to_ledger(&old)),
            false => Ok(()),
        };
        // only a file whose usage is now in the ledger is deleted; one that could not be read stays
        let salvaged = match copied {
            Err(e) if is_corrupt(&e) => { eprintln!("salvage usage from {}: {e:#} (given up)", legacy.display()); false }
            Err(e) => return Err(e.context(format!("{}", legacy.display()))),
            Ok(()) => there,
        };
        if salvaged { delete_old_index(&legacy).with_context(|| format!("delete {}", legacy.display()))?; }
        self.conn.execute("DELETE FROM meta WHERE key = ?1", [LEGACY_SALVAGE])?;
        Ok(())
    }

    /// Delete every row but keep the schema (rebuild). The Codex rows stay, with the projects
    /// they are in and the Codex home they came from (`CODEX_ROOT_BEFORE_REBUILD`): a rebuild that
    /// cannot read Codex's files (locked, out of reach, its `history.jsonl` away) must not empty
    /// them. The next scan that reads Codex settles them (`index::codex`): it reads every
    /// rollout's first line again, and the scan of another Codex home starts from none. It counts
    /// as a write of the Codex rows (`CODEX_VERSION`): a scan that read Codex before it writes none.
    /// The agy rows stay the same way (`AGY_ROOT_BEFORE_REBUILD`, `AGY_VERSION`); their messages,
    /// log marks and calls go with the rest and their fingerprints are emptied, so the next scan
    /// that reads agy reads every log from its start, writes every agy row again and gives a row
    /// whose log is gone its calls back from the agy ledger.
    /// Preserve the Codex and agy calls in their ledgers before clearing them, while holding the
    /// write lock.
    pub fn clear_all(&mut self) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        self.clear_index()?;
        tx.commit()?;
        Ok(())
    }

    /// Clear inside the caller's write transaction, which may also publish a replacement scan.
    pub(super) fn clear_index(&self) -> Result<()> {
        self.salvage_codex_usage(&self.conn)?;
        self.salvage_agy_usage(&self.conn)?;
        self.conn.execute_batch(&format!(
            "DELETE FROM messages; DELETE FROM codex_history; DELETE FROM session_files; DELETE FROM session_tool_counts;
             DELETE FROM agy_transcripts; DELETE FROM agy_original_marks; DELETE FROM agy_calls;
             UPDATE agy_sessions SET fingerprint = '';
             DELETE FROM sessions WHERE provider NOT IN ('codex', 'agy'); UPDATE codex_threads SET meta_path = NULL;
             DELETE FROM project_aliases; DELETE FROM projects WHERE id NOT IN (SELECT project_id FROM sessions);
             DELETE FROM index_state; DELETE FROM api_usage; DELETE FROM codex_calls;
             DELETE FROM codex_retained_children; DELETE FROM codex_rollouts;
             INSERT OR REPLACE INTO meta (key, value) SELECT '{CODEX_ROOT_BEFORE_REBUILD}', value FROM meta WHERE key = 'codex_root';
             INSERT INTO meta (key, value) VALUES ('{CODEX_VERSION}', '1')
                 ON CONFLICT (key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT);
             INSERT OR REPLACE INTO meta (key, value) SELECT '{AGY_ROOT_BEFORE_REBUILD}', value FROM meta WHERE key = 'agy_root';
             INSERT INTO meta (key, value) VALUES ('{AGY_VERSION}', '1')
                 ON CONFLICT (key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT);
             DELETE FROM meta WHERE key NOT IN ('price_overlay', 'legacy_salvage', '{CODEX_ROOT_BEFORE_REBUILD}', '{CODEX_VERSION}', '{AGY_ROOT_BEFORE_REBUILD}', '{AGY_VERSION}');
             DELETE FROM session_model_usage;
             INSERT INTO messages_fts(messages_fts) VALUES ('rebuild');"
        ))?;
        Ok(())
    }

    pub fn set_user_version_for_test(&self, version: i32) {
        self.conn.execute_batch(&format!("PRAGMA user_version = {version};")).unwrap();
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }
    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute("INSERT INTO meta VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
        Ok(())
    }
    pub fn delete_meta(&self, key: &str) -> Result<()> {
        self.conn.execute("DELETE FROM meta WHERE key = ?1", [key])?;
        Ok(())
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// How long a statement waits for another connection's lock before failing as busy
    /// (rusqlite's default is 5 s).
    pub fn set_busy_timeout(&self, timeout: std::time::Duration) -> Result<()> {
        self.conn.busy_timeout(timeout)?;
        self.busy_timeout.set(timeout);
        if let CodexLedgerSlot::Open(ledger) = &*self.codex_ledger.borrow() {
            ledger.set_busy_timeout(timeout)?;
        }
        if let AgyLedgerSlot::Open(ledger) = &*self.agy_ledger.borrow() {
            ledger.set_busy_timeout(timeout)?;
        }
        Ok(())
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Run `f` inside one write transaction. It takes the write lock up front (`BEGIN IMMEDIATE`),
    /// waiting for it as long as the busy timeout. A deferred transaction would wait only if its
    /// first statement wrote: one that read first holds a snapshot, and SQLite fails its first
    /// write at once as busy instead of waiting.
    pub fn transaction<T>(&self, f: impl FnOnce(&Db) -> Result<T>) -> Result<T> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let result = f(self).and_then(|out| { self.flush_ledger()?; Ok(out) });
        // Clear even on a failed ledger write: the index transaction is about to roll back.
        self.pending.take();
        self.codex_usage.take();
        self.agy_usage.take();
        let out = result?;
        tx.commit()?;
        Ok(out)
    }

    /// Durable usage, independent of the current index and transcript availability.
    /// The ledger's usage of sessions `ids` (`None`: of every session); `None` without a ledger.
    /// Only Claude's sessions have a ledger so far; other ids find nothing.
    ///
    /// The ledger keeps one path per Claude directory name, so two paths behind one name
    /// (`/a/b_c` and `/a/b.c` are both `-a-b-c`) share it there. A session the index still has
    /// is placed by its own project's path instead; one the index no longer has keeps the
    /// ledger's.
    pub fn ledger_usage(&self, ids: Option<&[SessionId]>) -> Result<Option<Vec<SessionUsage>>> {
        let native: Option<Vec<String>> =
            ids.map(|ids| ids.iter().filter(|id| id.provider() == Provider::Claude).map(|id| id.native().to_owned()).collect());
        let Some(mut usage) = self.read_ledger(|ledger| ledger.usage(native.as_deref()))? else { return Ok(None) };
        let paths = self.claude_project_paths()?;
        for u in &mut usage {
            if let Some(path) = paths.get(&u.session.id) {
                u.session.project_path = Some(path.clone());
            }
        }
        Ok(Some(usage))
    }

    /// The project path of every Claude session whose project has one, by native id.
    fn claude_project_paths(&self) -> Result<HashMap<String, String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT s.native_id, p.path FROM sessions s JOIN projects p ON p.id = s.project_id
             WHERE s.provider = 'claude' AND p.path IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Preserve readable usage before resetting an old index; also accepts a backup connection
    /// or an older version's index (any schema with `api_usage`). Only Claude's usage is kept so
    /// far: the Codex ledger comes with Codex usage (plan `2026-11-23-codex-integration`, P3).
    pub fn salvage_into_ledger(&self, source: &Connection) -> Result<()> {
        self.check_ledger_available()?;
        if self.ledger.borrow().is_none() { return Ok(()); }
        let batches = ledger::read_responses(source, None)?;
        self.write_ledger(&batches.claude, source)
    }

    /// `salvage_into_ledger`, adding only the responses (and sessions) the ledger lacks.
    fn add_missing_to_ledger(&self, source: &Connection) -> Result<()> {
        self.check_ledger_available()?;
        let batches = ledger::read_responses(source, None)?;
        let ledger = self.ledger.borrow();
        let Some(ledger) = ledger.as_ref() else { return Ok(()) };
        ledger.add_missing(&batches.claude, source).map_err(ledger_write_error)
    }

    /// Copy what the ledger lacks of the index's Claude sessions (it was deleted, or another
    /// index wrote it).
    fn reconcile_ledger(&self) -> Result<()> {
        let Some(counts) = self.read_ledger(Ledger::response_counts)? else { return Ok(()); };
        let mut stmt = self.conn.prepare("SELECT session_id,sum(responses) FROM session_model_usage GROUP BY session_id")?;
        let mut missing = BTreeSet::new();
        for row in stmt.query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,i64>(1)? as u64)))? {
            let (key, count) = row?;
            let id = SessionId::from_row_key(&key);
            if id.provider() == Provider::Claude && counts.get(id.native()).copied().unwrap_or(0) < count { missing.insert(key); }
        }
        if !missing.is_empty() {
            let batches = ledger::read_responses(&self.conn, Some(&missing))?;
            self.write_ledger(&batches.claude, &self.conn)?;
        }
        Ok(())
    }

    /// Write what this transaction recorded to the Claude ledger, then Codex's usage to the
    /// Codex ledger (`index::codex_usage`), then agy's to the agy ledger (`index::agy_usage`).
    /// `ProviderBatches::codex` / `agy` (Claude's format) stay unused: nothing records their usage
    /// in them.
    fn flush_ledger(&self) -> Result<()> {
        let ProviderBatches { claude, codex: _, agy: _ } = self.pending.take();
        if !claude.is_empty() {
            self.write_ledger(&claude, &self.conn)?;
        }
        self.flush_codex_usage()?;
        self.flush_agy_usage()
    }

    fn write_ledger(&self, batch: &LedgerBatch, source: &Connection) -> Result<()> {
        self.check_ledger_available()?;
        let result = match self.ledger.borrow().as_ref() {
            None => return Ok(()),
            Some(ledger) => ledger.write(batch, source),
        };
        match result {
            Err(e) if e.downcast_ref::<LedgerFailure>().is_some() && ledger::corrupt(&e) => {
                self.recover_ledger(source)?;
                self.ledger.borrow().as_ref().unwrap().write(batch, source)
                    .map_err(ledger_write_error)
            }
            Err(e) => Err(ledger_write_error(e)),
            result => result,
        }
    }

    fn recover_ledger(&self, source: &Connection) -> Result<()> {
        // Close before moving the damaged file and all its sidecars.
        self.ledger.take();
        let path = self.path.as_ref().map(|p| ledger_path(p))
            .ok_or_else(|| anyhow::anyhow!("in-memory usage ledger is corrupt"))?;
        Ledger::quarantine(&path).map_err(|e| e.context(LedgerFailure).context("preserve corrupt ledger"))?;
        let ledger = Ledger::open(&path).map_err(|e| e.context(LedgerFailure).context("recreate ledger"))?;
        // Read in full: uncommitted rows are visible, and old indexes need not have
        // session_model_usage. A second failure is returned, never an unbounded retry.
        let batches = ledger::read_responses(source, None)?;
        ledger.write(&batches.claude, source).map_err(ledger_write_error)?;
        self.ledger.replace(Some(ledger));
        Ok(())
    }

    fn check_ledger_available(&self) -> Result<()> {
        // None means intentionally disabled only for read-only/newer-version opens.
        // A failed recovery must keep subsequent scans from committing unrecorded usage.
        anyhow::ensure!(!self.ledger_required || self.ledger.borrow().is_some(),
            "usage ledger recovery failed; reopen the index before scanning again");
        Ok(())
    }

    fn read_ledger<T>(&self, read: impl Fn(&Ledger) -> Result<T>) -> Result<Option<T>> {
        self.check_ledger_available()?;
        let result = self.ledger.borrow().as_ref().map(&read).transpose();
        match result {
            Err(e) if ledger::corrupt(&e) => {
                self.recover_ledger(&self.conn)?;
                self.ledger.borrow().as_ref().map(read).transpose()
                    .map_err(|e| e.context(LedgerFailure).context("read recovered usage ledger"))
            }
            Err(e) => Err(e.context(LedgerFailure).context("read usage ledger")),
            result => result,
        }
    }

    // ---- projects -------------------------------------------------------------------------

    /// The project of a session at `path`, from Claude's encoded directory `alias` (`None` for
    /// other providers); returns its id. Projects are one per path. Without a path the session
    /// joins a project its directory name already stands for, preferring one with a path,
    /// else one keyed by that name. When a path turns up for a name, the project keyed by the
    /// name merges into the one of the path (its sessions shared the path all along).
    pub fn upsert_project(&self, alias: Option<&str>, path: Option<&str>) -> Result<i64> {
        if self.conn.is_autocommit() {
            return self.transaction(|db| db.upsert_project(alias, path));
        }
        let path = path.filter(|p| !p.is_empty());
        if let Some(alias) = alias {
            self.pending.borrow_mut().claude.projects.push((alias.to_owned(), path.map(str::to_owned)));
        }
        let id = match (path, alias) {
            (Some(path), _) => self.project_of_path(path)?,
            (None, Some(alias)) => match self.project_of_alias(alias)? {
                Some(id) => id,
                None => self.insert_project(alias, None)?,
            },
            (None, None) => anyhow::bail!("a project needs a path or a directory name"),
        };
        if let Some(alias) = alias {
            self.conn.prepare_cached("INSERT OR IGNORE INTO project_aliases (alias, project_id) VALUES (?1, ?2)")?.execute(params![alias, id])?;
            if path.is_some() {
                self.merge_named_project(alias, id)?;
            }
        }
        Ok(id)
    }

    fn project_of_path(&self, path: &str) -> Result<i64> {
        let found = self.conn.prepare_cached("SELECT id FROM projects WHERE key = ?1")?.query_row([path], |r| r.get(0)).optional()?;
        match found {
            Some(id) => Ok(id),
            None => self.insert_project(path, Some(path)),
        }
    }

    fn insert_project(&self, key: &str, path: Option<&str>) -> Result<i64> {
        self.conn.prepare_cached("INSERT INTO projects (key, path) VALUES (?1, ?2)")?.execute(params![key, path])?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The project a directory name stands for: the first one with a path, else the one keyed
    /// by the name.
    fn project_of_alias(&self, alias: &str) -> Result<Option<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT p.id FROM project_aliases a JOIN projects p ON p.id = a.project_id WHERE a.alias = ?1
             ORDER BY p.path IS NULL, p.id LIMIT 1",
        )?;
        Ok(stmt.query_row([alias], |r| r.get(0)).optional()?)
    }

    /// Move the sessions of the project keyed by the name `alias` (no path known for it) into
    /// project `into`, and drop it.
    fn merge_named_project(&self, alias: &str, into: i64) -> Result<()> {
        let named: Option<i64> =
            self.conn.prepare_cached("SELECT id FROM projects WHERE key = ?1 AND path IS NULL")?.query_row([alias], |r| r.get(0)).optional()?;
        let Some(named) = named.filter(|id| *id != into) else { return Ok(()) };
        self.conn.prepare_cached("UPDATE sessions SET project_id = ?2 WHERE project_id = ?1")?.execute(params![named, into])?;
        self.conn
            .prepare_cached("INSERT OR IGNORE INTO project_aliases (alias, project_id) SELECT alias, ?2 FROM project_aliases WHERE project_id = ?1")?
            .execute(params![named, into])?;
        self.conn.prepare_cached("DELETE FROM project_aliases WHERE project_id = ?1")?.execute([named])?;
        self.conn.prepare_cached("DELETE FROM projects WHERE id = ?1")?.execute([named])?;
        Ok(())
    }

    /// Every Claude project directory name the index has seen, sorted (the reference script's
    /// projects, which `asm list -L` matches against).
    pub fn encoded_dirs(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT DISTINCT alias FROM project_aliases ORDER BY alias")?;
        let keys = stmt.query_map([], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
        Ok(keys)
    }

    /// Keys of the projects a Claude directory name stands for, sorted; how a name saved before
    /// projects had paths finds them.
    pub fn project_keys_for_alias(&self, alias: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT p.key FROM project_aliases a JOIN projects p ON p.id = a.project_id WHERE a.alias = ?1 ORDER BY p.key",
        )?;
        let keys = stmt.query_map([alias], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
        Ok(keys)
    }

    /// Projects with their session count, most recently active first.
    pub fn projects(&self) -> Result<Vec<ProjectInfo>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT p.key, p.path, count(s.id), coalesce(max(s.updated_at), 0)
             FROM projects p LEFT JOIN sessions s ON s.project_id = p.id
             GROUP BY p.id ORDER BY 4 DESC, 1",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ProjectInfo {
                    key: r.get(0)?,
                    path: r.get(1)?,
                    session_count: r.get::<_, i64>(2)? as usize,
                    last_updated: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    // ---- sessions -------------------------------------------------------------------------

    /// Write a session row with its tool counts and files, in project `project_id` (from
    /// `upsert_project`). The usage totals are `refresh_session_usage`'s.
    pub fn upsert_session(&self, s: &SessionSummary, project_id: i64) -> Result<()> {
        let models = serde_json::to_string(&s.models)?;
        let id = s.id.row_key();
        self.conn.execute(
            "INSERT INTO sessions (id, provider, native_id, id_known, project_id, encoded_dir, file_path, source, carrier,
                transcript_missing, title, title_rank,
                first_prompt, last_prompt, last_message, started_at, updated_at, git_branch, cwd, cc_version,
                entrypoint, permission_mode, is_background, user_msg_count, assistant_msg_count, tool_use_count,
                subagent_count, file_size, total_cost_usd, duration_ms, lines_added, lines_removed, pr_url, models,
                context_tokens, context_peak, context_model, favorite)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22,
                ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38)
             ON CONFLICT(id) DO UPDATE SET
                id_known = excluded.id_known, project_id = excluded.project_id, encoded_dir = excluded.encoded_dir,
                file_path = excluded.file_path, source = excluded.source, carrier = excluded.carrier,
                transcript_missing = excluded.transcript_missing, title = excluded.title,
                title_rank = excluded.title_rank, first_prompt = excluded.first_prompt, last_prompt = excluded.last_prompt,
                last_message = excluded.last_message, started_at = excluded.started_at, updated_at = excluded.updated_at,
                git_branch = excluded.git_branch, cwd = excluded.cwd, cc_version = excluded.cc_version,
                entrypoint = excluded.entrypoint, permission_mode = excluded.permission_mode,
                is_background = excluded.is_background, user_msg_count = excluded.user_msg_count,
                assistant_msg_count = excluded.assistant_msg_count, tool_use_count = excluded.tool_use_count,
                subagent_count = excluded.subagent_count, file_size = excluded.file_size,
                total_cost_usd = excluded.total_cost_usd, duration_ms = excluded.duration_ms,
                lines_added = excluded.lines_added, lines_removed = excluded.lines_removed, pr_url = excluded.pr_url,
                models = excluded.models, context_tokens = excluded.context_tokens,
                context_peak = excluded.context_peak, context_model = excluded.context_model, favorite = excluded.favorite",
            params![
                id,
                s.id.provider().as_str(),
                s.id.native(),
                s.id_known,
                project_id,
                s.encoded_dir,
                s.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                s.origin.as_str(),
                s.locator().carrier.as_str(),
                s.transcript_missing,
                s.title,
                s.title_rank,
                s.first_prompt,
                s.last_prompt,
                s.last_message,
                s.started_at,
                s.updated_at,
                s.git_branch,
                s.cwd,
                s.cc_version,
                s.entrypoint,
                s.permission_mode,
                s.is_background,
                s.user_msg_count,
                s.assistant_msg_count,
                s.tool_use_count,
                s.subagent_count,
                s.file_size.map(|n| n as i64),
                s.total_cost_usd,
                s.duration_ms,
                s.lines_added,
                s.lines_removed,
                s.pr_url,
                models,
                s.context_tokens.map(|n| n as i64),
                s.context_peak.map(|n| n as i64),
                s.context_model,
                s.favorite,
            ],
        )?;
        self.conn.execute("DELETE FROM session_tool_counts WHERE session_id = ?1", [id])?;
        let mut ins = self.conn.prepare_cached("INSERT INTO session_tool_counts (session_id, tool_name, count) VALUES (?1, ?2, ?3)")?;
        for (name, n) in &s.tool_counts {
            ins.execute(params![id, name, n])?;
        }
        self.conn.execute("DELETE FROM session_files WHERE session_id = ?1", [id])?;
        let mut ins = self.conn.prepare_cached("INSERT INTO session_files (session_id, path) VALUES (?1, ?2)")?;
        for path in &s.files_touched {
            ins.execute(params![id, path])?;
        }
        Ok(())
    }

    pub fn session(&self, id: &SessionId) -> Result<Option<SessionSummary>> {
        let id = id.row_key();
        let sql = format!("SELECT {SESSION_COLUMNS} FROM {SESSION_FROM} WHERE s.id = ?1");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let Some(mut s) = stmt.query_row([id], row_to_session).optional()? else { return Ok(None) };
        let mut tools = self.conn.prepare_cached("SELECT tool_name, count FROM session_tool_counts WHERE session_id = ?1")?;
        for row in tools.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))? {
            let (name, n) = row?;
            s.tool_counts.insert(name, n);
        }
        let mut files = self.conn.prepare_cached("SELECT path FROM session_files WHERE session_id = ?1")?;
        for row in files.query_map([id], |r| r.get::<_, String>(0))? {
            s.files_touched.insert(row?);
        }
        let mut usage = self.conn.prepare_cached(&model_usage_sql("WHERE session_id = ?1"))?;
        for row in usage.query_map([id], row_to_model_usage)? {
            s.model_usage.push(row?.1);
        }
        Ok(Some(s))
    }

    /// Every session's origin (cheap; used to decide what history may overwrite).
    pub fn session_sources(&self) -> Result<HashMap<SessionId, Origin>> {
        let mut stmt = self.conn.prepare_cached("SELECT provider, native_id, source FROM sessions")?;
        let mut out = HashMap::new();
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
            let (provider, native, origin) = row?;
            out.insert(session_id(&provider, native), Origin::parse(&origin));
        }
        Ok(out)
    }

    pub fn list_sessions(&self, filter: &ListFilter) -> Result<Vec<SessionSummary>> {
        let mut sql = format!("SELECT {SESSION_COLUMNS} FROM {SESSION_FROM} WHERE 1 = 1");
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(provider) = filter.provider {
            args.push(provider.as_str().to_string().into());
            sql.push_str(&format!(" AND s.provider = ?{}", args.len()));
        }
        if filter.favorites_only { sql.push_str(" AND s.favorite = 1"); }
        if let Some(dirs) = &filter.encoded_dirs {
            let marks: Vec<String> = dirs.iter().enumerate().map(|(i, _)| format!("?{}", args.len() + i + 1)).collect();
            sql.push_str(&format!(" AND s.encoded_dir IN ({})", marks.join(",")));
            args.extend(dirs.iter().map(|k| k.clone().into()));
        }
        if let Some(since) = filter.since_ms {
            args.push(since.into());
            sql.push_str(&format!(" AND s.updated_at >= ?{}", args.len()));
        }
        if let Some(until) = filter.until_ms {
            args.push(until.into());
            sql.push_str(&format!(" AND s.updated_at < ?{}", args.len()));
        }
        sql.push_str(match filter.order {
            Order::StartedDesc => " ORDER BY s.started_at IS NULL, s.started_at DESC, s.updated_at DESC, s.id",
            Order::UpdatedDesc => " ORDER BY s.updated_at DESC, s.id",
        });
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let mut sessions: Vec<SessionSummary> =
            stmt.query_map(rusqlite::params_from_iter(args), row_to_session)?.collect::<std::result::Result<_, _>>()?;
        self.attach_details(&mut sessions)?;
        Ok(sessions)
    }

    /// Sessions of any provider whose native id starts with `prefix`, newest started first; each
    /// carries its identity. Anonymous history sessions only match the empty prefix (they have no
    /// id), like the reference script.
    pub fn find_by_prefix(&self, prefix: &str) -> Result<Vec<SessionSummary>> {
        self.find_by_prefix_in(None, prefix)
    }

    pub fn has_sessions_for(&self, provider: Provider) -> Result<bool> {
        Ok(self.conn.prepare_cached("SELECT EXISTS (SELECT 1 FROM sessions WHERE provider = ?1)")?
            .query_row([provider.as_str()], |r| r.get(0))?)
    }

    /// `find_by_prefix` among one source's sessions (`None`: every source's).
    pub fn find_by_prefix_in(&self, provider: Option<Provider>, prefix: &str) -> Result<Vec<SessionSummary>> {
        // `native_id >= ?1` lets the lookup start in `sessions_native`
        let sql = format!(
            "SELECT {SESSION_COLUMNS} FROM {SESSION_FROM}
             WHERE s.native_id >= ?1 AND substr(s.native_id, 1, ?2) = ?1 AND (s.id_known = 1 OR ?1 = '')
                AND (?3 IS NULL OR s.provider = ?3)
             ORDER BY s.started_at IS NULL, s.started_at DESC, s.updated_at DESC, s.id"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let mut sessions: Vec<SessionSummary> = stmt
            .query_map(params![prefix, prefix.len() as i64, provider.map(Provider::as_str)], row_to_session)?
            .collect::<std::result::Result<_, _>>()?;
        self.attach_details(&mut sessions)?;
        Ok(sessions)
    }

    pub fn delete_session(&self, id: &SessionId) -> Result<()> {
        self.conn.execute("DELETE FROM sessions WHERE id = ?1", [id.row_key()])?;
        self.delete_usage(id, None)?;
        self.conn.execute("DELETE FROM session_model_usage WHERE session_id = ?1", [id.row_key()])?;
        Ok(())
    }

    /// The record file is gone: only the input history can be read now.
    pub fn mark_transcript_missing(&self, id: &SessionId) -> Result<()> {
        self.conn.execute("UPDATE sessions SET favorite = 0, transcript_missing = 1, carrier = 'history' WHERE id = ?1", [id.row_key()])?;
        Ok(())
    }

    /// Fill `tool_counts` / `files_touched` for the given sessions with two bulk queries.
    fn attach_details(&self, sessions: &mut [SessionSummary]) -> Result<()> {
        if sessions.is_empty() {
            return Ok(());
        }
        let mut by_id: HashMap<&str, usize> = sessions.iter().enumerate().map(|(i, s)| (s.id.row_key(), i)).collect();
        let mut tools: HashMap<usize, BTreeMap<String, u32>> = HashMap::new();
        let mut files: HashMap<usize, BTreeSet<String>> = HashMap::new();
        let mut stmt = self.conn.prepare_cached("SELECT session_id, tool_name, count FROM session_tool_counts")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, u32>(2)?)))? {
            let (sid, name, n) = row?;
            if let Some(&ix) = by_id.get(sid.as_str()) {
                tools.entry(ix).or_default().insert(name, n);
            }
        }
        let mut stmt = self.conn.prepare_cached("SELECT session_id, path FROM session_files")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (sid, path) = row?;
            if let Some(&ix) = by_id.get(sid.as_str()) {
                files.entry(ix).or_default().insert(path);
            }
        }
        let mut usage: HashMap<usize, Vec<ModelUsage>> = HashMap::new();
        let mut stmt = self.conn.prepare_cached(&model_usage_sql(""))?;
        for row in stmt.query_map([], row_to_model_usage)? {
            let (sid, group) = row?;
            if let Some(&ix) = by_id.get(sid.as_str()) {
                usage.entry(ix).or_default().push(group);
            }
        }
        by_id.clear();
        for (ix, s) in sessions.iter_mut().enumerate() {
            s.tool_counts = tools.remove(&ix).unwrap_or_default();
            s.files_touched = files.remove(&ix).unwrap_or_default();
            s.model_usage = usage.remove(&ix).unwrap_or_default();
        }
        Ok(())
    }

    // ---- messages -------------------------------------------------------------------------

    pub fn insert_messages(&self, session_id: &SessionId, messages: &[MessageRow]) -> Result<()> {
        let session_id = session_id.row_key();
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO messages (session_id, uuid, parent_uuid, role, kind, ts, text, is_meta, address, byte_offset, byte_len,
                turn_id, item_id, part, model, input_tokens, output_tokens)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )?;
        for m in messages {
            let (address, item) = match &m.at {
                MessageAt::Offset => ("offset", None),
                MessageAt::Item(item) => ("item", Some(item)),
            };
            stmt.execute(params![
                session_id,
                m.uuid,
                m.parent_uuid,
                m.role.as_str(),
                m.kind.as_str(),
                m.ts,
                m.text,
                m.is_meta,
                address,
                m.byte_offset as i64,
                m.byte_len as i64,
                item.map(|i| i.turn_id.as_str()),
                item.map(|i| i.item_id.as_str()),
                item.map(|i| i.part),
                m.model,
                m.input_tokens,
                m.output_tokens
            ])?;
        }
        Ok(())
    }

    /// uuids of a session's indexed user rows, for a parser that appends to its transcript.
    pub fn user_uuids(&self, session_id: &SessionId) -> Result<HashSet<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT uuid FROM messages WHERE session_id = ?1 AND role = 'user' AND uuid <> ''")?;
        let uuids = stmt.query_map([session_id.row_key()], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
        Ok(uuids)
    }

    pub fn delete_messages(&self, session_id: &SessionId) -> Result<()> {
        self.conn.execute("DELETE FROM messages WHERE session_id = ?1", [session_id.row_key()])?;
        Ok(())
    }

    /// Messages of one session in file order (the rows of one line in the order they were
    /// written); a Codex thread's in reading order.
    pub fn messages(&self, session_id: &SessionId) -> Result<Vec<MessageRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT uuid, parent_uuid, role, kind, ts, text, is_meta, byte_offset, byte_len, model, input_tokens, output_tokens,
                address, turn_id, item_id, part
             FROM messages WHERE session_id = ?1 ORDER BY byte_offset, id",
        )?;
        let rows = stmt
            .query_map([session_id.row_key()], |r| {
                let at = message_at(r, 12)?;
                Ok(MessageRow {
                    uuid: r.get(0)?,
                    parent_uuid: r.get(1)?,
                    role: Role::parse(&r.get::<_, String>(2)?).unwrap_or(Role::User),
                    kind: TextKind::parse(&r.get::<_, String>(3)?).unwrap_or(TextKind::Other),
                    ts: r.get(4)?,
                    text: r.get(5)?,
                    is_meta: r.get(6)?,
                    byte_offset: r.get::<_, i64>(7)? as u64,
                    byte_len: r.get::<_, i64>(8)? as u64,
                    model: r.get(9)?,
                    input_tokens: r.get(10)?,
                    output_tokens: r.get(11)?,
                    at,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    // ---- api_usage ------------------------------------------------------------------------

    /// Add API responses of a session's transcript (`agent` = "") or of one of its subagents.
    /// A response already stored under the same id is replaced, keeping its earliest timestamp.
    pub fn insert_usage(&self, id: &SessionId, agent: &str, rows: &[UsageRow]) -> Result<()> {
        if self.conn.is_autocommit() {
            return self.transaction(|db| db.insert_usage(id, agent, rows));
        }
        let session_id = id.row_key();
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO api_usage (session_id, agent, msg_id, model, ts, input, cache_write_5m, cache_write_1h,
                cache_read, output, web_search, fast, cost_usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(session_id, agent, msg_id) DO UPDATE SET
                model = excluded.model, ts = min(api_usage.ts, excluded.ts), input = excluded.input,
                cache_write_5m = excluded.cache_write_5m, cache_write_1h = excluded.cache_write_1h,
                cache_read = excluded.cache_read, output = excluded.output, web_search = excluded.web_search,
                fast = excluded.fast, cost_usd = excluded.cost_usd",
        )?;
        for u in rows {
            stmt.execute(params![
                session_id,
                agent,
                u.msg_id,
                u.model,
                u.ts,
                u.input as i64,
                u.cache_write_5m as i64,
                u.cache_write_1h as i64,
                u.cache_read as i64,
                u.output as i64,
                u.web_search as i64,
                u.fast,
                u.cost_usd,
            ])?;
        }
        // the ledger of the session's provider keys it by its native id
        let mut pending = self.pending.borrow_mut();
        pending.of(id.provider()).responses.extend(rows.iter().cloned().map(|u| (id.native().to_owned(), agent.to_owned(), u)));
        Ok(())
    }

    /// Drop a session's usage: all of it, or only what one file (`agent`) contributed.
    pub fn delete_usage(&self, id: &SessionId, agent: Option<&str>) -> Result<()> {
        let session_id = id.row_key();
        match agent {
            Some(agent) => self.conn.execute("DELETE FROM api_usage WHERE session_id = ?1 AND agent = ?2", params![session_id, agent])?,
            None => self.conn.execute("DELETE FROM api_usage WHERE session_id = ?1", [session_id])?,
        };
        Ok(())
    }

    /// Recompute a session's cost and token totals, and its usage by model, from its stored API
    /// responses. The groups match `SessionSummary::set_usage`.
    pub fn refresh_session_usage(&self, id: &SessionId) -> Result<()> {
        if self.conn.is_autocommit() {
            return self.transaction(|db| db.refresh_session_usage(id));
        }
        self.summarize_usage(id)?;
        self.pending.borrow_mut().of(id.provider()).sessions.insert(id.native().to_owned());
        Ok(())
    }

    fn summarize_usage(&self, id: &SessionId) -> Result<()> {
        let session_id = id.row_key();
        self.conn.prepare_cached("DELETE FROM session_model_usage WHERE session_id = ?1")?.execute([session_id])?;
        let groups = format!(
            "INSERT INTO session_model_usage
             SELECT session_id, model, fast, input + cache_write_5m + cache_write_1h + cache_read > {} AS long_prompt,
                count(*), sum(input), sum(cache_write_5m), sum(cache_write_1h), sum(cache_read), sum(output), sum(web_search), sum(cost_usd)
             FROM api_usage WHERE session_id = ?1 GROUP BY model, fast, long_prompt",
            crate::pricing::LONG_PROMPT
        );
        self.conn.prepare_cached(&groups)?.execute([session_id])?;
        let mut stmt = self.conn.prepare_cached(
            "UPDATE sessions SET (cost_usd, tokens_in, tokens_out, tokens_cache_read, tokens_cache_write) = (
                SELECT sum(cost_usd), coalesce(sum(input), 0), coalesce(sum(output), 0), coalesce(sum(cache_read), 0),
                    coalesce(sum(cache_write_5m + cache_write_1h), 0)
                FROM api_usage WHERE session_id = ?1),
             unpriced_models = (SELECT json_group_array(model) FROM
                (SELECT DISTINCT model FROM api_usage WHERE session_id = ?1 AND cost_usd IS NULL ORDER BY model))
             WHERE id = ?1",
        )?;
        stmt.execute([session_id])?;
        Ok(())
    }

    pub fn unpriced_models(&self) -> Result<BTreeSet<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT j.value FROM sessions s, json_each(s.unpriced_models) j
             WHERE s.unpriced_models != '[]' AND j.value != ''")?;
        Ok(stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn used_models(&self) -> Result<BTreeSet<UsedModel>> {
        let mut used = BTreeSet::new();
        self.visit_models(|_, model, _| { used.insert(model); })?;
        Ok(used)
    }

    /// Claude and agy already have per-session groups including children. Codex's
    /// provider belongs to the executing thread, even for an owner's retained calls.
    fn visit_models(&self, mut visit: impl FnMut(SessionId, UsedModel, Option<SessionId>)) -> Result<()> {
        let mut stmt = self.conn.prepare(
            "SELECT session_id, model, NULL, NULL FROM session_model_usage
             UNION SELECT session_id, model, NULL, NULL FROM cache_breaks
             UNION SELECT c.session_id, c.model, json_extract(t.data,'$.model_provider'), s.usage_owner
                FROM (SELECT DISTINCT session_id,model FROM codex_calls) c
                JOIN sessions s ON s.id=c.session_id LEFT JOIN codex_threads t ON t.session_id=c.session_id
             UNION SELECT c.owner_id, json_extract(j.value,'$.model'), json_extract(j.value,'$.model_provider'), NULL
                FROM codex_retained_children c, json_each(c.calls) j
                WHERE NOT EXISTS (SELECT 1 FROM sessions WHERE id='codex:'||c.thread_id)")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let Some(name) = row.get::<_, Option<String>>(1)?.filter(|s| !s.is_empty()) else { continue };
            let id = SessionId::from_row_key(&row.get::<_, String>(0)?);
            let model = (id.provider(), name, row.get(2)?);
            visit(id, model, row.get::<_, Option<String>>(3)?.as_deref().map(SessionId::from_row_key));
        }
        Ok(())
    }

    /// One index-only transaction. No queueing of session ids or tokens for the ledger.
    pub fn reprice(&mut self) -> Result<Vec<SessionId>> {
        let current = crate::pricing::overlay();
        let encoded = serde_json::to_string(&*current)?;
        let previous = self.meta("price_overlay")?.unwrap_or_else(|| "{}".into());
        if previous == encoded { return Ok(Vec::new()); }
        let mut old: crate::pricing::Overlay = serde_json::from_str(&previous)?;
        if !old.has_price_changes(&current) { return Ok(Vec::new()); }

        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        // An overlapping asm process could have installed a different file before the lock.
        let locked = self.meta("price_overlay")?.unwrap_or_else(|| "{}".into());
        if locked != previous {
            old = serde_json::from_str(&locked)?;
            if !old.has_price_changes(&current) { return Ok(Vec::new()); }
        }
        let mut affected = BTreeSet::new();
        self.visit_models(|id, (provider, model, api), owner| {
            if provider == Provider::Codex && api.as_deref() != Some("openai") { return; }
            if old.rates(provider, &model) != current.rates(provider, &model) {
                affected.insert(id);
                affected.extend(owner);
            }
        })?;
        for id in &affected {
            match id.provider() {
                Provider::Claude => self.reprice_claude(id, &old, &current)?,
                Provider::Agy => self.refresh_agy_usage(id)?,
                Provider::Codex => self.refresh_codex_usage(id, None)?,
            }
        }
        self.set_meta("price_overlay", &encoded)?;
        tx.commit()?;
        Ok(affected.into_iter().collect())
    }

    fn reprice_claude(&self, id:&SessionId, old:&crate::pricing::Overlay, new:&crate::pricing::Overlay) -> Result<()> {
        let mut query = self.conn.prepare_cached(
            "SELECT msg_id,model,ts,input,cache_write_5m,cache_write_1h,cache_read,output,web_search,fast,cost_usd,agent
             FROM api_usage WHERE session_id=?1")?;
        let mut update = self.conn.prepare_cached(
            "UPDATE api_usage SET cost_usd=?4 WHERE session_id=?1 AND agent=?2 AND msg_id=?3")?;
        let mut rows = query.query([id.row_key()])?;
        while let Some(row) = rows.next()? {
            let usage = Self::read_usage(row)?;
            if old.price(&usage.model) == new.price(&usage.model) { continue; }
            update.execute(params![id.row_key(), row.get::<_,String>("agent")?, usage.msg_id, crate::pricing::cost(&usage)])?;
        }
        self.summarize_usage(id)?;
        self.reprice_cache(id)
    }

    /// Every stored API response of a session, in time order.
    pub fn usage(&self, id: &SessionId) -> Result<Vec<UsageRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT msg_id, model, ts, input, cache_write_5m, cache_write_1h, cache_read, output, web_search, fast, cost_usd
             FROM api_usage WHERE session_id = ?1 ORDER BY ts, agent, msg_id",
        )?;
        let rows = stmt
            .query_map([id.row_key()], Self::read_usage)?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    fn read_usage(r: &Row<'_>) -> rusqlite::Result<UsageRow> {
        Ok(UsageRow {
            msg_id: r.get(0)?,
            model: r.get(1)?,
            ts: r.get(2)?,
            input: r.get::<_, i64>(3)? as u64,
            cache_write_5m: r.get::<_, i64>(4)? as u64,
            cache_write_1h: r.get::<_, i64>(5)? as u64,
            cache_read: r.get::<_, i64>(6)? as u64,
            output: r.get::<_, i64>(7)? as u64,
            web_search: r.get::<_, i64>(8)? as u64,
            fast: r.get(9)?,
            cost_usd: r.get(10)?,
        })
    }

    // ---- index_state ----------------------------------------------------------------------

    pub fn index_state(&self, path: &Path) -> Result<Option<IndexState>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT session_id, agent, size, mtime_ns, inode, indexed_offset FROM index_state WHERE path = ?1",
        )?;
        Ok(stmt.query_row([path.to_string_lossy()], row_to_state).optional()?)
    }

    /// The scan state of every file of `provider`'s sessions (main and subagent files): each
    /// source's scanner looks only at its own, so another source's files it did not find are
    /// never taken for deleted.
    pub fn index_states(&self, provider: Provider) -> Result<HashMap<PathBuf, IndexState>> {
        let mut stmt = self.conn.prepare_cached("SELECT path, session_id, agent, size, mtime_ns, inode, indexed_offset FROM index_state")?;
        let mut out = HashMap::new();
        for row in stmt.query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), row_to_state_at(r, 1)?)))? {
            let (path, state) = row?;
            if state.session_id.provider() == provider {
                out.insert(path, state);
            }
        }
        Ok(out)
    }

    pub fn set_index_state(&self, path: &Path, state: &IndexState) -> Result<()> {
        self.conn.execute(
            "INSERT INTO index_state (path, session_id, agent, size, mtime_ns, inode, indexed_offset, indexed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(path) DO UPDATE SET session_id = excluded.session_id, agent = excluded.agent, size = excluded.size,
                mtime_ns = excluded.mtime_ns, inode = excluded.inode, indexed_offset = excluded.indexed_offset,
                indexed_at = excluded.indexed_at",
            params![
                path.to_string_lossy(),
                state.session_id.row_key(),
                state.agent,
                state.size as i64,
                state.mtime_ns,
                state.inode.map(|n| n as i64),
                state.indexed_offset as i64,
                chrono::Utc::now().timestamp_millis()
            ],
        )?;
        Ok(())
    }

    pub fn delete_index_state(&self, path: &Path) -> Result<()> {
        self.conn.execute("DELETE FROM index_state WHERE path = ?1", [path.to_string_lossy()])?;
        Ok(())
    }

    pub fn stats(&self) -> Result<IndexStats> {
        self.stats_for(None)
    }

    /// `stats` of one source's sessions, projects and messages (`None`: of all). Claude's
    /// projects are the ones its directory names stand for; files are Claude's only so far.
    pub fn stats_for(&self, provider: Option<Provider>) -> Result<IndexStats> {
        let count = |sql: &str| -> Result<usize> {
            Ok(self.conn.query_row(sql, [provider.map(Provider::as_str)], |r| r.get::<_, i64>(0))? as usize)
        };
        let db_bytes = self.path.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
        let projects = match provider {
            None => "SELECT count(*) FROM projects WHERE ?1 IS NULL",
            Some(Provider::Claude) => "SELECT count(*) FROM projects WHERE ?1 = 'claude' AND id IN (SELECT project_id FROM project_aliases)",
            Some(_) => "SELECT count(DISTINCT project_id) FROM sessions WHERE provider = ?1",
        };
        Ok(IndexStats {
            sessions: count("SELECT count(*) FROM sessions WHERE ?1 IS NULL OR provider = ?1")?,
            history_only: count("SELECT count(*) FROM sessions WHERE carrier = 'history' AND (?1 IS NULL OR provider = ?1)")?,
            messages: self.message_count(provider)?,
            projects: count(projects)?,
            files: self.conn.query_row("SELECT count(*) FROM index_state", [], |r| r.get::<_, i64>(0))? as usize,
            db_bytes,
        })
    }

    /// The rows `stats_for` counts as messages, of one source or all. Claude's and agy's rows
    /// share the `offset` address: Claude's are those less agy's, which are counted from the few
    /// agy sessions (`COUNT_AGY_MESSAGES`) instead of scanning every message.
    fn message_count(&self, provider: Option<Provider>) -> Result<usize> {
        match provider {
            None => self.count_messages_by_address(None),
            Some(Provider::Codex) => self.count_messages_by_address(Some(address_of(Provider::Codex))),
            Some(Provider::Claude) => Ok(self.count_messages_by_address(Some(address_of(Provider::Claude)))? - self.count_agy_messages()?),
            Some(Provider::Agy) => self.count_agy_messages(),
        }
    }

    fn message_count_for(&self, providers: &[Provider]) -> Result<usize> {
        let has = |p| providers.contains(&p);
        match (has(Provider::Claude), has(Provider::Codex), has(Provider::Agy)) {
            (false, false, false) => Ok(0),
            (true, true, true) => self.count_messages_by_address(None),
            (true, false, true) => self.count_messages_by_address(Some(address_of(Provider::Claude))),
            (true, true, false) => Ok(self.count_messages_by_address(None)? - self.count_agy_messages()?),
            (false, true, true) => Ok(self.count_messages_by_address(Some(address_of(Provider::Codex)))? + self.count_agy_messages()?),
            (true, false, false) => Ok(self.count_messages_by_address(Some(address_of(Provider::Claude)))? - self.count_agy_messages()?),
            (false, true, false) => self.count_messages_by_address(Some(address_of(Provider::Codex))),
            (false, false, true) => self.count_agy_messages(),
        }
    }

    fn count_messages_by_address(&self, address: Option<&str>) -> Result<usize> {
        Ok(self.conn.prepare_cached(COUNT_MESSAGES)?.query_row([address], |r| r.get::<_, i64>(0))? as usize)
    }

    fn count_agy_messages(&self) -> Result<usize> {
        Ok(self.conn.prepare_cached(COUNT_AGY_MESSAGES)?.query_row([], |r| r.get::<_, i64>(0))? as usize)
    }

    /// `stats_for` across a subset of providers (e.g. Claude + Codex while agy is hidden from CLI).
    pub fn stats_for_providers(&self, providers: &[Provider]) -> Result<IndexStats> {
        if providers.len() == 1 {
            return self.stats_for(Some(providers[0]));
        }
        let names: Vec<String> = providers.iter().map(|p| format!("'{}'", p.as_str())).collect();
        let in_list = names.join(", ");
        let count_sql = |sql: &str| -> Result<usize> {
            Ok(self.conn.query_row(sql, [], |r| r.get::<_, i64>(0))? as usize)
        };
        let db_bytes = self.path.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
        let has_claude = providers.contains(&Provider::Claude);
        let projects_sql = if has_claude {
            format!(
                "SELECT count(*) FROM projects WHERE id IN (SELECT project_id FROM sessions WHERE provider IN ({in_list}))
                 OR id IN (SELECT project_id FROM project_aliases)"
            )
        } else {
            format!("SELECT count(DISTINCT project_id) FROM sessions WHERE provider IN ({in_list})")
        };
        let messages = self.message_count_for(providers)?;
        Ok(IndexStats {
            sessions: count_sql(&format!("SELECT count(*) FROM sessions WHERE provider IN ({in_list})"))?,
            history_only: count_sql(&format!("SELECT count(*) FROM sessions WHERE carrier = 'history' AND provider IN ({in_list})"))?,
            messages,
            projects: count_sql(&projects_sql)?,
            files: self.conn.query_row("SELECT count(*) FROM index_state", [], |r| r.get::<_, i64>(0))? as usize,
            db_bytes,
        })
    }

    /// Missing full records in the index, including rows known only by their input history.
    pub fn missing_records(&self, provider: Provider) -> Result<usize> {
        let sql = match provider {
            Provider::Claude => "SELECT count(*) FROM sessions WHERE provider = 'claude'
                AND (carrier = 'history' OR transcript_missing = 1)",
            Provider::Codex => "SELECT count(*) FROM sessions s LEFT JOIN codex_threads t ON t.session_id = s.id
                WHERE s.provider = 'codex' AND
                ((s.carrier != 'favorite' OR json_extract(t.data, '$.snapshot') IS NULL)
                 AND (s.carrier = 'history' OR coalesce(json_extract(t.data, '$.in_history_db'), 0) = 0))",
            Provider::Agy => "SELECT count(*) FROM sessions s LEFT JOIN agy_sessions a ON a.session_id = s.id
                WHERE s.provider = 'agy' AND
                ((s.carrier != 'favorite' OR json_extract(a.data, '$.snapshot') IS NULL)
                 AND (s.carrier = 'history' OR json_extract(a.data, '$.transcript_path') IS NULL))",
        };
        Ok(self.conn.query_row(sql, [], |r| r.get::<_, i64>(0))? as usize)
    }

    pub fn codex_rollout_count(&self) -> Result<usize> {
        Ok(self.conn.query_row("SELECT count(*) FROM codex_threads WHERE json_extract(data, '$.rollout') IS NOT NULL", [], |r| r.get::<_, i64>(0))? as usize)
    }

    /// agy conversation logs the index has read (`agy_transcripts`: an original's or a favorite
    /// package's copy, one per row).
    pub fn agy_log_count(&self) -> Result<usize> {
        Ok(self.conn.query_row("SELECT count(*) FROM agy_transcripts", [], |r| r.get::<_, i64>(0))? as usize)
    }

    // ---- Codex ------------------------------------------------------------------------------

    /// What the index has of every Codex row besides its session columns, by thread id.
    pub fn codex_rows(&self) -> Result<HashMap<String, CodexStored>> {
        let mut stmt = self.conn.prepare_cached("SELECT session_id, fingerprint, data, meta_path FROM codex_threads")?;
        let mut out = HashMap::new();
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?))
        })?;
        for row in rows {
            let (key, fingerprint, data, meta_path) = row?;
            let id = SessionId::from_row_key(&key);
            let thread = serde_json::from_str(&data).unwrap_or_default();
            out.insert(id.native().to_string(), CodexStored { fingerprint, thread, meta_path: meta_path.map(PathBuf::from) });
        }
        Ok(out)
    }

    /// Write a Codex row in project `project_id`, with its facts, the fingerprint it was built
    /// with and the rollout whose first line it read.
    pub fn upsert_codex_session(&self, s: &SessionSummary, project_id: i64, fingerprint: &str, meta_path: Option<&Path>) -> Result<()> {
        self.upsert_session(s, project_id)?;
        let data = serde_json::to_string(&s.codex.clone().unwrap_or_default())?;
        self.conn
            .prepare_cached(
                "INSERT INTO codex_threads (session_id, fingerprint, data, meta_path) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id) DO UPDATE SET fingerprint = excluded.fingerprint, data = excluded.data,
                    meta_path = excluded.meta_path",
            )?
            .execute(params![s.id.row_key(), fingerprint, data, meta_path.map(|p| p.to_string_lossy().into_owned())])?;
        Ok(())
    }

    /// Remove every Codex row (a rebuild from another Codex home).
    pub fn delete_codex_rows(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM sessions WHERE provider = 'codex'", [])?)
    }

    /// Keep favorite rows when a rebuild from another home cannot enumerate their directory.
    pub(super) fn delete_codex_original_rows(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM sessions WHERE provider = 'codex' AND NOT favorite", [])?)
    }

    /// The project of a session at `path` with no Claude directory name; `None`: the unknown
    /// project (`model::UNKNOWN_PROJECT`).
    pub fn codex_project(&self, path: Option<&str>) -> Result<i64> {
        match path.filter(|p| !p.is_empty()) {
            Some(path) => self.project_of_path(path),
            None => {
                let found = self.conn.prepare_cached("SELECT id FROM projects WHERE key = ?1")?.query_row([UNKNOWN_PROJECT], |r| r.get(0)).optional()?;
                match found {
                    Some(id) => Ok(id),
                    None => self.insert_project(UNKNOWN_PROJECT, None),
                }
            }
        }
    }

    /// Whether a project is keyed by `key`.
    pub fn has_project(&self, key: &str) -> Result<bool> {
        Ok(self.conn.prepare_cached("SELECT 1 FROM projects WHERE key = ?1")?.query_row([key], |_| Ok(())).optional()?.is_some())
    }

    /// The key and path of every project with a path.
    pub fn project_paths(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare_cached("SELECT key, path FROM projects WHERE path IS NOT NULL ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Drop the projects with neither a session nor a Claude directory name: what is left of a
    /// project when its last Codex row went.
    pub fn drop_empty_projects(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM projects WHERE id NOT IN (SELECT project_id FROM sessions)
                AND id NOT IN (SELECT project_id FROM project_aliases)",
            [],
        )?)
    }

    /// Every thread ASM's Codex ledger has; none without one.
    pub fn codex_ledger_threads(&self) -> Result<HashMap<String, LedgerThread>> {
        Ok(self.with_codex_ledger(CodexLedger::threads)?.unwrap_or_default())
    }

    /// How many scans have recorded in ASM's Codex ledger (`CodexLedger::observed`); `None`
    /// without one.
    pub fn codex_ledger_observed(&self) -> Result<Option<i64>> {
        self.with_codex_ledger(CodexLedger::observed)
    }

    /// Record what a scan read of Codex in ASM's Codex ledger (`CodexLedger::write`), before the
    /// index transaction commits like the usage ledger: `rows`, after `codex_ledger_observed`
    /// gave `read_before`. `false` when another scan recorded since and nothing was written.
    pub fn record_codex_threads(&self, rows: &[LedgerThread], read_before: i64) -> Result<bool> {
        Ok(self.with_codex_ledger(|ledger| ledger.write(rows, read_before))?.unwrap_or(false))
    }

    /// Usage events for the desktop store. A Claude-only index has no Codex ledger to open.
    pub fn codex_ledger_usage_update(&self) -> Result<Option<crate::usage::CodexUsageUpdate>> {
        if matches!(*self.codex_ledger.borrow(), CodexLedgerSlot::Unopened)
            && self.path.as_deref().is_some_and(|p| !codex_ledger_path(p).exists())
        {
            return Ok(None);
        }
        Ok(self.with_codex_ledger(CodexLedger::usage_update)?.flatten())
    }

    /// Run `f` on the Codex ledger, opening it first if need be. A ledger found damaged is moved
    /// aside and made again once. `None` when there is none to use.
    pub(super) fn with_codex_ledger<T>(&self, f: impl Fn(&CodexLedger) -> Result<T>) -> Result<Option<T>> {
        self.open_codex_ledger()?;
        let result = match &*self.codex_ledger.borrow() {
            CodexLedgerSlot::Open(ledger) => f(ledger),
            _ => return Ok(None),
        };
        match result {
            Err(e) if ledger::corrupt(&e) && self.path.is_some() => {
                let path = codex_ledger_path(self.path.as_deref().unwrap());
                self.codex_ledger.replace(CodexLedgerSlot::Unopened);
                // made again empty: the index's calls go back in at the next record
                self.codex_reconciled.set(false);
                CodexLedger::quarantine(&path).map_err(|e| e.context(LedgerFailure).context("preserve corrupt Codex ledger"))?;
                self.open_codex_ledger()?;
                match &*self.codex_ledger.borrow() {
                    CodexLedgerSlot::Open(ledger) => f(ledger).map(Some).map_err(|e| e.context(LedgerFailure).context("Codex ledger")),
                    _ => Ok(None),
                }
            }
            result => result.map(Some).map_err(|e| e.context(LedgerFailure).context("Codex ledger")),
        }
    }

    fn open_codex_ledger(&self) -> Result<()> {
        if !matches!(*self.codex_ledger.borrow(), CodexLedgerSlot::Unopened) {
            return Ok(());
        }
        let opened = match self.path.as_deref() {
            Some(index) => CodexLedger::open_with(&codex_ledger_path(index), self.busy_timeout.get()),
            None => CodexLedger::open_in_memory(),
        };
        let slot = match opened {
            Ok(ledger) => CodexLedgerSlot::Open(ledger),
            Err(e) if e.downcast_ref::<NewerCodexLedger>().is_some() => {
                eprintln!("{e}");
                CodexLedgerSlot::Off
            }
            Err(e) => return Err(e.context(LedgerFailure).context("open Codex ledger")),
        };
        self.codex_ledger.replace(slot);
        Ok(())
    }

    // ---- Antigravity CLI (agy) --------------------------------------------------------------

    /// What the index has of every agy row besides its session columns, by native id.
    pub fn agy_rows(&self) -> Result<HashMap<String, AgyStored>> {
        let mut stmt = self.conn.prepare_cached("SELECT session_id, fingerprint, data FROM agy_sessions")?;
        let mut out = HashMap::new();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
        for row in rows {
            let (key, fingerprint, data) = row?;
            let id = SessionId::from_row_key(&key);
            let session = serde_json::from_str(&data).unwrap_or_default();
            out.insert(id.native().to_string(), AgyStored { fingerprint, session });
        }
        Ok(out)
    }

    /// Write an agy row in project `project_id`, with its facts and the fingerprint it was built with.
    pub fn upsert_agy_session(&self, s: &SessionSummary, project_id: i64, fingerprint: &str) -> Result<()> {
        self.upsert_session(s, project_id)?;
        let data = serde_json::to_string(&s.agy.clone().unwrap_or_default())?;
        self.conn
            .prepare_cached(
                "INSERT INTO agy_sessions (session_id, fingerprint, data) VALUES (?1, ?2, ?3)
                 ON CONFLICT(session_id) DO UPDATE SET fingerprint = excluded.fingerprint, data = excluded.data",
            )?
            .execute(params![s.id.row_key(), fingerprint, data])?;
        Ok(())
    }

    /// Remove every agy row (a rebuild from another agy home).
    pub fn delete_agy_rows(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM sessions WHERE provider = 'agy'", [])?)
    }

    /// Keep favorite rows when a rebuild from another agy root cannot list their folder.
    pub(super) fn delete_agy_original_rows(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM sessions WHERE provider = 'agy' AND NOT favorite", [])?)
    }

    /// Every conversation ASM's agy ledger has for `source_root`; none without a ledger.
    pub fn agy_ledger_conversations(&self, source_root: &str) -> Result<HashMap<String, LedgerConversation>> {
        Ok(self.with_agy_ledger(|ledger| ledger.conversations_for_root(source_root))?.unwrap_or_default())
    }

    /// How many scans have recorded in ASM's agy ledger (`AgyLedger::observed`); `None` without one.
    pub fn agy_ledger_observed(&self) -> Result<Option<i64>> {
        self.with_agy_ledger(AgyLedger::observed)
    }

    /// Record what a scan read of agy in ASM's agy ledger (`AgyLedger::write`).
    pub fn record_agy_conversations(&self, rows: &[LedgerConversation], read_before: i64) -> Result<bool> {
        Ok(self.with_agy_ledger(|ledger| ledger.write(rows, read_before))?.unwrap_or(false))
    }

    /// Run `f` on the agy ledger, opening it first if need be. A ledger found damaged is moved
    /// aside and made again once (the index's calls go back in at the next record). `None` when
    /// there is none to use.
    pub(super) fn with_agy_ledger<T>(&self, f: impl Fn(&AgyLedger) -> Result<T>) -> Result<Option<T>> {
        self.open_agy_ledger()?;
        let result = match &*self.agy_ledger.borrow() {
            AgyLedgerSlot::Open(ledger) => f(ledger),
            _ => return Ok(None),
        };
        match result {
            Err(e) if ledger::corrupt(&e) && self.path.is_some() => {
                let path = agy_ledger_path(self.path.as_deref().unwrap());
                self.agy_ledger.replace(AgyLedgerSlot::Unopened);
                self.agy_reconciled.set(false);
                AgyLedger::quarantine(&path).map_err(|e| e.context(LedgerFailure).context("preserve corrupt agy ledger"))?;
                self.open_agy_ledger()?;
                match &*self.agy_ledger.borrow() {
                    AgyLedgerSlot::Open(ledger) => f(ledger).map(Some).map_err(|e| e.context(LedgerFailure).context("agy ledger")),
                    _ => Ok(None),
                }
            }
            result => result.map(Some).map_err(|e| e.context(LedgerFailure).context("agy ledger")),
        }
    }

    /// Whether ASM has an agy ledger already (an index in memory has one in memory): what a scan
    /// that did not read agy's root may open without making one.
    pub(super) fn has_agy_ledger(&self) -> bool {
        match self.path.as_deref() {
            Some(index) => agy_ledger_path(index).exists(),
            None => true,
        }
    }

    fn open_agy_ledger(&self) -> Result<()> {
        if !matches!(*self.agy_ledger.borrow(), AgyLedgerSlot::Unopened) {
            return Ok(());
        }
        let opened = match self.path.as_deref() {
            Some(index) => AgyLedger::open_with(&agy_ledger_path(index), self.busy_timeout.get()),
            None => AgyLedger::open_in_memory(),
        };
        let slot = match opened {
            Ok(ledger) => AgyLedgerSlot::Open(ledger),
            Err(e) if e.downcast_ref::<NewerAgyLedger>().is_some() => {
                eprintln!("{e}");
                AgyLedgerSlot::Off
            }
            Err(e) => return Err(e.context(LedgerFailure).context("open agy ledger")),
        };
        self.agy_ledger.replace(slot);
        Ok(())
    }
}

// Keep SQLite codes available to callers; LedgerFailure distinguishes ledger damage from index damage.
fn ledger_write_error(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<LedgerFailure>().is_some() {
        error.context("write usage ledger")
    } else {
        error
    }
}

type SchemaEntry = (String, String, Option<String>);

/// Why the index has to be built or rebuilt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mismatch {
    /// An empty file: nothing was ever built in it.
    New,
    Version(i32),
    Schema,
}

impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Mismatch::New => write!(f, "is a new index and needs building"),
            Mismatch::Version(v) => write!(f, "was built with schema version {v} (this build uses {SCHEMA_VERSION}) and needs rebuilding"),
            Mismatch::Schema => write!(f, "has another schema than this build and needs rebuilding"),
        }
    }
}

/// Why the index has to be built or rebuilt, or `None` when it is this build's.
fn schema_mismatch(conn: &Connection) -> Result<Option<Mismatch>> {
    let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let schema = schema_of(conn)?;
    Ok(if version == SCHEMA_VERSION && schema == expected_schema()? {
        None
    } else if version == 0 && schema.is_empty() {
        Some(Mismatch::New)
    } else if version != SCHEMA_VERSION {
        Some(Mismatch::Version(version))
    } else {
        Some(Mismatch::Schema)
    })
}

/// A connection that only reads an index of any version, never creating the file or changing
/// its schema. Read-write underneath for the reason `Db::open_read_only` gives.
fn open_query_only(path: &Path, busy_timeout: std::time::Duration) -> Result<Connection> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).with_context(|| format!("open {}", path.display()))?;
    conn.execute_batch("PRAGMA query_only = ON;")?;
    conn.busy_timeout(busy_timeout)?;
    Ok(conn)
}

/// `meta` key of the older index whose usage is still owed to the ledger (`build_schema`).
const LEGACY_SALVAGE: &str = "legacy_salvage";

/// Remove an old index and the files SQLite keeps beside it. The main file goes last, so a failure
/// part way leaves the note and the file for the next open, which copies again (nothing twice).
fn delete_old_index(index: &Path) -> std::io::Result<()> {
    let name = index.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for suffix in ["-wal", "-shm", "-journal", ""] {
        match std::fs::remove_file(index.with_file_name(format!("{name}{suffix}"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// The file `note` names, in the directory of `index`. Only the note's last component counts:
/// notes written before this one kept the whole path, as the open that wrote them named it.
fn beside(index: &Path, note: &str) -> Option<PathBuf> {
    Some(index.with_file_name(Path::new(note).file_name()?))
}

/// The older index noted in an index being rebuilt; none in an index from before the note.
fn pending_legacy(conn: &Connection) -> Result<Option<String>> {
    match conn.query_row("SELECT value FROM meta WHERE key = ?1", [LEGACY_SALVAGE], |r| r.get(0)).optional() {
        Err(e) if ledger::missing_schema(&e) => Ok(None),
        result => Ok(result?),
    }
}

/// The identity of a row from its `provider` and `native_id` columns.
fn session_id(provider: &str, native: String) -> SessionId {
    SessionId::new(Provider::parse(provider).unwrap_or(Provider::Claude), native)
}

/// Drop every table and create this build's schema, stamped with its version. Run inside a
/// write transaction with foreign keys off (see `ensure_schema`).
fn reset_schema(conn: &Connection) -> Result<()> {
    let names: Vec<(String, String)> = conn
        .prepare("SELECT type, name FROM sqlite_master WHERE type IN ('table', 'view', 'trigger') AND name NOT LIKE 'sqlite_%'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let mut drop = String::new();
    for (kind, name) in names.iter().filter(|(k, _)| k == "trigger") {
        drop.push_str(&format!("DROP {kind} IF EXISTS \"{name}\";"));
    }
    // the FTS virtual table must go before its content table
    for (kind, name) in names.iter().filter(|(k, n)| k != "trigger" && n == "messages_fts") {
        drop.push_str(&format!("DROP {kind} IF EXISTS \"{name}\";"));
    }
    for (kind, name) in names.iter().filter(|(k, n)| k != "trigger" && n != "messages_fts" && !n.starts_with("messages_fts_")) {
        drop.push_str(&format!("DROP {kind} IF EXISTS \"{name}\";"));
    }
    conn.execute_batch(&drop)?;
    conn.execute_batch(SCHEMA)?;
    conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
    Ok(())
}

/// Every table, index and trigger with the statement SQLite kept for it.
fn schema_of(conn: &Connection) -> Result<Vec<SchemaEntry>> {
    Ok(conn
        .prepare("SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?)
}

/// The schema this build creates, read back from a scratch database so it is normalized the same way.
fn expected_schema() -> Result<Vec<SchemaEntry>> {
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(SCHEMA)?;
    schema_of(&conn)
}

fn row_to_state(r: &Row) -> rusqlite::Result<IndexState> {
    row_to_state_at(r, 0)
}

/// `session_id, agent, size, mtime_ns, inode, indexed_offset` starting at column `at`.
fn row_to_state_at(r: &Row, at: usize) -> rusqlite::Result<IndexState> {
    Ok(IndexState {
        session_id: SessionId::from_row_key(&r.get::<_, String>(at)?),
        agent: r.get(at + 1)?,
        size: r.get::<_, i64>(at + 2)? as u64,
        mtime_ns: r.get(at + 3)?,
        inode: r.get::<_, Option<i64>>(at + 4)?.map(|n| n as u64),
        indexed_offset: r.get::<_, i64>(at + 5)? as u64,
    })
}

/// A row of `SESSION_COLUMNS`.
fn row_to_session(r: &Row) -> rusqlite::Result<SessionSummary> {
    let models: Vec<String> = serde_json::from_str(&r.get::<_, String>(32)?).unwrap_or_default();
    let unpriced: Vec<String> = serde_json::from_str(&r.get::<_, String>(38)?).unwrap_or_default();
    let count = |ix: usize| -> rusqlite::Result<u64> { Ok(r.get::<_, i64>(ix)? as u64) };
    let tokens = |ix: usize| -> rusqlite::Result<Option<u64>> { Ok(r.get::<_, Option<i64>>(ix)?.map(|n| n as u64)) };
    Ok(SessionSummary {
        id: session_id(&r.get::<_, String>(0)?, r.get(1)?),
        id_known: r.get(2)?,
        project_key: r.get(3)?,
        encoded_dir: r.get(4)?,
        project_path: r.get(5)?,
        file_path: r.get::<_, Option<String>>(6)?.map(PathBuf::from),
        origin: Origin::parse(&r.get::<_, String>(7)?),
        transcript_missing: r.get(8)?,
        title: r.get(9)?,
        title_rank: r.get(10)?,
        first_prompt: r.get(11)?,
        last_prompt: r.get(12)?,
        last_message: r.get(13)?,
        started_at: r.get(14)?,
        updated_at: r.get(15)?,
        git_branch: r.get(16)?,
        cwd: r.get(17)?,
        cc_version: r.get(18)?,
        entrypoint: r.get(19)?,
        permission_mode: r.get(20)?,
        is_background: r.get(21)?,
        user_msg_count: r.get(22)?,
        assistant_msg_count: r.get(23)?,
        tool_use_count: r.get(24)?,
        subagent_count: r.get(25)?,
        file_size: r.get::<_, Option<i64>>(26)?.map(|n| n as u64),
        total_cost_usd: r.get(27)?,
        duration_ms: r.get(28)?,
        lines_added: r.get(29)?,
        lines_removed: r.get(30)?,
        pr_url: r.get(31)?,
        tool_counts: BTreeMap::new(),
        files_touched: BTreeSet::new(),
        models: models.into_iter().collect(),
        cost_usd: r.get(33)?,
        tokens_in: count(34)?,
        tokens_out: count(35)?,
        tokens_cache_read: count(36)?,
        tokens_cache_write: count(37)?,
        unpriced_models: unpriced.into_iter().collect(),
        context_tokens: tokens(39)?,
        context_peak: tokens(40)?,
        context_model: r.get(41)?,
        favorite: r.get(42)?,
        model_usage: Vec::new(),
        codex: r.get::<_, Option<String>>(43)?.map(|data| serde_json::from_str(&data).unwrap_or_default()),
        agy: r.get::<_, Option<String>>(48)?.map(|data| serde_json::from_str(&data).unwrap_or_default()),
        usage_owner: r.get::<_, Option<String>>(44)?.map(|key| SessionId::from_row_key(&key)),
        codex_usage: r.get::<_, Option<String>>(45)?.and_then(|data| serde_json::from_str(&data).ok()),
        codex_context_window: tokens(46)?,
        codex_has_own_usage: r.get(47)?,
    })
}

/// Rows of `session_model_usage`, in key order; `filter` is a WHERE clause or empty.
fn model_usage_sql(filter: &str) -> String {
    format!(
        "SELECT session_id, model, fast, long_prompt, responses, input, cache_write_5m, cache_write_1h, cache_read, output,
            web_search, cost_usd
         FROM session_model_usage {filter} ORDER BY session_id, model, fast, long_prompt"
    )
}

fn row_to_model_usage(r: &Row) -> rusqlite::Result<(String, ModelUsage)> {
    let n = |ix: usize| -> rusqlite::Result<u64> { Ok(r.get::<_, i64>(ix)? as u64) };
    let tokens = Tokens { input: n(5)?, cache_write_5m: n(6)?, cache_write_1h: n(7)?, cache_read: n(8)?, output: n(9)?, web_search: n(10)? };
    let group = ModelUsage { model: r.get(1)?, fast: r.get(2)?, long_prompt: r.get(3)?, responses: n(4)?, tokens, cost_usd: r.get(11)? };
    Ok((r.get(0)?, group))
}

// The durable usage-ledger.sqlite is intentionally absent from this list.
fn remove_db_files(path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_count_reads_its_own_index_and_never_the_rows() {
        let db = Db::open_in_memory().unwrap();
        // all sources' messages, and one source's
        for address in [None, Some(address_of(Provider::Claude))] {
            let plan: Vec<String> = db
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {COUNT_MESSAGES}"))
                .unwrap()
                .query_map([address], |r| r.get(3))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap();
            assert_eq!(plan, ["SEARCH messages USING COVERING INDEX messages_counted (<expr>=?)"], "{address:?}");
        }
    }

    #[test]
    fn the_agy_message_count_walks_agy_sessions_not_every_message() {
        let plan_of = |db: &Db| -> Vec<String> {
            db.conn
                .prepare(&format!("EXPLAIN QUERY PLAN {COUNT_AGY_MESSAGES}"))
                .unwrap()
                .query_map([], |r| r.get(3))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap()
        };
        let expected = [
            "SEARCH s USING INDEX sqlite_autoindex_sessions_2 (provider=?)",
            "SEARCH m USING INDEX messages_session_ts (session_id=?)",
        ];
        let db = Db::open_in_memory().unwrap();
        assert_eq!(plan_of(&db), expected, "empty index");

        let proj = db.upsert_project(Some("-tmp-p"), Some("/tmp/p")).unwrap();
        let make_rows = |n: i64| -> Vec<MessageRow> {
            (0..n)
                .map(|i| MessageRow {
                    uuid: format!("m{i}"),
                    parent_uuid: None,
                    role: Role::Assistant,
                    kind: TextKind::Reply,
                    ts: i,
                    text: "body".into(),
                    is_meta: false,
                    byte_offset: i as u64,
                    byte_len: 4,
                    model: None,
                    input_tokens: None,
                    output_tokens: None,
                    at: MessageAt::Offset,
                })
                .collect()
        };
        let claude_rows = make_rows(10);
        for i in 0..20 {
            let claude = SessionSummary::transcript(&format!("c{i}"), "-tmp-p", Path::new("/tmp/p/t.jsonl"));
            db.upsert_session(&claude, proj).unwrap();
            db.insert_messages(&claude.id, &claude_rows).unwrap();
        }
        let agy = SessionSummary::agy("g1", Some("/tmp/p"), AgySession::default());
        db.upsert_session(&agy, proj).unwrap();
        db.insert_messages(&agy.id, &claude_rows[..2]).unwrap();
        db.conn.execute_batch("ANALYZE;").unwrap();
        assert_eq!(plan_of(&db), expected, "populated index after ANALYZE");
    }

    #[test]
    fn message_counts_cover_every_provider_and_subset() {
        let msg = |uuid: &str, role: Role, kind: TextKind, text: &str, at: MessageAt, offset: u64| MessageRow {
            uuid: uuid.into(),
            parent_uuid: None,
            role,
            kind,
            ts: 1_000 + offset as i64,
            text: text.into(),
            is_meta: false,
            byte_offset: offset,
            byte_len: text.len() as u64,
            model: None,
            input_tokens: None,
            output_tokens: None,
            at,
        };
        let item = |id: &str| MessageAt::Item(ItemAddress { turn_id: "t1".into(), item_id: id.into(), part: 0 });
        let put = |db: &Db, s: SessionSummary, project: i64, rows: &[MessageRow]| {
            let id = s.id.clone();
            db.upsert_session(&s, project).unwrap();
            db.insert_messages(&id, rows).unwrap();
        };
        let claude_row = |id: &str| {
            let mut s = SessionSummary::transcript(id, "-tmp-p", Path::new("/tmp/p/t.jsonl"));
            s.project_path = Some("/tmp/p".into());
            s
        };
        let codex_row = |id: &str| SessionSummary::codex(id, Some("/tmp/p"), CodexThread::default());
        let agy_row = |id: &str| SessionSummary::agy(id, Some("/tmp/p"), AgySession::default());
        let check = |db: &Db, claude: usize, codex: usize, agy: usize| {
            assert_eq!(db.stats_for(None).unwrap().messages, claude + codex + agy, "all");
            assert_eq!(db.stats_for(Some(Provider::Claude)).unwrap().messages, claude, "claude");
            assert_eq!(db.stats_for(Some(Provider::Codex)).unwrap().messages, codex, "codex");
            assert_eq!(db.stats_for(Some(Provider::Agy)).unwrap().messages, agy, "agy");
            for (providers, want) in [
                (&[][..], 0),
                (&[Provider::Claude][..], claude),
                (&[Provider::Codex][..], codex),
                (&[Provider::Agy][..], agy),
                (&[Provider::Claude, Provider::Codex][..], claude + codex),
                (&[Provider::Claude, Provider::Agy][..], claude + agy),
                (&[Provider::Codex, Provider::Agy][..], codex + agy),
                (&[Provider::Claude, Provider::Codex, Provider::Agy][..], claude + codex + agy),
            ] {
                assert_eq!(db.stats_for_providers(providers).unwrap().messages, want, "{providers:?}");
            }
        };

        // Empty index
        let db = Db::open_in_memory().unwrap();
        check(&db, 0, 0, 0);

        // Claude + Codex, without any agy rows
        let proj = db.upsert_project(Some("-tmp-p"), Some("/tmp/p")).unwrap();
        put(&db, claude_row("c1"), proj, &[
            msg("u1", Role::User, TextKind::Prompt, "hi", MessageAt::Offset, 1),
            msg("u2", Role::User, TextKind::Other, "context", MessageAt::Offset, 2),
            msg("u3", Role::User, TextKind::Other, "", MessageAt::Offset, 3), // media-only user row: uncounted
            msg("a1", Role::Assistant, TextKind::Reply, "hello", MessageAt::Offset, 4),
            msg("a2", Role::Assistant, TextKind::Reply, "", MessageAt::Offset, 5), // empty assistant reply: counted
            msg("t1", Role::Assistant, TextKind::Thinking, "hmm", MessageAt::Offset, 6), // thinking: uncounted
        ]);
        check(&db, 4, 0, 0);

        put(&db, codex_row("x1"), proj, &[
            msg("xu1", Role::User, TextKind::Prompt, "hi", item("i1"), 1),
            msg("xu2", Role::User, TextKind::Other, "", item("i2"), 2),
            msg("xa1", Role::Assistant, TextKind::Reply, "ok", item("i3"), 3),
            msg("xt1", Role::Assistant, TextKind::Thinking, "plan", item("i4"), 4),
        ]);
        check(&db, 4, 2, 0);

        // Add agy rows (one with mixed counted/uncounted messages, one with no messages)
        put(&db, agy_row("g1"), proj, &[
            msg("gu1", Role::User, TextKind::Prompt, "ask", MessageAt::Offset, 1),
            msg("gu2", Role::User, TextKind::Other, "", MessageAt::Offset, 2),
            msg("ga1", Role::Assistant, TextKind::Reply, "ans1", MessageAt::Offset, 3),
            msg("ga2", Role::Assistant, TextKind::Reply, "ans2", MessageAt::Offset, 4),
            msg("gt1", Role::Assistant, TextKind::Thinking, "thought", MessageAt::Offset, 5),
        ]);
        put(&db, agy_row("g2"), proj, &[]);
        check(&db, 4, 2, 3);

        // Agy-only index
        let agy_only = Db::open_in_memory().unwrap();
        let p2 = agy_only.codex_project(Some("/tmp/p")).unwrap();
        put(&agy_only, agy_row("g1"), p2, &[
            msg("gu1", Role::User, TextKind::Prompt, "ask", MessageAt::Offset, 1),
            msg("gu2", Role::User, TextKind::Other, "", MessageAt::Offset, 2),
            msg("ga1", Role::Assistant, TextKind::Reply, "ans", MessageAt::Offset, 3),
            msg("gt1", Role::Assistant, TextKind::Thinking, "thought", MessageAt::Offset, 4),
        ]);
        check(&agy_only, 0, 0, 2);
    }
    #[test]
    fn ledger_error_origin_preserves_busy_but_excludes_index_corruption() {
        for code in [rusqlite::ffi::SQLITE_BUSY, rusqlite::ffi::SQLITE_LOCKED,
                     rusqlite::ffi::SQLITE_CORRUPT, rusqlite::ffi::SQLITE_NOTADB] {
            let raw = anyhow::Error::new(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None));
            let busy = matches!(code, rusqlite::ffi::SQLITE_BUSY | rusqlite::ffi::SQLITE_LOCKED);
            assert_eq!(is_busy(&raw), busy);
            assert_eq!(is_corrupt(&raw), !busy);
            let marked = raw.context(LedgerFailure);
            assert_eq!(is_busy(&marked), busy);
            assert!(!is_corrupt(&marked), "ledger damage must never delete the index");
            let returned = ledger_write_error(marked);
            assert_eq!(is_busy(&returned), busy);
            assert!(!is_corrupt(&returned));
        }
    }

}

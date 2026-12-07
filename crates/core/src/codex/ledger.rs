//! ASM's Codex ledger (`usage-ledger-codex.sqlite` beside the index, `paths::codex_ledger_path`):
//! what each Codex thread looked like when ASM last saw it in Codex's state database, and (version
//! 2) every response its rollouts told, with the session each thread's usage counts under. Codex's
//! `delete` leaves only the thread's prompts in `history.jsonl`; with this the row keeps its
//! project, title and Kind, and its usage stays counted, through rebuilds of the index too. Schema
//! in `ledger.sql` (version 1) and `ledger_usage.sql` (version 2).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::usage::WindowUpdate;
use crate::cost::codex_call_cost;
use crate::model::{CodexCall, CodexHourly, CodexSource, CodexThread, CodexTokens, ModelSource, SessionId};
use crate::usage::{ClientTotal, ClientTotalSource, CodexSessionUsage, CodexUsageUpdate};

pub const CODEX_LEDGER_VERSION: i32 = 2;
const SCHEMA: &str = include_str!("ledger.sql");
/// Version 2's tables: the second half of a new ledger, and the migration from version 1.
const USAGE_SCHEMA: &str = include_str!("ledger_usage.sql");

/// What a scan hands the ledger of Codex's usage, recorded in one transaction.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageBatch {
    pub calls: Vec<CodexCall>,
    /// The window and check of calls recorded before, by thread.
    pub updates: Vec<(String, WindowUpdate)>,
    pub owners: Vec<OwnerEdge>,
}

impl UsageBatch {
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty() && self.updates.is_empty() && self.owners.is_empty()
    }
}

/// The session a thread's usage counts under, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerEdge {
    pub thread_id: String,
    pub owner_id: String,
    pub parent_id: Option<String>,
    pub relation_from: Option<Relation>,
}

/// What names a subagent's parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    /// Its records' `session_id`.
    Record,
    /// The thread's own facts: its spawn edge, its structured source, its rollout's first line.
    Thread,
}

impl Relation {
    fn as_str(self) -> &'static str {
        match self {
            Relation::Record => "record",
            Relation::Thread => "thread",
        }
    }
}

/// How `record_usage` treats a response the ledger has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Record {
    /// A rollout read now: replace positions and owners, and merge response evidence.
    Read,
    /// Copied from an index: fill missing responses, owners and evidence. Keep existing positions,
    /// owners and observed counts on conflict.
    Missing,
}

/// A Codex ledger of a version this build does not know: left alone, not used.
#[derive(Debug)]
pub struct NewerCodexLedger(pub i32);
impl std::fmt::Display for NewerCodexLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Codex ledger version {} is newer than {CODEX_LEDGER_VERSION}", self.0)
    }
}
impl std::error::Error for NewerCodexLedger {}

/// What the ledger keeps of a thread.
#[derive(Clone, Debug, PartialEq)]
pub struct LedgerThread {
    pub id: String,
    pub project_path: Option<String>,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub first_prompt: String,
    pub started_at: Option<i64>,
    pub updated_at: i64,
    pub model: Option<String>,
    pub cli_version: Option<String>,
    pub git_branch: Option<String>,
    /// `facts_from` says whether the state database or a rollout told them.
    pub facts: CodexThread,
}

pub struct CodexLedger {
    conn: Connection,
    usage_reader: RefCell<Option<UsageReader>>,
}

struct UsageReader {
    data_version: i64,
    changed: BTreeSet<String>,
}

impl CodexLedger {
    /// Open (or create) the ledger at `path`. A damaged file is moved aside and a new one made:
    /// the next scan writes every thread Codex still has into it again.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, Duration::from_secs(5))
    }

    /// `open`, waiting at most `busy_timeout` for another connection's lock.
    pub fn open_with(path: &Path, busy_timeout: Duration) -> Result<Self> {
        match Self::open_checked(path, busy_timeout) {
            Err(e) if crate::ledger::corrupt(&e) => {
                Self::quarantine(path)?;
                Self::open_checked(path, busy_timeout)
            }
            result => result,
        }
    }

    pub fn set_busy_timeout(&self, timeout: Duration) -> Result<()> {
        self.conn.busy_timeout(timeout)?;
        Ok(())
    }

    fn open_checked(path: &Path, busy_timeout: Duration) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(busy_timeout)?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > CODEX_LEDGER_VERSION {
            return Err(NewerCodexLedger(version).into());
        }
        conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))?;
        conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
        let ledger = CodexLedger { conn, usage_reader: RefCell::default() };
        ledger.migrate()?;
        Ok(ledger)
    }

    pub fn open_in_memory() -> Result<Self> {
        let ledger = CodexLedger { conn: Connection::open_in_memory()?, usage_reader: RefCell::default() };
        ledger.migrate()?;
        Ok(ledger)
    }

    fn migrate(&self) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        // looked at again under the write lock: two indexes may create the shared file together
        let version: i32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > CODEX_LEDGER_VERSION {
            return Err(NewerCodexLedger(version).into());
        }
        if version == CODEX_LEDGER_VERSION {
            return Ok(());
        }
        if version == 0 {
            tx.execute_batch(SCHEMA)?;
        }
        if version < 2 {
            tx.execute_batch(USAGE_SCHEMA)?;
        }
        tx.pragma_update(None, "user_version", CODEX_LEDGER_VERSION)?;
        tx.commit()?;
        Ok(())
    }

    /// Move a damaged ledger and its `-wal` / `-shm` aside, kept for recovery by hand. Called
    /// after its connection is closed.
    pub fn quarantine(path: &Path) -> Result<()> {
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S-%f");
        let target = path.with_file_name(format!("usage-ledger-codex.corrupt-{stamp}.sqlite"));
        for suffix in ["", "-wal", "-shm"] {
            let source = suffixed(path, suffix);
            if source.exists() {
                std::fs::rename(&source, suffixed(&target, suffix))?;
            }
        }
        Ok(())
    }

    /// Every thread the ledger has, by id.
    pub fn threads(&self) -> Result<HashMap<String, LedgerThread>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project_path, cwd, title, first_prompt, started_at, updated_at, model, cli_version, git_branch, facts FROM threads",
        )?;
        let rows = stmt.query_map([], |r| {
            let facts: String = r.get(10)?;
            Ok(LedgerThread {
                id: r.get(0)?,
                project_path: r.get(1)?,
                cwd: r.get(2)?,
                title: r.get(3)?,
                first_prompt: r.get(4)?,
                started_at: r.get(5)?,
                updated_at: r.get(6)?,
                model: r.get(7)?,
                cli_version: r.get(8)?,
                git_branch: r.get(9)?,
                facts: serde_json::from_str(&facts).unwrap_or_default(),
            })
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let row = row?;
            out.insert(row.id.clone(), row);
        }
        Ok(out)
    }

    /// How many scans have recorded what they read of Codex here: read before a scan reads
    /// Codex's files, handed back to `write`.
    pub fn observed(&self) -> Result<i64> {
        let value: Option<String> = self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [OBSERVED], |r| r.get(0)).optional()?;
        Ok(value.and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    /// Record what a scan read of Codex: `rows`, those that differ from what it read here, after
    /// `observed` gave `read_before`. Written only when no other scan recorded since (the app's
    /// index and `asm`'s share this file): returns `false` and writes nothing when one did, as its
    /// read may be the later one, whether it wrote rows or found them as they were. Otherwise
    /// counts this observation, rows or none, so that a scan which read before it writes nothing
    /// either. A row the state database told replaces any, preserving a known provider when the
    /// observation lacks one; one a rollout told (the state database could not be read) is only added.
    pub fn write(&self, rows: &[LedgerThread], read_before: i64) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if self.observed()? != read_before {
            return Ok(false);
        }
        let now = chrono::Utc::now().timestamp_millis();
        {
            let mut stmt = tx.prepare(UPSERT)?;
            for t in rows {
                let from = match t.facts.facts_from {
                    CodexSource::State => "state",
                    _ => "rollout",
                };
                stmt.execute(params![
                    t.id,
                    t.project_path,
                    t.cwd,
                    t.title,
                    t.first_prompt,
                    t.started_at,
                    t.updated_at,
                    t.model,
                    t.cli_version,
                    t.git_branch,
                    serde_json::to_string(&t.facts)?,
                    from,
                    now
                ])?;
            }
        }
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![OBSERVED, (read_before + 1).to_string()],
        )?;
        let mut reader = self.usage_reader.borrow_mut();
        let mut changed = BTreeSet::new();
        if reader.is_some() && !rows.is_empty() {
            let mut owner = tx.prepare_cached("SELECT owner_id FROM owners WHERE thread_id = ?1")?;
            for row in rows {
                changed.insert(row.id.clone());
                changed.extend(owner.query_row([&row.id], |r| r.get::<_, String>(0)).optional()?);
            }
        }
        tx.commit()?;
        if let Some(reader) = reader.as_mut() {
            reader.changed.extend(changed);
        }
        Ok(true)
    }

    // ---- usage (version 2) ------------------------------------------------------------------

    /// Record `batch` in one transaction: its owners, its responses (by thread and response id,
    /// so a response told again counts once, whichever index tells it), the windows of responses
    /// recorded before; then the hourly rows of every owner whose responses or threads changed,
    /// rewritten from the responses. A thread with no owner yet counts under itself. Two scans
    /// recording the same responses at once, or one again after its index did not commit, leave
    /// what one leaves.
    pub fn record_usage(&self, batch: &UsageBatch, mode: Record) -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let mut affected: BTreeSet<String> = BTreeSet::new();
        {
            let mut current = tx.prepare_cached("SELECT owner_id FROM owners WHERE thread_id = ?1")?;
            let mut upsert = tx.prepare_cached(match mode {
                Record::Read => {
                    "INSERT INTO owners (thread_id, owner_id, parent_id, relation_from) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (thread_id) DO UPDATE SET owner_id = excluded.owner_id, parent_id = excluded.parent_id,
                        relation_from = excluded.relation_from"
                }
                Record::Missing => "INSERT OR IGNORE INTO owners (thread_id, owner_id, parent_id, relation_from) VALUES (?1, ?2, ?3, ?4)",
            })?;
            for e in &batch.owners {
                if let Some(owner) = current.query_row([&e.thread_id], |r| r.get::<_, String>(0)).optional()? {
                    affected.insert(owner);
                }
                upsert.execute(params![e.thread_id, e.owner_id, e.parent_id, e.relation_from.map(Relation::as_str)])?;
                affected.insert(e.owner_id.clone());
            }
        }
        let now = chrono::Utc::now().timestamp_millis();
        if mode == Record::Missing {
            restore_providers(&tx, &batch.calls, now)?;
        }
        let mut threads: HashSet<&str> = HashSet::new();
        {
            let mut upsert = tx.prepare_cached(match mode {
                Record::Read => &UPSERT_RESPONSE,
                Record::Missing => &SALVAGE_RESPONSE,
            })?;
            for c in &batch.calls {
                let t = &c.tokens;
                upsert.execute(params![
                    c.thread_id,
                    c.response_id,
                    c.session_id,
                    c.turn_id,
                    c.root_turn_id,
                    c.seq,
                    c.turn_seq,
                    c.ordinal,
                    c.ts,
                    c.model,
                    c.model_from.as_str(),
                    t.input.map(|n| n as i64),
                    t.cached.map(|n| n as i64),
                    t.cache_write.map(|n| n as i64),
                    t.output.map(|n| n as i64),
                    t.reasoning.map(|n| n as i64),
                    t.total.map(|n| n as i64),
                    c.window.map(|n| n as i64),
                    c.matched,
                    now
                ])?;
                threads.insert(&c.thread_id);
            }
            let mut update = tx.prepare_cached(
                "UPDATE responses SET window = coalesce(?3, window), matched = coalesce(?4, matched)
                 WHERE thread_id = ?1 AND response_id = ?2",
            )?;
            for (thread, u) in &batch.updates {
                update.execute(params![thread, u.response_id, u.window.map(|n| n as i64), u.matched])?;
            }
        }
        {
            let mut own = tx.prepare_cached("INSERT OR IGNORE INTO owners (thread_id, owner_id) VALUES (?1, ?1)")?;
            let mut owner = tx.prepare_cached("SELECT owner_id FROM owners WHERE thread_id = ?1")?;
            for &thread in &threads {
                own.execute([thread])?;
                affected.insert(owner.query_row([thread], |r| r.get(0))?);
            }
        }
        for owner in &affected {
            tx.prepare_cached("DELETE FROM usage_hourly WHERE owner_id = ?1")?.execute([owner])?;
            tx.prepare_cached(REFRESH_HOURLY)?.execute([owner])?;
        }
        tx.commit()?;
        if let Some(reader) = self.usage_reader.borrow_mut().as_mut() {
            reader.changed.extend(affected);
            // A first response removes the scalar of its executing thread, even if its
            // hours are stored only under a different owner.
            reader.changed.extend(threads.into_iter().map(str::to_owned));
        }
        Ok(())
    }

    /// The usage of owners `ids` (`None`: of every one), by hour, with each thread's facts; and,
    /// apart, the one total the client keeps of each thread no response of which the ledger has.
    /// An explicit list includes an empty entry when an owner no longer has usage.
    pub fn usage(&self, ids: Option<&[String]>) -> Result<Vec<CodexSessionUsage>> {
        let wanted: Option<HashSet<&str>> = ids.map(|ids| ids.iter().map(String::as_str).collect());
        let wants = |id: &str| wanted.as_ref().is_none_or(|w| w.contains(id));
        let mut threads = self.threads()?;
        let mut out: std::collections::BTreeMap<String, CodexSessionUsage> = std::collections::BTreeMap::new();
        // Price using raw counts. The v2 hourly table predates pricing and cannot distinguish
        // tiers or missing token fields. Deriving the returned buckets keeps that format intact.
        let selected = ids.map(serde_json::to_string).transpose()?;
        let sql = format!(
            "SELECT o.owner_id, {qualified}
             FROM {owners} JOIN responses r ON o.thread_id = r.thread_id",
            qualified = CALL_COLUMNS.split(", ").map(|col| format!("r.{col}")).collect::<Vec<_>>().join(", "),
            owners = if selected.is_some() {
                "(SELECT DISTINCT value FROM json_each(?1)) requested JOIN owners o ON o.owner_id = requested.value"
            } else {
                "owners o"
            },
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let bindings: &[&dyn rusqlite::ToSql] = match &selected {
            Some(selected) => &[selected],
            None => &[],
        };
        let mut hours = BTreeMap::new();
        for row in stmt.query_map(bindings, |r| Ok((r.get::<_, String>(0)?, call_at(r, 1, None)?)))? {
            let (owner, mut call) = row?;
            call.model_provider = threads.get(&call.thread_id).and_then(|t| t.facts.model_provider.clone());
            let (tier, lines) = codex_call_cost(&call);
            let hour = call.ts / 3_600_000;
            let sub = owner != call.thread_id;
            let model = call.model.unwrap_or_default();
            let key = (owner, hour, model.clone(), call.model_provider.clone(), tier, sub);
            let hour = hours.entry(key).or_insert_with(|| CodexHourly { hour, model, model_provider: call.model_provider, tier, sub, ..Default::default() });
            hour.totals.record(&call.tokens, lines);
            hour.cost_breakdown.record(lines);
        }
        for ((owner, ..), hour) in hours {
            out.entry(owner.clone()).or_insert_with(|| CodexSessionUsage { id: owner, ..Default::default() }).hours.push(hour);
        }
        let with_calls: HashSet<String> =
            self.conn.prepare("SELECT DISTINCT thread_id FROM responses")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for (id, t) in &threads {
            let Some(tokens) = t.facts.tokens_used.filter(|_| !with_calls.contains(id) && wants(id)) else { continue };
            out.entry(id.clone()).or_insert_with(|| CodexSessionUsage { id: id.clone(), ..Default::default() }).client_total =
                Some(ClientTotal { tokens, source: ClientTotalSource::StateDatabase });
        }
        if let Some(wanted) = wanted {
            for id in wanted {
                out.entry(id.to_owned()).or_insert_with(|| CodexSessionUsage { id: id.to_owned(), ..Default::default() });
            }
        }
        for usage in out.values_mut() {
            usage.thread = threads.remove(&usage.id);
        }
        Ok(out.into_values().collect())
    }

    /// Read changes since the previous call on this connection. Local writes collect both
    /// owner keys as they commit. SQLite's data version detects commits from other connections.
    pub(crate) fn usage_update(&self) -> Result<Option<CodexUsageUpdate>> {
        let mut reader = self.usage_reader.borrow_mut();
        // Read the version before the snapshot. A concurrent commit can then cause a redundant
        // full read next time, but cannot leave the reader on an older snapshot with a newer version.
        let data_version = self.conn.pragma_query_value(None, "data_version", |r| r.get(0))?;
        let full = reader.as_ref().is_none_or(|r| r.data_version != data_version);
        let ids = reader.as_ref().filter(|_| !full).map(|r| r.changed.iter().cloned().collect::<Vec<_>>());
        if ids.as_ref().is_some_and(Vec::is_empty) {
            return Ok(None);
        }
        let tx = self.conn.unchecked_transaction()?;
        let sessions = self.usage(ids.as_deref())?;
        tx.commit()?;
        *reader = Some(UsageReader { data_version, changed: BTreeSet::new() });
        Ok(Some(CodexUsageUpdate { sessions, full }))
    }

    /// How many responses the ledger has of each thread.
    pub fn response_counts(&self) -> Result<HashMap<String, u64>> {
        let mut stmt = self.conn.prepare("SELECT thread_id, count(*) FROM responses GROUP BY thread_id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The responses of `threads`, each thread's in its order.
    pub fn calls(&self, threads: &[String]) -> Result<Vec<CodexCall>> {
        let mut stmt = self.conn.prepare_cached(&format!("SELECT {CALL_COLUMNS} FROM responses WHERE thread_id = ?1 ORDER BY seq, response_id"))?;
        let mut out = Vec::new();
        for thread in threads {
            for call in stmt.query_map([thread], |r| call_at(r, 0, None))? {
                out.push(call?);
            }
        }
        Ok(out)
    }

    /// The owner of each thread the ledger has one of.
    pub fn owners(&self) -> Result<HashMap<String, String>> {
        let mut stmt = self.conn.prepare("SELECT thread_id, owner_id FROM owners")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Add what an index (`source`: an index of any schema, an older version's, a read-only
    /// backup) has of Codex's usage and the ledger lacks, including calls kept for deleted
    /// subagents. An index without them gives nothing; the source is only read.
    pub fn salvage_from(&self, source: &Connection) -> Result<()> {
        self.record_usage(&index_recovery_batch(source, None)?, Record::Missing)
    }
}

/// Restore the executing thread's provider. A retained call can be all that survives of its
/// thread. When the ledger still has that thread, only fill an absent provider in its facts.
fn restore_providers(tx: &Connection, calls: &[CodexCall], now: i64) -> Result<()> {
    let mut seen = HashSet::new();
    let mut put = tx.prepare_cached(
        "INSERT INTO threads (id, facts, facts_from, seen_at) VALUES (?1, ?2, 'rollout', ?3)
         ON CONFLICT (id) DO UPDATE SET facts = json_set(threads.facts, '$.model_provider', json_extract(excluded.facts, '$.model_provider'))
         WHERE nullif(trim(json_extract(threads.facts, '$.model_provider')), '') IS NULL",
    )?;
    for call in calls {
        let Some(provider) = call.model_provider.as_deref().filter(|p| !p.trim().is_empty()) else { continue };
        if seen.insert(call.thread_id.as_str()) {
            let facts = CodexThread { model_provider: Some(provider.to_owned()), facts_from: CodexSource::Rollout, ..Default::default() };
            put.execute(params![call.thread_id, serde_json::to_string(&facts)?, now])?;
        }
    }
    Ok(())
}

/// Read recovery evidence from both index projections. A scan can limit the live side to threads
/// short of calls. Always inspect retained children: a matching count can conceal missing keys
/// or fields, and these threads may have no other source of evidence.
pub(crate) fn index_recovery_batch(source: &Connection, live_threads: Option<&BTreeSet<String>>) -> Result<UsageBatch> {
    let mut batch = UsageBatch::default();
    if !live_threads.is_some_and(BTreeSet::is_empty) && has_index_table(source, "codex_calls")? {
        batch.calls = index_calls(source, live_threads)?;
    }
    let mut retained_owners = Vec::new();
    if has_index_table(source, "codex_retained_children")? {
        let mut stmt = source.prepare("SELECT thread_id, owner_id, calls FROM codex_retained_children")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
        for row in rows {
            let (thread_id, owner_key, data) = row?;
            let calls: Vec<CodexCall> = serde_json::from_str(&data)?;
            if calls.is_empty() {
                continue;
            }
            let parent_id = calls.iter().rev().find_map(|c| c.session_id.as_ref().filter(|p| **p != thread_id)).cloned();
            let relation_from = parent_id.as_ref().map(|_| Relation::Record);
            let owner_id = SessionId::from_row_key(&owner_key).native().to_owned();
            retained_owners.push(OwnerEdge { thread_id, owner_id, parent_id, relation_from });
            batch.calls.extend(calls);
        }
    }
    if !batch.calls.is_empty() && !live_threads.is_some_and(BTreeSet::is_empty) {
        // A rebuild keeps the live rows' owners. Restore them even when the only surviving
        // calls are in the retained projection: rereading a live child may leave its owner unchanged.
        batch.owners = index_owners(source)?.into_iter().filter(|e| live_threads.is_none_or(|t| t.contains(&e.thread_id))).collect();
    }
    batch.owners.extend(retained_owners);
    Ok(batch)
}

fn has_index_table(source: &Connection, table: &str) -> Result<bool> {
    Ok(source.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", [table], |_| Ok(())).optional()?.is_some())
}

/// `responses` columns `call_at` reads, in its order.
pub(crate) const CALL_COLUMNS: &str = "thread_id, response_id, session_id, turn_id, root_turn_id, seq, turn_seq, ordinal, ts, model, model_from, \
     input, cached, cache_write, output, reasoning, total, window, matched";

/// The index's `codex_calls` columns in `CALL_COLUMNS`' order (the thread is its row key, read
/// apart; the first column stands in for it).
pub(crate) const INDEX_CALL_COLUMNS: &str = "response_id, response_id, record_session, turn_id, root_turn_id, seq, turn_seq, ordinal, ts, \
     model, model_from, input, cached, cache_write, output, reasoning, total, window, matched";

/// A call from `CALL_COLUMNS` (or `INDEX_CALL_COLUMNS`) starting
/// at column `at`; `thread` replaces the first column when the source keys it otherwise.
pub(crate) fn call_at(r: &Row, at: usize, thread: Option<String>) -> rusqlite::Result<CodexCall> {
    let n = |ix: usize| -> rusqlite::Result<Option<u64>> { Ok(r.get::<_, Option<i64>>(at + ix)?.map(|n| n as u64)) };
    Ok(CodexCall {
        thread_id: match thread {
            Some(t) => t,
            None => r.get(at)?,
        },
        response_id: r.get(at + 1)?,
        session_id: r.get(at + 2)?,
        turn_id: r.get(at + 3)?,
        root_turn_id: r.get(at + 4)?,
        seq: r.get(at + 5)?,
        turn_seq: r.get(at + 6)?,
        ordinal: r.get(at + 7)?,
        ts: r.get(at + 8)?,
        model: r.get(at + 9)?,
        model_provider: None,
        model_from: ModelSource::parse(&r.get::<_, String>(at + 10)?),
        tokens: CodexTokens { input: n(11)?, cached: n(12)?, cache_write: n(13)?, output: n(14)?, reasoning: n(15)?, total: n(16)? },
        window: n(17)?,
        matched: r.get(at + 18)?,
    })
}

/// The index's Codex calls (`codex_calls`, rows keyed `codex:<thread>`), of `threads` or all.
fn index_calls(source: &Connection, threads: Option<&BTreeSet<String>>) -> Result<Vec<CodexCall>> {
    let (provider, join) = if has_index_table(source, "codex_threads")? {
        ("json_extract(t.data, '$.model_provider')", "LEFT JOIN codex_threads t ON t.session_id = c.session_id")
    } else {
        ("NULL", "")
    };
    let mut stmt = source.prepare(&format!(
        "SELECT c.session_id, {INDEX_CALL_COLUMNS}, {provider}
         FROM codex_calls c {join} ORDER BY c.session_id, seq, response_id"
    ))?;
    let mut out = Vec::new();
    for row in stmt.query_map([], |r| {
        let key: String = r.get(0)?;
        let thread = key.strip_prefix("codex:").unwrap_or(&key).to_string();
        let mut call = call_at(r, 1, Some(thread))?;
        call.model_provider = r.get(20)?;
        Ok(call)
    })? {
        let call = row?;
        if threads.is_none_or(|t| t.contains(&call.thread_id)) {
            out.push(call);
        }
    }
    Ok(out)
}

/// The owners the index's Codex rows name (`sessions.usage_owner`); none from an index without.
fn index_owners(source: &Connection) -> Result<Vec<OwnerEdge>> {
    let has_column = source
        .prepare("SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'usage_owner'")?
        .query_row([], |_| Ok(()))
        .optional()?
        .is_some();
    if !has_column {
        return Ok(Vec::new());
    }
    let mut stmt = source.prepare("SELECT native_id, usage_owner FROM sessions WHERE provider = 'codex' AND usage_owner IS NOT NULL")?;
    let rows = stmt.query_map([], |r| {
        let (thread, owner): (String, String) = (r.get(0)?, r.get(1)?);
        let owner = owner.strip_prefix("codex:").unwrap_or(&owner).to_string();
        Ok(OwnerEdge { thread_id: thread, owner_id: owner.clone(), parent_id: Some(owner), relation_from: None })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// An hourly row from column `at` on: hour, model, sub, responses, input, cache read, cache
/// write, output, reasoning, unsplit.
const INSERT_RESPONSE: &str = "INSERT INTO responses (thread_id, response_id, session_id, turn_id, root_turn_id, seq, turn_seq, ordinal,
        ts, model, model_from, input, cached, cache_write, output, reasoning, total, window, matched, seen_at)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)";

static UPSERT_RESPONSE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{INSERT_RESPONSE} ON CONFLICT (thread_id, response_id) DO UPDATE SET
            session_id = coalesce(excluded.session_id, session_id), turn_id = coalesce(excluded.turn_id, turn_id),
            root_turn_id = coalesce(excluded.root_turn_id, root_turn_id), seq = excluded.seq,
            turn_seq = coalesce(excluded.turn_seq, turn_seq), ordinal = coalesce(excluded.ordinal, ordinal),
            ts = coalesce(nullif(excluded.ts, 0), ts), seen_at = excluded.seen_at, {}",
        response_evidence_updates(Record::Read)
    )
});

static SALVAGE_RESPONSE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{INSERT_RESPONSE} ON CONFLICT (thread_id, response_id) DO UPDATE SET {}",
        response_evidence_updates(Record::Missing)
    )
});

/// Merge the columns common to the ledger and the index. A read that omits any previously
/// observed token field can only fill gaps. With equal or better coverage it can correct
/// the previous counts. Zero is evidence in both cases. A salvaged copy only fills gaps,
/// and a model inferred from a weaker source cannot replace a better one.
pub(crate) fn response_evidence_updates(mode: Record) -> String {
    const TOKEN_FIELDS: [&str; 6] = ["input", "cached", "cache_write", "output", "reasoning", "total"];
    let weaker = TOKEN_FIELDS
        .map(|field| format!("({field} IS NOT NULL AND excluded.{field} IS NULL)"))
        .join(" OR ");
    let mut updates = Vec::new();
    for field in TOKEN_FIELDS.into_iter().chain(["matched"]) {
        let value = match mode {
            Record::Read => format!("coalesce(CASE WHEN {weaker} THEN {field} ELSE excluded.{field} END, {field}, excluded.{field})"),
            Record::Missing => format!("coalesce({field}, excluded.{field})"),
        };
        updates.push(format!("{field} = {value}"));
    }
    let window = match mode {
        Record::Read => "excluded.window",
        Record::Missing => "coalesce(window, excluded.window)",
    };
    updates.push(format!("window = {window}"));
    let rank = |source| format!("CASE {source} WHEN 'turn' THEN 3 WHEN 'previous' THEN 2 WHEN 'state' THEN 1 ELSE 0 END");
    let direct = match mode {
        Record::Read => " OR (excluded.model_from = 'turn' AND model_from = 'turn')",
        Record::Missing => "",
    };
    let better = format!("excluded.model IS NOT NULL AND (model IS NULL OR {} > {}{direct})", rank("excluded.model_from"), rank("model_from"));
    for field in ["model", "model_from"] {
        updates.push(format!("{field} = CASE WHEN {better} THEN excluded.{field} ELSE {field} END"));
    }
    updates.join(", ")
}

/// One owner's hourly rows from its threads' responses (`ledger_usage.sql` says what each sums).
const REFRESH_HOURLY: &str = "INSERT INTO usage_hourly (owner_id, hour, model, sub, responses, input, cache_read, cache_write, output,
        reasoning, unsplit)
    SELECT owner_id, ts / 3600000, coalesce(model, ''), thread_id <> owner_id, count(*),
        sum(CASE WHEN splits THEN input - cached - cache_write ELSE coalesce(input, 0) END),
        sum(CASE WHEN splits THEN cached ELSE 0 END),
        sum(CASE WHEN splits THEN cache_write ELSE 0 END),
        sum(coalesce(output, 0)), sum(coalesce(reasoning, 0)),
        sum(NOT (splits AND output IS NOT NULL AND reasoning IS NOT NULL AND reasoning <= output))
    FROM (SELECT o.owner_id, r.*, coalesce(r.input IS NOT NULL AND r.cached IS NOT NULL AND r.cache_write IS NOT NULL
                AND r.cached + r.cache_write <= r.input, 0) AS splits
          FROM responses r JOIN owners o ON o.thread_id = r.thread_id WHERE o.owner_id = ?1)
    GROUP BY 2, 3, 4";

/// The `meta` key of `CodexLedger::observed`.
const OBSERVED: &str = "observed";

/// `CodexLedger::write`'s rule for a row in one statement.
const UPSERT: &str = "INSERT INTO threads (id, project_path, cwd, title, first_prompt, started_at, updated_at, model, cli_version,
        git_branch, facts, facts_from, seen_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
    ON CONFLICT (id) DO UPDATE SET project_path = excluded.project_path, cwd = excluded.cwd, title = excluded.title,
        first_prompt = excluded.first_prompt, started_at = excluded.started_at, updated_at = excluded.updated_at,
        model = excluded.model, cli_version = excluded.cli_version, git_branch = excluded.git_branch,
        facts = CASE
            WHEN nullif(trim(json_extract(excluded.facts, '$.model_provider')), '') IS NULL
             AND nullif(trim(json_extract(threads.facts, '$.model_provider')), '') IS NOT NULL
            THEN json_set(excluded.facts, '$.model_provider', json_extract(threads.facts, '$.model_provider'))
            ELSE excluded.facts
        END,
        facts_from = excluded.facts_from, seen_at = excluded.seen_at
    WHERE excluded.facts_from = 'state'";

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    s.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: &str, from: CodexSource, title: &str) -> LedgerThread {
        LedgerThread {
            id: id.into(),
            project_path: Some("/p".into()),
            cwd: Some("/p".into()),
            title: Some(title.into()),
            first_prompt: String::new(),
            started_at: Some(1),
            updated_at: 2,
            model: None,
            cli_version: None,
            git_branch: None,
            facts: CodexThread { facts_from: from, ..Default::default() },
        }
    }

    #[test]
    fn the_state_database_s_facts_replace_and_a_rollout_s_only_add() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("usage-ledger-codex.sqlite");
        let ledger = CodexLedger::open(&path).unwrap();
        let write = |rows: &[LedgerThread]| assert!(ledger.write(rows, ledger.observed().unwrap()).unwrap());
        write(&[thread("a", CodexSource::Rollout, "from rollout"), thread("b", CodexSource::State, "b1")]);
        write(&[thread("a", CodexSource::State, "from state"), thread("b", CodexSource::Rollout, "b2")]);
        write(&[thread("a", CodexSource::Rollout, "rollout again")]);
        let rows = CodexLedger::open(&path).unwrap().threads().unwrap();
        assert_eq!(rows["a"].title.as_deref(), Some("from state"), "over a rollout's");
        assert_eq!(rows["b"].title.as_deref(), Some("b1"));
        assert_eq!(rows["a"].facts.facts_from, CodexSource::State);
    }

    #[test]
    fn missing_provider_does_not_overwrite_an_observed_provider() {
        let ledger = CodexLedger::open_in_memory().unwrap();
        let mut row = thread("a", CodexSource::State, "old title");
        row.facts.model_provider = Some("openai".to_owned());
        assert!(ledger.write(&[row.clone()], ledger.observed().unwrap()).unwrap());
        row.title = Some("new title".to_owned());
        row.facts.model_provider = Some(" ".to_owned());
        assert!(ledger.write(&[row], ledger.observed().unwrap()).unwrap());
        let threads = ledger.threads().unwrap();
        assert_eq!(threads["a"].title.as_deref(), Some("new title"));
        assert_eq!(threads["a"].facts.model_provider.as_deref(), Some("openai"));
    }

    /// Two scans read the ledger's count before reading Codex; the first to record stands, and
    /// the other writes nothing, as its read may be the later one. A scan that finds nothing to
    /// change records all the same.
    #[test]
    fn a_scan_that_read_before_another_recorded_writes_nothing() {
        let ledger = CodexLedger::open_in_memory().unwrap();
        let read = ledger.observed().unwrap();
        assert!(ledger.write(&[thread("a", CodexSource::State, "first to record")], read).unwrap());
        assert!(!ledger.write(&[thread("a", CodexSource::State, "second")], read).unwrap());
        assert_eq!(ledger.threads().unwrap()["a"].title.as_deref(), Some("first to record"));
        let read = ledger.observed().unwrap();
        assert!(ledger.write(&[], read).unwrap(), "nothing changed, still an observation");
        assert!(!ledger.write(&[thread("a", CodexSource::State, "read before it")], read).unwrap());
        assert_eq!(ledger.threads().unwrap()["a"].title.as_deref(), Some("first to record"));
    }

    #[test]
    fn a_damaged_ledger_is_moved_aside_and_a_newer_one_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("usage-ledger-codex.sqlite");
        std::fs::write(&path, b"garbage that is no database").unwrap();
        assert!(CodexLedger::open(&path).unwrap().threads().unwrap().is_empty());
        let kept: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert!(kept.iter().any(|n| n.starts_with("usage-ledger-codex.corrupt-")), "{kept:?}");

        let newer = tmp.path().join("newer.sqlite");
        Connection::open(&newer).unwrap().execute_batch("PRAGMA user_version = 9;").unwrap();
        let e = CodexLedger::open(&newer).err().unwrap();
        assert!(e.downcast_ref::<NewerCodexLedger>().is_some());
    }
}

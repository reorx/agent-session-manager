//! ASM's Antigravity CLI ledger (`usage-ledger-agy.sqlite` beside the index,
//! `paths::agy_ledger_path`): what each agy conversation looked like when ASM last saw it, and
//! (version 2) every model response its log told, with the conversation its usage counts under.
//! Conversations that disappear from `conversation_summaries.db` stay visible as deleted History
//! rows with their original project, title, and timestamps, even when `history.jsonl` has no
//! follow-up lines for them (decision 14 / S5), and their usage stays counted, through rebuilds
//! of the index too. Schema in `ledger.sql` (version 1) and `ledger_usage.sql` (version 2).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::transcript::MAX_COUNT;
use crate::model::{AgyCall, AgySession, AgySource, HourlyUsage, LedgerSession, SessionId, SessionUsage, Tokens, UNKNOWN_PROJECT};

pub const AGY_LEDGER_VERSION: i32 = 2;
const SCHEMA: &str = include_str!("ledger.sql");
/// Version 2's tables: the second half of a new ledger, and the migration from version 1.
const USAGE_SCHEMA: &str = include_str!("ledger_usage.sql");
const OBSERVED: &str = "observed";

/// What a scan hands the ledger of agy's usage, recorded in one transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageBatch {
    pub calls: Vec<AgyCall>,
    pub owners: Vec<OwnerEdge>,
}

impl UsageBatch {
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty() && self.owners.is_empty()
    }
}

/// The conversation a conversation's usage counts under, and the parent agy names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerEdge {
    pub conversation_id: String,
    pub owner_id: String,
    pub parent_id: Option<String>,
}

/// How `record_usage` treats a response or an owner the ledger has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Record {
    /// Read from a log now: replace what the ledger has of it.
    Read,
    /// Copied from an index: add only what the ledger lacks.
    Missing,
}

const UPSERT: &str = "INSERT INTO conversations (source_root, id, project_path, cwd, title, first_prompt, started_at, updated_at, model, git_branch, user_msg_count, facts, facts_from, seen_at)
 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
 ON CONFLICT (source_root, id) DO UPDATE SET
    project_path = excluded.project_path,
    cwd = excluded.cwd,
    title = excluded.title,
    first_prompt = excluded.first_prompt,
    started_at = excluded.started_at,
    updated_at = excluded.updated_at,
    model = excluded.model,
    git_branch = excluded.git_branch,
    user_msg_count = excluded.user_msg_count,
    facts = excluded.facts,
    facts_from = excluded.facts_from,
    seen_at = excluded.seen_at
 WHERE excluded.facts_from = 'summary_db'";

/// An agy ledger of a version this build does not know: left alone, not used.
#[derive(Debug)]
pub struct NewerAgyLedger(pub i32);
impl std::fmt::Display for NewerAgyLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Antigravity ledger version {} is newer than {AGY_LEDGER_VERSION}", self.0)
    }
}
impl std::error::Error for NewerAgyLedger {}

/// What the ledger keeps of a conversation (scoped by canonical `source_root`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerConversation {
    /// Canonical agy root this conversation was observed under (`PRIMARY KEY (source_root, id)`).
    pub source_root: String,
    pub id: String,
    pub project_path: Option<String>,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub first_prompt: String,
    pub started_at: Option<i64>,
    pub updated_at: i64,
    pub model: Option<String>,
    pub git_branch: Option<String>,
    /// Last known prompt count (from `transcript_full.jsonl` `USER_INPUT` lines or `history.jsonl`).
    pub user_msg_count: u32,
    pub facts: AgySession,
}

pub struct AgyLedger {
    conn: Connection,
}

impl AgyLedger {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, Duration::from_secs(5))
    }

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
        if version > AGY_LEDGER_VERSION {
            return Err(NewerAgyLedger(version).into());
        }
        conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))?;
        conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
        let ledger = AgyLedger { conn };
        ledger.migrate()?;
        Ok(ledger)
    }

    pub fn open_in_memory() -> Result<Self> {
        let ledger = AgyLedger { conn: Connection::open_in_memory()? };
        ledger.migrate()?;
        Ok(ledger)
    }

    fn migrate(&self) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let version: i32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > AGY_LEDGER_VERSION {
            return Err(NewerAgyLedger(version).into());
        }
        if version == AGY_LEDGER_VERSION {
            return Ok(());
        }
        if version == 0 {
            tx.execute_batch(SCHEMA)?;
        }
        if version < 2 {
            tx.execute_batch(USAGE_SCHEMA)?;
        }
        tx.pragma_update(None, "user_version", AGY_LEDGER_VERSION)?;
        tx.commit()?;
        Ok(())
    }

    pub fn quarantine(path: &Path) -> Result<()> {
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S-%f");
        let target = path.with_file_name(format!("usage-ledger-agy.corrupt-{stamp}.sqlite"));
        for suffix in ["", "-wal", "-shm"] {
            let source = suffixed(path, suffix);
            if source.exists() {
                std::fs::rename(&source, suffixed(&target, suffix))?;
            }
        }
        Ok(())
    }

    /// What an existing ledger at `path` has for `source_root`, for a reader that must not change
    /// ASM's files (`asm transcript`): a query-only connection that never creates, migrates or
    /// repairs it. `None` without a ledger, or with one this build does not use: a newer one (left
    /// alone, as `Db` leaves it) or a damaged one (the next scan sets it aside and starts empty).
    /// Read-write underneath for the reason `Db::open_read_only` gives.
    pub fn read_existing(path: &Path, source_root: &str) -> Result<Option<HashMap<String, LedgerConversation>>> {
        if !path.is_file() {
            return Ok(None);
        }
        match Self::query_existing(path, source_root) {
            Err(e) if crate::ledger::corrupt(&e) => Ok(None),
            result => result,
        }
    }

    fn query_existing(path: &Path, source_root: &str) -> Result<Option<HashMap<String, LedgerConversation>>> {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)?;
        conn.execute_batch("PRAGMA query_only = ON;")?;
        conn.busy_timeout(Duration::from_secs(2))?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 || version > AGY_LEDGER_VERSION {
            return Ok(None);
        }
        Ok(Some(AgyLedger { conn }.conversations_for_root(source_root)?))
    }

    /// Every conversation the ledger has for `source_root`, by native id.
    pub fn conversations_for_root(&self, source_root: &str) -> Result<HashMap<String, LedgerConversation>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {CONVERSATION_COLUMNS} FROM conversations WHERE source_root = ?1"))?;
        let rows = stmt.query_map([source_root], conversation_at)?;
        let mut out = HashMap::new();
        for row in rows {
            let row = row?;
            out.insert(row.id.clone(), row);
        }
        Ok(out)
    }

    /// How many scans have recorded here: read before reading agy's files, handed back to `write`.
    pub fn observed(&self) -> Result<i64> {
        let value: Option<String> = self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [OBSERVED], |r| r.get(0)).optional()?;
        Ok(value.and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    /// Record what a scan read of agy if `observed` is still `read_before`; returns `false` and
    /// writes nothing when another scan recorded since. Always increments `observed` when it wins,
    /// even with `rows` empty, so an earlier scan cannot overwrite a later unchanged observation.
    pub fn write(&self, rows: &[LedgerConversation], read_before: i64) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if self.observed()? != read_before {
            return Ok(false);
        }
        let now = chrono::Utc::now().timestamp_millis();
        {
            let mut stmt = tx.prepare(UPSERT)?;
            for c in rows {
                let from = match c.facts.facts_from {
                    AgySource::SummaryDb => "summary_db",
                    _ => "transcript",
                };
                stmt.execute(params![
                    c.source_root,
                    c.id,
                    c.project_path,
                    c.cwd,
                    c.title,
                    c.first_prompt,
                    c.started_at,
                    c.updated_at,
                    c.model,
                    c.git_branch,
                    c.user_msg_count,
                    serde_json::to_string(&c.facts)?,
                    from,
                    now
                ])?;
            }
        }
        tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![OBSERVED, (read_before + 1).to_string()],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Record `batch` in one transaction: the owners, the responses (keyed by conversation and
    /// step, so a response told again counts once, whichever index or log tells it); then the
    /// hourly rows of every owner whose responses or conversations changed, rewritten from the
    /// responses. A conversation with no owner yet counts under itself. Two scans recording the
    /// same responses at once, or one again after its index did not commit, leave what one leaves.
    pub fn record_usage(&self, batch: &UsageBatch, mode: Record) -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let mut affected: BTreeSet<String> = BTreeSet::new();
        {
            let mut current = tx.prepare_cached("SELECT owner_id FROM owners WHERE conversation_id = ?1")?;
            let mut upsert = tx.prepare_cached(match mode {
                Record::Read => {
                    "INSERT INTO owners (conversation_id, owner_id, parent_id) VALUES (?1, ?2, ?3)
                     ON CONFLICT (conversation_id) DO UPDATE SET owner_id = excluded.owner_id, parent_id = excluded.parent_id"
                }
                Record::Missing => "INSERT OR IGNORE INTO owners (conversation_id, owner_id, parent_id) VALUES (?1, ?2, ?3)",
            })?;
            for e in &batch.owners {
                if let Some(owner) = current.query_row([&e.conversation_id], |r| r.get::<_, String>(0)).optional()? {
                    affected.insert(owner);
                }
                upsert.execute(params![e.conversation_id, e.owner_id, e.parent_id])?;
                affected.insert(e.owner_id.clone());
            }
        }
        let now = chrono::Utc::now().timestamp_millis();
        let mut conversations: HashSet<&str> = HashSet::new();
        {
            let mut upsert = tx.prepare_cached(match mode {
                Record::Read => UPSERT_RESPONSE,
                Record::Missing => SALVAGE_RESPONSE,
            })?;
            for c in &batch.calls {
                upsert.execute(params![
                    c.conversation_id,
                    c.step_index,
                    c.turn,
                    c.ts,
                    c.model,
                    c.input as i64,
                    c.cache_read as i64,
                    c.output as i64,
                    now
                ])?;
                conversations.insert(&c.conversation_id);
            }
        }
        {
            let mut own = tx.prepare_cached("INSERT OR IGNORE INTO owners (conversation_id, owner_id) VALUES (?1, ?1)")?;
            let mut owner = tx.prepare_cached("SELECT owner_id FROM owners WHERE conversation_id = ?1")?;
            for &conversation in &conversations {
                own.execute([conversation])?;
                affected.insert(owner.query_row([conversation], |r| r.get(0))?);
            }
        }
        for owner in &affected {
            tx.prepare_cached("DELETE FROM usage_hourly WHERE owner_id = ?1")?.execute([owner])?;
            tx.prepare_cached(REFRESH_HOURLY)?.execute([owner])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The usage of owners `ids` (`None`: of every one) in Claude's format, by UTC hour, model,
    /// whether a subagent's and whether the prompt is past the model's own long-prompt threshold
    /// (`pricing::agy_long_prompt`, as the index's groups; worked out from each response, not from
    /// `usage_hourly`, so a later price rule needs no migration), priced at `pricing::agy_price`
    /// (`usage::hour_totals`), with
    /// what the ledger last saw of the owner. An owner is named by its row key (`agy:<id>`), so it
    /// sits beside Claude's sessions in one `UsageData`. An explicit list includes an empty entry
    /// for an owner with no usage, so an incremental consumer can drop it.
    pub fn usage(&self, ids: Option<&[String]>) -> Result<Vec<SessionUsage>> {
        let selected = ids.map(serde_json::to_string).transpose()?;
        let sql = format!(
            "SELECT o.owner_id, {CALL_COLUMNS_R} FROM {owners} JOIN responses r ON r.conversation_id = o.conversation_id",
            owners = match selected {
                Some(_) => "(SELECT DISTINCT value FROM json_each(?1)) requested JOIN owners o ON o.owner_id = requested.value",
                None => "owners o",
            },
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let bindings: &[&dyn rusqlite::ToSql] = match &selected {
            Some(selected) => &[selected],
            None => &[],
        };
        let mut hours: BTreeMap<(String, i64, String, bool, bool), HourlyUsage> = BTreeMap::new();
        for row in stmt.query_map(bindings, |r| Ok((r.get::<_, String>(0)?, call_at(r, 1)?)))? {
            let (owner, call) = row?;
            let hour = call.ts.div_euclid(3_600_000);
            let model = call.model.clone().unwrap_or_default();
            let sub = owner != call.conversation_id;
            let long = crate::pricing::agy_long_prompt(&model, call.input_total());
            let h = hours.entry((owner, hour, model.clone(), sub, long)).or_insert_with(|| HourlyUsage {
                hour,
                model,
                fast: false,
                long_prompt: long,
                sub,
                ..Default::default()
            });
            h.responses += 1;
            h.tokens.add(&Tokens { input: call.input, cache_read: call.cache_read, output: call.output, ..Default::default() });
        }
        let mut out: BTreeMap<String, Vec<HourlyUsage>> = BTreeMap::new();
        for ((owner, ..), hour) in hours {
            out.entry(owner).or_default().push(hour);
        }
        for id in ids.into_iter().flatten() {
            out.entry(id.clone()).or_default();
        }
        let sessions = self.latest_conversations()?;
        Ok(out
            .into_iter()
            .map(|(id, hours)| SessionUsage { session: ledger_session(&id, sessions.get(&id)), hours })
            .collect())
    }

    /// The latest record of each conversation, whichever agy root it was seen under.
    fn latest_conversations(&self) -> Result<HashMap<String, LedgerConversation>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {CONVERSATION_COLUMNS} FROM conversations ORDER BY seen_at, source_root"))?;
        let mut out = HashMap::new();
        for row in stmt.query_map([], conversation_at)? {
            let row = row?;
            out.insert(row.id.clone(), row);
        }
        Ok(out)
    }

    /// How many responses the ledger has of each conversation.
    pub fn response_counts(&self) -> Result<HashMap<String, u64>> {
        let mut stmt = self.conn.prepare("SELECT conversation_id, count(*) FROM responses GROUP BY conversation_id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The responses of `conversations`, each conversation's by step, as a read of the log would
    /// count them now: a count past `transcript::MAX_COUNT` (an index of version 27 recorded them as
    /// read) is 0, the field missing. A response with every count past it stays a call: the ledger
    /// counts it, and an index with fewer calls than the ledger would be given them every scan.
    pub fn calls(&self, conversations: &[String]) -> Result<Vec<AgyCall>> {
        let mut stmt = self.conn.prepare_cached(&format!("SELECT {CALL_COLUMNS} FROM responses WHERE conversation_id = ?1 ORDER BY step_index"))?;
        let mut out = Vec::new();
        for conversation in conversations {
            for call in stmt.query_map([conversation], |r| call_at(r, 0))? {
                let mut call = call?;
                for n in [&mut call.input, &mut call.cache_read, &mut call.output] {
                    if *n > MAX_COUNT {
                        *n = 0;
                    }
                }
                out.push(call);
            }
        }
        Ok(out)
    }

    /// The owner of each conversation the ledger has one of.
    pub fn owners(&self) -> Result<HashMap<String, String>> {
        let mut stmt = self.conn.prepare("SELECT conversation_id, owner_id FROM owners")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Add what an index (`source`: an index of any schema, an older version's, a read-only
    /// backup) has of agy's usage and the ledger lacks. An index without it gives nothing; the
    /// source is only read.
    pub fn salvage_from(&self, source: &Connection) -> Result<()> {
        self.record_usage(&index_recovery_batch(source, None)?, Record::Missing)
    }
}

/// What the ledger keeps of owner `id` (a native id) for the Usage view, keyed by its row key.
fn ledger_session(id: &str, c: Option<&LedgerConversation>) -> LedgerSession {
    let project_path = c.and_then(|c| c.project_path.clone()).filter(|p| !p.is_empty());
    LedgerSession {
        id: SessionId::agy(id).row_key().to_string(),
        project_key: project_path.clone().unwrap_or_else(|| UNKNOWN_PROJECT.to_string()),
        project_path,
        title: c
            .and_then(|c| c.title.clone().filter(|t| !t.trim().is_empty()))
            .or_else(|| c.map(|c| c.first_prompt.clone()))
            .unwrap_or_default(),
        entrypoint: None,
        is_background: false,
        started_at: c.and_then(|c| c.started_at),
        updated_at: c.map(|c| c.updated_at).unwrap_or(0),
    }
}

/// The index's agy usage as a batch for the ledger: the calls of `agy_calls` (of the conversations
/// `only`, or all) and the owners its agy rows name (`sessions.usage_owner`). None from an index
/// without them.
pub(crate) fn index_recovery_batch(source: &Connection, only: Option<&BTreeSet<String>>) -> Result<UsageBatch> {
    let mut batch = UsageBatch::default();
    if only.is_some_and(BTreeSet::is_empty) || !has_index_table(source, "agy_calls")? {
        return Ok(batch);
    }
    let mut stmt = source.prepare(&format!("SELECT {INDEX_CALL_COLUMNS} FROM agy_calls ORDER BY session_id, step_index"))?;
    for row in stmt.query_map([], |r| call_at(r, 0))? {
        let mut call = row?;
        call.conversation_id = SessionId::from_row_key(&call.conversation_id).native().to_string();
        if only.is_none_or(|o| o.contains(&call.conversation_id)) {
            batch.calls.push(call);
        }
    }
    if batch.calls.is_empty() {
        return Ok(batch);
    }
    let parent = match has_index_table(source, "agy_sessions")? {
        true => "(SELECT json_extract(a.data, '$.parent_id') FROM agy_sessions a WHERE a.session_id = s.id)",
        false => "NULL",
    };
    let mut stmt = source.prepare(&format!(
        "SELECT s.native_id, s.usage_owner, {parent} FROM sessions s WHERE s.provider = 'agy' AND s.usage_owner IS NOT NULL"
    ))?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))?;
    for row in rows {
        let (conversation_id, owner, parent_id) = row?;
        if only.is_none_or(|o| o.contains(&conversation_id)) {
            let owner_id = SessionId::from_row_key(&owner).native().to_string();
            batch.owners.push(OwnerEdge { conversation_id, owner_id, parent_id });
        }
    }
    Ok(batch)
}

fn has_index_table(source: &Connection, table: &str) -> Result<bool> {
    Ok(source.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", [table], |_| Ok(())).optional()?.is_some())
}

/// `responses` columns `call_at` reads, in its order.
const CALL_COLUMNS: &str = "conversation_id, step_index, turn, ts, model, input, cache_read, output";
const CALL_COLUMNS_R: &str = "r.conversation_id, r.step_index, r.turn, r.ts, r.model, r.input, r.cache_read, r.output";
/// The index's `agy_calls` columns in `CALL_COLUMNS`' order (the conversation is its row key).
pub(crate) const INDEX_CALL_COLUMNS: &str = "session_id, step_index, turn, ts, model, input, cache_read, output";

/// A call from `CALL_COLUMNS` (or `INDEX_CALL_COLUMNS`) starting at column `at`.
pub(crate) fn call_at(r: &Row, at: usize) -> rusqlite::Result<AgyCall> {
    let n = |ix: usize| -> rusqlite::Result<u64> { Ok(r.get::<_, i64>(at + ix)?.max(0) as u64) };
    Ok(AgyCall {
        conversation_id: r.get(at)?,
        step_index: r.get(at + 1)?,
        turn: r.get(at + 2)?,
        ts: r.get(at + 3)?,
        model: r.get(at + 4)?,
        input: n(5)?,
        cache_read: n(6)?,
        output: n(7)?,
    })
}

/// A log read now replaces what the ledger has of the response (a time it lacks keeps the one known).
const UPSERT_RESPONSE: &str = "INSERT INTO responses (conversation_id, step_index, turn, ts, model, input, cache_read, output, seen_at)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
    ON CONFLICT (conversation_id, step_index) DO UPDATE SET turn = excluded.turn, ts = coalesce(nullif(excluded.ts, 0), ts),
        model = excluded.model, input = excluded.input, cache_read = excluded.cache_read, output = excluded.output,
        seen_at = excluded.seen_at";

/// A copy from an index only adds what the ledger lacks.
const SALVAGE_RESPONSE: &str = "INSERT INTO responses (conversation_id, step_index, turn, ts, model, input, cache_read, output, seen_at)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
    ON CONFLICT (conversation_id, step_index) DO NOTHING";

/// One owner's hourly rows from its conversations' responses.
const REFRESH_HOURLY: &str = "INSERT INTO usage_hourly (owner_id, hour, model, sub, responses, input, cache_read, output)
    SELECT o.owner_id, r.ts / 3600000, coalesce(r.model, ''), r.conversation_id <> o.owner_id, count(*), sum(r.input),
        sum(r.cache_read), sum(r.output)
    FROM responses r JOIN owners o ON o.conversation_id = r.conversation_id WHERE o.owner_id = ?1
    GROUP BY 2, 3, 4";

const CONVERSATION_COLUMNS: &str =
    "source_root, id, project_path, cwd, title, first_prompt, started_at, updated_at, model, git_branch, user_msg_count, facts";

fn conversation_at(r: &Row) -> rusqlite::Result<LedgerConversation> {
    let facts: String = r.get(11)?;
    Ok(LedgerConversation {
        source_root: r.get(0)?,
        id: r.get(1)?,
        project_path: r.get(2)?,
        cwd: r.get(3)?,
        title: r.get(4)?,
        first_prompt: r.get(5)?,
        started_at: r.get(6)?,
        updated_at: r.get(7)?,
        model: r.get(8)?,
        git_branch: r.get(9)?,
        user_msg_count: r.get(10)?,
        facts: serde_json::from_str(&facts).unwrap_or_default(),
    })
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    s.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(root: &str, id: &str, title: &str, from: AgySource) -> LedgerConversation {
        LedgerConversation {
            source_root: root.into(),
            id: id.into(),
            project_path: Some("/p/a".into()),
            cwd: Some("/p/a".into()),
            title: Some(title.into()),
            first_prompt: "hello".into(),
            started_at: Some(1_000),
            updated_at: 2_000,
            model: None,
            git_branch: Some("main".into()),
            user_msg_count: 3,
            facts: AgySession { facts_from: from, ..Default::default() },
        }
    }

    #[test]
    fn optimistic_concurrency_rejects_stale_scan_and_summary_db_beats_transcript() {
        let ledger = AgyLedger::open_in_memory().unwrap();
        assert_eq!(ledger.observed().unwrap(), 0);
        assert!(ledger.write(&[conv("/agy", "a", "first", AgySource::SummaryDb)], 0).unwrap());
        assert_eq!(ledger.observed().unwrap(), 1);
        // Stale read_before = 0 is rejected
        assert!(!ledger.write(&[conv("/agy", "a", "stale", AgySource::SummaryDb)], 0).unwrap());
        assert_eq!(ledger.conversations_for_root("/agy").unwrap()["a"].title.as_deref(), Some("first"));
        // Transcript observation does not overwrite SummaryDb
        assert!(ledger.write(&[conv("/agy", "a", "from-transcript", AgySource::Transcript)], 1).unwrap());
        assert_eq!(ledger.conversations_for_root("/agy").unwrap()["a"].title.as_deref(), Some("first"));
        // Newer SummaryDb overwrites SummaryDb
        assert!(ledger.write(&[conv("/agy", "a", "renamed", AgySource::SummaryDb)], 2).unwrap());
        assert_eq!(ledger.conversations_for_root("/agy").unwrap()["a"].title.as_deref(), Some("renamed"));
        // Another root with the same id stays completely separate
        assert!(ledger.write(&[conv("/agy-other", "a", "other-root", AgySource::SummaryDb)], 3).unwrap());
        assert_eq!(ledger.conversations_for_root("/agy").unwrap()["a"].title.as_deref(), Some("renamed"));
        assert_eq!(ledger.conversations_for_root("/agy-other").unwrap()["a"].title.as_deref(), Some("other-root"));
    }

    #[test]
    fn corrupt_ledger_is_quarantined_and_recreated() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("usage-ledger-agy.sqlite");
        std::fs::write(&path, b"not a sqlite file").unwrap();
        let ledger = AgyLedger::open(&path).unwrap();
        assert!(ledger.conversations_for_root("/agy").unwrap().is_empty());
        assert!(std::fs::read_dir(tmp.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("corrupt-")));
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn read_existing_reads_a_root_s_rows_and_never_creates_migrates_or_repairs() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("usage-ledger-agy.sqlite");
        // none: nothing is created
        assert_eq!(AgyLedger::read_existing(&path, "/agy").unwrap(), None);
        assert!(names(tmp.path()).is_empty());

        let ledger = AgyLedger::open(&path).unwrap();
        assert!(ledger.write(&[conv("/agy", "a", "kept", AgySource::SummaryDb), conv("/other", "b", "elsewhere", AgySource::SummaryDb)], 0).unwrap());
        drop(ledger);
        let rows = AgyLedger::read_existing(&path, "/agy").unwrap().unwrap();
        assert_eq!(rows.keys().collect::<Vec<_>>(), ["a"]);
        assert_eq!(rows["a"], conv("/agy", "a", "kept", AgySource::SummaryDb));
        assert_eq!(AgyLedger::read_existing(&path, "/missing").unwrap(), Some(HashMap::new()));

        // a newer ledger is left as it is
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", AGY_LEDGER_VERSION + 1).unwrap();
        drop(conn);
        assert_eq!(AgyLedger::read_existing(&path, "/agy").unwrap(), None);
        let conn = Connection::open(&path).unwrap();
        assert_eq!(conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0)).unwrap(), AGY_LEDGER_VERSION + 1);
        drop(conn);

        // a damaged one is not set aside: the next scan does that
        let damaged = tmp.path().join("damaged.sqlite");
        std::fs::write(&damaged, b"not a sqlite file").unwrap();
        let before = names(tmp.path());
        assert_eq!(AgyLedger::read_existing(&damaged, "/agy").unwrap(), None);
        assert_eq!(names(tmp.path()), before);
        assert_eq!(std::fs::read(&damaged).unwrap(), b"not a sqlite file");
    }
}

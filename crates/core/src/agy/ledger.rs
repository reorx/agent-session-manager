//! ASM's Antigravity CLI ledger (`usage-ledger-agy.sqlite` beside the index,
//! `paths::agy_ledger_path`): what each agy conversation looked like when ASM last saw it.
//! Conversations that disappear from `conversation_summaries.db` stay visible as deleted History
//! rows with their original project, title, and timestamps, even when `history.jsonl` has no
//! follow-up lines for them (decision 14 / S5). Schema in `ledger.sql` (version 1).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::model::{AgySession, AgySource};

pub const AGY_LEDGER_VERSION: i32 = 1;
const SCHEMA: &str = include_str!("ledger.sql");
const OBSERVED: &str = "observed";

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

    /// Every conversation the ledger has for `source_root`, by native id.
    pub fn conversations_for_root(&self, source_root: &str) -> Result<HashMap<String, LedgerConversation>> {
        let mut stmt = self.conn.prepare(
            "SELECT source_root, id, project_path, cwd, title, first_prompt, started_at, updated_at, model, git_branch, user_msg_count, facts
             FROM conversations WHERE source_root = ?1",
        )?;
        let rows = stmt.query_map([source_root], |r| {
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
        })?;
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
}

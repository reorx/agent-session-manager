//! ASM's Codex ledger (`usage-ledger-codex.sqlite` beside the index, `paths::codex_ledger_path`):
//! what each Codex thread looked like when ASM last saw it in Codex's state database. Codex's
//! `delete` leaves only the thread's prompts in `history.jsonl`; with this the row keeps its
//! project, title and Kind, through rebuilds of the index too. Schema in `ledger.sql`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use rusqlite::{Connection, TransactionBehavior, params};

use crate::model::{CodexSource, CodexThread};

pub const CODEX_LEDGER_VERSION: i32 = 1;
const SCHEMA: &str = include_str!("ledger.sql");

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
}

impl CodexLedger {
    /// Open (or create) the ledger at `path`. A damaged file is moved aside and a new one made:
    /// the next scan writes every thread Codex still has into it again.
    pub fn open(path: &Path) -> Result<Self> {
        match Self::open_checked(path) {
            Err(e) if crate::ledger::corrupt(&e) => {
                Self::quarantine(path)?;
                Self::open_checked(path)
            }
            result => result,
        }
    }

    fn open_checked(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > CODEX_LEDGER_VERSION {
            return Err(NewerCodexLedger(version).into());
        }
        conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))?;
        conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
        let ledger = CodexLedger { conn };
        ledger.migrate()?;
        Ok(ledger)
    }

    pub fn open_in_memory() -> Result<Self> {
        let ledger = CodexLedger { conn: Connection::open_in_memory()? };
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
        if version == 0 {
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None, "user_version", CODEX_LEDGER_VERSION)?;
        }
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

    /// Write `rows`, read from Codex's files at `seen_at` (unix ms), in one transaction. A row the
    /// state database told replaces one a rollout told, and one the state database told at the
    /// same time or earlier: of two scans that read Codex at once, the later read stands whichever
    /// commits last (the app's index and `asm`'s share this file). One a rollout told (the state
    /// database could not be read) is only added.
    pub fn write(&self, rows: &[LedgerThread], seen_at: i64) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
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
                    seen_at
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

/// `CodexLedger::write`'s rule in one statement.
const UPSERT: &str = "INSERT INTO threads (id, project_path, cwd, title, first_prompt, started_at, updated_at, model, cli_version,
        git_branch, facts, facts_from, seen_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
    ON CONFLICT (id) DO UPDATE SET project_path = excluded.project_path, cwd = excluded.cwd, title = excluded.title,
        first_prompt = excluded.first_prompt, started_at = excluded.started_at, updated_at = excluded.updated_at,
        model = excluded.model, cli_version = excluded.cli_version, git_branch = excluded.git_branch, facts = excluded.facts,
        facts_from = excluded.facts_from, seen_at = excluded.seen_at
    WHERE excluded.facts_from = 'state' AND (threads.facts_from <> 'state' OR excluded.seen_at >= threads.seen_at)";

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
        ledger.write(&[thread("a", CodexSource::Rollout, "from rollout"), thread("b", CodexSource::State, "b1")], 10).unwrap();
        ledger.write(&[thread("a", CodexSource::State, "from state"), thread("b", CodexSource::Rollout, "b2")], 5).unwrap();
        ledger.write(&[thread("a", CodexSource::Rollout, "rollout again")], 20).unwrap();
        let rows = CodexLedger::open(&path).unwrap().threads().unwrap();
        assert_eq!(rows["a"].title.as_deref(), Some("from state"), "over a rollout's, though read earlier");
        assert_eq!(rows["b"].title.as_deref(), Some("b1"));
        assert_eq!(rows["a"].facts.facts_from, CodexSource::State);
    }

    /// Two scans read the state database at 10 and at 20; whichever writes last, the read at 20
    /// stands.
    #[test]
    fn of_two_reads_of_the_state_database_the_later_stands() {
        let ledger = CodexLedger::open_in_memory().unwrap();
        ledger.write(&[thread("a", CodexSource::State, "read at 20")], 20).unwrap();
        ledger.write(&[thread("a", CodexSource::State, "read at 10")], 10).unwrap();
        assert_eq!(ledger.threads().unwrap()["a"].title.as_deref(), Some("read at 20"));
        ledger.write(&[thread("a", CodexSource::State, "read at 30")], 30).unwrap();
        assert_eq!(ledger.threads().unwrap()["a"].title.as_deref(), Some("read at 30"));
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

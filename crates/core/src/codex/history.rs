//! Codex's thread history database (`thread_history_<n>.sqlite`): the turns (`thread_turns`) and
//! items (`thread_items`) a thread's conversation is read from, and how far Codex has projected
//! each thread's rollout into them (`thread_history_projection_state`). Read through the
//! read-only connections of `store::open`; one thread is read in one read transaction, so its
//! turns, items and projection come from one snapshot and the window stays short.
//!
//! Reading order (`conversation-search.md`): turns by `rollout_ordinal`, a turn's items by theirs,
//! an item in the turn of its `turn_id` (a command can finish after the next turn began). A fork's
//! view starts with its ancestors' parts (`HistoryView::prefix`), each the items and turns of
//! that thread before the ordinal the fork was taken at.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::Result;
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension};

use super::CodexDir;
use super::store;
use crate::model::{HistoryGap, HistoryView};

/// The columns this version reads; a database without one of them is not read.
const TURN_COLUMNS: &[&str] = &["thread_id", "turn_id", "rollout_ordinal", "status", "error_json", "started_at", "completed_at", "duration_ms"];
const ITEM_COLUMNS: &[&str] = &["thread_id", "turn_id", "item_id", "rollout_ordinal", "created_at_ms", "item_json", "item_type", "updated_at_ordinal"];
const PROJECTION_COLUMNS: &[&str] = &["thread_id", "next_rollout_ordinal"];

/// The item types the index reads (`codex::items`): user input, agent messages, reasoning
/// summaries, file changes. Command output, most of the database, is read only when a
/// conversation is.
pub const INDEXED_TYPES: &[&str] = &["userMessage", "agentMessage", "reasoning", "fileChange"];

/// A read-only connection to a Codex home's thread history database.
pub struct HistoryDb {
    conn: Connection,
    pub path: PathBuf,
}

/// How a Codex turn ended, as `thread_turns.status` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnStatus {
    Completed,
    Failed,
    Interrupted,
    InProgress,
    /// A status this version does not know (empty for an item's turn the table lacks): read as
    /// completed.
    Other(String),
}

impl TurnStatus {
    fn parse(s: &str) -> TurnStatus {
        match s {
            "completed" => TurnStatus::Completed,
            "failed" => TurnStatus::Failed,
            "interrupted" => TurnStatus::Interrupted,
            "inProgress" => TurnStatus::InProgress,
            other => TurnStatus::Other(other.to_string()),
        }
    }
}

/// A row of `thread_turns`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryTurn {
    pub thread_id: String,
    pub turn_id: String,
    pub ordinal: i64,
    pub status: TurnStatus,
    /// `error_json.message` (else the JSON as written) of a failed turn.
    pub error: Option<String>,
    /// Unix ms (the table keeps seconds).
    pub started_ms: Option<i64>,
    pub completed_ms: Option<i64>,
    pub duration_ms: Option<i64>,
}

/// A row of `thread_items`, its JSON as written (`codex::items::Item::parse` reads it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryItem {
    /// The thread it is stored under: an ancestor's for a fork's prefix.
    pub thread_id: String,
    pub turn_id: String,
    pub item_id: String,
    pub ordinal: i64,
    /// `updated_at_ordinal`: the ordinal of the rollout line that last changed it.
    pub updated: i64,
    pub created_ms: Option<i64>,
    pub item_type: String,
    pub json: String,
}

/// Which items of a thread a read takes.
#[derive(Clone, Copy, Debug, Default)]
pub struct ItemFilter<'a> {
    /// Ordinal greater than this (a page's last).
    pub after: Option<i64>,
    /// Ordinal below this (a fork's base, the projection's next ordinal).
    pub below: Option<i64>,
    /// Changed at or after this ordinal (`updated_at_ordinal`): an incremental read.
    pub updated_since: Option<i64>,
    /// Only these types; all when `None`.
    pub types: Option<&'a [&'a str]>,
}

/// One part of a view as read: a thread's turns and items, in ordinal order.
#[derive(Clone, Debug, Default)]
pub struct PartRead {
    pub thread: String,
    pub turns: Vec<HistoryTurn>,
    pub items: Vec<HistoryItem>,
}

/// A view as one read found it: the ancestors' parts that are there, then the thread's own.
#[derive(Clone, Debug, Default)]
pub struct ThreadRead {
    pub parts: Vec<PartRead>,
    /// The view's gap, or the ancestor nearest the thread that the database no longer has (the
    /// parts before it are left out with it).
    pub gap: Option<HistoryGap>,
    /// The projection's next ordinal of the thread; `None` when the projection table lacks it.
    pub next: Option<i64>,
    /// Of each ancestor of the view's prefix, its next ordinal up to the part's end
    /// (`HistorySegment::below`): how much of the part Codex had recorded (`prefix_next`).
    pub prefix_next: Vec<Option<i64>>,
    /// Items of its own (all types) below `next`.
    pub own_items: i64,
    /// Of those, the ones at or after the incremental read's `updated_since`.
    pub new_items: i64,
}

impl ThreadRead {
    pub fn own(&self) -> &PartRead {
        self.parts.last().expect("a read has the thread's own part")
    }
}

impl HistoryDb {
    /// The Codex home's thread history database; `None` when it has none.
    pub fn open(dir: &CodexDir) -> Result<Option<HistoryDb>> {
        let (db_dir, _) = dir.db_dir();
        let Some(path) = store::find_db(&db_dir, "thread_history") else { return Ok(None) };
        let conn = store::open(&path)?;
        Ok(Some(HistoryDb { conn, path }))
    }

    /// What this version reads that the database lacks (`table.column`, …); `None` when it has
    /// everything.
    pub fn missing_layout(&self) -> Result<Option<String>> {
        let mut missing = Vec::new();
        for (table, columns) in [("thread_turns", TURN_COLUMNS), ("thread_items", ITEM_COLUMNS), ("thread_history_projection_state", PROJECTION_COLUMNS)] {
            let have: HashSet<String> =
                self.conn.prepare(&format!("PRAGMA table_info({table})"))?.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<_>>()?;
            missing.extend(columns.iter().filter(|c| !have.contains(**c)).map(|c| format!("{table}.{c}")));
        }
        Ok((!missing.is_empty()).then(|| missing.join(", ")))
    }

    /// The threads it has turns of (`store::history_threads`); `None` without `thread_turns`.
    pub fn threads(&self) -> Result<Option<HashSet<String>>> {
        store::history_threads(&self.conn)
    }

    /// Every thread's next projection ordinal.
    pub fn projections(&self) -> Result<HashMap<String, i64>> {
        let mut stmt = self.conn.prepare("SELECT thread_id, next_rollout_ordinal FROM thread_history_projection_state")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Read `view` in one read transaction: every ancestor part, and of the thread's own items
    /// those `own` lets through below the projection's next ordinal (and its turns). `None` when
    /// the database has no turn of the thread.
    pub fn read_view(&self, view: &HistoryView, own: ItemFilter, ancestors: bool) -> Result<Option<ThreadRead>> {
        let tx = self.conn.unchecked_transaction()?;
        if !self.has_turns(&view.thread)? {
            return Ok(None);
        }
        let next = self.next_ordinal(&view.thread)?;
        let mut read = ThreadRead { gap: view.gap.clone(), next, ..Default::default() };
        if ancestors {
            for segment in &view.prefix {
                read.prefix_next.push(self.next_ordinal(&segment.thread)?.map(|n| n.min(segment.below)));
                if !self.has_turns(&segment.thread)? {
                    read.parts.clear();
                    read.gap = Some(HistoryGap::Missing { thread: segment.thread.clone() });
                    continue;
                }
                // all of the part, of the types the read takes
                let part = ItemFilter { below: Some(segment.below), types: own.types, ..Default::default() };
                read.parts.push(PartRead {
                    thread: segment.thread.clone(),
                    turns: self.turns(&segment.thread, Some(segment.below))?,
                    items: self.items(&segment.thread, part, None)?,
                });
            }
        }
        let own = ItemFilter { below: min_some(own.below, next), ..own };
        read.parts.push(PartRead { thread: view.thread.clone(), turns: self.turns(&view.thread, next)?, items: self.items(&view.thread, own, None)? });
        read.own_items = self.count(&view.thread, None, next)?;
        read.new_items = match own.updated_since {
            Some(since) => self.count(&view.thread, Some(since), next)?,
            None => read.own_items,
        };
        tx.commit()?;
        Ok(Some(read))
    }

    /// Up to `limit` items of `thread` that `filter` lets through, in ordinal order: a page for
    /// a reader that goes through a thread piece by piece (the next page is `after` the last
    /// ordinal of this one).
    pub fn items(&self, thread: &str, filter: ItemFilter, limit: Option<usize>) -> Result<Vec<HistoryItem>> {
        let mut sql = String::from(
            "SELECT thread_id, turn_id, item_id, rollout_ordinal, updated_at_ordinal, created_at_ms, item_type, item_json
             FROM thread_items WHERE thread_id = ?1",
        );
        let mut args: Vec<Value> = vec![Value::Text(thread.to_string())];
        let mut bound = |sql: &mut String, cond: &str, v: i64| {
            args.push(Value::Integer(v));
            sql.push_str(&format!(" AND {cond} ?{}", args.len()));
        };
        if let Some(after) = filter.after {
            bound(&mut sql, "rollout_ordinal >", after);
        }
        if let Some(below) = filter.below {
            bound(&mut sql, "rollout_ordinal <", below);
        }
        if let Some(since) = filter.updated_since {
            bound(&mut sql, "updated_at_ordinal >=", since);
        }
        if let Some(types) = filter.types {
            let marks: Vec<String> = types
                .iter()
                .map(|t| {
                    args.push(Value::Text(t.to_string()));
                    format!("?{}", args.len())
                })
                .collect();
            sql.push_str(&format!(" AND item_type IN ({})", marks.join(", ")));
        }
        sql.push_str(" ORDER BY rollout_ordinal");
        if let Some(limit) = limit {
            sql.push_str(&format!(" LIMIT {limit}"));
        }
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args), |r| {
            Ok(HistoryItem {
                thread_id: r.get(0)?,
                turn_id: r.get(1)?,
                item_id: r.get(2)?,
                ordinal: r.get(3)?,
                updated: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                created_ms: r.get::<_, Option<i64>>(5)?,
                item_type: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                json: text_of(r.get_ref(7)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The turns of `thread` that begin below `below`, in ordinal order.
    pub fn turns(&self, thread: &str, below: Option<i64>) -> Result<Vec<HistoryTurn>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT thread_id, turn_id, rollout_ordinal, status, error_json, started_at, completed_at, duration_ms
             FROM thread_turns WHERE thread_id = ?1 AND rollout_ordinal < ?2 ORDER BY rollout_ordinal",
        )?;
        let rows = stmt.query_map(rusqlite::params![thread, below.unwrap_or(i64::MAX)], |r| {
            Ok(HistoryTurn {
                thread_id: r.get(0)?,
                turn_id: r.get(1)?,
                ordinal: r.get(2)?,
                status: TurnStatus::parse(&r.get::<_, Option<String>>(3)?.unwrap_or_default()),
                error: r.get::<_, Option<String>>(4)?.map(|json| error_message(&json)),
                started_ms: r.get::<_, Option<i64>>(5)?.and_then(super::date_ms_of_secs),
                completed_ms: r.get::<_, Option<i64>>(6)?.and_then(super::date_ms_of_secs),
                duration_ms: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn has_turns(&self, thread: &str) -> Result<bool> {
        let found = self.conn.prepare_cached("SELECT 1 FROM thread_turns WHERE thread_id = ?1 LIMIT 1")?.query_row([thread], |_| Ok(())).optional()?;
        Ok(found.is_some())
    }

    /// What `ThreadRead::prefix_next` of a read of `view` is, by the projections as `projections`
    /// gave them.
    pub fn prefix_next(view: &HistoryView, projections: &HashMap<String, i64>) -> Vec<Option<i64>> {
        view.prefix.iter().map(|s| projections.get(&s.thread).map(|n| (*n).min(s.below))).collect()
    }

    fn next_ordinal(&self, thread: &str) -> Result<Option<i64>> {
        let mut stmt = self.conn.prepare_cached("SELECT next_rollout_ordinal FROM thread_history_projection_state WHERE thread_id = ?1")?;
        Ok(stmt.query_row([thread], |r| r.get(0)).optional()?)
    }

    /// Items of `thread` (all types) below `below`, and at or after `since` when given.
    fn count(&self, thread: &str, since: Option<i64>, below: Option<i64>) -> Result<i64> {
        let mut stmt =
            self.conn.prepare_cached("SELECT count(*) FROM thread_items WHERE thread_id = ?1 AND rollout_ordinal >= ?2 AND rollout_ordinal < ?3")?;
        Ok(stmt.query_row(rusqlite::params![thread, since.unwrap_or(i64::MIN), below.unwrap_or(i64::MAX)], |r| r.get(0))?)
    }
}

fn min_some(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// A column's text whatever type SQLite kept it as.
fn text_of(v: rusqlite::types::ValueRef) -> String {
    match v {
        rusqlite::types::ValueRef::Text(t) | rusqlite::types::ValueRef::Blob(t) => String::from_utf8_lossy(t).into_owned(),
        rusqlite::types::ValueRef::Integer(n) => n.to_string(),
        rusqlite::types::ValueRef::Real(f) => f.to_string(),
        rusqlite::types::ValueRef::Null => String::new(),
    }
}

/// What a failed turn's `error_json` says: its `message`, else the JSON as written.
fn error_message(json: &str) -> String {
    super::rollout::members(json).and_then(|m| super::rollout::text(&m, "message")).unwrap_or_else(|| json.to_string())
}

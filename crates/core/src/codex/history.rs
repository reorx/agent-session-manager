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
//!
//! Each column is read on its own: a value of another type than the schema's (text in a
//! timestamp, a blob in a status) leaves that field unknown, so no row fails a read. A row whose
//! ordinal is no whole number (text, a blob, null, or a real such as 2.5, which an INTEGER column
//! keeps as it is) has no place in the reading order: every read, page and count of items and
//! turns takes only `typeof(rollout_ordinal) = 'integer'` (`WHOLE`), so they leave it out alike
//! and a page's cursor always moves on.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::Result;
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::CodexDir;
use super::store;
use crate::model::{HistoryGap, HistorySegment, HistoryView};

/// The columns this version reads; a database without one of them is not read.
const TURN_COLUMNS: &[&str] = &["thread_id", "turn_id", "rollout_ordinal", "status", "error_json", "started_at", "completed_at", "duration_ms"];
const ITEM_COLUMNS: &[&str] = &["thread_id", "turn_id", "item_id", "rollout_ordinal", "created_at_ms", "item_json", "item_type", "updated_at_ordinal"];
const PROJECTION_COLUMNS: &[&str] = &["thread_id", "next_rollout_ordinal"];

/// The rows every read and count of items and turns takes: those with a whole-number ordinal.
const WHOLE: &str = "typeof(rollout_ordinal) = 'integer'";

/// The item types the index reads (`codex::items`): user input, agent messages, reasoning
/// summaries, file changes. Command output, most of the database, is read only when a
/// conversation is. A read of these types also takes the items whose type column is empty (its
/// default): their JSON says what they are (`Item::parse`).
pub const INDEXED_TYPES: &[&str] = &["userMessage", "agentMessage", "reasoning", "fileChange"];

/// A read-only connection to a Codex home's thread history database.
pub struct HistoryDb {
    conn: Connection,
    pub path: PathBuf,
}

/// How a Codex turn ended, as `thread_turns.status` says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// No row of the table: the turn of items whose turn has no row, or none with a whole
    /// ordinal, placed where its first item of any type is (`HistoryDb::read_view`).
    pub placed: bool,
}

impl HistoryTurn {
    /// Its place among a part's turns, the same for every reader (the index, the reading, the
    /// export, a scan of the items), whichever items it read: by ordinal; at a tie (a placed turn
    /// at another turn's ordinal, D9 of `review-reader-r3.md`; turns of a table without Codex's
    /// unique index) a placed one first, as it began at or before its first item; then by id.
    pub fn order(&self) -> (i64, bool, &str) {
        (self.ordinal, !self.placed, &self.turn_id)
    }
}

/// `turns` in reading order (`HistoryTurn::order`).
pub fn sort_turns(turns: &mut [HistoryTurn]) {
    turns.sort_by(|a, b| a.order().cmp(&b.order()));
}

/// A row of `thread_items`, its JSON as written (`codex::items::Item::parse` reads it).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Added (`rollout_ordinal`) or changed (`updated_at_ordinal`) at or after this ordinal: an
    /// incremental read. An item added with the column's default update ordinal (0) is added
    /// all the same.
    pub changed_since: Option<i64>,
    /// Only these types, and the items whose type column is empty (`INDEXED_TYPES`); all when
    /// `None`.
    pub types: Option<&'a [&'a str]>,
}

/// What an ancestor's part of a fork's view was when read: how far Codex had projected the
/// ancestor (all of it, not only up to the base), and how many items and turns the part had.
/// The part is read again once its counts differ, or an item of it changed at or after `next`
/// (`HistoryDb::check_prefix`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartState {
    pub next: Option<i64>,
    pub items: i64,
    pub turns: i64,
}

/// How a fork's ancestors' parts compare with what a read of them found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrefixCheck {
    /// No ancestor's projection moved.
    Same,
    /// Projections moved, nothing of the parts changed: they are these now.
    Moved(Vec<PartState>),
    /// A part changed: the fork is to be read again in full.
    Changed,
}

/// Where a part of a view is in the database: `place` in the view (`HistoryView::prefix` index,
/// the thread's own after them, as `codex::items::reading_key` has it), whose items, below which
/// ordinal (a fork's base; for the thread's own, the projection's next ordinal, `None` when the
/// projection table lacks it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartBound {
    pub place: usize,
    pub thread: String,
    pub below: Option<i64>,
}

/// The parts of a view a read takes now (`HistoryDb::view_parts`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewParts {
    /// The ancestors' parts that are there (those before the nearest missing one are left out
    /// with it), then the thread's own.
    pub parts: Vec<PartBound>,
    /// The view's gap, or the ancestor nearest the thread the database no longer has.
    pub gap: Option<HistoryGap>,
    /// The projection's next ordinal of the thread.
    pub next: Option<i64>,
}

/// One part of a view as read: a thread's turns (in reading order, `HistoryTurn::order`) and
/// items (in ordinal order).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PartRead {
    pub thread: String,
    pub turns: Vec<HistoryTurn>,
    pub items: Vec<HistoryItem>,
}

/// A view as one read found it: the ancestors' parts that are there, then the thread's own.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ThreadRead {
    pub parts: Vec<PartRead>,
    /// The view's gap, or the ancestor nearest the thread that the database no longer has (the
    /// parts before it are left out with it).
    pub gap: Option<HistoryGap>,
    /// The projection's next ordinal of the thread; `None` when the projection table lacks it.
    pub next: Option<i64>,
    /// Each ancestor's part of the view's prefix as this read found it (a read with ancestors).
    pub prefix: Vec<PartState>,
    /// Items of its own (all types) below `next`.
    pub own_items: i64,
    /// Of those, the ones added (`rollout_ordinal`) at or after the incremental read's
    /// `changed_since`: the same condition that selects the added items.
    pub added: i64,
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

    /// Every thread's next projection ordinal (a thread whose ordinal is no number is left out:
    /// as if the table lacked it).
    pub fn projections(&self) -> Result<HashMap<String, i64>> {
        let mut stmt = self.conn.prepare("SELECT thread_id, next_rollout_ordinal FROM thread_history_projection_state")?;
        let rows = stmt.query_map([], |r| Ok((text_of(r.get_ref(0)?), int_of(r.get_ref(1)?))))?;
        let mut out = HashMap::new();
        for row in rows {
            if let (thread, Some(next)) = row? {
                out.insert(thread, next);
            }
        }
        Ok(out)
    }

    /// Read `view` in one read transaction: every ancestor part, and of the thread's own items
    /// those `own` lets through below the projection's next ordinal (and its turns). `None` when
    /// the database has no turn of the thread. A part's items whose turn it has no row of come
    /// with a turn `placed` at the turn's first item of any type (`place_missing`), so a turn
    /// has one place whichever types a read takes.
    pub fn read_view(&self, view: &HistoryView, own: ItemFilter, ancestors: bool) -> Result<Option<ThreadRead>> {
        let tx = self.conn.unchecked_transaction()?;
        let Some(bounds) = self.view_parts(view, ancestors)? else { return Ok(None) };
        let next = bounds.next;
        let mut read = ThreadRead { gap: bounds.gap, next, ..Default::default() };
        if ancestors {
            for segment in &view.prefix {
                read.prefix.push(self.part_state(segment)?);
            }
        }
        for bound in &bounds.parts {
            let filter = match bound.place == view.prefix.len() {
                true => ItemFilter { below: min_some(own.below, bound.below), ..own },
                // all of an ancestor's part, of the types the read takes
                false => ItemFilter { below: bound.below, types: own.types, ..Default::default() },
            };
            read.parts.push(self.part(&bound.thread, bound.below, filter)?);
        }
        read.own_items = self.count(&view.thread, None, next)?;
        read.added = match own.changed_since {
            Some(since) => self.count(&view.thread, Some(since), next)?,
            None => read.own_items,
        };
        tx.commit()?;
        Ok(Some(read))
    }

    /// The parts `view` is read from now (`read_view` reads these, a scan of the items pages
    /// through them): with `ancestors`, each ancestor's below the fork's base, except those before
    /// the nearest one the database no longer has (the gap); then the thread's own, below the
    /// projection's next ordinal. `None` when the database has no turn of the thread.
    pub fn view_parts(&self, view: &HistoryView, ancestors: bool) -> Result<Option<ViewParts>> {
        if !self.has_turns(&view.thread)? {
            return Ok(None);
        }
        let next = self.next_ordinal(&view.thread)?;
        let mut out = ViewParts { gap: view.gap.clone(), next, ..Default::default() };
        if ancestors {
            for (place, segment) in view.prefix.iter().enumerate() {
                if !self.has_turns(&segment.thread)? {
                    out.parts.clear();
                    out.gap = Some(HistoryGap::Missing { thread: segment.thread.clone() });
                    continue;
                }
                out.parts.push(PartBound { place, thread: segment.thread.clone(), below: Some(segment.below) });
            }
        }
        out.parts.push(PartBound { place: view.prefix.len(), thread: view.thread.clone(), below: next });
        Ok(Some(out))
    }

    /// How `view`'s ancestors' parts compare with `had`, what a read of them found (one read
    /// transaction). A part whose ancestor's projection is where it was (`projections`) is not
    /// looked at: an item of it changes only with a rollout line Codex projects. One whose
    /// projection moved on changed when its counts differ, or one of its items changed at or
    /// after the ordinal the projection was at (`updated_at_ordinal`, by its index). One whose
    /// projection went back (a backup restored), left the table or came into it changed: what
    /// it was read from may be gone, with update ordinals below the ones the mark has.
    pub fn check_prefix(&self, view: &HistoryView, had: &[PartState], projections: &HashMap<String, i64>) -> Result<PrefixCheck> {
        if had.len() != view.prefix.len() {
            return Ok(PrefixCheck::Changed);
        }
        if view.prefix.iter().zip(had).all(|(s, h)| projections.get(&s.thread).copied() == h.next) {
            return Ok(PrefixCheck::Same);
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut now = Vec::new();
        for (segment, had) in view.prefix.iter().zip(had) {
            let state = self.part_state(segment)?;
            let updated = match (state.next, had.next) {
                (now, then) if now == then => false,
                (Some(now), Some(then)) if now > then => self.changed_below(segment, then)?,
                _ => true,
            };
            if updated || state.items != had.items || state.turns != had.turns {
                return Ok(PrefixCheck::Changed);
            }
            now.push(state);
        }
        tx.commit()?;
        Ok(PrefixCheck::Moved(now))
    }

    /// The part `segment` of a view as it is now.
    fn part_state(&self, segment: &HistorySegment) -> Result<PartState> {
        let mut turns = self.conn.prepare_cached(&format!("SELECT count(*) FROM thread_turns WHERE thread_id = ?1 AND {WHOLE} AND rollout_ordinal < ?2"))?;
        Ok(PartState {
            next: self.next_ordinal(&segment.thread)?,
            items: self.count(&segment.thread, None, Some(segment.below))?,
            turns: turns.query_row(rusqlite::params![segment.thread, segment.below], |r| r.get(0))?,
        })
    }

    /// Whether an item of `segment` changed at or after `since`. The update ordinal's index
    /// finds the candidates (the unary `+` keeps the planner off the ordinal's index, which would
    /// read every item of the part through its JSON).
    fn changed_below(&self, segment: &HistorySegment, since: i64) -> Result<bool> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM thread_items WHERE thread_id = ?1 AND updated_at_ordinal >= ?2 AND {WHOLE} AND +rollout_ordinal < ?3)"
        ))?;
        Ok(stmt.query_row(rusqlite::params![segment.thread, since, segment.below], |r| r.get(0))?)
    }

    /// Up to `limit` items of `thread` that `filter` lets through, in ordinal order: a page for
    /// a reader that goes through a thread piece by piece (the next page is `after` the last
    /// ordinal of this one).
    pub fn items(&self, thread: &str, filter: ItemFilter, limit: Option<usize>) -> Result<Vec<HistoryItem>> {
        const COLUMNS: &str = "thread_id, turn_id, item_id, rollout_ordinal, updated_at_ordinal, created_at_ms, item_type, item_json";
        let mut args: Vec<Value> = vec![Value::Text(thread.to_string())];
        let mut arg = |v: Value| {
            args.push(v);
            format!("?{}", args.len())
        };
        let below = arg(Value::Integer(filter.below.unwrap_or(i64::MAX)));
        let after = filter.after.map(|a| arg(Value::Integer(a)));
        let types = filter.types.map(|types| types.iter().map(|t| arg(Value::Text(t.to_string()))).collect::<Vec<_>>().join(", "));
        let since = filter.changed_since.map(|s| arg(Value::Integer(s)));
        // a branch's conditions, its ordinal written `+rollout_ordinal` when another index is to
        // find its rows (the ordinal's would take every item of the thread, through its JSON)
        let conditions = |ordinal: &str| {
            let mut c = format!("thread_id = ?1 AND {WHOLE} AND {ordinal} < {below}");
            if let Some(after) = &after {
                c.push_str(&format!(" AND {ordinal} > {after}"));
            }
            if let Some(types) = &types {
                // the column as `HistoryItem::item_type` reads it; empty: the JSON says
                c.push_str(&format!(" AND coalesce(CAST(item_type AS TEXT), '') IN ('', {types})"));
            }
            c
        };
        let mut sql = match &since {
            None => format!("SELECT {COLUMNS} FROM thread_items WHERE {}", conditions("rollout_ordinal")),
            // the added ones by the ordinal (as `count` counts them), the earlier ones changed
            // since by the update ordinal's index
            Some(since) => format!(
                "SELECT {COLUMNS} FROM thread_items WHERE {} AND rollout_ordinal >= {since}
                 UNION ALL
                 SELECT {COLUMNS} FROM thread_items WHERE {} AND updated_at_ordinal >= {since} AND +rollout_ordinal < {since}",
                conditions("rollout_ordinal"),
                conditions("+rollout_ordinal")
            ),
        };
        sql.push_str(" ORDER BY rollout_ordinal");
        if let Some(limit) = limit {
            sql.push_str(&format!(" LIMIT {limit}"));
        }
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args), |r| {
            Ok(HistoryItem {
                thread_id: text_of(r.get_ref(0)?),
                turn_id: text_of(r.get_ref(1)?),
                item_id: text_of(r.get_ref(2)?),
                ordinal: ordinal_of(r, 3)?,
                updated: int_of(r.get_ref(4)?).unwrap_or(0),
                created_ms: int_of(r.get_ref(5)?),
                item_type: text_of(r.get_ref(6)?),
                json: text_of(r.get_ref(7)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The turns of `thread` that begin below `below`, in reading order (`HistoryTurn::order`).
    pub fn turns(&self, thread: &str, below: Option<i64>) -> Result<Vec<HistoryTurn>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT thread_id, turn_id, rollout_ordinal, status, error_json, started_at, completed_at, duration_ms
             FROM thread_turns WHERE thread_id = ?1 AND {WHOLE} AND rollout_ordinal < ?2 ORDER BY rollout_ordinal"
        ))?;
        let rows = stmt.query_map(rusqlite::params![thread, below.unwrap_or(i64::MAX)], |r| {
            Ok(HistoryTurn {
                thread_id: text_of(r.get_ref(0)?),
                turn_id: text_of(r.get_ref(1)?),
                ordinal: ordinal_of(r, 2)?,
                status: TurnStatus::parse(&text_of(r.get_ref(3)?)),
                error: text_opt(r.get_ref(4)?).map(|json| error_message(&json)),
                started_ms: int_of(r.get_ref(5)?).and_then(super::date_ms_of_secs),
                completed_ms: int_of(r.get_ref(6)?).and_then(super::date_ms_of_secs),
                duration_ms: int_of(r.get_ref(7)?),
                placed: false,
            })
        })?;
        let mut turns: Vec<HistoryTurn> = rows.collect::<rusqlite::Result<_>>()?;
        sort_turns(&mut turns);
        Ok(turns)
    }

    /// A part of a view: `thread`'s turns below `below`, the items `filter` lets through, and a
    /// placed turn for those of them whose turn is not among those turns.
    fn part(&self, thread: &str, below: Option<i64>, filter: ItemFilter) -> Result<PartRead> {
        let mut part = PartRead { thread: thread.to_string(), turns: self.turns(thread, below)?, items: self.items(thread, filter, None)? };
        self.place_missing(&mut part, below)?;
        Ok(part)
    }

    /// A turn for each turn of `part`'s items that its turns lack, at the turn's first item of
    /// any type below `below`: the place a read of every type finds, whichever types this read
    /// took (D8 of `review-reader-r2.md`). Only the ordinals are read, from the turn index. A
    /// reader of pages (`items`, `turns`) puts its items in their turns' places with it too.
    pub fn place_missing(&self, part: &mut PartRead, below: Option<i64>) -> Result<()> {
        let missing: HashSet<String> = {
            let found: HashSet<&str> = part.turns.iter().map(|t| t.turn_id.as_str()).collect();
            part.items.iter().filter(|i| !found.contains(i.turn_id.as_str())).map(|i| i.turn_id.clone()).collect()
        };
        if missing.is_empty() {
            return Ok(());
        }
        let mut firsts = self.conn.prepare_cached(&format!(
            "SELECT turn_id, min(rollout_ordinal) FROM thread_items WHERE thread_id = ?1 AND {WHOLE} AND rollout_ordinal < ?2 GROUP BY turn_id"
        ))?;
        let mut first: HashMap<String, i64> = HashMap::new();
        let rows = firsts.query_map(rusqlite::params![part.thread, below.unwrap_or(i64::MAX)], |r| Ok((text_of(r.get_ref(0)?), r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (turn, at) = row?;
            if missing.contains(&turn) {
                // ids that differ only in how SQLite keeps them are one turn, as the items read
                let at = first.get(&turn).map_or(at, |had| at.min(*had));
                first.insert(turn, at);
            }
        }
        let mut created = self.conn.prepare_cached("SELECT created_at_ms FROM thread_items WHERE thread_id = ?1 AND rollout_ordinal = ?2")?;
        for (turn_id, ordinal) in first {
            let started_ms = created.query_row(rusqlite::params![part.thread, ordinal], |r| Ok(int_of(r.get_ref(0)?)))?;
            part.turns.push(HistoryTurn {
                thread_id: part.thread.clone(),
                turn_id,
                ordinal,
                status: TurnStatus::Other(String::new()),
                error: None,
                started_ms,
                completed_ms: None,
                duration_ms: None,
                placed: true,
            });
        }
        sort_turns(&mut part.turns);
        Ok(())
    }

    fn has_turns(&self, thread: &str) -> Result<bool> {
        let found = self.conn.prepare_cached("SELECT 1 FROM thread_turns WHERE thread_id = ?1 LIMIT 1")?.query_row([thread], |_| Ok(())).optional()?;
        Ok(found.is_some())
    }

    /// The thread's next projection ordinal; `None` when the table lacks it or it is no number
    /// (as `projections`).
    fn next_ordinal(&self, thread: &str) -> Result<Option<i64>> {
        let mut stmt = self.conn.prepare_cached("SELECT next_rollout_ordinal FROM thread_history_projection_state WHERE thread_id = ?1")?;
        Ok(stmt.query_row([thread], |r| Ok(int_of(r.get_ref(0)?))).optional()?.flatten())
    }

    /// Items of `thread` (all types) below `below`, and at or after `since` when given.
    /// Items of `thread` (all types) from `since` up to `below`.
    pub(crate) fn count(&self, thread: &str, since: Option<i64>, below: Option<i64>) -> Result<i64> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT count(*) FROM thread_items WHERE thread_id = ?1 AND {WHOLE} AND rollout_ordinal >= ?2 AND rollout_ordinal < ?3"
        ))?;
        Ok(stmt.query_row(rusqlite::params![thread, since.unwrap_or(i64::MIN), below.unwrap_or(i64::MAX)], |r| r.get(0))?)
    }
}

fn min_some(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// A column's text whatever type SQLite kept it as (empty for null). SQL that compares a text
/// column (the type filter) reads it as `coalesce(CAST(column AS TEXT), '')`, the same.
fn text_of(v: ValueRef) -> String {
    text_opt(v).unwrap_or_default()
}

fn text_opt(v: ValueRef) -> Option<String> {
    match v {
        ValueRef::Text(t) | ValueRef::Blob(t) => Some(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Integer(n) => Some(n.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
        ValueRef::Null => None,
    }
}

/// A column's whole number; `None` for null, text, a blob or a real with a fraction.
fn int_of(v: ValueRef) -> Option<i64> {
    match v {
        ValueRef::Integer(n) => Some(n),
        ValueRef::Real(f) if f.fract() == 0.0 && f.abs() < 9.0e18 => Some(f as i64),
        _ => None,
    }
}

/// A row's ordinal: a whole number, as every read takes only those (`WHOLE`). Were it ever not,
/// it would sort last rather than fail the read.
fn ordinal_of(r: &Row, i: usize) -> rusqlite::Result<i64> {
    Ok(match r.get_ref(i)? {
        ValueRef::Integer(n) => n,
        _ => i64::MAX,
    })
}

/// What a failed turn's `error_json` says: its `message`, else the JSON as written.
fn error_message(json: &str) -> String {
    super::rollout::members(json).and_then(|m| super::rollout::text(&m, "message")).unwrap_or_else(|| json.to_string())
}

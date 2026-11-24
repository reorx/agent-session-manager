//! Codex threads' conversations in the index (plan `2026-11-23-codex-integration`,
//! `conversation-search.md` "接到现有入口" 1–2): the `messages` rows of each thread's items in
//! Codex's thread history database, at their logical addresses, and the facts of a row that come
//! from them (prompt count, first and last prompt, changed files).
//!
//! Read incrementally. `codex_history` keeps, per thread, how far it was read
//! (`HistoryMark::next`, the projection's `next_rollout_ordinal` then) and what its rows add up
//! to. A scan reads nothing of a thread whose ordinal has not moved; only the items changed at or
//! after it when it moved on; the whole thread again when the ordinal moved back, the thread left
//! the projection table, items went missing below it (the count does not add up), an earlier
//! item changed, an item came before rows already indexed, an item's turn is not in the table,
//! or its view changed (a fork's ancestors). So appending never reorders or rewrites rows, and
//! the rows are always those a full read gives (tests: `codex_history.rs`).
//!
//! The items are read in `prepare` (outside the write transaction) and written in `apply`, both
//! under `index::codex`'s supersede check: a scan that another wrote Codex rows after writes
//! none of this either.

use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::Result;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::db::Db;
use crate::codex::CodexDir;
use crate::codex::conversation::turns_of;
use crate::codex::history::{HistoryDb, INDEXED_TYPES, ItemFilter, ThreadRead};
use crate::codex::items::{Item, message_rows, reading_key};
use crate::model::{HistoryView, MessageRow, SessionId, SessionSummary, TextKind};

/// How far a thread was read, and what its rows add up to (`codex_history.data`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct HistoryMark {
    /// What was read: the thread and its fork prefix.
    pub view: HistoryView,
    /// The projection's next ordinal then; `None`: the thread was not in the projection table.
    pub next: Option<i64>,
    /// How much of each ancestor's part Codex had recorded then (`ThreadRead::prefix_next`): a
    /// fork indexed while its parent's projection lagged is read again once it caught up.
    #[serde(default)]
    pub prefix_next: Vec<Option<i64>>,
    /// Its own items (all types) below `next`.
    pub items: i64,
    /// The highest reading key of its rows.
    pub last_key: Option<u64>,
    /// Its `prompt` rows: numbered turns, a fork's prefix included.
    pub prompts: u32,
    /// Its own first user input with text (a fork's, not its ancestors': as Codex keeps it).
    pub first_prompt: Option<String>,
    /// The last user input with text.
    pub last_prompt: Option<String>,
    /// What its own completed file changes changed.
    pub files: BTreeSet<String>,
}

impl HistoryMark {
    /// Set the row's facts that come from its conversation.
    pub(super) fn apply_to(&self, s: &mut SessionSummary) {
        s.user_msg_count = self.prompts;
        if let Some(first) = &self.first_prompt {
            s.first_prompt = first.clone();
        }
        s.last_prompt = self.last_prompt.clone();
        s.files_touched = self.files.clone();
    }
}

/// What a scan does to a thread's rows.
#[derive(Debug)]
pub(super) enum HistoryUpdate {
    /// All its rows are these.
    Replace { rows: Vec<MessageRow>, mark: HistoryMark },
    /// These follow the rows it has.
    Append { rows: Vec<MessageRow>, mark: HistoryMark },
    /// It has no rows any more: the history database has no turn of it.
    Clear,
}

/// The conversation part of a scan's Codex report: threads read in full, read on from where
/// they were, and left with no rows; message rows written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryScan {
    pub full: usize,
    pub appended: usize,
    pub cleared: usize,
    pub rows: usize,
    /// Why the history database could not be read this time (every thread kept its rows).
    pub unread: Option<String>,
}

/// What `prepare` read for the scan's rows.
#[derive(Debug, Default)]
pub(super) struct HistoryPlan {
    pub updates: HashMap<String, HistoryUpdate>,
    pub report: HistoryScan,
}

impl HistoryPlan {
    /// The mark a thread has after this scan: the update's, else the index's.
    pub(super) fn mark<'a>(&'a self, id: &str, stored: &'a HashMap<String, HistoryMark>) -> Option<&'a HistoryMark> {
        match self.updates.get(id) {
            Some(HistoryUpdate::Replace { mark, .. } | HistoryUpdate::Append { mark, .. }) => Some(mark),
            Some(HistoryUpdate::Clear) => None,
            None => stored.get(id),
        }
    }
}

/// How a thread is to be read.
enum Plan {
    Full,
    From(i64),
}

/// Every mark the index has, by thread id.
pub(super) fn marks(db: &Db) -> Result<HashMap<String, HistoryMark>> {
    let mut stmt = db.conn.prepare_cached("SELECT session_id, data FROM codex_history")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = HashMap::new();
    for row in rows {
        let (key, data) = row?;
        // a mark this version cannot read is no mark: the thread is read again in full
        if let Ok(mark) = serde_json::from_str(&data) {
            out.insert(SessionId::from_row_key(&key).native().to_string(), mark);
        }
    }
    Ok(out)
}

/// Read what changed of the rows' conversations. Nothing is planned (every thread keeps its
/// rows) when the history database cannot be read now.
pub(super) fn prepare(history: Option<&HistoryDb>, rows: &[SessionSummary], stored: &HashMap<String, HistoryMark>) -> Result<HistoryPlan> {
    let mut plan = HistoryPlan::default();
    let readable = match history {
        Some(db) => match db.missing_layout()? {
            None => Some(db),
            Some(missing) => {
                plan.report.unread = Some(format!("{} lacks {missing}", db.path.display()));
                None
            }
        },
        None => None,
    };
    let projections = match readable {
        Some(db) => db.projections()?,
        None => HashMap::new(),
    };
    for s in rows {
        let id = s.id.native();
        let mark = stored.get(id);
        let Some(view) = s.history_view() else {
            if mark.is_some() {
                plan.updates.insert(id.to_string(), HistoryUpdate::Clear);
                plan.report.cleared += 1;
            }
            continue;
        };
        let Some(db) = readable else { continue };
        let same = |m: &HistoryMark| m.view == view && m.prefix_next == HistoryDb::prefix_next(&view, &projections);
        let how = match (mark, projections.get(id)) {
            (Some(m), Some(&next)) if same(m) && m.next == Some(next) => continue,
            (Some(m), Some(&next)) if same(m) && m.next.is_some_and(|had| had < next) => Plan::From(m.next.unwrap()),
            _ => Plan::Full,
        };
        let update = match how {
            Plan::From(since) => match append(db, &view, since, mark.unwrap())? {
                Some(update) => update,
                None => full(db, &view)?,
            },
            Plan::Full => full(db, &view)?,
        };
        match &update {
            // gone between the scan's look at the database and this read: nothing to clear yet
            HistoryUpdate::Clear if mark.is_none() => continue,
            HistoryUpdate::Clear => plan.report.cleared += 1,
            HistoryUpdate::Replace { rows, .. } => {
                plan.report.full += 1;
                plan.report.rows += rows.len();
            }
            HistoryUpdate::Append { rows, .. } => {
                plan.report.appended += 1;
                plan.report.rows += rows.len();
            }
        }
        plan.updates.insert(id.to_string(), update);
    }
    Ok(plan)
}

/// The whole thread; `Clear` when the history database has no turn of it any more.
fn full(db: &HistoryDb, view: &HistoryView) -> Result<HistoryUpdate> {
    let Some(read) = db.read_view(view, ItemFilter { types: Some(INDEXED_TYPES), ..Default::default() }, true)? else {
        return Ok(HistoryUpdate::Clear);
    };
    let own = view.prefix.len();
    let mut rows = Vec::new();
    let mut files = BTreeSet::new();
    let mut first_prompt = None;
    for (part, segment) in parts(view, &read) {
        for (turn, items) in turns_of(&segment.turns, &segment.items) {
            for item in items {
                let parsed = Item::parse(item);
                if part == own {
                    files.extend(parsed.changed_files().iter().cloned());
                    first_prompt = first_prompt.or_else(|| prompt_text(&parsed));
                }
                rows.extend(message_rows(item, &parsed, reading_key(part, turn.ordinal, item.ordinal)));
            }
        }
    }
    rows.sort_by_key(|r| r.byte_offset);
    let mark = HistoryMark {
        view: view.clone(),
        next: read.next,
        prefix_next: read.prefix_next.clone(),
        items: read.own_items,
        last_key: rows.last().map(|r| r.byte_offset),
        prompts: prompts(&rows),
        first_prompt,
        last_prompt: last_prompt(&rows),
        files,
    };
    Ok(HistoryUpdate::Replace { rows, mark })
}

/// The items changed at or after `since`, when they only add to the rows `had` stands for;
/// `None` when the thread is to be read again in full.
fn append(db: &HistoryDb, view: &HistoryView, since: i64, had: &HistoryMark) -> Result<Option<HistoryUpdate>> {
    let filter = ItemFilter { types: Some(INDEXED_TYPES), updated_since: Some(since), ..Default::default() };
    let Some(read) = db.read_view(view, filter, false)? else { return Ok(Some(HistoryUpdate::Clear)) };
    let own = read.own();
    let turns: HashMap<&str, i64> = own.turns.iter().map(|t| (t.turn_id.as_str(), t.ordinal)).collect();
    // an earlier item changed, items went missing, or one has no turn in the table
    if read.own_items != had.items + read.new_items
        || own.items.iter().any(|i| i.ordinal < since || !turns.contains_key(i.turn_id.as_str()))
    {
        return Ok(None);
    }
    let part = view.prefix.len();
    let mut rows = Vec::new();
    let mut mark = had.clone();
    for item in &own.items {
        let parsed = Item::parse(item);
        mark.files.extend(parsed.changed_files().iter().cloned());
        if mark.first_prompt.is_none() {
            mark.first_prompt = prompt_text(&parsed);
        }
        rows.extend(message_rows(item, &parsed, reading_key(part, turns[item.turn_id.as_str()], item.ordinal)));
    }
    rows.sort_by_key(|r| r.byte_offset);
    // a row before the ones indexed: a full read puts it in its place
    if rows.first().is_some_and(|r| had.last_key.is_some_and(|last| r.byte_offset <= last)) {
        return Ok(None);
    }
    mark.next = read.next;
    mark.items = read.own_items;
    mark.last_key = rows.last().map(|r| r.byte_offset).or(had.last_key);
    mark.prompts += prompts(&rows);
    mark.last_prompt = last_prompt(&rows).or(mark.last_prompt);
    Ok(Some(HistoryUpdate::Append { rows, mark }))
}

/// The parts of a read with their place in the view: an ancestor's, or the thread's own after
/// all of them (whichever ancestors the read found).
fn parts<'a>(view: &'a HistoryView, read: &'a ThreadRead) -> Vec<(usize, &'a crate::codex::history::PartRead)> {
    let index: HashMap<&str, usize> = view.prefix.iter().enumerate().map(|(i, s)| (s.thread.as_str(), i)).collect();
    let own = read.parts.len() - 1;
    read.parts
        .iter()
        .enumerate()
        .map(|(i, p)| match i == own {
            true => (view.prefix.len(), p),
            false => (index[p.thread.as_str()], p),
        })
        .collect()
}

fn prompt_text(item: &Item) -> Option<String> {
    match item {
        Item::User { text, .. } if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    }
}

fn prompts(rows: &[MessageRow]) -> u32 {
    rows.iter().filter(|r| r.kind == TextKind::Prompt).count() as u32
}

fn last_prompt(rows: &[MessageRow]) -> Option<String> {
    rows.iter().rev().find(|r| r.kind == TextKind::Prompt && !r.text.trim().is_empty()).map(|r| r.text.clone())
}

/// Write a thread's update (inside the scan's write transaction, its row written).
pub(super) fn apply(db: &Db, id: &SessionId, update: &HistoryUpdate) -> Result<()> {
    match update {
        HistoryUpdate::Replace { rows, mark } => {
            db.delete_messages(id)?;
            db.insert_messages(id, rows)?;
            write_mark(db, id, mark)
        }
        HistoryUpdate::Append { rows, mark } => {
            db.insert_messages(id, rows)?;
            write_mark(db, id, mark)
        }
        HistoryUpdate::Clear => {
            db.delete_messages(id)?;
            db.conn.execute("DELETE FROM codex_history WHERE session_id = ?1", [id.row_key()])?;
            Ok(())
        }
    }
}

fn write_mark(db: &Db, id: &SessionId, mark: &HistoryMark) -> Result<()> {
    db.conn
        .prepare_cached("INSERT INTO codex_history (session_id, data) VALUES (?1, ?2) ON CONFLICT(session_id) DO UPDATE SET data = excluded.data")?
        .execute(params![id.row_key(), serde_json::to_string(mark)?])?;
    Ok(())
}

/// Open the Codex home's history database for a scan; `None` when it has none or it cannot be
/// opened now (every thread keeps its rows).
pub(super) fn open(dir: &CodexDir) -> Option<HistoryDb> {
    HistoryDb::open(dir).ok().flatten()
}

/// The threads the history database has turns of (`CodexThread::in_history_db`).
pub(super) fn threads(db: Option<&HistoryDb>) -> Option<HashSet<String>> {
    db.and_then(|db| db.threads().ok().flatten())
}

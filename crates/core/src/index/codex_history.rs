//! Codex threads' conversations in the index (plan `2026-11-23-codex-integration`,
//! `conversation-search.md` "接到现有入口" 1–2): the `messages` rows of each thread's items in
//! Codex's thread history database, at their logical addresses, and the facts of a row that come
//! from them (prompt count, first and last prompt, changed files).
//!
//! Read incrementally. `codex_history` keeps, per thread, how far it was read
//! (`HistoryMark::next`, the projection's `next_rollout_ordinal` then) and what its rows add up
//! to. A scan reads nothing of a thread whose ordinal has not moved; only the items added or
//! changed at or after it when it moved on (`ItemFilter::changed_since`: an item added with the
//! default update ordinal is added all the same); the whole thread again when the ordinal moved
//! back, the thread left the projection table, items went missing below it (the count of those
//! added does not add up), an earlier item changed, an item came before rows already indexed,
//! an item's turn is not in the table, the turns below it are not those read (rows are keyed by
//! their turn's place among them, `reading_key`), or its view changed (a fork's ancestors). A fork is also
//! read again when an ancestor's part changed (`HistoryDb::check_prefix`: its counts, or an item
//! of it updated after the ancestor's projection was where the mark has it). So appending never
//! reorders or rewrites rows, and the rows are always those a full read gives (tests:
//! `codex_history.rs`).
//!
//! The items are read in `prepare` (outside the write transaction) and written in `apply`, both
//! under `index::codex`'s supersede check: a scan that another wrote Codex rows after writes
//! none of this either.

use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::db::Db;
use crate::codex::conversation::turns_of;
use crate::codex::history::{HistoryDb, HistoryTurn, INDEXED_TYPES, ItemFilter, PartState, PrefixCheck, ThreadRead};
use crate::codex::items::{Item, message_rows, reading_key};
use crate::model::{HistoryView, MessageRow, SessionId, SessionSummary, TextKind};

/// How far a thread was read, and what its rows add up to (`codex_history.data`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct HistoryMark {
    /// What was read: the thread and its fork prefix.
    pub view: HistoryView,
    /// The projection's next ordinal then; `None`: the thread was not in the projection table.
    pub next: Option<i64>,
    /// Each ancestor's part as read (`ThreadRead::prefix`): a fork is read again when one
    /// changed (its parent's projection caught up with the base, an item before the base was
    /// updated).
    #[serde(default)]
    pub prefix: Vec<PartState>,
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
    /// A turn of its own had no row then (`HistoryTurn::placed`): its rows were keyed by its
    /// first item, and a row that comes later moves them, so the next read is a full one.
    #[serde(default)]
    pub placed: bool,
    /// Its own turns below `next` then, in reading order (`turn_digest`). Rows are keyed by
    /// their turn's place among the part's turns (`reading_key`), so when the turns below `next`
    /// are not these any more (a turn row came below it) the next read is a full one.
    #[serde(default)]
    pub turns: Option<u64>,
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
    /// Its rows stay; its mark is this (a fork's ancestors moved on, nothing of its parts
    /// changed: the next scan looks from where they are now).
    Mark(HistoryMark),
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
            Some(HistoryUpdate::Replace { mark, .. } | HistoryUpdate::Append { mark, .. } | HistoryUpdate::Mark(mark)) => Some(mark),
            Some(HistoryUpdate::Clear) => None,
            None => stored.get(id),
        }
    }
}

/// How a thread is to be read.
enum Plan {
    Full,
    /// On from this ordinal; the ancestors' parts are these now when they moved.
    From(i64, Option<Vec<PartState>>),
    /// Not at all: only its ancestors moved, to these.
    Mark(Vec<PartState>),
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
pub(super) fn prepare(history: Option<&HistoryDb>, rows: &[SessionSummary], stored: &HashMap<String, HistoryMark>, favorites: &HashMap<String, SessionSummary>) -> Result<HistoryPlan> {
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
        if favorites.contains_key(id) {
            continue;
        }
        let mark = stored.get(id);
        let Some(view) = s.history_view() else {
            if mark.is_some() {
                plan.updates.insert(id.to_string(), HistoryUpdate::Clear);
                plan.report.cleared += 1;
            }
            continue;
        };
        let Some(db) = readable else { continue };
        let how = match mark.filter(|m| m.view == view) {
            None => Plan::Full,
            Some(m) => {
                let parts = match db.check_prefix(&view, &m.prefix, &projections)? {
                    PrefixCheck::Changed => None,
                    PrefixCheck::Same => Some(None),
                    PrefixCheck::Moved(parts) => Some(Some(parts)),
                };
                match (parts, projections.get(id).copied()) {
                    (None, _) => Plan::Full,
                    (Some(None), Some(next)) if m.next == Some(next) => continue,
                    (Some(Some(parts)), Some(next)) if m.next == Some(next) => Plan::Mark(parts),
                    (Some(parts), Some(next)) if m.next.is_some_and(|had| had < next) => Plan::From(m.next.unwrap(), parts),
                    _ => Plan::Full,
                }
            }
        };
        let update = match how {
            Plan::Mark(parts) => HistoryUpdate::Mark(HistoryMark { prefix: parts, ..mark.unwrap().clone() }),
            Plan::From(since, parts) => match append(db, &view, since, mark.unwrap(), parts)? {
                Some(update) => update,
                None => full(db, &view)?,
            },
            Plan::Full => full(db, &view)?,
        };
        match &update {
            // gone between the scan's look at the database and this read: nothing to clear yet
            HistoryUpdate::Clear if mark.is_none() => continue,
            HistoryUpdate::Clear => plan.report.cleared += 1,
            HistoryUpdate::Mark(_) => {}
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
    Ok(replace(view, &read))
}

pub(super) fn replace(view: &HistoryView, read: &ThreadRead) -> HistoryUpdate {
    let own = view.prefix.len();
    let mut rows = Vec::new();
    let mut files = BTreeSet::new();
    let mut first_prompt = None;
    for (part, segment) in parts(view, read) {
        for (rank, (_, items)) in turns_of(&segment.turns, &segment.items).into_iter().enumerate() {
            for item in items {
                if !item.item_type.is_empty() && !INDEXED_TYPES.contains(&item.item_type.as_str()) {
                    continue;
                }
                let parsed = Item::parse(item);
                if part == own {
                    files.extend(parsed.changed_files().iter().cloned());
                    first_prompt = first_prompt.or_else(|| prompt_text(&parsed));
                }
                rows.extend(message_rows(item, &parsed, reading_key(part, rank, item.ordinal)));
            }
        }
    }
    rows.sort_by_key(|r| r.byte_offset);
    let mark = HistoryMark {
        view: view.clone(),
        next: read.next,
        prefix: read.prefix.clone(),
        items: read.own_items,
        last_key: rows.last().map(|r| r.byte_offset),
        prompts: prompts(&rows),
        first_prompt,
        last_prompt: last_prompt(&rows),
        files,
        placed: read.own().turns.iter().any(|t| t.placed),
        turns: Some(turn_digest(&read.own().turns)),
    };
    HistoryUpdate::Replace { rows, mark }
}

/// A digest of turns in reading order (FNV-1a over their ids, ordinals and whether placed):
/// stable across builds, as it is kept in the index.
fn turn_digest<'a>(turns: impl IntoIterator<Item = &'a HistoryTurn>) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for t in turns {
        eat(t.turn_id.as_bytes());
        eat(&[0xff]);
        eat(&t.ordinal.to_le_bytes());
        eat(&[u8::from(t.placed)]);
    }
    hash
}

/// The items added or changed at or after `since`, when they only add to the rows `had` stands
/// for; `None` when the thread is to be read again in full. `prefix`: the ancestors' parts now,
/// when they moved.
fn append(db: &HistoryDb, view: &HistoryView, since: i64, had: &HistoryMark, prefix: Option<Vec<PartState>>) -> Result<Option<HistoryUpdate>> {
    let filter = ItemFilter { types: Some(INDEXED_TYPES), changed_since: Some(since), ..Default::default() };
    let Some(read) = db.read_view(view, filter, false)? else { return Ok(Some(HistoryUpdate::Clear)) };
    let own = read.own();
    // the turns' places: those below `since` are the ones read then (checked next), the others
    // begin at or after it and come after them
    let turns: HashMap<&str, usize> = own.turns.iter().enumerate().map(|(rank, t)| (t.turn_id.as_str(), rank)).collect();
    // an earlier item changed, items went missing below `since` (the added ones are counted and
    // taken by the same `rollout_ordinal >= since`), a turn has no row now or had none then (its
    // place is its first item until a row comes), or the turns below `since` are not those read
    let placed = had.placed || own.turns.iter().any(|t| t.placed);
    let same_turns = had.turns == Some(turn_digest(own.turns.iter().filter(|t| t.ordinal < since)));
    if placed
        || !same_turns
        || read.own_items != had.items + read.added
        || own.items.iter().any(|i| i.ordinal < since || !turns.contains_key(i.turn_id.as_str()))
    {
        return Ok(None);
    }
    let part = view.prefix.len();
    let mut rows = Vec::new();
    let mut mark = had.clone();
    if let Some(prefix) = prefix {
        mark.prefix = prefix;
    }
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
    mark.turns = Some(turn_digest(&own.turns));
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

/// The index's rows of a thread a scan searches instead of its items (decision 19, `search::codex`).
#[derive(Debug)]
pub(crate) struct CurrentRows {
    /// Its rows in reading order: what a read of the history database gives now, below `since`
    /// for its own items (all of its ancestors' parts).
    pub rows: Vec<MessageRow>,
    /// The ordinal the index read its own items to (the mark's `next`).
    pub since: i64,
    /// Its own turns below `since` (their ids): an item at or after `since` of one of them came
    /// late, and belongs among the rows.
    pub turns: HashSet<String>,
}

/// What the index has of a thread for a search: its mark and its message rows.
pub(crate) struct IndexedRows {
    mark: HistoryMark,
    rows: Vec<MessageRow>,
}

/// The index's mark and rows of thread `id`, from one read transaction of the index; only the
/// index is read. `None` when the index has none of it (not read yet, cleared), or read another
/// view of it, or a mark the rows cannot stand on (a turn of its own placed: rows keyed by it move
/// when its row comes; an older mark without the turns' digest or the ordinal read to).
pub(crate) fn indexed_rows(index: &Db, id: &SessionId, view: &HistoryView) -> Result<Option<IndexedRows>> {
    let tx = index.conn.unchecked_transaction()?;
    let data: Option<String> =
        index.conn.prepare_cached("SELECT data FROM codex_history WHERE session_id = ?1")?.query_row([id.row_key()], |r| r.get(0)).optional()?;
    let Some(mark) = data.and_then(|d| serde_json::from_str::<HistoryMark>(&d).ok()) else { return Ok(None) };
    if mark.view != *view || mark.placed || mark.turns.is_none() || mark.next.is_none() {
        return Ok(None);
    }
    let rows = index.messages(id)?;
    tx.commit()?;
    Ok(Some(IndexedRows { mark, rows }))
}

/// The rows `indexed` holds, when they are what a read of the history database gives now below
/// the ordinal the index read its own items to; only the history database is read. The fork's
/// ancestors' parts are as read (`HistoryDb::check_prefix`), and below that ordinal its own items
/// are as many as read, none of them changed since (`ItemFilter::changed_since`), and its turns
/// are those read (`HistoryMark::turns`). `None` when they may not be: the history database is to
/// be read instead.
pub(crate) fn current_rows(history: &HistoryDb, view: &HistoryView, indexed: IndexedRows) -> Result<Option<CurrentRows>> {
    let IndexedRows { mark, rows } = indexed;
    let since = mark.next.expect("indexed_rows keeps marks with one");
    if !view.prefix.is_empty() && matches!(history.check_prefix(view, &mark.prefix, &history.projections()?)?, PrefixCheck::Changed) {
        return Ok(None);
    }
    if history.count(&view.thread, None, Some(since))? != mark.items {
        return Ok(None);
    }
    let turns = history.turns(&view.thread, Some(since))?;
    if mark.turns != Some(turn_digest(&turns)) {
        return Ok(None);
    }
    let changed = ItemFilter { below: Some(since), changed_since: Some(since), types: Some(INDEXED_TYPES), ..Default::default() };
    if !history.items(&view.thread, changed, Some(1))?.is_empty() {
        return Ok(None);
    }
    Ok(Some(CurrentRows { rows, since, turns: turns.into_iter().map(|t| t.turn_id).collect() }))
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
        HistoryUpdate::Mark(mark) => write_mark(db, id, mark),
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

/// The threads the history database has turns of (`CodexThread::in_history_db`).
pub(super) fn threads(db: Option<&HistoryDb>) -> Option<HashSet<String>> {
    db.and_then(|db| db.threads().ok().flatten())
}

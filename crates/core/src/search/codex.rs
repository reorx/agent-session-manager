//! Regex search of Codex threads (plan `2026-11-23-codex-integration`, P2
//! `conversation-search.md` "接到现有入口" 3).
//!
//! Without the Tools scope (decision 19) a thread is searched in ASM's index: its message rows
//! (prompts, replies and thinking, a fork's prefix included, in reading order) when they are what a
//! read of Codex's history database gives now below the ordinal the index read the thread to
//! (`index::codex_history::indexed_rows`, then `current_rows`), then the items Codex added since,
//! read from the history database. When the rows may not be that (the index has none of the
//! thread, or a query of it fails; an earlier item or turn changed, a late item belongs to an
//! earlier turn), or with the Tools scope (tool items are
//! not in the index), the thread is read from the history database part by part (a fork's
//! ancestors' below its base, then its own below the projection's next ordinal:
//! `HistoryDb::view_parts`, as the reader has them), page by page in ordinal order
//! (`HistoryDb::items`, `CodexSearch::page` items a page), each page its own short query on a
//! read-only connection. A scan looks at `cancelled` between pages, so a new search stops a long
//! thread part-way.
//!
//! An item is searched by the texts the index and the reader take from it (`Item::search_texts`,
//! from `Item::texts`: what was decoded from the JSON, so an escape is no text; an empty one is not
//! searched), each at its logical address (turn, item, part). Read from the history database
//! without the Tools scope, only user input, agent messages and reasoning are read (the type column
//! filters them in SQLite). Unknown types are searched by the text found in them, damaged items by
//! their JSON, as the reader shows them; neither fails the search. Claude's byte prefilter is not
//! used: an item's text is JSON-escaped in the column.
//!
//! Matches come out in reading order: by part, then by turn (`HistoryTurn::order`: the place the
//! index keys rows by and the reader puts cards in), then by item and part. So a thread's first
//! match is the first one its conversation shows, and the index's first hit for the same text.
//! Every match is counted; only those among the first `keep` so far get a snippet (`Ranked`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use anyhow::Result;
use regex::Regex;

use super::Highlighted;
use super::regex::{MAX_FIELD_CHARS, Match, MatchRole, RegexOptions, Snippet, ToolLine, ToolLineKind, compile_query, highlight_all, make_snippet};
use crate::codex::CodexDir;
use crate::codex::conversation::{open_history, unavailable};
use crate::codex::history::{HistoryDb, HistoryItem, ItemFilter, PartRead};
use crate::codex::items::{Item, SearchText};
use crate::index::Db;
use crate::index::codex_history::{current_rows, indexed_rows};
use crate::model::{HistoryView, ItemAddress, MessageAt, MessageRow, SessionId, TextKind, Unreadable};

/// Items a page by default: a page of user input and replies is well under a megabyte, one of
/// commands a few (their output is in the JSON).
pub const PAGE: usize = 512;

/// The item types read without the Tools scope.
const PROMPT_TYPES: &[&str] = &["userMessage"];
const ASSISTANT_TYPES: &[&str] = &["agentMessage", "reasoning"];
pub(super) const TEXT_TYPES: &[&str] = &["userMessage", "agentMessage", "reasoning"];

/// Where a scan reads Codex threads from.
#[derive(Clone, Debug)]
pub struct CodexSearch {
    pub dir: CodexDir,
    /// ASM's index: without the Tools scope a thread is searched in its rows there (decision 19);
    /// `None`, or an index that cannot be opened: always in the history database.
    pub index: Option<PathBuf>,
    /// Items read a page (at least 1).
    pub page: usize,
}

impl CodexSearch {
    pub fn new(dir: CodexDir) -> CodexSearch {
        CodexSearch { dir, index: None, page: PAGE }
    }

    /// Search threads without the Tools scope in the index at `path`.
    pub fn with_index(self, path: PathBuf) -> CodexSearch {
        CodexSearch { index: Some(path), ..self }
    }

    /// Every match of `query` in thread `id` (`view`), in reading order, read as a scan reads it;
    /// or why the thread cannot be read (as the reader says it).
    pub fn thread(&self, id: &SessionId, view: &HistoryView, query: &str, opts: &RegexOptions) -> Result<ThreadMatches, Unreadable> {
        let re = compile_query(query, opts.case_sensitive).expect("escaped query always compiles");
        if view.snapshot.is_some() {
            return search_snapshot(view, &re, opts, usize::MAX, self.page, &|| false).map(|found| found.expect("never cancelled"));
        }
        let conn = Conn { history: open_history(&self.dir)?, index: self.open_index() };
        match conn.scan(self, id, view, &re, opts, usize::MAX, &|| false).map_err(unavailable)? {
            Outcome::Found(found) => Ok(found),
            Outcome::Gone => Err(Unreadable::Gone),
            Outcome::Cancelled => unreachable!("never cancelled"),
        }
    }

    fn open_index(&self) -> Option<Db> {
        self.index.as_deref().and_then(|path| Db::open_read_only(path).ok())
    }
}

/// A thread's matches: all of them counted, the first `keep` built, in reading order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadMatches {
    pub count: usize,
    pub matches: Vec<Match>,
}

/// Every match of `query` in the thread `view` stands for, read from the history database, in
/// reading order; or why the thread cannot be read (as the reader says it).
pub fn search_thread(dir: &CodexDir, view: &HistoryView, query: &str, opts: &RegexOptions) -> Result<ThreadMatches, Unreadable> {
    let re = compile_query(query, opts.case_sensitive).expect("escaped query always compiles");
    if view.snapshot.is_some() {
        return search_snapshot(view, &re, opts, usize::MAX, PAGE, &|| false).map(|found| found.expect("never cancelled"));
    }
    let db = open_history(dir)?;
    match scan_view(&db, view, &re, opts, usize::MAX, PAGE, &|| false).map_err(unavailable)? {
        Outcome::Found(found) => Ok(found),
        Outcome::Gone => Err(Unreadable::Gone),
        Outcome::Cancelled => unreachable!("never cancelled"),
    }
}

/// What a scan of one thread found.
pub(crate) enum ThreadScan {
    Found(ThreadMatches),
    /// The database could not be read (not there, locked, of another layout), or has no turn of
    /// the thread any more.
    Unread,
}

enum Outcome {
    Found(ThreadMatches),
    Gone,
    Cancelled,
}

/// A worker's connections: the history database, and the index when the source has one that
/// opens.
struct Conn {
    history: HistoryDb,
    index: Option<Db>,
}

impl Conn {
    fn scan(&self, source: &CodexSearch, id: &SessionId, view: &HistoryView, re: &Regex, opts: &RegexOptions, keep: usize, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Outcome> {
        let page = source.page.max(1);
        if let (Some(index), Some(types)) = (&self.index, types_for(opts)) {
            if let Some(out) = search_rows(&self.history, index, id, view, re, opts, types, keep, page, cancelled)? {
                return Ok(out);
            }
        }
        scan_view(&self.history, view, re, opts, keep, page, cancelled)
    }
}

/// The connections a scan's workers share, one set per worker at a time, opened as needed. Once
/// the history database fails to open, the scan's other threads are counted unread without trying
/// again (each try may wait for a lock).
pub(crate) struct Threads<'a> {
    source: &'a CodexSearch,
    idle: Mutex<Vec<Conn>>,
    path: Mutex<Option<PathBuf>>,
    broken: AtomicBool,
    opened: AtomicUsize,
}

impl<'a> Threads<'a> {
    pub(crate) fn new(source: &'a CodexSearch) -> Threads<'a> {
        Threads { source, idle: Mutex::new(Vec::new()), path: Mutex::new(None), broken: AtomicBool::new(false), opened: AtomicUsize::new(0) }
    }

    /// The history database's path, once a connection opened it.
    pub(crate) fn path(&self) -> Option<PathBuf> {
        self.path.lock().unwrap().clone()
    }

    /// Sets of connections opened so far: the most workers that read a thread at once.
    pub(crate) fn opened(&self) -> usize {
        self.opened.load(Ordering::Relaxed)
    }

    fn connection(&self) -> Option<Conn> {
        if let Some(conn) = self.idle.lock().unwrap().pop() {
            return Some(conn);
        }
        if self.broken.load(Ordering::Relaxed) {
            return None;
        }
        match open_history(&self.source.dir) {
            Ok(history) => {
                self.path.lock().unwrap().get_or_insert_with(|| history.path.clone());
                self.opened.fetch_add(1, Ordering::Relaxed);
                Some(Conn { history, index: self.source.open_index() })
            }
            Err(_) => {
                self.broken.store(true, Ordering::Relaxed);
                None
            }
        }
    }

    /// The first `keep` matches of thread `id` (`view`) and their count; `None` when cancelled.
    pub(crate) fn scan(&self, id: &SessionId, view: &HistoryView, re: &Regex, opts: &RegexOptions, keep: usize, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<ThreadScan> {
        if view.snapshot.is_some() {
            return match search_snapshot(view, re, opts, keep, self.source.page, cancelled) {
                Ok(found) => found.map(ThreadScan::Found),
                Err(_) => Some(ThreadScan::Unread),
            };
        }
        let Some(conn) = self.connection() else { return Some(ThreadScan::Unread) };
        let out = match conn.scan(self.source, id, view, re, opts, keep, cancelled) {
            Ok(Outcome::Found(found)) => Some(ThreadScan::Found(found)),
            // gone since the search was asked for (S3 of review-search.md): not a thread without a match
            Ok(Outcome::Gone) => Some(ThreadScan::Unread),
            Ok(Outcome::Cancelled) => None,
            // a read of this thread failed (a lock held past the timeout): the others go on
            Err(_) => Some(ThreadScan::Unread),
        };
        self.idle.lock().unwrap().push(conn);
        out
    }
}

/// The first `keep` matches by place, every one counted. A match's snippet is built only when it
/// is among the first `keep` so far (S2 of review-search.md: a broad query over long outputs
/// builds one snippet, not one per match).
struct Ranked<K> {
    keep: usize,
    count: usize,
    best: Vec<(K, Match)>,
}

impl<K: Ord> Ranked<K> {
    fn new(keep: usize) -> Ranked<K> {
        Ranked { keep, count: 0, best: Vec::new() }
    }

    fn offer(&mut self, key: K, build: impl FnOnce() -> Match) {
        self.count += 1;
        if self.keep == 0 || (self.best.len() >= self.keep && self.best.last().is_some_and(|(last, _)| *last <= key)) {
            return;
        }
        let at = self.best.partition_point(|(k, _)| *k <= key);
        self.best.insert(at, (key, build()));
        self.best.truncate(self.keep);
    }

    fn matches(self) -> Vec<Match> {
        self.best.into_iter().map(|(_, m)| m).collect()
    }
}

/// A match's place in reading order: part of the view, its turn's (`HistoryTurn::order`), item
/// ordinal, text part.
type Place = (usize, (i64, bool, String), i64, u32);

fn search_snapshot(view: &HistoryView, re: &Regex, opts: &RegexOptions, keep: usize, page: usize, cancelled: &dyn Fn() -> bool) -> Result<Option<ThreadMatches>, Unreadable> {
    if cancelled() {
        return Ok(None);
    }
    let read = crate::codex::snapshot::read(view).map_err(crate::codex::snapshot::unreadable)?;
    let types = types_for(opts);
    if types.is_some_and(|t| t.is_empty()) {
        return Ok(Some(ThreadMatches::default()));
    }
    let mut ranked: Ranked<Place> = Ranked::new(keep);
    for (part, segment) in read.parts.iter().enumerate() {
        let turns: HashMap<_, _> = segment.turns.iter().map(|turn| (&turn.turn_id, order_key(&turn.order()))).collect();
        for chunk in segment.items.chunks(page.max(1)) {
            if cancelled() {
                return Ok(None);
            }
            for item in chunk.iter().filter(|item| types.is_none_or(|types| item.item_type.is_empty() || types.contains(&item.item_type.as_str()))) {
                let turn = turns.get(&item.turn_id).cloned().unwrap_or_else(|| (i64::MAX, true, item.turn_id.clone()));
                offer_item(item, re, opts, &mut ranked, |text| (part, turn.clone(), item.ordinal, text));
            }
        }
    }
    Ok(Some(ThreadMatches { count: ranked.count, matches: ranked.matches() }))
}

/// The places of a part's turns (`HistoryTurn::order`), a turn without a row placed at its first
/// item as `HistoryDb::place_missing` places it; read when the first match of the part needs them.
struct TurnPlaces<'a> {
    db: &'a HistoryDb,
    thread: &'a str,
    below: Option<i64>,
    known: Option<HashMap<String, (i64, bool, String)>>,
}

impl<'a> TurnPlaces<'a> {
    fn new(db: &'a HistoryDb, thread: &'a str, below: Option<i64>) -> TurnPlaces<'a> {
        TurnPlaces { db, thread, below, known: None }
    }

    fn of(&mut self, item: &HistoryItem) -> Result<(i64, bool, String)> {
        if self.known.is_none() {
            let turns = self.db.turns(self.thread, self.below)?;
            self.known = Some(turns.iter().map(|t| (t.turn_id.clone(), order_key(&t.order()))).collect());
        }
        let known = self.known.as_mut().expect("read above");
        if let Some(key) = known.get(&item.turn_id) {
            return Ok(key.clone());
        }
        let mut part = PartRead { thread: self.thread.to_string(), turns: Vec::new(), items: vec![HistoryItem { turn_id: item.turn_id.clone(), ..Default::default() }] };
        self.db.place_missing(&mut part, self.below)?;
        let key = part.turns.first().map_or((i64::MAX, true, item.turn_id.clone()), |t| order_key(&t.order()));
        known.insert(item.turn_id.clone(), key.clone());
        Ok(key)
    }
}

fn order_key(order: &(i64, bool, &str)) -> (i64, bool, String) {
    (order.0, order.1, order.2.to_string())
}

/// A view read from the history database, part by part, page by page.
fn scan_view(db: &HistoryDb, view: &HistoryView, re: &Regex, opts: &RegexOptions, keep: usize, page: usize, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Outcome> {
    let Some(bounds) = db.view_parts(view, true)? else { return Ok(Outcome::Gone) };
    let types = types_for(opts);
    if types.is_some_and(|t| t.is_empty()) {
        return Ok(Outcome::Found(ThreadMatches::default()));
    }
    let mut ranked: Ranked<Place> = Ranked::new(keep);
    for bound in &bounds.parts {
        let mut turns = TurnPlaces::new(db, &bound.thread, bound.below);
        let filter = ItemFilter { below: bound.below, types, ..Default::default() };
        if !pages(db, &bound.thread, filter, page, cancelled, |item| {
            let turn = turns.of(item)?;
            offer_item(item, re, opts, &mut ranked, |text| (bound.place, turn.clone(), item.ordinal, text));
            Ok(true)
        })? {
            return Ok(Outcome::Cancelled);
        }
    }
    Ok(Outcome::Found(ThreadMatches { count: ranked.count, matches: ranked.matches() }))
}

/// Go through the items of `thread` that `filter` lets through, `page` at a time, in ordinal
/// order; `cancelled` is looked at before each page. `false` when cancelled, or when `each` says
/// to stop.
pub(super) fn pages(db: &HistoryDb, thread: &str, mut filter: ItemFilter, page: usize, cancelled: &(dyn Fn() -> bool + Sync), mut each: impl FnMut(&HistoryItem) -> Result<bool>) -> Result<bool> {
    loop {
        if cancelled() {
            return Ok(false);
        }
        let items = db.items(thread, filter, Some(page))?;
        for item in &items {
            if !each(item)? {
                return Ok(false);
            }
        }
        match items.last() {
            Some(last) if items.len() == page => filter.after = Some(last.ordinal),
            _ => return Ok(true),
        }
    }
}

/// Decision 19: the thread in the index's rows, then the items Codex added since (`None` when
/// the rows may not stand for what the history database has: read it instead).
#[allow(clippy::too_many_arguments)]
fn search_rows(
    db: &HistoryDb,
    index: &Db,
    id: &SessionId,
    view: &HistoryView,
    re: &Regex,
    opts: &RegexOptions,
    types: &[&str],
    keep: usize,
    page: usize,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<Outcome>> {
    if cancelled() {
        return Ok(Some(Outcome::Cancelled));
    }
    let Some(bounds) = db.view_parts(view, true)? else { return Ok(Some(Outcome::Gone)) };
    if types.is_empty() {
        return Ok(Some(Outcome::Found(ThreadMatches::default())));
    }
    // the index is optional (S7 of review-search-r1.md): rows it cannot give, because a query of
    // it failed (its tables missing around a rebuild), are read from the history database
    let Ok(Some(indexed)) = indexed_rows(index, id, view) else { return Ok(None) };
    let Some(current) = current_rows(db, view, indexed)? else { return Ok(None) };
    let own = bounds.parts.last().expect("a view has the thread's own part");
    // the projection went back below where the index read: the rows have items a read has not
    let Some(next) = own.below.filter(|next| *next >= current.since) else { return Ok(None) };

    // the rows, in reading order: before anything Codex added since
    let mut rows: Ranked<usize> = Ranked::new(keep);
    for (n, row) in current.rows.iter().enumerate() {
        offer_row(row, re, opts, &mut rows, n);
    }
    // the items added since, in their turns' places after the rows (a turn of the rows' is a late
    // item: its place is among them)
    let mut added: Ranked<Place> = Ranked::new(keep.saturating_sub(rows.best.len()));
    let mut turns = TurnPlaces::new(db, &view.thread, Some(next));
    // from `since` on; at the lowest ordinal there is nothing below it to leave out (S6 of
    // review-search-r1.md: a damaged projection at i64::MIN must not overflow)
    let filter = ItemFilter { after: current.since.checked_sub(1), below: Some(next), types: Some(types), ..Default::default() };
    let mut late = false;
    let done = pages(db, &view.thread, filter, page, cancelled, |item| {
        if current.turns.contains(&item.turn_id) {
            late = true;
            return Ok(false);
        }
        let turn = turns.of(item)?;
        offer_item(item, re, opts, &mut added, |text| (own.place, turn.clone(), item.ordinal, text));
        Ok(true)
    })?;
    match (done, late) {
        (_, true) => Ok(None),
        (false, false) => Ok(Some(Outcome::Cancelled)),
        (true, false) => {
            let count = rows.count + added.count;
            let mut matches = rows.matches();
            matches.extend(added.matches());
            Ok(Some(Outcome::Found(ThreadMatches { count, matches })))
        }
    }
}

/// A message row's match, if it has one, as `offer_item` gives its item's.
fn offer_row(row: &MessageRow, re: &Regex, opts: &RegexOptions, ranked: &mut Ranked<usize>, n: usize) {
    let (role, label) = match row.kind {
        TextKind::Prompt => (MatchRole::User, ""),
        TextKind::Reply => (MatchRole::Assistant, ""),
        TextKind::Thinking => (MatchRole::Assistant, "thinking"),
        TextKind::Other => return,
    };
    let MessageAt::Item(at) = &row.at else { return };
    if row.text.is_empty() || !opts.roles.contains(role) || !labelled(label, &opts.labels) {
        return;
    }
    let Some(m) = re.find(&row.text) else { return };
    ranked.offer(n, || Match {
        role,
        // `message_rows` writes an item without a creation time as 0
        timestamp_ms: (row.ts != 0).then_some(row.ts),
        detail: label.to_string(),
        snippet: Snippet::Text(make_snippet(&row.text, m.range(), opts.context)),
        at: Some(at.clone()),
    });
}

/// The item types a scan reads; `None`: all of them (the Tools scope).
fn types_for(opts: &RegexOptions) -> Option<&'static [&'static str]> {
    match (opts.roles.user, opts.roles.assistant, opts.roles.tool) {
        (_, _, true) => None,
        (true, true, false) => Some(TEXT_TYPES),
        (true, false, false) => Some(PROMPT_TYPES),
        (false, true, false) => Some(ASSISTANT_TYPES),
        (false, false, false) => Some(&[]),
    }
}

/// Offer each text of `item` that matches (one match a text) at its place `place(text part)`.
fn offer_item<K: Ord>(item: &HistoryItem, re: &Regex, opts: &RegexOptions, ranked: &mut Ranked<K>, place: impl Fn(u32) -> K) {
    let parsed = Item::parse(item);
    let texts = parsed.search_texts();
    for text in &texts {
        if text.text.is_empty() || !opts.roles.contains(text.role) || !labelled(&text.label, &opts.labels) {
            continue;
        }
        let Some(m) = re.find(text.text) else { continue };
        ranked.offer(place(text.part), || {
            let snippet = match &text.field {
                Some(_) => Snippet::ToolUse(tool_lines(&texts, text.part, re, opts.context)),
                None => Snippet::Text(make_snippet(text.text, m.range(), opts.context)),
            };
            let at = ItemAddress { turn_id: item.turn_id.clone(), item_id: item.item_id.clone(), part: text.part };
            Match { role: text.role, timestamp_ms: item.created_ms, detail: text.label.clone(), snippet, at: Some(at) }
        });
    }
}

/// The labels filter as `search_line` applies it: a label containing one of them, ignoring case.
pub(super) fn labelled(label: &str, labels: &[String]) -> bool {
    if labels.is_empty() {
        return true;
    }
    let label = label.to_lowercase();
    labels.iter().any(|l| label.contains(&l.to_lowercase()))
}

/// A tool call's input as `render_tool_use` shows a Claude call's: every field of it, the one at
/// `hit` marked (a field other than the command or description cut around the match when long),
/// the others plain.
fn tool_lines(texts: &[SearchText], hit: u32, re: &Regex, ctx: usize) -> Vec<ToolLine> {
    texts
        .iter()
        .filter_map(|t| Some((t, t.field.clone()?)))
        .map(|(t, kind)| {
            let long = !matches!(kind, ToolLineKind::Command | ToolLineKind::Description) && t.text.chars().count() > MAX_FIELD_CHARS;
            let text = match (t.part == hit, long) {
                (true, false) => highlight_all(t.text, re),
                (true, true) => re.find(t.text).map_or_else(|| Highlighted::plain(t.text), |m| make_snippet(t.text, m.range(), ctx)),
                (false, false) => Highlighted::plain(t.text),
                (false, true) => {
                    let mut cut: String = t.text.chars().take(MAX_FIELD_CHARS).collect::<String>().replace('\n', "⏎");
                    cut.push('…');
                    Highlighted::plain(cut)
                }
            };
            ToolLine { kind, text }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;
    use crate::search::regex::RoleSet;

    fn opts(user: bool, assistant: bool, tool: bool) -> RegexOptions {
        RegexOptions { roles: RoleSet { user, assistant, tool }, ..Default::default() }
    }

    #[test]
    fn without_the_tools_scope_only_text_items_are_read() {
        assert_eq!(types_for(&opts(true, true, false)), Some(TEXT_TYPES));
        assert_eq!(types_for(&opts(true, false, false)), Some(PROMPT_TYPES));
        assert_eq!(types_for(&opts(false, true, false)), Some(ASSISTANT_TYPES));
        assert_eq!(types_for(&opts(false, false, true)), None);
    }

    #[test]
    fn a_long_field_is_cut_around_the_match_only_where_it_matched() {
        let long = format!("{}needle{}", "a".repeat(400), "b".repeat(400));
        let texts = [
            SearchText { part: 0, role: MatchRole::Tool, label: "tool_use:x".into(), text: "ls", field: Some(ToolLineKind::Command) },
            SearchText { part: 1, role: MatchRole::Tool, label: "tool_use:x".into(), text: &long, field: Some(ToolLineKind::Field("q".into())) },
        ];
        let re = Regex::new("needle").unwrap();
        let lines = tool_lines(&texts, 1, &re, 10);
        assert_eq!(lines[0].text, Highlighted::plain("ls"));
        assert!(lines[1].text.text.starts_with('…') && lines[1].text.text.len() < 40 && lines[1].text.ranges.len() == 1, "{:?}", lines[1]);
        let other = tool_lines(&texts, 0, &Regex::new("ls").unwrap(), 10);
        assert_eq!(other[1].text.text.chars().count(), MAX_FIELD_CHARS + 1);
    }

    /// Only the first `keep` matches by place get built, whatever order they are offered in; all
    /// are counted.
    #[test]
    fn only_the_first_matches_by_place_are_built() {
        let built = std::cell::Cell::new(0);
        let m = |n: i64| {
            built.set(built.get() + 1);
            Match { role: MatchRole::User, timestamp_ms: Some(n), detail: String::new(), snippet: Snippet::Text(Highlighted::plain("x")), at: None }
        };
        let mut ranked = Ranked::new(1);
        for n in [5, 7, 3, 9, 3, 1] {
            ranked.offer(n, || m(n));
        }
        assert_eq!((ranked.count, built.get()), (6, 3), "5, then 3, then 1");
        assert_eq!(ranked.matches().iter().map(|m| m.timestamp_ms).collect::<Vec<_>>(), [Some(1)]);
        let mut all = Ranked::new(usize::MAX);
        for n in [2, 1, 3] {
            all.offer(n, || m(n));
        }
        assert_eq!(all.matches().iter().map(|m| m.timestamp_ms).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
    }
}

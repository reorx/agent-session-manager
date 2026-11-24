//! Regex search of Codex threads (plan `2026-11-23-codex-integration`, P2
//! `conversation-search.md` "直接扫描"): a thread's items are read from Codex's thread history
//! database part by part (a fork's ancestors' below its base, then its own below the projection's
//! next ordinal: `HistoryDb::view_parts`, as the reader has them), page by page in ordinal order
//! (`HistoryDb::items`, `CodexSearch::page` items a page), each page its own short query on a
//! read-only connection. A scan looks at `cancelled` between pages, so a new search stops a long
//! thread part-way.
//!
//! An item is searched by the texts the index and the reader take from it (`Item::search_texts`,
//! from `Item::texts`: what was decoded from the JSON, so an escape is no text), each at its
//! logical address (turn, item, part). Without the Tools scope only user input, agent messages
//! and reasoning are read (the type column filters them in SQLite: tool items, most of the
//! bytes, are not read at all). Unknown types are searched by the text found in them, damaged
//! items by their JSON, as the reader shows them; neither fails the search. Claude's byte
//! prefilter is not used: an item's text is JSON-escaped in the column.
//!
//! Matches come out in reading order: by part, then by turn (`HistoryTurn::order`: the place the
//! index keys rows by and the reader puts cards in), then by item and part. So a thread's first
//! match is the first one its conversation shows, and the index's first hit for the same text.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use regex::Regex;

use super::Highlighted;
use super::regex::{MAX_FIELD_CHARS, Match, RegexOptions, Snippet, ToolLine, ToolLineKind, compile_query, highlight_all, make_snippet};
use crate::codex::CodexDir;
use crate::codex::conversation::{open_history, unavailable};
use crate::codex::history::{HistoryDb, HistoryItem, ItemFilter, PartRead};
use crate::codex::items::{Item, SearchText};
use crate::model::{HistoryView, ItemAddress, Unreadable};

/// Items a page by default: a page of user input and replies is well under a megabyte, one of
/// commands a few (their output is in the JSON).
pub const PAGE: usize = 512;

/// The item types read without the Tools scope.
const PROMPT_TYPES: &[&str] = &["userMessage"];
const ASSISTANT_TYPES: &[&str] = &["agentMessage", "reasoning"];
const TEXT_TYPES: &[&str] = &["userMessage", "agentMessage", "reasoning"];

/// Where a scan reads Codex threads from.
#[derive(Clone, Debug)]
pub struct CodexSearch {
    pub dir: CodexDir,
    /// Items read a page (at least 1).
    pub page: usize,
}

impl CodexSearch {
    pub fn new(dir: CodexDir) -> CodexSearch {
        CodexSearch { dir, page: PAGE }
    }
}

/// A thread's matches: all of them counted, the first `keep` built, in reading order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadMatches {
    pub count: usize,
    pub matches: Vec<Match>,
}

/// Every match of `query` in the thread `view` stands for, in reading order; or why the thread
/// cannot be read (as the reader says it).
pub fn search_thread(dir: &CodexDir, view: &HistoryView, query: &str, opts: &RegexOptions) -> Result<ThreadMatches, Unreadable> {
    let re = compile_query(query, opts.case_sensitive).expect("escaped query always compiles");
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
    /// The database has no turn of it any more: no match.
    Gone,
    /// The database could not be read (not there, locked, of another layout).
    Unread,
}

enum Outcome {
    Found(ThreadMatches),
    Gone,
    Cancelled,
}

/// The connections a scan's workers share, one per worker at a time, opened as needed. Once the
/// database fails to open, the scan's other threads are counted unread without trying again
/// (each try may wait for a lock).
pub(crate) struct Threads<'a> {
    source: &'a CodexSearch,
    idle: Mutex<Vec<HistoryDb>>,
    path: Mutex<Option<PathBuf>>,
    broken: AtomicBool,
}

impl<'a> Threads<'a> {
    pub(crate) fn new(source: &'a CodexSearch) -> Threads<'a> {
        Threads { source, idle: Mutex::new(Vec::new()), path: Mutex::new(None), broken: AtomicBool::new(false) }
    }

    /// The history database's path, once a connection opened it.
    pub(crate) fn path(&self) -> Option<PathBuf> {
        self.path.lock().unwrap().clone()
    }

    fn connection(&self) -> Option<HistoryDb> {
        if let Some(db) = self.idle.lock().unwrap().pop() {
            return Some(db);
        }
        if self.broken.load(Ordering::Relaxed) {
            return None;
        }
        match open_history(&self.source.dir) {
            Ok(db) => {
                self.path.lock().unwrap().get_or_insert_with(|| db.path.clone());
                Some(db)
            }
            Err(_) => {
                self.broken.store(true, Ordering::Relaxed);
                None
            }
        }
    }

    /// The first `keep` matches of `view`'s thread and their count; `None` when cancelled.
    pub(crate) fn scan(&self, view: &HistoryView, re: &Regex, opts: &RegexOptions, keep: usize, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<ThreadScan> {
        let Some(db) = self.connection() else { return Some(ThreadScan::Unread) };
        let out = match scan_view(&db, view, re, opts, keep, self.source.page.max(1), cancelled) {
            Ok(Outcome::Found(found)) => Some(ThreadScan::Found(found)),
            Ok(Outcome::Gone) => Some(ThreadScan::Gone),
            Ok(Outcome::Cancelled) => None,
            // a read of this thread failed (a lock held past the timeout): the others go on
            Err(_) => Some(ThreadScan::Unread),
        };
        self.idle.lock().unwrap().push(db);
        out
    }
}

/// A match found in a page, with its place in reading order.
struct Hit {
    /// (part of the view, item ordinal, text part); the turn's place is known once the part is
    /// read (`HistoryDb::place_missing`).
    part: usize,
    ordinal: i64,
    text_part: u32,
    turn_id: String,
    found: Match,
}

fn scan_view(db: &HistoryDb, view: &HistoryView, re: &Regex, opts: &RegexOptions, keep: usize, page: usize, cancelled: &(dyn Fn() -> bool + Sync)) -> Result<Outcome> {
    let Some(bounds) = db.view_parts(view, true)? else { return Ok(Outcome::Gone) };
    let types = types_for(opts);
    if types.is_some_and(|t| t.is_empty()) {
        return Ok(Outcome::Found(ThreadMatches::default()));
    }
    let mut count = 0;
    let mut hits: Vec<Hit> = Vec::new();
    let mut parts: Vec<PartRead> = Vec::new();
    for bound in &bounds.parts {
        let mut after = None;
        loop {
            if cancelled() {
                return Ok(Outcome::Cancelled);
            }
            let filter = ItemFilter { after, below: bound.below, types, ..Default::default() };
            let items = db.items(&bound.thread, filter, Some(page))?;
            let Some(last) = items.last() else { break };
            after = Some(last.ordinal);
            let full = items.len() == page;
            for item in items {
                for (text_part, found) in matches_of(&item, re, opts) {
                    count += 1;
                    hits.push(Hit { part: bound.place, ordinal: item.ordinal, text_part, turn_id: item.turn_id.clone(), found });
                }
            }
            if !full {
                break;
            }
        }
        // the turns of the part's matched items, for their order (a placed turn only needs the
        // turn id of an item of it)
        let mut part = PartRead { thread: bound.thread.clone(), turns: db.turns(&bound.thread, bound.below)?, items: Vec::new() };
        part.items = hits.iter().filter(|h| h.part == bound.place).map(|h| HistoryItem { turn_id: h.turn_id.clone(), ..Default::default() }).collect();
        db.place_missing(&mut part, bound.below)?;
        part.items.clear();
        parts.push(part);
    }
    let rank: HashMap<(usize, &str), usize> =
        bounds.parts.iter().zip(&parts).flat_map(|(b, p)| p.turns.iter().enumerate().map(move |(r, t)| ((b.place, t.turn_id.as_str()), r))).collect();
    let mut ordered: Vec<(usize, usize, i64, u32, Match)> = hits
        .into_iter()
        .map(|h| {
            let turn = rank.get(&(h.part, h.turn_id.as_str())).copied().unwrap_or(usize::MAX);
            (h.part, turn, h.ordinal, h.text_part, h.found)
        })
        .collect();
    ordered.sort_by_key(|(part, turn, ordinal, text_part, _)| (*part, *turn, *ordinal, *text_part));
    let matches = ordered.into_iter().take(keep).map(|(.., m)| m).collect();
    Ok(Outcome::Found(ThreadMatches { count, matches }))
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

/// The matches in one item, each with its text part: one per text that matches.
fn matches_of(item: &HistoryItem, re: &Regex, opts: &RegexOptions) -> Vec<(u32, Match)> {
    let parsed = Item::parse(item);
    let texts = parsed.search_texts();
    let mut out = Vec::new();
    for text in &texts {
        if !opts.roles.contains(text.role) || !labelled(&text.label, &opts.labels) {
            continue;
        }
        let Some(m) = re.find(text.text) else { continue };
        let snippet = match &text.field {
            Some(_) => Snippet::ToolUse(tool_lines(&texts, text.part, re, opts.context)),
            None => Snippet::Text(make_snippet(text.text, m.range(), opts.context)),
        };
        let at = ItemAddress { turn_id: item.turn_id.clone(), item_id: item.item_id.clone(), part: text.part };
        out.push((text.part, Match { role: text.role, timestamp_ms: item.created_ms, detail: text.label.clone(), snippet, at: Some(at) }));
    }
    out
}

/// The labels filter as `search_line` applies it: a label containing one of them, ignoring case.
fn labelled(label: &str, labels: &[String]) -> bool {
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
    use crate::search::regex::{MatchRole, RoleSet};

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
}

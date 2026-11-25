//! The session-level scan over Codex history. Both this scan and the FTS path use the same
//! prompt positions, term masks and ranking. Tool text is shared with selective export.

use std::collections::HashMap;

use anyhow::Result;

use super::codex::{PAGE, TEXT_TYPES, pages};
use super::query::{Query, indexes};
use super::sessions::{Hit, ItemRef, Kind, KindSet, SNIPPET_AFTER, SNIPPET_BEFORE, SessionHits, pick, tally};
use crate::codex::{CodexDir, conversation, history::{HistoryDb, HistoryItem, HistoryTurn, ItemFilter, PartBound}, items::{Item, reading_key}, snapshot};
use crate::index::{Db, codex_history::{current_rows, indexed_rows}};
use crate::model::{HistoryView, Provider, SessionSummary};

pub(super) fn scan(index: &Db, dir: &CodexDir, sessions: &[SessionSummary], query: &Query, kinds: &KindSet, snippets: usize) -> (Vec<SessionHits>, usize, usize) {
    let mut results = Vec::new();
    let mut opened = None;
    let (mut read, mut skipped) = (0, 0);
    for s in sessions.iter().filter(|s| s.id.provider() == Provider::Codex) {
        let Some(view) = s.history_view() else {
            skipped += 1;
            continue;
        };
        let mut found = Found::new(query, kinds);
        let result = if view.snapshot.is_some() {
            found.snapshot(&view)
        } else if let Some(db) = opened.get_or_insert_with(|| conversation::open_history(dir).ok()).as_ref() {
            found.live(db, index, s, &view)
        } else {
            Ok(false)
        };
        if matches!(result, Ok(true)) {
            read += 1;
            results.extend(found.finish(s, snippets));
        } else {
            skipped += 1;
        }
    }
    (results, read, skipped)
}

struct Found<'a> {
    query: &'a Query,
    kinds: &'a KindSet,
    prompts: Vec<u64>,
    items: Vec<ItemRef>,
    hits: Vec<Hit>,
}

impl<'a> Found<'a> {
    fn new(query: &'a Query, kinds: &'a KindSet) -> Self {
        Self { query, kinds, prompts: Vec::new(), items: Vec::new(), hits: Vec::new() }
    }

    fn text(&mut self, kind: Kind, tool: Option<&str>, ts: Option<i64>, offset: u64, text: &str) {
        if kind == Kind::Prompt {
            self.prompts.push(offset);
        }
        if !self.kinds.contains(kind) || text.is_empty() {
            return;
        }
        let mask = self.query.mask(text);
        if mask == 0 {
            return;
        }
        self.items.push(ItemRef { kind, offset, sub: 0, mask });
        self.hits.push(Hit {
            kind, tool: tool.map(str::to_string), turn: None, ts, offset, terms: indexes(mask),
            text: self.query.matcher().snippet(text, SNIPPET_BEFORE, SNIPPET_AFTER),
        });
    }

    fn item(&mut self, item: &HistoryItem, offset: u64) {
        let ts = item.created_ms;
        match Item::parse(item) {
            Item::Tool(tool) if self.kinds.tool_matches(&tool.name) => {
                if self.kinds.contains(Kind::ToolInput) {
                    self.text(Kind::ToolInput, Some(&tool.name), ts, offset, &tool.input_text());
                }
                if let Some(output) = &tool.output {
                    self.text(Kind::ToolOutput, Some(&tool.name), ts, offset, output);
                }
            }
            Item::Unreadable { item_type, raw } if self.kinds.contains(Kind::ToolInput) && self.kinds.tool_matches(&item_type) => {
                self.text(Kind::ToolInput, Some(&item_type), ts, offset, &format!("item_json: {raw}"));
            }
            parsed => {
                for (_, kind, text) in parsed.texts() {
                    if let Some(kind) = kind {
                        self.text(Kind::from_text_kind(kind), None, ts, offset, text);
                    }
                }
            }
        }
    }

    fn snapshot(&mut self, view: &HistoryView) -> Result<bool> {
        let read = snapshot::read(view)?;
        let first = view.prefix.len().saturating_add(1).saturating_sub(read.parts.len());
        for (part, read) in read.parts.iter().enumerate() {
            for (rank, (_, items)) in conversation::turns_of(&read.turns, &read.items).into_iter().enumerate() {
                for item in items {
                    self.item(item, reading_key(first + part, rank, item.ordinal));
                }
            }
        }
        Ok(true)
    }

    fn live(&mut self, db: &HistoryDb, index: &Db, session: &SessionSummary, view: &HistoryView) -> Result<bool> {
        let Some(bounds) = db.view_parts(view, true)? else { return Ok(false) };
        let types = self.kinds.index_only().then_some(TEXT_TYPES);
        let own = bounds.parts.last().expect("a view includes the thread's own part");
        if types.is_some() && self.index_and_tail(db, index, session, view, own)? {
            return Ok(true);
        }
        for part in &bounds.parts {
            let ranks = turn_ranks(db.turns(&part.thread, part.below)?);
            let filter = ItemFilter { below: part.below, types, ..Default::default() };
            pages(db, &part.thread, filter, PAGE, &|| false, |item| {
                self.item(item, key(part, &ranks, item));
                Ok(true)
            })?;
        }
        Ok(true)
    }

    fn index_and_tail(&mut self, db: &HistoryDb, index: &Db, session: &SessionSummary, view: &HistoryView, own: &PartBound) -> Result<bool> {
        let Ok(Some(indexed)) = indexed_rows(index, &session.id, view) else { return Ok(false) };
        let Some(current) = current_rows(db, view, indexed)? else { return Ok(false) };
        let Some(next) = own.below.filter(|next| *next >= current.since) else { return Ok(false) };
        if next > current.since {
            let ranks = turn_ranks(db.turns(&own.thread, own.below)?);
            let filter = ItemFilter { after: current.since.checked_sub(1), below: Some(next), types: Some(TEXT_TYPES), ..Default::default() };
            let mut tail = Self::new(self.query, self.kinds);
            let done = pages(db, &own.thread, filter, PAGE, &|| false, |item| {
                if current.turns.contains(&item.turn_id) {
                    return Ok(false);
                }
                tail.item(item, key(own, &ranks, item));
                Ok(true)
            })?;
            if !done {
                return Ok(false);
            }
            *self = tail;
        }
        for row in current.rows {
            self.text(Kind::from_text_kind(row.kind), None, (row.ts != 0).then_some(row.ts), row.byte_offset, &row.text);
        }
        Ok(true)
    }

    fn finish(mut self, session: &SessionSummary, snippets: usize) -> Option<SessionHits> {
        let (counts, term_hits) = tally(&self.items, self.query, self.kinds)?;
        self.prompts.sort_unstable();
        let snippets = pick(&self.items, snippets).into_iter().map(|i| {
            let mut item = self.hits[i].clone();
            let turn = self.prompts.partition_point(|&p| p <= item.offset) as u32;
            item.turn = (turn > 0).then_some(turn);
            item
        }).collect();
        Some(SessionHits { session_id: session.id.clone(), updated_at: session.updated_at, counts, term_hits, turns: self.prompts.len() as u32, snippets })
    }
}

fn turn_ranks(turns: Vec<HistoryTurn>) -> HashMap<String, usize> {
    turns.into_iter().enumerate().map(|(rank, turn)| (turn.turn_id, rank)).collect()
}

fn key(part: &PartBound, ranks: &HashMap<String, usize>, item: &HistoryItem) -> u64 {
    reading_key(part.place, ranks.get(&item.turn_id).copied().unwrap_or(ranks.len()), item.ordinal)
}

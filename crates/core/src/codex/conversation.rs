//! A Codex thread's conversation, read from Codex's thread history database (`history`): the
//! cards the detail panel shows (`Conversation`) and the compact export (`TranscriptExport`),
//! both built from one assembly of the items, so they show the same turns and texts.
//!
//! Cards follow ASM's turn rules (`conversation-search.md`): every user input opens a numbered
//! turn, a Codex turn without one is an automatic card, a compaction is a marker after which the
//! turn goes on in an automatic card. Within a card, an agent message that is a final answer
//! with nothing after it is the reply; earlier messages are progress steps. A Codex turn's
//! status is on its last card: failed, interrupted and still running are kept as such, and keep
//! their last answer a step.

use std::collections::{BTreeMap, HashMap};

use super::CodexDir;
use super::history::{HistoryDb, HistoryItem, HistoryTurn, ItemFilter, ThreadRead, TurnStatus};
use super::items::{Item, Tool};
use crate::claude::conversation::{ENTRY_CHARS, INPUT_FIELD_CHARS, RESULT_CHARS};
use crate::index::is_busy;
use crate::model::{
    Attachment, CodexReading, Compaction, ConvItem, Conversation, HistoryView, HitPlace, ItemAnchor, Marked, Part, Reply, Step, StepKind, ToolCall,
    ToolResult, TranscriptExport, Turn, TurnEnd, Unreadable,
};
use crate::search::Highlighted;
use crate::search::Matcher;
use crate::search::regex::{MatchRole, ToolLine};
use crate::transcript::{TranscriptOptions, reading::Reader};

/// Read the conversation of `view`, its hits of `matcher` marked.
pub fn read_conversation(dir: &CodexDir, view: &HistoryView, matcher: Option<&Matcher>) -> Result<Conversation, Unreadable> {
    Ok(conversation_of(&read_history(dir, view, true)?, matcher))
}

/// Read the same cards, restricting marks to text accepted by the caller's search options.
/// The predicate sees the whole decoded text before the display window is picked.
pub fn read_conversation_scoped(
    dir: &CodexDir, view: &HistoryView, matcher: &Matcher, accepts: &dyn Fn(MatchRole, &str, &str) -> bool,
) -> Result<Conversation, Unreadable> {
    Ok(build_conversation(&read_history(dir, view, true)?, Marks { matcher: Some(matcher), accepts: Some(accepts) }))
}

/// The compact export of `view` (`transcript::read_transcript`'s format).
pub fn read_transcript(dir: &CodexDir, view: &HistoryView) -> Result<TranscriptExport, Unreadable> {
    Ok(transcript_of(&view.thread, &read_history(dir, view, true)?))
}

/// Tools recorded in this thread's own history, excluding the inherited prefix of a fork.
pub fn tool_counts(dir: &CodexDir, view: &HistoryView) -> Result<BTreeMap<String, u32>, Unreadable> {
    let read = read_history(dir, view, false)?;
    let mut counts = BTreeMap::new();
    for item in &read.own().items {
        if let Item::Tool(tool) = Item::parse(item) {
            *counts.entry(tool.name).or_default() += 1;
        }
    }
    Ok(counts)
}

/// The same numbered conversation as the details and search, with the CLI's reading options.
pub fn read_transcript_with(dir: &CodexDir, view: &HistoryView, opts: &TranscriptOptions) -> anyhow::Result<TranscriptExport> {
    if opts.is_full() {
        return Ok(read_transcript(dir, view)?);
    }
    let assembled = assemble(&read_history(dir, view, true)?);
    let mut reader = Reader::new(opts);
    for entry in assembled.entries {
        let card = match entry {
            Entry::Card(card) => card,
            Entry::Compact(ts) => {
                reader.observe_time(ts);
                continue;
            }
        };
        reader.observe_time(card.last_ts);
        if card.number.is_some() {
            let media = card.attachments.iter().filter_map(|kind| match kind.as_str() {
                "image" => Some("[Image omitted]"),
                "document" => Some("[Document omitted]"),
                _ => None,
            }).collect();
            reader.start(card.ts, card.prompt, media);
        } else if !card.steps.is_empty() || card.reply.is_some() {
            reader.start_automatic(card.ts);
        }
        for step in card.steps {
            match step.kind {
                CardStepKind::Text(text) => reader.codex_text(text, false),
                CardStepKind::Thinking(text) => reader.codex_text(text, true),
                CardStepKind::Tool(tool) => reader.codex_tool(tool),
            }
        }
        if !matches!(card.end, TurnEnd::NoReply) || card.reply.is_some() {
            reader.codex_reply(card.reply.map(|(_, text)| text));
        }
    }
    reader.export(&view.thread, assembled.skipped)
}

/// A range of numbered turns from the same sequence as the full export.
pub fn read_transcript_turns(dir: &CodexDir, view: &HistoryView, range: crate::transcript::TurnRange) -> anyhow::Result<TranscriptExport> {
    let read = read_history(dir, view, true)?;
    let assembled = assemble(&read);
    let total = assembled.entries.iter().filter_map(|entry| match entry {
        Entry::Card(card) => card.number,
        Entry::Compact(_) => None,
    }).last().unwrap_or(0);
    let past = if range.first > total { Some(range.first) } else { range.last.filter(|last| *last > total) };
    if let Some(turn) = past {
        anyhow::bail!("turn {turn} is beyond the last turn ({total})");
    }
    Ok(render_transcript(&view.thread, assembled, Some(range)))
}

/// The thread's history (and its ancestor prefix when requested), or why it cannot be read.
fn read_history(dir: &CodexDir, view: &HistoryView, ancestors: bool) -> Result<ThreadRead, Unreadable> {
    if view.snapshot.is_some() {
        return super::snapshot::read(view).map_err(super::snapshot::unreadable);
    }
    let db = open_history(dir)?;
    db.read_view(view, ItemFilter::default(), ancestors).map_err(unavailable)?.ok_or(Unreadable::Gone)
}

/// The Codex home's thread history database, of a layout this version reads; or why not (also
/// for a search of the items, `search::codex`).
pub(crate) fn open_history(dir: &CodexDir) -> Result<HistoryDb, Unreadable> {
    let db = HistoryDb::open(dir).map_err(unavailable)?.ok_or(Unreadable::NoDatabase)?;
    if let Some(missing) = db.missing_layout().map_err(unavailable)? {
        return Err(Unreadable::Unrecognized(missing));
    }
    Ok(db)
}

/// Why a read of the history database failed.
pub(crate) fn unavailable(e: anyhow::Error) -> Unreadable {
    match is_busy(&e) {
        true => Unreadable::Unavailable("Codex holds it locked".into()),
        false => Unreadable::Unavailable(format!("{e:#}")),
    }
}

/// The cards of a read, its hits of `matcher` marked.
pub fn conversation_of(read: &ThreadRead, matcher: Option<&Matcher>) -> Conversation {
    build_conversation(read, Marks { matcher, accepts: None })
}

#[derive(Clone, Copy)]
struct Marks<'a> {
    matcher: Option<&'a Matcher>,
    accepts: Option<&'a dyn Fn(MatchRole, &str, &str) -> bool>,
}

impl Marks<'_> {
    fn text(self, text: &str, cap: usize, role: MatchRole, label: &str) -> Marked {
        let matcher = self.matcher.filter(|_| self.accepts.is_none_or(|accepts| accepts(role, label, text)));
        Marked::new(text, cap, matcher)
    }
}

fn build_conversation(read: &ThreadRead, marks: Marks<'_>) -> Conversation {
    let assembled = assemble(read);
    let items = assembled.entries.iter().map(|e| card_item(e, marks)).collect();
    let anchors = assembled
        .anchors
        .into_iter()
        .map(|a| ItemAnchor { turn_id: a.turn_id, item_id: a.item_id, place: a.place.map(|(item, part)| HitPlace { item, part }) })
        .collect();
    Conversation {
        history_only: false,
        items,
        bytes: assembled.bytes,
        skipped_lines: assembled.skipped,
        codex: Some(CodexReading { anchors, own_from: assembled.own_from, turn_cards: assembled.turn_cards, gap: read.gap.clone() }),
        agy: None,
    }
}

/// The compact export of a read: each numbered turn's input, the tools of each card, its final
/// answer or a note that none was recorded.
pub fn transcript_of(thread: &str, read: &ThreadRead) -> TranscriptExport {
    render_transcript(thread, assemble(read), None)
}

fn render_transcript(thread: &str, assembled: Assembled, range: Option<crate::transcript::TurnRange>) -> TranscriptExport {
    let mut text = format!("<transcript session_id=\"{}\">\n\n", crate::transcript::xml_attribute(thread));
    for entry in &assembled.entries {
        let Entry::Card(card) = entry else { continue };
        if range.is_some_and(|range| !card.number.is_some_and(|n| range.contains(n))) {
            continue;
        }
        if card.number.is_some() {
            crate::transcript::write_body(&mut text, "user", &card.prompt);
        } else if card.steps.is_empty() && card.reply.is_none() {
            continue;
        }
        let mut tools: BTreeMap<&str, usize> = BTreeMap::new();
        for step in &card.steps {
            if let CardStepKind::Tool(tool) = &step.kind {
                *tools.entry(tool.name.as_str()).or_default() += 1;
            }
        }
        let reply = card.reply.as_ref().map_or("", |(_, r)| r.as_str());
        crate::transcript::write_turn_end(&mut text, tools.into_iter(), reply);
    }
    text.push_str("</transcript>\n");
    TranscriptExport { text, skipped_lines: assembled.skipped, tool_hits_hidden: 0 }
}

/// The cards of a read with their full texts, before anything is cut for showing.
struct Assembled {
    entries: Vec<Entry>,
    anchors: Vec<Anchor>,
    /// `entries[..own_from]` are of the ancestors' parts.
    own_from: usize,
    turn_cards: BTreeMap<String, Vec<(i64, usize)>>,
    skipped: usize,
    bytes: u64,
}

struct Anchor {
    turn_id: String,
    item_id: String,
    place: Option<(usize, Part)>,
}

enum Entry {
    Card(Card),
    Compact(Option<i64>),
}

struct Card {
    ordinal: i64,
    number: Option<u32>,
    origin: Option<&'static str>,
    ts: Option<i64>,
    prompt: String,
    attachments: Vec<String>,
    steps: Vec<CardStep>,
    reply: Option<(Option<i64>, String)>,
    end: TurnEnd,
    duration_ms: Option<i64>,
    last_ts: Option<i64>,
    /// The step that is the reply if nothing follows it, and its anchor.
    candidate: Option<(usize, usize)>,
}

struct CardStep {
    ts: Option<i64>,
    kind: CardStepKind,
}

enum CardStepKind {
    Text(String),
    Thinking(String),
    Tool(Tool),
}

/// Builds the cards of one read.
struct Builder {
    out: Assembled,
    /// The open card (an index into `entries`).
    current: Option<usize>,
    number: u32,
}

fn assemble(read: &ThreadRead) -> Assembled {
    let mut b = Builder {
        out: Assembled { entries: Vec::new(), anchors: Vec::new(), own_from: 0, turn_cards: BTreeMap::new(), skipped: 0, bytes: 0 },
        current: None,
        number: 0,
    };
    let own = read.parts.len().saturating_sub(1);
    for (i, part) in read.parts.iter().enumerate() {
        if i == own {
            b.out.own_from = b.out.entries.len();
        }
        for (turn, items) in turns_of(&part.turns, &part.items) {
            let start = b.out.entries.len();
            b.turn(&turn, &items);
            if i == own {
                let cards: Vec<_> = b.out.entries[start..].iter().enumerate().filter_map(|(offset, entry)| {
                    match entry {
                        Entry::Card(card) => Some((card.ordinal, start + offset)),
                        Entry::Compact(_) => None,
                    }
                }).collect();
                if !cards.is_empty() {
                    b.out.turn_cards.insert(turn.turn_id, cards);
                }
            }
        }
    }
    b.out
}

/// A part's turns in reading order (`HistoryTurn::order`), each with its items. A read of the
/// database brings a turn for every item (`HistoryDb::read_view` places the ones the table
/// lacks); items given without theirs still get one, at the first of them.
pub(crate) fn turns_of<'a>(turns: &[HistoryTurn], items: &'a [HistoryItem]) -> Vec<(HistoryTurn, Vec<&'a HistoryItem>)> {
    let mut by_turn: HashMap<&str, Vec<&HistoryItem>> = HashMap::new();
    for item in items {
        by_turn.entry(item.turn_id.as_str()).or_default().push(item);
    }
    let mut out: Vec<(HistoryTurn, Vec<&HistoryItem>)> = turns.iter().map(|t| (t.clone(), by_turn.remove(t.turn_id.as_str()).unwrap_or_default())).collect();
    for (turn_id, items) in by_turn {
        let first = &items[0];
        let turn = HistoryTurn {
            thread_id: first.thread_id.clone(),
            turn_id: turn_id.to_string(),
            ordinal: first.ordinal,
            status: TurnStatus::Other(String::new()),
            error: None,
            started_ms: first.created_ms,
            completed_ms: None,
            duration_ms: None,
            placed: true,
        };
        out.push((turn, items));
    }
    // stable: a part's turns came in this order
    out.sort_by(|(a, _), (b, _)| a.order().cmp(&b.order()));
    out
}

impl Builder {
    fn turn(&mut self, turn: &HistoryTurn, items: &[&HistoryItem]) {
        self.close(None);
        let mut opened = false;
        let mut compacted = None;
        for item in items {
            self.out.bytes += item.json.len() as u64;
            let ts = item.created_ms;
            let parsed = Item::parse(item);
            let place = match parsed {
                Item::User { text, attachments } => {
                    self.close(None);
                    self.number += 1;
                    self.open(Some(self.number), None, ts, text, attachments, item.ordinal);
                    opened = true;
                    Some((self.current.unwrap(), Part::Prompt))
                }
                Item::Compaction => {
                    self.close(None);
                    self.out.entries.push(Entry::Compact(ts));
                    compacted = Some(item.ordinal);
                    Some((self.out.entries.len() - 1, Part::Summary))
                }
                Item::Reasoning { summary } if summary.is_empty() => None,
                Item::Agent { text, .. } if text.is_empty() => None,
                other => {
                    if self.current.is_none() {
                        let origin = if compacted.is_some() { "continued" } else { "automatic" };
                        self.open(None, Some(origin), ts, String::new(), Vec::new(), compacted.unwrap_or(item.ordinal));
                        opened = true;
                    }
                    Some(self.step(other, ts))
                }
            };
            self.out.anchors.push(Anchor { turn_id: item.turn_id.clone(), item_id: item.item_id.clone(), place });
        }
        // a turn that showed nothing, or a status with no card after a compaction to carry it; a
        // turn that only compacted is its marker
        let shown = opened || compacted.is_some();
        if !shown || (self.current.is_none() && !matches!(turn.status, TurnStatus::Completed | TurnStatus::Other(_))) {
            let origin = if compacted.is_some() { "continued" } else { "automatic" };
            self.open(None, Some(origin), turn.started_ms, String::new(), Vec::new(), compacted.unwrap_or(turn.ordinal));
        }
        if let Some(card) = self.card() {
            card.duration_ms = turn.duration_ms;
        }
        self.close(Some(turn));
    }

    fn open(&mut self, number: Option<u32>, origin: Option<&'static str>, ts: Option<i64>, prompt: String, attachments: Vec<String>, ordinal: i64) {
        self.out.entries.push(Entry::Card(Card {
            number,
            origin,
            ordinal,
            ts,
            prompt,
            attachments,
            steps: Vec::new(),
            reply: None,
            end: TurnEnd::NoReply,
            duration_ms: None,
            last_ts: ts,
            candidate: None,
        }));
        self.current = Some(self.out.entries.len() - 1);
    }

    fn card(&mut self) -> Option<&mut Card> {
        match self.current.map(|i| &mut self.out.entries[i]) {
            Some(Entry::Card(card)) => Some(card),
            _ => None,
        }
    }

    /// Add an item to the open card; where it is shown.
    fn step(&mut self, item: Item, ts: Option<i64>) -> (usize, Part) {
        let at = self.current.unwrap();
        let anchor = self.out.anchors.len();
        let (kind, is_candidate) = match item {
            Item::Agent { text, final_answer } => (CardStepKind::Text(text), final_answer),
            Item::Reasoning { summary } => (CardStepKind::Thinking(summary), false),
            Item::Tool(tool) => (CardStepKind::Tool(tool), false),
            Item::Unreadable { item_type, raw } => {
                self.out.skipped += 1;
                let tool = Tool { name: item_type, fields: vec![(crate::search::regex::ToolLineKind::Field("item_json".into()), raw)], ..Default::default() };
                (CardStepKind::Tool(tool), false)
            }
            Item::User { .. } | Item::Compaction => unreachable!("they open cards"),
        };
        let card = self.card().unwrap();
        let index = card.steps.len();
        card.steps.push(CardStep { ts, kind });
        card.candidate = is_candidate.then_some((index, anchor));
        if ts.is_some() {
            card.last_ts = ts.max(card.last_ts);
        }
        (at, Part::Step(index))
    }

    /// Close the open card. `turn`: it is the last of that Codex turn, which ends it.
    fn close(&mut self, turn: Option<&HistoryTurn>) {
        let Some(at) = self.current.take() else { return };
        let Entry::Card(card) = &mut self.out.entries[at] else { unreachable!() };
        let status = turn.map(|t| &t.status);
        let keeps_reply = matches!(status, None | Some(TurnStatus::Completed | TurnStatus::Other(_)));
        if let Some((step, anchor)) = card.candidate.take().filter(|_| keeps_reply) {
            // a candidate is the card's last step: whatever came after it cleared it
            let step = card.steps.remove(step);
            let CardStepKind::Text(text) = step.kind else { unreachable!("a candidate is an agent message") };
            card.reply = Some((step.ts, text));
            self.out.anchors[anchor].place = Some((at, Part::Reply));
        }
        let ts = turn.and_then(|t| t.completed_ms).or(card.last_ts);
        card.end = match status {
            Some(TurnStatus::Failed) => TurnEnd::ApiError { ts, text: turn.and_then(|t| t.error.clone()).unwrap_or_else(|| "the turn failed".into()) },
            Some(TurnStatus::Interrupted) => TurnEnd::Interrupted { ts },
            Some(TurnStatus::InProgress) => TurnEnd::InProgress,
            _ if card.reply.is_some() => TurnEnd::Completed,
            _ => TurnEnd::NoReply,
        };
    }
}

fn card_item(entry: &Entry, marks: Marks<'_>) -> ConvItem {
    let card = match entry {
        Entry::Compact(ts) => return ConvItem::Compact(Compaction { ts: *ts, summary: None }),
        Entry::Card(card) => card,
    };
    let steps = card
        .steps
        .iter()
        .map(|s| Step {
            ts: s.ts,
            kind: match &s.kind {
                CardStepKind::Text(t) => StepKind::Text(marks.text(t, ENTRY_CHARS, MatchRole::Assistant, "")),
                CardStepKind::Thinking(t) => StepKind::Thinking(marks.text(t, ENTRY_CHARS, MatchRole::Assistant, "thinking")),
                CardStepKind::Tool(tool) => StepKind::Tool(tool_call(tool, marks)),
            },
        })
        .collect();
    let end = match &card.end {
        TurnEnd::Completed => TurnEnd::Completed,
        TurnEnd::NoReply => TurnEnd::NoReply,
        TurnEnd::InProgress => TurnEnd::InProgress,
        TurnEnd::Interrupted { ts } => TurnEnd::Interrupted { ts: *ts },
        TurnEnd::ApiError { ts, text } => TurnEnd::ApiError { ts: *ts, text: Marked::new(text, ENTRY_CHARS, marks.matcher).text },
    };
    ConvItem::Turn(Turn {
        number: card.number,
        origin: card.origin.map(str::to_string),
        ts: card.ts,
        prompt: marks.text(&card.prompt, ENTRY_CHARS, MatchRole::User, ""),
        attachments: card.attachments.iter().map(|kind| Attachment { kind: kind.clone(), bytes: 0 }).collect(),
        steps,
        reply: card.reply.as_ref().map(|(ts, text)| Reply { ts: *ts, text: marks.text(text, ENTRY_CHARS, MatchRole::Assistant, "") }),
        end,
        duration_ms: card.duration_ms,
        last_ts: card.last_ts,
        cache_breaks: Vec::new(),
    })
}

fn tool_call(tool: &Tool, marks: Marks<'_>) -> ToolCall {
    let label = format!("tool_use:{}", tool.name);
    let input = tool
        .fields
        .iter()
        .map(|(kind, value)| {
            let m = marks.text(value, INPUT_FIELD_CHARS, MatchRole::Tool, &label);
            ToolLine { kind: kind.clone(), text: Highlighted { text: m.text, ranges: m.hits } }
        })
        .collect();
    let result = tool.output.as_ref().map(|output| {
        let shown = marks.text(output, RESULT_CHARS, MatchRole::Tool, "tool_result");
        ToolResult { bytes: output.len(), lines: shown.lines, output: shown, is_error: tool.failed }
    });
    ToolCall { name: tool.name.clone(), arg: tool.arg.clone(), input, result, record: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::history::PartRead;

    fn turn(id: &str, ordinal: i64, status: TurnStatus) -> HistoryTurn {
        HistoryTurn {
            thread_id: "t".into(),
            turn_id: id.into(),
            ordinal,
            status,
            error: None,
            started_ms: None,
            completed_ms: None,
            duration_ms: None,
            placed: false,
        }
    }

    fn item(turn: &str, id: &str, ordinal: i64, kind: &str, json: &str) -> HistoryItem {
        HistoryItem { thread_id: "t".into(), turn_id: turn.into(), item_id: id.into(), ordinal, item_type: kind.into(), json: json.into(), ..Default::default() }
    }

    fn labels(conv: &Conversation) -> Vec<String> {
        conv.items
            .iter()
            .map(|i| match i {
                ConvItem::Compact(_) => "compaction".to_string(),
                ConvItem::Turn(t) => match t.number {
                    Some(n) => format!("#{n}"),
                    None => format!("AUTO {} {:?}", t.origin.as_deref().unwrap_or(""), t.end),
                },
            })
            .collect()
    }

    /// A Codex turn that only compacted the context shows the marker; only a turn that ended
    /// otherwise needs a card after it to say so. A turn with nothing at all is an empty card.
    #[test]
    fn a_turn_that_only_compacted_is_a_marker_without_an_empty_card() {
        let read = ThreadRead {
            parts: vec![PartRead {
                thread: "t".into(),
                turns: vec![turn("a", 1, TurnStatus::Completed), turn("b", 3, TurnStatus::Completed), turn("c", 5, TurnStatus::Interrupted), turn("d", 7, TurnStatus::Completed)],
                items: vec![
                    item("a", "u", 2, "userMessage", r#"{"content":[{"type":"text","text":"hi"}]}"#),
                    item("b", "k1", 4, "contextCompaction", "{}"),
                    item("c", "k2", 6, "contextCompaction", "{}"),
                ],
            }],
            ..Default::default()
        };
        let conv = conversation_of(&read, None);
        assert_eq!(labels(&conv), ["#1", "compaction", "compaction", "AUTO continued Interrupted { ts: None }", "AUTO automatic NoReply"]);
    }
}

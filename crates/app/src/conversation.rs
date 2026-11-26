//! Turn cards for the Conversation tab: a core `Conversation` (read straight from the transcript)
//! turned into pre-formatted cards, and the row table the detail list renders. A row is one
//! section of a card (`Row`), so an open turn with 200 steps is 200 small list items and a hit
//! can be scrolled to the very step that holds it.
//!
//! Every string a card shows is made here, once, on the reader thread (`store.rs`); rendering
//! only picks them up, like `render_td` does for the table.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use agent_session_core::claude::conversation::{ENTRY_CHARS, INPUT_FIELD_CHARS};
use agent_session_core::claude::paths::home_dir;
use agent_session_core::agy::cache::{AgyCache, CacheCall as AgyCacheCall, DropCause};
use agent_session_core::codex::cache::CacheCall;
use agent_session_core::codex::side::Prompt;
use agent_session_core::format::{fmt_tokens, fmt_usd};
use agent_session_core::model::{CacheBreak, CacheBreakCause, Compaction, ConvItem, Conversation, HistoryGap, HistoryView, HitPlace, ItemAddress, ItemAnchor, Marked, Part, Step, StepKind, ToolCall, ToolResult, Turn, TurnEnd};
use agent_session_core::pricing::display_name;
use agent_session_core::search::Matcher;
use agent_session_core::search::regex::{ToolLine, ToolLineKind};
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use gpui_kit::SharedString;

/// Source lines a folded prompt shows.
pub const PROMPT_LINES: usize = 4;
/// Source lines a folded reply or process text shows.
pub const REPLY_LINES: usize = 6;
/// Source lines a folded tool output shows.
pub const OUTPUT_LINES: usize = 12;
/// Source lines of an API error at the bottom of a card.
const ERROR_LINES: usize = 2;
/// Characters a folded text shows at most, for long stretches without a line break.
pub const FOLD_CHARS: usize = 900;
/// Tool argument paths longer than this lose their middle.
const PATH_CHARS: usize = 60;
/// Characters of a thinking or process text kept in its one-line opening.
const OPENING_CHARS: usize = 120;
/// Tool outputs at least this big show their size next to the line count.
const SIZE_SHOWN_BYTES: usize = 512;

const HISTORY_NOTE: &str = "Claude Code cleaned up this session's transcript. Only its prompts in history.jsonl are left: no replies, tool calls or cost.";
pub const CODEX_HISTORY_NOTE: &str = "Codex deleted this thread. Only its prompts in history.jsonl are left.";
/// In place of the cards of an agy conversation whose log has no record yet (agy has just
/// created it, or is writing its first line).
pub const AGY_EMPTY_LOG: &str = "Antigravity has written no messages to this conversation's transcript log yet";

/// Above the cards of an agy conversation without a log: `why` it has none
/// (`Locator::unreadable_reason`), and why its first prompt is not among them.
pub fn agy_history_note(why: &str) -> String {
    format!("{why}. Only its follow-up prompts in agy's history.jsonl are shown: agy writes a conversation's first prompt there without its id (it is in the Metadata tab).")
}

/// In place of the cards when a log has records but none this version reads.
fn agy_unread_log(skipped: usize) -> String {
    format!("{AGY_EMPTY_LOG}: {} could not be read", count(skipped, "line", "lines"))
}

/// A session's conversation, ready to render.
#[derive(Debug, Default)]
pub struct ConversationView {
    /// `9 turns · 214 tool calls`, or `21 turns · 2 auto · 208 tool calls`.
    pub summary: SharedString,
    /// One per core `ConvItem`, same index, so a `HitPlace::item` is a card index.
    pub cards: Vec<Card>,
    /// Every place with a search hit, in file order.
    pub hits: Vec<HitPlace>,
    /// `Matcher::pattern()` of the search the transcript was read with.
    pub pattern: Option<String>,
    /// Transcript size at read time.
    pub bytes: u64,
    /// The prompts of a history-only session (`history.jsonl`): prompt-only cards, no replies.
    pub history: bool,
    pub notes: Vec<SharedString>,
    /// What the panel says when there are no cards; `None`: the general `No messages` note.
    pub empty_note: Option<SharedString>,
    anchors: Vec<ItemAnchor>,
    /// For Codex and agy, parallel to `hits`: the field index in a tool input or the index just
    /// after the fields for its output (agy: its input's first matching field). Claude continues
    /// to park once per whole tool step.
    tool_parts: Vec<Option<usize>>,
}

impl ConversationView {
    /// Absent from this read, present but hidden, or present and shown.
    pub fn place_of(&self, at: &ItemAddress) -> Option<Option<HitPlace>> {
        self.anchors.iter().find(|anchor| anchor.turn_id == at.turn_id && anchor.item_id == at.item_id).map(|a| a.place.clone())
    }

    pub fn index_of_hit(&self, at: &ItemAddress) -> Option<usize> {
        let place = self.place_of(at)??;
        self.hits.iter().enumerate().position(|(i, hit)| {
            hit == &place && self.tool_part(i).unwrap_or(0) == at.part as usize
        })
    }

    pub fn address_of_hit(&self, index: usize) -> Option<ItemAddress> {
        let place = self.hits.get(index)?;
        let anchor = self.anchors.iter().find(|anchor| anchor.place.as_ref() == Some(place))?;
        Some(ItemAddress { turn_id: anchor.turn_id.clone(), item_id: anchor.item_id.clone(), part: self.tool_part(index).unwrap_or(0) as u32 })
    }

    pub fn tool_part(&self, hit: usize) -> Option<usize> {
        self.tool_parts.get(hit).copied().flatten()
    }

    pub fn add_codex_notes(&mut self, conv: &Conversation, view: &HistoryView) {
        let Some(reading) = &conv.codex else { return };
        let short = |id: &str| id.chars().take(8).collect::<String>();
        if let Some(gap) = &reading.gap {
            self.notes.push(match gap {
                HistoryGap::Missing { thread } => format!("Earlier conversation is missing. Codex's history database has no turns for ancestor {}.", short(thread)).into(),
                HistoryGap::Cycle { thread } => format!("Earlier conversation is incomplete because the fork history contains a cycle at {}.", short(thread)).into(),
            });
        }
        if let Some(parent) = view.prefix.last().filter(|_| reading.own_from > 0) {
            let n = reading.own_from;
            self.notes.push(format!("Forked from {}: the first {} are its conversation up to the fork.", short(&parent.thread), count(n, "card", "cards")).into());
        }
        if conv.items[reading.own_from..].iter().any(|item| matches!(item, ConvItem::Turn(t) if matches!(t.end, TurnEnd::InProgress))) {
            self.notes.push(if view.snapshot.is_some() {
                "This thread was still running when the favorite was saved."
            } else {
                "This thread is still running. Its latest messages may take a moment to appear in Codex's history."
            }.into());
        }
    }

    pub fn add_codex_cache(&mut self, conv: &Conversation, calls: &[CacheCall]) {
        let Some(reading) = &conv.codex else { return };
        if calls.is_empty() {
            self.notes.push("Cache diagnostics unavailable: no indexed calls for this thread.".into());
            return;
        }

        let compared = calls.iter().filter(|entry| entry.comparable).count();
        let dropped = calls.iter().filter(|entry| entry.dropped.is_some()).count();
        self.notes.push(match (compared, dropped) {
            (0, 0) => "Cache diagnostics unavailable: no comparable main-thread calls.".into(),
            (_, 0) => format!("No cache read drops of 10k tokens or more across {compared} comparable call pairs. Cache causes and lifetimes are unknown.").into(),
            // as agy's: what was compared, above the cards with the drops
            _ => format!(
                "{} of 10k tokens or more across {}. Cache causes and lifetimes are unknown.",
                count(dropped, "cache read drop", "cache read drops"),
                count(compared, "comparable call pair", "comparable call pairs"),
            )
            .into(),
        });

        let mut by_card: BTreeMap<usize, Vec<&CacheCall>> = BTreeMap::new();
        let mut unplaced = 0;
        for entry in calls {
            if let Some(item) = reading.card_for_call(&entry.call) {
                by_card.entry(item).or_default().push(entry);
            } else {
                unplaced += 1;
                let turn = entry.call.turn_id.as_deref().unwrap_or("unknown");
                self.notes.extend(codex_cache_notes(entry).map(|note| format!("Turn {turn} · {note}").into()));
            }
        }
        if unplaced > 0 {
            self.notes.push(format!("{} could not be placed on a turn card.", count(unplaced, "indexed call", "indexed calls")).into());
        }
        for (item, calls) in by_card {
            if let Some(Card::Turn(card)) = self.cards.get_mut(item) {
                card.cache_read_stats = Some(codex_cache_stats(&calls));
                card.cache_read_notes = calls.into_iter().flat_map(codex_cache_notes).collect();
            }
        }
    }

    /// An agy conversation's calls as core diagnosed them (`Db::agy_cache`): each card shows the
    /// cache reads of the calls of its responses (`AgyReading::card_for_step`), the drops among
    /// them and a model change before a call; above the cards, what was compared and what agy's
    /// log cannot tell (no writes, TTL or request settings: unlike Claude's, no rebuild and no
    /// cause but a model change). Nothing for a conversation no agy log was read for.
    pub fn add_agy_cache(&mut self, conv: &Conversation, cache: &AgyCache) {
        let Some(reading) = &conv.agy else { return };
        if cache.calls.is_empty() {
            // an empty log's note says it all
            if !self.cards.is_empty() {
                self.notes.push("Cache diagnostics unavailable: no indexed calls for this conversation.".into());
            }
            return;
        }
        let pairs = count(cache.comparable_pairs(), "comparable call pair", "comparable call pairs");
        self.notes.push(match (cache.main, cache.comparable_pairs(), cache.drops()) {
            (false, ..) => "Cache read drops are compared in main conversations only: this is a subagent's.".into(),
            (true, 0, _) => "Cache diagnostics unavailable: no comparable call pairs.".into(),
            (true, _, 0) => format!("No cache read drops of 10k tokens or more across {pairs}. {AGY_CACHE_SCOPE}: cache causes and lifetimes are unknown.").into(),
            (true, _, n) => format!(
                "{} of 10k tokens or more across {pairs}. {AGY_CACHE_SCOPE}: a drop's cause is unknown unless the model changed.",
                count(n, "cache read drop", "cache read drops")
            )
            .into(),
        });
        let mut by_card: BTreeMap<usize, Vec<&AgyCacheCall>> = BTreeMap::new();
        let mut unplaced = 0;
        for (i, entry) in cache.calls.iter().enumerate() {
            match reading.card_for_step(entry.call.step_index).filter(|item| matches!(self.cards.get(*item), Some(Card::Turn(_)))) {
                Some(item) => by_card.entry(item).or_default().push(entry),
                None => {
                    unplaced += 1;
                    let turn = entry.call.turn.map_or_else(|| "—".to_string(), |t| t.to_string());
                    let position = format!("conversation call {}", i + 1);
                    self.notes.extend(agy_cache_notes(entry, &position).into_iter().map(|note| format!("Turn {turn} · {note}").into()));
                }
            }
        }
        if unplaced > 0 {
            self.notes.push(format!("{} could not be placed on a turn card.", count(unplaced, "indexed call", "indexed calls")).into());
        }
        for (item, calls) in by_card {
            if let Some(Card::Turn(card)) = self.cards.get_mut(item) {
                card.cache_read_stats = Some(agy_cache_stats(&calls));
                card.cache_read_notes = calls.iter().enumerate().flat_map(|(i, c)| agy_cache_notes(c, &format!("call {}", i + 1))).collect();
            }
        }
    }
}

/// What agy's log cannot tell of its cache, above an agy conversation's cards.
const AGY_CACHE_SCOPE: &str = "agy logs cache reads only (no writes, TTL or request settings)";

#[derive(Debug)]
pub enum Card {
    Turn(TurnCard),
    Compact(CompactCard),
}

/// The lamp in a card's title line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Ended with a reply.
    Ok,
    /// Interrupted by the user, or an API error.
    Failed,
    /// No reply (still running, or the process went away).
    Off,
}

#[derive(Debug)]
pub struct TurnCard {
    /// `TURN 3` or `AUTO`.
    pub label: SharedString,
    pub auto: bool,
    /// Where an AUTO card came from (`task-notification`, `session start`, …); empty for turns.
    pub origin: SharedString,
    /// `10:24`, or `10-17 21:40` when the day changed since the card before (or it isn't today).
    pub time: SharedString,
    pub status: Status,
    /// `19 steps · 6m 30s`.
    pub meta: SharedString,
    /// `1 error`, red; empty without failed tool calls.
    pub errors: SharedString,
    /// `interrupted` / `API error` (red) or `no reply` (gray); empty when the turn ended normally.
    pub end_note: SharedString,
    pub prompt: Folded,
    /// `image · 1.2 MB`, one per pasted image or document.
    pub attachments: Vec<SharedString>,
    /// One per step, in order.
    pub ticks: Vec<Tick>,
    /// `Read 12 · Bash 11 · text 2 · thinking 3`; empty without steps.
    pub stats: SharedString,
    pub steps: Vec<StepView>,
    pub tail: Tail,
    /// Hit places in this card.
    pub hits: usize,
    /// `2 hits`; empty without hits.
    pub hits_fmt: SharedString,
    /// A prompt kept in `history.jsonl`: the card is its head (title and prompt), with no
    /// status line, ticks or tail.
    pub prompt_only: bool,
    /// `cache rebuilt · 135k written · $1.08 · idle 2h 10m, cache lasts 1h`, one per call of the
    /// turn that lost the prompt cache.
    pub cache_notes: Vec<SharedString>,
    /// Codex's and agy's (no rebuilds known): `Cache hit 95.5% · 149k read / 156k input` of the
    /// card's calls (`add_codex_cache`, `add_agy_cache`).
    pub cache_read_stats: Option<SharedString>,
    /// Their read drops and the observations next to them, one line each:
    /// `Cache read drop · call 2 · 10000 fewer tokens · cause unknown`.
    pub cache_read_notes: Vec<SharedString>,
}

#[derive(Debug)]
pub struct CompactCard {
    /// `context compacted · 22:05`.
    pub label: SharedString,
    /// `summary · 9.8k chars`; empty when the summary is missing.
    pub summary_label: SharedString,
    pub summary: Option<Folded>,
    pub hits: usize,
}

/// A text block that may start folded. Folding counts source lines: a long line that wraps on
/// screen is still one line.
#[derive(Debug, Default)]
pub struct Folded {
    pub text: SharedString,
    /// Byte ranges of search hits in `text`.
    pub hits: Vec<Range<usize>>,
    /// Where the folded text stops (a byte position in `text`); `None` shows it whole, either
    /// because it is short or because a hit lies past the fold. `Some(0)` for a notification
    /// folded to its gist, which is not a prefix of `text`.
    pub fold: Option<usize>,
    /// What the unfold link says: `Show all · 18 lines`, or `+ 40 more lines · 4.1 KB` under a
    /// tool output. Empty when `fold` is `None`. It counts what opening shows, never more: for a
    /// text core cut, the kept part (`Show 400 lines · cut, 20,000 of 24,999 chars`).
    pub more: SharedString,
    /// `text` up to the fold (all of it without one), so rendering does not cut strings; the
    /// hits are all inside it when there is a fold.
    pub short: SharedString,
    /// Byte ranges of the hits in `short` (the hits inside it, for a prefix).
    pub short_hits: Vec<Range<usize>>,
    /// `cut · showing 3,000 of 14,212 chars`, shown at the end of the whole text when core kept
    /// only part of it; empty when nothing was cut.
    pub cut: SharedString,
    /// Code blocks and inline code of `text` (`segments`) for a prompt, process text or reply;
    /// empty for a text shown as it is (tool output, thinking, compaction summary, API error).
    pub segments: Vec<Segment>,
    /// The same for `short`.
    pub short_segments: Vec<Segment>,
}

impl Folded {
    fn new(text: &str, hits: Vec<Range<usize>>, fold: Option<usize>, more: SharedString, cut: SharedString) -> Folded {
        // blank lines at the end would show as empty space under the text or above its link
        let short = fold.map(|at| SharedString::from(trim_end_keeping(&text[..at], &hits).to_string()));
        let text: SharedString = trim_end_keeping(text, &hits).to_string().into();
        Folded { short: short.unwrap_or_else(|| text.clone()), short_hits: hits.clone(), text, hits, fold, more, cut, segments: Vec::new(), short_segments: Vec::new() }
    }

    /// Cut into segments: code blocks get a box, inline code a mono font on gray.
    fn segmented(mut self) -> Folded {
        self.segments = segments(&self.text);
        self.short_segments = if self.short == self.text { self.segments.clone() } else { segments(&self.short) };
        self
    }
}

/// A stretch of a prompt, process text or reply. Ranges are byte ranges of the text, so search
/// hits need no conversion; rendering cuts the text by segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    /// Plain text; `inline_code` holds each `` `…` `` with its backticks, in order.
    Text { range: Range<usize>, inline_code: Vec<Range<usize>> },
    /// What a fenced block holds, without the fence lines; a fence never closed runs to the end.
    Code { range: Range<usize> },
}

/// A fenced code block: the whole of it, fence lines included, and the code between them.
struct Fence {
    block: Range<usize>,
    code: Range<usize>,
}

/// The fenced code blocks of `text`: a line of three or more backticks (indented or not, then
/// an info string without backticks) opens one, a line of at least as many backticks and
/// nothing else closes it.
fn fences(text: &str) -> Vec<Fence> {
    let mut found = Vec::new();
    // (block start, code start, backticks of the opening fence)
    let mut open: Option<(usize, usize, usize)> = None;
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let start = pos;
        pos += line.len();
        let content = line.trim_end_matches(['\n', '\r']);
        let body = content.trim_start();
        let ticks = body.len() - body.trim_start_matches('`').len();
        let rest = &body[ticks..];
        match open {
            None if ticks >= 3 && !rest.contains('`') => open = Some((start, pos, ticks)),
            Some((block_start, code_start, n)) if ticks >= n && rest.trim().is_empty() => {
                found.push(Fence { block: block_start..start + content.len(), code: code_start..code_start + without_line_break(&text[code_start..start]).len() });
                open = None;
            }
            _ => {}
        }
    }
    if let Some((block_start, code_start, _)) = open {
        found.push(Fence { block: block_start..text.len(), code: code_start..code_start + without_line_break(&text[code_start..]).len() });
    }
    found
}

/// `text` without the line break it ends with.
fn without_line_break(text: &str) -> &str {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.strip_suffix('\r').unwrap_or(text)
}

/// `text` cut into plain text and code blocks, in order. The line breaks and blank lines next to
/// a block are its edges, not text; empty stretches are left out, so an empty text has none.
pub fn segments(text: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut pos = 0;
    for fence in fences(text) {
        push_text(&mut out, text, pos..fence.block.start);
        out.push(Segment::Code { range: fence.code });
        pos = fence.block.end;
    }
    push_text(&mut out, text, pos..text.len());
    out
}

fn push_text(out: &mut Vec<Segment>, text: &str, range: Range<usize>) {
    let piece = &text[range.clone()];
    let mut start = range.start;
    if range.start > 0 {
        // after a block: from the first line with something on it
        let lead = piece.len() - piece.trim_start().len();
        start += piece[..lead].rfind('\n').map_or(0, |at| at + 1);
    }
    let end = if range.end < text.len() { range.start + piece.trim_end().len() } else { range.end };
    if start < end {
        out.push(Segment::Text { inline_code: inline_code(text, start..end), range: start..end });
    }
}

/// `` `code` `` spans in `range`: a single backtick to the next one on the same line. Runs of
/// two or more backticks open nothing.
fn inline_code(text: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut line_start = range.start;
    for line in text[range].split_inclusive('\n') {
        let bytes = line.as_bytes();
        let mut open = None;
        let mut ix = 0;
        while ix < bytes.len() {
            if bytes[ix] != b'`' {
                ix += 1;
                continue;
            }
            let run = bytes[ix..].iter().take_while(|b| **b == b'`').count();
            if run == 1 {
                match open.take() {
                    Some(start) => found.push(line_start + start..line_start + ix + 1),
                    None => open = Some(ix),
                }
            }
            ix += run;
        }
        line_start += line.len();
    }
    found
}

/// How a stretch of plain text is drawn: inline code (mono on gray), one of the backticks around
/// it (kept so ranges stay those of the text, but not drawn: they pad the gray), a search hit
/// (marked; over inline code the mark replaces the gray).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunStyle {
    pub code: bool,
    pub backtick: bool,
    pub hit: bool,
}

/// A text segment cut wherever inline code, its backticks or a hit starts or ends, with the
/// style of each stretch; stretches drawn plain are left out. Ranges are sorted, do not
/// overlap and fall on the boundaries of the given ranges (char boundaries, all of them).
pub fn text_runs(inline_code: &[Range<usize>], hits: &[Range<usize>]) -> Vec<(Range<usize>, RunStyle)> {
    let mut cuts: Vec<usize> = inline_code.iter().flat_map(|r| [r.start, r.start + 1, r.end - 1, r.end]).chain(hits.iter().flat_map(|r| [r.start, r.end])).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut runs: Vec<(Range<usize>, RunStyle)> = Vec::new();
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let code = inline_code.iter().find(|r| r.start <= start && end <= r.end);
        let style = RunStyle {
            code: code.is_some(),
            backtick: code.is_some_and(|r| start == r.start || end == r.end),
            hit: hits.iter().any(|r| r.start <= start && end <= r.end),
        };
        match runs.last_mut() {
            _ if style == RunStyle::default() => {}
            Some((last, last_style)) if last.end == start && *last_style == style && !style.backtick => last.end = end,
            _ => runs.push((start..end, style)),
        }
    }
    runs
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickKind {
    /// A bar, red when the call failed.
    Tool,
    /// A filled dot.
    Text,
    /// A hollow dot.
    Thinking,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick {
    pub kind: TickKind,
    pub error: bool,
    /// Ringed in yellow; the current hit's ring (orange) is the detail state's business.
    pub hit: bool,
}

/// `text` without its trailing blank lines, unless a hit marks some of them.
fn trim_end_keeping<'a>(text: &'a str, hits: &[Range<usize>]) -> &'a str {
    let end = hits.iter().map(|hit| hit.end).filter(|end| *end <= text.len()).fold(text.trim_end().len(), usize::max);
    &text[..end]
}

/// One step, both as its collapsed row and as what it shows open. `label`, `summary` and `meta`
/// also make up the tick hover line: `14 / 29  Bash  cargo test …  error · 46 lines`.
#[derive(Debug)]
pub struct StepView {
    pub kind: TickKind,
    pub time: SharedString,
    /// Tool name (`?` for a result whose call is missing), `thinking` or `text`; an MCP tool by
    /// its own name (`get_window_state`).
    pub label: SharedString,
    /// `mcp__cua-computer-use__get_window_state`, shown in the open step; empty when `label` is
    /// the whole name.
    pub full_name: SharedString,
    /// Tool argument (paths shortened) or the opening of the text.
    pub summary: SharedString,
    /// Tool result (`212 lines`, `ok`, `error · 46 lines`) or a thinking's length (`1.2k chars`).
    pub meta: SharedString,
    /// A failed tool call: red tick, red result, red output.
    pub error: bool,
    /// Search hits (occurrences) in the step; `hits_fmt` is the badge at the end of its row.
    pub hits: usize,
    pub hits_fmt: SharedString,
    pub body: StepBody,
}

#[derive(Debug)]
pub enum StepBody {
    Tool { input: Vec<InputLine>, output: Option<Folded> },
    /// Shown whole once the step is open.
    Thinking(Folded),
    /// Process text, shown like a reply (folded at `REPLY_LINES`), never collapsed to a row.
    Text(Folded),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    /// `# description`, muted.
    Description,
    /// `$ command`.
    Command,
    /// `key: value`.
    Field,
}

/// One line of a tool's input box, prefix included.
#[derive(Debug)]
pub struct InputLine {
    pub kind: InputKind,
    pub text: SharedString,
    pub hits: Vec<Range<usize>>,
    /// `cut · showing 2,000 chars` when core cut the field; empty otherwise.
    pub cut: SharedString,
}

/// The bottom of a turn card, above the Show steps toggle.
#[derive(Debug)]
pub enum Tail {
    Reply { time: SharedString, text: Folded },
    /// `[Request interrupted by user]`, gray.
    Interrupted { time: SharedString },
    /// Red, folded at two lines.
    ApiError { time: SharedString, text: Folded },
    /// No reply: only the toggle (if there are steps) and the card's bottom edge.
    Empty,
}

/// One item of the detail list: a section of a card. The card's look comes from its rows put
/// together: `Head` draws the top edge, `Tail` the bottom one, steps only the sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    /// Title line, prompt, attachments, ticks and stats.
    Head(usize),
    /// `(card, step)`; only while the turn is open.
    Step(usize, usize),
    /// Reply / interruption / API error, and the Show steps toggle.
    Tail(usize),
    /// A compaction divider.
    Compact(usize),
}

impl Row {
    /// The card this row is a section of.
    pub fn card(self) -> usize {
        match self {
            Row::Head(card) | Row::Step(card, _) | Row::Tail(card) | Row::Compact(card) => card,
        }
    }
}

pub fn build(conv: &Conversation, project_path: &str, today: NaiveDate) -> ConversationView {
    let places = match &conv.codex {
        Some(_) => codex_hit_places(conv),
        None => (conv.hit_places(), Vec::new()),
    };
    build_with(conv, project_path, today, places)
}

/// `build` for an agy conversation read from its log (`agy::conversation`): core's hit places
/// (`agy::conversation::hit_places`, one per text its search counts), and a note in place of the
/// cards when its log has none yet.
pub fn build_agy(conv: &Conversation, project_path: &str, today: NaiveDate) -> ConversationView {
    let mut view = build_with(conv, project_path, today, agent_session_core::agy::conversation::hit_places(conv));
    if !conv.history_only && view.cards.is_empty() {
        view.empty_note = Some(match conv.skipped_lines {
            0 => AGY_EMPTY_LOG.into(),
            n => agy_unread_log(n).into(),
        });
    }
    view
}

fn build_with(conv: &Conversation, project_path: &str, today: NaiveDate, (hits, tool_parts): (Vec<HitPlace>, Vec<Option<usize>>)) -> ConversationView {
    let mut places = vec![0; conv.items.len()];
    for place in &hits {
        places[place.item] += 1;
    }
    let home = home_dir().to_string_lossy().into_owned();
    let paths = Paths { project: project_path.trim_end_matches('/'), home: home.trim_end_matches('/') };
    // a card says its date when the day differs from the card before; the first one compares with today
    let mut day = today;
    let cards = conv
        .items
        .iter()
        .zip(places)
        .map(|(item, hits)| {
            let ts = match item {
                ConvItem::Turn(t) => t.ts,
                ConvItem::Compact(c) => c.ts,
            };
            let time = time_label(ts, day);
            day = date_of(ts).unwrap_or(day);
            match item {
                ConvItem::Turn(t) if conv.history_only => Card::Turn(prompt_card(t, time, hits)),
                ConvItem::Turn(t) => Card::Turn(turn_card(t, time, day, hits, &paths, conv.codex.is_some())),
                ConvItem::Compact(c) => Card::Compact(compact_card(c, time, hits)),
            }
        })
        .collect();
    ConversationView {
        summary: summary(conv).into(),
        cards, hits, pattern: None, bytes: conv.bytes, history: conv.history_only, tool_parts,
        notes: if conv.history_only { vec![HISTORY_NOTE.into()] } else { Vec::new() },
        empty_note: None,
        anchors: conv.codex.as_ref().map_or_else(Vec::new, |reading| reading.anchors.clone()),
    }
}

/// The tool call a hit place is in, if it is in one.
fn tool_at<'a>(conv: &'a Conversation, place: &HitPlace) -> Option<&'a ToolCall> {
    match (&conv.items[place.item], place.part) {
        (ConvItem::Turn(turn), Part::Step(step)) => match &turn.steps[step].kind {
            StepKind::Tool(call) => Some(call),
            _ => None,
        },
        _ => None,
    }
}

/// Codex counts one match per text, including each tool field and output separately.
fn codex_hit_places(conv: &Conversation) -> (Vec<HitPlace>, Vec<Option<usize>>) {
    let mut hits = Vec::new();
    let mut parts = Vec::new();
    for place in conv.hit_places() {
        if let Some(call) = tool_at(conv, &place) {
            let mut push = |ix| {
                hits.push(place.clone());
                parts.push(Some(ix));
            };
            for (ix, _) in call.input.iter().enumerate().filter(|(_, l)| !l.text.ranges.is_empty()) {
                push(ix);
            }
            if call.result.as_ref().is_some_and(|r| !r.output.hits.is_empty()) {
                push(call.input.len());
            }
        } else {
            hits.push(place);
            parts.push(None);
        }
    }
    (hits, parts)
}

pub fn from_codex_prompts(prompts: &[Prompt], matcher: Option<&Matcher>) -> Conversation {
    let items = prompts.iter().enumerate().map(|(i, p)| ConvItem::Turn(Turn {
        number: Some(i as u32 + 1), origin: None, ts: p.ts,
        prompt: Marked::new(&p.text, ENTRY_CHARS, matcher),
        attachments: Vec::new(), steps: Vec::new(), reply: None,
        end: TurnEnd::NoReply, duration_ms: None, last_ts: p.ts, cache_breaks: Vec::new(),
    })).collect();
    Conversation { history_only: true, items, bytes: 0, skipped_lines: 0, codex: None, agy: None }
}

/// The row table: every card's rows in order, open turns with their steps between head and tail.
pub fn rows(view: &ConversationView, open: &HashSet<usize>) -> Vec<Row> {
    let mut rows = Vec::with_capacity(view.cards.len() * 2);
    for (ix, card) in view.cards.iter().enumerate() {
        push_rows(&mut rows, ix, card, open.contains(&ix));
    }
    rows
}

/// One card's rows; what `ListState::splice` puts in when the card opens or closes.
pub fn card_rows(ix: usize, card: &Card, open: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    push_rows(&mut rows, ix, card, open);
    rows
}

fn push_rows(rows: &mut Vec<Row>, ix: usize, card: &Card, open: bool) {
    match card {
        Card::Compact(_) => rows.push(Row::Compact(ix)),
        Card::Turn(turn) if turn.prompt_only => rows.push(Row::Head(ix)),
        Card::Turn(turn) => {
            rows.push(Row::Head(ix));
            if open {
                rows.extend((0..turn.steps.len()).map(|step| Row::Step(ix, step)));
            }
            rows.push(Row::Tail(ix));
        }
    }
}

/// The row that shows `place`: a step of a closed turn is under the turn's head.
pub fn row_of(rows: &[Row], place: &HitPlace) -> Option<usize> {
    let item = place.item;
    let find = |row: Row| rows.iter().position(|r| *r == row);
    match place.part {
        Part::Prompt => find(Row::Head(item)),
        Part::Step(step) => find(Row::Step(item, step)).or_else(|| find(Row::Head(item))),
        Part::Reply => find(Row::Tail(item)),
        Part::Summary => find(Row::Compact(item)),
    }
}

/// Where `text` folds to show at most `max_lines` source lines and `max_chars` characters;
/// `None` when it fits, or when a hit lies past the fold (the text then opens by itself).
pub fn fold(text: &str, hits: &[Range<usize>], max_lines: usize, max_chars: usize) -> Option<usize> {
    unless_a_hit_is_past(fold_point(text, max_lines, max_chars)?, hits)
}

/// `fold` for a text with code blocks, whose fence lines count like any other: a fold inside a
/// block moves back to before it, so the folded view never shows part of a block. A block that
/// opens the text is the exception: moving back would show nothing, so the folded view shows
/// its first lines (as a block).
pub fn fold_code(text: &str, hits: &[Range<usize>], max_lines: usize, max_chars: usize) -> Option<usize> {
    let mut at = fold_point(text, max_lines, max_chars)?;
    if let Some(fence) = fences(text).into_iter().find(|f| f.block.start < at && at < f.block.end)
        && !text[..fence.block.start].trim().is_empty()
    {
        at = fence.block.start;
    }
    unless_a_hit_is_past(at, hits)
}

fn fold_point(text: &str, max_lines: usize, max_chars: usize) -> Option<usize> {
    let more_after = |at: &usize| !text[*at..].trim().is_empty();
    let by_lines = text.match_indices('\n').nth(max_lines.saturating_sub(1)).map(|(at, _)| at).filter(more_after);
    let by_chars = text.char_indices().nth(max_chars).map(|(at, _)| at).filter(more_after);
    match (by_lines, by_chars) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn unless_a_hit_is_past(at: usize, hits: &[Range<usize>]) -> Option<usize> {
    (!hits.iter().any(|hit| hit.end > at)).then_some(at)
}

/// Project and home directories, to shorten the paths tool arguments show.
struct Paths<'a> {
    project: &'a str,
    home: &'a str,
}

impl Paths<'_> {
    /// Relative inside the project, `~/…` inside home, the middle cut out when still too long.
    fn short(&self, path: &str) -> String {
        let under = |dir: &str| (!dir.is_empty() && dir != "/").then(|| path.strip_prefix(dir)).flatten().filter(|rest| rest.starts_with('/'));
        let shown = if path == self.project {
            ".".to_string()
        } else if let Some(rest) = under(self.project) {
            rest[1..].to_string()
        } else if let Some(rest) = under(self.home) {
            format!("~{rest}")
        } else {
            path.to_string()
        };
        elide_middle(&shown, PATH_CHARS)
    }
}

/// `~/.cargo/registry/…/gpui-component-0.6.1/src/date_picker.rs`: the file name and the parents
/// that fit in two thirds of `max`, then as many leading directories as still fit.
fn elide_middle(path: &str, max: usize) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    if path.chars().count() <= max || parts.len() < 3 {
        return path.to_string();
    }
    let width = |parts: &[&str]| parts.iter().map(|p| p.chars().count() + 1).sum::<usize>();
    let mut tail = parts.len() - 1;
    while tail > 1 && width(&parts[tail - 1..]) <= max * 2 / 3 {
        tail -= 1;
    }
    let mut head = 0;
    while head + 1 < tail && width(&parts[..head + 1]) + width(&parts[tail..]) + 2 <= max {
        head += 1;
    }
    let tail = parts[tail..].join("/");
    if head == 0 { format!("…/{tail}") } else { format!("{}/…/{tail}", parts[..head].join("/")) }
}

/// `9 turns · 2 auto · 214 tool calls · 3 cache rebuilds`.
fn summary(conv: &Conversation) -> String {
    if conv.history_only {
        return format!("{} from history.jsonl", count(conv.items.len(), "prompt", "prompts"));
    }
    // the calls: no record agy shows as a step (`ToolCall::record`), as its export counts them
    let (mut turns, mut autos, mut tools, mut rebuilds) = (0, 0, 0, 0);
    for item in &conv.items {
        let ConvItem::Turn(t) = item else { continue };
        if t.number.is_some() { turns += 1 } else { autos += 1 }
        tools += t.steps.iter().filter(|s| matches!(&s.kind, StepKind::Tool(call) if !call.record)).count();
        rebuilds += t.cache_breaks.len();
    }
    let mut parts = vec![count(turns, "turn", "turns")];
    if autos > 0 {
        parts.push(format!("{autos} auto"));
    }
    parts.push(count(tools, "tool call", "tool calls"));
    if rebuilds > 0 {
        parts.push(count(rebuilds, "cache rebuild", "cache rebuilds"));
    }
    parts.join(" · ")
}

fn turn_card(t: &Turn, time: SharedString, day: NaiveDate, hits: usize, paths: &Paths, codex: bool) -> TurnCard {
    let steps: Vec<StepView> = t.steps.iter().map(|step| step_view(step, day, paths)).collect();
    let ticks = steps.iter().map(|s| Tick { kind: s.kind, error: s.error, hit: s.hits > 0 }).collect();
    let mut meta = Vec::new();
    if !t.steps.is_empty() {
        meta.push(count(t.steps.len(), "step", "steps"));
    }
    meta.extend(t.duration_ms.or_else(|| Some(t.last_ts? - t.ts?)).and_then(duration_label));
    let errors = steps.iter().filter(|s| s.error).count();
    let (status, end_note) = match t.end {
        TurnEnd::Completed => (Status::Ok, ""),
        TurnEnd::Interrupted { .. } => (Status::Failed, "interrupted"),
        TurnEnd::ApiError { .. } => (Status::Failed, if codex { "failed" } else { "API error" }),
        TurnEnd::InProgress => (Status::Off, "running"),
        TurnEnd::NoReply => (Status::Off, "no reply"),
    };
    let tail = match (&t.end, &t.reply) {
        (TurnEnd::Interrupted { ts }, _) => Tail::Interrupted { time: time_label(*ts, day) },
        (TurnEnd::ApiError { ts, text }, _) => Tail::ApiError { time: time_label(*ts, day), text: plain_folded(text, ERROR_LINES) },
        (_, Some(reply)) => Tail::Reply { time: time_label(reply.ts, day), text: folded(&reply.text, REPLY_LINES) },
        (_, None) => Tail::Empty,
    };
    TurnCard {
        label: t.number.map_or_else(|| "AUTO".to_string(), |n| format!("TURN {n}")).into(),
        auto: t.number.is_none(),
        origin: t.number.is_none().then(|| t.origin.clone()).flatten().unwrap_or_default().into(),
        time,
        status,
        meta: meta.join(" · ").into(),
        errors: if errors == 0 { SharedString::default() } else { count(errors, "error", "errors").into() },
        end_note: end_note.into(),
        prompt: notification_gist(t).unwrap_or_else(|| folded(&t.prompt, PROMPT_LINES)),
        attachments: t.attachments.iter().map(|a| format!("{} · {}", a.kind, size_label(a.bytes)).into()).collect(),
        ticks,
        stats: stats(&t.steps).into(),
        steps,
        tail,
        hits,
        hits_fmt: hits_fmt(hits),
        prompt_only: false,
        cache_notes: t.cache_breaks.iter().map(cache_note).collect(),
        cache_read_stats: None,
        cache_read_notes: Vec::new(),
    }
}

/// A prompt kept in `history.jsonl`: title and prompt, nothing else.
fn prompt_card(t: &Turn, time: SharedString, hits: usize) -> TurnCard {
    TurnCard {
        label: t.number.map_or_else(|| "AUTO".to_string(), |n| format!("TURN {n}")).into(),
        auto: t.number.is_none(),
        origin: SharedString::default(),
        time,
        status: Status::Off,
        meta: SharedString::default(),
        errors: SharedString::default(),
        end_note: SharedString::default(),
        prompt: folded(&t.prompt, PROMPT_LINES),
        attachments: Vec::new(),
        ticks: Vec::new(),
        stats: SharedString::default(),
        steps: Vec::new(),
        tail: Tail::Empty,
        hits,
        hits_fmt: hits_fmt(hits),
        prompt_only: true,
        cache_notes: Vec::new(),
        cache_read_stats: None,
        cache_read_notes: Vec::new(),
    }
}

fn codex_cache_stats(calls: &[&CacheCall]) -> SharedString {
    let (mut input, mut cached, mut written, mut covered) = (0u64, 0u64, 0u64, 0);
    for entry in calls {
        let tokens = &entry.call.tokens;
        cached += tokens.cache_read_tokens().unwrap_or(0);
        if tokens.input_splits() {
            input += tokens.input.unwrap_or(0);
            written += tokens.cache_write.unwrap_or(0);
            covered += 1;
        }
    }
    if covered == calls.len() {
        let rate = if input == 0 { "—".into() } else { format!("{:.1}%", cached as f64 * 100. / input as f64) };
        format!("Cache hit {rate} · {} read / {} input · {} written", fmt_tokens(cached), fmt_tokens(input), fmt_tokens(written)).into()
    } else {
        let read = crate::usage_data::cache_bucket_tokens(cached, (calls.len() - covered) as u64);
        format!("Cache hit — · {read} read · {covered}/{} calls with complete input", calls.len()).into()
    }
}

fn codex_cache_notes(entry: &CacheCall) -> impl Iterator<Item = SharedString> {
    let position = entry.call.turn_seq.map_or_else(
        || format!("thread call {}", u64::from(entry.call.seq) + 1),
        |seq| format!("call {}", u64::from(seq) + 1),
    );
    let drop = entry.dropped.map(|n| format!("Cache read drop · {position} · {n} fewer tokens · cause unknown").into());
    let observations: Vec<_> = [
        (entry.context.compacted, "context compacted"),
        (entry.context.model_changed, "model changed"),
        (entry.context.rolled_back, "thread rolled back"),
    ].into_iter().filter_map(|(observed, label)| observed.then_some(label)).collect();
    let context = (!observations.is_empty()).then(|| format!("Before {position} · {}", observations.join(" and ")).into());
    drop.into_iter().chain(context)
}

/// The cache reads of an agy card's calls: the whole input is known (uncached and read), agy
/// writes no cache write.
fn agy_cache_stats(calls: &[&AgyCacheCall]) -> SharedString {
    let read: u64 = calls.iter().map(|c| c.call.cache_read).sum();
    let input: u64 = calls.iter().map(|c| c.call.input_total()).sum();
    let rate = if input == 0 { "—".into() } else { format!("{:.1}%", read as f64 * 100. / input as f64) };
    format!("Cache hit {rate} · {} read / {} input", fmt_tokens(read), fmt_tokens(input)).into()
}

/// An agy call's drop (`position`: which call it is), then a model change before it. A drop after
/// a model change says so (the change itself is the line below it), any other's cause is unknown.
fn agy_cache_notes(entry: &AgyCacheCall, position: &str) -> Vec<SharedString> {
    let drop = entry.dropped.map(|n| match entry.drop_cause() {
        Some(DropCause::ModelSwitch) => format!("Cache read drop · {position} · {n} fewer tokens · after a model change"),
        _ => format!("Cache read drop · {position} · {n} fewer tokens · cause unknown"),
    });
    let change = entry
        .model_changed_from
        .as_ref()
        .map(|from| format!("Before {position} · model changed from {from} to {}", entry.call.model.as_deref().unwrap_or_default()));
    drop.into_iter().chain(change).map(Into::into).collect()
}

fn cache_note(b: &CacheBreak) -> SharedString {
    let mut parts = vec!["cache rebuilt".to_string(), format!("{} written", fmt_tokens(b.written))];
    parts.extend(b.cost_usd.map(fmt_usd));
    parts.push(match &b.cause {
        CacheBreakCause::Idle { gap_ms, ttl_ms } => format!("idle {}, cache lasts {}", idle_label(*gap_ms), idle_label(*ttl_ms)),
        CacheBreakCause::Compaction => "after compaction".into(),
        CacheBreakCause::ModelSwitch { from } => format!("model changed from {}", display_name(from)),
        CacheBreakCause::EffortChange { from, to } => format!("effort changed from {from} to {to}"),
        CacheBreakCause::FastMode { on } => format!("fast mode turned {}", if *on { "on" } else { "off" }),
        CacheBreakCause::RequestSettings { sign_in: true } => "sign-in changed (subscription / API key)".into(),
        CacheBreakCause::RequestSettings { sign_in: false } => "request settings changed".into(),
        CacheBreakCause::SystemOrTools => "system prompt or tools changed".into(),
        CacheBreakCause::EarlierMessages => "earlier messages changed".into(),
        CacheBreakCause::RequestUnchanged => "cache missed, request unchanged".into(),
        CacheBreakCause::Unknown => "cause unknown".into(),
    });
    parts.join(" · ").into()
}

/// `5m`, `1h`, `2h 10m`, `3d 4h`: how long a session sat idle, to the minute.
fn idle_label(ms: i64) -> String {
    let m = ms / 60_000;
    match (m / 1440, m / 60 % 24, m % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, 0, _) => format!("{d}d"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

fn hits_fmt(hits: usize) -> SharedString {
    if hits == 0 { SharedString::default() } else { count(hits, "hit", "hits").into() }
}

/// A task notification is a block of tags around one readable sentence: it folds to its
/// `<summary>`, with its `<status>` unless the summary says it already, and opens to the whole
/// message. A hit outside the summary shows the message whole from the start.
fn notification_gist(t: &Turn) -> Option<Folded> {
    if t.number.is_some() || t.origin.as_deref() != Some("task-notification") {
        return None;
    }
    let m = &t.prompt;
    let summary = tag_text(&m.text, "summary")?;
    if m.hits.iter().any(|hit| hit.start < summary.start || hit.end > summary.end) {
        return Some(Folded::new(&m.text, m.hits.clone(), None, SharedString::default(), cut_note(m)).segmented());
    }
    let mut gist = m.text[summary.clone()].to_string();
    let status = tag_text(&m.text, "status").map(|r| &m.text[r]);
    if let Some(status) = status.filter(|status| !gist.to_lowercase().contains(&status.to_lowercase())) {
        gist.push_str(" · ");
        gist.push_str(status);
    }
    let whole = trim_end_keeping(&m.text, &m.hits);
    Some(Folded {
        text: whole.to_string().into(),
        hits: m.hits.clone(),
        fold: Some(0),
        more: show_all(Some(0), whole.lines().count(), m.kept, 0, kept_of(m).as_deref()),
        short: gist.into(),
        short_hits: m.hits.iter().map(|hit| hit.start - summary.start..hit.end - summary.start).collect(),
        cut: cut_note(m),
        segments: Vec::new(),
        short_segments: Vec::new(),
    }
    .segmented())
}

/// Byte range of what `<tag>…</tag>` holds, spaces trimmed; `None` without the tag or text in it.
fn tag_text(text: &str, tag: &str) -> Option<Range<usize>> {
    let open = format!("<{tag}>");
    let start = text.find(&open)? + open.len();
    let end = start + text[start..].find(&format!("</{tag}>"))?;
    let inner = &text[start..end];
    if inner.trim().is_empty() {
        return None;
    }
    let lead = inner.len() - inner.trim_start().len();
    Some(start + lead..start + inner.trim_end().len())
}

fn compact_card(c: &Compaction, time: SharedString, hits: usize) -> CompactCard {
    CompactCard {
        label: if time.is_empty() { "context compacted".into() } else { format!("context compacted · {time}").into() },
        summary_label: c.summary.as_ref().map_or_else(SharedString::default, |m| format!("summary · {}", chars_label(m.chars)).into()),
        summary: c.summary.as_ref().map(whole),
        hits,
    }
}

/// `Read 12 · Bash 11 · text 2 · thinking 3`: tools by count (ties by name), then the texts.
fn stats(steps: &[Step]) -> String {
    let mut tools: Vec<(&str, usize)> = Vec::new();
    let (mut texts, mut thinking) = (0, 0);
    for step in steps {
        match &step.kind {
            StepKind::Tool(call) => {
                let name = mcp_tool(&call.name).unwrap_or(&call.name);
                match tools.iter_mut().find(|(seen, _)| *seen == name) {
                    Some((_, n)) => *n += 1,
                    None => tools.push((name, 1)),
                }
            }
            StepKind::Text(_) => texts += 1,
            StepKind::Thinking(_) => thinking += 1,
        }
    }
    tools.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut parts: Vec<String> = tools.iter().map(|(name, n)| format!("{name} {n}")).collect();
    parts.extend((texts > 0).then(|| format!("text {texts}")));
    parts.extend((thinking > 0).then(|| format!("thinking {thinking}")));
    parts.join(" · ")
}

fn step_view(step: &Step, day: NaiveDate, paths: &Paths) -> StepView {
    let time = time_label(step.ts, day);
    match &step.kind {
        StepKind::Tool(call) => tool_view(call, time, paths),
        StepKind::Thinking(m) => StepView {
            kind: TickKind::Thinking,
            time,
            label: "thinking".into(),
            full_name: SharedString::default(),
            summary: opening(&m.text).into(),
            meta: chars_label(m.chars).into(),
            error: false,
            hits: m.hits.len(),
            hits_fmt: hits_badge(m.hits.len()),
            body: StepBody::Thinking(whole(m)),
        },
        StepKind::Text(m) => StepView {
            kind: TickKind::Text,
            time,
            label: "text".into(),
            full_name: SharedString::default(),
            summary: opening(&m.text).into(),
            meta: SharedString::default(),
            error: false,
            hits: m.hits.len(),
            hits_fmt: hits_badge(m.hits.len()),
            body: StepBody::Text(folded(m, REPLY_LINES)),
        },
    }
}

fn tool_view(call: &ToolCall, time: SharedString, paths: &Paths) -> StepView {
    let input: Vec<InputLine> = call.input.iter().map(input_line).collect();
    let output = call.result.as_ref().map(output_folded);
    let hits = input.iter().map(|l| l.hits.len()).sum::<usize>() + output.as_ref().map_or(0, |o| o.hits.len());
    StepView {
        kind: TickKind::Tool,
        time,
        label: mcp_tool(&call.name).unwrap_or(&call.name).to_string().into(),
        full_name: if mcp_tool(&call.name).is_some() { call.name.clone().into() } else { SharedString::default() },
        summary: tool_summary(call, paths).into(),
        meta: call.result.as_ref().map_or_else(String::new, |r| result_label(&call.name, r)).into(),
        error: call.result.as_ref().is_some_and(|r| r.is_error),
        hits,
        hits_fmt: hits_badge(hits),
        body: StepBody::Tool { input, output },
    }
}

/// `get_window_state` for `mcp__cua-computer-use__get_window_state`; `None` for other tools.
fn mcp_tool(name: &str) -> Option<&str> {
    name.strip_prefix("mcp__")?.split_once("__").map(|(_, tool)| tool).filter(|tool| !tool.is_empty())
}

/// The argument as the collapsed row shows it: file paths shortened, Grep's path part too.
fn tool_summary(call: &ToolCall, paths: &Paths) -> String {
    match call.name.as_str() {
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => paths.short(&call.arg),
        "Grep" => {
            let path = call.input.iter().find(|l| matches!(&l.kind, ToolLineKind::Field(k) if k == "path")).map(|l| l.text.text.as_str());
            match path.and_then(|p| Some((call.arg.strip_suffix(p)?, p))) {
                Some((pattern, path)) if !pattern.is_empty() => format!("{pattern}{}", paths.short(path)),
                _ => call.arg.clone(),
            }
        }
        _ => call.arg.clone(),
    }
}

/// `212 lines`, `11 lines · 640 B`, `ok` for a successful edit, `error · 46 lines`.
fn result_label(name: &str, r: &ToolResult) -> String {
    if r.is_error {
        return if r.lines == 0 { "error".into() } else { format!("error · {}", count(r.lines, "line", "lines")) };
    }
    if matches!(name, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") {
        return "ok".into();
    }
    if r.bytes == 0 {
        return String::new();
    }
    let lines = count(r.lines, "line", "lines");
    if r.bytes >= SIZE_SHOWN_BYTES { format!("{lines} · {}", size_label(r.bytes as u64)) } else { lines }
}

fn input_line(line: &ToolLine) -> InputLine {
    let (prefix, kind) = match &line.kind {
        ToolLineKind::Description => ("# ".to_string(), InputKind::Description),
        ToolLineKind::Command => ("$ ".to_string(), InputKind::Command),
        ToolLineKind::Field(key) => (format!("{key}: "), InputKind::Field),
    };
    let shift = prefix.len();
    // a field that fits is kept whole, so more than the cap means core cut it (and added `…`);
    // how long it was is not kept
    let cut = line.text.text.chars().count() > INPUT_FIELD_CHARS;
    InputLine {
        kind,
        hits: line.text.ranges.iter().map(|r| r.start + shift..r.end + shift).collect(),
        text: (prefix + &line.text.text).into(),
        cut: if cut { format!("cut · showing {} chars", thousands(INPUT_FIELD_CHARS)).into() } else { SharedString::default() },
    }
}

/// A tool output folded at `OUTPUT_LINES`; the link under it says what is left and how big the
/// output is: `+ 40 more lines · 4.1 KB`.
fn output_folded(r: &ToolResult) -> Folded {
    let m = &r.output;
    let fold = fold(&m.text, &m.hits, OUTPUT_LINES, FOLD_CHARS);
    // what opening adds is what core kept past the fold; a cut output says so instead of its size
    let more = fold.map_or_else(String::new, |at| {
        let (shown, kept) = (m.text[..at].lines().count(), trim_end_keeping(&m.text, &m.hits).lines().count());
        let tail = kept_of(m).map_or_else(|| size_label(r.bytes as u64), |kept| format!("cut, {kept}"));
        if kept > shown {
            format!("+ {} more lines · {tail}", kept - shown)
        } else {
            format!("+ {} more · {tail}", chars_label(m.kept.saturating_sub(m.text[..at].chars().count())))
        }
    });
    Folded::new(&m.text, m.hits.clone(), fold, more.into(), cut_note(m))
}

/// A prompt, reply or process text folded at `max_lines`, cut into segments.
fn folded(m: &Marked, max_lines: usize) -> Folded {
    let fold = fold_code(&m.text, &m.hits, max_lines, FOLD_CHARS);
    let more = show_all(fold, trim_end_keeping(&m.text, &m.hits).lines().count(), m.kept, max_lines, kept_of(m).as_deref());
    Folded::new(&m.text, m.hits.clone(), fold, more, cut_note(m)).segmented()
}

fn plain_folded(text: &str, max_lines: usize) -> Folded {
    let fold = fold(text, &[], max_lines, FOLD_CHARS);
    Folded::new(text, Vec::new(), fold, show_all(fold, text.lines().count(), text.chars().count(), max_lines, None), SharedString::default())
}

fn whole(m: &Marked) -> Folded {
    Folded::new(&m.text, m.hits.clone(), None, SharedString::default(), cut_note(m))
}

/// `Show all · 18 lines`, or `Show all · 2.0k chars` when the fold cut one long line. `lines`
/// and `chars` are what the text holds; a text core cut (`kept`: `20,000 of 24,999 chars`) is not
/// all there, so its link says what it does show: `Show 400 lines · cut, 20,000 of 24,999 chars`.
fn show_all(fold: Option<usize>, lines: usize, chars: usize, max_lines: usize, kept: Option<&str>) -> SharedString {
    if fold.is_none() {
        return SharedString::default();
    }
    match kept {
        None if lines > max_lines => format!("Show all · {lines} lines").into(),
        None => format!("Show all · {}", chars_label(chars)).into(),
        Some(kept) if lines > max_lines => format!("Show {lines} lines · cut, {kept}").into(),
        Some(kept) => format!("Show {kept}").into(),
    }
}

/// `3,000 of 14,212 chars` for a text core cut; `None` when it is whole.
fn kept_of(m: &Marked) -> Option<String> {
    (m.kept < m.chars).then(|| format!("{} of {} chars", thousands(m.kept), thousands(m.chars)))
}

/// The line at the end of a cut text: `cut · showing 3,000 of 14,212 chars`.
fn cut_note(m: &Marked) -> SharedString {
    kept_of(m).map_or_else(SharedString::default, |kept| format!("cut · showing {kept}").into())
}

/// The first non-empty line, cut short; `…` when there is more.
fn opening(text: &str) -> String {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or("");
    let cut: String = first.chars().take(OPENING_CHARS).collect();
    if cut.len() < first.len() || lines.next().is_some() { format!("{cut}…") } else { cut }
}

fn hits_badge(hits: usize) -> SharedString {
    if hits == 0 { SharedString::default() } else { hits.to_string().into() }
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// `45s`, `1m 02s`, `6m 30s`, `1h 12m`; nothing for no time at all.
fn duration_label(ms: i64) -> Option<String> {
    if ms <= 0 {
        return None;
    }
    let s = (ms + 500) / 1000;
    Some(match s {
        0 => "<1s".to_string(),
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
    })
}

/// `640 B`, `4.1 KB`, `860 KB`, `1.2 MB`.
fn size_label(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    match bytes {
        0..1024 => format!("{bytes} B"),
        _ if kb < 10.0 => format!("{kb:.1} KB"),
        _ if kb < 1024.0 => format!("{kb:.0} KB"),
        _ => format!("{:.1} MB", kb / 1024.0),
    }
}

/// `14,212`.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `880 chars`, `1.2k chars`, `21k chars`.
fn chars_label(n: usize) -> String {
    match n {
        0..1000 => format!("{n} chars"),
        1000..10_000 => format!("{:.1}k chars", n as f64 / 1000.0),
        _ => format!("{}k chars", (n + 500) / 1000),
    }
}

fn local(ts: Option<i64>) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ts?).single()
}

fn date_of(ts: Option<i64>) -> Option<NaiveDate> {
    local(ts).map(|t| t.date_naive())
}

/// `HH:MM` on `day`, `MM-DD HH:MM` on any other; empty without a timestamp.
fn time_label(ts: Option<i64>, day: NaiveDate) -> SharedString {
    match local(ts) {
        Some(t) if t.date_naive() == day => t.format("%H:%M").to_string().into(),
        Some(t) => t.format("%m-%d %H:%M").to_string().into(),
        None => SharedString::default(),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use agent_session_core::claude::conversation::read_conversation;
    use agent_session_core::model::{Attachment, Reply};
    use agent_session_core::search::{Highlighted, Matcher};

    const PROJECT: &str = "/Users/me/Code/alpha";

    // ---- agy (agy-p2-app) ------------------------------------------------------------------

    /// The log of conversation `aid(n)` of core's fixture `agy_conv` (gen_fixtures.py,
    /// agy_conv_main): 0x31 the rich one, 0x34 an empty file, 0x33 one ending in half a line.
    pub fn agy_log(n: u32) -> std::path::PathBuf {
        std::path::PathBuf::from(format!(
            "{}/../core/tests/fixtures/agy_conv/brain/a100{n:04x}-a999-4000-8000-{n:012x}/.system_generated/logs/transcript_full.jsonl",
            env!("CARGO_MANIFEST_DIR")
        ))
    }

    fn agy_read(n: u32, matcher: Option<&Matcher>) -> Conversation {
        agent_session_core::agy::conversation::read_conversation(&agy_log(n), matcher).unwrap()
    }

    /// The panel steps through core's places of an agy conversation (`agy::conversation::hit_places`:
    /// a call's input and its output apart, as its search counts them; core's tests hold them to
    /// the search), not Claude's one per step: the read of `parse.rs` is two places, on its `Path`
    /// field, then after its three fields.
    #[test]
    fn an_agy_conversation_s_places_are_core_s() {
        let matcher = Matcher::regex("parse", false);
        let conv = agy_read(0x31, Some(&matcher));
        let (places, parts) = agent_session_core::agy::conversation::hit_places(&conv);
        let (agy, claude) = (build_agy(&conv, PROJECT, today()), build(&conv, PROJECT, today()));
        assert_eq!(agy.hits, places);
        assert_eq!((0..agy.hits.len()).map(|i| agy.tool_part(i)).collect::<Vec<_>>(), parts);
        assert!(parts.contains(&Some(3)), "an output after a read's three fields");
        assert!(agy.hits.len() > claude.hits.len());
        // a card's count is of its places
        for (item, card) in agy.cards.iter().enumerate() {
            let Card::Turn(card) = card else { continue };
            assert_eq!(card.hits, agy.hits.iter().filter(|p| p.item == item).count());
        }
    }

    /// The bar counts the calls, as the export and the index do, not the records the cards show
    /// as steps (core's `ToolCall::record`): in the rich log the system message while the agent
    /// worked, the API error it retried, the `CHECKPOINT` record of a type no version knows, the
    /// result no call waited for. A call agy wrote without a name is one, a record in lower case
    /// none (review P2 of agy-p2-app: the bar guessed by name and had both wrong).
    #[test]
    fn an_agy_summary_counts_its_calls_not_the_records_shown_as_steps() {
        let conv = agy_read(0x31, None);
        let steps: usize = conv.items.iter().map(|it| match it {
            ConvItem::Turn(t) => t.steps.iter().filter(|s| matches!(s.kind, StepKind::Tool(_))).count(),
            ConvItem::Compact(_) => 0,
        }).sum();
        assert_eq!(steps, 14, "10 calls and 4 records shown as steps");
        assert_eq!(build_agy(&conv, PROJECT, today()).summary, "4 turns · 2 auto · 10 tool calls");
        assert_eq!(build(&conv, PROJECT, today()).summary, "4 turns · 2 auto · 10 tool calls", "one rule for every source");
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("transcript_full.jsonl");
        let bar = |lines: &[&str]| {
            std::fs::write(&log, lines.join("\n") + "\n").unwrap();
            let conv = agent_session_core::agy::conversation::read_conversation(&log, None).unwrap();
            build_agy(&conv, PROJECT, today()).summary.to_string()
        };
        let prompt = r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-11-20T10:00:00Z","content":"<USER_REQUEST>go</USER_REQUEST>"}"#;
        let done = r#"{"step_index":9,"type":"PLANNER_RESPONSE","created_at":"2026-11-20T10:00:09Z","content":"done"}"#;
        let nameless = [prompt, r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-11-20T10:00:01Z","tool_calls":[7]}"#,
            r#"{"step_index":2,"type":"GENERIC","created_at":"2026-11-20T10:00:02Z","content":"ok"}"#, done];
        assert_eq!(bar(&nameless), "1 turn · 1 tool call");
        let lower = [prompt, r#"{"step_index":1,"type":"checkpoint","created_at":"2026-11-20T10:00:01Z","content":"saved"}"#, done];
        assert_eq!(bar(&lower), "1 turn · 0 tool calls");
    }

    /// An API error agy retried, then a reply of text alone (the frozen copy's `0f6c4843`,
    /// agy-p2-verify): the card's tail is the reply, marked where a search of it parks, and the
    /// error is a step. The card had shown the error box in its place, so the panel counted a hit
    /// it never drew; core's marks were right, so only a test of the card catches it
    /// (agy-p2-search-r2).
    #[test]
    fn an_agy_reply_after_a_retried_api_error_is_shown_with_its_mark() {
        let conv = agy_read(0x39, Some(&Matcher::regex("^pong$", true)));
        let view = build_agy(&conv, PROJECT, today());
        assert_eq!(view.hits, [HitPlace { item: 0, part: Part::Reply }]);
        let card = turn_card(&view, 0);
        let Tail::Reply { text, .. } = &card.tail else { panic!("the reply, not {:?}", card.tail) };
        assert_eq!((text.text.as_ref(), text.hits.as_slice()), ("pong", &[0..4][..]));
        assert_eq!((card.status, card.hits), (Status::Ok, 1));
        let error = agent_session_core::agy::conversation::ERROR_STEP;
        assert_eq!(card.steps.iter().map(|s| (s.label.to_string(), s.error)).collect::<Vec<_>>(), [(error.to_string(), true)]);
        // the row the panel goes to for the hit is the one that shows the reply
        let rows = rows(&view, &HashSet::new());
        assert_eq!(row_of(&rows, &view.hits[0]).map(|r| rows[r]), Some(Row::Tail(0)));
    }

    /// An agy log with no record yet has no cards; the panel says so in Antigravity's words
    /// instead of a blank page. One with only half a line (being written) is the same.
    #[test]
    fn an_empty_agy_log_says_it_has_no_messages_yet() {
        let view = build_agy(&agy_read(0x34, None), PROJECT, today());
        assert!(view.cards.is_empty() && view.hits.is_empty());
        assert_eq!(view.empty_note.as_deref(), Some(AGY_EMPTY_LOG));
        assert!(AGY_EMPTY_LOG.contains("Antigravity"));
        let dir = tempfile::tempdir().unwrap();
        let half = dir.path().join("transcript_full.jsonl");
        std::fs::write(&half, br#"{"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>hal"#).unwrap();
        let conv = agent_session_core::agy::conversation::read_conversation(&half, None).unwrap();
        assert_eq!(build_agy(&conv, PROJECT, today()).empty_note.as_deref(), Some(AGY_EMPTY_LOG));
        // lines this version cannot read: said, not passed off as an empty log
        std::fs::write(&half, b"not json\n[1,2]\n").unwrap();
        let conv = agent_session_core::agy::conversation::read_conversation(&half, None).unwrap();
        let note = build_agy(&conv, PROJECT, today()).empty_note.unwrap();
        assert!(note.starts_with(AGY_EMPTY_LOG) && note.ends_with("2 lines could not be read"), "{note}");
        // Claude's and Codex's empty conversations keep the general note
        assert_eq!(build(&agy_read(0x34, None), PROJECT, today()).empty_note, None);
    }

    #[test]
    fn codex_cache_card_does_not_round_partial_reads_up() {
        use agent_session_core::model::{CodexCall, CodexTokens};

        let call = |cached, cache_write| CacheCall {
            call: CodexCall {
                tokens: CodexTokens { input: Some(5_000), cached: Some(cached), cache_write, ..Default::default() },
                ..Default::default()
            },
            comparable: false,
            dropped: None,
            context: Default::default(),
        };
        let complete = call(2_900, Some(0));
        let partial = call(0, None);
        assert_eq!(codex_cache_stats(&[&complete, &partial]).as_ref(), "Cache hit — · ≥2.9k read · 1/2 calls with complete input");
        assert_eq!(codex_cache_stats(&[&complete]).as_ref(), "Cache hit 58.0% · 3k read / 5k input · 0 written");
    }

    // ---- agy cache (agy-p3-cache) ----------------------------------------------------------

    /// The log of conversation `aid(n)` of core's fixture `agy_cache` (gen_fixtures.py,
    /// agy_cache_main): 0x71 the drops, 0x72 a subagent, 0x75 no drop, 0x76 one call, 0x77 none.
    fn agy_cache_read(n: u32) -> Conversation {
        let log = std::path::PathBuf::from(format!(
            "{}/../core/tests/fixtures/agy_cache/brain/a100{n:04x}-a999-4000-8000-{n:012x}/.system_generated/logs/transcript_full.jsonl",
            env!("CARGO_MANIFEST_DIR")
        ));
        agent_session_core::agy::conversation::read_conversation(&log, None).unwrap()
    }

    /// Calls as the index has them: (step, turn, model, uncached input, cache read).
    fn agy_calls(calls: &[(i64, u32, Option<&str>, u64, u64)]) -> Vec<agent_session_core::model::AgyCall> {
        calls
            .iter()
            .map(|&(step_index, turn, model, input, cache_read)| agent_session_core::model::AgyCall {
                step_index,
                turn: Some(turn),
                model: model.map(Into::into),
                input,
                cache_read,
                ..Default::default()
            })
            .collect()
    }

    /// The fixture's 0x71 (its numbers worked out there).
    fn agy_cache_main_calls() -> Vec<agent_session_core::model::AgyCall> {
        let (neon, low, flash) = (Some("gemini-4-neon-high"), Some("gemini-4-neon-low"), Some("gemini-3.8-flash-low"));
        agy_calls(&[
            (1, 1, neon, 1_000, 0),
            (3, 1, neon, 500, 30_000),
            (5, 2, neon, 2_000, 50_000),
            (7, 2, neon, 3_000, 40_000),
            (9, 2, neon, 1_000, 30_001),
            (13, 2, low, 999, 29_000),
            (15, 3, flash, 20_000, 0),
            (17, 4, neon, 25_000, 0),
            (18, 4, neon, 1_000, 26_000),
            (20, 4, None, 500, 1_000),
            (22, 4, neon, 2_000, 0),
        ])
    }

    /// (label, cache read line, its notes) of each card.
    fn agy_cache_cards(view: &ConversationView) -> Vec<(String, Option<String>, Vec<String>)> {
        view.cards
            .iter()
            .filter_map(|card| match card {
                Card::Turn(t) => Some((
                    t.label.to_string(),
                    t.cache_read_stats.as_ref().map(|s| s.to_string()),
                    t.cache_read_notes.iter().map(|n| n.to_string()).collect(),
                )),
                Card::Compact(_) => None,
            })
            .collect()
    }

    /// An agy card shows its calls' cache reads, the drops among them (the call of the card it is,
    /// how many fewer), a model change before a call apart; a drop after one says no cause, the
    /// others an unknown one. A call is on the card of its response, the automatic card's too.
    /// Above the cards: how many drops across how many pairs, and what agy's log cannot tell.
    #[test]
    fn agy_cache_reads_and_drops_are_on_the_card_of_each_call() {
        use agent_session_core::agy::cache::diagnose;

        let conv = agy_cache_read(0x71);
        let mut view = build_agy(&conv, PROJECT, today());
        view.add_agy_cache(&conv, &diagnose(agy_cache_main_calls(), true));
        let s = |t: &str| Some(t.to_string());
        let v = |n: &[&str]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(
            agy_cache_cards(&view),
            vec![
                ("TURN 1".into(), s("Cache hit 95.2% · 30k read / 32k input"), v(&[])),
                ("TURN 2".into(), s("Cache hit 95.5% · 149k read / 156k input"), v(&["Cache read drop · call 2 · 10000 fewer tokens · cause unknown"])),
                (
                    "TURN 3".into(),
                    s("Cache hit 0.0% · 0 read / 20k input"),
                    v(&["Cache read drop · call 1 · 29000 fewer tokens · after a model change", "Before call 1 · model changed from gemini-4-neon-low to gemini-3.8-flash-low"]),
                ),
                (
                    "TURN 4".into(),
                    s("Cache hit 50.5% · 27k read / 54k input"),
                    v(&["Before call 1 · model changed from gemini-3.8-flash-low to gemini-4-neon-high", "Cache read drop · call 3 · 25000 fewer tokens · cause unknown"]),
                ),
                ("AUTO".into(), s("Cache hit 0.0% · 0 read / 2k input"), v(&[])),
            ]
        );
        assert_eq!(
            view.notes,
            ["3 cache read drops of 10k tokens or more across 10 comparable call pairs. agy logs cache reads only (no writes, TTL or request settings): a drop's cause is unknown unless the model changed."]
        );
        assert!(view.cards.iter().all(|c| matches!(c, Card::Turn(t) if t.cache_notes.is_empty())), "no Claude rebuild");
    }

    /// No drop across compared pairs, nothing to compare, no call and a subagent's conversation
    /// each say so above the cards; the cards still show their reads. A call no card of the log
    /// shows (read after a favorite's copy) is told above them, with its turn.
    #[test]
    fn agy_cache_tells_no_drop_nothing_compared_no_call_and_a_subagent_apart() {
        use agent_session_core::agy::cache::{AgyCache, diagnose};

        let neon = Some("gemini-4-neon-high");
        let shown = |n: u32, cache: &AgyCache| {
            let conv = agy_cache_read(n);
            let mut view = build_agy(&conv, PROJECT, today());
            view.add_agy_cache(&conv, cache);
            view
        };
        let steady = shown(0x75, &diagnose(agy_calls(&[(1, 1, neon, 1_000, 0), (3, 1, neon, 500, 1_000), (5, 1, neon, 500, 1_500)]), true));
        assert_eq!(steady.notes, ["No cache read drops of 10k tokens or more across 2 comparable call pairs. agy logs cache reads only (no writes, TTL or request settings): cache causes and lifetimes are unknown."]);
        assert_eq!(agy_cache_cards(&steady), vec![("TURN 1".into(), Some("Cache hit 55.6% · 3k read / 5k input".into()), vec![])]);

        let single = shown(0x76, &diagnose(agy_calls(&[(1, 1, neon, 800, 0)]), true));
        assert_eq!(single.notes, ["Cache diagnostics unavailable: no comparable call pairs."]);
        assert_eq!(agy_cache_cards(&single), vec![("TURN 1".into(), Some("Cache hit 0.0% · 0 read / 800 input".into()), vec![])]);

        let none = shown(0x77, &AgyCache { main: true, calls: Vec::new() });
        assert_eq!(none.notes, ["Cache diagnostics unavailable: no indexed calls for this conversation."]);
        assert_eq!(agy_cache_cards(&none), vec![("TURN 1".into(), None, vec![])]);
        // an empty log keeps only its own note
        let empty = agy_read(0x34, None);
        let mut view = build_agy(&empty, PROJECT, today());
        view.add_agy_cache(&empty, &AgyCache { main: true, calls: Vec::new() });
        assert!(view.notes.is_empty() && view.empty_note.is_some());

        let flash = Some("gemini-3.8-flash-low");
        let child = shown(0x72, &diagnose(agy_calls(&[(1, 0, flash, 100, 50_000), (3, 0, flash, 100, 0)]), false));
        assert_eq!(child.notes, ["Cache read drops are compared in main conversations only: this is a subagent's."]);
        assert_eq!(agy_cache_cards(&child), vec![("AUTO".into(), Some("Cache hit 99.6% · 50k read / 50k input".into()), vec![])]);

        let mut calls = agy_cache_main_calls();
        calls.extend(agy_calls(&[(99, 4, flash, 10, 0)]));
        let later = shown(0x71, &diagnose(calls, true));
        assert_eq!(
            later.notes[1..],
            ["Turn 4 · Before conversation call 12 · model changed from gemini-4-neon-high to gemini-3.8-flash-low", "1 indexed call could not be placed on a turn card."]
        );
        assert_eq!(agy_cache_cards(&later)[4].1.as_deref(), Some("Cache hit 0.0% · 0 read / 2k input"), "the AUTO card keeps its own");

        // a conversation no agy log was read for (Claude's, Codex's, agy's history) gets nothing
        let claude = conv(vec![ConvItem::Turn(turn(Some(1), None, "prompt", Vec::new()))]);
        let mut view = build(&claude, PROJECT, today());
        view.add_agy_cache(&claude, &diagnose(agy_cache_main_calls(), true));
        assert!(view.notes.is_empty() && agy_cache_cards(&view).iter().all(|c| c.1.is_none()));
    }

    #[test]
    fn codex_cache_call_without_ordinal_keeps_turn_location_when_it_has_multiple_cards() {
        use agent_session_core::model::{CodexCall, CodexReading};

        let mut conv = conv(vec![
            ConvItem::Turn(turn(Some(1), None, "prompt", Vec::new())),
            ConvItem::Turn(turn(None, None, "", Vec::new())),
        ]);
        conv.codex = Some(CodexReading {
            turn_cards: BTreeMap::from([("turn-a".to_string(), vec![(2, 0), (5, 1)])]),
            ..Default::default()
        });
        let mut view = build(&conv, PROJECT, today());
        let mut call = CacheCall {
            call: CodexCall { turn_id: Some("turn-a".into()), turn_seq: Some(1), ..Default::default() },
            comparable: true,
            dropped: Some(10_100),
            context: Default::default(),
        };
        view.add_codex_cache(&conv, std::slice::from_ref(&call));
        assert!(view.notes.iter().any(|line| line.as_ref() == "Turn turn-a · Cache read drop · call 2 · 10100 fewer tokens · cause unknown"));
        assert!(view.cards.iter().all(|card| matches!(card, Card::Turn(card) if card.cache_read_notes.is_empty() && card.cache_read_stats.is_none())));

        let reading = conv.codex.as_mut().unwrap();
        call.call.ordinal = Some(6);
        assert_eq!(reading.card_for_call(&call.call), Some(1));
        call.call.ordinal = None;
        reading.turn_cards.get_mut("turn-a").unwrap().truncate(1);
        assert_eq!(reading.card_for_call(&call.call), Some(0));
    }

    pub fn at(month: u32, day: u32, h: u32, m: u32, s: u32) -> Option<i64> {
        Local.with_ymd_and_hms(2026, month, day, h, m, s).single().map(|t| t.timestamp_millis())
    }

    pub fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 10, 17).unwrap()
    }

    pub fn text(t: &str) -> Marked {
        Marked::new(t, usize::MAX, None)
    }

    pub fn marked(t: &str, needle: &str) -> Marked {
        Marked::new(t, usize::MAX, Some(&Matcher::regex(needle, false)))
    }

    pub fn turn(number: Option<u32>, ts: Option<i64>, prompt: &str, steps: Vec<Step>) -> Turn {
        Turn {
            number,
            origin: None,
            ts,
            prompt: text(prompt),
            attachments: Vec::new(),
            steps,
            reply: Some(Reply { ts, text: text("done") }),
            end: TurnEnd::Completed,
            cache_breaks: Vec::new(),
            duration_ms: None,
            last_ts: ts,
        }
    }

    pub fn tool(name: &str, arg: &str, result: Option<(&str, bool)>) -> Step {
        let result = result.map(|(out, is_error)| {
            let output = text(out);
            ToolResult { bytes: out.len(), lines: output.lines, output, is_error }
        });
        Step { ts: None, kind: StepKind::Tool(ToolCall { name: name.into(), arg: arg.into(), input: Vec::new(), result, record: false }) }
    }

    pub fn says(t: &str) -> Step {
        Step { ts: None, kind: StepKind::Text(text(t)) }
    }

    pub fn thinks(t: &str) -> Step {
        Step { ts: None, kind: StepKind::Thinking(text(t)) }
    }

    pub fn conv(items: Vec<ConvItem>) -> Conversation {
        Conversation { history_only: false, items, bytes: 0, skipped_lines: 0, codex: None, agy: None }
    }

    pub fn view_of(items: Vec<ConvItem>) -> ConversationView {
        build(&conv(items), PROJECT, today())
    }

    pub fn turn_card(view: &ConversationView, ix: usize) -> &TurnCard {
        let Card::Turn(card) = &view.cards[ix] else { panic!("card {ix} is not a turn") };
        card
    }

    pub fn lines(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n")
    }

    /// Not a behavior test: how long reading a real transcript, building its cards and the row
    /// table take. `ASM_BENCH_TRANSCRIPTS=<path>,<path> cargo test --release -p agent-session-manager
    /// real_transcript_timings -- --ignored --nocapture`; `ASM_BENCH_REGEX` reads with a search,
    /// `ASM_BENCH_PROJECT` is the project directory paths are shortened against, and
    /// `ASM_BENCH_DUMP=1` prints every card's strings.
    #[test]
    #[ignore]
    fn real_transcript_timings() {
        let paths = std::env::var("ASM_BENCH_TRANSCRIPTS").expect("ASM_BENCH_TRANSCRIPTS lists transcript paths");
        let matcher = std::env::var("ASM_BENCH_REGEX").ok().map(|re| Matcher::regex(&re, false));
        let project = std::env::var("ASM_BENCH_PROJECT").unwrap_or_default();
        let today = Local::now().date_naive();
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        for path in paths.split(',') {
            read_conversation(path.as_ref(), matcher.as_ref()).unwrap(); // page cache
            let mut runs = Vec::new();
            let mut view = ConversationView::default();
            for _ in 0..5 {
                let t = std::time::Instant::now();
                let conv = read_conversation(path.as_ref(), matcher.as_ref()).unwrap();
                let read = t.elapsed();
                let t = std::time::Instant::now();
                view = build(&conv, &project, today);
                let built = t.elapsed();
                let t = std::time::Instant::now();
                let closed = rows(&view, &HashSet::new());
                runs.push((ms(read), ms(built), ms(t.elapsed()), closed.len()));
            }
            let all: HashSet<usize> = (0..view.cards.len()).collect();
            let t = std::time::Instant::now();
            let open = rows(&view, &all).len();
            let open_ms = ms(t.elapsed());
            let steps: usize = view.cards.iter().map(|c| if let Card::Turn(t) = c { t.steps.len() } else { 0 }).sum();
            let mut sorted: Vec<f64> = runs.iter().map(|r| r.1 + r.2).collect();
            sorted.sort_by(f64::total_cmp);
            let name = std::path::Path::new(path).file_stem().unwrap().to_string_lossy();
            println!("{}: {} B, {} cards ({}), {} steps, {} hit places", &name[..8.min(name.len())], view.bytes, view.cards.len(), view.summary, steps, view.hits.len());
            println!("  read / build / rows(closed, {} rows) ms: {}", runs[0].3, runs.iter().map(|r| format!("{:.2}/{:.2}/{:.3}", r.0, r.1, r.2)).collect::<Vec<_>>().join("  "));
            println!("  build + rows median {:.2} ms; rows with every turn open: {open} rows in {open_ms:.3} ms", sorted[sorted.len() / 2]);
            if std::env::var_os("ASM_BENCH_DUMP").is_some() {
                dump(&view);
            }
        }
    }

    fn dump(view: &ConversationView) {
        for card in &view.cards {
            match card {
                Card::Compact(c) => println!("  ── {} · {}", c.label, c.summary_label),
                Card::Turn(t) => {
                    println!("  [{:?}] {} {} {} | {} | {} | {} | {}", t.status, t.label, t.origin, t.time, t.meta, t.errors, t.end_note, t.hits_fmt);
                    let prompt = t.prompt.short.as_ref();
                    println!("    prompt: {:?} {}", prompt.chars().take(100).collect::<String>(), t.prompt.more);
                    if !t.attachments.is_empty() {
                        println!("    attachments: {:?}", t.attachments);
                    }
                    if !t.stats.is_empty() {
                        println!("    stats: {}", t.stats);
                    }
                    for step in &t.steps {
                        println!("    {:>11} {:<12} {:<70} {} {}", step.time, step.label, step.summary.chars().take(70).collect::<String>(), step.meta, step.hits_fmt);
                        if let StepBody::Tool { output: Some(out), .. } = &step.body {
                            if !out.more.is_empty() {
                                println!("{:>30}{}", "", out.more);
                            }
                        }
                    }
                    match &t.tail {
                        Tail::Reply { time, text } => println!("    ASST {time}: {:?} {}", text.text.chars().take(80).collect::<String>(), text.more),
                        Tail::Interrupted { time } => println!("    {time} [Request interrupted by user]"),
                        Tail::ApiError { time, text } => println!("    {time} {:?}", text.text.chars().take(80).collect::<String>()),
                        Tail::Empty => {}
                    }
                }
            }
        }
    }

    #[test]
    fn the_summary_counts_turns_auto_segments_and_tool_calls() {
        let auto = Turn { origin: Some("task-notification".into()), ..turn(None, None, "Background command done", vec![tool("Bash", "ls", None)]) };
        let view = view_of(vec![
            ConvItem::Turn(turn(Some(1), None, "a", vec![tool("Read", "x", None), says("hm"), tool("Bash", "y", None)])),
            ConvItem::Turn(auto),
            ConvItem::Compact(Compaction { ts: None, summary: None }),
            ConvItem::Turn(turn(Some(2), None, "b", vec![])),
        ]);
        assert_eq!(view.summary, "2 turns · 1 auto · 3 tool calls");
        assert_eq!(view.cards.len(), 4, "one card per item, the divider included");

        let one = view_of(vec![ConvItem::Turn(turn(Some(1), None, "a", vec![tool("Read", "x", None)]))]);
        assert_eq!(one.summary, "1 turn · 1 tool call", "no auto part without AUTO cards");

        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/conversation.jsonl");
        let fixture = build(&read_conversation(path.as_ref(), None).unwrap(), PROJECT, today());
        assert_eq!(fixture.summary, "2 turns · 2 auto · 3 tool calls");
        assert!(fixture.bytes > 0);
    }

    #[test]
    fn a_turn_that_lost_the_cache_says_how_much_was_written_again_and_why() {
        use agent_session_core::model::{CacheBreak, CacheBreakCause};
        let lost = |written, cost_usd, cause| CacheBreak { ts: None, dropped: written, written, cost_usd, cause };
        let hour = 3_600_000;
        let t = Turn {
            cache_breaks: vec![
                lost(135_000, Some(1.08), CacheBreakCause::Idle { gap_ms: 7_800_000, ttl_ms: hour }),
                lost(22_000, Some(0.11), CacheBreakCause::Compaction),
                lost(80_000, None, CacheBreakCause::ModelSwitch { from: "claude-opus-4-7".into() }),
                lost(103_000, Some(0.82), CacheBreakCause::Unknown),
                lost(31_000, Some(0.16), CacheBreakCause::Idle { gap_ms: 610_000, ttl_ms: 300_000 }),
                lost(40_000, Some(0.32), CacheBreakCause::Idle { gap_ms: 76 * hour, ttl_ms: hour }),
            ],
            ..turn(Some(1), None, "go", vec![])
        };
        let view = view_of(vec![ConvItem::Turn(t), ConvItem::Turn(turn(Some(2), None, "more", vec![]))]);
        let notes: Vec<&str> = turn_card(&view, 0).cache_notes.iter().map(|n| n.as_ref()).collect();
        assert_eq!(
            notes,
            [
                "cache rebuilt · 135k written · $1.08 · idle 2h 10m, cache lasts 1h",
                "cache rebuilt · 22k written · $0.11 · after compaction",
                "cache rebuilt · 80k written · model changed from Opus 4.7",
                "cache rebuilt · 103k written · $0.82 · cause unknown",
                "cache rebuilt · 31k written · $0.16 · idle 10m, cache lasts 5m",
                "cache rebuilt · 40k written · $0.32 · idle 3d 4h, cache lasts 1h",
            ]
        );
        assert!(turn_card(&view, 1).cache_notes.is_empty());
        assert_eq!(view.summary, "2 turns · 0 tool calls · 6 cache rebuilds");
    }

    #[test]
    fn a_card_shows_steps_duration_errors_and_how_the_turn_ended() {
        let start = at(10, 17, 10, 24, 0);
        let done = Turn {
            duration_ms: Some(390_000),
            ..turn(Some(3), start, "go", vec![tool("Bash", "cargo test", Some(("boom", true))), says("fixing"), tool("Edit", "x.rs", Some(("ok", false)))])
        };
        let interrupted = Turn { end: TurnEnd::Interrupted { ts: at(10, 17, 10, 30, 0) }, reply: None, last_ts: at(10, 17, 10, 25, 2), ..turn(Some(4), at(10, 17, 10, 24, 0), "and", vec![tool("Read", "a", None)]) };
        let failed = Turn {
            end: TurnEnd::ApiError { ts: start, text: "API Error: 529 overloaded\nretry later\nthird line".into() },
            reply: None,
            last_ts: at(10, 17, 10, 24, 45),
            ..turn(Some(5), start, "try", vec![])
        };
        let silent = Turn { end: TurnEnd::NoReply, reply: None, last_ts: at(10, 17, 11, 36, 30), ..turn(Some(6), start, "go on", vec![thinks("hmm")]) };
        let auto = Turn { origin: Some("task-notification".into()), ..turn(None, start, "Background command “pnpm build” completed", vec![]) };
        let view = view_of(vec![ConvItem::Turn(done), ConvItem::Turn(interrupted), ConvItem::Turn(failed), ConvItem::Turn(silent), ConvItem::Turn(auto)]);

        let done = turn_card(&view, 0);
        assert_eq!((done.label.as_ref(), done.auto, done.origin.as_ref()), ("TURN 3", false, ""));
        assert_eq!((done.meta.as_ref(), done.errors.as_ref(), done.end_note.as_ref(), done.status), ("3 steps · 6m 30s", "1 error", "", Status::Ok));
        assert!(matches!(&done.tail, Tail::Reply { text, .. } if text.text == "done"));

        let interrupted = turn_card(&view, 1);
        assert_eq!((interrupted.meta.as_ref(), interrupted.end_note.as_ref(), interrupted.status), ("1 step · 1m 02s", "interrupted", Status::Failed), "no duration record: last_ts - ts");
        assert!(matches!(&interrupted.tail, Tail::Interrupted { time } if time == "10:30"));

        let failed = turn_card(&view, 2);
        assert_eq!((failed.meta.as_ref(), failed.errors.as_ref(), failed.end_note.as_ref(), failed.status), ("45s", "", "API error", Status::Failed));
        let Tail::ApiError { text, .. } = &failed.tail else { panic!("expected an API error tail") };
        assert_eq!((&text.text[..text.fold.unwrap()], text.more.as_ref()), ("API Error: 529 overloaded\nretry later", "Show all · 3 lines"));

        let silent = turn_card(&view, 3);
        assert_eq!((silent.meta.as_ref(), silent.end_note.as_ref(), silent.status), ("1 step · 1h 12m", "no reply", Status::Off));
        assert!(matches!(silent.tail, Tail::Empty));

        let auto = turn_card(&view, 4);
        assert_eq!((auto.label.as_ref(), auto.auto, auto.origin.as_ref()), ("AUTO", true, "task-notification"));
        assert_eq!((auto.meta.as_ref(), auto.stats.as_ref()), ("", ""), "no steps, no duration: nothing to say");
        assert!(auto.ticks.is_empty() && auto.steps.is_empty());
    }

    #[test]
    fn stats_list_tools_by_count_then_text_and_thinking() {
        let steps = vec![
            thinks("plan"),
            tool("Read", "a", None),
            tool("Bash", "x", None),
            tool("Edit", "a", None),
            says("next"),
            tool("Bash", "y", None),
            tool("Read", "b", None),
            tool("Bash", "z", None),
            tool("Edit", "b", None),
            says("done?"),
            tool("Grep", "q", None),
        ];
        let view = view_of(vec![ConvItem::Turn(turn(Some(1), None, "go", steps))]);
        assert_eq!(turn_card(&view, 0).stats, "Bash 3 · Edit 2 · Read 2 · Grep 1 · text 2 · thinking 1", "ties go by name");
    }

    #[test]
    fn ticks_follow_the_steps_and_mark_errors_and_hits() {
        let hit = Step {
            ts: None,
            kind: StepKind::Tool(ToolCall {
                name: "Grep".into(),
                arg: "api_usage".into(),
                input: vec![ToolLine { kind: ToolLineKind::Field("pattern".into()), text: Highlighted { text: "api_usage".into(), ranges: vec![0..9] } }],
                result: Some(ToolResult { output: marked("schema.sql: api_usage\ndb.rs: api_usage", "api_usage"), bytes: 37, lines: 2, is_error: false }),
                record: false,
            }),
        };
        let steps = vec![thinks("let me see"), tool("Read", "a", Some(("x", false))), tool("Bash", "b", Some(("no", true))), says("found it"), hit];
        let view = view_of(vec![ConvItem::Turn(turn(Some(1), None, "go", steps))]);
        let card = turn_card(&view, 0);
        let kinds: Vec<TickKind> = card.ticks.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, [TickKind::Thinking, TickKind::Tool, TickKind::Tool, TickKind::Text, TickKind::Tool]);
        assert_eq!(card.ticks.iter().map(|t| t.error).collect::<Vec<_>>(), [false, false, true, false, false]);
        assert_eq!(card.ticks.iter().map(|t| t.hit).collect::<Vec<_>>(), [false, false, false, false, true]);
        assert_eq!((card.steps[4].hits, card.steps[4].hits_fmt.as_ref()), (3, "3"), "input and output hits together");
        assert_eq!((card.hits, card.hits_fmt.as_ref()), (1, "1 hit"), "a card counts hit places, a step is one place");
        assert_eq!(view.hits, [HitPlace { item: 0, part: Part::Step(4) }]);
    }

    #[test]
    fn thinking_and_process_text_show_their_opening_and_thinking_its_length() {
        let long = format!("先看 toolbar.rs 里 Updated 下拉现在怎么建菜单\n{}", "再看 RangePreset 的边界。".repeat(60));
        let view = view_of(vec![ConvItem::Turn(turn(Some(1), at(10, 17, 10, 24, 0), "go", vec![thinks(&long), says("RangePreset 现在只有天数预设。")]))]);
        let card = turn_card(&view, 0);
        let thinking = &card.steps[0];
        assert_eq!((thinking.label.as_ref(), thinking.summary.as_ref()), ("thinking", "先看 toolbar.rs 里 Updated 下拉现在怎么建菜单…"));
        assert_eq!(thinking.meta, "1.2k chars");
        assert!(matches!(&thinking.body, StepBody::Thinking(f) if f.fold.is_none() && f.text.len() == long.len()), "open, a thinking shows whole");
        let text = &card.steps[1];
        assert_eq!((text.label.as_ref(), text.summary.as_ref(), text.meta.as_ref()), ("text", "RangePreset 现在只有天数预设。", ""));
        assert!(matches!(&text.body, StepBody::Text(f) if f.text == "RangePreset 现在只有天数预设。"));
    }

    #[test]
    fn a_tool_step_summarizes_its_argument_and_result() {
        let home = home_dir().to_string_lossy().into_owned();
        let deep = format!("{home}/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-component-0.6.1/src/date_picker.rs");
        let bash_out = lines(11) + &"x".repeat(562);
        let read_out = "a\n".repeat(212);
        let failed = lines(46);
        let grep = ToolCall {
            name: "Grep".into(),
            arg: format!("RangePreset {PROJECT}/crates/app/src"),
            input: vec![
                ToolLine { kind: ToolLineKind::Field("pattern".into()), text: Highlighted::plain("RangePreset") },
                ToolLine { kind: ToolLineKind::Field("path".into()), text: Highlighted::plain(format!("{PROJECT}/crates/app/src")) },
            ],
            result: None,
            record: false,
        };
        let bash = ToolCall {
            name: "Bash".into(),
            arg: "cargo test -p agent-session-manager".into(),
            input: vec![
                ToolLine { kind: ToolLineKind::Description, text: Highlighted::plain("Run the tests") },
                ToolLine { kind: ToolLineKind::Command, text: Highlighted { text: "cargo test -p agent-session-manager".into(), ranges: vec![0..5] } },
                ToolLine { kind: ToolLineKind::Field("timeout".into()), text: Highlighted::plain("60000") },
            ],
            result: None,
            record: false,
        };
        let steps = vec![
            Step { ts: None, kind: StepKind::Tool(bash) },
            tool("Bash", "cargo build", Some((&bash_out, false))),
            tool("Read", &format!("{PROJECT}/crates/app/src/toolbar.rs"), Some((&read_out, false))),
            tool("Read", &format!("{home}/notes/todo.md"), None),
            tool("Read", &deep, None),
            tool("Edit", &format!("{PROJECT}/crates/app/src/model.rs"), Some(("The file has been updated.", false))),
            tool("Bash", "cargo test -p agent-session-manager keyboard_tests", Some((&failed, true))),
            Step { ts: None, kind: StepKind::Tool(grep) },
            tool("Read", "/opt/elsewhere/file.txt", None),
            tool("Read", "/opt/homebrew/Cellar/python@3.13/3.13.1/Frameworks/Python.framework/Versions/3.13/lib/site.py", None),
        ];
        let view = view_of(vec![ConvItem::Turn(turn(Some(1), None, "go", steps))]);
        let card = turn_card(&view, 0);
        let row = |ix: usize| (card.steps[ix].label.as_ref(), card.steps[ix].summary.as_ref(), card.steps[ix].meta.as_ref());

        assert_eq!(row(0), ("Bash", "cargo test -p agent-session-manager", ""), "no result yet: nothing after the argument");
        let StepBody::Tool { input, output } = &card.steps[0].body else { panic!("expected a tool body") };
        let shown: Vec<&str> = input.iter().map(|l| l.text.as_ref()).collect();
        assert_eq!(shown, ["# Run the tests", "$ cargo test -p agent-session-manager", "timeout: 60000"]);
        assert_eq!(input.iter().map(|l| l.kind).collect::<Vec<_>>(), [InputKind::Description, InputKind::Command, InputKind::Field]);
        assert_eq!(&input[1].text[input[1].hits[0].clone()], "cargo", "hits move with the prefix");
        assert!(output.is_none());

        assert_eq!(row(1).2, "11 lines · 640 B");
        let StepBody::Tool { output: Some(out), .. } = &card.steps[1].body else { panic!("expected an output") };
        assert!(out.fold.is_none(), "11 lines fit in the output box");
        assert_eq!(row(2), ("Read", "crates/app/src/toolbar.rs", "212 lines"), "inside the project: relative; under 512 B: no size");
        assert_eq!(row(3).1, "~/notes/todo.md");
        assert_eq!(row(4).1, "~/.cargo/registry/…/gpui-component-0.6.1/src/date_picker.rs", "long paths keep both ends");
        assert_eq!(row(5).2, "ok");
        assert_eq!(row(6).2, "error · 46 lines");
        assert!(card.steps[6].error && !card.steps[5].error);
        let StepBody::Tool { output: Some(out), .. } = &card.steps[6].body else { panic!("expected an output") };
        assert_eq!((out.text[..out.fold.unwrap()].lines().count(), out.more.to_string()), (OUTPUT_LINES, format!("+ 34 more lines · {} B", failed.len())));
        assert_eq!(row(7).1, "RangePreset crates/app/src", "Grep: the path part is shortened too");
        assert_eq!(row(8).1, "/opt/elsewhere/file.txt");
        assert_eq!(row(9).1, "/opt/homebrew/Cellar/…/Versions/3.13/lib/site.py", "an absolute path keeps its root");
    }

    #[test]
    fn folding_counts_source_lines_and_caps_one_long_line() {
        let five = lines(5);
        let at = fold(&five, &[], 4, FOLD_CHARS).unwrap();
        assert_eq!(&five[..at], "line 1\nline 2\nline 3\nline 4");
        assert_eq!(fold(&lines(4), &[], 4, FOLD_CHARS), None);
        assert_eq!(fold(&format!("{}\n\n", lines(4)), &[], 4, FOLD_CHARS), None, "trailing blank lines are not worth a fold");

        let wide = "很长的一行".repeat(400);
        let at = fold(&wide, &[], 4, FOLD_CHARS).unwrap();
        assert_eq!(wide[..at].chars().count(), FOLD_CHARS, "one long line folds by characters, on a char boundary");
        assert_eq!(fold(&"x".repeat(FOLD_CHARS), &[], 4, FOLD_CHARS), None);

        let prompt = format!("{}\n{}", "a long first line that wraps on screen ".repeat(10), lines(17));
        let view = view_of(vec![ConvItem::Turn(Turn { reply: Some(Reply { ts: None, text: text(&lines(14)) }), ..turn(Some(1), None, &prompt, vec![]) })]);
        let card = turn_card(&view, 0);
        assert_eq!(card.prompt.text[..card.prompt.fold.unwrap()].lines().count(), PROMPT_LINES);
        assert_eq!(card.prompt.more, "Show all · 18 lines");
        let Tail::Reply { text: reply, .. } = &card.tail else { panic!("expected a reply") };
        assert_eq!((reply.text[..reply.fold.unwrap()].lines().count(), reply.more.as_ref()), (REPLY_LINES, "Show all · 14 lines"));

        let paragraphs = "one\ntwo\nthree\nfour\nfive\n\nsix\nseven";
        let view = view_of(vec![ConvItem::Turn(Turn { reply: Some(Reply { ts: None, text: text(paragraphs) }), ..turn(Some(1), None, "p", vec![]) })]);
        let Tail::Reply { text: reply, .. } = &turn_card(&view, 0).tail else { panic!("expected a reply") };
        assert_eq!(reply.short, "one\ntwo\nthree\nfour\nfive", "a fold after a blank line leaves no empty line above the link");
        assert_eq!(reply.text, paragraphs);

        let view = view_of(vec![ConvItem::Turn(turn(Some(1), None, &wide, vec![]))]);
        assert_eq!(turn_card(&view, 0).prompt.more, "Show all · 2.0k chars", "a fold by characters counts characters");
        let short = view_of(vec![ConvItem::Turn(turn(Some(1), None, "short", vec![]))]);
        assert_eq!((turn_card(&short, 0).prompt.fold, turn_card(&short, 0).prompt.more.as_ref()), (None, ""));
    }

    #[test]
    fn a_cut_text_promises_only_what_it_keeps_and_says_it_was_cut() {
        use agent_session_core::claude::conversation::{ENTRY_CHARS, RESULT_CHARS, tool_input_lines};

        // 320 lines of 50 characters: 16,319 in all, of which core keeps 3,000
        let long_output = (1..=320).map(|i| format!("line {i:03}: {}", "x".repeat(40))).collect::<Vec<_>>().join("\n");
        let output = Marked::new(&long_output, RESULT_CHARS, None);
        let kept_lines = output.text.lines().count();
        assert!(kept_lines < 320 && output.lines == 320);
        let result = ToolResult { bytes: long_output.len(), lines: output.lines, output, is_error: false };
        let cut_call = Step { ts: None, kind: StepKind::Tool(ToolCall { name: "Bash".into(), arg: "cat big.log".into(), input: Vec::new(), result: Some(result), record: false }) };
        let whole_call = tool("Bash", "cat small.log", Some((&lines(46), false)));
        // 500 lines of 49 characters: 24,999 in all, of which core keeps 20,000
        let long_prompt = (1..=500).map(|i| format!("{i:03} {}", "p".repeat(45))).collect::<Vec<_>>().join("\n");
        let prompt = Marked::new(&long_prompt, ENTRY_CHARS, None);
        let prompt_lines = prompt.text.lines().count();
        assert!(prompt_lines < 500 && prompt.lines == 500);
        let long_thinking = "t".repeat(ENTRY_CHARS + 500);
        let input = tool_input_lines(serde_json::json!({ "content": "c".repeat(5_000), "file_path": "/tmp/a" }).as_object().unwrap(), None);
        let edit = Step { ts: None, kind: StepKind::Tool(ToolCall { name: "Write".into(), arg: "/tmp/a".into(), input, result: None, record: false }) };
        let steps = vec![cut_call, whole_call, Step { ts: None, kind: StepKind::Thinking(Marked::new(&long_thinking, ENTRY_CHARS, None)) }, edit];
        let view = view_of(vec![ConvItem::Turn(Turn { prompt, ..turn(Some(1), None, "", steps) })]);
        let card = turn_card(&view, 0);

        let StepBody::Tool { output: Some(out), .. } = &card.steps[0].body else { panic!("expected an output") };
        let shown = out.short.lines().count();
        assert_eq!(shown, OUTPUT_LINES);
        assert_eq!(out.more.to_string(), format!("+ {} more lines · cut, 3,000 of 16,319 chars", kept_lines - shown), "the link counts the kept lines only");
        assert_eq!(out.cut, "cut · showing 3,000 of 16,319 chars", "and once open the output says it was cut");

        let StepBody::Tool { output: Some(out), .. } = &card.steps[1].body else { panic!("expected an output") };
        assert_eq!((out.more.to_string(), out.cut.as_ref()), (format!("+ 34 more lines · {} B", lines(46).len()), ""), "a whole output: as before, no note");

        assert_eq!(card.prompt.more.to_string(), format!("Show {prompt_lines} lines · cut, 20,000 of 24,999 chars"), "no \"Show all\" for a cut prompt");
        assert_eq!(card.prompt.cut, "cut · showing 20,000 of 24,999 chars");
        let StepBody::Thinking(thinking) = &card.steps[2].body else { panic!("expected a thinking") };
        assert_eq!((thinking.fold, thinking.cut.as_ref()), (None, "cut · showing 20,000 of 20,500 chars"), "shown whole, still says it was cut");

        let StepBody::Tool { input, .. } = &card.steps[3].body else { panic!("expected a tool") };
        assert_eq!(input[0].cut, "cut · showing 2,000 chars", "an input field cut by core says so");
        assert_eq!(input[1].cut, "", "a short field does not");
    }

    const NOTIFICATION: &str = "<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>toolu_1</tool-use-id>\n<output-file>/tmp/b1.output</output-file>\n<status>killed</status>\n<summary>Background command \"Watch the agent\" was stopped because the system is running low on memory</summary>\n</task-notification>\nRead the output file to retrieve the result: /tmp/b1.output";

    fn notification(prompt: Marked) -> Turn {
        Turn { origin: Some("task-notification".into()), prompt, ..turn(None, None, "", vec![]) }
    }

    #[test]
    fn a_task_notification_shows_its_summary_and_status_until_opened() {
        let view = view_of(vec![ConvItem::Turn(notification(text(NOTIFICATION)))]);
        let prompt = &turn_card(&view, 0).prompt;
        assert_eq!(prompt.short, "Background command \"Watch the agent\" was stopped because the system is running low on memory · killed");
        assert_eq!((prompt.fold.is_some(), prompt.more.as_ref()), (true, "Show all · 8 lines"), "the tags are a Show all away");
        assert_eq!(prompt.text, NOTIFICATION, "opened, the message shows as it came");

        let completed = NOTIFICATION.replace("<status>killed</status>", "<status>completed</status>").replace("was stopped because the system is running low on memory", "completed (exit code 0)");
        let view = view_of(vec![ConvItem::Turn(notification(text(&completed)))]);
        assert_eq!(turn_card(&view, 0).prompt.short, "Background command \"Watch the agent\" completed (exit code 0)", "a status the summary already says is not repeated");

        let view = view_of(vec![ConvItem::Turn(notification(marked(NOTIFICATION, "Watch")))]);
        let prompt = &turn_card(&view, 0).prompt;
        assert_eq!(&prompt.short[prompt.short_hits[0].clone()], "Watch", "a hit in the summary is marked in it");
        assert_eq!(&prompt.text[prompt.hits[0].clone()], "Watch", "and in the message once opened");

        let view = view_of(vec![ConvItem::Turn(notification(marked(NOTIFICATION, "toolu_1")))]);
        let prompt = &turn_card(&view, 0).prompt;
        assert_eq!((prompt.fold, prompt.short.as_ref()), (None, NOTIFICATION), "a hit outside the summary shows the message whole");

        let human = Turn { prompt: text(NOTIFICATION), ..turn(Some(1), None, "", vec![]) };
        let peer = Turn { origin: Some("peer".into()), ..notification(text(NOTIFICATION)) };
        let view = view_of(vec![ConvItem::Turn(human), ConvItem::Turn(peer)]);
        assert!(turn_card(&view, 0).prompt.short.starts_with("<task-notification>"), "only task notifications get a gist");
        assert!(turn_card(&view, 1).prompt.short.starts_with("<task-notification>"));
    }

    #[test]
    fn a_text_shown_whole_drops_its_trailing_blank_lines() {
        let steps = vec![thinks("先对齐方案的效果。\n\n"), says("ok\n\n\n")];
        let view = view_of(vec![ConvItem::Turn(Turn { reply: Some(Reply { ts: None, text: text("done\n  \n") }), ..turn(Some(1), None, "go\n\n", steps) })]);
        let card = turn_card(&view, 0);
        assert_eq!((card.prompt.text.as_ref(), card.prompt.short.as_ref()), ("go", "go"));
        let StepBody::Thinking(thinking) = &card.steps[0].body else { panic!("expected a thinking") };
        assert_eq!(thinking.text, "先对齐方案的效果。", "no empty lines at the bottom of the open box");
        let StepBody::Text(said) = &card.steps[1].body else { panic!("expected process text") };
        assert_eq!(said.text, "ok");
        assert!(matches!(&card.tail, Tail::Reply { text, .. } if text.text == "done"));

        let view = view_of(vec![ConvItem::Turn(Turn { prompt: marked("a\n\n", "\\n+"), ..turn(Some(1), None, "", vec![]) })]);
        let prompt = &turn_card(&view, 0).prompt;
        assert_eq!((prompt.text.as_ref(), &prompt.text[prompt.hits[0].clone()]), ("a\n\n", "\n\n"), "blank lines a hit marks stay");
    }

    #[test]
    fn mcp_tools_go_by_their_own_name_and_long_names_stay_whole() {
        let steps = vec![
            tool("mcp__cua-computer-use__get_window_state", "", Some(("{}", false))),
            tool("mcp__cua-computer-use__get_window_state", "", None),
            tool("mcp__cua-computer-use__click", "", None),
            tool("ListAgents", "", None),
            tool("Bash", "ls", None),
        ];
        let view = view_of(vec![ConvItem::Turn(turn(Some(1), None, "go", steps))]);
        let card = turn_card(&view, 0);
        let names: Vec<(&str, &str)> = card.steps.iter().map(|s| (s.label.as_ref(), s.full_name.as_ref())).collect();
        assert_eq!(
            names,
            [
                ("get_window_state", "mcp__cua-computer-use__get_window_state"),
                ("get_window_state", "mcp__cua-computer-use__get_window_state"),
                ("click", "mcp__cua-computer-use__click"),
                ("ListAgents", ""),
                ("Bash", ""),
            ],
            "the row shows the tool, the open step the full name"
        );
        assert_eq!(card.stats, "get_window_state 2 · Bash 1 · ListAgents 1 · click 1");
    }

    #[test]
    fn a_hit_inside_a_fold_opens_it() {
        let ten = lines(10);
        let late = ten.find("line 9").unwrap();
        assert_eq!(fold(&ten, &[late..late + 6], 6, FOLD_CHARS), None, "a hit past the fold shows the whole text");
        assert!(fold(&ten, &[0..6], 6, FOLD_CHARS).is_some(), "a hit inside the folded view keeps the fold");

        let reply = marked(&lines(10), "line 9");
        let output = marked(&lines(40), "line 30");
        let call = ToolCall { name: "Bash".into(), arg: "x".into(), input: Vec::new(), result: Some(ToolResult { output, bytes: 300, lines: 40, is_error: false }), record: false };
        let view = view_of(vec![ConvItem::Turn(Turn {
            reply: Some(Reply { ts: None, text: reply }),
            prompt: marked(&lines(8), "line 8"),
            ..turn(Some(1), None, "", vec![Step { ts: None, kind: StepKind::Tool(call) }])
        })]);
        let card = turn_card(&view, 0);
        assert_eq!((card.prompt.fold, card.prompt.more.as_ref()), (None, ""));
        assert!(matches!(&card.tail, Tail::Reply { text, .. } if text.fold.is_none()));
        assert!(matches!(&card.steps[0].body, StepBody::Tool { output: Some(out), .. } if out.fold.is_none() && out.more.is_empty()));
    }

    #[test]
    fn times_carry_the_date_when_the_day_changes() {
        let mut first = turn(Some(7), at(10, 17, 21, 40, 0), "a", vec![Step { ts: at(10, 17, 21, 41, 0), kind: StepKind::Text(text("x")) }]);
        first.reply = Some(Reply { ts: at(10, 17, 21, 49, 0), text: text("y") });
        let items = vec![
            ConvItem::Turn(first),
            ConvItem::Compact(Compaction { ts: at(10, 17, 22, 5, 0), summary: Some(text(&"s".repeat(9_800))) }),
            ConvItem::Turn(turn(None, at(10, 17, 22, 6, 0), "auto", vec![])),
            ConvItem::Turn(turn(Some(8), None, "no time", vec![])),
            ConvItem::Turn(turn(Some(9), at(10, 18, 9, 2, 0), "next day", vec![Step { ts: at(10, 18, 9, 3, 0), kind: StepKind::Text(text("z")) }])),
        ];
        let label = |view: &ConversationView, ix: usize| match &view.cards[ix] {
            Card::Turn(t) => t.time.to_string(),
            Card::Compact(c) => c.label.to_string(),
        };

        let view = build(&conv(items), PROJECT, NaiveDate::from_ymd_opt(2026, 10, 18).unwrap());
        assert_eq!(label(&view, 0), "10-17 21:40", "the first card is not from today");
        assert_eq!(label(&view, 1), "context compacted · 22:05");
        assert_eq!(label(&view, 2), "22:06");
        assert_eq!(label(&view, 3), "");
        assert_eq!(label(&view, 4), "10-18 09:02");
        let first = turn_card(&view, 0);
        assert_eq!(first.steps[0].time, "21:41", "steps and replies only say the time on their card's day");
        assert!(matches!(&first.tail, Tail::Reply { time, .. } if time == "21:49"));
        assert_eq!(turn_card(&view, 4).steps[0].time, "09:03");
        let Card::Compact(compact) = &view.cards[1] else { panic!("expected the divider") };
        assert_eq!(compact.summary_label, "summary · 9.8k chars");

        let items = vec![ConvItem::Turn(turn(Some(1), at(10, 17, 21, 40, 0), "a", vec![]))];
        assert_eq!(label(&build(&conv(items), PROJECT, today()), 0), "21:40", "today's first card has no date");
    }

    #[test]
    fn attachments_are_labeled_with_their_kind_and_size() {
        let pasted = Turn {
            attachments: vec![Attachment { kind: "image".into(), bytes: 1_258_291 }, Attachment { kind: "document".into(), bytes: 880_640 }],
            ..turn(Some(1), None, "see the screenshot", vec![])
        };
        let view = view_of(vec![ConvItem::Turn(pasted)]);
        assert_eq!(turn_card(&view, 0).attachments, ["image · 1.2 MB", "document · 860 KB"]);
    }

    /// What each segment shows, and whether it is a code block.
    fn shown<'a>(text: &'a str, segments: &[Segment]) -> Vec<(&'a str, bool)> {
        segments
            .iter()
            .map(|s| match s {
                Segment::Text { range, .. } => (&text[range.clone()], false),
                Segment::Code { range } => (&text[range.clone()], true),
            })
            .collect()
    }

    fn inline_code<'a>(text: &'a str, segments: &[Segment]) -> Vec<&'a str> {
        segments.iter().flat_map(|s| match s {
            Segment::Text { inline_code, .. } => inline_code.iter().map(|r| &text[r.clone()]).collect(),
            Segment::Code { .. } => Vec::new(),
        }).collect()
    }

    #[test]
    fn fenced_code_becomes_a_code_segment_and_an_unclosed_fence_runs_to_the_end() {
        let reply = "预设现在是：\n\n```rust\npub enum RangePreset {\n    Today,\n}\n```\n\n已修。";
        assert_eq!(
            shown(reply, &segments(reply)),
            [("预设现在是：", false), ("pub enum RangePreset {\n    Today,\n}", true), ("已修。", false)],
            "the fences and the blank lines around the block are its edges, not text"
        );
        let open = "看这个：\n```\nfn a() {}\nfn b() {}";
        assert_eq!(shown(open, &segments(open)), [("看这个：", false), ("fn a() {}\nfn b() {}", true)], "never closed: code to the end");

        let listed = "1. step\n   ```\n   cargo test\n   ```\n2. done";
        assert_eq!(shown(listed, &segments(listed)), [("1. step", false), ("   cargo test", true), ("2. done", false)], "indented fences count");
        let nested = "````\n```\ninner\n```\n````";
        assert_eq!(shown(nested, &segments(nested)), [("```\ninner\n```", true)], "a closing fence has at least as many backticks");
        let empty = "```\n```\nafter";
        assert_eq!(shown(empty, &segments(empty)), [("", true), ("after", false)]);

        let not_fences = "a ```b``` c\n```x```\nend";
        assert_eq!(segments(not_fences), [Segment::Text { range: 0..not_fences.len(), inline_code: Vec::new() }], "backticks in a line, or after a fence's backticks, open nothing");
        assert_eq!(segments("plain\ntext"), [Segment::Text { range: 0..10, inline_code: Vec::new() }], "a text without code is one segment, all of it");
        assert_eq!(segments(""), []);
    }

    #[test]
    fn inline_code_is_found_in_text_segments_only() {
        let source = "改 `fmt_usd`，再跑 `make parity`：\n```\nlet a = `not inline`;\n```\n`human_size` 也换掉；`` 不算，`跨\n行` 也不算";
        let segs = segments(source);
        assert_eq!(shown(source, &segs).iter().map(|s| s.1).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(inline_code(source, &segs), ["`fmt_usd`", "`make parity`", "`human_size`"], "with their backticks; none in the block, none across lines, `` opens nothing");

        let view = view_of(vec![ConvItem::Turn(Turn { reply: Some(Reply { ts: None, text: text("用 `asm cost` 看") }), ..turn(Some(1), None, "跑 `make test`", vec![says("先看 `parse.rs`")]) })]);
        let card = turn_card(&view, 0);
        let Tail::Reply { text: reply, .. } = &card.tail else { panic!("expected a reply") };
        assert_eq!(inline_code(&reply.text, &reply.segments), ["`asm cost`"]);
        assert_eq!(inline_code(&card.prompt.text, &card.prompt.segments), ["`make test`"]);
        let StepBody::Text(said) = &card.steps[0].body else { panic!("expected process text") };
        assert_eq!(inline_code(&said.text, &said.segments), ["`parse.rs`"]);

        let output = tool("Bash", "x", Some(("```\nnot a block\n```", false)));
        let view = view_of(vec![ConvItem::Turn(turn(Some(1), None, "go", vec![output, thinks("`plain`")]))]);
        let card = turn_card(&view, 0);
        assert!(matches!(&card.steps[0].body, StepBody::Tool { output: Some(out), .. } if out.segments.is_empty()), "tool output is shown as it is");
        assert!(matches!(&card.steps[1].body, StepBody::Thinking(t) if t.segments.is_empty()), "and so is a thinking");
    }

    #[test]
    fn folding_counts_lines_across_segments_and_does_not_cut_inside_a_code_block() {
        let reply = |t: &str| {
            let view = view_of(vec![ConvItem::Turn(Turn { reply: Some(Reply { ts: None, text: text(t) }), ..turn(Some(1), None, "p", vec![]) })]);
            let Card::Turn(card) = view.cards.into_iter().next().unwrap() else { panic!("expected a turn") };
            let Tail::Reply { text, .. } = card.tail else { panic!("expected a reply") };
            text
        };

        // the fence lines count: the 6th line ends inside the block
        let cut = reply("a\nb\n```\nc1\nc2\nc3\nc4\n```\nafter");
        assert_eq!(cut.short, "a\nb", "the fold moves back to before the block");
        assert_eq!(shown(&cut.short, &cut.short_segments), [("a\nb", false)]);
        assert_eq!(cut.more, "Show all · 9 lines");
        assert_eq!(shown(&cut.text, &cut.segments), [("a\nb", false), ("c1\nc2\nc3\nc4", true), ("after", false)], "opened, it shows whole");

        let after = reply("```\nx\n```\nl1\nl2\nl3\nl4\nl5");
        assert_eq!(shown(&after.short, &after.short_segments), [("x", true), ("l1\nl2\nl3", false)], "a block before the fold is shown whole, its lines counted");

        let hit = view_of(vec![ConvItem::Turn(Turn { reply: Some(Reply { ts: None, text: marked("a\nb\n```\nc1\nc2\nc3\nc4\n```\nafter", "c1") }), ..turn(Some(1), None, "p", vec![]) })]);
        assert!(matches!(&turn_card(&hit, 0).tail, Tail::Reply { text, .. } if text.fold.is_none()), "a hit in the block is past the moved fold: shown whole");

        // nothing before the block to fold to: the folded view shows its first lines, as a block
        let pasted = view_of(vec![ConvItem::Turn(turn(Some(1), None, "```\n1\n2\n3\n4\n5\n```\nwhy does this fail?", vec![]))]);
        let prompt = &turn_card(&pasted, 0).prompt;
        assert_eq!(shown(&prompt.short, &prompt.short_segments), [("1\n2\n3", true)]);
        assert_eq!(prompt.more, "Show all · 8 lines");

        let wide = format!("intro\n```\n{}\n```", "x".repeat(2000));
        assert_eq!(fold_code(&wide, &[], REPLY_LINES, FOLD_CHARS), Some("intro\n".len()), "a fold by characters moves back too, to the fence line");
        assert_eq!(fold(&wide, &[], REPLY_LINES, FOLD_CHARS).map(|at| at > 5), Some(true), "plain texts fold where they are");
    }

    #[test]
    fn inline_code_and_hits_combine_into_runs_with_the_hit_on_top() {
        let text = "把 `fmt_usd` 换成 `human_size`，见 api_usage";
        let Segment::Text { inline_code, .. } = &segments(text)[0] else { panic!("one text segment") };
        let find = |s: &str| text.find(s).map(|at| at..at + s.len()).unwrap();
        let hits = [find("usd` 换"), find("human"), find("api_usage")];
        let runs = text_runs(inline_code, &hits);
        assert!(runs.iter().all(|(r, _)| text.is_char_boundary(r.start) && text.is_char_boundary(r.end)), "every cut on a char boundary");
        assert!(runs.windows(2).all(|w| w[0].0.end <= w[1].0.start), "in order, not overlapping");
        let style = |code, backtick, hit| RunStyle { code, backtick, hit };
        let got: Vec<(&str, RunStyle)> = runs.iter().map(|(r, s)| (&text[r.clone()], *s)).collect();
        assert_eq!(
            got,
            [
                ("`", style(true, true, false)),
                ("fmt_", style(true, false, false)),
                ("usd", style(true, false, true)),
                ("`", style(true, true, true)),
                (" 换", style(false, false, true)),
                ("`", style(true, true, false)),
                ("human", style(true, false, true)),
                ("_size", style(true, false, false)),
                ("`", style(true, true, false)),
                ("api_usage", style(false, false, true)),
            ],
            "plain text without a hit has no run; a hit inside code keeps the code's font, its mark goes on top"
        );
        assert_eq!(text_runs(&[], &[]), []);
    }

    #[test]
    fn a_history_session_is_one_prompt_only_card_per_prompt() {
        let prompt = |n: u32, ts, t: &str| Turn { reply: None, end: TurnEnd::NoReply, ..turn(Some(n), ts, t, vec![]) };
        let history = Conversation {
            history_only: true,
            items: vec![ConvItem::Turn(prompt(1, at(10, 17, 10, 29, 0), "部署前检查一下 nginx 配置")), ConvItem::Turn(prompt(2, at(10, 17, 10, 35, 0), "改到 50m"))],
            bytes: 0,
            skipped_lines: 0,
            codex: None,
            agy: None,
        };
        let view = build(&history, PROJECT, today());
        assert!(view.history);
        assert_eq!(view.summary, "2 prompts from history.jsonl");
        let card = turn_card(&view, 1);
        assert_eq!((card.label.as_ref(), card.time.as_ref()), ("TURN 2", "10:35"));
        assert!(card.prompt_only, "no lamp, no ticks, no tail");
        assert_eq!(card.end_note, "", "a prompt kept in history.jsonl is not a turn without a reply");
        assert_eq!(rows(&view, &HashSet::new()), [Row::Head(0), Row::Head(1)], "a prompt-only card is its head");

        let one = Conversation { history_only: true, items: vec![ConvItem::Turn(prompt(1, None, "x"))], bytes: 0, skipped_lines: 0, codex: None, agy: None };
        assert_eq!(build(&one, PROJECT, today()).summary, "1 prompt from history.jsonl");
        assert!(!view_of(vec![ConvItem::Turn(prompt(1, None, "x"))]).history, "a transcript's turn without a reply is a normal card");
        assert!(!turn_card(&view_of(vec![ConvItem::Turn(prompt(1, None, "x"))]), 0).prompt_only);
    }

    #[test]
    fn a_closed_turn_is_a_head_and_a_tail_and_an_open_turn_lists_its_steps_between() {
        let view = view_of(vec![
            ConvItem::Turn(turn(Some(1), None, "a", vec![tool("Read", "x", None), says("y")])),
            ConvItem::Compact(Compaction { ts: None, summary: None }),
            ConvItem::Turn(turn(Some(2), None, "b", vec![])),
        ]);
        assert_eq!(rows(&view, &HashSet::new()), [Row::Head(0), Row::Tail(0), Row::Compact(1), Row::Head(2), Row::Tail(2)]);
        assert_eq!(
            rows(&view, &HashSet::from([0, 2])),
            [Row::Head(0), Row::Step(0, 0), Row::Step(0, 1), Row::Tail(0), Row::Compact(1), Row::Head(2), Row::Tail(2)],
            "a turn without steps has nothing to open"
        );
        assert_eq!(card_rows(0, &view.cards[0], true), [Row::Head(0), Row::Step(0, 0), Row::Step(0, 1), Row::Tail(0)], "what a splice puts in");
        let open = rows(&view, &HashSet::from([0]));
        assert_eq!(row_of(&open, &HitPlace { item: 0, part: Part::Step(1) }), Some(2));
        assert_eq!(row_of(&open, &HitPlace { item: 0, part: Part::Reply }), Some(3));
        assert_eq!(row_of(&rows(&view, &HashSet::new()), &HitPlace { item: 0, part: Part::Step(1) }), Some(0), "a closed turn's steps are under its head");
        assert_eq!(row_of(&open, &HitPlace { item: 1, part: Part::Summary }), Some(4));
    }
    #[test]
    fn cache_notes_describe_new_causes_without_guessing_the_server_reason() {
        for (cause, suffix) in [
            (CacheBreakCause::EffortChange { from: "high".into(), to: "xhigh".into() }, "effort changed from high to xhigh"),
            (CacheBreakCause::FastMode { on: true }, "fast mode turned on"),
            (CacheBreakCause::FastMode { on: false }, "fast mode turned off"),
            (CacheBreakCause::RequestSettings { sign_in: true }, "sign-in changed (subscription / API key)"),
            (CacheBreakCause::RequestSettings { sign_in: false }, "request settings changed"),
            (CacheBreakCause::SystemOrTools, "system prompt or tools changed"),
            (CacheBreakCause::EarlierMessages, "earlier messages changed"),
            (CacheBreakCause::RequestUnchanged, "cache missed, request unchanged"),
        ] {
            let b = CacheBreak { ts: None, dropped: 50_000, written: 40_000, cost_usd: Some(0.32), cause };
            assert_eq!(cache_note(&b).as_ref(), format!("cache rebuilt · 40k written · $0.32 · {suffix}"));
        }
    }

}

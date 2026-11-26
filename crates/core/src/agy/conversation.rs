//! An agy conversation, read from its log (`agy::transcript`): the cards the detail panel shows
//! (`Conversation`) and the compact export (`TranscriptExport`), both from one assembly of the
//! log's lines, so they show the same turns and texts as the index's rows
//! (`index::agy_transcript`). Rules in `kb/docs/agy-session-data-format.md` §6.
//!
//! - Every `USER_INPUT` opens a numbered turn (an empty one too: the index has a `prompt` row
//!   for it, so the turns are its prompt rows).
//! - A `PLANNER_RESPONSE`'s thinking, then its text, then a step for each tool call. Its text is
//!   the turn's reply when it calls no tool and nothing follows it in the card; else a step.
//! - A `GENERIC` is the result of the oldest call still waiting (`transcript::Pending`); one no
//!   call waits for is a step of its own.
//! - A `SYSTEM_MESSAGE` while the agent works is a step of the card; otherwise (before the first
//!   input, between turns) it opens an automatic card with its text, which the agent answers.
//! - An `ERROR_MESSAGE` is an error step (between turns, in an automatic card of its own); the
//!   card's last record, it is the card's end (an API error box). One agy retried stays a step,
//!   also when the retry's reply is text alone. A record of a type this version does not know is
//!   a step named by its type.
//! - The last card is still running when the agent was left working: its calls had no answer
//!   after them.
//!
//! A regex scan of the log (`search::agy`) searches the texts of the same assembly
//! (`search_pieces`), whose role and label (`input_label`, `output_label`) are the ones the cards'
//! marks are scoped by (`read_conversation_scoped`).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use super::AgyDir;
use super::transcript::{Line, LineKind, Pending, ToolCallRecord, complete_lines, tool_arg, written_file};
use crate::claude::conversation::{ENTRY_CHARS, INPUT_FIELD_CHARS, RESULT_CHARS};
use crate::model::{
    AgyReading, ConvItem, Conversation, HistoryPrompt, HitPlace, Marked, Part, Provider, Reply, Step, StepKind, ToolCall, ToolResult,
    TranscriptExport, Turn, TurnEnd, Unreadable,
};
use crate::search::regex::{MatchRole, ToolLine, ToolLineKind, stringify};
use crate::search::sessions::Kind;
use crate::search::{Highlighted, Matcher};
use crate::transcript::{TranscriptOptions, reading::Reader};

/// The step of a `SYSTEM_MESSAGE` that came while the agent worked.
pub const SYSTEM_STEP: &str = "system message";
/// The step of an `ERROR_MESSAGE` (agy retried the call, or the turn ended on it).
pub const ERROR_STEP: &str = "API error";
/// The step of a `GENERIC` no call was waiting for.
pub const RESULT_STEP: &str = "tool result";
/// The origin of an automatic card a `SYSTEM_MESSAGE` opened.
pub const SYSTEM_ORIGIN: &str = "system message";
/// The origin of an automatic card opened by another record outside a turn.
pub const AUTO_ORIGIN: &str = "automatic";

/// Read the conversation in the log at `path`, its hits of `matcher` marked.
pub fn read_conversation(path: &Path, matcher: Option<&Matcher>) -> Result<Conversation, Unreadable> {
    let bytes = read_log(path)?;
    Ok(build_conversation(&assemble(&bytes), Marks { matcher, accepts: None }))
}

/// The same cards, the marks restricted to text the caller's search options accept (it sees the
/// role, a label, the whole text: `MatchRole::Tool` with `tool_use:<name>` for a call's input
/// and `tool_result` for its output, `MatchRole::User` for prompts and system messages,
/// `MatchRole::Assistant` with `thinking` or nothing).
pub fn read_conversation_scoped(
    path: &Path, matcher: &Matcher, accepts: &dyn Fn(MatchRole, &str, &str) -> bool,
) -> Result<Conversation, Unreadable> {
    let bytes = read_log(path)?;
    Ok(build_conversation(&assemble(&bytes), Marks { matcher: Some(matcher), accepts: Some(accepts) }))
}

/// The compact export of the log at `path`, of conversation `id` (`transcript::read_transcript`'s
/// format).
pub fn read_transcript(path: &Path, id: &str) -> Result<TranscriptExport, Unreadable> {
    let bytes = read_log(path)?;
    Ok(render_transcript(id, &assemble(&bytes)))
}

/// The same numbered conversation as the details and search, with the CLI's reading options.
pub fn read_transcript_with(path: &Path, id: &str, opts: &TranscriptOptions) -> anyhow::Result<TranscriptExport> {
    if opts.is_full() {
        return read_transcript(path, id).map_err(|e| anyhow::anyhow!("{}", e.reason_for(Provider::Agy)));
    }
    let bytes = read_log(path).map_err(|e| anyhow::anyhow!("{}", e.reason_for(Provider::Agy)))?;
    let assembled = assemble(&bytes);
    let mut reader = Reader::new(opts);
    for card in assembled.cards {
        reader.observe_time(card.last_ts.or(card.ts));
        let answered = card.answered();
        if card.number.is_some() {
            reader.start(card.ts, card.prompt, Vec::new());
        } else {
            if !card.prompt.is_empty() || !card.steps.is_empty() || card.reply.is_some() {
                reader.start_automatic(card.ts);
            }
            if !card.prompt.is_empty() {
                reader.push_other(card.prompt);
            }
        }
        for step in card.steps {
            match step.kind {
                CardStepKind::Text(text) => reader.codex_text(text, false),
                CardStepKind::Thinking(text) => reader.codex_text(text, true),
                CardStepKind::Tool(tool) => {
                    if !tool.call && tool.role == MatchRole::User {
                        if let Some(output) = tool.output {
                            reader.push_other(output);
                        }
                    } else {
                        let input = tool_input_text(&tool.input);
                        let output = tool.output.map(|text| (text, tool.failed));
                        reader.push_tool(tool.name, (!input.is_empty()).then_some(input), output, tool.call);
                    }
                }
            }
        }
        if let Some((_, _, text)) = card.reply {
            reader.codex_reply(Some(text));
        } else if answered {
            reader.codex_reply(None);
        }
    }
    reader.export(id, assembled.skipped)
}

/// One searchable item of an agy log for `asm search` (`search::agy_sessions`), in reading order.
pub(crate) struct SessionItem<'a> {
    pub kind: Kind,
    pub tool: Option<&'a str>,
    pub turn: Option<u32>,
    pub ts: Option<i64>,
    pub offset: u64,
    pub sub: u32,
    pub text: Cow<'a, str>,
}

/// Walk the same card assembly as `read_conversation` and `search_pieces`, emitting every
/// searchable CLI item (`prompt`, `reply`, `thinking`, `tool-input`, `tool-output`, `other`)
/// with its turn number, byte offset, and text. Returns the total number of numbered turns.
pub(crate) fn session_items(bytes: &[u8], each: &mut dyn FnMut(SessionItem<'_>)) -> u32 {
    let assembled = assemble(bytes);
    let mut current_turn: Option<u32> = None;
    let mut turns = 0u32;
    for card in &assembled.cards {
        if let Some(n) = card.number {
            current_turn = Some(n);
            turns = n;
        }
        if !card.prompt.is_empty() {
            let kind = if card.number.is_some() { Kind::Prompt } else { Kind::Other };
            each(SessionItem { kind, tool: None, turn: current_turn, ts: card.ts, offset: card.offset, sub: 0, text: Cow::Borrowed(&card.prompt) });
        }
        let mut last_offset = None;
        let mut sub_at_offset = 0u32;
        for step in &card.steps {
            if last_offset == Some(step.offset) {
                sub_at_offset += 1;
            } else {
                last_offset = Some(step.offset);
                sub_at_offset = 0;
            }
            match &step.kind {
                CardStepKind::Text(t) if !t.is_empty() => {
                    each(SessionItem { kind: Kind::Reply, tool: None, turn: current_turn, ts: step.ts, offset: step.offset, sub: 0, text: Cow::Borrowed(t) });
                }
                CardStepKind::Thinking(t) if !t.is_empty() => {
                    each(SessionItem { kind: Kind::Thinking, tool: None, turn: current_turn, ts: step.ts, offset: step.offset, sub: 0, text: Cow::Borrowed(t) });
                }
                CardStepKind::Tool(tool) => {
                    if !tool.call && tool.role == MatchRole::User {
                        if let Some(output) = &tool.output && !output.is_empty() {
                            each(SessionItem { kind: Kind::Other, tool: None, turn: current_turn, ts: step.ts, offset: step.offset, sub: 0, text: Cow::Borrowed(output) });
                        }
                    } else {
                        let input = tool_input_text(&tool.input);
                        if !input.is_empty() {
                            each(SessionItem {
                                kind: Kind::ToolInput,
                                tool: Some(&tool.name),
                                turn: current_turn,
                                ts: step.ts,
                                offset: step.offset,
                                sub: sub_at_offset,
                                text: Cow::Owned(input),
                            });
                        }
                        if let Some(output) = &tool.output && !output.is_empty() {
                            each(SessionItem {
                                kind: Kind::ToolOutput,
                                tool: Some(&tool.name),
                                turn: current_turn,
                                ts: step.ts,
                                offset: tool.output_offset.unwrap_or(step.offset),
                                sub: sub_at_offset,
                                text: Cow::Borrowed(output),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some((ts, offset, reply)) = &card.reply && !reply.is_empty() {
            each(SessionItem { kind: Kind::Reply, tool: None, turn: current_turn, ts: *ts, offset: *offset, sub: 0, text: Cow::Borrowed(reply) });
        }
    }
    turns
}

/// Format an agy tool call's input fields the same way Claude and Codex format `tool-input`
/// for CLI search and selective transcript export (`# summary`, `$ command`, `key: value`).
pub(crate) fn tool_input_text(fields: &[(ToolLineKind, String)]) -> String {
    fields
        .iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(kind, text)| match kind {
            ToolLineKind::Description => format!("# {text}"),
            ToolLineKind::Command => format!("$ {text}"),
            ToolLineKind::Field(name) => format!("{name}: {text}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A conversation of which only the prompts in agy's `history.jsonl` are left: a card for each
/// (agy writes a conversation's first prompt there without its id, so it is not among them).
pub fn conversation_from_history(dir: &AgyDir, id: &str, matcher: Option<&Matcher>) -> Result<Conversation, Unreadable> {
    let all = super::side::read_history(&dir.history_file()).map_err(|e| Unreadable::HistoryUnavailable(format!("{e:#}")))?;
    let prompts = all.as_ref().and_then(|all| all.get(id)).map(Vec::as_slice).unwrap_or_default();
    let shown: Vec<HistoryPrompt> = prompts.iter().map(|p| HistoryPrompt { ts: p.ts.unwrap_or(0), text: p.text.clone() }).collect();
    let mut conv = crate::claude::conversation::conversation_from_history(&shown, matcher);
    for (item, p) in conv.items.iter_mut().zip(prompts) {
        if let ConvItem::Turn(t) = item
            && p.ts.is_none()
        {
            (t.ts, t.last_ts) = (None, None);
        }
    }
    Ok(conv)
}

/// A text of a log's cards that a search looks at: whose it is and its label as the cards' marks
/// are scoped by them (`read_conversation_scoped`), and when it was written.
pub struct SearchPiece<'a> {
    pub role: MatchRole,
    /// Empty (a prompt, a system message, a progress text or a reply), `thinking`,
    /// `tool_use:<name>` (a call's input) or `tool_result` (the output of a call or of a record
    /// shown as a step).
    pub label: Cow<'a, str>,
    pub ts: Option<i64>,
    pub text: PieceText<'a>,
}

/// A piece's text: one text, or a call's input, whose fields the card marks one by one.
pub enum PieceText<'a> {
    Text(&'a str),
    Input(&'a [(ToolLineKind, String)]),
}

/// Every piece of the log `bytes` its cards could mark, in reading order, from the assembly the
/// cards are built of: card by card, its prompt, its steps (a call's input, then its output), its
/// reply. An empty text is no piece. An error the card ends on is left out: the card's end
/// (`TurnEnd::ApiError`) keeps no marks, so the cards show no hit there.
pub fn search_pieces(bytes: &[u8], each: &mut dyn FnMut(SearchPiece<'_>)) {
    fn text(each: &mut dyn FnMut(SearchPiece<'_>), role: MatchRole, label: &'static str, ts: Option<i64>, text: &str) {
        if !text.is_empty() {
            each(SearchPiece { role, label: Cow::Borrowed(label), ts, text: PieceText::Text(text) });
        }
    }
    let assembled = assemble(bytes);
    for card in &assembled.cards {
        text(each, MatchRole::User, "", card.ts, &card.prompt);
        for step in &card.steps {
            match &step.kind {
                CardStepKind::Text(t) => text(each, MatchRole::Assistant, "", step.ts, t),
                CardStepKind::Thinking(t) => text(each, MatchRole::Assistant, THINKING_LABEL, step.ts, t),
                CardStepKind::Tool(tool) => {
                    if !tool.input.is_empty() {
                        each(SearchPiece { role: MatchRole::Tool, label: Cow::Owned(input_label(&tool.name)), ts: step.ts, text: PieceText::Input(&tool.input) });
                    }
                    if let Some(output) = &tool.output {
                        text(each, tool.role, output_label(tool.role), step.ts, output);
                    }
                }
            }
        }
        if let Some((ts, _, reply)) = &card.reply {
            text(each, MatchRole::Assistant, "", *ts, reply);
        }
    }
}

/// The places of a conversation's marks the detail panel steps through (`n` / `⇧N`), one per
/// piece its search counts (`search_pieces`): the places of `Conversation::hit_places`, but a
/// call's input and its output two (each where marked), not one per step. Beside each, the part
/// of the call its place parks on: the input's first marked field, or `input.len()` for the
/// output; `None` for a place that is no call. `tests/agy_search.rs` holds them to the search's
/// count of every log of the fixture.
pub fn hit_places(conv: &Conversation) -> (Vec<HitPlace>, Vec<Option<usize>>) {
    let mut places = Vec::new();
    let mut parts = Vec::new();
    for place in conv.hit_places() {
        let call = match (&conv.items[place.item], place.part) {
            (ConvItem::Turn(turn), Part::Step(step)) => match &turn.steps[step].kind {
                StepKind::Tool(call) => Some(call),
                _ => None,
            },
            _ => None,
        };
        let Some(call) = call else {
            places.push(place);
            parts.push(None);
            continue;
        };
        if let Some(field) = call.input.iter().position(|line| !line.text.ranges.is_empty()) {
            places.push(place.clone());
            parts.push(Some(field));
        }
        if call.result.as_ref().is_some_and(|r| !r.output.hits.is_empty()) {
            places.push(place);
            parts.push(Some(call.input.len()));
        }
    }
    (places, parts)
}

/// The label of thinking, for the marks and a search's label filter.
const THINKING_LABEL: &str = "thinking";

/// The label of a call's input.
fn input_label(name: &str) -> String {
    format!("tool_use:{name}")
}

/// The label of a step's output: a tool's (`tool_result`), none for a system message's (the
/// user's text, as a prompt).
fn output_label(role: MatchRole) -> &'static str {
    if role == MatchRole::Tool { "tool_result" } else { "" }
}

/// A call's input as the card shows it (and a scan of the log searches it): its summary, its
/// command, then its other arguments in the order agy wrote them.
pub fn tool_input(call: &ToolCallRecord) -> Vec<(ToolLineKind, String)> {
    let first = [("toolSummary", ToolLineKind::Description), ("CommandLine", ToolLineKind::Command)];
    let mut out: Vec<(ToolLineKind, String)> =
        first.iter().filter_map(|(key, kind)| call.args.get(*key).map(|v| (kind.clone(), stringify(v)))).collect();
    out.extend(
        call.args
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "toolSummary" | "CommandLine"))
            .map(|(k, v): (&String, &Value)| (ToolLineKind::Field(k.clone()), stringify(v))),
    );
    out
}

/// The log's bytes, or why it cannot be read. Read into memory, not mapped: nothing checked that
/// agy only appends to a log, and a mapped file cut short under a reader kills the process
/// (SIGBUS). The regex scan (`search::agy`) reads with it too.
pub(crate) fn read_log(path: &Path) -> Result<Vec<u8>, Unreadable> {
    std::fs::read(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Unreadable::Gone,
        _ => Unreadable::Unavailable(e.to_string()),
    })
}

/// The cards of a log with their full texts, before anything is cut for showing.
struct Assembled {
    cards: Vec<Card>,
    skipped: usize,
    bytes: u64,
    /// The card of each `PLANNER_RESPONSE` with a step (`AgyReading::response_cards`).
    responses: BTreeMap<i64, usize>,
}

struct Card {
    number: Option<u32>,
    origin: Option<&'static str>,
    ts: Option<i64>,
    offset: u64,
    prompt: String,
    steps: Vec<CardStep>,
    reply: Option<(Option<i64>, u64, String)>,
    end: TurnEnd,
    last_ts: Option<i64>,
    /// The step that is the reply if nothing follows it.
    candidate: Option<usize>,
    /// The agent was working when the last record of the card was written: a call of its
    /// latest response was waiting or answered, or the card was just opened.
    running: bool,
}

impl Card {
    /// The agent did something in it: a reply, a text, a thinking or a call (not only records
    /// agy wrote into it, such as system messages).
    fn answered(&self) -> bool {
        self.reply.is_some()
            || self.steps.iter().any(|s| match &s.kind {
                CardStepKind::Text(_) | CardStepKind::Thinking(_) => true,
                CardStepKind::Tool(tool) => tool.call,
            })
    }
}

struct CardStep {
    ts: Option<i64>,
    offset: u64,
    kind: CardStepKind,
}

enum CardStepKind {
    Text(String),
    Thinking(String),
    Tool(ToolStep),
}

struct ToolStep {
    name: String,
    arg: String,
    input: Vec<(ToolLineKind, String)>,
    output: Option<String>,
    output_offset: Option<u64>,
    failed: bool,
    /// A call of a `PLANNER_RESPONSE`, which the export counts; not a record shown as a step.
    call: bool,
    /// Whose text its output is, for the search options (`read_conversation_scoped`).
    role: MatchRole,
    /// The file the call writes when it succeeds (`transcript::written_file`), and whether its
    /// result came while it still ran in the background: what the index counts as a file touched
    /// (`index::agy_transcript`'s differential test reads them off the cards).
    #[cfg_attr(not(test), allow(dead_code))]
    writes: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    background: bool,
}

impl ToolStep {
    fn record(name: &str, text: String, offset: u64, failed: bool, role: MatchRole) -> ToolStep {
        let arg = text.lines().next().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
        ToolStep { name: name.to_string(), arg, input: Vec::new(), output: Some(text), output_offset: Some(offset), failed, call: false, role, writes: None, background: false }
    }
}

struct Builder {
    out: Assembled,
    /// The open card is the last of `cards`.
    open: bool,
    number: u32,
    /// Calls waiting for their result: card and step.
    pending: Pending<(usize, usize)>,
}

fn assemble(bytes: &[u8]) -> Assembled {
    let mut b = Builder {
        out: Assembled { cards: Vec::new(), skipped: 0, bytes: bytes.len() as u64, responses: BTreeMap::new() },
        open: false,
        number: 0,
        pending: Pending::default(),
    };
    let (lines, _rest) = complete_lines(bytes);
    for (at, line) in lines {
        match Line::parse(line) {
            Some(line) => b.line(&line, at as u64),
            None => b.out.skipped += 1,
        }
    }
    b.finish();
    b.out
}

impl Builder {
    fn line(&mut self, line: &Line, offset: u64) {
        let ts = line.ts;
        match &line.kind {
            LineKind::UserInput => {
                self.close();
                self.number += 1;
                self.start(Some(self.number), None, ts, offset, line.prompt());
            }
            LineKind::Planner => {
                self.ensure(ts, offset);
                if let Some(step) = line.step {
                    self.out.responses.insert(step, self.out.cards.len() - 1);
                }
                if let Some(thought) = line.thought() {
                    self.push(ts, offset, CardStepKind::Thinking(thought.to_string()));
                }
                let calls = &line.tool_calls;
                if let Some(text) = line.reply() {
                    let at = self.push(ts, offset, CardStepKind::Text(text.to_string()));
                    if calls.is_empty() {
                        self.card().candidate = Some(at);
                    }
                }
                let card = self.out.cards.len() - 1;
                let mut waiting = Vec::with_capacity(calls.len());
                for call in calls {
                    let step = ToolStep {
                        name: call.name.clone(),
                        arg: tool_arg(call),
                        input: tool_input(call),
                        output: None,
                        output_offset: None,
                        failed: false,
                        call: true,
                        role: MatchRole::Tool,
                        writes: written_file(call),
                        background: false,
                    };
                    waiting.push((card, self.push(ts, offset, CardStepKind::Tool(step))));
                }
                self.pending.planner(waiting);
                self.card().running = !calls.is_empty();
            }
            LineKind::Generic => match self.pending.result() {
                Some((card, step)) => {
                    let card = &mut self.out.cards[card];
                    if let CardStepKind::Tool(tool) = &mut card.steps[step].kind {
                        tool.output = Some(line.result_text());
                        tool.output_offset = Some(offset);
                        tool.failed = line.failed();
                        tool.background = line.running();
                    }
                    if ts.is_some() {
                        card.last_ts = ts.max(card.last_ts);
                    }
                }
                None => {
                    self.ensure(ts, offset);
                    self.push(ts, offset, CardStepKind::Tool(ToolStep::record(RESULT_STEP, line.result_text(), offset, line.failed(), MatchRole::Tool)));
                }
            },
            LineKind::System => {
                let text = line.system_text();
                if self.working() {
                    self.push(ts, offset, CardStepKind::Tool(ToolStep::record(SYSTEM_STEP, text, offset, false, MatchRole::User)));
                } else {
                    self.close();
                    self.start(None, Some(SYSTEM_ORIGIN), ts, offset, text);
                }
            }
            LineKind::Error => {
                // between turns: a card of its own, which the retry goes on in
                if !self.working() {
                    self.close();
                    self.start(None, Some(AUTO_ORIGIN), ts, offset, String::new());
                }
                self.push(ts, offset, CardStepKind::Tool(ToolStep::record(ERROR_STEP, line.other_text(), offset, true, MatchRole::Tool)));
            }
            LineKind::Other(kind) => {
                self.ensure(ts, offset);
                let name = if kind.is_empty() { "unknown record" } else { kind.as_str() };
                self.push(ts, offset, CardStepKind::Tool(ToolStep::record(name, line.other_text(), offset, false, MatchRole::Tool)));
            }
        }
    }

    /// The agent is working in the open card.
    fn working(&self) -> bool {
        self.open && self.out.cards.last().is_some_and(|c| c.running)
    }

    fn start(&mut self, number: Option<u32>, origin: Option<&'static str>, ts: Option<i64>, offset: u64, prompt: String) {
        self.out.cards.push(Card {
            number,
            origin,
            ts,
            offset,
            prompt,
            steps: Vec::new(),
            reply: None,
            end: TurnEnd::NoReply,
            last_ts: ts,
            candidate: None,
            running: true,
        });
        self.open = true;
    }

    /// An automatic card for a record outside any card.
    fn ensure(&mut self, ts: Option<i64>, offset: u64) {
        if !self.open {
            self.start(None, Some(AUTO_ORIGIN), ts, offset, String::new());
        }
    }

    fn card(&mut self) -> &mut Card {
        self.out.cards.last_mut().expect("an open card")
    }

    /// Add a step to the open card; its index. A step after the reply candidate makes it progress.
    fn push(&mut self, ts: Option<i64>, offset: u64, kind: CardStepKind) -> usize {
        let card = self.card();
        card.steps.push(CardStep { ts, offset, kind });
        card.candidate = None;
        if ts.is_some() {
            card.last_ts = ts.max(card.last_ts);
        }
        card.steps.len() - 1
    }

    fn close(&mut self) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        let card = self.out.cards.last_mut().unwrap();
        // before the reply is taken out of the steps: the step before a retry's reply is often the
        // error agy retried, which stays a step of the card (agy-p2-search-r2)
        let ends_on_error = matches!(card.steps.last(), Some(CardStep { kind: CardStepKind::Tool(t), .. }) if !t.call && t.name == ERROR_STEP);
        if let Some(at) = card.candidate.take() {
            let step = card.steps.remove(at);
            let CardStepKind::Text(text) = step.kind else { unreachable!("a candidate is a response's text") };
            card.reply = Some((step.ts, step.offset, text));
        }
        card.end = if ends_on_error {
            let step = card.steps.pop().unwrap();
            let CardStepKind::Tool(tool) = step.kind else { unreachable!() };
            TurnEnd::ApiError { ts: step.ts, text: tool.output.unwrap_or_default() }
        } else if card.reply.is_some() {
            TurnEnd::Completed
        } else {
            TurnEnd::NoReply
        };
    }

    /// The end of the log: the last card is still running if the agent was working.
    fn finish(&mut self) {
        let running = self.working();
        self.close();
        if let Some(card) = self.out.cards.last_mut()
            && running
            && matches!(card.end, TurnEnd::NoReply)
        {
            card.end = TurnEnd::InProgress;
        }
    }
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

fn build_conversation(a: &Assembled, marks: Marks<'_>) -> Conversation {
    Conversation {
        history_only: false,
        items: a.cards.iter().map(|c| card_item(c, marks)).collect(),
        bytes: a.bytes,
        skipped_lines: a.skipped,
        codex: None,
        agy: Some(AgyReading { response_cards: a.responses.clone() }),
    }
}

fn card_item(card: &Card, marks: Marks<'_>) -> ConvItem {
    let steps = card
        .steps
        .iter()
        .map(|s| Step {
            ts: s.ts,
            kind: match &s.kind {
                CardStepKind::Text(t) => StepKind::Text(marks.text(t, ENTRY_CHARS, MatchRole::Assistant, "")),
                CardStepKind::Thinking(t) => StepKind::Thinking(marks.text(t, ENTRY_CHARS, MatchRole::Assistant, THINKING_LABEL)),
                CardStepKind::Tool(tool) => StepKind::Tool(tool_call(tool, marks)),
            },
        })
        .collect();
    let end = match &card.end {
        TurnEnd::Completed => TurnEnd::Completed,
        TurnEnd::NoReply => TurnEnd::NoReply,
        TurnEnd::InProgress => TurnEnd::InProgress,
        TurnEnd::Interrupted { ts } => TurnEnd::Interrupted { ts: *ts },
        TurnEnd::ApiError { ts, text } => TurnEnd::ApiError { ts: *ts, text: marks.text(text, ENTRY_CHARS, MatchRole::Tool, "error").text },
    };
    ConvItem::Turn(Turn {
        number: card.number,
        origin: card.origin.map(str::to_string),
        ts: card.ts,
        prompt: marks.text(&card.prompt, ENTRY_CHARS, MatchRole::User, ""),
        attachments: Vec::new(),
        steps,
        reply: card.reply.as_ref().map(|(ts, _, text)| Reply { ts: *ts, text: marks.text(text, ENTRY_CHARS, MatchRole::Assistant, "") }),
        end,
        duration_ms: None,
        last_ts: card.last_ts,
        cache_breaks: Vec::new(),
    })
}

fn tool_call(tool: &ToolStep, marks: Marks<'_>) -> ToolCall {
    let label = input_label(&tool.name);
    let input = tool
        .input
        .iter()
        .map(|(kind, value)| {
            let m = marks.text(value, INPUT_FIELD_CHARS, MatchRole::Tool, &label);
            ToolLine { kind: kind.clone(), text: Highlighted { text: m.text, ranges: m.hits } }
        })
        .collect();
    let result = tool.output.as_ref().map(|output| {
        let shown = marks.text(output, RESULT_CHARS, tool.role, output_label(tool.role));
        ToolResult { bytes: output.len(), lines: shown.lines, output: shown, is_error: tool.failed }
    });
    ToolCall { name: tool.name.clone(), arg: tool.arg.clone(), input, result, record: !tool.call }
}

/// The compact export: each numbered turn's input, the tools each card called, its final answer
/// or a note that none was recorded. An automatic card the agent did nothing in (`Card::answered`:
/// a system message nothing answered) is left out, as are the texts of automatic cards.
fn render_transcript(id: &str, a: &Assembled) -> TranscriptExport {
    let mut text = format!("<transcript session_id=\"{}\">\n\n", crate::transcript::xml_attribute(id));
    for card in &a.cards {
        if card.number.is_some() {
            crate::transcript::write_body(&mut text, "user", &card.prompt);
        } else if !card.answered() {
            continue;
        }
        let mut tools: BTreeMap<&str, usize> = BTreeMap::new();
        for step in &card.steps {
            if let CardStepKind::Tool(tool) = &step.kind
                && tool.call
            {
                *tools.entry(tool.name.as_str()).or_default() += 1;
            }
        }
        let reply = card.reply.as_ref().map_or("", |(_, _, r)| r.as_str());
        crate::transcript::write_turn_end(&mut text, tools.into_iter(), reply);
    }
    text.push_str("</transcript>\n");
    TranscriptExport { text, skipped_lines: a.skipped, tool_hits_hidden: 0 }
}

/// What the cards of a log say of the facts the index keeps of it (`index::agy_transcript::LogFacts`,
/// which follows the log record by record on its own so that a scan can read on from a mark):
/// the numbered turns and their first and last prompts with text; the last text of a response
/// (a card's reply, or the progress text of a response with calls); the responses with text; the
/// calls by tool name; the files of edits and writes whose result came, did not fail and was not
/// still running in the background.
#[cfg(test)]
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct CardFacts {
    pub turns: u32,
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
    pub last_message: Option<String>,
    pub replies: u32,
    pub tools: BTreeMap<String, u32>,
    pub files: std::collections::BTreeSet<String>,
}

#[cfg(test)]
pub(crate) fn card_facts(bytes: &[u8]) -> CardFacts {
    let mut f = CardFacts::default();
    for card in assemble(bytes).cards {
        if card.number.is_some() {
            f.turns += 1;
            if !card.prompt.is_empty() {
                f.first_prompt.get_or_insert_with(|| card.prompt.clone());
                f.last_prompt = Some(card.prompt.clone());
            }
        }
        for step in &card.steps {
            match &step.kind {
                CardStepKind::Text(text) => {
                    f.replies += 1;
                    f.last_message = Some(text.clone());
                }
                CardStepKind::Thinking(_) => {}
                CardStepKind::Tool(tool) if tool.call => {
                    *f.tools.entry(tool.name.clone()).or_default() += 1;
                    if let Some(file) = &tool.writes
                        && tool.output.is_some()
                        && !tool.failed
                        && !tool.background
                    {
                        f.files.insert(file.clone());
                    }
                }
                CardStepKind::Tool(_) => {}
            }
        }
        // a reply is the card's last response: it comes after every step
        if let Some((_, _, text)) = &card.reply {
            f.replies += 1;
            f.last_message = Some(text.clone());
        }
    }
    f
}

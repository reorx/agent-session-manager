//! One line of an agy conversation log (`brain/<id>/.system_generated/logs/transcript_full.jsonl`,
//! or `transcript.jsonl` without it), and the rules every reader shares: the detail panel's cards
//! and the export (`agy::conversation`), the index's message rows and row facts
//! (`index::agy_transcript`). Plan `2026-11-24-agy-integration`, `conversation-search.md` §1;
//! documented in `kb/docs/agy-session-data-format.md` §6.
//!
//! - A line is read only when it is complete (ends in `\n`): agy may be writing the last one.
//! - Every field is read on its own (`lenient`): a field of another type is that field unknown,
//!   never the whole record lost. A line that is no JSON object is skipped and counted.
//! - `USER_INPUT` is a prompt: the text inside `<USER_REQUEST>`, the known system wrappers after it
//!   (`<ADDITIONAL_METADATA>`, `<USER_SETTINGS_CHANGE>`) dropped; anything else is kept.
//! - `SYSTEM_MESSAGE` loses agy's fixed preface and its `<SYSTEM_MESSAGE>` tags.
//! - A `GENERIC` is the result of the oldest call of the latest `PLANNER_RESPONSE` still without
//!   one (`Pending`); `SYSTEM_MESSAGE` / `ERROR_MESSAGE` in between do not break the pairing.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::format::parse_ts;
use crate::model::{MessageAt, MessageRow, Role, TextKind};

/// True when `path` is an Antigravity CLI conversation log (`transcript_full.jsonl` /
/// `transcript.jsonl`), identified by its record types (`USER_INPUT`, `PLANNER_RESPONSE`,
/// `GENERIC`, `SYSTEM_MESSAGE`, `ERROR_MESSAGE`) or, when empty / without recognized records,
/// by agy's `.system_generated/logs/transcript[_full].jsonl` path layout.
pub fn is_agy_log(path: &Path) -> Result<bool> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut seen = 0;
    while seen < 32 {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        seen += 1;
        if line.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            continue;
        }
        #[derive(Deserialize)]
        struct Probe {
            #[serde(rename = "type", default, deserialize_with = "lenient")]
            kind: Option<String>,
        }
        if let Ok(p) = serde_json::from_slice::<Probe>(&line)
            && let Some(kind) = p.kind.as_deref()
        {
            if matches!(kind, "USER_INPUT" | "PLANNER_RESPONSE" | "GENERIC" | "SYSTEM_MESSAGE" | "ERROR_MESSAGE") {
                return Ok(true);
            }
            if matches!(
                kind,
                "user" | "assistant" | "system" | "summary" | "progress" | "file-history-snapshot" | "queue-operation"
            ) {
                return Ok(false);
            }
        }
    }
    Ok(has_agy_log_layout(path))
}

/// Conversation ID for a direct agy log path: the `<id>` segment of
/// `…/<id>/.system_generated/logs/transcript[_full].jsonl`, else the file stem.
pub fn id_from_path(path: &Path) -> String {
    if has_agy_log_layout(path)
        && let Some(id) = path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .filter(|id| !id.is_empty())
    {
        return id.to_string();
    }
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn has_agy_log_layout(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str());
    let logs = path.parent().and_then(Path::file_name).and_then(|n| n.to_str());
    let sys = path.parent().and_then(Path::parent).and_then(Path::file_name).and_then(|n| n.to_str());
    matches!(name, Some("transcript_full.jsonl" | "transcript.jsonl")) && logs == Some("logs") && sys == Some(".system_generated")
}

/// What a record is (`type`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineKind {
    UserInput,
    Planner,
    Generic,
    System,
    Error,
    /// A type this version does not know (or none): shown by its name and text.
    Other(String),
}

/// One record of the log, each field as far as it could be read.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: LineKind,
    pub step: Option<i64>,
    /// `created_at`, unix ms.
    pub ts: Option<i64>,
    pub content: Option<String>,
    pub thinking: Option<String>,
    pub model: Option<String>,
    pub tool_calls: Vec<ToolCallRecord>,
    /// `DONE`, `ERROR`, `RUNNING`.
    pub status: Option<String>,
    pub error: Option<String>,
    pub media: Vec<Media>,
    /// Uncached input, cache read and output tokens of a `PLANNER_RESPONSE` (P3 reads them); a
    /// count past `MAX_COUNT` is none.
    pub input_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

/// One call of a `PLANNER_RESPONSE.tool_calls`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCallRecord {
    pub name: String,
    /// Its `args` object; another JSON value is kept under `args`.
    pub args: Map<String, Value>,
}

/// A file a `GENERIC` result carries (`media[]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media {
    pub mime_type: Option<String>,
    pub uri: Option<String>,
}

/// Read a field on its own: a value of another type is the field unknown.
fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    let raw = <&serde_json::value::RawValue>::deserialize(deserializer)?;
    Ok(serde_json::from_str(raw.get()).ok())
}

/// The largest token count read; a larger one is the field missing. No response comes near it, and
/// the sums of millions of counts this large still fit SQLite's integers (`sum()` fails on an
/// overflow, which would fail every scan after): Codex's `MAX_COUNT`. The ledger's calls given
/// back to the index go through it too (`AgyLedger::calls`).
pub(crate) const MAX_COUNT: u64 = 1 << 40;

#[derive(Deserialize)]
struct Raw<'a> {
    #[serde(rename = "type", default, deserialize_with = "lenient")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    step_index: Option<i64>,
    #[serde(default, deserialize_with = "lenient")]
    created_at: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    content: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    thinking: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    model: Option<String>,
    #[serde(default, borrow)]
    tool_calls: Option<&'a serde_json::value::RawValue>,
    #[serde(default, deserialize_with = "lenient")]
    status: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    error: Option<String>,
    #[serde(default, borrow)]
    media: Option<&'a serde_json::value::RawValue>,
    #[serde(default, deserialize_with = "lenient")]
    input_tokens: Option<u64>,
    #[serde(default, deserialize_with = "lenient")]
    cache_read_tokens: Option<u64>,
    #[serde(default, deserialize_with = "lenient")]
    output_tokens: Option<u64>,
}

impl Line {
    /// A complete line of the log; `None` when it is no JSON object (serde would read an array
    /// into the struct by position).
    pub fn parse(bytes: &[u8]) -> Option<Line> {
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return None;
        }
        let raw: Raw = serde_json::from_slice(bytes).ok()?;
        let kind = match raw.kind.as_deref() {
            Some("USER_INPUT") => LineKind::UserInput,
            Some("PLANNER_RESPONSE") => LineKind::Planner,
            Some("GENERIC") => LineKind::Generic,
            Some("SYSTEM_MESSAGE") => LineKind::System,
            Some("ERROR_MESSAGE") => LineKind::Error,
            Some(other) => LineKind::Other(other.to_string()),
            None => LineKind::Other(String::new()),
        };
        Some(Line {
            kind,
            step: raw.step_index,
            ts: raw.created_at.as_deref().and_then(parse_ts),
            content: raw.content,
            thinking: raw.thinking,
            model: raw.model.filter(|m| !m.trim().is_empty()),
            tool_calls: raw.tool_calls.map(tool_calls).unwrap_or_default(),
            status: raw.status,
            error: raw.error.filter(|e| !e.trim().is_empty()),
            media: raw.media.map(media).unwrap_or_default(),
            input_tokens: raw.input_tokens.filter(|n| *n <= MAX_COUNT),
            cache_read_tokens: raw.cache_read_tokens.filter(|n| *n <= MAX_COUNT),
            output_tokens: raw.output_tokens.filter(|n| *n <= MAX_COUNT),
        })
    }

    /// What the user typed (`USER_INPUT`), without agy's wrappers.
    pub fn prompt(&self) -> String {
        user_request(self.content.as_deref().unwrap_or(""))
    }

    /// A `SYSTEM_MESSAGE`'s text, without agy's preface and tags.
    pub fn system_text(&self) -> String {
        system_message(self.content.as_deref().unwrap_or(""))
    }

    /// A `PLANNER_RESPONSE`'s text, when it has any.
    pub fn reply(&self) -> Option<&str> {
        self.content.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }

    /// A `PLANNER_RESPONSE`'s thinking, when it has any.
    pub fn thought(&self) -> Option<&str> {
        self.thinking.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }

    /// A `GENERIC` that failed: `status` is `ERROR` or it has an `error`.
    pub fn failed(&self) -> bool {
        self.status.as_deref() == Some("ERROR") || self.error.is_some()
    }

    /// A `GENERIC` still running when it was written (a background task: its end comes later as a
    /// `SYSTEM_MESSAGE`).
    pub fn running(&self) -> bool {
        self.status.as_deref() == Some("RUNNING")
    }

    /// What a `GENERIC` (or an error record) shows as its output: its content (else its error),
    /// then a line for each media file it carries.
    pub fn result_text(&self) -> String {
        let mut text = self
            .content
            .as_deref()
            .filter(|c| !c.trim().is_empty())
            .or(self.error.as_deref())
            .unwrap_or("")
            .to_string();
        for m in &self.media {
            let name = m.uri.as_deref().map(|u| u.rsplit('/').next().unwrap_or(u)).unwrap_or("");
            let kind = m.mime_type.as_deref().unwrap_or("media");
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("[{kind}: {name}]"));
        }
        text
    }

    /// The text of a record this version does not know, or of an `ERROR_MESSAGE`.
    pub fn other_text(&self) -> String {
        self.content.as_deref().or(self.error.as_deref()).unwrap_or("").trim().to_string()
    }

    /// The message rows of this line at `offset` (`len` bytes, without its `\n`): a prompt row for
    /// every `USER_INPUT` (empty text too, so the prompt rows are the turns), thinking then reply
    /// rows of a `PLANNER_RESPONSE`, an `other` row for a `SYSTEM_MESSAGE` with text. Tool calls,
    /// their results and records of other types are not indexed.
    pub fn message_rows(&self, offset: u64, len: u64) -> Vec<MessageRow> {
        let step = match self.step {
            Some(n) => n.to_string(),
            None => format!("@{offset}"),
        };
        let row = |sub: &str, role: Role, kind: TextKind, text: String| MessageRow {
            uuid: format!("agy:{step}:{sub}"),
            parent_uuid: None,
            role,
            kind,
            ts: self.ts.unwrap_or(0),
            text,
            is_meta: false,
            byte_offset: offset,
            byte_len: len,
            model: matches!(role, Role::Assistant).then(|| self.model.clone()).flatten(),
            input_tokens: matches!(role, Role::Assistant).then_some(self.input_tokens).flatten().and_then(|n| i64::try_from(n).ok()),
            output_tokens: matches!(role, Role::Assistant).then_some(self.output_tokens).flatten().and_then(|n| i64::try_from(n).ok()),
            at: MessageAt::Offset,
        };
        match self.kind {
            LineKind::UserInput => vec![row("p", Role::User, TextKind::Prompt, self.prompt())],
            LineKind::System => {
                let text = self.system_text();
                if text.is_empty() { Vec::new() } else { vec![row("s", Role::User, TextKind::Other, text)] }
            }
            LineKind::Planner => {
                let mut rows = Vec::new();
                if let Some(t) = self.thought() {
                    rows.push(row("t", Role::Assistant, TextKind::Thinking, t.to_string()));
                }
                if let Some(r) = self.reply() {
                    rows.push(row("r", Role::Assistant, TextKind::Reply, r.to_string()));
                }
                rows
            }
            _ => Vec::new(),
        }
    }
}

fn tool_calls(raw: &serde_json::value::RawValue) -> Vec<ToolCallRecord> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw.get()) else { return Vec::new() };
    items
        .into_iter()
        .map(|item| {
            let name = item.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or("?").to_string();
            let args = match item.get("args") {
                Some(Value::Object(map)) => map.clone(),
                Some(Value::Null) | None => Map::new(),
                Some(other) => Map::from_iter([("args".to_string(), other.clone())]),
            };
            ToolCallRecord { name, args }
        })
        .collect()
}

fn media(raw: &serde_json::value::RawValue) -> Vec<Media> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw.get()) else { return Vec::new() };
    items
        .iter()
        .filter(|m| m.is_object())
        .map(|m| Media {
            mime_type: m.get("mime_type").and_then(Value::as_str).map(str::to_string),
            uri: m.get("uri").and_then(Value::as_str).map(str::to_string),
        })
        .collect()
}

/// The complete lines of `bytes` (which start at `base` in the file): each line's offset and
/// bytes (without `\n` or a `\r` before it), skipping blank ones; and where the unread rest
/// begins (relative to `bytes`): after the last `\n`.
pub fn complete_lines(bytes: &[u8]) -> (Vec<(usize, &[u8])>, usize) {
    let mut out = Vec::new();
    let mut start = 0;
    for nl in memchr::memchr_iter(b'\n', bytes) {
        let mut line = &bytes[start..nl];
        if line.last() == Some(&b'\r') {
            line = &line[..line.len() - 1];
        }
        if !line.iter().all(u8::is_ascii_whitespace) {
            out.push((start, line));
        }
        start = nl + 1;
    }
    (out, start)
}

const USER_REQUEST: (&str, &str) = ("<USER_REQUEST>", "</USER_REQUEST>");
/// System wrappers agy adds to a prompt, dropped from what the user said.
const PROMPT_WRAPPERS: [&str; 2] = ["ADDITIONAL_METADATA", "USER_SETTINGS_CHANGE"];
const SYSTEM_PREFACE: &str = "The following is a <SYSTEM_MESSAGE>";
const SYSTEM_TAGS: (&str, &str) = ("<SYSTEM_MESSAGE>", "</SYSTEM_MESSAGE>");

/// What the user said in a `USER_INPUT`'s content: inside `<USER_REQUEST>…</USER_REQUEST>`, with
/// the known wrappers around it dropped. Text this version does not recognise is kept after it.
pub fn user_request(content: &str) -> String {
    let content = content.trim();
    let (open, close) = USER_REQUEST;
    let (Some(start), Some(end)) = (content.find(open), content.rfind(close)) else {
        return drop_wrappers(content);
    };
    if end < start + open.len() {
        return drop_wrappers(content);
    }
    let inner = content[start + open.len()..end].trim();
    let rest = [drop_wrappers(&content[..start]), drop_wrappers(&content[end + close.len()..])];
    let mut text = String::new();
    for part in [rest[0].as_str(), inner, rest[1].as_str()] {
        if part.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(part);
    }
    text
}

/// `text` without the blocks of the known prompt wrappers (a block that does not close is kept).
fn drop_wrappers(text: &str) -> String {
    let mut out = text.to_string();
    for tag in PROMPT_WRAPPERS {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        while let Some(start) = out.find(&open) {
            let Some(end) = out[start..].find(&close).map(|e| start + e + close.len()) else { break };
            out.replace_range(start..end, "");
        }
    }
    out.trim().to_string()
}

/// A `SYSTEM_MESSAGE`'s text: agy's preface (up to the first blank line) and the outer tags
/// dropped.
pub fn system_message(content: &str) -> String {
    let mut text = content.trim();
    if text.starts_with(SYSTEM_PREFACE) {
        if let Some(blank) = text.find("\n\n") {
            text = text[blank..].trim_start();
        }
    }
    let (open, close) = SYSTEM_TAGS;
    if let Some(inner) = text.strip_prefix(open).and_then(|t| t.strip_suffix(close)) {
        text = inner;
    }
    text.trim().to_string()
}

/// A call's one-line preview: the path (and line range) of a file tool, the summary or command of
/// a shell command, a search's query; else its `toolSummary` or first text argument. At most
/// 300 characters, whitespace collapsed.
pub fn tool_arg(call: &ToolCallRecord) -> String {
    let get = |key: &str| call.args.get(key).and_then(Value::as_str).filter(|v| !v.trim().is_empty());
    let mut arg = match call.name.as_str() {
        "read_file" => get("Path").map(|path| {
            let line = |key: &str| call.args.get(key).and_then(Value::as_i64);
            match (line("StartLine"), line("EndLine")) {
                (Some(a), Some(b)) => format!("{path} L{a}-{b}"),
                (Some(a), None) => format!("{path} L{a}-"),
                _ => path.to_string(),
            }
        }),
        "edit_file" | "write_file" => get("Path").map(str::to_string),
        "run_command" => get("toolSummary").or_else(|| get("CommandLine")).map(str::to_string),
        "search_web" => get("query").map(str::to_string),
        _ => None,
    }
    .or_else(|| get("toolSummary").map(str::to_string))
    .or_else(|| call.args.values().find_map(Value::as_str).map(str::to_string))
    .unwrap_or_default();
    arg = arg.lines().next().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    arg.chars().take(300).collect()
}

/// The file a call writes when it succeeds: `edit_file` / `write_file`'s `Path`.
pub fn written_file(call: &ToolCallRecord) -> Option<String> {
    match call.name.as_str() {
        "edit_file" | "write_file" => call.args.get("Path").and_then(Value::as_str).filter(|p| !p.trim().is_empty()).map(str::to_string),
        _ => None,
    }
}

/// The calls of the latest `PLANNER_RESPONSE` still waiting for their `GENERIC`, oldest first:
/// each `GENERIC` is the result of the front one. A new `PLANNER_RESPONSE` replaces them (calls it
/// left without a result stay without one).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pending<T> {
    queue: VecDeque<T>,
}

impl<T> Pending<T> {
    pub fn planner(&mut self, calls: impl IntoIterator<Item = T>) {
        self.queue = calls.into_iter().collect();
    }

    /// The call a `GENERIC` answers; `None` for one no call is waiting for.
    pub fn result(&mut self) -> Option<T> {
        self.queue.pop_front()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_is_what_is_inside_user_request_without_known_wrappers() {
        let content = "<USER_REQUEST>\nFix it\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: x.\n</ADDITIONAL_METADATA>\n<USER_SETTINGS_CHANGE>\nmodel\n</USER_SETTINGS_CHANGE>";
        assert_eq!(user_request(content), "Fix it");
        assert_eq!(user_request("plain prompt"), "plain prompt");
        assert_eq!(user_request("<ADDITIONAL_METADATA>t</ADDITIONAL_METADATA>\nplain"), "plain");
        // unknown wrappers are kept, after what the user said
        assert_eq!(
            user_request("<USER_REQUEST>\nkeep\n</USER_REQUEST>\n<NEW_WRAPPER>\nx\n</NEW_WRAPPER>"),
            "keep\n\n<NEW_WRAPPER>\nx\n</NEW_WRAPPER>"
        );
        // a wrapper that does not close is kept as it is
        assert_eq!(user_request("<USER_REQUEST>a</USER_REQUEST><ADDITIONAL_METADATA>open"), "a\n\n<ADDITIONAL_METADATA>open");
        assert_eq!(user_request("<USER_REQUEST>\n</USER_REQUEST>"), "");
        assert_eq!(user_request("</USER_REQUEST>backwards<USER_REQUEST>"), "</USER_REQUEST>backwards<USER_REQUEST>");
    }

    #[test]
    fn a_system_message_loses_its_preface_and_tags() {
        let content = "The following is a <SYSTEM_MESSAGE> not actually sent by the user. It is provided by the system as important information to pay attention to.\n\n<SYSTEM_MESSAGE>\nReminder: work efficiently.\n</SYSTEM_MESSAGE>";
        assert_eq!(system_message(content), "Reminder: work efficiently.");
        assert_eq!(system_message("<SYSTEM_MESSAGE>\nbare\n</SYSTEM_MESSAGE>"), "bare");
        assert_eq!(system_message("no tags"), "no tags");
    }

    #[test]
    fn a_field_of_another_type_is_that_field_unknown() {
        let line = Line::parse(br#"{"type":"PLANNER_RESPONSE","step_index":"x","created_at":5,"content":42,"thinking":"t","tool_calls":"nope","model":"m","input_tokens":-1}"#).unwrap();
        assert_eq!(line.kind, LineKind::Planner);
        assert_eq!((line.step, line.ts, line.content.as_deref(), line.thought()), (None, None, None, Some("t")));
        assert!(line.tool_calls.is_empty());
        assert_eq!(line.input_tokens, None);
        let call = Line::parse(br#"{"type":"PLANNER_RESPONSE","tool_calls":[{"name":"run_command","args":{"CommandLine":"ls"}},{"args":"raw"},7]}"#).unwrap();
        assert_eq!(call.tool_calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["run_command", "?", "?"]);
        assert_eq!(call.tool_calls[1].args.get("args"), Some(&Value::String("raw".into())));
        assert!(Line::parse(b"[1,2]").is_none());
        assert!(Line::parse(b"{broken").is_none());
        assert_eq!(Line::parse(br#"{"content":"x"}"#).unwrap().kind, LineKind::Other(String::new()));
    }

    #[test]
    fn only_complete_lines_are_read() {
        let (lines, rest) = complete_lines(b"{\"a\":1}\n\n  \n{\"b\":2}\r\n{\"c\":");
        assert_eq!(lines.iter().map(|(o, l)| (*o, *l)).collect::<Vec<_>>(), [(0, &b"{\"a\":1}"[..]), (12, &b"{\"b\":2}"[..])]);
        assert_eq!(rest, 21);
        assert_eq!(complete_lines(b""), (Vec::new(), 0));
    }

    #[test]
    fn a_call_is_previewed_by_what_it_works_on() {
        let call = |name: &str, args: Value| ToolCallRecord { name: name.into(), args: args.as_object().unwrap().clone() };
        assert_eq!(tool_arg(&call("read_file", serde_json::json!({"Path": "/a.rs", "StartLine": 1, "EndLine": 40}))), "/a.rs L1-40");
        assert_eq!(tool_arg(&call("run_command", serde_json::json!({"CommandLine": "cargo test\n--all", "toolSummary": "Run tests"}))), "Run tests");
        assert_eq!(tool_arg(&call("run_command", serde_json::json!({"CommandLine": "cargo   test\nmore"}))), "cargo test");
        assert_eq!(tool_arg(&call("search_web", serde_json::json!({"query": "agy"}))), "agy");
        assert_eq!(tool_arg(&call("mcp_weather_get_weather", serde_json::json!({"city": "Paris", "toolSummary": "Weather"}))), "Weather");
        assert_eq!(written_file(&call("write_file", serde_json::json!({"Path": "/b"}))), Some("/b".into()));
        assert_eq!(written_file(&call("read_file", serde_json::json!({"Path": "/b"}))), None);
    }

    #[test]
    fn results_pair_with_the_latest_planner_s_calls_in_order() {
        let mut p = Pending::default();
        p.planner([1, 2]);
        assert_eq!(p.result(), Some(1));
        p.planner([3]);
        assert_eq!((p.result(), p.result()), (Some(3), None));
    }
}

//! What an item of Codex's thread history database holds, by its `item_type` (the item table of
//! `conversation-search.md`), and the index rows it gives. The index, the conversation, the export
//! and a scan of the items all read an item through `Item::parse`, so they see the same text.
//!
//! Each field is read on its own (C22): a value of another type, or a number no JSON reader holds
//! (`1e400`), leaves that one field unknown. JSON that is no object leaves the item
//! `Unreadable`, shown by its type and counted. A type this version does not know is shown by
//! its name with the text found in it.

use serde_json::Value;
use serde_json::value::RawValue;

use super::history::HistoryItem;
use super::rollout::{Members, int, members, text};
use crate::model::{ItemAddress, MessageAt, MessageRow, Role, TextKind};
use crate::search::regex::{MatchRole, ToolLineKind};

/// The longest one-line preview of a tool call (`ToolCall::arg`).
const ARG_CHARS: usize = 300;

/// An item as read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// `userMessage`: what the user typed (its text parts, joined), and what came with it.
    User { text: String, attachments: Vec<String> },
    /// `agentMessage`: progress (`phase: commentary`) or a final answer (`final_answer`, or no
    /// phase recorded).
    Agent { text: String, final_answer: bool },
    /// `reasoning`: only its summary is readable (empty in most of the database).
    Reasoning { summary: String },
    /// `contextCompaction`: a marker.
    Compaction,
    /// Every other type, a tool call or a one-line mark.
    Tool(Tool),
    /// JSON that could not be read: its type (the column) and the text as written.
    Unreadable { item_type: String, raw: String },
}

/// A tool item as a card shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tool {
    /// The item type; an MCP call's own tool name (its server is a field).
    pub name: String,
    /// One-line preview.
    pub arg: String,
    /// What it was called with, in order.
    pub fields: Vec<(ToolLineKind, String)>,
    /// What came back: command output, a diff, a result, a plan's text.
    pub output: Option<String>,
    pub failed: bool,
    /// Files a completed file change changed (moves: the new path too).
    pub changed: Vec<String>,
}

impl Tool {
    /// The tool-input item shared by the CLI's search and selective transcript export.
    pub(crate) fn input_text(&self) -> String {
        self.fields.iter().filter(|(_, text)| !text.is_empty()).map(|(kind, text)| match kind {
            ToolLineKind::Description => format!("# {text}"),
            ToolLineKind::Command => format!("$ {text}"),
            ToolLineKind::Field(name) => format!("{name}: {text}"),
        }).collect::<Vec<_>>().join("\n")
    }
}

/// A text of an item a search looks at (`Item::search_texts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchText<'a> {
    /// `ItemAddress::part`.
    pub part: u32,
    pub role: MatchRole,
    /// `thinking`, `tool_use:<name>`, `tool_result`, or empty.
    pub label: String,
    pub text: &'a str,
    /// A tool's input: which field it is (`Tool::fields`).
    pub field: Option<ToolLineKind>,
}

impl Item {
    pub fn parse(item: &HistoryItem) -> Item {
        let Some(m) = members(&item.json) else {
            return Item::Unreadable { item_type: item.item_type.clone(), raw: item.json.clone() };
        };
        let kind = match item.item_type.is_empty() {
            true => text(&m, "type").unwrap_or_default(),
            false => item.item_type.clone(),
        };
        match kind.as_str() {
            "userMessage" => user(&m),
            "agentMessage" => Item::Agent {
                text: text(&m, "text").unwrap_or_default().trim().to_string(),
                final_answer: !matches!(text(&m, "phase").as_deref(), Some("commentary")),
            },
            "reasoning" => Item::Reasoning { summary: summary(&m) },
            "contextCompaction" => Item::Compaction,
            "commandExecution" => Item::Tool(command(&m)),
            "fileChange" => Item::Tool(file_change(&m)),
            "mcpToolCall" => Item::Tool(mcp(&m)),
            "webSearch" => Item::Tool(web_search(&m)),
            "collabAgentToolCall" => Item::Tool(collab(&m)),
            "subAgentActivity" => Item::Tool(sub_agent(&m)),
            "plan" => {
                let plan = text(&m, "text").unwrap_or_default();
                Item::Tool(Tool { name: kind, arg: one_line(&plan), output: Some(plan), ..Default::default() })
            }
            "imageView" => {
                let path = text(&m, "path").unwrap_or_default();
                Item::Tool(Tool { name: kind, arg: one_line(&path), fields: field("path", &path), ..Default::default() })
            }
            "sleep" => {
                let ms = int(&m, "durationMs").map(|ms| ms.to_string()).unwrap_or_default();
                let arg = if ms.is_empty() { String::new() } else { format!("{ms} ms") };
                Item::Tool(Tool { name: kind, arg, fields: field("durationMs", &ms), ..Default::default() })
            }
            _ => Item::Tool(unknown(kind, &m)),
        }
    }

    /// The item's searchable texts by part (`ItemAddress::part`), with the kind an index row of
    /// it has; `None` for the tool texts the index leaves out (a tool's fields, then its
    /// output). Empty texts are left out, except user input, which opens a turn either way.
    pub fn texts(&self) -> Vec<(u32, Option<TextKind>, &str)> {
        match self {
            Item::User { text, .. } => vec![(0, Some(TextKind::Prompt), text.as_str())],
            Item::Agent { text, .. } if !text.is_empty() => vec![(0, Some(TextKind::Reply), text.as_str())],
            Item::Reasoning { summary } if !summary.is_empty() => vec![(0, Some(TextKind::Thinking), summary.as_str())],
            Item::Tool(tool) => {
                let fields = tool.fields.iter().map(|(_, v)| v.as_str());
                fields.chain(tool.output.as_deref()).enumerate().filter(|(_, t)| !t.is_empty()).map(|(i, t)| (i as u32, None, t)).collect()
            }
            Item::Unreadable { raw, .. } => vec![(0, None, raw.as_str())],
            _ => Vec::new(),
        }
    }

    /// What a search looks at in the item (`search::codex`): `texts()`, each with who it is from
    /// and its label, as a Claude transcript's pieces have them (`search::regex::iter_texts`).
    /// User input and an agent message have no label, a reasoning summary is `thinking`; a tool's
    /// field is `tool_use:<name>` (the name its card shows: the item type, an MCP call's own tool),
    /// its output `tool_result`; a damaged item's JSON is a field of `tool_use:<its type>`, as its
    /// card shows it.
    pub fn search_texts(&self) -> Vec<SearchText<'_>> {
        self.texts()
            .into_iter()
            .map(|(part, kind, text)| {
                let (role, label, field) = match (kind, self) {
                    (Some(TextKind::Prompt), _) => (MatchRole::User, String::new(), None),
                    (Some(TextKind::Thinking), _) => (MatchRole::Assistant, "thinking".to_string(), None),
                    (Some(_), _) => (MatchRole::Assistant, String::new(), None),
                    (None, Item::Tool(tool)) => match tool.fields.get(part as usize) {
                        Some((kind, _)) => (MatchRole::Tool, format!("tool_use:{}", tool.name), Some(kind.clone())),
                        None => (MatchRole::Tool, "tool_result".to_string(), None),
                    },
                    (None, Item::Unreadable { item_type, .. }) => (MatchRole::Tool, format!("tool_use:{item_type}"), Some(ToolLineKind::Field("item_json".into()))),
                    (None, _) => (MatchRole::Tool, String::new(), None),
                };
                SearchText { part, role, label, text, field }
            })
            .collect()
    }

    /// The files it changed, for "changed files": only a completed file change's.
    pub fn changed_files(&self) -> &[String] {
        match self {
            Item::Tool(tool) => &tool.changed,
            _ => &[],
        }
    }
}

/// An item's place in a thread's reading order, for `MessageRow::byte_offset`: the part of the
/// view it is in (`HistoryView::prefix` index, the thread's own after them), its turn's place
/// among the part's turns (`HistoryTurn::order`: turns tied on an ordinal keep their items
/// together), then its own ordinal. Places and ordinals above 2^28 share the last place.
pub fn reading_key(part: usize, turn_rank: usize, ordinal: i64) -> u64 {
    const MAX: i64 = (1 << 28) - 1;
    ((part.min(127) as u64) << 56) | ((turn_rank.min(MAX as usize) as u64) << 28) | ordinal.clamp(0, MAX) as u64
}

/// The index rows of an item at reading place `key`: user input is a `prompt`, an agent message
/// a `reply`, a reasoning summary `thinking`; tools have none.
pub fn message_rows(item: &HistoryItem, parsed: &Item, key: u64) -> Vec<MessageRow> {
    parsed
        .texts()
        .into_iter()
        .filter_map(|(part, kind, text)| {
            let kind = kind?;
            let role = if kind == TextKind::Prompt { Role::User } else { Role::Assistant };
            Some(MessageRow {
                uuid: item.item_id.clone(),
                parent_uuid: None,
                role,
                kind,
                ts: item.created_ms.unwrap_or(0),
                text: text.to_string(),
                is_meta: false,
                byte_offset: key,
                byte_len: 0,
                model: None,
                input_tokens: None,
                output_tokens: None,
                at: MessageAt::Item(ItemAddress { turn_id: item.turn_id.clone(), item_id: item.item_id.clone(), part }),
            })
        })
        .collect()
}

fn user(m: &Members) -> Item {
    let mut texts = Vec::new();
    let mut attachments = Vec::new();
    for part in objects(m, "content") {
        match text(&part, "type").as_deref() {
            Some("text") => texts.extend(text(&part, "text")),
            Some("skill") => attachments.push(format!("skill {}", text(&part, "name").unwrap_or_default()).trim_end().to_string()),
            Some("localImage" | "image") => attachments.push("image".to_string()),
            Some(other) => attachments.push(other.to_string()),
            None => {}
        }
    }
    Item::User { text: texts.join("\n\n"), attachments }
}

/// The summary's parts, as strings or as objects with a `text`, joined.
fn summary(m: &Members) -> String {
    let parts: Vec<String> = raws(m, "summary")
        .into_iter()
        .filter_map(|raw| serde_json::from_str::<String>(raw.get()).ok().or_else(|| members(raw.get()).and_then(|p| text(&p, "text"))))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    parts.join("\n\n")
}

fn command(m: &Members) -> Tool {
    let action = objects(m, "commandActions").into_iter().find_map(|a| text(&a, "command"));
    let command = text(m, "command").map(|c| unwrap_shell(&c)).or(action).unwrap_or_default();
    let status = text(m, "status");
    let mut fields = vec![(ToolLineKind::Command, command.clone())];
    fields.extend(field("cwd", &text(m, "cwd").unwrap_or_default()));
    Tool {
        name: "commandExecution".into(),
        arg: one_line(&command),
        fields,
        output: Some(text(m, "aggregatedOutput").unwrap_or_default()),
        failed: int(m, "exitCode").is_some_and(|code| code != 0) || failed(status.as_deref()),
        changed: Vec::new(),
    }
}

/// The command a shell was asked to run: `/bin/zsh -lc '…'` as Codex records it, unquoted.
fn unwrap_shell(command: &str) -> String {
    for shell in ["/bin/zsh", "/bin/bash", "/bin/sh", "zsh", "bash", "sh"] {
        for flag in [" -lc ", " -c "] {
            if let Some(quoted) = command.strip_prefix(shell).and_then(|r| r.strip_prefix(flag)) {
                if let Some(inner) = quoted.strip_prefix('\'').and_then(|q| q.strip_suffix('\'')) {
                    return inner.replace("'\\''", "'");
                }
                return quoted.to_string();
            }
        }
    }
    command.to_string()
}

fn file_change(m: &Members) -> Tool {
    let status = text(m, "status");
    let mut paths = Vec::new();
    let mut lines = Vec::new();
    let mut diffs = Vec::new();
    let mut changed = Vec::new();
    for change in objects(m, "changes") {
        let path = text(&change, "path").unwrap_or_default();
        let kind = change.get("kind").and_then(|raw| members(raw.get()));
        let what = kind.as_ref().and_then(|k| text(k, "type")).unwrap_or_default();
        let moved = kind.as_ref().and_then(|k| text(k, "move_path")).filter(|p| !p.is_empty());
        lines.push(match &moved {
            Some(to) => format!("{what} {path} → {to}"),
            None => format!("{what} {path}").trim().to_string(),
        });
        diffs.extend(text(&change, "diff").filter(|d| !d.is_empty()));
        if !path.is_empty() {
            paths.push(path.clone());
            changed.push(path);
        }
        changed.extend(moved);
    }
    let completed = status.as_deref() == Some("completed");
    Tool {
        name: "fileChange".into(),
        arg: one_line(&paths.join(", ")),
        fields: field("changes", &lines.join("\n")),
        output: Some(diffs.join("\n")),
        failed: failed(status.as_deref()),
        changed: if completed { changed } else { Vec::new() },
    }
}

fn mcp(m: &Members) -> Tool {
    let name = text(m, "tool").filter(|t| !t.is_empty()).unwrap_or_else(|| "mcpToolCall".into());
    let mut fields = field("server", &text(m, "server").unwrap_or_default());
    let arguments = m.get("arguments").and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok());
    let mut first = None;
    match &arguments {
        Some(Value::Object(args)) => {
            for (key, value) in args {
                let value = stringify(value);
                first = first.or_else(|| (!value.is_empty()).then(|| value.clone()));
                fields.push((ToolLineKind::Field(key.clone()), value));
            }
        }
        Some(Value::Null) | None => {}
        Some(other) => fields.extend(field("arguments", &stringify(other))),
    }
    let result = m.get("result").and_then(|raw| members(raw.get()));
    let output: Vec<String> = result.map(|r| objects(&r, "content").into_iter().filter_map(|c| text(&c, "text")).collect()).unwrap_or_default();
    let error = m.get("error").and_then(|raw| members(raw.get())).and_then(|e| text(&e, "message"));
    let output = match &error {
        Some(e) if output.is_empty() => e.clone(),
        _ => output.join("\n"),
    };
    Tool { arg: one_line(first.as_deref().unwrap_or("")), name, fields, output: Some(output), failed: error.is_some() || failed(text(m, "status").as_deref()), changed: Vec::new() }
}

fn web_search(m: &Members) -> Tool {
    let query = text(m, "query").unwrap_or_default();
    let results: Vec<String> = objects(m, "results")
        .into_iter()
        .map(|r| ["title", "url", "snippet"].iter().filter_map(|k| text(&r, k)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n"))
        .filter(|r| !r.is_empty())
        .collect();
    Tool { name: "webSearch".into(), arg: one_line(&query), fields: field("query", &query), output: Some(results.join("\n\n")), ..Default::default() }
}

pub(crate) fn related_threads(item: &HistoryItem) -> Vec<String> {
    if !matches!(item.item_type.as_str(), "" | "collabAgentToolCall" | "subAgentActivity") {
        return Vec::new();
    }
    let Some(m) = members(&item.json) else { return Vec::new() };
    let kind = if item.item_type.is_empty() { text(&m, "type").unwrap_or_default() } else { item.item_type.clone() };
    match kind.as_str() {
        "collabAgentToolCall" => receivers(&m),
        "subAgentActivity" => text(&m, "agentThreadId").into_iter().collect(),
        _ => Vec::new(),
    }
}

fn receivers(m: &Members) -> Vec<String> {
    raws(m, "receiverThreadIds").into_iter().filter_map(|raw| serde_json::from_str(raw.get()).ok()).collect()
}

fn collab(m: &Members) -> Tool {
    let tool = text(m, "tool").unwrap_or_default();
    let receivers = receivers(m);
    let mut fields = field("tool", &tool);
    fields.extend(field("receiverThreadIds", &receivers.join(", ")));
    fields.extend(field("prompt", &text(m, "prompt").unwrap_or_default()));
    Tool { name: "collabAgentToolCall".into(), arg: one_line(&tool), fields, failed: failed(text(m, "status").as_deref()), ..Default::default() }
}

fn sub_agent(m: &Members) -> Tool {
    let kind = text(m, "kind").unwrap_or_default();
    let path = text(m, "agentPath").unwrap_or_default();
    let mut fields = field("kind", &kind);
    fields.extend(field("agentThreadId", &text(m, "agentThreadId").unwrap_or_default()));
    fields.extend(field("agentPath", &path));
    Tool { name: "subAgentActivity".into(), arg: one_line(&format!("{kind} {path}")), fields, ..Default::default() }
}

/// A type this version does not know: its name, and every text in it (keys joined by `.`), in
/// the order written.
fn unknown(name: String, m: &Members) -> Tool {
    let mut leaves = Vec::new();
    let mut keys: Vec<&String> = m.keys().collect();
    // the members are in a map: put them back in the order written
    keys.sort_by_key(|k| m[*k].get().as_ptr() as usize);
    for key in keys.into_iter().filter(|k| !matches!(k.as_str(), "type" | "id")) {
        // a member no JSON reader holds is left out on its own
        if let Ok(value) = serde_json::from_str::<Value>(m[key].get()) {
            strings(key, &value, &mut leaves);
        }
    }
    let arg = leaves.first().map(|(_, v)| one_line(v)).unwrap_or_default();
    Tool { name, arg, fields: leaves.into_iter().map(|(k, v)| (ToolLineKind::Field(k), v)).collect(), ..Default::default() }
}

fn strings(path: &str, value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::String(s) if !s.trim().is_empty() => out.push((path.to_string(), s.clone())),
        Value::Array(items) => items.iter().for_each(|v| strings(path, v, out)),
        Value::Object(map) => map.iter().for_each(|(k, v)| strings(&format!("{path}.{k}"), v, out)),
        _ => {}
    }
}

fn failed(status: Option<&str>) -> bool {
    matches!(status, Some("failed" | "declined"))
}

/// A field line, none when empty.
fn field(key: &str, value: &str) -> Vec<(ToolLineKind, String)> {
    match value.is_empty() {
        true => Vec::new(),
        false => vec![(ToolLineKind::Field(key.to_string()), value.to_string())],
    }
}

/// Member `key` when it is an array: its elements, each as raw JSON.
fn raws<'a>(m: &Members<'a>, key: &str) -> Vec<&'a RawValue> {
    m.get(key).and_then(|raw| serde_json::from_str::<Vec<&RawValue>>(raw.get()).ok()).unwrap_or_default()
}

/// The objects of array member `key`.
fn objects<'a>(m: &Members<'a>, key: &str) -> Vec<Members<'a>> {
    raws(m, key).into_iter().filter_map(|raw| members(raw.get())).collect()
}

fn stringify(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The first line, whitespace runs as one space, at most `ARG_CHARS` characters.
pub(crate) fn one_line(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    line.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(ARG_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, json: &str) -> Item {
        Item::parse(&HistoryItem { item_type: kind.into(), json: json.into(), ..Default::default() })
    }

    #[test]
    fn a_shell_command_is_shown_as_typed() {
        assert_eq!(unwrap_shell("/bin/zsh -lc 'cargo test'"), "cargo test");
        assert_eq!(unwrap_shell(r"/bin/zsh -lc 'echo '\''hi'\'''"), "echo 'hi'");
        assert_eq!(unwrap_shell("ls -la"), "ls -la");
    }

    #[test]
    fn a_field_of_another_type_is_that_field_unknown() {
        let Item::Tool(t) = item("commandExecution", r#"{"command":7,"commandActions":[{"command":"ls"}],"aggregatedOutput":"x","exitCode":"no"}"#) else { panic!() };
        assert_eq!((t.arg.as_str(), t.output.as_deref(), t.failed), ("ls", Some("x"), false));
        assert_eq!(item("agentMessage", r#"{"text":"  hi  ","phase":null}"#), Item::Agent { text: "hi".into(), final_answer: true });
        assert_eq!(item("reasoning", r#"{"summary":["a",{"text":"b"},3,"  "]}"#), Item::Reasoning { summary: "a\n\nb".into() });
        assert_eq!(item("userMessage", r#"{"content":"oops"}"#), Item::User { text: String::new(), attachments: Vec::new() });
        assert!(matches!(item("agentMessage", "[1]"), Item::Unreadable { .. }));
    }

    #[test]
    fn the_reading_key_orders_by_part_then_turn_then_item() {
        let keys = [reading_key(0, 1, 2), reading_key(0, 1, 9), reading_key(0, 5, 3), reading_key(1, 0, 0), reading_key(1, usize::MAX, -4)];
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "{keys:?}");
    }
}

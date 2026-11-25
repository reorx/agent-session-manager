//! Antigravity CLI's side files:
//! - `history.jsonl`: prompt history (`{display, timestamp (ms), workspace, conversationId?, type?}`).
//!   First prompts lack `conversationId`; lines with `type == "slash_command"` are ignored.
//! - `annotations/<id>.pbtxt`: protobuf text format title fallback (`title:"..."`).

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;

use anyhow::{Context, Result};
use memchr::memmem;
use serde::Deserialize;

use super::date_ms;

/// One follow-up prompt from agy's `history.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    /// Unix ms; `None` when the line's timestamp is missing or invalid.
    pub ts: Option<i64>,
    pub text: String,
    pub workspace: Option<String>,
}

#[derive(Deserialize)]
struct HistoryLine {
    #[serde(default, rename = "conversationId")]
    conversation_id: Option<String>,
    #[serde(default, deserialize_with = "time_field")]
    timestamp: Option<i64>,
    #[serde(default)]
    display: String,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

/// Degrade any non-i64 or huge JSON number to `None` without dropping the line.
fn time_field<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Option<i64>, D::Error> {
    let raw = <&serde_json::value::RawValue>::deserialize(deserializer)?;
    Ok(serde_json::from_str(raw.get()).ok())
}

/// Prompts of `history.jsonl` grouped by `conversationId`, oldest first (unknown times last in file
/// order). Returns `Ok(None)` when the file does not exist. Slash commands and lines without
/// `conversationId` are skipped.
pub fn read_history(path: &Path) -> Result<Option<HashMap<String, Vec<Prompt>>>> {
    let Some(bytes) = read_if_there(path)? else { return Ok(None) };
    let mut out: HashMap<String, Vec<Prompt>> = HashMap::new();
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(row) = serde_json::from_slice::<HistoryLine>(line) else { continue };
        if row.kind.as_deref() == Some("slash_command") {
            continue;
        }
        let Some(cid) = row.conversation_id.filter(|s| !s.is_empty()) else { continue };
        let ts = row.timestamp.and_then(date_ms);
        let workspace = row.workspace.filter(|w| !w.trim().is_empty());
        out.entry(cid).or_default().push(Prompt { ts, text: row.display, workspace });
    }
    for prompts in out.values_mut() {
        prompts.sort_by_key(|p| p.ts.unwrap_or(i64::MAX));
    }
    Ok(Some(out))
}

/// Titles from `annotations/<id>.pbtxt` (`title:"..."`). Returns `Ok(None)` when the directory
/// does not exist; returns `Err` if the directory exists but cannot be read. Individual unreadable
/// or malformed files are skipped.
pub fn read_annotations(dir: &Path) -> Result<Option<HashMap<String, String>>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", dir.display())),
    };
    let mut out = HashMap::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".pbtxt")).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        if let Some(title) = parse_pbtxt_title(&text) {
            out.insert(id.to_string(), title);
        }
    }
    Ok(Some(out))
}

/// Parse `title:"..."` (protobuf text format) with standard string escapes (`\"`, `\\`, `\n`, `\r`,
/// `\t`, `\xHH`, octal `\OOO`, and raw UTF-8).
pub fn parse_pbtxt_title(text: &str) -> Option<String> {
    for line in text.lines() {
        let rest = line.trim();
        let Some(after_key) = rest.strip_prefix("title") else { continue };
        let Some(after_colon) = after_key.trim_start().strip_prefix(':') else { continue };
        let after_colon = after_colon.trim_start();
        let Some(quote) = after_colon.as_bytes().first().copied() else { continue };
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        if let Some(decoded) = unescape_pbtxt_string(&after_colon[1..], quote) {
            let trimmed = decoded.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

#[derive(Deserialize)]
struct TranscriptTypeOnly {
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

/// Count `type == "USER_INPUT"` lines in an agy transcript (`transcript_full.jsonl` or
/// `transcript.jsonl`), streaming line by line with a byte prefilter so non-matching lines are
/// never JSON-parsed. Malformed JSON lines are skipped.
pub fn count_user_inputs(path: &Path) -> Result<u32> {
    let file = std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let finder = memmem::Finder::new(b"USER_INPUT");
    let mut buf = Vec::with_capacity(4096);
    let mut count: u32 = 0;
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        if finder.find(&buf).is_none() {
            continue;
        }
        if let Ok(row) = serde_json::from_slice::<TranscriptTypeOnly>(&buf) {
            if row.kind.as_deref() == Some("USER_INPUT") {
                count = count.saturating_add(1);
            }
        }
    }
    Ok(count)
}

fn unescape_pbtxt_string(s: &str, quote: u8) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == quote {
            return Some(String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()));
        }
        if b == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'\\' => out.push(b'\\'),
                b'"' => out.push(b'"'),
                b'\'' => out.push(b'\''),
                b'x' | b'X' if i + 2 < bytes.len() => {
                    if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                        out.push((h << 4) | l);
                        i += 2;
                    } else {
                        out.push(bytes[i]);
                    }
                }
                c @ b'0'..=b'7' => {
                    let mut val = (c - b'0') as u32;
                    let mut count = 1;
                    while count < 3 && i + 1 < bytes.len() && (b'0'..=b'7').contains(&bytes[i + 1]) {
                        i += 1;
                        val = (val << 3) | ((bytes[i] - b'0') as u32);
                        count += 1;
                    }
                    out.push((val & 0xff) as u8);
                }
                other => out.push(other),
            }
            i += 1;
        } else {
            out.push(b);
            i += 1;
        }
    }
    None
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn read_if_there(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_filters_slash_commands_and_no_id_and_degrades_timestamps() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("history.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"display":"/usage","timestamp":1793755852995,"workspace":"/p","type":"slash_command"}"#, "\n",
                r#"{"display":"/model","timestamp":1793755852996,"workspace":"/p","conversationId":"a","type":"slash_command"}"#, "\n",
                r#"{"display":"first prompt","timestamp":1793755852997,"workspace":"/p"}"#, "\n",
                r#"{"display":"second","timestamp":1793755860000,"workspace":"/p","conversationId":"a"}"#, "\n",
                r#"{"display":"first","timestamp":1793755855000,"workspace":"/p","conversationId":"a"}"#, "\n",
                r#"{"display":"bad ts","timestamp":"nope","conversationId":"b"}"#, "\n",
                r#"{"display":"huge ts","timestamp":9223372036854775808,"conversationId":"b"}"#, "\n",
                "garbage\n",
            ),
        )
        .unwrap();
        let by = read_history(&path).unwrap().unwrap();
        assert_eq!(by.len(), 2);
        assert_eq!(by["a"].iter().map(|p| (p.ts, p.text.as_str())).collect::<Vec<_>>(), [
            (Some(1_793_755_855_000), "first"),
            (Some(1_793_755_860_000), "second"),
        ]);
        assert_eq!(by["b"].iter().map(|p| (p.ts, p.text.as_str())).collect::<Vec<_>>(), [
            (None, "bad ts"),
            (None, "huge ts"),
        ]);
        assert_eq!(read_history(&tmp.path().join("missing")).unwrap(), None);
    }

    #[test]
    fn pbtxt_title_unescapes_quotes_and_octal_utf8() {
        assert_eq!(parse_pbtxt_title(r#"title:"General Greeting""#), Some("General Greeting".into()));
        assert_eq!(parse_pbtxt_title(r#"title:"Say \"hi\" \\ now""#), Some(r#"Say "hi" \ now"#.into()));
        // UTF-8 bytes for "中" = E4 B8 AD = \344\270\255
        assert_eq!(parse_pbtxt_title(r#"title:"\344\270\255\346\226\207""#), Some("中文".into()));
        assert_eq!(parse_pbtxt_title(r#"title:"""#), None);
    }

    #[test]
    fn pbtxt_title_skips_other_keys_starting_with_title() {
        assert_eq!(
            parse_pbtxt_title("title_source: \"auto\"\ntitle_version: 2\ntitle:\"Real Title\"\n"),
            Some("Real Title".into())
        );
        assert_eq!(parse_pbtxt_title("title:\ntitle:\"After Empty\"\n"), Some("After Empty".into()));
    }

    #[test]
    fn count_user_inputs_counts_only_user_input_type_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("transcript_full.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"step_index":0,"type":"USER_INPUT","content":"hello"}"#, "\n",
                r#"{"step_index":1,"type":"PLANNER_RESPONSE","content":"USER_INPUT in text"}"#, "\n",
                r#"{"step_index":2,"type":"GENERIC","content":"tool"}"#, "\n",
                "broken json with USER_INPUT\n",
                r#"{"step_index":3,"type":"USER_INPUT","content":"second"}"#, "\n",
            ),
        )
        .unwrap();
        assert_eq!(count_user_inputs(&path).unwrap(), 2);
    }
}

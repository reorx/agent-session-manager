//! Codex's two side files in its home: `history.jsonl`, every prompt typed into a terminal or
//! client session (`{session_id, ts, text}`, `ts` in seconds), which Codex keeps when it deletes
//! a thread; and `session_index.jsonl`, a line per rename (`{id, thread_name, updated_at}`), the
//! last one for a thread counting.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

/// A prompt of `history.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    /// Unix ms.
    pub ts: i64,
    pub text: String,
}

#[derive(Deserialize)]
struct HistoryLine {
    session_id: String,
    ts: i64,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct IndexLine {
    id: String,
    #[serde(default)]
    thread_name: Option<String>,
}

/// The prompts of `history.jsonl` by thread, oldest first; `None` when there is no such file
/// (whether that says anything is the caller's to decide). Lines that do not parse, or whose time
/// is no date, are skipped.
pub fn read_history(path: &Path) -> Result<Option<HashMap<String, Vec<Prompt>>>> {
    let Some(bytes) = read_if_there(path)? else { return Ok(None) };
    let mut out: HashMap<String, Vec<Prompt>> = HashMap::new();
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(row) = serde_json::from_slice::<HistoryLine>(line) else { continue };
        let Some(ts) = super::date_ms_of_secs(row.ts) else { continue };
        if row.session_id.is_empty() {
            continue;
        }
        out.entry(row.session_id).or_default().push(Prompt { ts, text: row.text });
    }
    for prompts in out.values_mut() {
        prompts.sort_by_key(|p| p.ts);
    }
    Ok(Some(out))
}

/// Each thread's name in `session_index.jsonl`: its last line; an empty name clears it. No file:
/// no names (Codex writes it with the first rename).
pub fn read_session_index(path: &Path) -> Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    let Some(bytes) = read_if_there(path)? else { return Ok(out) };
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(row) = serde_json::from_slice::<IndexLine>(line) else { continue };
        match row.thread_name.filter(|n| !n.trim().is_empty()) {
            Some(name) => out.insert(row.id, name),
            None => out.remove(&row.id),
        };
    }
    Ok(out)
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
    fn the_last_rename_counts_and_an_empty_one_clears_the_name() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session_index.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"id":"a","thread_name":"one","updated_at":"x"}"#, "\n",
                r#"{"id":"b","thread_name":"bee","updated_at":"x"}"#, "\n",
                r#"{"id":"a","thread_name":"two","updated_at":"x"}"#, "\n",
                r#"{"id":"b","thread_name":"","updated_at":"x"}"#, "\n",
                "garbage\n"
            ),
        )
        .unwrap();
        let names = read_session_index(&path).unwrap();
        assert_eq!(names.get("a").map(String::as_str), Some("two"));
        assert!(!names.contains_key("b"));
        assert!(read_session_index(&tmp.path().join("none")).unwrap().is_empty());
    }

    #[test]
    fn prompts_are_grouped_by_thread_in_time_order() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("history.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"session_id":"a","ts":20,"text":"second"}"#, "\n",
                r#"{"session_id":"a","ts":10,"text":"first"}"#, "\n",
                "not json\n",
                r#"{"session_id":"b","ts":5,"text":"b"}"#, "\n",
                r#"{"session_id":"c","ts":9223372036854775807,"text":"no date"}"#, "\n",
                r#"{"session_id":"c","ts":-5,"text":"no date either"}"#, "\n"
            ),
        )
        .unwrap();
        let by = read_history(&path).unwrap().unwrap();
        assert_eq!(by["a"].iter().map(|p| (p.ts, p.text.as_str())).collect::<Vec<_>>(), [(10_000, "first"), (20_000, "second")]);
        assert_eq!(by.len(), 2, "{by:?}");
        assert_eq!(read_history(&tmp.path().join("none")).unwrap(), None);
    }
}

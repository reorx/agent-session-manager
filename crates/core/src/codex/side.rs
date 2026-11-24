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
    /// Unix ms; `None` when the line's time is no date.
    pub ts: Option<i64>,
    pub text: String,
}

#[derive(Deserialize)]
struct HistoryLine {
    session_id: String,
    /// Unix seconds. Whatever its value (wider than any JSON reader holds, a fraction, a string,
    /// another type, none) it is at most a time not known, never a line to drop: `time_field`.
    #[serde(default, deserialize_with = "time_field")]
    ts: Option<i64>,
    #[serde(default)]
    text: String,
}

/// A time field degrades on its own, like `transcript.rs::cache_field`: its JSON is taken whole
/// as raw text (a number is not converted, so 310 digits or `1e400` cannot fail the line), then
/// read as an i64 apart; anything else is a time not known.
fn time_field<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Option<i64>, D::Error> {
    let raw = <&serde_json::value::RawValue>::deserialize(deserializer)?;
    Ok(serde_json::from_str(raw.get()).ok())
}

/// `updated_at` is not read: an unknown field is skipped without converting its value, so no
/// value of it can fail the line (`a_time_field_of_any_value_is_only_a_time_not_known`).
#[derive(Deserialize)]
struct IndexLine {
    id: String,
    #[serde(default)]
    thread_name: Option<String>,
}

/// The prompts of `history.jsonl` by thread, oldest first, those of no known time last (in the
/// file's order); `None` when there is no such file (whether that says anything is the caller's
/// to decide). Lines that do not parse, or name no thread, are skipped; a line whose time is no
/// date (out of range, or no i64 at all) still counts for its thread, with no time.
pub fn read_history(path: &Path) -> Result<Option<HashMap<String, Vec<Prompt>>>> {
    let Some(bytes) = read_if_there(path)? else { return Ok(None) };
    let mut out: HashMap<String, Vec<Prompt>> = HashMap::new();
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(row) = serde_json::from_slice::<HistoryLine>(line) else { continue };
        if row.session_id.is_empty() {
            continue;
        }
        let ts = row.ts.and_then(super::date_ms_of_secs);
        out.entry(row.session_id).or_default().push(Prompt { ts, text: row.text });
    }
    for prompts in out.values_mut() {
        prompts.sort_by_key(|p| p.ts.unwrap_or(i64::MAX));
    }
    Ok(Some(out))
}

/// Each thread's name in `session_index.jsonl`: its last line; an empty name clears it. `None`
/// when there is no such file (Codex writes it with the first rename; whether its absence says
/// anything is the caller's to decide).
pub fn read_session_index(path: &Path) -> Result<Option<HashMap<String, String>>> {
    let mut out = HashMap::new();
    let Some(bytes) = read_if_there(path)? else { return Ok(None) };
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(row) = serde_json::from_slice::<IndexLine>(line) else { continue };
        match row.thread_name.filter(|n| !n.trim().is_empty()) {
            Some(name) => out.insert(row.id, name),
            None => out.remove(&row.id),
        };
    }
    Ok(Some(out))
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
        let names = read_session_index(&path).unwrap().unwrap();
        assert_eq!(names.get("a").map(String::as_str), Some("two"));
        assert!(!names.contains_key("b"));
        assert_eq!(read_session_index(&tmp.path().join("none")).unwrap(), None);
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
                r#"{"session_id":"c","ts":-5,"text":"no date either"}"#, "\n",
                r#"{"session_id":"d","ts":9223372036854775808,"text":"wider than i64"}"#, "\n",
                r#"{"session_id":"d","ts":1789900200.5,"text":"a fraction"}"#, "\n",
                r#"{"session_id":"d","ts":"1789900200","text":"a string"}"#, "\n",
                r#"{"session_id":"d","text":"no time"}"#, "\n",
                r#"{"session_id":"d","ts":1e400,"text":"past f64"}"#, "\n",
                r#"{"session_id":"d","ts":{"s":1},"text":"an object"}"#, "\n",
                r#"{"ts":10,"text":"no thread"}"#, "\n"
            ),
        )
        .unwrap();
        // a whole number no JSON reader holds
        let wide = format!(r#"{{"session_id":"d","ts":{},"text":"310 digits"}}"#, "9".repeat(310));
        std::fs::write(&path, [std::fs::read_to_string(&path).unwrap(), wide, "\n".into()].concat()).unwrap();
        let by = read_history(&path).unwrap().unwrap();
        assert_eq!(by["a"].iter().map(|p| (p.ts, p.text.as_str())).collect::<Vec<_>>(), [(Some(10_000), "first"), (Some(20_000), "second")]);
        let c: Vec<_> = by["c"].iter().map(|p| (p.ts, p.text.as_str())).collect();
        assert_eq!(c, [(None, "no date"), (None, "no date either")], "a time out of range is not known; the prompt counts");
        let d: Vec<_> = by["d"].iter().map(|p| (p.ts, p.text.as_str())).collect();
        assert_eq!(
            d,
            [(None, "wider than i64"), (None, "a fraction"), (None, "a string"), (None, "no time"), (None, "past f64"), (None, "an object"), (None, "310 digits")],
            "nor is a time of another type"
        );
        assert_eq!(by.len(), 4, "{by:?}");
        assert_eq!(read_history(&tmp.path().join("none")).unwrap(), None);
    }
}

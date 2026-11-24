//! The first line of a Codex rollout, its `session_meta`: who started the thread and how, and
//! what it was forked from, which no column of the state database has. Only that line is read in
//! this phase; the conversation is P2's.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

use crate::model::RolloutForm;

/// Past this, the first line is not read: `session_meta` carries the base instructions, tens of
/// kilobytes, never megabytes.
const FIRST_LINE_CAP: u64 = 8 << 20;

/// What a rollout's `session_meta` line says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionMeta {
    pub id: Option<String>,
    /// Unix ms the thread was created.
    pub created_ms: Option<i64>,
    pub cwd: Option<String>,
    pub originator: Option<String>,
    pub cli_version: Option<String>,
    /// As the state database keeps it: a word, or JSON such as `{"subagent":…}`.
    pub source: Option<String>,
    pub model_provider: Option<String>,
    pub thread_source: Option<String>,
    pub parent_thread_id: Option<String>,
    pub agent_nickname: Option<String>,
    pub agent_role: Option<String>,
    pub agent_path: Option<String>,
    /// The thread this one was forked from.
    pub forked_from: Option<String>,
    pub git_branch: Option<String>,
    pub git_sha: Option<String>,
    pub git_origin_url: Option<String>,
}

/// The `session_meta` of the rollout at `path`; `None` when its first line is something else.
pub fn read_session_meta(path: &Path, form: RolloutForm) -> Result<Option<SessionMeta>> {
    let file = std::fs::File::open(path)?;
    let line = match form {
        RolloutForm::Plain => first_line(file)?,
        RolloutForm::Compressed => first_line(zstd::stream::read::Decoder::new(file)?)?,
    };
    Ok(parse_session_meta(&line))
}

fn first_line(reader: impl Read) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    BufReader::new(reader.take(FIRST_LINE_CAP)).read_until(b'\n', &mut line)?;
    Ok(line)
}

/// The line read field by field (C22): each field's JSON is taken whole as raw text, then read
/// apart (`text`), so a value of another type, or a number no JSON reader holds (310 digits,
/// `1e400`), is that one field not known; fields not named here are skipped without their
/// numbers being converted. Read as one `Value`, such a number anywhere lost the whole line.
#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type", default, deserialize_with = "text")]
    kind: Option<String>,
    #[serde(borrow, default)]
    payload: Option<&'a RawValue>,
}

#[derive(Deserialize, Default)]
struct Payload<'a> {
    #[serde(default, deserialize_with = "text")]
    id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    timestamp: Option<String>,
    #[serde(default, deserialize_with = "text")]
    cwd: Option<String>,
    #[serde(default, deserialize_with = "text")]
    originator: Option<String>,
    #[serde(default, deserialize_with = "text")]
    cli_version: Option<String>,
    #[serde(borrow, default)]
    source: Option<&'a RawValue>,
    #[serde(default, deserialize_with = "text")]
    model_provider: Option<String>,
    #[serde(default, deserialize_with = "text")]
    thread_source: Option<String>,
    #[serde(default, deserialize_with = "text")]
    parent_thread_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    agent_nickname: Option<String>,
    #[serde(default, deserialize_with = "text")]
    agent_role: Option<String>,
    #[serde(default, deserialize_with = "text")]
    agent_path: Option<String>,
    #[serde(default, deserialize_with = "text")]
    forked_from_id: Option<String>,
    #[serde(borrow, default)]
    git: Option<&'a RawValue>,
}

#[derive(Deserialize, Default)]
struct Git {
    #[serde(default, deserialize_with = "text")]
    branch: Option<String>,
    #[serde(default, deserialize_with = "text")]
    commit_hash: Option<String>,
    #[serde(default, deserialize_with = "text")]
    repository_url: Option<String>,
}

/// A string field; any other value is not known.
fn text<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Option<String>, D::Error> {
    let raw = <&RawValue>::deserialize(deserializer)?;
    Ok(serde_json::from_str(raw.get()).ok())
}

fn parse_session_meta(line: &[u8]) -> Option<SessionMeta> {
    let line: Line = serde_json::from_slice(line).ok()?;
    if line.kind.as_deref() != Some("session_meta") {
        return None;
    }
    // a payload that is no object is a line that says nothing
    let p: Payload = line.payload.and_then(|raw| serde_json::from_str(raw.get()).ok()).unwrap_or_default();
    let git: Git = p.git.and_then(|raw| serde_json::from_str(raw.get()).ok()).unwrap_or_default();
    // a word, or JSON as the state database keeps it: re-serialized when it reads as JSON, as
    // written when it holds a number no reader holds
    let source = p.source.filter(|raw| raw.get() != "null").map(|raw| match serde_json::from_str::<Value>(raw.get()) {
        Ok(Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => raw.get().to_string(),
    });
    let parent = p.parent_thread_id.or_else(|| source.as_deref().and_then(structured_parent));
    Some(SessionMeta {
        id: p.id,
        created_ms: p.timestamp.as_deref().and_then(crate::format::parse_ts),
        cwd: p.cwd,
        originator: p.originator.filter(|o| !o.is_empty()),
        cli_version: p.cli_version,
        source,
        model_provider: p.model_provider,
        thread_source: p.thread_source,
        parent_thread_id: parent,
        agent_nickname: p.agent_nickname,
        agent_role: p.agent_role,
        agent_path: p.agent_path,
        forked_from: p.forked_from_id,
        git_branch: git.branch,
        git_sha: git.commit_hash,
        git_origin_url: git.repository_url,
    })
}

/// The parent of a subagent whose source is the structured
/// `{"subagent":{"thread_spawn":{"parent_thread_id":…}}}`.
pub fn structured_parent(source: &str) -> Option<String> {
    if !source.starts_with('{') {
        return None;
    }
    let v: Value = serde_json::from_str(source).ok()?;
    v.get("subagent")?.get("thread_spawn")?.get("parent_thread_id")?.as_str().map(str::to_string)
}

/// Whether a raw source is the structured subagent one.
pub fn is_subagent_source(source: &str) -> bool {
    source.starts_with('{') && serde_json::from_str::<Value>(source).is_ok_and(|v| v.get("subagent").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subagent_s_parent_is_in_its_structured_source() {
        let source = r#"{"subagent":{"thread_spawn":{"parent_thread_id":"p1","depth":1}}}"#;
        assert_eq!(structured_parent(source).as_deref(), Some("p1"));
        assert!(is_subagent_source(source));
        assert_eq!(structured_parent("cli"), None);
        assert!(!is_subagent_source(r#"{"custom":"x"}"#));
    }

    #[test]
    fn only_a_session_meta_line_is_read() {
        let line = br#"{"type":"session_meta","payload":{"id":"t","timestamp":"2026-09-20T10:00:00Z","cwd":"/p","originator":"","source":{"subagent":{"thread_spawn":{"parent_thread_id":"p"}}},"forked_from_id":"f","git":{"branch":"main"}}}"#;
        let meta = parse_session_meta(line).unwrap();
        assert_eq!((meta.id.as_deref(), meta.originator, meta.parent_thread_id.as_deref()), (Some("t"), None, Some("p")));
        assert_eq!((meta.forked_from.as_deref(), meta.git_branch.as_deref()), (Some("f"), Some("main")));
        assert_eq!(meta.created_ms, Some(1_789_898_400_000));
        assert_eq!(parse_session_meta(br#"{"type":"turn_context","payload":{}}"#), None);
        assert_eq!(parse_session_meta(b"not json"), None);
    }

    /// C22's class here: a value no JSON reader holds (310 digits, `1e400`) in the time field or
    /// in any other one is that field not known, never the whole `session_meta` lost; a field of
    /// another type than Codex writes is not known either. The source is kept as Codex wrote it.
    #[test]
    fn a_field_of_any_value_loses_only_itself() {
        let wide = "9".repeat(310);
        for (timestamp, extra) in [(wide.as_str(), "1"), ("1e400", "1e400"), (r#"{"s":1}"#, wide.as_str()), ("null", "[1e400]")] {
            let line = format!(
                r#"{{"type":"session_meta","payload":{{"id":"t","timestamp":{timestamp},"cwd":"/p","originator":7,"source":{{"subagent":{{"thread_spawn":{{"parent_thread_id":"p","depth":1}}}}}},"forked_from_id":"f","base_instructions":{{"size":{extra}}},"git":{{"branch":"main","commit_hash":{extra}}}}}}}"#
            );
            let meta = parse_session_meta(line.as_bytes()).unwrap_or_else(|| panic!("{timestamp:.12} / {extra:.12}: the line is lost"));
            assert_eq!((meta.id.as_deref(), meta.cwd.as_deref(), meta.created_ms, meta.originator), (Some("t"), Some("/p"), None, None), "{timestamp:.12}");
            assert_eq!((meta.parent_thread_id.as_deref(), meta.forked_from.as_deref()), (Some("p"), Some("f")), "{timestamp:.12}");
            assert_eq!((meta.git_branch.as_deref(), meta.git_sha), (Some("main"), None), "{timestamp:.12}");
            assert_eq!(meta.source.as_deref(), Some(r#"{"subagent":{"thread_spawn":{"parent_thread_id":"p","depth":1}}}"#));
        }
        // a source holding a number no reader holds: kept as written, its parent not known
        let line = format!(r#"{{"type":"session_meta","payload":{{"id":"t","source":{{"custom":{wide}}}}}}}"#);
        let meta = parse_session_meta(line.as_bytes()).unwrap();
        assert_eq!((meta.id.as_deref(), meta.source, meta.parent_thread_id), (Some("t"), Some(format!(r#"{{"custom":{wide}}}"#)), None));
    }
}

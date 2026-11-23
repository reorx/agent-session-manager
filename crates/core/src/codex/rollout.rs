//! The first line of a Codex rollout, its `session_meta`: who started the thread and how, and
//! what it was forked from, which no column of the state database has. Only that line is read in
//! this phase; the conversation is P2's.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use anyhow::Result;
use serde_json::Value;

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

fn parse_session_meta(line: &[u8]) -> Option<SessionMeta> {
    let record: Value = serde_json::from_slice(line).ok()?;
    if record.get("type")?.as_str()? != "session_meta" {
        return None;
    }
    let p = record.get("payload")?;
    let s = |key: &str| p.get(key).and_then(Value::as_str).map(str::to_string);
    let git = |key: &str| p.get("git").and_then(|g| g.get(key)).and_then(Value::as_str).map(str::to_string);
    let source = match p.get("source") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Null) | None => None,
        Some(other) => Some(other.to_string()),
    };
    let parent = s("parent_thread_id").or_else(|| source.as_deref().and_then(structured_parent));
    Some(SessionMeta {
        id: s("id"),
        created_ms: s("timestamp").as_deref().and_then(crate::format::parse_ts),
        cwd: s("cwd"),
        originator: s("originator").filter(|o| !o.is_empty()),
        cli_version: s("cli_version"),
        source,
        model_provider: s("model_provider"),
        thread_source: s("thread_source"),
        parent_thread_id: parent,
        agent_nickname: s("agent_nickname"),
        agent_role: s("agent_role"),
        agent_path: s("agent_path"),
        forked_from: s("forked_from_id"),
        git_branch: git("branch"),
        git_sha: git("commit_hash"),
        git_origin_url: git("repository_url"),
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
}

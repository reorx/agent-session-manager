//! The first line of a Codex rollout, its `session_meta`: who started the thread and how, and
//! what it was forked from, which no column of the state database has. Only that line is read in
//! this phase; the conversation is P2's.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use anyhow::Result;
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
    /// The ordinal it was forked at: `history_base.end_ordinal_exclusive`, else
    /// `forked_from_ordinal_exclusive` (`CodexThread::fork_base`).
    pub fork_base: Option<i64>,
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

/// Recognize a direct rollout by its header, also when the caller renamed the file.
pub fn transcript_header(path: &Path) -> Result<Option<(RolloutForm, SessionMeta)>> {
    let mut file = BufReader::new(std::fs::File::open(path)?);
    let form = if file.fill_buf()?.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        RolloutForm::Compressed
    } else {
        RolloutForm::Plain
    };
    let line = match form {
        RolloutForm::Plain => first_line(file)?,
        RolloutForm::Compressed => first_line(zstd::stream::read::Decoder::with_buffer(file)?)?,
    };
    Ok(parse_session_meta(&line).map(|meta| (form, meta)))
}

fn first_line(reader: impl Read) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    BufReader::new(reader.take(FIRST_LINE_CAP)).read_until(b'\n', &mut line)?;
    Ok(line)
}

/// The members of a JSON object, each value as its raw JSON text, read apart later (C22): a value
/// of another type, or a number no JSON reader holds (310 digits, `1e400`), is then that one field
/// not known, and a number of a member not read is never converted. A key written twice counts
/// with its last value, as a reader of the whole object takes it (C24); read into a struct, a
/// repeated key failed the whole object. `None` when `json` is no object.
pub(crate) type Members<'a> = HashMap<String, &'a RawValue>;

pub(crate) fn members(json: &str) -> Option<Members<'_>> {
    serde_json::from_str(json).ok()
}

/// Member `key` when it is a string; any other value is not known.
pub(crate) fn text(members: &Members, key: &str) -> Option<String> {
    members.get(key).and_then(|raw| serde_json::from_str(raw.get()).ok())
}

/// Member `key` when it is an integer an `i64` holds; any other value is not known.
pub(crate) fn int(members: &Members, key: &str) -> Option<i64> {
    members.get(key).and_then(|raw| serde_json::from_str(raw.get()).ok())
}

fn parse_session_meta(line: &[u8]) -> Option<SessionMeta> {
    let line = std::str::from_utf8(line).ok()?;
    let record = members(line)?;
    if text(&record, "type").as_deref() != Some("session_meta") {
        return None;
    }
    // no payload object, nothing read (C23): `None` keeps the scan from taking the line as the
    // rollout's first line read, so the next one reads it again
    let p = members(record.get("payload")?.get())?;
    let git = p.get("git").and_then(|raw| members(raw.get())).unwrap_or_default();
    // a word, or JSON as the state database keeps it: re-serialized when it reads as JSON, as
    // written when it holds a number no reader holds
    let source = p.get("source").filter(|raw| raw.get() != "null").map(|raw| match serde_json::from_str::<Value>(raw.get()) {
        Ok(Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => raw.get().to_string(),
    });
    let parent = text(&p, "parent_thread_id").or_else(|| source.as_deref().and_then(structured_parent));
    Some(SessionMeta {
        id: text(&p, "id"),
        created_ms: text(&p, "timestamp").as_deref().and_then(crate::format::parse_ts),
        cwd: text(&p, "cwd"),
        originator: text(&p, "originator").filter(|o| !o.is_empty()),
        cli_version: text(&p, "cli_version"),
        source,
        model_provider: text(&p, "model_provider"),
        thread_source: text(&p, "thread_source"),
        parent_thread_id: parent,
        agent_nickname: text(&p, "agent_nickname"),
        agent_role: text(&p, "agent_role"),
        agent_path: text(&p, "agent_path"),
        fork_base: fork_base(&p),
        forked_from: text(&p, "forked_from_id"),
        git_branch: text(&git, "branch"),
        git_sha: text(&git, "commit_hash"),
        git_origin_url: text(&git, "repository_url"),
    })
}

/// Where a fork's history ends in its parent's: the base Codex rebuilds it from.
fn fork_base(payload: &Members) -> Option<i64> {
    let base = payload.get("history_base").and_then(|raw| members(raw.get()));
    base.and_then(|b| int(&b, "end_ordinal_exclusive")).or_else(|| int(payload, "forked_from_ordinal_exclusive"))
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
        // a field of a member not read, at any depth, is never converted
        let line = format!(r#"{{"type":"session_meta","payload":{{"id":"t","base_instructions":{{"a":[{wide}],"b":{{"c":1e400}}}},"cwd":"/p"}}}}"#);
        assert_eq!(parse_session_meta(line.as_bytes()).map(|m| (m.id, m.cwd)), Some((Some("t".into()), Some("/p".into()))));
        // a source holding a number no reader holds: kept as written, its parent not known
        let line = format!(r#"{{"type":"session_meta","payload":{{"id":"t","source":{{"custom":{wide}}}}}}}"#);
        let meta = parse_session_meta(line.as_bytes()).unwrap();
        assert_eq!((meta.id.as_deref(), meta.source, meta.parent_thread_id), (Some("t"), Some(format!(r#"{{"custom":{wide}}}"#)), None));
    }

    /// C24: a key written twice counts with its last value, as a reader of the whole line takes
    /// it (`serde_json::Value`), at the top, in the payload and in `git`, and the other fields
    /// stay: the line is read as before, not lost.
    #[test]
    fn a_repeated_key_counts_with_its_last_value_and_spoils_nothing_else() {
        let line = br#"{"type":"event_msg","type":"session_meta","payload":{"id":"old"},"payload":{"id":"t","cwd":"/before","cwd":"/after","forked_from_id":"f","git":{"branch":"a","branch":"main"},"git":{"branch":"x","branch":"dev","commit_hash":"c"}}}"#;
        let meta = parse_session_meta(line).expect("the line is read");
        assert_eq!((meta.id.as_deref(), meta.cwd.as_deref(), meta.forked_from.as_deref()), (Some("t"), Some("/after"), Some("f")));
        assert_eq!((meta.git_branch.as_deref(), meta.git_sha.as_deref()), (Some("dev"), Some("c")));
        let whole: Value = serde_json::from_slice(line).unwrap();
        assert_eq!((whole["payload"]["cwd"].as_str(), whole["payload"]["git"]["branch"].as_str()), (Some("/after"), Some("dev")), "as read whole");
        // the last `type` decides whether it is the session_meta at all
        assert_eq!(parse_session_meta(br#"{"type":"session_meta","type":"turn_context","payload":{"id":"t"}}"#), None);
    }

    /// C23: a `session_meta` line without a payload object says nothing (`None`), so the scan does
    /// not take it as the first line read; an object, even an empty one, is a payload read.
    #[test]
    fn a_first_line_without_a_payload_object_says_nothing() {
        for payload in ["", r#","payload":null"#, r#","payload":5"#, r#","payload":"x""#, r#","payload":[{"id":"t"}]"#] {
            let line = format!(r#"{{"type":"session_meta"{payload}}}"#);
            assert_eq!(parse_session_meta(line.as_bytes()), None, "{line}");
        }
        assert_eq!(parse_session_meta(br#"{"type":"session_meta","payload":{}}"#), Some(SessionMeta::default()));
    }
}

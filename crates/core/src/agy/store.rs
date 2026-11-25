//! Antigravity CLI's summary database (`conversation_summaries.db`), read-only.
//!
//! Uses the same read-only connection and `immutable=1` fallback rules as Codex
//! (`codex::store::open`): never uses `immutable=1` when `-wal` exists, when a rollback journal
//! holds an unfinished write, or when the directory is writable.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, NaiveDateTime, Utc};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OptionalExtension};

use super::date_ms;

/// Open `conversation_summaries.db` through a read-only connection (same rules as Codex).
pub fn open(path: &Path) -> Result<Connection> {
    crate::codex::store::open(path)
}

/// Optional facts decoded from `conversation_summaries.raw_summary` protobuf wire bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawSummary {
    /// Field 7 (Timestamp: seconds + nanos) -> unix ms.
    pub created_ms: Option<i64>,
    /// Field 9.4: git branch when field 9 appears exactly once (single workspace).
    pub git_branch: Option<String>,
    /// Field 17.5: parent conversation ID (fallback if column missing/empty).
    pub parent_id: Option<String>,
    /// Field 17.8.2: subagent role name (e.g. `"Shell Command Runner"`).
    pub agent_role: Option<String>,
}

/// One row of `conversation_summaries`, with field-level degradation for missing columns or
/// unexpected column types.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SummaryRow {
    pub id: String,
    pub title: Option<String>,
    pub preview: Option<String>,
    pub step_count: u32,
    pub last_modified_ms: Option<i64>,
    pub last_user_input_ms: Option<i64>,
    pub workspaces: Vec<String>,
    pub status: Option<String>,
    pub source: Option<String>,
    pub project_id: Option<String>,
    pub agent_name: Option<String>,
    pub parent_conversation_id: Option<String>,
    pub nesting_depth: u32,
    pub killed: bool,
    pub not_fully_idle: bool,
    pub group_id: Option<String>,
    pub raw: RawSummary,
}

/// What `conversation_summaries.db` holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SummaryRead {
    pub conversations: Vec<SummaryRow>,
    /// Optional `conversation_parents` (`conversation_id -> parent_id`).
    pub parents: HashMap<String, String>,
    /// Columns from `COLUMNS` missing in this database.
    pub missing: BTreeSet<&'static str>,
    /// Individual cell values that had invalid UTF-8 or unexpected types and were degraded.
    pub degraded_fields: usize,
}

const COLUMNS: &[&str] = &[
    "conversation_id",
    "title",
    "preview",
    "step_count",
    "last_modified_time",
    "last_user_input_time",
    "workspace_uris",
    "status",
    "source",
    "project_id",
    "agent_name",
    "parent_conversation_id",
    "nesting_depth",
    "killed",
    "not_fully_idle",
    "group_id",
    "raw_summary",
];

fn has_table(conn: &Connection, table: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1", [table], |_| Ok(())).optional()?.is_some())
}

/// Read every conversation from `conversation_summaries` (probing columns dynamically). Returns
/// `Ok(None)` when the database has no `conversation_summaries` table or no `conversation_id` column.
/// Invalid UTF-8 or type-mismatched cells degrade only that field (counted in `degraded_fields`),
/// never failing the row or the table.
pub fn read_summaries(conn: &Connection) -> Result<Option<SummaryRead>> {
    if !has_table(conn, "conversation_summaries")? {
        return Ok(None);
    }
    let mut degraded_fields = 0usize;
    let have = table_columns(conn, "conversation_summaries", &mut degraded_fields)?;
    if !have.contains("conversation_id") {
        return Ok(None);
    }
    let missing: BTreeSet<&'static str> = COLUMNS.iter().copied().filter(|c| !have.contains(*c)).collect();
    let select: Vec<String> = COLUMNS
        .iter()
        .map(|c| if missing.contains(c) { "NULL".to_string() } else { format!("\"{c}\"") })
        .collect();
    let sql = format!("SELECT {} FROM conversation_summaries ORDER BY conversation_id", select.join(", "));
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut conversations = Vec::new();
    while let Some(r) = rows.next()? {
        let values: Vec<Value> = (0..COLUMNS.len()).map(|i| read_cell(r, i, &mut degraded_fields)).collect();
        let row = row_of(&values, &mut degraded_fields);
        if !row.id.is_empty() {
            conversations.push(row);
        }
    }
    let parents = read_parents(conn, &mut degraded_fields)?;
    Ok(Some(SummaryRead { conversations, parents, missing, degraded_fields }))
}

fn table_columns(conn: &Connection, table: &str, degraded: &mut usize) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?;
    let mut rows = stmt.query([])?;
    let mut out = HashSet::new();
    while let Some(r) = rows.next()? {
        let v = read_cell(r, 0, degraded);
        if let Some(name) = text_cell(&v, degraded) {
            out.insert(name);
        }
    }
    Ok(out)
}

fn read_parents(conn: &Connection, degraded: &mut usize) -> Result<HashMap<String, String>> {
    if !has_table(conn, "conversation_parents")? {
        return Ok(HashMap::new());
    }
    let have = table_columns(conn, "conversation_parents", degraded)?;
    if !have.contains("conversation_id") || !have.contains("parent_id") {
        return Ok(HashMap::new());
    }
    let mut out = HashMap::new();
    let mut stmt = conn.prepare("SELECT conversation_id, parent_id FROM conversation_parents")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let c_val = read_cell(r, 0, degraded);
        let p_val = read_cell(r, 1, degraded);
        let child = text_cell(&c_val, degraded).filter(|s| !s.is_empty());
        let parent = text_cell(&p_val, degraded).filter(|s| !s.is_empty());
        if let (Some(c), Some(p)) = (child, parent) {
            out.insert(c, p);
        }
    }
    Ok(out)
}

fn read_cell(r: &rusqlite::Row<'_>, idx: usize, degraded: &mut usize) -> Value {
    match r.get_ref(idx) {
        Ok(ValueRef::Null) => Value::Null,
        Ok(ValueRef::Integer(n)) => Value::Integer(n),
        Ok(ValueRef::Real(f)) => Value::Real(f),
        Ok(ValueRef::Blob(b)) => Value::Blob(b.to_vec()),
        Ok(ValueRef::Text(b)) => match std::str::from_utf8(b) {
            Ok(s) => Value::Text(s.to_owned()),
            Err(_) => {
                *degraded += 1;
                Value::Null
            }
        },
        Err(_) => {
            *degraded += 1;
            Value::Null
        }
    }
}

fn row_of(values: &[Value], degraded: &mut usize) -> SummaryRow {
    let get = |name: &str| &values[COLUMNS.iter().position(|c| *c == name).unwrap()];
    let raw = match get("raw_summary") {
        Value::Null => RawSummary::default(),
        Value::Blob(bytes) => {
            if bytes.is_empty() {
                RawSummary::default()
            } else if decode_message(bytes).is_ok() {
                parse_raw_summary(bytes)
            } else {
                *degraded += 1;
                RawSummary::default()
            }
        }
        _ => {
            *degraded += 1;
            RawSummary::default()
        }
    };
    let workspaces = match text_cell(get("workspace_uris"), degraded) {
        Some(u) if !u.trim().is_empty() => parse_workspace_uris_checked(&u, degraded),
        _ => Vec::new(),
    };
    SummaryRow {
        id: text_cell(get("conversation_id"), degraded).unwrap_or_default(),
        title: text_cell(get("title"), degraded),
        preview: text_cell(get("preview"), degraded),
        step_count: non_neg_u32(get("step_count"), degraded),
        last_modified_ms: timestamp_value(get("last_modified_time"), degraded),
        last_user_input_ms: timestamp_value(get("last_user_input_time"), degraded),
        workspaces,
        status: text_cell(get("status"), degraded),
        source: text_cell(get("source"), degraded),
        project_id: text_cell(get("project_id"), degraded),
        agent_name: text_cell(get("agent_name"), degraded),
        parent_conversation_id: text_cell(get("parent_conversation_id"), degraded),
        nesting_depth: non_neg_u32(get("nesting_depth"), degraded),
        killed: flag(get("killed"), degraded),
        not_fully_idle: flag(get("not_fully_idle"), degraded),
        group_id: text_cell(get("group_id"), degraded),
        raw,
    }
}

fn text_cell(v: &Value, degraded: &mut usize) -> Option<String> {
    match v {
        Value::Text(s) => Some(s.clone()),
        Value::Integer(n) => Some(n.to_string()),
        Value::Real(f) => Some(f.to_string()),
        Value::Blob(_) => {
            *degraded += 1;
            None
        }
        Value::Null => None,
    }
}

fn non_neg_u32(v: &Value, degraded: &mut usize) -> u32 {
    match v {
        Value::Null => 0,
        Value::Integer(n) if *n >= 0 => (*n).min(u32::MAX as i64) as u32,
        Value::Real(f) if f.is_finite() && *f >= 0.0 => (*f).min(u32::MAX as f64) as u32,
        Value::Text(s) if s.trim().is_empty() => 0,
        Value::Text(s) => match s.trim().parse::<u32>() {
            Ok(n) => n,
            Err(_) => {
                *degraded += 1;
                0
            }
        },
        _ => {
            *degraded += 1;
            0
        }
    }
}

fn flag(v: &Value, degraded: &mut usize) -> bool {
    match v {
        Value::Null => false,
        Value::Integer(n) => *n != 0,
        Value::Real(f) => *f != 0.0,
        Value::Text(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" => true,
            "0" | "false" | "" => false,
            _ => {
                *degraded += 1;
                false
            }
        },
        Value::Blob(_) => {
            *degraded += 1;
            false
        }
    }
}

fn timestamp_value(v: &Value, degraded: &mut usize) -> Option<i64> {
    match v {
        Value::Null => None,
        Value::Text(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed.starts_with("0001-01-01") {
                return None;
            }
            let parsed = parse_agy_timestamp(trimmed);
            if parsed.is_none() {
                *degraded += 1;
            }
            parsed
        }
        Value::Integer(n) => {
            let parsed = date_ms(*n);
            if parsed.is_none() && *n != 0 {
                *degraded += 1;
            }
            parsed
        }
        _ => {
            *degraded += 1;
            None
        }
    }
}

fn parse_workspace_uris_checked(raw: &str, degraded: &mut usize) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        *degraded += 1;
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        *degraded += 1;
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(uri) = item.as_str() else {
            *degraded += 1;
            continue;
        };
        let path = decode_file_uri(uri);
        if !path.is_empty() {
            out.push(path);
        }
    }
    out
}

/// Parse agy's datetime strings (`YYYY-MM-DD HH:MM:SS.ffffff+00:00`, RFC3339, or naive UTC).
/// Go's zero time (`0001-01-01 ...`) and out-of-range values return `None`.
pub fn parse_agy_timestamp(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with("0001-01-01") {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return date_ms(dt.timestamp_millis());
    }
    if let Some(space) = s.find(' ') {
        let mut rfc = String::with_capacity(s.len());
        rfc.push_str(&s[..space]);
        rfc.push('T');
        rfc.push_str(&s[space + 1..]);
        if let Ok(dt) = DateTime::parse_from_rfc3339(&rfc) {
            return date_ms(dt.timestamp_millis());
        }
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f") {
        return date_ms(naive.and_utc().timestamp_millis());
    }
    None
}

/// Parse `workspace_uris` JSON array (`["file:///Users/..."]`), percent-decoding each `file://` URI.
pub fn parse_workspace_uris(raw: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else { return Vec::new() };
    let Some(arr) = val.as_array() else { return Vec::new() };
    let mut out = Vec::new();
    for item in arr {
        let Some(uri) = item.as_str() else { continue };
        let path = decode_file_uri(uri);
        if !path.is_empty() {
            out.push(path);
        }
    }
    out
}

/// Decode a `file://` URI into a filesystem path, percent-decoding `%XX` UTF-8 bytes.
/// Plain paths (without `file://`) are returned trimmed as-is.
pub fn decode_file_uri(uri: &str) -> String {
    let s = uri.trim();
    let Some(rest) = s.strip_prefix("file://") else {
        return s.to_string();
    };
    let path_part = rest.strip_prefix("localhost").filter(|r| r.starts_with('/')).unwrap_or(rest);
    percent_decode(path_part)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ---- Lightweight protobuf wire decoder for `raw_summary` ---------------------------------------

/// Decode fields `7` (created timestamp), `9.4` (git branch when single workspace), `17.5` (parent
/// conversation ID), and `17.8.2` (subagent role) from `raw_summary`. Never panics; degrades any
/// unreadable or changed field to `None`.
pub fn parse_raw_summary(bytes: &[u8]) -> RawSummary {
    let Ok(fields) = decode_message(bytes) else { return RawSummary::default() };
    let mut out = RawSummary::default();
    let mut ws_count = 0usize;
    let mut single_branch = None;

    for (num, value) in fields {
        match (num, value) {
            (7, WireVal::Bytes(b)) => {
                out.created_ms = decode_timestamp(b);
            }
            (9, WireVal::Bytes(b)) => {
                ws_count += 1;
                if ws_count == 1 {
                    single_branch = decode_string_field(b, 4);
                }
            }
            (17, WireVal::Bytes(b)) => {
                if let Ok(inner) = decode_message(b) {
                    for (inum, ival) in inner {
                        match (inum, ival) {
                            (5, WireVal::Bytes(pb)) => {
                                out.parent_id = non_empty_utf8(pb);
                            }
                            (8, WireVal::Bytes(sub)) => {
                                out.agent_role = decode_string_field(sub, 2);
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if ws_count == 1 {
        out.git_branch = single_branch;
    }
    out
}

enum WireVal<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed,
}

fn decode_varint(b: &[u8], i: &mut usize) -> Result<u64, ()> {
    let mut r: u64 = 0;
    let mut shift: u32 = 0;
    loop {
        if *i >= b.len() || shift >= 64 {
            return Err(());
        }
        let byte = b[*i];
        *i += 1;
        r |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(r);
        }
        shift += 7;
    }
}

fn decode_message(b: &[u8]) -> Result<Vec<(u64, WireVal<'_>)>, ()> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let tag = decode_varint(b, &mut i)?;
        let field = tag >> 3;
        if field == 0 {
            return Err(());
        }
        let wire = tag & 7;
        let val = match wire {
            0 => WireVal::Varint(decode_varint(b, &mut i)?),
            1 => {
                if i + 8 > b.len() {
                    return Err(());
                }
                i += 8;
                WireVal::Fixed
            }
            2 => {
                let len = usize::try_from(decode_varint(b, &mut i)?).map_err(|_| ())?;
                let end = i.checked_add(len).ok_or(())?;
                if end > b.len() {
                    return Err(());
                }
                let slice = &b[i..end];
                i = end;
                WireVal::Bytes(slice)
            }
            5 => {
                if i + 4 > b.len() {
                    return Err(());
                }
                i += 4;
                WireVal::Fixed
            }
            _ => return Err(()),
        };
        out.push((field, val));
    }
    Ok(out)
}

fn decode_timestamp(b: &[u8]) -> Option<i64> {
    let fields = decode_message(b).ok()?;
    let mut secs: Option<i64> = None;
    let mut nanos: i64 = 0;
    for (num, val) in fields {
        match (num, val) {
            (1, WireVal::Varint(v)) => secs = i64::try_from(v).ok(),
            (2, WireVal::Varint(v)) => nanos = i64::try_from(v).ok().filter(|n| (0..1_000_000_000).contains(n)).unwrap_or(0),
            _ => {}
        }
    }
    let ms = secs?.checked_mul(1000)?.checked_add(nanos / 1_000_000)?;
    // Verify it is a valid UTC date too
    let _ = DateTime::<Utc>::from_timestamp_millis(ms)?;
    date_ms(ms)
}

fn decode_string_field(b: &[u8], target: u64) -> Option<String> {
    let fields = decode_message(b).ok()?;
    for (num, val) in fields {
        if num == target {
            if let WireVal::Bytes(s) = val {
                return non_empty_utf8(s);
            }
        }
    }
    None
}

fn non_empty_utf8(b: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(b).ok()?.trim();
    (!s.is_empty()).then(|| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let mut b = (n & 0x7f) as u8;
            n >>= 7;
            if n != 0 {
                b |= 0x80;
            }
            out.push(b);
            if n == 0 {
                return out;
            }
        }
    }

    fn f_varint(field: u64, val: u64) -> Vec<u8> {
        [varint(field << 3), varint(val)].concat()
    }

    fn f_bytes(field: u64, data: &[u8]) -> Vec<u8> {
        [varint((field << 3) | 2), varint(data.len() as u64), data.to_vec()].concat()
    }

    #[test]
    fn timestamps_handle_utc_variable_microseconds_and_zero_time() {
        assert_eq!(parse_agy_timestamp("0001-01-01 00:00:00+00:00"), None);
        assert_eq!(parse_agy_timestamp("2026-11-04 01:31:27.640109+00:00"), Some(1_793_755_887_640));
        assert_eq!(parse_agy_timestamp("2026-11-18 02:42:24.77524+00:00"), Some(1_794_969_744_775));
        assert_eq!(parse_agy_timestamp("2026-11-18T02:42:24Z"), Some(1_794_969_744_000));
        assert_eq!(parse_agy_timestamp("not a time"), None);
    }

    #[test]
    fn workspace_uris_decode_percent_encoding_and_preserve_order() {
        let raw = r#"["file:///Users/me/My%20Code/O%27Brien","file:///Users/me/%E4%B8%AD%E6%96%87"]"#;
        assert_eq!(parse_workspace_uris(raw), ["/Users/me/My Code/O'Brien", "/Users/me/中文"]);
        assert_eq!(decode_file_uri("file:///Users/me/100%ZZ"), "/Users/me/100%ZZ");
        assert!(parse_workspace_uris("not json").is_empty());
    }

    #[test]
    fn raw_summary_extracts_created_branch_and_subagent_role_and_degrades_on_multi_or_corrupt() {
        let ts = [f_varint(1, 1_794_969_744), f_varint(2, 250_000_000)].concat();
        let ws1 = [f_bytes(1, b"file:///a"), f_bytes(4, b"feat/branch")].concat();
        let ws2 = [f_bytes(1, b"file:///b"), f_bytes(4, b"dev")].concat();
        let role = f_bytes(2, b"Shell Command Runner");
        let inner = [f_bytes(5, b"parent-uuid"), f_bytes(8, &role)].concat();

        let single = [f_bytes(7, &ts), f_bytes(9, &ws1), f_bytes(17, &inner)].concat();
        assert_eq!(
            parse_raw_summary(&single),
            RawSummary {
                created_ms: Some(1_794_969_744_250),
                git_branch: Some("feat/branch".into()),
                parent_id: Some("parent-uuid".into()),
                agent_role: Some("Shell Command Runner".into()),
            }
        );

        // Two field 9 entries -> multi-workspace -> branch must be None
        let multi = [f_bytes(7, &ts), f_bytes(9, &ws1), f_bytes(9, &ws2)].concat();
        let parsed_multi = parse_raw_summary(&multi);
        assert_eq!(parsed_multi.created_ms, Some(1_794_969_744_250));
        assert_eq!(parsed_multi.git_branch, None);

        // Malformed wire bytes -> empty RawSummary, no panic
        assert_eq!(parse_raw_summary(b"\xff\xff\xff\x03"), RawSummary::default());
    }
}

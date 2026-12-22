//! Reading the three usage ledgers and the index, read-only, into calls priced by each
//! provider's rules (the Usage view's) and what is known of their sessions. A missing file,
//! table or column reads as nothing.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, params};

use crate::claude::paths::{agy_ledger_path, codex_ledger_path, ledger_path};
use crate::codex::ledger::{CALL_COLUMNS, call_at};
use crate::cost::codex_call_cost;
use crate::ledger::missing_schema;
use crate::model::{AgyCall, CodexTokens, Provider, SessionId, Tokens};
use crate::pricing::{self, LONG_PROMPT, ModelPrice};
use crate::usage::Span;

const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

/// One response of any provider.
#[derive(Clone, Debug)]
pub(crate) struct Call {
    pub provider: Provider,
    /// The session it counts under (native id).
    pub owner: String,
    pub ts: i64,
    /// The normalized model id; `unknown` without one.
    pub model_key: String,
    pub label: String,
    /// `None`: nothing of it could be priced.
    pub usd: Option<f64>,
    /// Some part could not be priced.
    pub partial: bool,
    /// Uncached input and cache writes.
    pub uncached_usd: f64,
    pub saved_usd: f64,
    /// Uncached input; the whole input when it does not split.
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    /// The input splits into what was read, written and the rest.
    pub split: bool,
}

/// What is known of a session, from the index first and its ledger second.
#[derive(Clone, Debug, Default)]
pub(crate) struct SessionMeta {
    pub project_path: Option<String>,
    pub title: Option<String>,
    pub first_prompt: Option<String>,
}

/// What only the index counts.
#[derive(Clone, Debug, Default)]
pub(crate) struct IndexRow {
    pub tools: u64,
    pub user_messages: u64,
    pub subagents: u64,
    pub lines_added: Option<u64>,
    pub lines_removed: Option<u64>,
}

#[derive(Clone, Debug)]
pub(crate) struct Rebuild {
    /// A Claude session (native id).
    pub session: String,
    pub cause: String,
    pub dropped: u64,
    pub written: u64,
    pub cost_usd: Option<f64>,
}

#[derive(Default)]
pub(crate) struct Loaded {
    pub calls: Vec<Call>,
    /// By provider and native session id.
    pub meta: HashMap<(Provider, String), SessionMeta>,
    pub index: HashMap<(Provider, String), IndexRow>,
    pub rebuilds: Vec<Rebuild>,
    /// `(Claude session, time of the keep-warm prompt)`.
    pub keep_warm: Vec<(String, i64)>,
    /// Claude's main-thread responses by session, for what a keep-warm turn got.
    pub main_thread: HashMap<String, Vec<ClaudeResponse>>,
    pub missing: Vec<String>,
}

/// A Claude response with what prices it.
#[derive(Clone, Debug)]
pub(crate) struct ClaudeResponse {
    pub ts: i64,
    pub model: String,
    pub tokens: Tokens,
    pub fast: bool,
}

/// Read the calls of `usage` (the week and the previous one) and what the index says about the
/// week `week`.
pub(crate) fn load(index_path: &Path, usage: Span, week: Span) -> Result<Loaded> {
    let mut out = Loaded::default();
    let claude = ledger_path(index_path);
    let codex = codex_ledger_path(index_path);
    let agy = agy_ledger_path(index_path);
    read(&claude, "claude_ledger", &mut out, |db, out| read_claude(db, usage, week, out))?;
    read(&codex, "codex_ledger", &mut out, |db, out| read_codex(db, usage, out))?;
    read(&agy, "agy_ledger", &mut out, |db, out| read_agy(db, usage, out))?;
    read(index_path, "index", &mut out, |db, out| read_index(db, week, out))?;
    Ok(out)
}

/// Run `reader` in one read snapshot of the database at `path`, or note it as missing.
fn read(path: &Path, name: &str, out: &mut Loaded, reader: impl FnOnce(&Connection, &mut Loaded) -> Result<()>) -> Result<()> {
    if !path.exists() {
        out.missing.push(name.into());
        return Ok(());
    }
    let db = open_read_only(path).with_context(|| format!("open {}", path.display()))?;
    let snapshot = db.unchecked_transaction()?;
    reader(&snapshot, out).with_context(|| format!("read {}", path.display()))
}

/// A connection that cannot write. A WAL database whose `-shm` file is gone cannot be opened
/// with `SQLITE_OPEN_READ_ONLY`; then it is opened read-write with `query_only` set before any
/// statement (as `Db::open_read_only`). Where nothing can be written beside the database (a
/// read-only directory) neither works: with no write-ahead log to read, nobody is writing it, and
/// it is opened as immutable.
fn open_read_only(path: &Path) -> Result<Connection> {
    let first = match probed(path, OpenFlags::SQLITE_OPEN_READ_ONLY, false) {
        Err(e) if cannot_write_beside(&e) => e,
        result => return Ok(result?),
    };
    match probed(path, OpenFlags::SQLITE_OPEN_READ_WRITE, true) {
        Err(e) if cannot_write_beside(&e) => {}
        result => return Ok(result?),
    }
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    if std::fs::metadata(log).is_ok_and(|m| m.len() > 0) {
        return Err(first.into());
    }
    Ok(probed(Path::new(&immutable_uri(path)), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI, false)?)
}

fn cannot_write_beside(error: &rusqlite::Error) -> bool {
    matches!(error.sqlite_error_code(), Some(rusqlite::ErrorCode::CannotOpen | rusqlite::ErrorCode::ReadOnly))
}

/// Opened and read once, so that a database that cannot be read fails here.
fn probed(path: &Path, flags: OpenFlags, query_only: bool) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(BUSY_TIMEOUT)?;
    if query_only {
        db.execute_batch("PRAGMA query_only = ON;")?;
    }
    db.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
    Ok(db)
}

/// `path` as an SQLite URI: what a URI reads as its own syntax is percent-encoded.
fn immutable_uri(path: &Path) -> String {
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'/' | b'.' | b'-' | b'_' => uri.push(byte as char),
            b if b.is_ascii_alphanumeric() => uri.push(b as char),
            b => uri.push_str(&format!("%{b:02X}")),
        }
    }
    uri + "?immutable=1"
}

/// `query`'s rows, none when a table or column it names does not exist.
fn rows<T>(
    db: &Connection,
    query: &str,
    params: impl rusqlite::Params,
    row: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = match db.prepare(query) {
        Err(e) if missing_schema(&e) => return Ok(Vec::new()),
        result => result?,
    };
    Ok(stmt.query_map(params, row)?.collect::<rusqlite::Result<_>>()?)
}

fn u(n: i64) -> u64 {
    n.max(0) as u64
}

/// A priced response whose every part is known: the Claude price table's rules (agy's too).
fn priced(price: ModelPrice, tokens: &Tokens, fast: bool, long: bool) -> (f64, f64, f64) {
    let lines = pricing::price_tokens(&price, tokens, fast, long);
    let read_as_input = Tokens { input: tokens.cache_read, ..Default::default() };
    let saved = pricing::price_tokens(&price, &read_as_input, fast, long).input - lines.cache_read;
    (lines.total(), lines.input + lines.cache_write_5m + lines.cache_write_1h, saved)
}

fn read_claude(db: &Connection, usage: Span, week: Span, out: &mut Loaded) -> Result<()> {
    let responses = rows(
        db,
        "SELECT session_id, agent, model, ts, input, cache_write_5m, cache_write_1h, cache_read, output, web_search, fast
         FROM responses WHERE ts >= ?1 AND ts < ?2",
        // past the end: a keep-warm prompt just before it may be answered after it
        params![usage.from_ms, usage.until_ms + KEEP_WARM_REACH_MS],
        |r| {
            let tokens = Tokens {
                input: u(r.get(4)?),
                cache_write_5m: u(r.get(5)?),
                cache_write_1h: u(r.get(6)?),
                cache_read: u(r.get(7)?),
                output: u(r.get(8)?),
                web_search: u(r.get(9)?),
            };
            let response = ClaudeResponse { ts: r.get(3)?, model: r.get(2)?, tokens, fast: r.get(10)? };
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, response))
        },
    )?;
    for (session, agent, response) in responses {
        if agent.is_empty() && week.from_ms <= response.ts && response.ts < week.until_ms + KEEP_WARM_REACH_MS {
            out.main_thread.entry(session.clone()).or_default().push(response.clone());
        }
        // what is past the end is only there to answer a keep-warm prompt
        if response.ts >= usage.until_ms {
            continue;
        }
        let t = response.tokens;
        let long = t.input_total() > LONG_PROMPT;
        let cost = pricing::price(&response.model).and_then(|p| p.for_speed(response.fast)).map(|price| priced(price, &t, response.fast, long));
        let model_key = pricing::normalize(&response.model).to_string();
        out.calls.push(Call {
            provider: Provider::Claude,
            owner: session,
            ts: response.ts,
            label: pricing::display_name(&model_key),
            model_key,
            usd: cost.map(|c| c.0),
            partial: false,
            uncached_usd: cost.map_or(0.0, |c| c.1),
            saved_usd: cost.map_or(0.0, |c| c.2),
            input: t.input,
            cache_write: t.cache_write_5m + t.cache_write_1h,
            cache_read: t.cache_read,
            output: t.output,
            split: true,
        });
    }
    let sessions = rows(
        db,
        "SELECT s.id, p.path, s.title FROM sessions s LEFT JOIN projects p ON p.key = s.project_key",
        [],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)),
    )?;
    for (id, project_path, title) in sessions {
        out.meta.insert((Provider::Claude, id), SessionMeta { project_path, title, first_prompt: None });
    }
    Ok(())
}

/// How long after a keep-warm prompt its response may come.
pub(crate) const KEEP_WARM_REACH_MS: i64 = 120_000;

/// Codex's label: the exact id, `gpt-` capitalized.
fn codex_label(model: &str) -> String {
    match model.strip_prefix("gpt-") {
        Some(rest) => format!("GPT-{rest}"),
        None => model.to_string(),
    }
}

/// What `price`'d cache reads saved against the uncached input price at the call's own tier.
fn codex_saved(call: &crate::model::CodexCall) -> f64 {
    let (Some(input), Some(read)) = (call.tokens.input.filter(|&n| n > 0), call.tokens.cache_read_tokens()) else {
        return 0.0;
    };
    let mut uncached = call.clone();
    uncached.tokens = CodexTokens { input: Some(input), cached: Some(0), cache_write: Some(0), output: Some(0), ..Default::default() };
    match (codex_call_cost(&uncached).1.input, codex_call_cost(call).1.cache_read) {
        (Some(all_input), Some(read_cost)) => all_input / input as f64 * read as f64 - read_cost,
        _ => 0.0,
    }
}

fn read_codex(db: &Connection, usage: Span, out: &mut Loaded) -> Result<()> {
    let columns = CALL_COLUMNS.split(", ").map(|c| format!("r.{}", c.trim())).collect::<Vec<_>>().join(", ");
    let calls = rows(
        db,
        &format!(
            "SELECT coalesce(o.owner_id, r.thread_id), json_extract(t.facts, '$.model_provider'), {columns}
             FROM responses r LEFT JOIN owners o ON o.thread_id = r.thread_id LEFT JOIN threads t ON t.id = r.thread_id
             WHERE r.ts >= ?1 AND r.ts < ?2"
        ),
        params![usage.from_ms, usage.until_ms],
        |r| {
            let mut call = call_at(r, 2, None)?;
            call.model_provider = r.get(1)?;
            Ok((r.get::<_, String>(0)?, call))
        },
    )?;
    for (owner, call) in calls {
        let lines = codex_call_cost(&call).1;
        let usd = lines.total();
        let split = call.tokens.normal_input();
        let (input, cache_write, cache_read) = match split {
            Some(normal) => (normal, call.tokens.cache_write.unwrap_or(0), call.tokens.cached.unwrap_or(0)),
            None => (call.tokens.input.unwrap_or(0), 0, 0),
        };
        let model_key = call.model.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| UNKNOWN_MODEL.into());
        out.calls.push(Call {
            provider: Provider::Codex,
            owner,
            ts: call.ts,
            label: codex_label(&model_key),
            model_key,
            usd,
            partial: usd.is_some() && !lines.complete(),
            uncached_usd: lines.input.unwrap_or(0.0) + lines.cache_write.unwrap_or(0.0),
            saved_usd: codex_saved(&call),
            input,
            cache_write,
            cache_read,
            output: call.tokens.output.unwrap_or(0),
            split: split.is_some(),
        });
    }
    let threads = rows(db, "SELECT id, project_path, cwd, title, first_prompt FROM threads", [], ledger_session)?;
    for (id, meta) in threads {
        out.meta.insert((Provider::Codex, id), meta);
    }
    Ok(())
}

/// `(id, project_path, cwd, title, first_prompt)` of a Codex thread or an agy conversation.
fn ledger_session(r: &rusqlite::Row) -> rusqlite::Result<(String, SessionMeta)> {
    let project: Option<String> = r.get(1)?;
    let cwd: Option<String> = r.get(2)?;
    let meta = SessionMeta {
        project_path: project.filter(|p| !p.is_empty()).or(cwd),
        title: r.get(3)?,
        first_prompt: r.get(4)?,
    };
    Ok((r.get(0)?, meta))
}

const UNKNOWN_MODEL: &str = "unknown";

/// `Opus 5.5` of a Claude model run through agy, `Gemini 4 Neon` of Gemini's, else the id.
fn agy_label(model: &str) -> String {
    if model.starts_with("claude-") {
        return pricing::display_name(model);
    }
    if !model.starts_with("gemini-") {
        return model.to_string();
    }
    let words: Vec<String> = model
        .split('-')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
        })
        .collect();
    words.join(" ")
}

fn read_agy(db: &Connection, usage: Span, out: &mut Loaded) -> Result<()> {
    let calls = rows(
        db,
        "SELECT coalesce(o.owner_id, r.conversation_id), r.conversation_id, r.ts, r.model, r.input, r.cache_read, r.output
         FROM responses r LEFT JOIN owners o ON o.conversation_id = r.conversation_id WHERE r.ts >= ?1 AND r.ts < ?2",
        params![usage.from_ms, usage.until_ms],
        |r| {
            let call = AgyCall {
                conversation_id: r.get(1)?,
                step_index: 0,
                turn: None,
                ts: r.get(2)?,
                model: r.get(3)?,
                input: u(r.get(4)?),
                cache_read: u(r.get(5)?),
                output: u(r.get(6)?),
            };
            Ok((r.get::<_, String>(0)?, call))
        },
    )?;
    for (owner, call) in calls {
        let model = call.model.as_deref().filter(|m| !m.is_empty());
        let model_key = model.map(|m| pricing::agy_base_model(m).to_string()).unwrap_or_else(|| UNKNOWN_MODEL.into());
        let tokens = Tokens { input: call.input, cache_read: call.cache_read, output: call.output, ..Default::default() };
        let long = model.is_some_and(|m| pricing::agy_long_prompt(m, call.input_total()));
        let cost = model.and_then(pricing::agy_price).map(|price| priced(price, &tokens, false, long));
        out.calls.push(Call {
            provider: Provider::Agy,
            owner,
            ts: call.ts,
            label: if model.is_some() { agy_label(&model_key) } else { "Unknown".into() },
            model_key,
            usd: cost.map(|c| c.0),
            partial: false,
            uncached_usd: cost.map_or(0.0, |c| c.1),
            saved_usd: cost.map_or(0.0, |c| c.2),
            input: call.input,
            cache_write: 0,
            cache_read: call.cache_read,
            output: call.output,
            split: true,
        });
    }
    // the last seen record of each conversation, whichever agy root it was under
    let conversations = rows(
        db,
        "SELECT id, project_path, cwd, title, first_prompt FROM conversations ORDER BY seen_at, source_root",
        [],
        ledger_session,
    )?;
    for (id, meta) in conversations {
        out.meta.insert((Provider::Agy, id), meta);
    }
    Ok(())
}

/// The columns of `table` there are.
fn columns(db: &Connection, table: &str) -> Result<HashSet<String>> {
    Ok(rows(db, "SELECT name FROM pragma_table_info(?1)", [table], |r| r.get(0))?.into_iter().collect())
}

/// `row id → (session, meta, counts)`: the index's titles and project paths win over the
/// ledgers'. Child threads' rows (`usage_owner`) are left out.
fn read_index(db: &Connection, week: Span, out: &mut Loaded) -> Result<()> {
    let have = columns(db, "sessions")?;
    let column = |name: &str| match have.contains(name) {
        true => format!("s.{name}"),
        false => "NULL".to_string(),
    };
    let owner_filter = if have.contains("usage_owner") { "WHERE s.usage_owner IS NULL" } else { "" };
    let (join, path) = match columns(db, "projects")?.contains("path") && have.contains("project_id") {
        true => ("LEFT JOIN projects p ON p.id = s.project_id", "p.path"),
        false => ("", "NULL"),
    };
    let query = format!(
        "SELECT s.id, {title}, {first_prompt}, {tools}, {user}, {subagents}, {added}, {removed}, {path}
         FROM sessions s {join} {owner_filter}",
        title = column("title"),
        first_prompt = column("first_prompt"),
        tools = column("tool_use_count"),
        user = column("user_msg_count"),
        subagents = column("subagent_count"),
        added = column("lines_added"),
        removed = column("lines_removed"),
    );
    let count = |r: &rusqlite::Row, i| -> rusqlite::Result<Option<u64>> { Ok(r.get::<_, Option<i64>>(i)?.map(u)) };
    let sessions = rows(db, &query, [], |r| {
        let counts = IndexRow {
            tools: count(r, 3)?.unwrap_or(0),
            user_messages: count(r, 4)?.unwrap_or(0),
            subagents: count(r, 5)?.unwrap_or(0),
            lines_added: count(r, 6)?,
            lines_removed: count(r, 7)?,
        };
        let meta = SessionMeta { title: r.get(1)?, first_prompt: r.get(2)?, project_path: r.get(8)? };
        Ok((r.get::<_, String>(0)?, meta, counts))
    })?;
    for (row_id, meta, counts) in sessions {
        let id = SessionId::from_row_key(&row_id);
        let key = (id.provider(), id.native().to_string());
        merge_meta(out.meta.entry(key.clone()).or_default(), meta);
        out.index.insert(key, counts);
    }
    out.rebuilds = rows(
        db,
        "SELECT session_id, cause, dropped, written, cost_usd FROM cache_breaks WHERE ts >= ?1 AND ts < ?2",
        params![week.from_ms, week.until_ms],
        |r| {
            Ok(Rebuild {
                session: r.get(0)?,
                cause: r.get(1)?,
                dropped: u(r.get(2)?),
                written: u(r.get(3)?),
                cost_usd: r.get(4)?,
            })
        },
    )?;
    let prompts = rows(
        db,
        "SELECT session_id, ts, text FROM messages
         WHERE role = 'user' AND ts >= ?1 AND ts < ?2
           AND substr(ltrim(text, char(32, 9, 10, 13)), 1, 15) = '[asm keep-warm]'",
        params![week.from_ms, week.until_ms],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
    )?;
    out.keep_warm = prompts.into_iter().filter(|(row, _)| SessionId::from_row_key(row).provider() == Provider::Claude).collect();
    Ok(())
}

/// The index's facts over the ledger's, where it has them.
fn merge_meta(ledger: &mut SessionMeta, index: SessionMeta) {
    let set = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let ledger_title = ledger.title.take();
    ledger.title = set(index.title).or(ledger_title);
    ledger.project_path = set(index.project_path).or(ledger.project_path.take());
    ledger.first_prompt = set(index.first_prompt).or(ledger.first_prompt.take());
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A WAL database with nothing beside it in a directory nothing can be written to, under
    /// names a URI would misread.
    #[test]
    fn a_database_in_a_read_only_directory_opens_and_refuses_writes() {
        for name in ["plain", "with space", "q?uery #frag %41", "中文 & ="] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let path = dir.join("db.sqlite");
            let db = Connection::open(&path).unwrap();
            db.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE t (n); INSERT INTO t VALUES (7);").unwrap();
            drop(db);
            assert!(!dir.join("db.sqlite-wal").exists());
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
            let opened = open_read_only(&path).map(|db| {
                let n: i64 = db.query_row("SELECT n FROM t", [], |r| r.get(0)).unwrap();
                (n, db.execute("INSERT INTO t VALUES (8)", []).is_err())
            });
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(opened.map_err(|e| e.to_string()), Ok((7, true)), "{name}");
        }
    }
}

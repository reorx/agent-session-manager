//! An agy conversation's log in the index (plan `2026-11-24-agy-integration`, P2
//! `conversation-search.md` §2): its message rows (`address = 'offset'`: the line at
//! `byte_offset`, `byte_len` long) and the row facts that come from it, read on from where the
//! last scan stopped. Lines are read by the rules of `agy::transcript`, the same the cards and
//! the export follow (`agy::conversation`), so the `prompt` rows are the numbered turns.
//!
//! - Only complete lines are read; the mark (`agy_transcripts`) stops before an unfinished one.
//! - A log whose size and modification time are the mark's is not opened.
//! - One that grew is read on from the mark when it is the same file (inode) and the bytes just
//!   before the mark are still the ones read (`tail`); otherwise (cut short, rewritten,
//!   replaced) it is read again from the start and its rows replaced.
//! - The facts the scan has not finished with (calls still waiting for a result, which decide
//!   whether an edit touched its file) are carried in the mark, so reading on gives what a whole
//!   read gives (tests `agy_conversation.rs`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::db::Db;
use crate::agy::transcript::{Line, LineKind, Pending, complete_lines, written_file};
use crate::model::{MessageRow, SessionId, SessionSummary};

/// How many bytes before the mark must be unchanged for a log to be read on.
const TAIL: u64 = 4096;

/// What a log says of its conversation, as far as it was read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LogFacts {
    /// `USER_INPUT` records: the numbered turns.
    pub prompts: u32,
    /// The first and last inputs with text.
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
    /// The last response's text.
    pub last_message: Option<String>,
    /// Responses with text.
    pub replies: u32,
    /// Calls by tool name.
    pub tools: BTreeMap<String, u32>,
    /// Files an `edit_file` / `write_file` that succeeded wrote.
    pub files: BTreeSet<String>,
    pub models: BTreeSet<String>,
    /// The calls still waiting for their result: the file each writes when it succeeds.
    pub pending: Pending<Option<String>>,
    /// Complete lines that are no JSON object.
    pub skipped: u32,
}

impl LogFacts {
    fn line(&mut self, line: &Line) {
        match &line.kind {
            LineKind::UserInput => {
                self.prompts += 1;
                let prompt = line.prompt();
                if !prompt.is_empty() {
                    self.first_prompt.get_or_insert_with(|| prompt.clone());
                    self.last_prompt = Some(prompt);
                }
            }
            LineKind::Planner => {
                if let Some(model) = &line.model {
                    self.models.insert(model.clone());
                }
                if let Some(text) = line.reply() {
                    self.replies += 1;
                    self.last_message = Some(text.to_string());
                }
                for call in &line.tool_calls {
                    *self.tools.entry(call.name.clone()).or_default() += 1;
                }
                self.pending.planner(line.tool_calls.iter().map(written_file));
            }
            LineKind::Generic => {
                if let Some(Some(file)) = self.pending.result()
                    && !line.failed()
                    && !line.running()
                {
                    self.files.insert(file);
                }
            }
            LineKind::System | LineKind::Error | LineKind::Other(_) => {}
        }
    }

    /// Set the row's facts that come from its log. Without an input in it yet, the prompts the
    /// scan found elsewhere (agy's summary, `history.jsonl`) stay.
    pub(super) fn apply_to(&self, s: &mut SessionSummary) {
        s.user_msg_count = self.prompts;
        if let Some(first) = &self.first_prompt {
            s.first_prompt = first.clone();
        }
        if self.last_prompt.is_some() {
            s.last_prompt = self.last_prompt.clone();
        }
        s.last_message = self.last_message.clone();
        s.assistant_msg_count = self.replies;
        s.tool_use_count = self.tools.values().sum();
        s.tool_counts = self.tools.clone();
        s.files_touched = self.files.clone();
        s.models = self.models.clone();
    }
}

/// How far the index has read a conversation's log (`agy_transcripts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LogMark {
    pub path: PathBuf,
    /// The file's size and modification time when it was read.
    pub size: u64,
    pub mtime_ns: i64,
    pub inode: u64,
    /// Where the unread rest begins: after the last complete line.
    pub offset: u64,
    pub carry: Carry,
}

/// What a mark carries besides where it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Carry {
    /// FNV-1a of the `TAIL` bytes before `offset` (fewer at the start of the file).
    pub tail: u64,
    pub facts: LogFacts,
}

/// What a scan does to a conversation's rows.
#[derive(Debug)]
pub(super) enum LogUpdate {
    /// All its rows are these.
    Replace { rows: Vec<MessageRow>, mark: LogMark },
    /// These follow the rows it has.
    Append { rows: Vec<MessageRow>, mark: LogMark },
    /// Its rows stay; the log is read as far as this (it was touched, or got only an unfinished
    /// line).
    Mark(LogMark),
    /// It has no log any more: no rows.
    Clear,
}

/// A log as one scan read it: the facts and what to write.
#[derive(Debug)]
pub(super) struct LogRead {
    pub facts: LogFacts,
    pub size: u64,
    /// `None`: the log did not change.
    pub update: Option<LogUpdate>,
}

impl LogRead {
    pub(super) fn full(&self) -> bool {
        matches!(self.update, Some(LogUpdate::Replace { .. }))
    }

    pub(super) fn appended(&self) -> bool {
        matches!(self.update, Some(LogUpdate::Append { .. } | LogUpdate::Mark(_)))
    }

    pub(super) fn rows(&self) -> usize {
        match &self.update {
            Some(LogUpdate::Replace { rows, .. } | LogUpdate::Append { rows, .. }) => rows.len(),
            _ => 0,
        }
    }
}

/// Read the log at `path` as far as it changed since `stored`.
pub(super) fn read(path: &Path, stored: Option<&LogMark>) -> Result<LogRead> {
    let meta = std::fs::metadata(path)?;
    let (size, mtime_ns, inode) = (meta.len(), mtime_ns(&meta), inode(&meta));
    let same_file = stored.filter(|m| m.path == path && m.inode == inode && size >= m.offset);
    if let Some(m) = same_file
        && m.size == size
        && m.mtime_ns == mtime_ns
    {
        return Ok(LogRead { facts: m.carry.facts.clone(), size, update: None });
    }
    let mut file = std::fs::File::open(path)?;
    if let Some(m) = same_file {
        let base = m.offset - m.offset.min(TAIL);
        file.seek(SeekFrom::Start(base))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let kept = (m.offset - base) as usize;
        if bytes.len() >= kept && fnv(&bytes[..kept]) == m.carry.tail {
            let (rows, mark) = read_lines(path, &bytes, base, kept, m.carry.facts.clone(), (mtime_ns, inode));
            let (facts, size) = (mark.carry.facts.clone(), mark.size);
            let update = match rows.is_empty() {
                true => LogUpdate::Mark(mark),
                false => LogUpdate::Append { rows, mark },
            };
            return Ok(LogRead { facts, size, update: Some(update) });
        }
        file.seek(SeekFrom::Start(0))?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let (rows, mark) = read_lines(path, &bytes, 0, 0, LogFacts::default(), (mtime_ns, inode));
    Ok(LogRead { facts: mark.carry.facts.clone(), size: mark.size, update: Some(LogUpdate::Replace { rows, mark }) })
}

/// The rows of the complete lines of `bytes[from..]` (which start at `base` in the file) and the
/// mark after them, `facts` carried on.
fn read_lines(path: &Path, bytes: &[u8], base: u64, from: usize, mut facts: LogFacts, (mtime_ns, inode): (i64, u64)) -> (Vec<MessageRow>, LogMark) {
    let (lines, rest) = complete_lines(&bytes[from..]);
    let mut rows = Vec::new();
    for (at, line) in lines {
        let offset = base + (from + at) as u64;
        match Line::parse(line) {
            Some(line_read) => {
                facts.line(&line_read);
                rows.extend(line_read.message_rows(offset, line.len() as u64));
            }
            None => facts.skipped += 1,
        }
    }
    let end = from + rest;
    let tail = fnv(&bytes[end.saturating_sub(TAIL as usize)..end]);
    let mark = LogMark {
        path: path.to_path_buf(),
        size: base + bytes.len() as u64,
        mtime_ns,
        inode,
        offset: base + end as u64,
        carry: Carry { tail, facts },
    };
    (rows, mark)
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
}

#[cfg(unix)]
fn inode(meta: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(meta)
}

#[cfg(not(unix))]
fn inode(_meta: &std::fs::Metadata) -> u64 {
    0
}

/// Every mark the index has, by conversation id. A mark this version cannot read is none: the
/// log is read again in full.
pub(super) fn marks(db: &Db) -> Result<HashMap<String, LogMark>> {
    let mut stmt = db.conn.prepare_cached("SELECT session_id, path, size, mtime_ns, inode, indexed_offset, carry FROM agy_transcripts")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (key, path, size, mtime_ns, inode, offset, carry) = row?;
        let Ok(carry) = serde_json::from_str::<Carry>(&carry) else { continue };
        let mark = LogMark { path: PathBuf::from(path), size: size as u64, mtime_ns, inode: inode as u64, offset: offset as u64, carry };
        out.insert(SessionId::from_row_key(&key).native().to_string(), mark);
    }
    Ok(out)
}

/// Write what a scan read of a conversation's log (inside the scan's write transaction, after
/// its session row).
pub(super) fn apply(db: &Db, id: &SessionId, update: &LogUpdate) -> Result<()> {
    match update {
        LogUpdate::Replace { rows, mark } => {
            db.delete_messages(id)?;
            db.insert_messages(id, rows)?;
            write_mark(db, id, mark)
        }
        LogUpdate::Append { rows, mark } => {
            db.insert_messages(id, rows)?;
            write_mark(db, id, mark)
        }
        LogUpdate::Mark(mark) => write_mark(db, id, mark),
        LogUpdate::Clear => {
            db.delete_messages(id)?;
            db.conn.execute("DELETE FROM agy_transcripts WHERE session_id = ?1", [id.row_key()])?;
            Ok(())
        }
    }
}

fn write_mark(db: &Db, id: &SessionId, mark: &LogMark) -> Result<()> {
    db.conn
        .prepare_cached(
            "INSERT INTO agy_transcripts (session_id, path, size, mtime_ns, inode, indexed_offset, carry) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(session_id) DO UPDATE SET path = excluded.path, size = excluded.size, mtime_ns = excluded.mtime_ns,
                inode = excluded.inode, indexed_offset = excluded.indexed_offset, carry = excluded.carry",
        )?
        .execute(params![
            id.row_key(),
            mark.path.to_string_lossy(),
            mark.size as i64,
            mark.mtime_ns,
            mark.inode as i64,
            mark.offset as i64,
            serde_json::to_string(&mark.carry)?
        ])?;
    Ok(())
}

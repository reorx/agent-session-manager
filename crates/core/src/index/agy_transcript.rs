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
//! - `LogFacts::line` keeps the facts the cards show (`agy::conversation`'s `Builder::line`) on
//!   its own, record by record, because the cards are not carried from scan to scan: a
//!   `USER_INPUT` is a turn; a `PLANNER_RESPONSE`'s text is a response (the card's reply or its
//!   progress text) and its calls wait in a `Pending` the same way; a `GENERIC` answers the
//!   oldest waiting call. A rule changed on one side is changed on the other: the differential
//!   test below compares the two on every fixture log and on random ones, read on from random
//!   places.
//! - P3: the same pass reads the log's model calls (`agy::usage`), so their usage costs no second
//!   read; reading on gives the calls a whole read gives after the mark (test below).
//! - A favorite's original log is read on from a mark of its own (`agy_original_marks`): the
//!   row's mark is of the package's copy.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::db::Db;
use crate::agy::transcript::{Line, LineKind, Pending, complete_lines, written_file};
use crate::agy::usage::CallCounts;
use crate::model::{AgyCall, MessageRow, SessionId, SessionSummary};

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
    /// The calls read so far, and the responses that are none.
    #[serde(default)]
    pub calls: CallCounts,
}

/// What a scan does to a conversation's rows.
#[derive(Debug)]
pub(super) enum LogUpdate {
    /// All its rows are these; the calls are the log's.
    Replace { rows: Vec<MessageRow>, calls: Vec<AgyCall>, mark: LogMark },
    /// These follow the rows and calls it has.
    Append { rows: Vec<MessageRow>, calls: Vec<AgyCall>, mark: LogMark },
    /// Its rows and calls stay; the log is read as far as this (it was touched, or got only an
    /// unfinished line).
    Mark(LogMark),
    /// It has no log any more: no rows.
    Clear,
}

impl LogUpdate {
    /// The calls this read found (after the mark when it read on).
    pub(super) fn calls(&self) -> &[AgyCall] {
        match self {
            LogUpdate::Replace { calls, .. } | LogUpdate::Append { calls, .. } => calls,
            _ => &[],
        }
    }

    pub(super) fn mark(&self) -> Option<&LogMark> {
        match self {
            LogUpdate::Replace { mark, .. } | LogUpdate::Append { mark, .. } | LogUpdate::Mark(mark) => Some(mark),
            LogUpdate::Clear => None,
        }
    }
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

/// Read the log of `conversation` at `path` as far as it changed since `stored`.
pub(super) fn read(path: &Path, stored: Option<&LogMark>, conversation: &str) -> Result<LogRead> {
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
            let (rows, calls, mark) = read_lines(path, conversation, &bytes, base, kept, m.carry.clone(), (mtime_ns, inode));
            let (facts, size) = (mark.carry.facts.clone(), mark.size);
            let update = match rows.is_empty() && calls.is_empty() {
                true => LogUpdate::Mark(mark),
                false => LogUpdate::Append { rows, calls, mark },
            };
            return Ok(LogRead { facts, size, update: Some(update) });
        }
        file.seek(SeekFrom::Start(0))?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let (rows, calls, mark) = read_lines(path, conversation, &bytes, 0, 0, Carry::default(), (mtime_ns, inode));
    Ok(LogRead { facts: mark.carry.facts.clone(), size: mark.size, update: Some(LogUpdate::Replace { rows, calls, mark }) })
}

/// The rows and calls of the complete lines of `bytes[from..]` (which start at `base` in the
/// file) and the mark after them, `carry` carried on.
fn read_lines(
    path: &Path,
    conversation: &str,
    bytes: &[u8],
    base: u64,
    from: usize,
    carry: Carry,
    (mtime_ns, inode): (i64, u64),
) -> (Vec<MessageRow>, Vec<AgyCall>, LogMark) {
    let Carry { mut facts, calls: mut counts, .. } = carry;
    let (lines, rest) = complete_lines(&bytes[from..]);
    let mut rows = Vec::new();
    let mut calls = Vec::new();
    for (at, line) in lines {
        let offset = base + (from + at) as u64;
        match Line::parse(line) {
            Some(line_read) => {
                facts.line(&line_read);
                calls.extend(counts.line(&line_read, conversation, facts.prompts));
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
        carry: Carry { tail, facts, calls: counts },
    };
    (rows, calls, mark)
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
    marks_in(db, "agy_transcripts")
}

/// The marks of the favorites' originals (`agy_original_marks`), by conversation id.
pub(super) fn original_marks(db: &Db) -> Result<HashMap<String, LogMark>> {
    marks_in(db, "agy_original_marks")
}

fn marks_in(db: &Db, table: &str) -> Result<HashMap<String, LogMark>> {
    let mut stmt = db.conn.prepare_cached(&format!("SELECT session_id, path, size, mtime_ns, inode, indexed_offset, carry FROM {table}"))?;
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
/// Its calls are `index::agy_usage`'s to write.
pub(super) fn apply(db: &Db, id: &SessionId, update: &LogUpdate) -> Result<()> {
    match update {
        LogUpdate::Replace { rows, mark, .. } => {
            db.delete_messages(id)?;
            db.insert_messages(id, rows)?;
            write_mark(db, "agy_transcripts", id, mark)
        }
        LogUpdate::Append { rows, mark, .. } => {
            db.insert_messages(id, rows)?;
            write_mark(db, "agy_transcripts", id, mark)
        }
        LogUpdate::Mark(mark) => write_mark(db, "agy_transcripts", id, mark),
        LogUpdate::Clear => {
            db.delete_messages(id)?;
            db.conn.execute("DELETE FROM agy_transcripts WHERE session_id = ?1", [id.row_key()])?;
            Ok(())
        }
    }
}

/// Write how far a favorite's original log was read (its calls are `index::agy_usage`'s);
/// `None`: the row has none to read on from (it is no favorite, or its original has no log).
pub(super) fn set_original_mark(db: &Db, id: &SessionId, mark: Option<&LogMark>) -> Result<()> {
    match mark {
        Some(mark) => write_mark(db, "agy_original_marks", id, mark),
        None => {
            db.conn.prepare_cached("DELETE FROM agy_original_marks WHERE session_id = ?1")?.execute([id.row_key()])?;
            Ok(())
        }
    }
}

fn write_mark(db: &Db, table: &str, id: &SessionId, mark: &LogMark) -> Result<()> {
    db.conn
        .prepare_cached(&format!(
            "INSERT INTO {table} (session_id, path, size, mtime_ns, inode, indexed_offset, carry) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(session_id) DO UPDATE SET path = excluded.path, size = excluded.size, mtime_ns = excluded.mtime_ns,
                inode = excluded.inode, indexed_offset = excluded.indexed_offset, carry = excluded.carry"
        ))?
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agy::conversation::{CardFacts, card_facts};

    /// SplitMix64: random cuts and logs that are the same on every run.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn shared(f: &LogFacts) -> CardFacts {
        CardFacts {
            turns: f.prompts,
            first_prompt: f.first_prompt.clone(),
            last_prompt: f.last_prompt.clone(),
            last_message: f.last_message.clone(),
            replies: f.replies,
            tools: f.tools.clone(),
            files: f.files.clone(),
        }
    }

    /// Every conversation log of the fixture agy roots (`gen_fixtures.py`).
    fn fixture_logs() -> Vec<(String, Vec<u8>)> {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut out = Vec::new();
        for root in std::fs::read_dir(&fixtures).unwrap().map(|e| e.unwrap().path()) {
            let Ok(brain) = std::fs::read_dir(root.join("brain")) else { continue };
            for conv in brain.map(|e| e.unwrap().path()) {
                for name in ["transcript_full.jsonl", "transcript.jsonl"] {
                    let log = conv.join(".system_generated/logs").join(name);
                    if let Ok(bytes) = std::fs::read(&log) {
                        out.push((log.strip_prefix(&fixtures).unwrap().display().to_string(), bytes));
                    }
                }
            }
        }
        out.sort();
        out
    }

    /// The calls of the complete lines of `bytes` read at once, by step (a step told twice is its
    /// last telling, as the index's upsert keeps it), and the counts.
    fn whole_calls(bytes: &[u8]) -> (BTreeMap<i64, AgyCall>, CallCounts) {
        let (_, calls, mark) = read_lines(Path::new("log"), "c", bytes, 0, 0, Carry::default(), (0, 0));
        (calls.into_iter().map(|c| (c.step_index, c)).collect(), mark.carry.calls)
    }

    /// `bytes` written in pieces that end at `cuts` (the last one at the end), each piece read on
    /// by `read` from the mark the one before left, the carry stored as JSON the way the index
    /// stores it. After each piece the facts are the cards' of what the file has so far, and the
    /// calls read so far (upserted by step) are a whole read's.
    fn grow(dir: &Path, what: &str, bytes: &[u8], cuts: &[usize]) {
        let path = dir.join("transcript_full.jsonl");
        std::fs::write(&path, b"").unwrap();
        let (mut mark, mut at): (Option<LogMark>, usize) = (None, 0);
        let mut calls: BTreeMap<i64, AgyCall> = BTreeMap::new();
        for &cut in cuts {
            std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(&bytes[at..cut]).unwrap();
            at = cut;
            let read = read(&path, mark.as_ref(), "c").unwrap();
            if let Some(update) = &read.update {
                calls.extend(update.calls().iter().map(|c| (c.step_index, c.clone())));
            }
            match read.update {
                Some(LogUpdate::Replace { mark: m, .. } | LogUpdate::Append { mark: m, .. } | LogUpdate::Mark(m)) => mark = Some(m),
                Some(LogUpdate::Clear) => unreachable!("a read never clears"),
                None => {}
            }
            if let Some(m) = &mut mark {
                m.carry = serde_json::from_str(&serde_json::to_string(&m.carry).unwrap()).unwrap();
            }
            let at = format!("{what}, read on to {cut} of {} (cuts {cuts:?})", bytes.len());
            assert_eq!(shared(&read.facts), card_facts(&bytes[..cut]), "{at}");
            let (whole, counts) = whole_calls(&bytes[..cut]);
            assert_eq!(calls, whole, "{at}");
            assert_eq!(mark.as_ref().map(|m| m.carry.calls).unwrap_or_default(), counts, "{at}");
        }
    }

    #[test]
    fn a_log_s_calls_are_its_responses_with_usage_after_as_many_inputs_as_came_before() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/agy_usage/brain");
        let bytes = std::fs::read(fixtures.join("a1000051-a999-4000-8000-000000000051/.system_generated/logs/transcript_full.jsonl")).unwrap();
        let (calls, counts) = whole_calls(&bytes);
        let turns: Vec<(i64, Option<u32>)> = calls.values().map(|c| (c.step_index, c.turn)).collect();
        assert_eq!(turns, [(1, Some(1)), (3, Some(1)), (5, Some(2)), (7, Some(2)), (9, Some(2)), (11, Some(3))]);
        assert_eq!(counts, CallCounts { calls: 6, unkeyed: 1, without_usage: 1 });
    }

    /// Up to `n` random places in `len` bytes, in order, then the end.
    fn random_cuts(rng: &mut Rng, len: usize, n: usize) -> Vec<usize> {
        let mut cuts: Vec<usize> = (0..rng.below(n + 1)).map(|_| rng.below(len.max(1))).collect();
        cuts.push(len);
        cuts.sort();
        cuts.dedup();
        cuts
    }

    use std::io::Write;

    #[test]
    fn the_row_facts_are_the_cards_facts_for_every_fixture_log_read_on_from_anywhere() {
        let dir = tempfile::tempdir().unwrap();
        let logs = fixture_logs();
        assert!(logs.len() >= 8, "the fixture logs: {:?}", logs.iter().map(|(n, _)| n).collect::<Vec<_>>());
        let mut rng = Rng(0x5eed_a9e1);
        for (name, bytes) in &logs {
            // read whole, then on from every line end, then from random places (mid-line too)
            grow(dir.path(), name, bytes, &[bytes.len()]);
            let ends: Vec<usize> = bytes.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1).chain([bytes.len()]).collect();
            grow(dir.path(), name, bytes, &{
                let mut e = ends.clone();
                e.dedup();
                e
            });
            for _ in 0..30 {
                grow(dir.path(), name, bytes, &random_cuts(&mut rng, bytes.len(), 6));
            }
        }
    }

    /// Logs no fixture has: records of every fixture log in a random order (an edit's result
    /// before its call, a system message or an error between a call and its result, a turn that
    /// begins while calls wait, the same record twice), with an unfinished line now and then.
    #[test]
    fn the_row_facts_are_the_cards_facts_for_random_logs_read_on_from_anywhere() {
        let dir = tempfile::tempdir().unwrap();
        let records: Vec<Vec<u8>> = fixture_logs()
            .iter()
            .flat_map(|(_, bytes)| bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()).map(<[u8]>::to_vec).collect::<Vec<_>>())
            .collect();
        let mut rng = Rng(0xa9e_d1ff);
        for round in 0..400 {
            let mut log = Vec::new();
            for _ in 0..1 + rng.below(40) {
                log.extend_from_slice(&records[rng.below(records.len())]);
                log.push(b'\n');
            }
            if rng.below(4) == 0 {
                let unfinished = &records[rng.below(records.len())];
                log.extend_from_slice(&unfinished[..rng.below(unfinished.len())]);
            }
            let cuts = random_cuts(&mut rng, log.len(), 5);
            grow(dir.path(), &format!("random log {round}"), &log, &cuts);
        }
    }
}

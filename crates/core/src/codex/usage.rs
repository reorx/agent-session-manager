//! The per-response usage of a Codex rollout (plan `2026-11-23-codex-integration`, P3
//! `usage-cache.md`), plain or zstd-compressed, read as a stream:
//!
//! - a call is a `token_usage_record` (`thread_id`, `response_id`): its `usage` is what the
//!   response used; a response written again counts once;
//! - its model is its turn's latest `turn_context` before it, else the latest one of any turn,
//!   else the state database's model of the thread (`state_model`), else not known;
//! - its window is the `token_count` after it (`info.model_context_window`); that event's
//!   `last_token_usage` checks the call, and the record's
//!   `thread_token_usage` checks the thread's sum (a fork's starts from its parent's);
//! - only whole lines are read: a read stops before a line still being written, and the next one
//!   goes on from there (`Resume`) once the file still starts with what was read (`Check`).
//!
//! Fields are read one by one as in `rollout`: a value of another type is that field not known,
//! never the record lost.

use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;

use aho_corasick::AhoCorasick;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::cache::CacheContext;
use super::rollout::{Members, int, members, text};
use crate::model::{CodexCall, CodexTokens, ModelSource, RolloutForm};

/// Where a read of a rollout stopped, and what reading on needs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    /// Bytes read (of the text, decompressed), at the end of a line.
    pub offset: u64,
    /// Where the last line read starts.
    pub tail_start: u64,
    /// Every line read, hashed in order; and the last line alone.
    pub prefix_hash: u64,
    pub tail_hash: u64,
    pub carry: Carry,
}

/// How a read makes sure the file still starts with what an earlier read read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// The last line read: the same file, which Codex only appends to.
    Tail,
    /// All of it: another file with the same text (compressed or decompressed since).
    Prefix,
}

/// The window and check of a call an earlier read gave, told by the `token_count` after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowUpdate {
    pub response_id: String,
    pub window: Option<u64>,
    pub matched: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadOut {
    /// The calls this read found, in the rollout's order.
    pub calls: Vec<CodexCall>,
    /// Calls of an earlier read the lines after them completed.
    pub updates: Vec<WindowUpdate>,
    pub end: Resume,
    /// Read on from where the earlier read stopped; `false`: from the start.
    pub continued: bool,
    /// `token_usage_record` lines read this time.
    pub records: usize,
}

/// What reading on needs to know of the lines read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carry {
    calls: u32,
    turn_calls: BTreeMap<String, u32>,
    turn_models: BTreeMap<String, String>,
    last_model: Option<String>,
    last_ts: Option<i64>,
    /// The latest call, until the `token_count` after it.
    awaiting: Option<Awaiting>,
    /// The next count can belong to a rejected record, even with a local call awaiting its own.
    #[serde(default)]
    foreign_pending_count: bool,
    /// The latest `session_id` a record gave other than the thread's own: the session it is a
    /// subagent of.
    pub claimed: Option<String>,
    pub check: UsageCheck,
    /// Context boundaries, keyed by the sequence of the first response after each boundary.
    #[serde(default)]
    cache_context: BTreeMap<u32, CacheContext>,
    /// An observation can be appended before the call it belongs to.
    #[serde(default)]
    pending_cache_context: CacheContext,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Awaiting {
    response_id: String,
    tokens: CodexTokens,
}

/// What a rollout's own counts say of the calls read from it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageCheck {
    /// The calls read, summed.
    pub counted: CodexTokens,
    /// The thread's totals before its first call (`thread_token_usage` − `usage`): its parent's,
    /// for a fork.
    pub inherited: Option<CodexTokens>,
    /// The thread's totals at its latest call.
    pub reported: Option<CodexTokens>,
    /// Whether `reported − inherited` is `counted` in every field the totals have; `None`
    /// without totals.
    pub agrees: Option<bool>,
    /// `token_count`s after a call that told its usage, or another one.
    pub matched: u32,
    pub differed: u32,
    /// `token_count`s with no call before them, and rate-limit notices (no `info`).
    pub unpaired: u32,
    pub no_info: u32,
    /// Records without a response id, responses written again, rejected records of another thread,
    /// lines that are no JSON object.
    pub unkeyed: u32,
    pub repeated: u32,
    pub foreign: u32,
    pub damaged: u32,
}

impl UsageCheck {
    fn settle(&mut self) {
        self.agrees = self.reported.as_ref().map(|reported| {
            let inherited = self.inherited.clone().unwrap_or_default();
            let fields = |t: &CodexTokens| [t.input, t.cached, t.cache_write, t.output, t.reasoning, t.total];
            fields(reported)
                .into_iter()
                .zip(fields(&inherited))
                .zip(fields(&self.counted))
                .all(|((r, i), c)| r.is_none_or(|r| r.checked_sub(i.unwrap_or(0)) == Some(c.unwrap_or(0))))
        });
    }
}

/// Read the calls of the rollout at `path`: from where `from` stopped when the file still starts
/// with what it read (`Check`), else from the start. `state_model`: the state database's model of
/// the thread. `known`: the calls the earlier reads found, by response id, used only when a read
/// resumes successfully (a response written again after them is no new call).
pub fn read_calls(
    path: &Path,
    form: RolloutForm,
    thread: &str,
    state_model: Option<&str>,
    from: Option<(&Resume, Check)>,
    known: &HashSet<String>,
) -> Result<ReadOut> {
    if let Some((resume, check)) = from
        && let Some(out) = read_on(path, form, thread, state_model, resume, check, known)?
    {
        return Ok(out);
    }
    let mut reader = open(path, form)?;
    let empty = HashSet::new();
    let mut scan = Scan::new(thread, state_model, Resume::default(), &empty);
    scan.lines(&mut reader)?;
    Ok(scan.finish(false))
}

fn open(path: &Path, form: RolloutForm) -> Result<Box<dyn BufRead>> {
    let file = std::fs::File::open(path)?;
    Ok(match form {
        RolloutForm::Plain => Box::new(BufReader::with_capacity(1 << 20, file)),
        RolloutForm::Compressed => Box::new(BufReader::with_capacity(1 << 20, zstd::stream::read::Decoder::new(file)?)),
    })
}

/// Read on from `resume`; `None` when the file no longer starts with what it read.
fn read_on(
    path: &Path,
    form: RolloutForm,
    thread: &str,
    state_model: Option<&str>,
    resume: &Resume,
    check: Check,
    known: &HashSet<String>,
) -> Result<Option<ReadOut>> {
    let mut reader: Box<dyn BufRead> = match (form, check) {
        // nothing read yet: nothing to check
        _ if resume.offset == 0 => open(path, form)?,
        (RolloutForm::Plain, Check::Tail) => {
            let mut file = std::fs::File::open(path)?;
            if file.metadata()?.len() < resume.offset {
                return Ok(None);
            }
            file.seek(SeekFrom::Start(resume.tail_start))?;
            let mut tail = vec![0; (resume.offset - resume.tail_start) as usize];
            file.read_exact(&mut tail)?;
            if line_hash(&tail) != resume.tail_hash {
                return Ok(None);
            }
            Box::new(BufReader::with_capacity(1 << 20, file))
        }
        _ => {
            let mut reader = open(path, form)?;
            if !starts_with(&mut reader, resume)? {
                return Ok(None);
            }
            reader
        }
    };
    let mut scan = Scan::new(thread, state_model, resume.clone(), known);
    scan.lines(&mut reader)?;
    Ok(Some(scan.finish(true)))
}

/// Whether `reader`'s lines up to `resume.offset` are the ones read: then it is left there.
fn starts_with(reader: &mut dyn BufRead, resume: &Resume) -> Result<bool> {
    let (mut at, mut hash) = (0u64, PREFIX_SEED);
    let mut line = Vec::new();
    while at < resume.offset {
        line.clear();
        reader.read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Ok(false);
        }
        at += line.len() as u64;
        hash = chain(hash, line_hash(&line));
    }
    Ok(at == resume.offset && hash == resume.prefix_hash)
}

const PREFIX_SEED: u64 = 0x243f_6a88_85a3_08d3;
const K: u64 = 0x9e37_79b9_7f4a_7c15;

/// A line's hash: not for safety, for telling a changed text from the one read. Stable across
/// builds (it is stored in the index).
fn line_hash(bytes: &[u8]) -> u64 {
    let mut h = (bytes.len() as u64).wrapping_mul(K);
    let mut words = bytes.chunks_exact(8);
    for w in &mut words {
        h = (h.rotate_left(23) ^ u64::from_le_bytes(w.try_into().unwrap())).wrapping_mul(K);
    }
    let mut last = [0u8; 8];
    last[..words.remainder().len()].copy_from_slice(words.remainder());
    h = (h.rotate_left(23) ^ u64::from_le_bytes(last)).wrapping_mul(K);
    h ^ (h >> 29)
}

fn chain(prefix: u64, line: u64) -> u64 {
    (prefix.rotate_left(17) ^ line).wrapping_mul(K)
}

const USAGE_PATTERNS: [&str; 4] = [r#""token_usage_record""#, r#""turn_context""#, r#""token_count""#, r#""task_started""#];

/// The lines worth reading: any other is no record of ours, whatever its key order.
fn wanted() -> &'static AhoCorasick {
    static WANTED: OnceLock<AhoCorasick> = OnceLock::new();
    WANTED.get_or_init(|| {
        AhoCorasick::new(USAGE_PATTERNS.into_iter().chain([r#""compacted""#, r#""thread_rolled_back""#])).expect("fixed patterns")
    })
}

struct Scan<'a> {
    thread: &'a str,
    state_model: Option<&'a str>,
    known: &'a HashSet<String>,
    at: Resume,
    seen: HashSet<String>,
    calls: Vec<CodexCall>,
    updates: Vec<WindowUpdate>,
    records: usize,
}

impl<'a> Scan<'a> {
    fn new(thread: &'a str, state_model: Option<&'a str>, at: Resume, known: &'a HashSet<String>) -> Self {
        let prefix_hash = if at.offset == 0 { PREFIX_SEED } else { at.prefix_hash };
        Scan {
            thread,
            state_model,
            known,
            at: Resume { prefix_hash, ..at },
            seen: HashSet::new(),
            calls: Vec::new(),
            updates: Vec::new(),
            records: 0,
        }
    }

    /// Read every whole line of `reader`; a line without its newline yet is left for later.
    fn lines(&mut self, reader: &mut dyn BufRead) -> Result<()> {
        let mut line = Vec::new();
        loop {
            line.clear();
            reader.read_until(b'\n', &mut line)?;
            if line.last() != Some(&b'\n') {
                return Ok(());
            }
            let hash = line_hash(&line);
            self.at.prefix_hash = chain(self.at.prefix_hash, hash);
            self.at.tail_hash = hash;
            self.at.tail_start = self.at.offset;
            self.at.offset += line.len() as u64;
            let mut hits = wanted().find_iter(&line);
            if let Some(first) = hits.next() {
                let is_cache_pattern = |hit: aho_corasick::Match| hit.pattern().as_usize() >= USAGE_PATTERNS.len();
                self.line(&line, is_cache_pattern(first) && hits.all(is_cache_pattern));
            }
        }
    }

    fn finish(mut self, continued: bool) -> ReadOut {
        self.at.carry.check.settle();
        ReadOut { calls: self.calls, updates: self.updates, end: self.at, continued, records: self.records }
    }

    fn line(&mut self, line: &[u8], cache_only: bool) {
        let Some(record) = std::str::from_utf8(line).ok().and_then(members) else {
            self.at.carry.check.damaged += u32::from(!cache_only);
            return;
        };
        let kind = text(&record, "type");
        if kind.as_deref() == Some("compacted") {
            self.at.carry.pending_cache_context.compacted = true;
        }
        if cache_only && kind.as_deref() != Some("event_msg") {
            return;
        }
        let payload = record.get("payload").and_then(|raw| members(raw.get())).unwrap_or_default();
        let event = match kind.as_deref() {
            Some("event_msg") => text(&payload, "type"),
            _ => None,
        };
        if event.as_deref() == Some("thread_rolled_back") && int(&payload, "num_turns").is_some_and(|n| n > 0) {
            self.at.carry.pending_cache_context.rolled_back = true;
        }
        // Lines selected solely for cache observations leave the usage timestamp and counts alone.
        if cache_only {
            return;
        }
        if kind.as_deref() == Some("token_usage_record") && text(&payload, "thread_id").is_some_and(|t| t != self.thread) {
            self.records += 1;
            self.at.carry.check.foreign += 1;
            self.at.carry.foreign_pending_count = true;
            return;
        }
        if !(self.at.carry.foreign_pending_count && event.as_deref() == Some("token_count"))
            && let Some(ts) = text(&record, "timestamp").as_deref().and_then(crate::format::parse_ts).and_then(super::date_ms)
        {
            self.at.carry.last_ts = Some(ts);
        }
        match kind.as_deref() {
            Some("token_usage_record") => self.record(&payload, int(&record, "ordinal")),
            Some("turn_context") => self.turn_context(&payload),
            Some("event_msg") => match event.as_deref() {
                Some("token_count") => self.token_count(&payload),
                _ => {}
            },
            _ => {}
        }
    }

    fn turn_context(&mut self, p: &Members) {
        let carry = &mut self.at.carry;
        if let Some(model) = text(p, "model").filter(|m| !m.is_empty()) {
            if carry.last_model.as_ref().is_some_and(|last| last != &model) {
                carry.pending_cache_context.model_changed = true;
            }
            if let Some(turn) = text(p, "turn_id") {
                carry.turn_models.insert(turn, model.clone());
            }
            carry.last_model = Some(model);
        }
    }

    fn record(&mut self, p: &Members, ordinal: Option<i64>) {
        self.records += 1;
        let carry = &mut self.at.carry;
        let Some(response_id) = text(p, "response_id").filter(|r| !r.is_empty()) else {
            carry.check.unkeyed += 1;
            return;
        };
        if self.known.contains(&response_id) || !self.seen.insert(response_id.clone()) {
            carry.check.repeated += 1;
            return;
        }
        let context = std::mem::take(&mut carry.pending_cache_context);
        if carry.calls > 0 && context.changed() {
            carry.cache_context.insert(carry.calls, context);
        }
        let session_id = text(p, "session_id");
        if let Some(session) = session_id.as_ref().filter(|s| s.as_str() != self.thread) {
            carry.claimed = Some(session.clone());
        }
        let turn_id = text(p, "turn_id");
        let tokens = tokens_of(p.get("usage"));
        if let Some(thread_total) = p.get("thread_token_usage").map(|raw| tokens_of(Some(raw))) {
            if carry.check.reported.is_none() && carry.calls == 0 {
                carry.check.inherited = Some(thread_total.minus(&tokens));
            }
            carry.check.reported = Some(thread_total);
        }
        carry.check.counted.add(&tokens);
        let (model, model_from) = match turn_id.as_ref().and_then(|t| carry.turn_models.get(t)) {
            Some(model) => (Some(model.clone()), ModelSource::Turn),
            None => match (&carry.last_model, self.state_model) {
                (Some(model), _) => (Some(model.clone()), ModelSource::Previous),
                (None, Some(model)) => (Some(model.to_string()), ModelSource::State),
                (None, None) => (None, ModelSource::Unknown),
            },
        };
        let turn_seq = turn_id.as_ref().map(|t| {
            let n = carry.turn_calls.entry(t.clone()).or_default();
            *n += 1;
            *n - 1
        });
        carry.foreign_pending_count = false;
        carry.awaiting = Some(Awaiting { response_id: response_id.clone(), tokens: tokens.clone() });
        self.calls.push(CodexCall {
            thread_id: self.thread.to_string(),
            response_id,
            session_id,
            turn_id,
            root_turn_id: text(p, "root_turn_id"),
            seq: carry.calls,
            turn_seq,
            ordinal,
            ts: carry.last_ts.unwrap_or(0),
            model,
            model_provider: None,
            model_from,
            tokens,
            window: None,
            matched: None,
        });
        carry.calls += 1;
    }

    fn token_count(&mut self, p: &Members) {
        let carry = &mut self.at.carry;
        let Some(info) = p.get("info").and_then(|raw| members(raw.get())) else {
            carry.check.no_info += 1;
            return;
        };
        if std::mem::take(&mut carry.foreign_pending_count) {
            return;
        }
        let Some(awaiting) = carry.awaiting.take() else {
            carry.check.unpaired += 1;
            return;
        };
        let window = count(&info, "model_context_window").filter(|&n| n > 0);
        let matched = info.get("last_token_usage").is_some_and(|raw| tokens_of(Some(raw)) == awaiting.tokens);
        match matched {
            true => carry.check.matched += 1,
            false => carry.check.differed += 1,
        }
        match self.calls.iter_mut().rev().find(|c| c.response_id == awaiting.response_id) {
            Some(call) => {
                call.window = window;
                call.matched = Some(matched);
            }
            None => self.updates.push(WindowUpdate { response_id: awaiting.response_id, window, matched: Some(matched) }),
        }
    }
}

/// A usage object's fields; any other value is no field.
fn tokens_of(raw: Option<&&RawValue>) -> CodexTokens {
    let Some(u) = raw.and_then(|raw| members(raw.get())) else { return CodexTokens::default() };
    CodexTokens {
        input: count(&u, "input_tokens"),
        cached: count(&u, "cached_input_tokens"),
        cache_write: count(&u, "cache_write_input_tokens"),
        output: count(&u, "output_tokens"),
        reasoning: count(&u, "reasoning_output_tokens"),
        total: count(&u, "total_tokens"),
    }
}

/// The largest count read: no response or window comes near it, and the sums of millions of
/// counts this large still fit SQLite's integers (`sum()` fails on an overflow).
const MAX_COUNT: u64 = 1 << 40;

/// Member `key` when it is a count: an integer from 0 up to `MAX_COUNT`.
fn count(m: &Members, key: &str) -> Option<u64> {
    int(m, key).and_then(|v| u64::try_from(v).ok()).filter(|v| *v <= MAX_COUNT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> ReadOut {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("r.jsonl");
        std::fs::write(&path, text).unwrap();
        read_calls(&path, RolloutForm::Plain, "t", None, None, &HashSet::new()).unwrap()
    }

    /// C22's class here: a field of another type, or a number no reader holds, is that field not
    /// known; a record without a response id is no call; nothing panics.
    #[test]
    fn a_field_of_any_value_loses_only_itself() {
        let wide = "9".repeat(310);
        let lines = [
            format!(r#"{{"timestamp":"2026-10-10T00:00:00Z","type":"token_usage_record","payload":{{"response_id":"a","turn_id":7,"usage":{{"input_tokens":{wide},"cached_input_tokens":-1,"cache_write_input_tokens":"x","output_tokens":5,"reasoning_output_tokens":1e400}}}}}}"#),
            r#"{"type":"token_usage_record","payload":{"usage":{"input_tokens":1}}}"#.to_string(),
            r#"{"type":"token_usage_record","payload":5}"#.to_string(),
            r#"{"type":"token_count","payload":{"type":"token_count","info":[1]}}"#.to_string(),
            "\u{0}\"token_count\" not json".to_string(),
        ];
        let out = read(&(lines.join("\n") + "\n"));
        assert_eq!(out.calls.len(), 1);
        let call = &out.calls[0];
        assert_eq!((call.turn_id.as_deref(), call.turn_seq, call.ts), (None, None, 1_791_590_400_000));
        assert_eq!(call.tokens, CodexTokens { output: Some(5), ..Default::default() });
        assert_eq!(out.end.carry.check.unkeyed, 2);
        assert_eq!(out.end.carry.check.damaged, 1);
        assert_eq!(out.records, 3);
    }

    #[test]
    fn a_line_without_its_newline_is_left_for_later() {
        let record = r#"{"type":"token_usage_record","payload":{"response_id":"a","usage":{"input_tokens":1}}}"#;
        let out = read(&format!("{record}\n{record}"));
        assert_eq!((out.calls.len(), out.end.offset), (1, record.len() as u64 + 1));
        assert_eq!(read("").end.offset, 0);
    }
}

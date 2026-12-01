//! The cache window of a running session, read from the end of its transcript.
//!
//! The server keeps a prompt cache for a TTL after the last request that read or wrote it. That
//! request is the last main-thread `api-request` whose answer made it into the transcript (a
//! request nothing answered did not refresh anything); its `timestamp` is when it started, so
//! `request + TTL` is never later than the server's own expiry. The TTL is the last
//! `cacheControl` marker's `ttl`: `"1h"` for an hour, anything else (a 5-minute marker writes no
//! `ttl` at all) for five minutes. A request without `cacheControl` keeps the TTL of the one before.
//!
//! `open` reads from the end in growing windows until it has the request; `append` then reads
//! only what was added. Either way the result is what reading the whole file would give, with one
//! exception: a TTL carried over from before the window. If the request found has no
//! `cacheControl` and the `1h` one before it lies outside the window, it counts as five minutes:
//! the session is then not reminded about (fewer reminders), never reminded wrongly.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use memchr::memmem;

use crate::claude::parse::{SYNTHETIC_MODEL, prompt_of};
use crate::format::parse_ts;
use crate::transcript::Record;

pub const TTL_5M_MS: i64 = 5 * 60_000;
pub const TTL_1H_MS: i64 = 60 * 60_000;

/// First window `open` reads; it doubles up to `MAX_WINDOW` (one record can be 2 MB).
const FIRST_WINDOW: u64 = 256 * 1024;
const MAX_WINDOW: u64 = 8 * 1024 * 1024;
/// The only source of `api-request` records that keeps the cache of the conversation warm.
const MAIN_THREAD: &str = "repl_main_thread";

/// What the server holds for a session: valid until `expires_ms` unless a request comes first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheWindow {
    /// When the request that last refreshed the cache started (Unix ms).
    pub request_ms: i64,
    pub ttl_ms: i64,
    pub expires_ms: i64,
    /// Prompt tokens of the answer to that request: what a rewrite would cost.
    pub context: u64,
    pub model: Option<String>,
}

#[derive(Clone, Debug)]
struct Pending {
    id: Option<String>,
    request_ms: i64,
    ttl_ms: i64,
}

#[derive(Clone, Debug)]
struct Committed {
    request_ms: i64,
    ttl_ms: i64,
    context: u64,
    model: Option<String>,
}

/// What has been read of one transcript, and up to where.
#[derive(Clone, Debug)]
pub struct TailState {
    /// End of the last complete line read.
    offset: u64,
    /// TTL of the latest main-thread request, kept for one without `cacheControl`.
    last_ttl_ms: i64,
    pending: Option<Pending>,
    committed: Option<Committed>,
    /// A compaction came after the last committed answer.
    compacted: bool,
    /// A compaction was in what `open` read: reading further back would only find older ones.
    saw_compact: bool,
}

impl Default for TailState {
    fn default() -> Self {
        TailState { offset: 0, last_ttl_ms: TTL_5M_MS, pending: None, committed: None, compacted: false, saw_compact: false }
    }
}

impl TailState {
    /// Reads from the end in windows of 256 KB, doubling up to 8 MB, until the last answered
    /// request or a compaction is in it. See the module doc for what the window can miss.
    pub fn open(path: &Path) -> std::io::Result<TailState> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut size = FIRST_WINDOW;
        loop {
            let start = len.saturating_sub(size);
            let mut state = TailState::default();
            // one byte before the window says whether its first line is whole
            let from = start.saturating_sub(1);
            let bytes = read_range(&mut file, from, len)?;
            let (lines_from, text) = if start == 0 {
                (0, &bytes[..])
            } else {
                match memchr::memchr(b'\n', &bytes) {
                    // the byte before the window is the newline that ended the previous line
                    Some(0) => (start, &bytes[1..]),
                    Some(n) => (from + n as u64 + 1, &bytes[n + 1..]),
                    None => (len, &bytes[bytes.len()..]),
                }
            };
            state.offset = lines_from;
            state.fold_complete_lines(text);
            if state.committed.is_some() || state.saw_compact || start == 0 || size >= MAX_WINDOW {
                return Ok(state);
            }
            size *= 2;
        }
    }

    /// Reads what was added since the last read; a file that got shorter is read again.
    pub fn append(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        if len < self.offset {
            *self = TailState::open(path)?;
            return Ok(());
        }
        if len == self.offset {
            return Ok(());
        }
        let bytes = read_range(&mut file, self.offset, len)?;
        self.fold_complete_lines(&bytes);
        Ok(())
    }

    /// The window now, or `None` when no answered request is known, or the session was compacted
    /// since (the cache of the compacted conversation is another one: no call has written it yet).
    pub fn window(&self) -> Option<CacheWindow> {
        let c = self.committed.as_ref().filter(|_| !self.compacted)?;
        Some(CacheWindow { request_ms: c.request_ms, ttl_ms: c.ttl_ms, expires_ms: c.request_ms + c.ttl_ms, context: c.context, model: c.model.clone() })
    }

    /// Folds the complete lines of `bytes` (which starts at `self.offset`); a last line without
    /// its newline is still being written and stays for the next read.
    fn fold_complete_lines(&mut self, bytes: &[u8]) {
        let end = memchr::memrchr(b'\n', bytes).map_or(0, |i| i + 1);
        for line in bytes[..end].split(|b| *b == b'\n') {
            self.fold(line);
        }
        self.offset += end as u64;
    }

    fn fold(&mut self, line: &[u8]) {
        thread_local! {
            static FINDERS: [memmem::Finder<'static>; 3] =
                [memmem::Finder::new(b"api-request"), memmem::Finder::new(b"assistant"), memmem::Finder::new(b"compact_boundary")];
        }
        // most lines are tool results and prompts: skip them without parsing
        if !FINDERS.with(|finders| finders.iter().any(|f| f.find(line).is_some())) {
            return;
        }
        let Ok(r) = serde_json::from_slice::<Record>(line) else { return };
        match r.kind.as_deref() {
            Some("api-request") if r.query_source.as_deref() == Some(MAIN_THREAD) => self.request(&r),
            Some("assistant") => self.answer(&r),
            Some("system") if r.subtype.as_deref() == Some("compact_boundary") => {
                self.compacted = true;
                self.saw_compact = true;
                // a request from before it is not answered by what follows
                self.pending = None;
            }
            _ => {}
        }
    }

    fn request(&mut self, r: &Record) {
        // an item without a readable marker says nothing, like no list at all
        let marked = r.cache_control.as_deref().and_then(<[_]>::last).and_then(|entry| entry.value.as_ref());
        if let Some(marker) = marked {
            self.last_ttl_ms = if marker.ttl.as_deref() == Some("1h") { TTL_1H_MS } else { TTL_5M_MS };
        }
        // without a start time the request cannot be placed: it replaces the pending one anyway
        self.pending = r.timestamp.as_deref().and_then(parse_ts).map(|request_ms| Pending { id: r.id.clone(), request_ms, ttl_ms: self.last_ttl_ms });
    }

    fn answer(&mut self, r: &Record) {
        if r.is_sidechain {
            return;
        }
        let Some(message) = r.message.as_ref() else { return };
        let Some(usage) = message.usage.as_ref() else { return };
        if message.model.as_deref() == Some(SYNTHETIC_MODEL) {
            return;
        }
        let Some(pending) = self.pending.as_ref() else { return };
        if let (Some(answered), Some(asked)) = (&r.request_ref, &pending.id)
            && answered != asked
        {
            return;
        }
        // the pending request stays: Claude Code writes one record per content block
        self.committed = Some(Committed {
            request_ms: pending.request_ms,
            ttl_ms: pending.ttl_ms,
            context: prompt_of(usage).0,
            model: message.model.clone(),
        });
        self.compacted = false;
    }
}

fn read_range(file: &mut File, from: u64, to: u64) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::with_capacity((to - from) as usize);
    file.take(to - from).read_to_end(&mut bytes)?;
    Ok(bytes)
}

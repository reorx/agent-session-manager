//! Search bridge: a second background thread with its own query-only connection to the index,
//! so a search never queues behind a scan or a `Messages` request of the store thread.
//!
//! The UI sends the query together with the sessions that pass the current filters (newest
//! first); text mode asks FTS5 (Claude's, Codex's and agy's rows alike), regex mode scans those
//! sessions' transcripts, a Codex thread's rows in this index (without the Tools scope; what Codex
//! added since and threads the index may be behind on are read from Codex's thread history
//! database) or its items in the history database page by page (`search::codex`), and an agy
//! conversation's log as its cards read it (`search::agy`). Every request supersedes the
//! previous one: `latest` is bumped on send, a
//! running regex scan sees it and stops (between transcripts, and between a thread's pages), and
//! events of an old `seq` are dropped by the receiver. A Codex hit carries its first match's
//! logical address (`RowHit::at`); a Claude or agy hit has none: its first match is the first one
//! the conversation shows.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use agent_session_core::claude::discover::TranscriptFile;
use agent_session_core::codex::CodexDir;
use agent_session_core::index::Db;
use agent_session_core::model::{HistoryView, ItemAddress, MessageAt, Provider, SessionId};
use agent_session_core::search::codex::CodexSearch;
use agent_session_core::search::fts::{self, FtsQuery, FtsRoles};
use agent_session_core::search::regex::{FileMatches, Match, MatchRole, RegexOptions, RoleSet, ScanTarget, Snippet, ToolLineKind, scan_targets};
use agent_session_core::search::{Highlighted, Matcher};
use anyhow::Result;
use async_channel::{Receiver, Sender};
use gpui_kit::SharedString;
use serde::{Deserialize, Serialize};

use crate::model::ScopeSet;

/// Sessions a search shows at most (the newest ones that match).
pub const MAX_RESULT_SESSIONS: usize = 200;
/// Characters kept ahead of the first highlight of a preview snippet, and the snippet's length.
/// The Preview cell cuts on the right and may be as narrow as 30 CJK characters, so the lead is short.
const SNIPPET_BEFORE: usize = 12;
const SNIPPET_CHARS: usize = 240;
/// Characters a regex scan keeps on each side of a match (`focus` trims the front afterwards).
const REGEX_CONTEXT: usize = 120;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum SearchMode {
    /// Words, case-insensitive, all of them must appear (FTS5 over user / assistant text).
    #[default]
    Text,
    /// Regex over the transcripts; the only mode that reaches tool input / output and thinking.
    Regex,
}

/// Label filters offered in regex mode: (label, hint). A piece is kept when its label contains
/// one of the picked ones (ignoring case), so `tool_use` covers every tool. Claude's tools by
/// name, then Codex's by item type (`Item::search_texts`: an MCP call is labelled by its own tool,
/// as Claude's are), then agy's most used tools by name (an MCP call by its own `mcp_…` name).
/// Claude's `Read` / `Edit` / `Write` labels are part of agy's `read_file` / `edit_file` /
/// `write_file`, so they pick agy's calls too; agy's labels pick only agy's. A Codex reasoning
/// summary and agy's thinking are `thinking`, a tool's output `tool_result`, as Claude's.
pub const LABELS: [(&str, &str); 15] = [
    ("thinking", "reasoning"),
    ("tool_use", "any tool call"),
    ("tool_use:Bash", ""),
    ("tool_use:Read", ""),
    ("tool_use:Edit", ""),
    ("tool_use:Write", ""),
    ("tool_use:Grep", ""),
    ("tool_use:commandExecution", "Codex command"),
    ("tool_use:fileChange", "Codex file change"),
    ("tool_use:webSearch", "Codex web search"),
    ("tool_use:run_command", "Antigravity command"),
    ("tool_use:read_file", "Antigravity read"),
    ("tool_use:edit_file", "Antigravity edit"),
    ("tool_use:write_file", "Antigravity write"),
    ("tool_result", "tool output"),
];

/// How to search; everything but the query itself, and what survives a restart.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchOptions {
    pub mode: SearchMode,
    /// Regex mode only; text mode never distinguishes case.
    pub case_sensitive: bool,
    pub scope: ScopeSet,
    /// Regex mode only.
    pub labels: Vec<String>,
}

impl SearchOptions {
    pub fn toggle_label(&mut self, label: &str) {
        match self.labels.iter().position(|l| l == label) {
            Some(ix) => drop(self.labels.remove(ix)),
            None => self.labels.push(label.to_string()),
        }
    }

    pub fn labels_label(&self) -> String {
        match self.labels.as_slice() {
            [] => "Any".into(),
            [one] => one.clone(),
            many => format!("{} labels", many.len()),
        }
    }

    fn fts_roles(&self) -> FtsRoles {
        FtsRoles { user: self.scope.user, assistant: self.scope.assistant }
    }

    /// A picked label brings its role along: `thinking` lives in assistant records, the tool
    /// labels in tool pieces, whatever the Scope dropdown says.
    pub(crate) fn regex_options(&self) -> RegexOptions {
        let mut roles = RoleSet { user: self.scope.user, assistant: self.scope.assistant, tool: self.scope.tools };
        roles.assistant |= self.labels.iter().any(|l| l == "thinking");
        roles.tool |= self.labels.iter().any(|l| l.starts_with("tool"));
        RegexOptions { roles, labels: self.labels.clone(), case_sensitive: self.case_sensitive, context: REGEX_CONTEXT, limit: usize::MAX }
    }

    /// What to highlight in full texts for `query`; `None` for a blank query.
    pub fn matcher(&self, query: &str) -> Option<Matcher> {
        match self.mode {
            SearchMode::Text => Matcher::words(query),
            SearchMode::Regex => Some(Matcher::regex(query.trim(), self.case_sensitive)).filter(|_| !query.trim().is_empty()),
        }
    }

    /// Which decoded parts of a Codex conversation are searched. Text search requires all
    /// words in one message, while its display matcher marks each of those words.
    pub(crate) fn codex_scope(&self, query: &str) -> CodexScope {
        match self.mode {
            SearchMode::Text => CodexScope::Text {
                roles: self.fts_roles(),
                terms: if fts::needs_like(query) {
                    TextTerms::Like(query.split_whitespace().map(str::to_ascii_lowercase).collect())
                } else {
                    TextTerms::Trigram(query.split_whitespace().filter_map(Matcher::words).collect())
                },
            },
            SearchMode::Regex => CodexScope::Regex(self.regex_options()),
        }
    }
}

pub(crate) enum CodexScope {
    Text { roles: FtsRoles, terms: TextTerms },
    Regex(RegexOptions),
}

pub(crate) enum TextTerms {
    Like(Vec<String>),
    Trigram(Vec<Matcher>),
}

impl CodexScope {
    pub(crate) fn accepts(&self, role: MatchRole, label: &str, text: &str) -> bool {
        match self {
            Self::Text { roles, terms } => {
                let in_scope = match role {
                    MatchRole::User => roles.user,
                    MatchRole::Assistant => roles.assistant && label.is_empty(),
                    MatchRole::Tool => false,
                };
                in_scope && match terms {
                    TextTerms::Like(words) => {
                        let text = text.to_ascii_lowercase();
                        words.iter().all(|word| text.contains(word))
                    }
                    TextTerms::Trigram(words) => words.iter().all(|word| word.is_match(text)),
                }
            }
            Self::Regex(opts) => opts.roles.contains(role)
                && (opts.labels.is_empty() || opts.labels.iter().any(|needle| label.to_lowercase().contains(&needle.to_lowercase()))),
        }
    }
}

/// One session a search may look into.
#[derive(Clone, Debug)]
pub struct SearchTarget {
    pub session_id: SessionId,
    /// Claude's encoded project directory of the transcript (empty for other providers).
    pub encoded_dir: String,
    /// What a regex scan reads: a Claude session's transcript, an agy conversation's log
    /// (`Locator::agy_log`); `None` for history-only sessions, Codex threads, and agy
    /// conversations without a log.
    pub path: Option<PathBuf>,
    /// A Codex thread whose conversation is in Codex's thread history database
    /// (`SessionSummary::history_view`); `None` for Claude's and for Codex rows read elsewhere
    /// (a deleted thread's prompts, a rollout): a regex scan does not look into those.
    pub history: Option<HistoryView>,
    pub updated_at: i64,
}

/// What the table shows for a session with matches.
#[derive(Debug, PartialEq)]
pub struct RowHit {
    pub count: u32,
    /// Where the first match is: `user`, `assistant`, `thinking`, `tool_use:Bash`, `tool_result`.
    pub label: SharedString,
    pub snippet: SharedString,
    pub ranges: Vec<Range<usize>>,
    /// A Codex thread's first match: its item and which of its texts (`ItemAddress::part`). The
    /// reading's anchors (`CodexReading::anchors`) take it to a card and part. `None` for Claude's
    /// and agy's: their first match is the first one their conversation shows.
    pub at: Option<ItemAddress>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchSummary {
    /// Sessions handed to the table.
    pub sessions: usize,
    /// Sessions that match, when the search knows (text mode counts them all, a regex scan stops early).
    pub total_sessions: Option<usize>,
    pub matches: usize,
    /// More sessions match than `MAX_RESULT_SESSIONS`.
    pub truncated: bool,
    /// Codex threads a regex scan could not read (Codex's thread history database missing,
    /// locked or of another layout): left out of the results.
    pub unread: usize,
    pub elapsed: Duration,
}

#[derive(Debug)]
pub enum SearchEvent {
    Hits { seq: u64, hits: Vec<(SharedString, Arc<RowHit>)> },
    Done { seq: u64, summary: SearchSummary },
    Failed { seq: u64, message: String },
}

struct SearchRequest {
    seq: u64,
    query: String,
    options: SearchOptions,
    targets: Vec<SearchTarget>,
}

pub struct Searcher {
    requests: mpsc::Sender<SearchRequest>,
    latest: Arc<AtomicU64>,
}

impl Searcher {
    /// A search thread on the index at `db_path`, reading Codex threads from `codex`'s history
    /// database in regex mode.
    pub fn spawn(db_path: PathBuf, codex: CodexDir) -> (Searcher, Receiver<SearchEvent>) {
        let (requests, request_rx) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        let latest = Arc::new(AtomicU64::new(0));
        let worker = Worker { codex: CodexSearch::new(codex).with_index(db_path.clone()), db_path, db: None, latest: latest.clone(), events: event_tx };
        std::thread::Builder::new()
            .name("asm-search".into())
            .spawn(move || run(worker, request_rx))
            .expect("failed to spawn the search thread");
        (Searcher { requests, latest }, events)
    }

    /// Start a search, superseding whatever is running. Returns the `seq` its events carry.
    pub fn search(&self, query: String, options: SearchOptions, targets: Vec<SearchTarget>) -> u64 {
        let seq = self.cancel();
        self.requests.send(SearchRequest { seq, query, options, targets }).ok();
        seq
    }

    /// Stop the running search; events of older searches are stale from now on.
    pub fn cancel(&self) -> u64 {
        self.latest.fetch_add(1, Ordering::SeqCst) + 1
    }
}

/// Thread body: a failed search becomes a `Failed` event and drops the connection, so the next
/// search opens a fresh one.
fn run(mut worker: Worker, requests: mpsc::Receiver<SearchRequest>) {
    for request in requests {
        if worker.is_stale(request.seq) {
            continue;
        }
        let started = Instant::now();
        let event = match worker.search(&request) {
            Ok(Some(found)) => SearchEvent::Done { seq: request.seq, summary: found.summary(started.elapsed()) },
            Ok(None) => continue,
            Err(e) => {
                worker.db = None;
                SearchEvent::Failed { seq: request.seq, message: format!("{e:#}") }
            }
        };
        worker.events.send_blocking(event).ok();
    }
}

struct Found {
    sessions: usize,
    total_sessions: Option<usize>,
    matches: usize,
    truncated: bool,
    unread: usize,
}

impl Found {
    fn summary(self, elapsed: Duration) -> SearchSummary {
        SearchSummary {
            sessions: self.sessions,
            total_sessions: self.total_sessions,
            matches: self.matches,
            truncated: self.truncated,
            unread: self.unread,
            elapsed,
        }
    }
}

struct Worker {
    db_path: PathBuf,
    /// Opened by the first text search: by then the store thread has created the index.
    db: Option<Db>,
    /// Where a regex scan reads Codex threads: this index's rows without the Tools scope, the
    /// history database otherwise (each scan opens its own read-only connections).
    codex: CodexSearch,
    latest: Arc<AtomicU64>,
    events: Sender<SearchEvent>,
}

impl Worker {
    fn is_stale(&self, seq: u64) -> bool {
        self.latest.load(Ordering::SeqCst) != seq
    }

    /// `None` when the search was superseded half-way.
    fn search(&mut self, request: &SearchRequest) -> Result<Option<Found>> {
        match request.options.mode {
            SearchMode::Text => self.text_search(request).map(Some),
            SearchMode::Regex => Ok(self.regex_scan(request)),
        }
    }

    fn text_search(&mut self, request: &SearchRequest) -> Result<Found> {
        if self.db.is_none() {
            self.db = Some(Db::open_read_only(&self.db_path)?);
        }
        let db = self.db.as_ref().expect("opened above");
        let query = FtsQuery {
            text: request.query.clone(),
            roles: request.options.fts_roles(),
            project: None,
            since_ms: None,
            sessions: Some(request.targets.iter().map(|t| t.session_id.clone()).collect()),
            provider: None,
            limit: MAX_RESULT_SESSIONS,
        };
        let outcome = fts::search(db, &query)?;
        let hits: Vec<(SharedString, Arc<RowHit>)> = outcome
            .hits
            .iter()
            .map(|hit| {
                let at = match &hit.first_at {
                    MessageAt::Item(at) => Some(at.clone()),
                    MessageAt::Offset => None,
                };
                (hit.session_id.row_key().to_string().into(), Arc::new(row_hit(hit.count, hit.first_role.as_str(), &hit.first, at)))
            })
            .collect();
        let found = Found {
            sessions: hits.len(),
            total_sessions: Some(outcome.total_sessions),
            matches: outcome.total_matches,
            truncated: outcome.total_sessions > hits.len(),
            unread: 0,
        };
        self.events.send_blocking(SearchEvent::Hits { seq: request.seq, hits })?;
        Ok(found)
    }

    fn regex_scan(&self, request: &SearchRequest) -> Option<Found> {
        let seq = request.seq;
        let targets: Vec<ScanTarget> = request.targets.iter().filter_map(scan_target).collect();
        let events = self.events.clone();
        // the scan checks from rayon's threads; `self` holds the connection and is not `Sync`
        let latest = self.latest.clone();
        let scan = scan_targets(
            &request.query,
            &targets,
            Some(&self.codex),
            &request.options.regex_options(),
            MAX_RESULT_SESSIONS,
            &|| latest.load(Ordering::SeqCst) != seq,
            &mut |batch| {
                let hits = batch.iter().map(|file| (file.session_id.row_key().to_string().into(), Arc::new(file_hit(file)))).collect();
                events.send_blocking(SearchEvent::Hits { seq, hits }).ok();
            },
        );
        (!scan.cancelled).then_some(Found {
            sessions: scan.sessions,
            total_sessions: None,
            matches: scan.matches,
            truncated: scan.truncated,
            unread: scan.unread,
        })
    }
}

/// What a regex scan reads of a target: a Claude transcript (only its path is read; the file's
/// stat fields are the indexer's business), a Codex thread's items in the history database, an
/// agy conversation's log; nothing of a history-only session, a Codex row read elsewhere, or an
/// agy conversation without a log.
fn scan_target(target: &SearchTarget) -> Option<ScanTarget> {
    match target.session_id.provider() {
        Provider::Claude => transcript_of(target).map(ScanTarget::Transcript),
        Provider::Codex => Some(ScanTarget::Codex { session_id: target.session_id.clone(), view: target.history.clone()?, updated_at: target.updated_at }),
        Provider::Agy => Some(ScanTarget::Agy { session_id: target.session_id.clone(), path: target.path.clone()?, updated_at: target.updated_at }),
    }
}

fn transcript_of(target: &SearchTarget) -> Option<TranscriptFile> {
    Some(TranscriptFile {
        favorite: false,
        encoded_dir: target.encoded_dir.clone(),
        session_id: target.session_id.native().to_string(),
        agent: String::new(),
        path: target.path.clone()?,
        size: 0,
        mtime_ms: target.updated_at,
        mtime_ns: 0,
        inode: 0,
    })
}

fn row_hit(count: u32, label: &str, snippet: &Highlighted, at: Option<ItemAddress>) -> RowHit {
    let shown = focus(snippet, SNIPPET_BEFORE, SNIPPET_CHARS);
    RowHit { count, label: label.to_string().into(), snippet: shown.text.into(), ranges: shown.ranges, at }
}

fn file_hit(file: &FileMatches) -> RowHit {
    let count = file.match_count.min(u32::MAX as usize) as u32;
    match file.matches.first() {
        Some(first) => row_hit(count, match_label(first), &match_line(first), first.at.clone()),
        None => row_hit(count, "", &Highlighted::default(), None),
    }
}

fn match_label(m: &Match) -> &str {
    if m.detail.is_empty() { m.role.as_str() } else { &m.detail }
}

/// A tool call is several lines (`# description`, `$ command`, `key: value`); the preview shows
/// the first one that carries a highlight.
fn match_line(m: &Match) -> Highlighted {
    let lines = match &m.snippet {
        Snippet::Text(text) => return text.clone(),
        Snippet::ToolUse(lines) => lines,
    };
    let Some(line) = lines.iter().find(|l| !l.text.ranges.is_empty()).or(lines.first()) else { return Highlighted::default() };
    let prefix = match &line.kind {
        ToolLineKind::Description => "# ".to_string(),
        ToolLineKind::Command => "$ ".to_string(),
        ToolLineKind::Field(key) => format!("{key}: "),
    };
    Highlighted {
        text: format!("{prefix}{}", line.text.text),
        ranges: line.text.ranges.iter().map(|r| r.start + prefix.len()..r.end + prefix.len()).collect(),
    }
}

/// One table line out of a snippet: line breaks become `⏎`, at most `before` characters stay
/// ahead of the first highlight (the cell cuts on the right) and `max` characters overall.
fn focus(h: &Highlighted, before: usize, max: usize) -> Highlighted {
    let first = h.ranges.first().map_or(0, |r| r.start);
    let start = h.text[..first].char_indices().rev().nth(before.saturating_sub(1)).map_or(0, |(i, _)| i);
    let end = h.text[start..].char_indices().nth(max).map_or(h.text.len(), |(i, _)| start + i);
    let mut out = Highlighted::default();
    if start > 0 {
        out.text.push('…');
    }
    let mut pos = start;
    for r in &h.ranges {
        let (from, to) = (r.start.max(pos), r.end.min(end));
        if from >= to {
            continue;
        }
        out.text.push_str(&h.text[pos..from].replace('\n', "⏎"));
        let mark = out.text.len();
        out.text.push_str(&h.text[from..to].replace('\n', "⏎"));
        out.ranges.push(mark..out.text.len());
        pos = to;
    }
    out.text.push_str(&h.text[pos..end].replace('\n', "⏎"));
    if end < h.text.len() {
        out.text.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    // `gpui_kit::*` exports gpui's own `test` attribute; name the standard one explicitly.
    use core::prelude::v1::test;

    use agent_session_core::claude::paths::ClaudeDir;
    use agent_session_core::index::{Indexer, ListFilter, Order};
    use agent_session_core::model::SessionSummary;

    use super::*;

    const S1: &str = "11111111-aaaa-4bbb-8ccc-000000000001";
    const S3: &str = "33333333-aaaa-4bbb-8ccc-000000000003";
    /// A Codex home no machine has.
    const NO_CODEX: &str = "/nonexistent/asm-tests/codex";

    struct Fixture {
        _dir: tempfile::TempDir,
        searcher: Searcher,
        events: Receiver<SearchEvent>,
        targets: Vec<SearchTarget>,
    }

    /// The core fixture tree, indexed into a throw-away database; every session is a target.
    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("index.sqlite");
        let claude = ClaudeDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/claude"));
        let mut db = Db::open(&db_path).unwrap();
        Indexer::new(claude, None).scan(&mut db, &mut |_| {}).unwrap();
        let targets = targets_of(&db);
        let (searcher, events) = Searcher::spawn(db_path, CodexDir::new(NO_CODEX));
        Fixture { _dir: dir, searcher, events, targets }
    }

    /// As `fixture`, with the core's Codex fixture `codex_history` (threads read from Codex's
    /// thread history database) copied into the temporary directory and indexed too.
    fn fixture_with_codex() -> (Fixture, CodexDir) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("index.sqlite");
        let codex = copy_codex(&dir.path().join("codex"));
        let claude = ClaudeDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/claude"));
        let mut db = Db::open(&db_path).unwrap();
        Indexer::new(claude, None).with_codex(codex.clone()).scan(&mut db, &mut |_| {}).unwrap();
        let targets = targets_of(&db);
        assert!(targets.iter().any(|t| t.history.is_some()), "Codex threads read from the history database");
        let (searcher, events) = Searcher::spawn(db_path, codex.clone());
        (Fixture { _dir: dir, searcher, events, targets }, codex)
    }

    /// The core fixture `codex_history` at `to`: its rollout paths pointing into the copy, its
    /// databases in WAL mode as Codex leaves them.
    fn copy_codex(to: &std::path::Path) -> CodexDir {
        fn copy(from: &std::path::Path, to: &std::path::Path) {
            std::fs::create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                match entry.file_type().unwrap().is_dir() {
                    true => copy(&entry.path(), &to.join(entry.file_name())),
                    false => drop(std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap()),
                }
            }
        }
        copy(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/codex_history")), to);
        for db in ["state_5.sqlite", "thread_history_1.sqlite"] {
            let conn = rusqlite::Connection::open(to.join(db)).unwrap();
            if db.starts_with("state") {
                conn.execute("UPDATE threads SET rollout_path = replace(rollout_path, '/CODEX_HOME', ?1)", [to.to_string_lossy()]).unwrap();
            }
            let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0)).unwrap();
        }
        CodexDir::new(to)
    }

    fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            match entry.file_type().unwrap().is_dir() {
                true => copy_tree(&entry.path(), &to.join(entry.file_name())),
                false => drop(std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap()),
            }
        }
    }

    fn target_of(s: &SessionSummary) -> SearchTarget {
        SearchTarget {
            session_id: s.id.clone(),
            encoded_dir: s.encoded_dir.clone().unwrap_or_default(),
            path: s.locator().record_file().or(s.locator().agy_log()).map(std::path::Path::to_path_buf),
            history: s.history_view(),
            updated_at: s.updated_at,
        }
    }

    /// Every session of the index, newest first, as the table hands them to a search.
    fn targets_of(db: &Db) -> Vec<SearchTarget> {
        db.list_sessions(&ListFilter { order: Order::UpdatedDesc, ..Default::default() }).unwrap().iter().map(target_of).collect()
    }

    fn codex_hits(hits: &[(SharedString, Arc<RowHit>)]) -> Vec<(String, Arc<RowHit>)> {
        hits.iter().filter(|(id, _)| id.starts_with("codex:")).map(|(id, h)| (id.to_string(), h.clone())).collect()
    }

    fn main_thread() -> String {
        // gen_fixtures.py, history_threads: R_MAIN
        format!("codex:019a{:04x}-c0de-7000-8000-{:012x}", 0x41, 0x41)
    }

    fn regex(scope: ScopeSet) -> SearchOptions {
        SearchOptions { mode: SearchMode::Regex, scope, ..Default::default() }
    }

    fn everything() -> ScopeSet {
        ScopeSet { user: true, assistant: true, tools: true }
    }

    /// Run one search to its `Done`: the hits in arrival order and the summary.
    fn run(f: &Fixture, query: &str, options: SearchOptions, targets: Vec<SearchTarget>) -> (Vec<(SharedString, Arc<RowHit>)>, SearchSummary) {
        let seq = f.searcher.search(query.into(), options, targets);
        let mut all = Vec::new();
        loop {
            match f.events.recv_blocking().expect("search thread ended early") {
                SearchEvent::Hits { seq: s, hits } if s == seq => all.extend(hits),
                SearchEvent::Done { seq: s, summary } if s == seq => return (all, summary),
                SearchEvent::Failed { message, .. } => panic!("search failed: {message}"),
                _ => {}
            }
        }
    }

    fn marked(hit: &RowHit) -> Vec<&str> {
        hit.ranges.iter().map(|r| &hit.snippet[r.clone()]).collect()
    }

    #[test]
    fn a_text_search_returns_the_sessions_with_hits_a_count_and_a_highlighted_snippet() {
        let f = fixture();
        let (hits, summary) = run(&f, "parser", SearchOptions::default(), f.targets.clone());
        assert_eq!(hits.len(), 1);
        let (id, hit) = &hits[0];
        assert_eq!(id.as_ref(), S1);
        assert_eq!(hit.count, 3);
        assert_eq!(hit.label, "assistant", "the first hit in conversation order is a reply");
        assert_eq!(marked(hit), ["parser"]);
        assert_eq!((summary.sessions, summary.total_sessions, summary.matches, summary.truncated), (1, Some(1), 3, false));
    }

    #[test]
    fn two_character_cjk_queries_find_their_sessions() {
        let f = fixture();
        let (hits, _) = run(&f, "谢谢", SearchOptions::default(), f.targets.clone());
        assert_eq!(hits.len(), 1);
        assert_eq!(marked(&hits[0].1), ["谢谢"]);
        let (three, _) = run(&f, "解析器", SearchOptions::default(), f.targets.clone());
        assert_eq!(three[0].0.as_ref(), S3);
    }

    #[test]
    fn the_scope_limits_a_text_search_to_prompts_or_replies() {
        let f = fixture();
        let user_only = SearchOptions { scope: ScopeSet { user: true, assistant: false, tools: false }, ..Default::default() };
        let (hits, _) = run(&f, "parser", user_only, f.targets.clone());
        assert_eq!((hits[0].1.count, hits[0].1.label.as_ref()), (1, "user"));
        let tools_only = SearchOptions { scope: ScopeSet { user: false, assistant: false, tools: true }, ..Default::default() };
        assert!(run(&f, "parser", tools_only, f.targets.clone()).0.is_empty(), "tool input / output is not in the index");
    }

    #[test]
    fn a_text_search_leaves_thinking_out_and_keeps_the_other_user_side_text() {
        let f = fixture();
        assert!(run(&f, "terminal window", SearchOptions::default(), f.targets.clone()).0.is_empty(), "thinking is in the index for the CLI only");
        assert!(run(&f, "核对", SearchOptions::default(), f.targets.clone()).0.is_empty(), "two-character queries too");
        let user_only = SearchOptions { scope: ScopeSet { user: true, assistant: false, tools: false }, ..Default::default() };
        let (hits, _) = run(&f, "后台任务", user_only, f.targets.clone());
        assert_eq!((hits[0].0.as_ref(), hits[0].1.label.as_ref()), (S3, "user"), "a task notification is user text, as before");
    }

    #[test]
    fn only_the_given_targets_are_searched() {
        let f = fixture();
        let others: Vec<SearchTarget> = f.targets.iter().filter(|t| t.session_id.row_key() != S1).cloned().collect();
        let (hits, summary) = run(&f, "parser", SearchOptions::default(), others.clone());
        assert!(hits.is_empty() && summary.total_sessions == Some(0), "text mode");
        let (hits, summary) = run(&f, "parser", regex(everything()), others);
        assert!(hits.is_empty() && summary.sessions == 0, "regex mode");
    }

    #[test]
    fn a_regex_search_scans_the_transcripts_and_agrees_with_the_index_on_plain_text() {
        let f = fixture();
        let (hits, summary) = run(&f, r"pars\w+", regex(ScopeSet::default()), f.targets.clone());
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].0.as_ref(), hits[0].1.count), (S1, 3));
        assert_eq!(marked(&hits[0].1), ["parser"]);
        assert_eq!((summary.sessions, summary.total_sessions, summary.truncated), (1, None, false));
    }

    #[test]
    fn the_tools_scope_and_the_labels_reach_tool_calls() {
        let f = fixture();
        let without = run(&f, "cargo", regex(ScopeSet::default()), f.targets.clone()).0;
        let with = run(&f, "cargo", regex(everything()), f.targets.clone()).0;
        let total = |hits: &[(SharedString, Arc<RowHit>)]| hits.iter().map(|(_, h)| h.count).sum::<u32>();
        assert!(total(&with) > total(&without), "tool input / output adds matches: {} vs {}", total(&with), total(&without));

        let bash = SearchOptions { labels: vec!["tool_use:Bash".into()], ..regex(ScopeSet::default()) };
        let (hits, _) = run(&f, "cargo", bash, f.targets.clone());
        assert!(!hits.is_empty(), "a tool label searches tool calls even with the Tools scope off");
        assert!(hits.iter().all(|(_, h)| h.label == "tool_use:Bash"), "labels: {:?}", hits.iter().map(|(_, h)| h.label.clone()).collect::<Vec<_>>());
        assert!(hits[0].1.snippet.starts_with("$ ") || hits[0].1.snippet.starts_with("# "), "snippet: {}", hits[0].1.snippet);
        assert!(marked(&hits[0].1).iter().all(|m| m.eq_ignore_ascii_case("cargo")));
    }

    #[test]
    fn case_matters_only_when_asked_for() {
        let f = fixture();
        let sensitive = SearchOptions { case_sensitive: true, ..regex(ScopeSet::default()) };
        assert!(run(&f, "PARSER", sensitive, f.targets.clone()).0.is_empty());
        assert_eq!(run(&f, "PARSER", regex(ScopeSet::default()), f.targets.clone()).0.len(), 1);
    }

    #[test]
    fn a_newer_search_supersedes_the_older_one() {
        let f = fixture();
        let old = f.searcher.search("parser".into(), SearchOptions::default(), f.targets.clone());
        let (hits, _) = run(&f, "解析器", SearchOptions::default(), f.targets.clone());
        assert_eq!(hits[0].0.as_ref(), S3);
        assert!(f.searcher.cancel() > old + 1, "every search and every cancel moves the sequence on");
    }

    /// Codex threads are searched with Claude's sessions in both modes, and a Codex hit carries
    /// its first match's logical address: text mode from the index, regex mode from Codex's
    /// thread history database, where the Tools scope reaches commands and their output.
    #[test]
    fn codex_threads_are_searched_in_both_modes_and_their_hits_carry_the_first_match_s_address() {
        let (f, _codex) = fixture_with_codex();
        let first = ItemAddress { turn_id: "t1".into(), item_id: "u1".into(), part: 0 };
        let (hits, _) = run(&f, "解析器", SearchOptions::default(), f.targets.clone());
        assert!(hits.iter().any(|(id, h)| id.as_ref() == S3 && h.at.is_none()), "Claude's hit, without an address");
        let codex = codex_hits(&hits);
        let main = codex.iter().find(|(id, _)| *id == main_thread()).expect("the main thread");
        assert_eq!((main.1.count, main.1.label.as_ref(), main.1.at.as_ref()), (2, "user", Some(&first)));
        assert_eq!(marked(&main.1), ["解析器"]);

        let (hits, _) = run(&f, "解析器", regex(ScopeSet::default()), f.targets.clone());
        let regex_codex = codex_hits(&hits);
        assert_eq!(regex_codex.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), codex.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), "the same threads");
        let main = regex_codex.iter().find(|(id, _)| *id == main_thread()).unwrap();
        assert_eq!((main.1.count, main.1.label.as_ref(), main.1.at.as_ref()), (2, "user", Some(&first)));

        assert!(codex_hits(&run(&f, r"cat [ab]\.txt", regex(ScopeSet::default()), f.targets.clone()).0).is_empty(), "tool text needs the Tools scope");
        let (hits, _) = run(&f, r"cat [ab]\.txt", regex(everything()), f.targets.clone());
        let main = codex_hits(&hits).into_iter().find(|(id, _)| *id == main_thread()).unwrap();
        assert_eq!((main.1.count, main.1.label.as_ref()), (2, "tool_use:commandExecution"));
        assert_eq!(main.1.snippet.as_ref(), "$ cat b.txt");
        assert_eq!(main.1.at.as_ref().map(|a| a.item_id.as_str()), Some("cmd-b"));
        let (hits, _) = run(&f, "contents of", regex(everything()), f.targets.clone());
        let main = codex_hits(&hits).into_iter().find(|(id, _)| *id == main_thread()).unwrap();
        assert_eq!((main.1.label.as_ref(), main.1.at.as_ref().map(|a| a.part)), ("tool_result", Some(2)));
    }

    /// The core fixture tree with the core's Codex fixture `codex_history` (`codex`) and agy
    /// fixture `agy_conv` (`agy`) copied into the temporary directory, indexed together.
    fn fixture_with(codex: bool, agy: bool) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("index.sqlite");
        let claude = ClaudeDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/claude"));
        let mut indexer = Indexer::new(claude, None);
        let codex_dir = if codex { copy_codex(&dir.path().join("codex")) } else { CodexDir::new(dir.path().join("no-codex")) };
        if codex {
            indexer = indexer.with_codex(codex_dir.clone());
        }
        if agy {
            let root = agent_session_core::agy::AgyDir::new(dir.path().join("agy"));
            copy_tree(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/agy_conv")), root.root());
            indexer = indexer.with_agy(root);
        }
        let mut db = Db::open(&db_path).unwrap();
        indexer.scan(&mut db, &mut |_| {}).unwrap();
        let targets = targets_of(&db);
        let (searcher, events) = Searcher::spawn(db_path, codex_dir);
        Fixture { _dir: dir, searcher, events, targets }
    }

    /// gen_fixtures.py, agy_conv_main: `aid(n)`.
    fn agy_conv(n: u32) -> String {
        format!("agy:a100{n:04x}-a999-4000-8000-{n:012x}")
    }

    /// The label a search gives the text of the detail panel's hit place `i` (`match_label`):
    /// `user` for a prompt or a system message, `assistant` for a progress text or a reply, the
    /// label of thinking, of a call's input or of an output otherwise.
    fn agy_place_label(conv: &agent_session_core::model::Conversation, view: &crate::conversation::ConversationView, i: usize) -> String {
        use agent_session_core::model::{ConvItem, Part, StepKind};
        let place = &view.hits[i];
        let ConvItem::Turn(t) = &conv.items[place.item] else { panic!("agy has no compactions") };
        match place.part {
            Part::Prompt => "user".into(),
            Part::Reply => "assistant".into(),
            Part::Step(s) => match &t.steps[s].kind {
                StepKind::Text(_) => "assistant".into(),
                StepKind::Thinking(_) => "thinking".into(),
                StepKind::Tool(call) if view.tool_part(i) == Some(call.input.len()) => {
                    if call.name == agent_session_core::agy::conversation::SYSTEM_STEP { "user".into() } else { "tool_result".into() }
                }
                StepKind::Tool(call) => format!("tool_use:{}", call.name),
            },
            other => panic!("no hit in {other:?}"),
        }
    }

    /// The detail panel's places of agy conversation `path` for a search with `options`, read as
    /// the reader thread reads it (`store.rs`), and the label of the first; each one drawn
    /// (`assert_drawn`).
    fn agy_places(path: &std::path::Path, query: &str, options: &SearchOptions) -> (usize, Option<String>) {
        let Some(matcher) = options.matcher(query) else { return (0, None) };
        let scope = options.codex_scope(query);
        let conv = agent_session_core::agy::conversation::read_conversation_scoped(path, &matcher, &|role, label, text| scope.accepts(role, label, text)).unwrap();
        let view = crate::conversation::build_agy(&conv, "/Users/me/Code/alpha", chrono::Local::now().date_naive());
        assert_drawn(&view, &format!("{} {query:?} {options:?}", path.display()));
        (view.hits.len(), (!view.hits.is_empty()).then(|| agy_place_label(&conv, &view, 0)))
    }

    /// Every place of `view` is drawn: the row it goes to (`row_of`, every turn open, as stepping
    /// to a hit opens its turn) shows a mark where it parks: the prompt, the step (a call's input
    /// field or its output, as `tool_part` says), or the reply of `Tail::Reply`. Counting the
    /// places misses a mark core made and the card dropped (agy-p2-search-r2: a reply behind an
    /// API error box).
    fn assert_drawn(view: &crate::conversation::ConversationView, at: &str) {
        use crate::conversation::{Card, Row, StepBody, Tail, row_of, rows};
        use agent_session_core::model::Part;
        let open: std::collections::HashSet<usize> = (0..view.cards.len()).collect();
        let rows = rows(view, &open);
        for (i, place) in view.hits.iter().enumerate() {
            let row = row_of(&rows, place).map(|r| rows[r]).unwrap_or_else(|| panic!("{at}: no row for place {i} {place:?}"));
            let Card::Turn(card) = &view.cards[row.card()] else { panic!("{at}: place {i} {place:?} on {row:?}, no turn") };
            let drawn = match (row, place.part) {
                (Row::Head(_), Part::Prompt) => !card.prompt.hits.is_empty(),
                (Row::Step(_, s), Part::Step(_)) => match (&card.steps[s].body, view.tool_part(i)) {
                    (StepBody::Tool { input, output }, Some(part)) => match input.get(part) {
                        Some(line) => !line.hits.is_empty(),
                        None => part == input.len() && output.as_ref().is_some_and(|o| !o.hits.is_empty()),
                    },
                    (StepBody::Text(text) | StepBody::Thinking(text), None) => !text.hits.is_empty(),
                    _ => false,
                },
                (Row::Tail(_), Part::Reply) => matches!(&card.tail, Tail::Reply { text, .. } if !text.hits.is_empty()),
                _ => false,
            };
            assert!(drawn, "{at}: place {i} {place:?} (part {:?}) goes to {row:?}, which shows no mark there", view.tool_part(i));
        }
    }

    /// R2: the detail panel of an agy conversation has a place for every match its row counts,
    /// the first where the row's first match is (its label); the same as a whole-log scan
    /// counts. Every log of the fixture, both modes, every scope, labels, case.
    #[test]
    fn an_agy_conversation_s_cards_have_a_place_for_every_hit_its_row_counts() {
        let f = fixture_with(false, true);
        let targets: Vec<SearchTarget> = f.targets.iter().filter(|t| t.session_id.provider() == Provider::Agy).cloned().collect();
        let logs: Vec<(String, PathBuf)> = targets.iter().filter_map(|t| Some((t.session_id.row_key().to_string(), t.path.clone()?))).collect();
        assert_eq!(logs.len(), 7, "the fixture's logs");
        let scopes: Vec<ScopeSet> = (0..8).map(|b| ScopeSet { user: b & 1 != 0, assistant: b & 2 != 0, tools: b & 4 != 0 }).collect();
        let mut compared = 0;
        let mut check = |query: &str, options: SearchOptions| {
            let (hits, _) = run(&f, query, options.clone(), targets.clone());
            for (id, path) in &logs {
                let row = hit(&hits, id);
                let (places, first) = agy_places(path, query, &options);
                assert_eq!(places, row.map_or(0, |h| h.count as usize), "{id} {query:?} {options:?}");
                assert_eq!(first.as_deref(), row.map(|h| h.label.as_ref()), "{id} {query:?} {options:?}");
                if options.mode == SearchMode::Regex {
                    let scanned = agent_session_core::search::agy::search_log(path, query, &options.regex_options()).unwrap().count;
                    assert_eq!(places, scanned, "{id} {query:?} {options:?}");
                }
                compared += usize::from(places > 0);
            }
        };
        for query in ["parser", "Fix the parser", "解析器", "tests", "cargo", "嵌套数组", "Ship it", "the", "Noted", "pong"] {
            for scope in &scopes {
                check(query, SearchOptions { scope: *scope, ..Default::default() });
            }
        }
        let labels: [&[&str]; 5] = [&[], &["thinking"], &["tool_use:run_command"], &["tool_result"], &["tool_use:edit", "tool_result"]];
        for query in ["cargo", "parse", "解析器", "fn parse", "API error", "TESTS", "Sunny", "e", "[a-z_]+\\.rs", "system", "Checkpoint", "running", "orphan", "pong", "EOF"] {
            for scope in &scopes {
                for labels in labels {
                    for case_sensitive in [false, true] {
                        let labels = labels.iter().map(|l| l.to_string()).collect();
                        check(query, SearchOptions { mode: SearchMode::Regex, case_sensitive, scope: *scope, labels });
                    }
                }
            }
        }
        assert!(compared > 300, "{compared} conversations with hits compared");
    }

    fn hit<'a>(hits: &'a [(SharedString, Arc<RowHit>)], id: &str) -> Option<&'a RowHit> {
        hits.iter().find(|(key, _)| key.as_ref() == id).map(|(_, h)| h.as_ref())
    }

    /// agy conversations are searched in both modes (P2): text mode in the index's rows of their
    /// logs, regex mode in their logs, where the Tools scope reaches calls and results. A hit has
    /// no address: its first match is the first one the conversation shows.
    #[test]
    fn agy_conversations_are_searched_in_both_modes() {
        let f = fixture_with(false, true);
        let rich = agy_conv(0x31);
        let (hits, _) = run(&f, "Fix the parser", SearchOptions::default(), f.targets.clone());
        let h = hit(&hits, &rich).expect("the rich conversation");
        // the prompt and the closing reply have all three words
        assert_eq!((h.count, h.label.as_ref(), h.at.as_ref()), (2, "user", None));
        assert_eq!(marked(h), ["Fix", "the", "parser"]);

        let (hits, summary) = run(&f, "cargo", regex(ScopeSet::default()), f.targets.clone());
        let h = hit(&hits, &rich).unwrap();
        assert_eq!((h.count, h.label.as_ref()), (1, "user"), "a system message: the background build's end");
        assert_eq!(summary.unread, 0);
        let (hits, _) = run(&f, "cargo", regex(everything()), f.targets.clone());
        let h = hit(&hits, &rich).unwrap();
        assert_eq!((h.count, h.label.as_ref(), h.snippet.as_ref()), (4, "tool_use:run_command", "$ cargo test parse"));
        assert_eq!(marked(h), ["cargo"]);

        let (hits, _) = run(&f, "解析器", SearchOptions::default(), f.targets.clone());
        assert_eq!(hit(&hits, &agy_conv(0x38)).map(|h| h.count), Some(3), "prompt, progress text and reply");
        let (hits, _) = run(&f, "谢谢", SearchOptions::default(), f.targets.clone());
        assert_eq!(hit(&hits, &agy_conv(0x38)).map(|h| h.count), Some(1), "two characters go the LIKE way");
    }

    /// An agy conversation without a log is no scan target and fails nothing; one only
    /// `history.jsonl` knows of is not searched in either mode.
    #[test]
    fn agy_conversations_without_a_log_are_left_out_of_a_search() {
        let f = fixture_with(false, true);
        let (nolog, hist) = (agy_conv(0x37), agy_conv(0x36));
        for id in [&nolog, &hist] {
            let t = f.targets.iter().find(|t| t.session_id.row_key() == id.as_str()).unwrap_or_else(|| panic!("{id} is a target"));
            assert_eq!(t.path, None, "{id}");
        }
        for query in ["Only history knows", "Follow-up of the early one"] {
            let (text, _) = run(&f, query, SearchOptions::default(), f.targets.clone());
            let (scan, summary) = run(&f, query, regex(everything()), f.targets.clone());
            assert!(text.is_empty() && scan.is_empty() && summary.unread == 0, "{query}: {text:?} {scan:?}");
        }
    }

    /// The agy tool labels pick agy's calls by their tool's name. Claude's `tool_use:Read` is part
    /// of agy's `tool_use:read_file`, so it picks those calls too.
    #[test]
    fn the_agy_tool_labels_pick_agy_calls() {
        let f = fixture_with(false, true);
        for label in ["tool_use:run_command", "tool_use:read_file", "tool_use:edit_file", "tool_use:write_file"] {
            assert!(LABELS.iter().any(|(l, _)| *l == label), "{label} is offered");
            let only = SearchOptions { labels: vec![label.into()], ..regex(ScopeSet::default()) };
            let (hits, _) = run(&f, ".", only, f.targets.clone());
            assert!(!hits.is_empty() && hits.iter().all(|(id, h)| id.starts_with("agy:") && h.label == label), "{label}: {hits:?}");
        }
        let claude_read = SearchOptions { labels: vec!["tool_use:Read".into()], ..regex(ScopeSet::default()) };
        let (hits, _) = run(&f, "parse", claude_read, f.targets.clone());
        assert_eq!(hit(&hits, &agy_conv(0x31)).map(|h| h.label.as_ref()), Some("tool_use:read_file"));
    }

    /// The same words in Claude's, Codex's and agy's sessions: each is found by its own rows or
    /// records under its own id, with what a search of its source alone finds.
    #[test]
    fn three_sources_with_the_same_words_are_found_apart() {
        let f = fixture_with(true, true);
        for options in [SearchOptions::default(), regex(ScopeSet::default()), regex(everything())] {
            let (all, _) = run(&f, "解析器", options.clone(), f.targets.clone());
            let ids: Vec<&str> = all.iter().map(|(id, _)| id.as_ref()).collect();
            assert!(ids.contains(&S3) && ids.contains(&main_thread().as_str()) && ids.contains(&agy_conv(0x38).as_str()), "{options:?}: {ids:?}");
            let mut apart = Vec::new();
            for provider in [Provider::Claude, Provider::Codex, Provider::Agy] {
                let own: Vec<SearchTarget> = f.targets.iter().filter(|t| t.session_id.provider() == provider).cloned().collect();
                apart.extend(run(&f, "解析器", options.clone(), own).0);
            }
            let sorted = |mut hits: Vec<(SharedString, Arc<RowHit>)>| {
                hits.sort_by(|a, b| a.0.cmp(&b.0));
                hits
            };
            assert_eq!(sorted(all), sorted(apart), "{options:?}");
        }
    }

    /// The Codex tool labels pick Codex's calls by their item type; an MCP call goes by its own
    /// tool's name, which `tool_use` covers.
    #[test]
    fn the_codex_tool_labels_pick_codex_calls() {
        let (f, _codex) = fixture_with_codex();
        for label in ["tool_use:commandExecution", "tool_use:fileChange", "tool_use:webSearch"] {
            assert!(LABELS.iter().any(|(l, _)| *l == label), "{label} is offered");
            let only = SearchOptions { labels: vec![label.into()], ..regex(ScopeSet::default()) };
            let (hits, _) = run(&f, ".", only, f.targets.clone());
            assert!(!hits.is_empty() && hits.iter().all(|(id, h)| id.starts_with("codex:") && h.label == label), "{label}: {hits:?}");
        }
        let any = SearchOptions { labels: vec!["tool_use".into()], ..regex(ScopeSet::default()) };
        let (hits, _) = run(&f, "parser bug", any, f.targets.clone());
        let main = codex_hits(&hits).into_iter().find(|(id, _)| *id == main_thread()).unwrap();
        assert_eq!(main.1.label.as_ref(), "tool_use:search_issues");
    }

    /// A regex scan cannot read Codex's thread history database (here: not a database any
    /// more): the Codex threads are counted in the summary, Claude's sessions are found as
    /// ever, and nothing fails. A Codex row read elsewhere (no history view) is not scanned.
    #[test]
    fn codex_threads_a_scan_cannot_read_are_counted_and_the_rest_is_found() {
        let (f, codex) = fixture_with_codex();
        let threads = f.targets.iter().filter(|t| t.history.is_some()).count();
        let (_, summary) = run(&f, "parser", regex(ScopeSet::default()), f.targets.clone());
        assert_eq!(summary.unread, 0);
        let path = codex.root().join("thread_history_1.sqlite");
        std::fs::write(&path, b"not a database, not even close to one").unwrap();
        let (hits, summary) = run(&f, "parser", regex(ScopeSet::default()), f.targets.clone());
        assert_eq!(summary.unread, threads);
        assert_eq!(hits.iter().map(|(id, _)| id.as_ref()).collect::<Vec<_>>(), [S1]);

        let elsewhere: Vec<SearchTarget> = f.targets.iter().cloned().map(|t| SearchTarget { history: None, ..t }).collect();
        let (hits, summary) = run(&f, "parser", regex(ScopeSet::default()), elsewhere);
        assert_eq!((hits.len(), summary.unread), (1, 0), "only Claude's transcript is scanned");
    }

    #[test]
    fn a_missing_index_is_reported_and_the_next_search_still_runs() {
        let dir = tempfile::tempdir().unwrap();
        let (searcher, events) = Searcher::spawn(dir.path().join("nope.sqlite"), CodexDir::new(NO_CODEX));
        let seq = searcher.search("x y z".into(), SearchOptions::default(), Vec::new());
        assert!(matches!(events.recv_blocking().unwrap(), SearchEvent::Failed { seq: s, .. } if s == seq));
        let seq = searcher.search("xyz".into(), regex(ScopeSet::default()), Vec::new());
        assert!(matches!(events.recv_blocking().unwrap(), SearchEvent::Done { seq: s, .. } if s == seq), "a regex scan needs no index");
    }

    /// Not a behavior test: prints how long text searches take on a real index, in the same
    /// build profile as the debug app. `ASM_BENCH_DB=<index copy> cargo test -p agent-session-manager
    /// real_index_timings -- --ignored --nocapture`; `ASM_BENCH_QUERIES` = comma-separated queries.
    #[test]
    #[ignore]
    fn real_index_timings() {
        let db_path = PathBuf::from(std::env::var("ASM_BENCH_DB").expect("ASM_BENCH_DB points to an index"));
        let queries = std::env::var("ASM_BENCH_QUERIES").unwrap_or_else(|_| "session table,搜索,ab,罕见,的".into());
        let db = Db::open_read_only(&db_path).unwrap();
        let mut targets = targets_of(&db);
        // `ASM_BENCH_SOURCE=claude|codex|agy`: only that source's sessions (all by default)
        match std::env::var("ASM_BENCH_SOURCE").as_deref() {
            Ok("claude") => targets.retain(|t| t.session_id.provider() == Provider::Claude),
            Ok("codex") => targets.retain(|t| t.session_id.provider() == Provider::Codex),
            Ok("agy") => targets.retain(|t| t.session_id.provider() == Provider::Agy),
            _ => {}
        }
        let codex = std::env::var_os("ASM_BENCH_CODEX").map_or_else(|| CodexDir::new(NO_CODEX), CodexDir::new);
        let (searcher, events) = Searcher::spawn(db_path, codex);
        let f = Fixture { _dir: tempfile::tempdir().unwrap(), searcher, events, targets };
        let timed = |query: &str, options: SearchOptions| {
            let runs: Vec<String> = (0..5)
                .map(|_| {
                    let wall = Instant::now();
                    let (_, summary) = run(&f, query, options.clone(), f.targets.clone());
                    format!("{:.1}/{:.1}", summary.elapsed.as_secs_f64() * 1000.0, wall.elapsed().as_secs_f64() * 1000.0)
                })
                .collect();
            let (hits, summary) = run(&f, query, options.clone(), f.targets.clone());
            println!("{query:>14}: {} sessions shown, {:?} total, {} matches; worker/wall ms: {}", hits.len(), summary.total_sessions, summary.matches, runs.join("  "));
        };
        for query in queries.split(',') {
            timed(query, SearchOptions::default());
        }
        if let Ok(pattern) = std::env::var("ASM_BENCH_REGEX") {
            timed(&pattern, regex(ScopeSet::default()));
            timed(&pattern, regex(everything()));
        }
    }

    #[test]
    fn preview_snippets_are_one_line_start_near_the_match_and_stay_short() {
        let text = format!("{}\nneedle{}", "a".repeat(100), "b".repeat(400));
        let h = Highlighted { ranges: vec![101..107], text };
        let shown = focus(&h, 10, 30);
        assert_eq!(shown.text, format!("…{}⏎needle{}…", "a".repeat(9), "b".repeat(14)));
        assert_eq!(&shown.text[shown.ranges[0].clone()], "needle");

        let short = Highlighted { text: "say 你好 twice 你好".into(), ranges: vec![4..10, 17..23] };
        let same = focus(&short, 40, 240);
        assert_eq!((same.text.as_str(), &same.ranges), ("say 你好 twice 你好", &short.ranges));
    }

    #[test]
    fn the_matcher_follows_the_mode() {
        let text = SearchOptions::default();
        assert_eq!(text.matcher("Plan parser").unwrap().ranges("the plan"), vec![4..8]);
        assert!(text.matcher("  ").is_none());
        let re = SearchOptions { mode: SearchMode::Regex, case_sensitive: true, ..Default::default() };
        assert!(re.matcher("Plan").unwrap().ranges("the plan").is_empty());
        assert!(re.matcher(" ").is_none());
    }

    #[test]
    fn labels_toggle_and_describe_themselves() {
        let mut o = SearchOptions::default();
        assert_eq!(o.labels_label(), "Any");
        o.toggle_label("thinking");
        assert_eq!(o.labels_label(), "thinking");
        o.toggle_label("tool_result");
        assert_eq!(o.labels_label(), "2 labels");
        o.toggle_label("thinking");
        assert_eq!(o.labels, ["tool_result"]);
        assert!(LABELS.iter().any(|(l, _)| *l == "tool_result"));
    }
}

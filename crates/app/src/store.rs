//! Bridge to `crates/core`: one background thread owns the SQLite index (a `Db` never leaves its
//! thread), serves requests from the UI and streams `StoreEvent`s back over an async channel.
//!
//! Start-up sequence: open the index → `Loaded` with whatever is already indexed (hot start) →
//! incremental scan, streaming `Progress` and every written `Session` (cold start fills the
//! table this way) → `ScanDone` → a second `Loaded` when the scan changed anything, so rows that
//! were streamed before their project's path was known end up exact.
//! The first load includes the local model catalog; scans also reload when its windows change.
//! Prices are installed before that load. After a scan, Unpriced drives a separate catalog
//! worker. Applying its reply streams changed sessions and full usage, never a table reset.
//! Right after the first `Loaded` comes the full ledger usage. Before `ScanDone` each scan
//! sends the Claude sessions it wrote and an independent Codex usage update for the changed
//! owners (full after an external ledger commit). A quiet scan (`Scan { quiet: true }`, the
//! app's automatic ones) sends no `Progress`, and its `Session`s only once it committed; one that
//! finds the index or the usage ledger locked by another process ends in `ScanSkipped` alone
//! instead of `Failed`.
//!
//! A second thread, `asm-reader`, reads directly from Claude's files or Codex's history database.
//! It never needs the ASM index, so a conversation shows up while a scan holds the store thread. It also reads the
//! prompts of a history-only session from `history.jsonl`, and writes TXT exports. Conversation
//! and history requests supersede each other like searches do (`seq`, see `search.rs`), but only
//! within their `ReadLane`: the session table's detail panel and the Usage view's drawer each
//! have their own newest read; exports and weekly reports all run, in order, and supersede no
//! read. Its `Conversation`, `Exported` and `WeeklyReport` events go out on the same channel.
//! A weekly report opens the ledgers and the index read-only (core `report`), never this
//! thread's way to the store's `Db`.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use agent_session_core::agy::{AgyDir, conversation as agy_conversation, snapshot as agy_snapshot};
use agent_session_core::claude::conversation::{conversation_from_history, read_conversation};
use agent_session_core::claude::history::history_prompts;
use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::claude::model_catalog::ModelCatalog;
use agent_session_core::codex::{CodexDir, conversation as codex_conversation, side, snapshot};
use agent_session_core::index::{Db, IndexStats, Indexer, ListFilter, Order, Progress, ScanEvent, ScanReport, is_busy};
use agent_session_core::model::{AgyCall, CodexCall, ExportSource, HistoryView, Provider, Reader, SessionId, SessionSummary, SessionUsage};
use agent_session_core::prices::{self, Outcome};
use agent_session_core::pricing::{self, Overlay};
use agent_session_core::report::{self, WeeklyReportOptions};
use agent_session_core::search::Matcher;
use agent_session_core::transcript::read_transcript;
use agent_session_core::usage::CodexUsageUpdate;
use anyhow::{Result, anyhow, ensure};
use agent_session_core::{config, favorites::{self, FavoritesDir}};
use async_channel::{Receiver, Sender};
use chrono::Local;

use crate::actions::UNSUPPORTED;
use crate::conversation::{self, ConversationView};
use crate::model::SessionRow;
use crate::search::CodexScope;
use crate::weekly::WeeklyReportMade;

pub enum StoreRequest {
    ApplyPrices(Overlay),
    Favorite(SessionId),
    Unfavorite(SessionId),
    UnfavoriteConfirmed { id: SessionId, generation: String },
    SetFavoritesDir(Option<PathBuf>),
    CodexCost { lane: ReadLane, seq: u64, id: SessionId },
    /// The calls an agy row counts (its own and its subagents'), for its Cost tab.
    AgyCost { lane: ReadLane, seq: u64, id: SessionId },
    /// An incremental scan. `quiet` ones (automatic) show nothing until they are through (no
    /// `Progress`, `Session`s after the commit) and give up without a `Failed` when another
    /// process holds the index or the ledger (`ScanSkipped`).
    Scan { quiet: bool },
    Rebuild,
}

#[derive(Debug)]
pub enum StoreEvent {
    Unpriced { models: BTreeSet<String> },
    PricesApplied(Result<Outcome, String>),
    /// Everything in the index, replacing whatever the UI holds.
    Loaded { sessions: Vec<SessionSummary>, catalog: Arc<ModelCatalog>, elapsed: Duration },
    Progress(Progress),
    /// One session written by the running scan (new or changed).
    Session(SessionSummary),
    /// `quiet`: the scan was asked for with `Scan { quiet: true }`.
    ScanDone { report: ScanReport, stats: IndexStats, quiet: bool },
    /// A quiet scan found the index or the usage ledger locked by another process and gave up
    /// (rolled back; it sent nothing before this); the next one tries again.
    ScanSkipped,
    /// Usage ledger rows: every session in the ledger (`full`, once after the first `Loaded`),
    /// or those of the sessions a scan wrote (always before its `ScanDone`). Sessions a scan did
    /// not write keep what the UI has: the ledger never forgets a call.
    Usage { sessions: Vec<SessionUsage>, full: bool, codex: Option<CodexUsageUpdate>, agy: Option<AgyUsageUpdate> },
    /// This run has no usage ledger (one written by a newer version, or it cannot be read).
    UsageUnavailable,
    CodexCost { lane: ReadLane, seq: u64, id: SessionId, calls: Result<Vec<CodexCall>, String> },
    AgyCost { lane: ReadLane, seq: u64, id: SessionId, calls: Result<Vec<AgyCall>, String> },
    /// A transcript read for the detail panel (`Store::read_conversation`), or the prompts of a
    /// history-only session (`Store::read_history`), already built into cards. `read` is the
    /// file read, `build` the conversion; both ran on the reader thread.
    Conversation { seq: u64, session_id: SessionId, conversation: Result<Arc<ConversationView>, String>, read: Duration, build: Duration },
    /// A TXT export (`Store::export`) was written to `dest`: the lines of the transcript that
    /// could not be parsed and were left out, or what went wrong.
    Exported { dest: PathBuf, result: Result<usize, String> },
    /// The weekly report of `week` (`Store::weekly_report`), redacted or not as asked, was
    /// written, or what went wrong.
    WeeklyReport { week: String, redact: bool, result: Result<WeeklyReportMade, String> },
    FavoriteChanged { id: String, favorite: bool },
    /// The favorite package (`generation`) of a Codex thread or an agy conversation is the last
    /// copy of it: taking it out needs a confirmation (`StoreRequest::UnfavoriteConfirmed`).
    ConfirmUnfavorite { id: SessionId, generation: String },
    FavoritesDirChanged { dir: PathBuf, moved: usize, skipped: usize },
    RebuildingRoots,
    Failed(String),
}

/// agy's ledger usage (`Db::agy_ledger_usage`, Claude's format keyed by row key): every owner
/// (`full`, once after the first `Loaded`, when ASM has an agy ledger), or the owners whose rows a
/// scan wrote, an owner that no longer owns anything given empty.
#[derive(Debug)]
pub struct AgyUsageUpdate {
    pub full: bool,
    pub sessions: Vec<SessionUsage>,
}

pub struct Store {
    requests: mpsc::Sender<StoreRequest>,
    reads: mpsc::Sender<ReadRequest>,
    newest: Arc<Newest>,
}

/// Which panel a transcript read is for. A read supersedes the older ones of its own lane only:
/// the Usage drawer opening a session must not drop the read the session table's detail panel
/// is waiting for (a filter change in Usage selects another row there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadLane {
    /// The detail panel of the session table.
    Table,
    /// The drawer of the Usage view.
    Usage,
}

impl ReadLane {
    const ALL: [ReadLane; 2] = [ReadLane::Table, ReadLane::Usage];

    fn ix(self) -> usize {
        self as usize
    }
}

/// The `seq` of the newest read of each lane. `seq`s come from one counter, so they are unique
/// across lanes.
#[derive(Default)]
struct Newest {
    counter: AtomicU64,
    lanes: [AtomicU64; ReadLane::ALL.len()],
}

impl Newest {
    /// A `seq` for a new read of `lane`, which is its newest from now on.
    fn issue(&self, lane: ReadLane) -> u64 {
        let seq = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
        self.lanes[lane.ix()].fetch_max(seq, Ordering::SeqCst);
        seq
    }

    /// A newer read of the same lane was asked for since.
    fn is_stale(&self, lane: ReadLane, seq: u64) -> bool {
        self.lanes[lane.ix()].load(Ordering::SeqCst) != seq
    }

    /// Whether `seq`, of whichever lane, is still the newest read of its lane.
    fn is_current(&self, seq: u64) -> bool {
        self.lanes.iter().any(|newest| newest.load(Ordering::SeqCst) == seq)
    }
}

enum ReadRequest {
    Conversation { lane: ReadLane, seq: u64, session_id: SessionId, path: PathBuf, project_path: String, matcher: Option<Matcher> },
    /// A session only `history.jsonl` has: its prompts, in its group `encoded_dir`.
    History { lane: ReadLane, seq: u64, session_id: SessionId, encoded_dir: String, matcher: Option<Matcher> },
    Codex { lane: ReadLane, seq: u64, session_id: SessionId, view: HistoryView, project_path: String, matcher: Option<Matcher>, scope: Option<CodexScope> },
    CodexPrompts { lane: ReadLane, seq: u64, session_id: SessionId, matcher: Option<Matcher> },
    /// An agy conversation's log (`Locator::agy_log`), its hits marked within the search's
    /// scope as the search counted them.
    Agy { lane: ReadLane, seq: u64, session_id: SessionId, path: PathBuf, project_path: String, matcher: Option<Matcher>, scope: Option<CodexScope> },
    /// The follow-up prompts agy's `history.jsonl` keeps of a conversation without a log, and
    /// `why` it has none (`Locator::unreadable_reason`).
    AgyPrompts { lane: ReadLane, seq: u64, session_id: SessionId, matcher: Option<Matcher>, why: String },
    Refused { lane: ReadLane, seq: u64, session_id: SessionId, reason: String },
    Export { session_id: SessionId, src: ExportSource, dest: PathBuf },
    /// The weekly report of `week` (`2026-W49`) as of `now_ms`, written beside the index.
    WeeklyReport { week: String, redact: bool, now_ms: i64 },
}

impl ReadRequest {
    /// Requests for a detail panel have a lane and a `seq`; a newer one of the lane supersedes
    /// them. Exports and weekly reports have none: they always run and supersede nothing.
    fn lane_and_seq(&self) -> Option<(ReadLane, u64)> {
        match self {
            ReadRequest::Conversation { lane, seq, .. }
            | ReadRequest::History { lane, seq, .. }
            | ReadRequest::Codex { lane, seq, .. }
            | ReadRequest::CodexPrompts { lane, seq, .. }
            | ReadRequest::Agy { lane, seq, .. }
            | ReadRequest::AgyPrompts { lane, seq, .. }
            | ReadRequest::Refused { lane, seq, .. } => Some((*lane, *seq)),
            ReadRequest::Export { .. } | ReadRequest::WeeklyReport { .. } => None,
        }
    }
}

impl Store {
    pub fn spawn(claude: ClaudeDir, codex: CodexDir, agy: AgyDir, db_path: PathBuf, favorites: FavoritesDir) -> (Store, Receiver<StoreEvent>) {
        let (requests, request_rx) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        let (reads, read_rx) = mpsc::channel();
        let newest = Arc::new(Newest::default());
        let (reader_newest, reader_events, reader_claude, reader_codex) = (newest.clone(), event_tx.clone(), claude.clone(), codex.clone());
        let (reader_db, reader_agy) = (db_path.clone(), agy.clone());
        std::thread::Builder::new()
            .name("asm-store".into())
            .spawn(move || run(claude, codex, agy, db_path, favorites, request_rx, event_tx))
            .expect("failed to spawn the store thread");
        std::thread::Builder::new()
            .name("asm-reader".into())
            .spawn(move || serve_reads(read_rx, reader_newest, reader_events, Roots { claude: reader_claude, codex: reader_codex, agy: reader_agy }, Some(&reader_db)))
            .expect("failed to spawn the reader thread");
        (Store { requests, reads, newest }, events)
    }

    /// False when the store thread is gone (it stops when the index cannot be opened): the
    /// request is dropped and no event will ever answer it.
    pub fn request(&self, request: StoreRequest) -> bool {
        self.requests.send(request).is_ok()
    }

    /// Read a transcript for a detail panel on the reader thread, superseding any read of the
    /// same `lane` that has not started yet. Returns the `seq` the `Conversation` event carries;
    /// events of older requests of the lane are stale from now on.
    pub fn read_conversation(&self, lane: ReadLane, session_id: SessionId, path: PathBuf, project_path: String, matcher: Option<Matcher>) -> u64 {
        let seq = self.newest.issue(lane);
        self.reads.send(ReadRequest::Conversation { lane, seq, session_id, path, project_path, matcher }).ok();
        seq
    }

    /// Like `read_conversation`, for a history-only session: its prompts in `history.jsonl`,
    /// one card each.
    pub fn read_history(&self, lane: ReadLane, session_id: SessionId, encoded_dir: String, matcher: Option<Matcher>) -> u64 {
        let seq = self.newest.issue(lane);
        self.reads.send(ReadRequest::History { lane, seq, session_id, encoded_dir, matcher }).ok();
        seq
    }

    fn read_codex(&self, lane: ReadLane, session_id: SessionId, view: HistoryView, project_path: String, matcher: Option<Matcher>, scope: Option<CodexScope>) -> u64 {
        let seq = self.newest.issue(lane);
        self.reads.send(ReadRequest::Codex { lane, seq, session_id, view, project_path, matcher, scope }).ok();
        seq
    }

    fn read_codex_prompts(&self, lane: ReadLane, session_id: SessionId, matcher: Option<Matcher>) -> u64 {
        let seq = self.newest.issue(lane);
        self.reads.send(ReadRequest::CodexPrompts { lane, seq, session_id, matcher }).ok();
        seq
    }

    fn read_agy(&self, lane: ReadLane, session_id: SessionId, path: PathBuf, project_path: String, matcher: Option<Matcher>, scope: Option<CodexScope>) -> u64 {
        let seq = self.newest.issue(lane);
        self.reads.send(ReadRequest::Agy { lane, seq, session_id, path, project_path, matcher, scope }).ok();
        seq
    }

    fn read_agy_prompts(&self, lane: ReadLane, session_id: SessionId, matcher: Option<Matcher>, why: String) -> u64 {
        let seq = self.newest.issue(lane);
        self.reads.send(ReadRequest::AgyPrompts { lane, seq, session_id, matcher, why }).ok();
        seq
    }

    /// Resolve the row's locator once, before handing the work to the reader thread.
    pub fn read_row(&self, lane: ReadLane, row: &SessionRow, matcher: Option<Matcher>, scope: Option<CodexScope>) -> u64 {
        let session_id = row.session_id.clone();
        match row.reader {
            Reader::Transcript if let Some(path) = &row.transcript_path => {
                self.read_conversation(lane, session_id, path.clone(), row.project_path.to_string(), matcher)
            }
            Reader::CodexHistory if let Some(view) = row.codex_history_view() => {
                self.read_codex(lane, session_id, view, row.project_path.to_string(), matcher, scope)
            }
            Reader::History if row.is_codex() => self.read_codex_prompts(lane, session_id, matcher),
            Reader::History => self.read_history(lane, session_id, row.encoded_dir.as_deref().unwrap_or_default().to_string(), matcher),
            Reader::AgyTranscript if let Some(path) = row.agy_log() => {
                self.read_agy(lane, session_id, path.to_path_buf(), row.project_path.to_string(), matcher, scope)
            }
            Reader::AgyHistory => self.read_agy_prompts(lane, session_id, matcher, row.unreadable_reason()),
            _ => {
                let seq = self.newest.issue(lane);
                self.reads.send(ReadRequest::Refused { lane, seq, session_id, reason: row.unreadable_reason() }).ok();
                seq
            }
        }
    }

    /// Write the TXT export of `session_id` to `dest` on the reader thread. Never superseded.
    pub fn export(&self, session_id: SessionId, src: ExportSource, dest: PathBuf) {
        self.reads.send(ReadRequest::Export { session_id, src, dest }).ok();
    }

    /// Make the weekly report of `week` as of `now_ms` on the reader thread (read-only on the
    /// ledgers and the index) and write it to `reports/` beside the index. Never superseded, and
    /// supersedes no read: the answer is `WeeklyReport`.
    pub fn weekly_report(&self, week: String, redact: bool, now_ms: i64) {
        self.reads.send(ReadRequest::WeeklyReport { week, redact, now_ms }).ok();
    }
}

/// The data roots the reader thread reads conversations and exports from.
struct Roots {
    claude: ClaudeDir,
    codex: CodexDir,
    agy: AgyDir,
}

/// Reader thread body: of the conversation and history requests only the newest of each lane is
/// read; whatever queued up before it, or was superseded while being read, is dropped. Every
/// export runs in order. Codex conversation requests also read the latest committed cache facts.
fn serve_reads(requests: mpsc::Receiver<ReadRequest>, newest: Arc<Newest>, events: Sender<StoreEvent>, roots: Roots, index: Option<&std::path::Path>) {
    while let Ok(first) = requests.recv() {
        let mut queued = vec![first];
        queued.extend(requests.try_iter());
        let last_of = ReadLane::ALL.map(|lane| queued.iter().rposition(|r| r.lane_and_seq().is_some_and(|(l, _)| l == lane)));
        for (ix, request) in queued.into_iter().enumerate() {
            let event = match request.lane_and_seq() {
                None => match request {
                    ReadRequest::Export { session_id, src, dest } => export(&session_id, src, dest, &roots.codex),
                    ReadRequest::WeeklyReport { week, redact, now_ms } => weekly_report(week, redact, now_ms, index),
                    _ => continue,
                },
                Some((lane, seq)) if last_of[lane.ix()] != Some(ix) || newest.is_stale(lane, seq) => continue,
                Some(_) => read(request, &roots, index),
            };
            if !event_is_stale(&event, &newest) {
                events.send_blocking(event).ok();
            }
        }
    }
}

fn event_is_stale(event: &StoreEvent, newest: &Newest) -> bool {
    matches!(event, StoreEvent::Conversation { seq, .. } if !newest.is_current(*seq))
}

/// What a read's cards are built with besides the conversation: the Codex thread's notes and
/// cache, the note of Codex's or agy's prompts in `history.jsonl`, agy's hit places.
enum Built {
    Plain,
    Codex(HistoryView),
    CodexPrompts,
    Agy,
    AgyPrompts(String),
}

fn read(request: ReadRequest, roots: &Roots, index: Option<&std::path::Path>) -> StoreEvent {
    let Roots { claude, codex, agy } = roots;
    let started = Instant::now();
    let mut built = Built::Plain;
    let agy_error = |e: agent_session_core::model::Unreadable| anyhow!(e.reason_for(Provider::Agy));
    let (seq, session_id, project_path, matcher, conversation) = match request {
        // the Claude readers below never read another source's session, whatever path it names
        ReadRequest::Conversation { seq, session_id, .. }
        | ReadRequest::History { seq, session_id, .. }
            if session_id.provider() != Provider::Claude =>
        {
            (seq, session_id, String::new(), None, Err(anyhow!(UNSUPPORTED)))
        }
        ReadRequest::Refused { seq, session_id, reason, .. } => (seq, session_id, String::new(), None, Err(anyhow!(reason))),
        ReadRequest::Conversation { seq, session_id, path, project_path, matcher, .. } => {
            let conversation = read_conversation(&path, matcher.as_ref());
            (seq, session_id, project_path, matcher, conversation)
        }
        ReadRequest::History { seq, session_id, encoded_dir, matcher, .. } => {
            let conversation = history_prompts(claude, &encoded_dir, &session_id).map(|prompts| conversation_from_history(&prompts, matcher.as_ref()));
            (seq, session_id, String::new(), matcher, conversation)
        }
        ReadRequest::Codex { seq, session_id, view, project_path, matcher, scope, .. } => {
            let conversation = if session_id.provider() != Provider::Codex || session_id.native() != view.thread {
                Err(anyhow!(UNSUPPORTED))
            } else if let (Some(matcher), Some(scope)) = (&matcher, scope) {
                codex_conversation::read_conversation_scoped(codex, &view, matcher, &|role, label, text| scope.accepts(role, label, text)).map_err(Into::into)
            } else {
                codex_conversation::read_conversation(codex, &view, matcher.as_ref()).map_err(Into::into)
            };
            built = Built::Codex(view);
            (seq, session_id, project_path, matcher, conversation)
        }
        ReadRequest::Agy { seq, session_id, path, project_path, matcher, scope, .. } => {
            let conversation = if session_id.provider() != Provider::Agy {
                Err(anyhow!(UNSUPPORTED))
            } else if let (Some(matcher), Some(scope)) = (&matcher, scope) {
                agy_conversation::read_conversation_scoped(&path, matcher, &|role, label, text| scope.accepts(role, label, text)).map_err(agy_error)
            } else {
                agy_conversation::read_conversation(&path, matcher.as_ref()).map_err(agy_error)
            };
            built = Built::Agy;
            (seq, session_id, project_path, matcher, conversation)
        }
        ReadRequest::AgyPrompts { seq, session_id, matcher, why, .. } => {
            let conversation = match session_id.provider() {
                Provider::Agy => agy_conversation::conversation_from_history(agy, session_id.native(), matcher.as_ref()).map_err(agy_error),
                _ => Err(anyhow!(UNSUPPORTED)),
            };
            built = Built::AgyPrompts(why);
            (seq, session_id, String::new(), matcher, conversation)
        }
        ReadRequest::CodexPrompts { seq, session_id, matcher, .. } => {
            let conversation = if session_id.provider() == Provider::Codex {
                side::read_history(&codex.history_file()).map(|prompts| {
                    let prompts = prompts.and_then(|mut prompts| prompts.remove(session_id.native())).unwrap_or_default();
                    conversation::from_codex_prompts(&prompts, matcher.as_ref())
                })
            } else {
                Err(anyhow!(UNSUPPORTED))
            };
            built = Built::CodexPrompts;
            (seq, session_id, String::new(), matcher, conversation)
        }
        ReadRequest::Export { .. } | ReadRequest::WeeklyReport { .. } => unreachable!("exports and reports are not read for the detail panel"),
    };
    let read = started.elapsed();
    let conversation = conversation.map(|conv| {
        let today = Local::now().date_naive();
        let mut view = match built {
            Built::Agy | Built::AgyPrompts(_) => conversation::build_agy(&conv, &project_path, today),
            _ => conversation::build(&conv, &project_path, today),
        };
        view.pattern = matcher.as_ref().map(|m| m.pattern().to_string());
        match &built {
            Built::Codex(history_view) => {
                view.add_codex_notes(&conv, history_view);
                if let Some(index) = index {
                    match Db::open_read_only(index).and_then(|db| db.codex_cache(&session_id)) {
                        Ok(calls) => view.add_codex_cache(&conv, &calls),
                        Err(error) => {
                            eprintln!("codex cache: {session_id}: {error:#}");
                            view.notes.push("Cache diagnostics unavailable: the index could not be read.".into());
                        }
                    }
                }
            }
            Built::Agy => {
                if let Some(index) = index {
                    match Db::open_read_only(index).and_then(|db| db.agy_cache(&session_id)) {
                        Ok(cache) => view.add_agy_cache(&conv, &cache),
                        Err(error) => {
                            eprintln!("agy cache: {session_id}: {error:#}");
                            view.notes.push("Cache diagnostics unavailable: the index could not be read.".into());
                        }
                    }
                }
            }
            Built::CodexPrompts => view.notes = vec![conversation::CODEX_HISTORY_NOTE.into()],
            Built::AgyPrompts(why) => view.notes = vec![conversation::agy_history_note(why).into()],
            Built::Plain => {}
        }
        Arc::new(view)
    }).map_err(|e| format!("{e:#}"));
    StoreEvent::Conversation { seq, session_id, conversation, read, build: started.elapsed() - read }
}

fn export(session_id: &SessionId, src: ExportSource, dest: PathBuf, codex: &CodexDir) -> StoreEvent {
    let transcript = match src {
        ExportSource::Transcript(src) if session_id.provider() == Provider::Claude => read_transcript(&src),
        ExportSource::Codex(view) if session_id.provider() == Provider::Codex && session_id.native() == view.thread => {
            codex_conversation::read_transcript(codex, &view).map_err(Into::into)
        }
        ExportSource::Agy(log) if session_id.provider() == Provider::Agy => {
            agy_conversation::read_transcript(&log, session_id.native()).map_err(|e| anyhow!(e.reason_for(Provider::Agy)))
        }
        _ => Err(anyhow!(UNSUPPORTED)),
    };
    let result = transcript.and_then(|export| {
        std::fs::write(&dest, export.text).map_err(|e| anyhow!("write {}: {e}", dest.display()))?;
        Ok(export.skipped_lines)
    });
    StoreEvent::Exported { dest, result: result.map_err(|e| format!("{e:#}")) }
}

/// The weekly report of `week`, as of `now_ms`, from the ledgers beside `index` and the index
/// itself (both opened read-only by core), written beside it: `reports/weekly-<week>.html`, or
/// `weekly-<week>-redacted.html` (core `write_weekly_report`). Amounts are always shown: hiding
/// them is `asm report --hide-cost` only (decision 6).
fn weekly_report(week: String, redact: bool, now_ms: i64, index: Option<&std::path::Path>) -> StoreEvent {
    let started = Instant::now();
    let made = (|| {
        let index = index.ok_or_else(|| anyhow!("this reader has no index"))?;
        let opts = WeeklyReportOptions { week: Some(week.clone()), date: None, now_ms, redact, hide_cost: false };
        let report = report::build_weekly_report(index, &opts)?;
        let path = report::write_weekly_report(index, &report, None, None)?;
        Ok::<_, anyhow::Error>(WeeklyReportMade { path, headline: report::headline(&report) })
    })();
    println!("{}", report_timing(&week, made.is_ok(), started.elapsed().as_millis()));
    StoreEvent::WeeklyReport { week, redact, result: made.map_err(|e| format!("{e:#}")) }
}

/// The log line of how long a report took: `made` only once it is written (the app logs the
/// failure itself, with its reason).
fn report_timing(week: &str, written: bool, ms: u128) -> String {
    if written { format!("weekly report: {week} made in {ms}ms") } else { format!("weekly report: {week} not made, {ms}ms") }
}

/// Thread body: every failure becomes a `Failed` event instead of taking the thread down.
fn run(claude: ClaudeDir, codex: CodexDir, agy: AgyDir, db_path: PathBuf, favorites: FavoritesDir, requests: mpsc::Receiver<StoreRequest>, events: Sender<StoreEvent>) {
    let mut worker = match Worker::open(claude, codex, agy, &db_path, favorites, events.clone()) {
        Ok(worker) => worker,
        Err(e) => {
            // refuse requests before saying so: one sent after the app heard of the failure must
            // not wait in the channel for an answer that never comes (`Store::request`)
            drop(requests);
            events.send_blocking(StoreEvent::Failed(format!("open index: {e:#}"))).ok();
            return;
        }
    };
    let fail = |e: anyhow::Error| events.send_blocking(StoreEvent::Failed(format!("{e:#}"))).ok();
    let started = worker.load().and_then(|_| {
        if let Err(e) = worker.load_usage(false) {
            // the index works without the ledger: say so and go on
            events.send_blocking(StoreEvent::UsageUnavailable).ok();
            fail(e);
        }
        worker.unpriced()?;
        worker.scan(false, false)
    });
    if let Err(e) = started {
        fail(e);
    }
    for request in requests {
        worker.serve(request);
    }
}

/// The indexer of every source: Claude's records (and the favorites' copies), the Codex home and
/// the Antigravity CLI root. A Codex home or agy root that is not there only says so in the scan
/// report (`CodexState::NoRoot`, `AgyState::NoRoot`); agy's ledger is then not even opened.
fn indexer(claude: &ClaudeDir, codex: &CodexDir, agy: &AgyDir, favorites: &FavoritesDir) -> Indexer {
    Indexer::new(claude.clone(), Some(favorites.claude())).with_codex(codex.clone())
        .with_favorite_packages(favorites.root.clone())
        .with_agy(agy.clone())
}

struct Worker {
    claude: ClaudeDir,
    codex: CodexDir,
    agy: AgyDir,
    catalog: Arc<ModelCatalog>,
    favorites: FavoritesDir,
    db: Db,
    /// ASM's agy ledger beside the index (`agy_ledger_path`): read at start-up only when it is
    /// there, since reading opens (makes) it.
    agy_ledger: PathBuf,
    codex_ledger: PathBuf,
    indexer: Indexer,
    events: Sender<StoreEvent>,
}

impl Worker {
    fn open(claude: ClaudeDir, codex: CodexDir, agy: AgyDir, db_path: &std::path::Path, favorites: FavoritesDir, events: Sender<StoreEvent>) -> Result<Worker> {
        let started = Instant::now();
        let catalog = Arc::new(ModelCatalog::load(&claude));
        log_catalog(&catalog, started.elapsed());
        let indexer = indexer(&claude, &codex, &agy, &favorites);
        let agy_ledger = agent_session_core::claude::paths::agy_ledger_path(db_path);
        let codex_ledger = agent_session_core::claude::paths::codex_ledger_path(db_path);
        let mut db = Db::open(db_path)?;
        pricing::install(prices::load(db_path).overlay());
        db.reprice()?;
        Ok(Worker { db, codex_ledger, agy_ledger, indexer, claude, codex, agy, catalog, favorites, events })
    }

    /// One request; a failure becomes `Failed`, or `ScanSkipped` for a quiet scan that found the
    /// index or the ledger busy.
    fn serve(&mut self, request: StoreRequest) {
        let quiet = matches!(request, StoreRequest::Scan { quiet: true });
        let result = match request {
            StoreRequest::ApplyPrices(book) => {
                let result = self.apply_prices(book).map_err(|e| format!("{e:#}"));
                self.events.send_blocking(StoreEvent::PricesApplied(result)).map_err(Into::into)
            }
            StoreRequest::Favorite(id) => self.favorite(id, false, None),
            StoreRequest::Unfavorite(id) => self.favorite(id, true, None),
            StoreRequest::UnfavoriteConfirmed { id, generation } => self.favorite(id, true, Some(&generation)),
            StoreRequest::SetFavoritesDir(dir) => self.set_favorites_dir(dir),
            StoreRequest::CodexCost { lane, seq, id } => {
                let calls = self.db.codex_counted_calls(&id).map_err(|error| format!("{error:#}"));
                self.events.send_blocking(StoreEvent::CodexCost { lane, seq, id, calls }).map_err(Into::into)
            }
            StoreRequest::AgyCost { lane, seq, id } => {
                let calls = self.db.agy_counted_calls(&id).map_err(|error| format!("{error:#}"));
                self.events.send_blocking(StoreEvent::AgyCost { lane, seq, id, calls }).map_err(Into::into)
            }
            StoreRequest::Scan { quiet } => self.scan(false, quiet),
            StoreRequest::Rebuild => self.scan(true, false),
        };
        let event = match result {
            Ok(()) => return,
            Err(e) if quiet && is_busy(&e) => {
                println!("scan skipped: {e:#}");
                StoreEvent::ScanSkipped
            }
            Err(e) => StoreEvent::Failed(format!("{e:#}")),
        };
        self.events.send_blocking(event).ok();
    }

    fn favorite(&mut self, id: SessionId, remove: bool, confirmed: Option<&str>) -> Result<()> {
        let s = self.db.session(&id)?.ok_or_else(|| anyhow!("session not found"))?;
        match id.provider() {
            Provider::Codex => {
                if remove && !self.unfavorite_codex(&s, confirmed)? {
                    return Ok(());
                }
                if !remove {
                    let threads = self.db.list_sessions(&ListFilter { provider: Some(Provider::Codex), ..Default::default() })?;
                    snapshot::save(&self.favorites.root, &self.codex, &s, &threads)?;
                }
            }
            Provider::Agy => {
                if remove && !self.unfavorite_agy(&s, confirmed)? {
                    return Ok(());
                }
                if !remove {
                    agy_snapshot::save(&self.favorites.root, &self.agy, &s)?;
                }
            }
            Provider::Claude => self.favorite_claude(&s, remove)?,
        }
        self.scan(false, false)?;
        self.events.send_blocking(StoreEvent::FavoriteChanged { id: id.native().to_string(), favorite: !remove })?;
        Ok(())
    }

    fn favorite_claude(&self, s: &SessionSummary, remove: bool) -> Result<()> {
        let dir = s.encoded_dir.as_deref().unwrap_or_default();
        if remove { favorites::remove(&self.favorites.root, dir, &s.id, &self.favorites.trash)?; }
        else {
            ensure!(!s.locator().reads_history(), "cannot favorite a history-only session");
            favorites::save(&self.favorites.root, s.locator().record_file().ok_or_else(|| anyhow!("no transcript"))?, dir, &s.id)?;
        }
        Ok(())
    }

    fn unfavorite_codex(&self, row: &SessionSummary, confirmed: Option<&str>) -> Result<bool> {
        let view = row.history_view().ok_or_else(|| anyhow!("not a Codex favorite"))?;
        let generation = &view.snapshot.as_ref().ok_or_else(|| anyhow!("not a Codex favorite"))?.generation;
        if let Some(confirmed) = confirmed {
            ensure!(confirmed == generation, "the Codex favorite has changed");
        } else if !snapshot::original_exists(&self.codex, &view) {
            self.events.send_blocking(StoreEvent::ConfirmUnfavorite { id: row.id.clone(), generation: generation.clone() })?;
            return Ok(false);
        }
        snapshot::remove_generation(&self.favorites.root, &row.id, generation, &self.favorites.trash)?;
        Ok(true)
    }

    /// Take agy conversation `row` out of the favorites, once confirmed (`confirmed`: the
    /// generation the user saw) when agy no longer has the log it was saved from.
    fn unfavorite_agy(&self, row: &SessionSummary, confirmed: Option<&str>) -> Result<bool> {
        let saved = row.locator().snapshot().cloned().ok_or_else(|| anyhow!("not an Antigravity favorite"))?;
        if let Some(confirmed) = confirmed {
            ensure!(confirmed == saved.generation, "the Antigravity favorite has changed");
        } else if !agy_snapshot::original_exists(&self.agy, &saved, &row.id) {
            self.events.send_blocking(StoreEvent::ConfirmUnfavorite { id: row.id.clone(), generation: saved.generation })?;
            return Ok(false);
        }
        agy_snapshot::remove_generation(&self.favorites.root, &row.id, &saved.generation, &self.favorites.trash)?;
        Ok(true)
    }

    fn set_favorites_dir(&mut self, dir: Option<PathBuf>) -> Result<()> {
        ensure!(!self.favorites.from_env, "由环境变量 ASM_FAVORITES_DIR 指定");
        let db_path = self.db.path().unwrap().to_path_buf();
        let new = config::canonical_root(&dir.clone().unwrap_or_else(|| config::default_favorites_dir(&db_path)))?;
        let report = favorites::migrate_with_commit(&self.favorites.root, &new, &self.claude, || self.db.transaction(|db| {
            db.set_meta("favorites_root", &config::canonical_root(&new.join("claude"))?.to_string_lossy())?;
            config::write_favorites_dir(&db_path, dir.as_ref().map(|_| new.as_path()))
        }))?;
        self.favorites.root = new.clone(); self.indexer = indexer(&self.claude, &self.codex, &self.agy, &self.favorites);
        self.scan(false, false)?;
        self.events.send_blocking(StoreEvent::FavoritesDirChanged { dir: new, moved: report.moved, skipped: report.skipped })?; Ok(())
    }

    fn load(&self) -> Result<()> {
        let t = Instant::now();
        let sessions = self.db.list_sessions(&ListFilter { order: Order::UpdatedDesc, ..Default::default() })?;
        self.events.send_blocking(StoreEvent::Loaded { sessions, catalog: self.catalog.clone(), elapsed: t.elapsed() })?;
        Ok(())
    }

    fn unpriced(&self) -> Result<()> {
        self.events.send_blocking(StoreEvent::Unpriced { models: self.db.unpriced_models()? })?;
        Ok(())
    }

    /// Compare with the installed book (the CLI can have updated the shared file).
    /// Describe only prices used by local calls, even on the first catalog download.
    fn apply_prices(&mut self, book: Overlay) -> Result<Outcome> {
        let old = pricing::overlay();
        let mut added = BTreeSet::new();
        let mut changed = BTreeSet::new();
        let mut missing = BTreeSet::new();
        for (provider, raw, api) in self.db.used_models()? {
            if provider == Provider::Codex && api.as_deref() != Some("openai") { continue; }
            let before = old.rates(provider, &raw);
            let after = book.rates(provider, &raw);
            if after.is_none() {
                missing.insert(raw.clone());
            }
            if before != after {
                let group = if before.is_none() { &mut added } else { &mut changed };
                group.insert(pricing::catalog_key(provider, &raw).1.to_owned());
            }
        }
        pricing::install(book);
        let ids = match self.db.reprice() {
            Ok(ids) => ids,
            Err(error) => {
                pricing::install((*old).clone());
                return Err(error);
            }
        };
        println!("prices: repriced {} sessions", ids.len());
        for id in &ids {
            if let Some(row) = self.db.session(id)? {
                self.events.send_blocking(StoreEvent::Session(row))?;
            }
        }
        if !ids.is_empty() {
            self.load_usage(true)?;
        }
        if !added.is_empty() || !changed.is_empty() {
            return Ok(Outcome::Changed { added: added.into_iter().collect(), changed: changed.into_iter().collect() });
        }
        // A published standard rate can still leave individual calls unpriced.
        let unpriced = self.db.unpriced_models()?;
        let models: Vec<_> = unpriced.intersection(&missing).cloned().collect();
        Ok(if models.is_empty() { Outcome::UpToDate } else { Outcome::Missing { models } })
    }

    /// Every session in the usage ledger, or `UsageUnavailable` when this run has none.
    fn load_usage(&self, repriced: bool) -> Result<()> {
        // Price changes don't advance the Codex ledger's incremental cursor.
        let codex = if repriced && self.codex_ledger.exists() {
            self.db.codex_ledger_usage(None)?.map(|sessions| CodexUsageUpdate { full: true, sessions })
        } else {
            self.codex_usage_update()
        };
        // a run that never read agy leaves the agy ledger unmade
        let agy = if self.agy_ledger.exists() { self.agy_usage_update(None) } else { None };
        let claude = self.db.ledger_usage(None);
        if let Ok(Some(sessions)) = claude {
            self.events.send_blocking(StoreEvent::Usage { sessions, full: true, codex, agy })?;
        } else {
            if codex.is_some() || agy.is_some() {
                self.events.send_blocking(StoreEvent::Usage { sessions: Vec::new(), full: false, codex, agy })?;
            }
            claude?;
            self.events.send_blocking(StoreEvent::UsageUnavailable)?;
        }
        Ok(())
    }

    /// agy's ledger usage of the owners of `written` (`None`: all of it). Like Codex's, a failure
    /// is logged and leaves the usage the UI has.
    fn agy_usage_update(&self, written: Option<&[SessionId]>) -> Option<AgyUsageUpdate> {
        self.db.agy_ledger_usage(written).map(|sessions| sessions.map(|sessions| AgyUsageUpdate { full: written.is_none(), sessions })).unwrap_or_else(|error| {
            eprintln!("agy usage: {error:#}");
            None
        })
    }

    fn codex_usage_update(&self) -> Option<CodexUsageUpdate> {
        self.db.codex_ledger_usage_update().unwrap_or_else(|error| {
            eprintln!("Codex usage: {error:#}");
            None
        })
    }

    /// A rebuild empties the index but not the ledger, so the UI keeps the usage it has.
    fn scan(&mut self, rebuild: bool, quiet: bool) -> Result<()> {
        if rebuild {
            self.db.clear_all()?;
            self.load()?;
            self.unpriced()?;
        }
        let events = self.events.clone();
        let mut written = Vec::new();
        // the agy rows written and the owners they count under: whose usage may have changed
        let mut agy_owners = Vec::new();
        // A quiet scan shows nothing until it is through: no progress, and the rows it wrote only
        // once its transaction committed (one that waited for a lock and gave up rolled back).
        let mut held = Vec::new();
        let result = self.indexer.scan_streaming(&mut self.db, &mut |ev| match ev {
            ScanEvent::Progress(_) if quiet => {}
            ScanEvent::Progress(p) => {
                events.send_blocking(StoreEvent::Progress(p)).ok();
            }
            ScanEvent::Session(s) => {
                written.push(s.id.clone());
                if s.id.provider() == Provider::Agy {
                    agy_owners.push(s.id.clone());
                    agy_owners.extend(s.usage_owner.clone());
                }
                if quiet {
                    held.push(s);
                } else {
                    events.send_blocking(StoreEvent::Session(s)).ok();
                }
            }
        });
        let report = match result {
            Err(e) if e.is::<agent_session_core::index::indexer::RootsChanged>() => {
                self.events.send_blocking(StoreEvent::RebuildingRoots)?;
                return self.scan(true, false);
            }
            result => result?,
        };
        for s in held {
            self.events.send_blocking(StoreEvent::Session(s))?;
        }
        let sessions = self.db.ledger_usage(Some(&written))?.unwrap_or_default();
        let codex = self.codex_usage_update();
        agy_owners.sort_unstable();
        agy_owners.dedup();
        let agy = if agy_owners.is_empty() { None } else { self.agy_usage_update(Some(&agy_owners)) };
        if !sessions.is_empty() || codex.is_some() || agy.is_some() {
            self.events.send_blocking(StoreEvent::Usage { sessions, full: false, codex, agy })?;
        }
        // a Codex thread or agy conversation deleted, or turned into a history row, has no event
        // of its own: the reload takes it off the table; what Codex added to a conversation
        // changes no row, but the reload runs the search on screen again (`refresh_search`)
        let codex_changed = report.codex.as_ref().is_some_and(|c| c.changed());
        let agy_changed = report.agy.as_ref().is_some_and(|a| a.changed());
        let changed = report.files_seen != report.files_unchanged || report.files_missing > 0 || report.history_sessions > 0 || codex_changed || agy_changed;
        // The status bar counts the indexed messages of both sources.
        self.events.send_blocking(StoreEvent::ScanDone { report, stats: self.db.stats_for(None)?, quiet })?;
        let started = Instant::now();
        let catalog = Arc::new(ModelCatalog::load(&self.claude));
        let catalog_changed = catalog.windows() != self.catalog.windows();
        if catalog_changed {
            log_catalog(&catalog, started.elapsed());
        }
        self.catalog = catalog;
        if changed || catalog_changed {
            self.load()?;
        }
        // Unchanged scans still drive the daily check.
        self.unpriced()
    }
}

fn log_catalog(catalog: &ModelCatalog, elapsed: Duration) {
    let skipped = catalog.files().iter().filter(|f| f.error.is_some()).count();
    println!("model catalog: {} models from {} files ({} skipped) in {:.3} ms",
        catalog.windows().len(), catalog.files().len(), skipped, elapsed.as_secs_f64() * 1000.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::Card;

    const S1: &str = "11111111-aaaa-4bbb-8ccc-000000000001";

    fn write_catalog(claude: &ClaudeDir, window: u64, fetched: i64) {
        std::fs::create_dir_all(claude.model_catalog_dir()).unwrap();
        let value = serde_json::json!({"fetchedAt": fetched, "catalog": {"config": {"models": [
            {"id": "claude-opus-9", "runtime": {"max_input_tokens": window}}
        ]}}});
        std::fs::write(claude.model_catalog_dir().join("test-cc.json"), value.to_string()).unwrap();
    }

    #[test]
    fn the_first_load_includes_the_catalog_even_with_no_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let claude = ClaudeDir::new(dir.path().join("claude"));
        write_catalog(&claude, 1_000_000, 1);
        let (_store, events) = spawn(claude, dir.path().join("index.sqlite"));
        assert!(matches!(events.recv_blocking().unwrap(), StoreEvent::Loaded { sessions, catalog, .. }
            if sessions.is_empty() && catalog.window("claude-opus-9") == Some(1_000_000)));
    }

    #[test]
    fn scans_reload_only_when_catalog_windows_change_including_removal() {
        let dir = tempfile::tempdir().unwrap();
        let claude = ClaudeDir::new(dir.path().join("claude"));
        write_catalog(&claude, 1_000_000, 1);
        let (tx, events) = async_channel::unbounded();
        let favorites = FavoritesDir { root: dir.path().join("favorites"), trash: favorites::Trash::Dir(dir.path().join("trash")), from_env: false };
        let mut worker = Worker::open(claude.clone(), CodexDir::new(dir.path().join("codex")), AgyDir::new(dir.path().join("agy")), &dir.path().join("index.sqlite"), favorites, tx).unwrap();
        worker.scan(false, false).unwrap();
        let drain = || std::iter::from_fn(|| events.try_recv().ok()).collect::<Vec<_>>();
        assert!(!drain().iter().any(|e| matches!(e, StoreEvent::Loaded { .. })));
        for (window, fetched, reload) in [(500_000, 2, true), (500_000, 3, false)] {
            write_catalog(&claude, window, fetched);
            worker.scan(false, false).unwrap();
            let seen = drain();
            assert_eq!(seen.iter().filter(|e| matches!(e, StoreEvent::Loaded { .. })).count(), usize::from(reload));
            let scan = seen.iter().position(|e| matches!(e, StoreEvent::ScanDone { .. })).unwrap();
            if reload {
                assert!(matches!(seen.get(scan + 1), Some(StoreEvent::Loaded { sessions, catalog, .. })
                    if sessions.is_empty() && catalog.window("claude-opus-9") == Some(window)));
            }
        }
        std::fs::remove_dir_all(claude.model_catalog_dir()).unwrap();
        worker.scan(false, false).unwrap();
        assert!(drain().iter().any(|e| matches!(e, StoreEvent::Loaded { catalog, .. } if catalog.windows().is_empty())));
    }

    fn spawn(claude: ClaudeDir, db: PathBuf) -> (Store, Receiver<StoreEvent>) {
        let root = db.with_file_name("favorites"); let trash = favorites::Trash::Dir(db.with_file_name("trash"));
        Store::spawn(claude, CodexDir::new(db.with_file_name("codex")), AgyDir::new(db.with_file_name("agy")), db, FavoritesDir { root, trash, from_env: false })
    }

    #[test]
    fn favorite_and_unfavorite_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite")); until_settled(&events);
        for (request, expected) in [(StoreRequest::Favorite(SessionId::claude(S1)), true), (StoreRequest::Unfavorite(SessionId::claude(S1)), false)] {
            store.request(request);
            loop {
                match events.recv_blocking().unwrap() {
                    StoreEvent::FavoriteChanged { favorite, .. } => { assert_eq!(favorite, expected); break; }
                    StoreEvent::Failed(e) => panic!("{e}"),
                    _ => {}
                }
            }
        }
    }

    fn fixture_claude() -> ClaudeDir {
        ClaudeDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/claude"))
    }

    /// Events up to and including the `Loaded` that follows a scan (or `ScanDone` if nothing changed).
    fn until_settled(events: &Receiver<StoreEvent>) -> Vec<StoreEvent> {
        let mut seen = Vec::new();
        loop {
            let ev = events.recv_blocking().expect("store thread ended early");
            let scan_changed = match &ev {
                StoreEvent::ScanDone { report, .. } => Some(report.files_seen != report.files_unchanged || report.history_sessions > 0),
                _ => None,
            };
            let reloaded = matches!(ev, StoreEvent::Loaded { .. }) && seen.iter().any(|e| matches!(e, StoreEvent::ScanDone { .. }));
            seen.push(ev);
            if scan_changed == Some(false) || reloaded {
                return seen;
            }
        }
    }

    fn loaded_counts(events: &[StoreEvent]) -> Vec<usize> {
        events.iter().filter_map(|e| if let StoreEvent::Loaded { sessions, .. } = e { Some(sessions.len()) } else { None }).collect()
    }

    fn streamed(events: &[StoreEvent]) -> usize {
        events.iter().filter(|e| matches!(e, StoreEvent::Session(_))).count()
    }

    #[test]
    fn a_cold_start_shows_an_empty_table_then_streams_every_session_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let (_store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));
        let seen = until_settled(&events);
        assert!(matches!(seen.first(), Some(StoreEvent::Loaded { sessions, .. }) if sessions.is_empty()));
        assert_eq!(streamed(&seen), 8, "4 transcripts + 4 history-only sessions");
        assert!(seen.iter().any(|e| matches!(e, StoreEvent::Progress(p) if p.done == p.total && p.total == 4)));
        assert_eq!(loaded_counts(&seen), [0, 8], "the final reload carries the exact rows");
        assert!(!seen.iter().any(|e| matches!(e, StoreEvent::Failed(_))));
    }

    #[test]
    fn a_hot_start_loads_from_the_index_and_the_scan_stays_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("index.sqlite");
        {
            let (_store, events) = spawn(fixture_claude(), db_path.clone());
            until_settled(&events);
        }
        let (_store, events) = spawn(fixture_claude(), db_path);
        let seen = until_settled(&events);
        assert_eq!(loaded_counts(&seen), [8], "one load, no reload");
        assert_eq!(streamed(&seen), 0);
        let Some(StoreEvent::Loaded { sessions, .. }) = seen.first() else { panic!("first event must be Loaded") };
        assert!(sessions.windows(2).all(|w| w[0].updated_at >= w[1].updated_at), "newest first");
    }

    #[test]
    fn a_rebuild_streams_everything_again() {
        let dir = tempfile::tempdir().unwrap();
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));
        until_settled(&events);

        store.request(StoreRequest::Rebuild);
        let seen = until_settled(&events);
        assert_eq!(loaded_counts(&seen), [0, 8], "the table empties, then fills again");
        assert_eq!(streamed(&seen), 8);
    }

    const S2: &str = "22222222-aaaa-4bbb-8ccc-000000000002";
    const ALPHA: &str = "/Users/me/Code/alpha";

    fn transcript(id: &str) -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/claude/projects/-Users-me-Code-alpha")).join(format!("{id}.jsonl"))
    }

    /// Events up to and including the `Conversation` of `seq`.
    fn until_conversation(events: &Receiver<StoreEvent>, seq: u64) -> Vec<StoreEvent> {
        let mut seen = Vec::new();
        loop {
            let ev = events.recv_blocking().expect("store threads ended early");
            let done = matches!(&ev, StoreEvent::Conversation { seq: s, .. } if *s == seq);
            seen.push(ev);
            if done {
                return seen;
            }
        }
    }

    fn conversation_of(ev: &StoreEvent) -> (u64, &str, &Result<Arc<ConversationView>, String>) {
        let StoreEvent::Conversation { seq, session_id, conversation, .. } = ev else { panic!("expected a Conversation, got {ev:?}") };
        (*seq, session_id.row_key(), conversation)
    }

    #[test]
    fn a_conversation_is_served_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));
        until_settled(&events);

        let seq = store.read_conversation(ReadLane::Table, SessionId::claude(S1), transcript(S1), ALPHA.into(), None);
        let seen = until_conversation(&events, seq);
        let (_, session_id, view) = conversation_of(seen.last().unwrap());
        let view = view.as_ref().unwrap();
        assert_eq!(session_id, S1);
        assert_eq!((view.summary.as_ref(), view.cards.len()), ("4 turns · 3 tool calls · 1 cache rebuild", 4), "read from the transcript, built into cards; the fixture's last call came back a day later");
        assert!(view.pattern.is_none() && view.hits.is_empty());

        let matcher = Matcher::words("parser").unwrap();
        let seq = store.read_conversation(ReadLane::Table, SessionId::claude(S1), transcript(S1), ALPHA.into(), Some(matcher.clone()));
        let seen = until_conversation(&events, seq);
        let view = conversation_of(seen.last().unwrap()).2.as_ref().unwrap();
        assert_eq!(view.pattern.as_deref(), Some(matcher.pattern()), "the view says which search it was marked for");
        assert!(!view.hits.is_empty());
    }

    #[test]
    fn a_conversation_is_served_before_the_first_scan_settles() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("index.sqlite");
        // another writer holds the index: the store thread's scan waits for it
        let writer = Db::open(&db_path).unwrap();
        writer.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
        let (store, events) = spawn(fixture_claude(), db_path);

        let asked = Instant::now();
        let seq = store.read_conversation(ReadLane::Table, SessionId::claude(S1), transcript(S1), ALPHA.into(), None);
        let seen = until_conversation(&events, seq);
        assert!(asked.elapsed() < Duration::from_secs(3), "served at once, not after the busy timeout gave up: {:?}", asked.elapsed());
        assert!(conversation_of(seen.last().unwrap()).2.is_ok());
        assert!(!seen.iter().any(|e| matches!(e, StoreEvent::ScanDone { .. } | StoreEvent::Failed(_))), "the scan is still waiting: {seen:?}");

        writer.conn().execute_batch("COMMIT").unwrap();
        let settled = until_settled(&events);
        assert!(!settled.iter().any(|e| matches!(e, StoreEvent::Failed(_))));
        assert_eq!(streamed(&settled), 8, "and the scan goes on once the index is free");
    }

    #[test]
    fn a_newer_request_supersedes_the_one_before() {
        // queued requests: only the newest one is read
        let (requests, queue) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        for (seq, id) in [(1, S1), (2, S2), (3, S1)] {
            requests.send(ReadRequest::Conversation { lane: ReadLane::Table, seq, session_id: SessionId::claude(id), path: transcript(id), project_path: ALPHA.into(), matcher: None }).unwrap();
        }
        drop(requests);
        serve_reads(queue, newest(3, 0), event_tx, roots(no_codex()), None);
        let served: Vec<u64> = std::iter::from_fn(|| events.try_recv().ok()).map(|e| conversation_of(&e).0).collect();
        assert_eq!(served, [3]);

        // through the store: whatever arrives for the older request arrives before the newer one
        let dir = tempfile::tempdir().unwrap();
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));
        let old = store.read_conversation(ReadLane::Table, SessionId::claude(S1), transcript(S1), ALPHA.into(), None);
        let new = store.read_conversation(ReadLane::Table, SessionId::claude(S2), transcript(S2), ALPHA.into(), None);
        assert!(new > old);
        let seen = until_conversation(&events, new);
        let conversations: Vec<(u64, &str)> = seen.iter().filter(|e| matches!(e, StoreEvent::Conversation { .. })).map(|e| { let (seq, id, _) = conversation_of(e); (seq, id) }).collect();
        assert_eq!(conversations.last(), Some(&(new, S2)));
        assert!(conversations[..conversations.len() - 1].iter().all(|(seq, _)| *seq == old), "{conversations:?}");
    }

    fn conversation_request(lane: ReadLane, seq: u64, id: &str) -> ReadRequest {
        ReadRequest::Conversation { lane, seq, session_id: SessionId::claude(id), path: transcript(id), project_path: ALPHA.into(), matcher: None }
    }

    /// What the reader answered, in order: `conv <seq>` or `weekly <week> ok|<error>`.
    fn answered(events: &Receiver<StoreEvent>) -> Vec<String> {
        std::iter::from_fn(|| events.try_recv().ok())
            .map(|e| match e {
                StoreEvent::Conversation { seq, .. } => format!("conv {seq}"),
                StoreEvent::WeeklyReport { week, result, .. } => format!("weekly {week} {}", result.map_or_else(|e| e, |_| "ok".into())),
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// A report request is never superseded by a detail read, and supersedes none: queued between
    /// two reads of the table's panel, the report and the newer read are answered; queued after
    /// the panel's newest read, both are answered.
    #[test]
    fn a_weekly_report_neither_supersedes_nor_is_superseded_by_detail_reads() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.sqlite");
        let now = chrono::Utc::now().timestamp_millis();
        let report = |week: &str| ReadRequest::WeeklyReport { week: week.into(), redact: false, now_ms: now };

        let (requests, queue) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        requests.send(conversation_request(ReadLane::Table, 1, S1)).unwrap();
        requests.send(report("2026-W37")).unwrap();
        requests.send(conversation_request(ReadLane::Table, 2, S2)).unwrap();
        drop(requests);
        serve_reads(queue, newest(2, 0), event_tx, roots(no_codex()), Some(&index));
        assert_eq!(answered(&events), ["weekly 2026-W37 ok", "conv 2"]);

        let (requests, queue) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        requests.send(conversation_request(ReadLane::Table, 3, S1)).unwrap();
        requests.send(report("2026-W37")).unwrap();
        requests.send(report("2026-W36")).unwrap();
        drop(requests);
        serve_reads(queue, newest(3, 0), event_tx, roots(no_codex()), Some(&index));
        assert_eq!(answered(&events), ["conv 3", "weekly 2026-W37 ok", "weekly 2026-W36 ok"], "every report is made");
    }

    /// The report is written beside the index (`reports/`), read-only on the ledgers and the
    /// index: their files are not created by it. A week that cannot be made says why.
    #[test]
    fn a_weekly_report_is_written_beside_the_index_or_says_why_not() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.sqlite");
        let now = chrono::Utc::now().timestamp_millis();
        let (requests, queue) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        requests.send(ReadRequest::WeeklyReport { week: "2026-W37".into(), redact: true, now_ms: now }).unwrap();
        requests.send(ReadRequest::WeeklyReport { week: "2026-W99".into(), redact: false, now_ms: now }).unwrap();
        drop(requests);
        serve_reads(queue, newest(0, 0), event_tx, roots(no_codex()), Some(&index));
        let events: Vec<StoreEvent> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        let [StoreEvent::WeeklyReport { week, redact: true, result: Ok(made) }, StoreEvent::WeeklyReport { redact: false, result: Err(error), .. }] = &events[..] else { panic!("{events:?}") };
        assert_eq!(week, "2026-W37");
        assert_eq!(made.path, dir.path().join("reports/weekly-2026-W37-redacted.html"), "the redacted one has its own name");
        let html = std::fs::read_to_string(&made.path).unwrap();
        assert!(html.contains(r#""redacted":true"#), "made redacted");
        assert!(made.headline.starts_with("2026-W37"), "{}", made.headline);
        assert!(error.contains("2026-W99"), "{error}");
        let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["reports"], "no index or ledger was made");

        // a reader without an index (tests of other panels) refuses instead of guessing a place
        let (requests, queue) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        requests.send(ReadRequest::WeeklyReport { week: "2026-W37".into(), redact: false, now_ms: now }).unwrap();
        drop(requests);
        serve_reads(queue, newest(0, 0), event_tx, roots(no_codex()), None);
        assert!(matches!(events.try_recv(), Ok(StoreEvent::WeeklyReport { result: Err(_), .. })));
    }

    /// A report that could not be written was not made: the log says how long it took to give up
    /// (acceptance: `made in …ms` came before `failed: write …`).
    #[test]
    fn the_timing_line_says_made_only_for_a_written_report() {
        assert_eq!(report_timing("2026-W49", true, 812), "weekly report: 2026-W49 made in 812ms");
        assert_eq!(report_timing("2026-W49", false, 3193), "weekly report: 2026-W49 not made, 3193ms");
    }

    /// What the reader thread knows when the newest requests are `table` and `usage` (0: none).
    fn newest(table: u64, usage: u64) -> Arc<Newest> {
        Arc::new(Newest { counter: AtomicU64::new(table.max(usage)), lanes: [AtomicU64::new(table), AtomicU64::new(usage)] })
    }

    /// A Codex home no machine has.
    fn no_codex() -> CodexDir {
        CodexDir::new("/nonexistent/asm-tests/codex")
    }

    /// The reader's roots: the fixture's Claude data, `codex`, no agy root.
    fn roots(codex: CodexDir) -> Roots {
        Roots { claude: fixture_claude(), codex, agy: AgyDir::new("/nonexistent/asm-tests/agy") }
    }

    #[test]
    fn reads_of_the_two_panels_do_not_supersede_each_other() {
        // queued: the session table's #1, the Usage drawer's #2, the table's #3. A newer read
        // supersedes only the ones of its own panel: #1 is dropped, #2 and #3 are read.
        let (requests, queue) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        for (lane, seq, id) in [(ReadLane::Table, 1, S1), (ReadLane::Usage, 2, S2), (ReadLane::Table, 3, S1)] {
            requests.send(ReadRequest::Conversation { lane, seq, session_id: SessionId::claude(id), path: transcript(id), project_path: ALPHA.into(), matcher: None }).unwrap();
        }
        drop(requests);
        serve_reads(queue, newest(3, 2), event_tx, roots(no_codex()), None);
        let served: Vec<(u64, String)> = std::iter::from_fn(|| events.try_recv().ok()).map(|e| { let (seq, id, _) = conversation_of(&e); (seq, id.to_string()) }).collect();
        assert_eq!(served, [(2, S2.to_string()), (3, S1.to_string())]);

        // a read the panel's newer one overtook while it waited is dropped too, and so is its answer
        let (requests, queue) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        requests.send(ReadRequest::Conversation { lane: ReadLane::Usage, seq: 4, session_id: SessionId::claude(S2), path: transcript(S2), project_path: ALPHA.into(), matcher: None }).unwrap();
        drop(requests);
        serve_reads(queue, newest(3, 5), event_tx, roots(no_codex()), None);
        assert!(events.try_recv().is_err(), "the drawer asked again since");

        // through the store: each panel's read is answered although the other asked in between
        let dir = tempfile::tempdir().unwrap();
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));
        let table = store.read_conversation(ReadLane::Table, SessionId::claude(S1), transcript(S1), ALPHA.into(), None);
        let drawer = store.read_conversation(ReadLane::Usage, SessionId::claude(S2), transcript(S2), ALPHA.into(), None);
        assert!(drawer > table);
        let mut answered = Vec::new();
        while answered.len() < 2 {
            if let ev @ StoreEvent::Conversation { .. } = events.recv_blocking().expect("store threads ended early") {
                let (seq, id, view) = conversation_of(&ev);
                assert!(view.is_ok());
                answered.push((seq, id.to_string()));
            }
        }
        answered.sort();
        assert_eq!(answered, [(table, S1.to_string()), (drawer, S2.to_string())]);
    }

    #[test]
    fn history_prompts_are_served_for_a_history_session() {
        const S4: &str = "44444444-aaaa-4bbb-8ccc-000000000004";
        let dir = tempfile::tempdir().unwrap();
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));

        let matcher = Matcher::words("flaky").unwrap();
        let seq = store.read_history(ReadLane::Table, SessionId::claude(S4), "-Users-me-Code-alpha".into(), Some(matcher.clone()));
        let seen = until_conversation(&events, seq);
        let (_, session_id, view) = conversation_of(seen.last().unwrap());
        let view = view.as_ref().unwrap();
        assert_eq!(session_id, S4);
        assert_eq!(view.cards.len(), 4, "one card per prompt of the session in history.jsonl");
        let Card::Turn(second) = &view.cards[1] else { panic!("a prompt is a turn card") };
        assert_eq!(second.label, "TURN 2");
        assert!(second.prompt.text.contains("Fix the flaky test") && second.prompt.text.contains("line1\nline2\nline3"), "pasted text restored: {:?}", second.prompt.text);
        assert_eq!((view.pattern.as_deref(), view.hits.len()), (Some(matcher.pattern()), 1), "marked like a transcript");

        let seq = store.read_history(ReadLane::Table, SessionId::claude("history:-Users-me-Code-beta:1748736000000"), "-Users-me-Code-beta".into(), None);
        let seen = until_conversation(&events, seq);
        assert_eq!(conversation_of(seen.last().unwrap()).2.as_ref().unwrap().cards.len(), 2, "an anonymous session is its time group");
    }

    /// Events up to and including the first `Exported`.
    fn until_exported(events: &Receiver<StoreEvent>) -> (PathBuf, Result<usize, String>) {
        loop {
            if let StoreEvent::Exported { dest, result } = events.recv_blocking().expect("store threads ended early") {
                return (dest, result);
            }
        }
    }

    #[test]
    fn an_export_writes_the_file_and_reports_skipped_lines() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join(format!("{S1}.jsonl"));
        let mut text = std::fs::read_to_string(transcript(S1)).unwrap();
        text.push_str("not json\n");
        std::fs::write(&src, text).unwrap();
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));

        let dest = dir.path().join("out").join("alpha-11111111.txt");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        store.export(SessionId::claude(S1), ExportSource::Transcript(src.clone()), dest.clone());
        let expected = agent_session_core::transcript::read_transcript(&src).unwrap();
        assert!(expected.skipped_lines >= 1);
        assert_eq!(until_exported(&events), (dest.clone(), Ok(expected.skipped_lines)));
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), expected.text, "what asm transcript writes");

        store.export(SessionId::claude(S1), ExportSource::Transcript(dir.path().join("gone.jsonl")), dir.path().join("gone.txt"));
        let (_, result) = until_exported(&events);
        assert!(result.is_err_and(|e| e.contains("gone.jsonl")));
    }

    /// R5: each reader reads its own source's records only. A Claude reader asked for another
    /// source's session answers with a refusal, even when its path leads to a Claude transcript,
    /// and the Codex reader refuses Claude's sessions; an export of either writes nothing.
    #[test]
    fn a_session_of_another_source_is_refused_not_read_as_claude_s() {
        const S4: &str = "44444444-aaaa-4bbb-8ccc-000000000004";
        let dir = tempfile::tempdir().unwrap();
        let (store, events, _) = spawn_codex(dir.path());
        let codex = SessionId::codex(S1);
        let refused = |events: &Receiver<StoreEvent>, seq| {
            let seen = until_conversation(events, seq);
            conversation_of(seen.last().unwrap()).2.as_ref().err().cloned()
        };

        let seq = store.read_conversation(ReadLane::Table, codex.clone(), transcript(S1), ALPHA.into(), None);
        let seen = until_conversation(&events, seq);
        let (_, id, view) = conversation_of(seen.last().unwrap());
        assert_eq!(id, codex.row_key());
        assert_eq!(view.as_ref().err().map(String::as_str), Some(crate::actions::UNSUPPORTED));
        let seq = store.read_history(ReadLane::Usage, SessionId::codex(S4), "-Users-me-Code-alpha".into(), None);
        assert_eq!(refused(&events, seq).as_deref(), Some(crate::actions::UNSUPPORTED));

        // Claude's S1 under a Codex thread's view, and as a deleted thread: not read
        let main = HistoryView { thread: rid(0x41), ..Default::default() };
        let seq = store.read_codex(ReadLane::Table, SessionId::claude(rid(0x41)), main.clone(), ALPHA.into(), None, None);
        assert_eq!(refused(&events, seq).as_deref(), Some(crate::actions::UNSUPPORTED));
        let seq = store.read_codex_prompts(ReadLane::Table, SessionId::claude(rid(0x48)), None);
        assert_eq!(refused(&events, seq).as_deref(), Some(crate::actions::UNSUPPORTED));

        let dest = dir.path().join("codex.txt");
        store.export(codex, ExportSource::Transcript(transcript(S1)), dest.clone());
        assert_eq!(until_exported(&events), (dest.clone(), Err(crate::actions::UNSUPPORTED.to_string())));
        store.export(SessionId::claude(rid(0x41)), ExportSource::Codex(main), dest.clone());
        assert_eq!(until_exported(&events), (dest.clone(), Err(crate::actions::UNSUPPORTED.to_string())));
        assert!(!dest.exists());
    }

    // ---- Codex threads (cdx-p2-app) -------------------------------------------------------

    /// Threads of core's Codex fixture `codex_history` (`gen_fixtures.py`, `history_threads`):
    /// 0x41 the main thread, 0x42 a fork of it, 0x44 a fork of a thread the history database does
    /// not have, 0x48 one only in the state database (two prompts in `history.jsonl`), 0x49 one
    /// still running.
    fn rid(n: u32) -> String {
        format!("019a{n:04x}-c0de-7000-8000-{n:012x}")
    }

    /// The store on the fixture's Claude data and a copy of `codex_history` as its Codex home
    /// (`<dir>/codex`, where `spawn` looks).
    fn spawn_codex(dir: &std::path::Path) -> (Store, Receiver<StoreEvent>, CodexDir) {
        crate::keyboard_tests::copy_codex_history(dir);
        let (store, events) = spawn(fixture_claude(), dir.join("index.sqlite"));
        (store, events, CodexDir::new(dir.join("codex")))
    }

    /// The sessions of the last `Loaded` among `events`.
    fn last_loaded(events: &[StoreEvent]) -> &[SessionSummary] {
        events.iter().rev().find_map(|e| if let StoreEvent::Loaded { sessions, .. } = e { Some(sessions.as_slice()) } else { None }).expect("a Loaded")
    }

    fn thread<'a>(sessions: &'a [SessionSummary], n: u32) -> &'a SessionSummary {
        sessions.iter().find(|s| s.id == SessionId::codex(rid(n))).unwrap_or_else(|| panic!("thread {n:#x} is listed"))
    }

    fn ok_view(ev: &StoreEvent) -> &ConversationView {
        conversation_of(ev).2.as_ref().unwrap_or_else(|e| panic!("not read: {e}"))
    }

    #[test]
    fn codex_cache_is_shown_on_the_matching_turn_on_both_read_lanes() {
        use crate::conversation::Card;

        let dir = tempfile::tempdir().unwrap();
        crate::keyboard_tests::copy_codex_history(dir.path());
        let native = rid(0x41);
        let path = dir.path().join(format!("codex/sessions/2026/10/01/rollout-2026-10-01T09-00-00-{native}.jsonl"));
        let usage = include_str!("../../core/tests/fixtures/codex_cache.jsonl");
        let (_, calls) = usage.split_once('\n').unwrap();
        let mut body = std::fs::read_to_string(&path).unwrap();
        body.push_str(&calls.replace(&rid(0x61), &native));
        std::fs::write(&path, body).unwrap();
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));
        let settled = until_settled(&events);
        let main = thread(last_loaded(&settled), 0x41);
        for lane in ReadLane::ALL {
            let seq = store.read_codex(lane, main.id.clone(), main.history_view().unwrap(), ALPHA.into(), None, None);
            let seen = until_conversation(&events, seq);
            let got = ok_view(seen.last().unwrap());
            let by_turn = |label: &str| got.cards.iter().find_map(|card| match card {
                Card::Turn(turn) if turn.label.as_ref() == label => Some(turn),
                _ => None,
            }).unwrap();
            let first = by_turn("TURN 1");
            assert!(first.cache_notes.is_empty());
            assert!(first.cache_read_stats.as_ref().unwrap().contains("70k read / 100k input"));
            assert!(first.cache_read_notes.is_empty());
            let second = by_turn("TURN 2");
            assert!(second.cache_notes.is_empty());
            assert_eq!(second.cache_read_notes[0].as_ref(), "Cache read drop · call 1 · 10000 fewer tokens · cause unknown");
            let notes: Vec<_> = got.cards.iter().filter_map(|card| match card {
                Card::Turn(turn) => Some(turn.cache_read_notes.iter().map(|note| note.as_ref())),
                _ => None,
            }).flatten().collect();
            assert!(notes.iter().any(|note| note.contains("context compacted")));
            assert!(notes.iter().any(|note| note.contains("model changed")));
            // above the cards, as agy's: what was compared (agy-p3-app; before, only without drops)
            let drops = "1 cache read drop of 10k tokens or more across 5 comparable call pairs. Cache causes and lifetimes are unknown.";
            assert!(got.notes.iter().any(|note| note.as_ref() == drops), "{lane:?}: {:?}", got.notes);
        }
    }

    /// A Codex thread is read through its history view from Codex's thread history database, on
    /// either lane: the cards are core's reading of it, marked for the search; the view knows
    /// where each item is shown (what a search hit's address goes to) and says what the reading
    /// adds above the cards (a fork's part of its parent, missing history). A thread the history
    /// database does not have says core's reason.
    #[test]
    fn a_codex_thread_is_read_from_codex_s_history_database_on_either_lane() {
        use agent_session_core::model::{HitPlace, ItemAddress, Part, Unreadable};
        let dir = tempfile::tempdir().unwrap();
        let (store, events, codex) = spawn_codex(dir.path());
        let settled = until_settled(&events);
        let sessions = last_loaded(&settled);
        let main = thread(sessions, 0x41);
        let view = main.history_view().expect("its turns are in the history database");
        let matcher = Matcher::words("解析器").unwrap();

        let seq = store.read_codex(ReadLane::Table, main.id.clone(), view.clone(), ALPHA.into(), Some(matcher.clone()), None);
        let seen = until_conversation(&events, seq);
        assert_eq!(conversation_of(seen.last().unwrap()).1, main.id.row_key());
        let got = ok_view(seen.last().unwrap());
        let expected = agent_session_core::codex::conversation::read_conversation(&codex, &view, Some(&matcher)).unwrap();
        assert_eq!((got.cards.len(), &got.hits), (expected.items.len(), &expected.hit_places()), "core's cards and hit places");
        assert_eq!(got.pattern.as_deref(), Some(matcher.pattern()));
        assert_eq!(got.summary.as_ref(), "8 turns · 3 auto · 18 tool calls");
        let at = |turn: &str, item: &str| ItemAddress { turn_id: turn.into(), item_id: item.into(), part: 0 };
        assert_eq!(got.place_of(&at("t1", "a1")), Some(Some(HitPlace { item: 0, part: Part::Reply })), "the reply's item is the first card's reply");
        assert_eq!(got.place_of(&at("t1", "r1-empty")), Some(None), "read, shown nowhere");
        assert_eq!(got.place_of(&at("t9", "added-since")), None, "not in this reading");
        assert!(got.notes.iter().any(|n| n.contains("still running")), "its last turn is in progress: {:?}", got.notes);

        // the drawer's lane: a fork, its first cards its parent's
        let fork = thread(sessions, 0x42);
        let seq = store.read_codex(ReadLane::Usage, fork.id.clone(), fork.history_view().unwrap(), ALPHA.into(), None, None);
        let seen = until_conversation(&events, seq);
        let got = ok_view(seen.last().unwrap());
        assert_eq!(got.cards.len(), 4);
        let no_cache = "Cache diagnostics unavailable: no indexed calls for this thread.";
        assert_eq!(got.notes.iter().map(|n| n.to_string()).collect::<Vec<_>>(), [
            format!("Forked from {}: the first 3 cards are its conversation up to the fork.", &rid(0x41)[..8]),
            no_cache.to_string(),
        ]);

        // a parent the history database does not have
        let orphan = thread(sessions, 0x44);
        let seq = store.read_codex(ReadLane::Table, orphan.id.clone(), orphan.history_view().unwrap(), ALPHA.into(), None, None);
        let seen = until_conversation(&events, seq);
        let notes = &ok_view(seen.last().unwrap()).notes;
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].contains("missing") && notes[0].contains(&rid(0x98)[..8]), "{notes:?}");
        assert_eq!(notes[1].as_ref(), no_cache);

        let gone = HistoryView { thread: rid(0x77), ..Default::default() };
        let seq = store.read_codex(ReadLane::Table, SessionId::codex(rid(0x77)), gone, ALPHA.into(), None, None);
        let seen = until_conversation(&events, seq);
        assert_eq!(conversation_of(seen.last().unwrap()).2.as_ref().err().cloned(), Some(Unreadable::Gone.reason()));
    }

    /// Queued Codex reads supersede the older ones of their own lane only, as Claude's do.
    #[test]
    fn codex_reads_of_the_two_panels_supersede_only_their_own_lane() {
        let dir = tempfile::tempdir().unwrap();
        crate::keyboard_tests::copy_codex_history(dir.path());
        let codex = CodexDir::new(dir.path().join("codex"));
        let (requests, queue) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        for (lane, seq, n) in [(ReadLane::Table, 1, 0x41), (ReadLane::Usage, 2, 0x49), (ReadLane::Table, 3, 0x44)] {
            let view = HistoryView { thread: rid(n), ..Default::default() };
            requests.send(ReadRequest::Codex { lane, seq, session_id: SessionId::codex(rid(n)), view, project_path: ALPHA.into(), matcher: None, scope: None }).unwrap();
        }
        drop(requests);
        serve_reads(queue, newest(3, 2), event_tx, roots(codex), None);
        let served: Vec<(u64, String)> = std::iter::from_fn(|| events.try_recv().ok()).map(|e| { let (seq, id, view) = conversation_of(&e); assert!(view.is_ok()); (seq, id.to_string()) }).collect();
        assert_eq!(served, [(2, format!("codex:{}", rid(0x49))), (3, format!("codex:{}", rid(0x44)))]);
    }

    /// A thread Codex deleted: its prompts in Codex's `history.jsonl`, one History card each,
    /// marked like a transcript, under a note of what is left.
    #[test]
    fn the_prompts_of_a_codex_thread_are_read_from_codex_s_history_file() {
        let dir = tempfile::tempdir().unwrap();
        let (store, events, _) = spawn_codex(dir.path());
        let matcher = Matcher::words("jsonl").unwrap();
        let seq = store.read_codex_prompts(ReadLane::Usage, SessionId::codex(rid(0x48)), Some(matcher));
        let seen = until_conversation(&events, seq);
        let view = ok_view(seen.last().unwrap());
        assert!(view.history);
        assert_eq!(view.summary.as_ref(), "2 prompts from history.jsonl");
        let prompts: Vec<&str> = view.cards.iter().map(|c| match c { Card::Turn(t) => t.prompt.text.as_ref(), Card::Compact(_) => "" }).collect();
        assert_eq!(prompts, ["only in the state database", "a prompt history.jsonl has"]);
        assert_eq!(view.hits.len(), 1);
        assert_eq!(view.notes.iter().map(|n| n.as_ref()).collect::<Vec<_>>(), [crate::conversation::CODEX_HISTORY_NOTE]);

        // a thread with no prompts there: no cards, not a failure
        let seq = store.read_codex_prompts(ReadLane::Usage, SessionId::codex(rid(0x77)), None);
        let seen = until_conversation(&events, seq);
        assert!(ok_view(seen.last().unwrap()).cards.is_empty());
    }

    /// A Codex thread's TXT export is what core writes for its history view; one the history
    /// database does not have says why and writes nothing.
    #[test]
    fn a_codex_export_is_core_s_text_of_the_thread() {
        use agent_session_core::model::Unreadable;
        let dir = tempfile::tempdir().unwrap();
        let (store, events, codex) = spawn_codex(dir.path());
        let settled = until_settled(&events);
        let fork = thread(last_loaded(&settled), 0x42);
        let view = fork.history_view().unwrap();
        let dest = dir.path().join("fork.txt");
        store.export(fork.id.clone(), ExportSource::Codex(view.clone()), dest.clone());
        assert_eq!(until_exported(&events), (dest.clone(), Ok(0)));
        let expected = agent_session_core::codex::conversation::read_transcript(&codex, &view).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), expected.text);
        assert!(expected.text.contains("fork: try another approach") && expected.text.contains("run the tests"), "its parent's part too");

        let gone = dir.path().join("gone.txt");
        store.export(SessionId::codex(rid(0x77)), ExportSource::Codex(HistoryView { thread: rid(0x77), ..Default::default() }), gone.clone());
        assert_eq!(until_exported(&events), (gone.clone(), Err(Unreadable::Gone.reason())));
        assert!(!gone.exists());
    }

    // ---- agy conversations (agy-p2-app) ----------------------------------------------------

    /// gen_fixtures.py, agy_conv_main: `aid(n)`. 0x31 the rich log, 0x33 a log ending in half a
    /// line, 0x34 an empty log, 0x35 a plain one, 0x36 only in agy's `history.jsonl`, 0x37 no log
    /// but a follow-up prompt in `history.jsonl`, 0x38 Chinese.
    fn aid(n: u32) -> String {
        format!("a100{n:04x}-a999-4000-8000-{n:012x}")
    }

    /// The store on the fixture's Claude data and a copy of core's `agy_conv` as its agy root
    /// (`<dir>/agy`, where `spawn` looks).
    fn spawn_agy(dir: &std::path::Path) -> (Store, Receiver<StoreEvent>, AgyDir) {
        crate::keyboard_tests::copy_fixture(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/agy_conv")), &dir.join("agy"));
        let (store, events) = spawn(fixture_claude(), dir.join("index.sqlite"));
        (store, events, AgyDir::new(dir.join("agy")))
    }

    /// An agy conversation's cards show the index's diagnosis of its calls on either lane (core's
    /// `agy_cache` fixture: 0x71 has three drops, one after a model change; 0x72 is a subagent's):
    /// the drops on the card of their call, nothing of Claude's rebuilds; a subagent's reads, not
    /// compared.
    #[test]
    fn agy_cache_is_shown_on_the_card_of_each_call_on_both_read_lanes() {
        use crate::conversation::Card;

        let dir = tempfile::tempdir().unwrap();
        crate::keyboard_tests::copy_fixture(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/agy_cache")), &dir.path().join("agy"));
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));
        let rows = last_loaded(&until_settled(&events)).to_vec();
        let (main, child) = (agy_row(&rows, 0x71), agy_row(&rows, 0x72));
        for lane in ReadLane::ALL {
            let seq = store.read_row(lane, &main, None, None);
            let seen = until_conversation(&events, seq);
            let got = ok_view(seen.last().unwrap());
            let turns: Vec<_> = got.cards.iter().filter_map(|card| match card { Card::Turn(t) => Some(t), _ => None }).collect();
            assert!(turns.iter().all(|t| t.cache_notes.is_empty()), "{lane:?}");
            assert_eq!(turns[1].cache_read_notes[0].as_ref(), "Cache read drop · call 2 · 10000 fewer tokens · cause unknown", "{lane:?}");
            assert_eq!(turns[2].cache_read_notes.iter().map(|n| n.as_ref()).collect::<Vec<_>>(), ["Cache read drop · call 1 · 29000 fewer tokens · after a model change", "Before call 1 · model changed from gemini-4-neon-low to gemini-3.8-flash-low"]);
            assert_eq!(turns.last().unwrap().label.as_ref(), "AUTO");
            assert!(turns.last().unwrap().cache_read_stats.is_some(), "the response after a system message is on its card");
            assert!(got.notes[0].starts_with("3 cache read drops of 10k tokens or more across 10 comparable call pairs."), "{:?}", got.notes);

            let seq = store.read_row(lane, &child, None, None);
            let got = ok_view(until_conversation(&events, seq).last().unwrap()).notes.clone();
            assert_eq!(got, ["Cache read drops are compared in main conversations only: this is a subagent's."]);
        }
    }

    fn agy_usage_root(dir: &std::path::Path) {
        crate::keyboard_tests::copy_fixture(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/fixtures/agy_usage")), &dir.join("agy"));
    }

    fn agy_updates(seen: &[StoreEvent]) -> Vec<&AgyUsageUpdate> {
        seen.iter().filter_map(|e| match e { StoreEvent::Usage { agy: Some(agy), .. } => Some(agy), _ => None }).collect()
    }

    /// (calls, uncached, cache read, output) of an owner in an update.
    fn owner_usage(update: &AgyUsageUpdate, n: u32) -> Option<(u64, u64, u64, u64)> {
        let key = SessionId::agy(aid(n));
        update.sessions.iter().find(|s| s.session.id == key.row_key()).map(|s| {
            s.hours.iter().fold((0, 0, 0, 0), |(c, i, r, o), h| (c + h.responses, i + h.tokens.input, r + h.tokens.cache_read, o + h.tokens.output))
        })
    }

    /// agy's ledger usage reaches the UI as Claude's does (agy-p3-app; core's `agy_usage`
    /// fixture, 0x52 the parent of 0x53, whose child is 0x54): the first scan's `Usage` names the
    /// owners of the agy rows it wrote, the parent with its subagents' calls, a subagent with none
    /// of its own; the next start sends the whole ledger once, right after `Loaded`.
    #[test]
    fn agy_usage_is_sent_after_a_scan_and_whole_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        agy_usage_root(dir.path());
        let db = dir.path().join("index.sqlite");
        let (store, events) = spawn(fixture_claude(), db.clone());
        let first = until_settled(&events);
        let [scanned] = agy_updates(&first)[..] else { panic!("one agy update in {first:?}") };
        assert!(!scanned.full);
        assert_eq!(owner_usage(scanned, 0x52), Some((5, 1950, 120_600, 270)), "own calls and the subagents'");
        assert_eq!(owner_usage(scanned, 0x53), Some((0, 0, 0, 0)), "counted under its parent");
        assert_eq!(owner_usage(scanned, 0x51).map(|u| u.0), Some(6));
        drop(store);

        let (_store, events) = spawn(fixture_claude(), db.clone());
        let next = until_settled(&events);
        assert!(matches!(&next[..2], [StoreEvent::Loaded { .. }, StoreEvent::Usage { full: true, agy: Some(AgyUsageUpdate { full: true, .. }), .. }]), "{next:?}");
        let [whole, ..] = agy_updates(&next)[..] else { unreachable!() };
        assert_eq!(owner_usage(whole, 0x52), Some((5, 1950, 120_600, 270)));
        assert!(agy_updates(&next)[1..].iter().all(|u| !u.full), "a scan that wrote nothing of agy's sends no agy usage");
    }

    /// Without agy: no agy usage, and no agy ledger made beside the index.
    #[test]
    fn a_run_without_agy_makes_no_agy_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("index.sqlite");
        for _ in 0..2 {
            let (_store, events) = spawn(fixture_claude(), db.clone());
            let seen = until_settled(&events);
            assert!(agy_updates(&seen).is_empty(), "{seen:?}");
        }
        assert!(!agent_session_core::claude::paths::agy_ledger_path(&db).exists());
    }

    /// The Cost tab's calls of an agy row: its own and its subagents', by time.
    #[test]
    fn the_cost_tab_reads_the_calls_an_agy_row_counts() {
        let dir = tempfile::tempdir().unwrap();
        agy_usage_root(dir.path());
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));
        until_settled(&events);
        for (n, calls) in [(0x52, 5), (0x53, 2)] {
            store.request(StoreRequest::AgyCost { lane: ReadLane::Usage, seq: 7, id: SessionId::agy(aid(n)) });
            let got = loop {
                match events.recv_blocking().unwrap() {
                    StoreEvent::AgyCost { lane: ReadLane::Usage, seq: 7, id, calls } if id == SessionId::agy(aid(n)) => break calls.unwrap(),
                    StoreEvent::Failed(e) => panic!("{e}"),
                    _ => {}
                }
            };
            assert_eq!(got.len(), calls, "{n:#x}");
            assert!(got.windows(2).all(|w| w[0].ts <= w[1].ts));
        }
    }

    fn agy_row(sessions: &[SessionSummary], n: u32) -> SessionRow {
        let s = sessions.iter().find(|s| s.id == SessionId::agy(aid(n))).unwrap_or_else(|| panic!("conversation {n:#x} is listed"));
        crate::model::tests::builtin_row(s)
    }

    fn regex_everywhere() -> crate::search::SearchOptions {
        use crate::search::{SearchMode, SearchOptions};
        SearchOptions { mode: SearchMode::Regex, scope: crate::model::ScopeSet { user: true, assistant: true, tools: true }, ..Default::default() }
    }

    /// An agy conversation is read from its log on either lane: the cards of core's reader, its
    /// hits marked within the search's scope (as many places as the search counts: the system
    /// message, the two commands and the edit of `Cargo.toml` that say `cargo`); unmarked
    /// without a search (the Usage drawer).
    #[test]
    fn an_agy_conversation_is_read_from_its_log_on_either_lane() {
        let dir = tempfile::tempdir().unwrap();
        let (store, events, _) = spawn_agy(dir.path());
        let rows = last_loaded(&until_settled(&events)).to_vec();
        let rich = agy_row(&rows, 0x31);
        assert_eq!(rich.reader, Reader::AgyTranscript);
        let log = rich.agy.as_ref().unwrap().locator().agy_log().unwrap().to_path_buf();
        let core = agent_session_core::agy::conversation::read_conversation(&log, None).unwrap();
        let opts = regex_everywhere();
        let counted = agent_session_core::search::agy::search_log(&log, "cargo", &opts.regex_options()).unwrap().count;
        assert_eq!(counted, 4);
        for lane in ReadLane::ALL {
            let seq = store.read_row(lane, &rich, opts.matcher("cargo"), Some(opts.codex_scope("cargo")));
            let seen = until_conversation(&events, seq);
            let (_, id, _) = conversation_of(seen.last().unwrap());
            assert_eq!(id, rich.id.as_ref());
            let view = ok_view(seen.last().unwrap());
            assert_eq!(view.cards.len(), core.items.len(), "{lane:?}");
            assert_eq!(view.hits.len(), counted, "{lane:?}");
            assert_eq!(view.pattern.as_deref(), opts.matcher("cargo").as_ref().map(|m| m.pattern()));
            assert_eq!(view.summary.as_ref(), "4 turns · 2 auto · 10 tool calls");
            // its one call has nothing to be compared with (agy-p3-cache)
            assert_eq!(view.notes, ["Cache diagnostics unavailable: no comparable call pairs."], "{lane:?}");
            assert!(view.empty_note.is_none() && !view.history);
        }
        let seq = store.read_row(ReadLane::Usage, &rich, None, None);
        let seen = until_conversation(&events, seq);
        let view = ok_view(seen.last().unwrap());
        assert_eq!((view.cards.len(), view.hits.len()), (core.items.len(), 0));
    }

    /// A search's text mode marks the texts its index rows hold: prompts and replies with every
    /// word, not thinking or calls.
    #[test]
    fn an_agy_conversation_read_for_a_text_search_marks_what_the_index_found() {
        let dir = tempfile::tempdir().unwrap();
        let (store, events, _) = spawn_agy(dir.path());
        let rows = last_loaded(&until_settled(&events)).to_vec();
        let cjk = agy_row(&rows, 0x38);
        let opts = crate::search::SearchOptions::default();
        // the prompt, the progress text and the reply; not the thinking, not the command
        let seq = store.read_row(ReadLane::Table, &cjk, opts.matcher("解析器"), Some(opts.codex_scope("解析器")));
        let seen = until_conversation(&events, seq);
        let view = ok_view(seen.last().unwrap());
        assert_eq!(view.hits.len(), 3);
        assert!((0..3).all(|i| view.tool_part(i).is_none()), "no tool text");
    }

    /// What an agy row without a readable log shows: the prompts `history.jsonl` keeps of it
    /// (with why there is no more, in Antigravity's words); a note for an empty log; the reason
    /// for a row with neither; for a log gone since the scan, Antigravity's reason too.
    #[test]
    fn agy_rows_without_a_readable_log_say_why_in_antigravity_s_words() {
        use agent_session_core::model::Unreadable;
        let dir = tempfile::tempdir().unwrap();
        let (store, events, _) = spawn_agy(dir.path());
        let rows = last_loaded(&until_settled(&events)).to_vec();
        let read = |row: &SessionRow, lane| {
            let seq = store.read_row(lane, row, None, None);
            let seen = until_conversation(&events, seq);
            conversation_of(seen.last().unwrap()).2.clone()
        };

        // only in history.jsonl: its two prompts, one card each; why there is no more
        let hist = agy_row(&rows, 0x36);
        assert_eq!(hist.reader, Reader::AgyHistory);
        for lane in ReadLane::ALL {
            let view = read(&hist, lane).unwrap();
            assert!(view.history && view.cards.len() == 2, "{lane:?}");
            assert_eq!(view.summary.as_ref(), "2 prompts from history.jsonl");
            assert_eq!(view.notes, [gpui_kit::SharedString::from(crate::conversation::agy_history_note(&Unreadable::Deleted.reason_for(Provider::Agy)))]);
        }
        // no log, a follow-up prompt in history.jsonl
        let nolog = agy_row(&rows, 0x37);
        let view = read(&nolog, ReadLane::Table).unwrap();
        assert_eq!(view.cards.len(), 1);
        assert_eq!(view.notes, [gpui_kit::SharedString::from(crate::conversation::agy_history_note(&Unreadable::NoTranscript.reason_for(Provider::Agy)))]);
        assert!(view.notes[0].contains("Antigravity") && !view.notes[0].contains("Codex") && !view.notes[0].contains("Claude"));

        // an empty log: no cards, a note in Antigravity's words
        let empty = agy_row(&rows, 0x34);
        assert_eq!(empty.reader, Reader::AgyTranscript);
        let view = read(&empty, ReadLane::Usage).unwrap();
        assert!(view.cards.is_empty());
        assert_eq!(view.empty_note.as_deref(), Some(crate::conversation::AGY_EMPTY_LOG));

        // neither a log nor a prompt: refused with the row's reason
        let mut bare = nolog.agy.as_deref().unwrap().clone();
        bare.agy.as_mut().unwrap().input_history = false;
        let bare = crate::model::tests::builtin_row(&bare);
        assert_eq!(bare.reader, Reader::Unsupported);
        assert_eq!(read(&bare, ReadLane::Table).err(), Some(Unreadable::NoTranscript.reason_for(Provider::Agy)));

        // the log gone since the scan
        let plain = agy_row(&rows, 0x35);
        std::fs::remove_file(plain.agy.as_ref().unwrap().locator().agy_log().unwrap()).unwrap();
        assert_eq!(read(&plain, ReadLane::Table).err(), Some(Unreadable::Gone.reason_for(Provider::Agy)));
    }

    /// An agy conversation's TXT export is what core writes for its log (`asm transcript` will
    /// read the same, P4); a log gone writes nothing and says why in Antigravity's words; an
    /// export never reads one source's file for another's session.
    #[test]
    fn an_agy_export_is_core_s_text_of_its_log() {
        use agent_session_core::model::Unreadable;
        let dir = tempfile::tempdir().unwrap();
        let (store, events, _) = spawn_agy(dir.path());
        let rows = last_loaded(&until_settled(&events)).to_vec();
        for n in [0x31, 0x33, 0x34, 0x38] {
            let row = agy_row(&rows, n);
            let src = crate::actions::export_source(&row).expect("an agy row with a log exports it");
            let ExportSource::Agy(log) = &src else { panic!("{src:?}") };
            let dest = dir.path().join(format!("{n:x}.txt"));
            store.export(row.session_id.clone(), src.clone(), dest.clone());
            let expected = agent_session_core::agy::conversation::read_transcript(log, &aid(n)).unwrap();
            assert_eq!(until_exported(&events), (dest.clone(), Ok(expected.skipped_lines)));
            assert_eq!(std::fs::read_to_string(&dest).unwrap(), expected.text, "{n:#x}");
        }
        let rich = agy_row(&rows, 0x31);
        let text = std::fs::read_to_string(dir.path().join("31.txt")).unwrap();
        assert!(text.starts_with(&format!("<transcript session_id=\"{}\">", aid(0x31))) && text.contains("Fix the parser"), "{text}");

        // one source's file for another source's session: refused, nothing written
        let ExportSource::Agy(log) = crate::actions::export_source(&rich).unwrap() else { unreachable!() };
        let wrong = dir.path().join("wrong.txt");
        store.export(SessionId::claude(aid(0x31)), ExportSource::Agy(log.clone()), wrong.clone());
        assert_eq!(until_exported(&events), (wrong.clone(), Err(UNSUPPORTED.to_string())));
        store.export(rich.session_id.clone(), ExportSource::Transcript(transcript(S1)), wrong.clone());
        assert_eq!(until_exported(&events), (wrong.clone(), Err(UNSUPPORTED.to_string())));
        assert!(!wrong.exists());

        std::fs::remove_file(&log).unwrap();
        let gone = dir.path().join("gone.txt");
        store.export(rich.session_id.clone(), ExportSource::Agy(log), gone.clone());
        assert_eq!(until_exported(&events), (gone.clone(), Err(Unreadable::Gone.reason_for(Provider::Agy))));
        assert!(!gone.exists());
    }

    /// The readers of one source never read another's session: an agy read of a Claude id, and
    /// the Claude reader on an agy id, are refused.
    #[test]
    fn an_agy_read_of_another_source_s_session_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (store, events, _) = spawn_agy(dir.path());
        let rows = last_loaded(&until_settled(&events)).to_vec();
        let log = agy_row(&rows, 0x31).agy.as_ref().unwrap().locator().agy_log().unwrap().to_path_buf();
        let seq = store.read_agy(ReadLane::Table, SessionId::claude(aid(0x31)), log.clone(), ALPHA.into(), None, None);
        assert_eq!(conversation_of(until_conversation(&events, seq).last().unwrap()).2.as_ref().err().map(String::as_str), Some(UNSUPPORTED));
        let seq = store.read_agy_prompts(ReadLane::Table, SessionId::codex(aid(0x36)), None, String::new());
        assert_eq!(conversation_of(until_conversation(&events, seq).last().unwrap()).2.as_ref().err().map(String::as_str), Some(UNSUPPORTED));
        let seq = store.read_conversation(ReadLane::Table, SessionId::agy(aid(0x31)), log, ALPHA.into(), None);
        assert_eq!(conversation_of(until_conversation(&events, seq).last().unwrap()).2.as_ref().err().map(String::as_str), Some(UNSUPPORTED));
    }

    /// The status bar's message count is of both sources now that Codex's conversations are read
    /// and searched; with Claude's data only it is what it was.
    #[test]
    fn the_message_count_is_of_both_sources() {
        let dir = tempfile::tempdir().unwrap();
        let (_store, events, _) = spawn_codex(dir.path());
        let settled = until_settled(&events);
        let Some(StoreEvent::ScanDone { stats, .. }) = settled.iter().find(|e| matches!(e, StoreEvent::ScanDone { .. })) else { panic!("no ScanDone") };
        let db = Db::open_read_only(&dir.path().join("index.sqlite")).unwrap();
        let claude = db.stats_for(Some(Provider::Claude)).unwrap().messages;
        assert!(stats.messages > claude, "{} > {claude}", stats.messages);
        assert_eq!(stats.messages, db.stats_for(None).unwrap().messages);
    }

    #[test]
    fn an_export_is_not_superseded_by_a_conversation_request() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("s1.txt");
        let (requests, queue) = mpsc::channel();
        let (event_tx, events) = async_channel::unbounded();
        let conversation = |seq, id| ReadRequest::Conversation { lane: ReadLane::Table, seq, session_id: SessionId::claude(id), path: transcript(id), project_path: ALPHA.into(), matcher: None };
        requests.send(conversation(1, S1)).unwrap();
        requests.send(ReadRequest::Export { session_id: SessionId::claude(S1), src: ExportSource::Transcript(transcript(S1)), dest: dest.clone() }).unwrap();
        requests.send(conversation(2, S2)).unwrap();
        requests.send(conversation(3, S1)).unwrap();
        drop(requests);
        serve_reads(queue, newest(3, 0), event_tx, roots(no_codex()), None);

        let served: Vec<StoreEvent> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        assert!(matches!(&served[..], [StoreEvent::Exported { result: Ok(_), .. }, StoreEvent::Conversation { seq: 3, .. }]), "{served:?}");
        assert!(dest.is_file());
    }

    #[test]
    fn a_missing_transcript_is_reported_instead_of_crashing() {
        let dir = tempfile::tempdir().unwrap();
        let (store, events) = spawn(fixture_claude(), dir.path().join("index.sqlite"));
        let gone = dir.path().join("gone.jsonl");
        let seq = store.read_conversation(ReadLane::Table, SessionId::claude(S1), gone, ALPHA.into(), None);
        let seen = until_conversation(&events, seq);
        let Err(message) = conversation_of(seen.last().unwrap()).2 else { panic!("a missing file cannot be read") };
        assert!(message.contains("gone.jsonl"), "{message}");

        let seq = store.read_conversation(ReadLane::Table, SessionId::claude(S1), transcript(S1), ALPHA.into(), None);
        let seen = until_conversation(&events, seq);
        assert!(conversation_of(seen.last().unwrap()).2.is_ok(), "the reader thread is still there");
    }

    /// A copy of the fixture tree that a test may append to or delete from.
    fn fixture_copy(dir: &std::path::Path) -> ClaudeDir {
        let claude = dir.join("claude");
        crate::keyboard_tests::copy_fixture(fixture_claude().root(), &claude);
        ClaudeDir::new(claude)
    }

    #[test]
    fn apply_prices_streams_changed_rows_then_full_usage_without_clearing() {
        // This case changes the process-wide price book. Keep every other store on built-ins.
        if std::env::var_os("ASM_TEST_STORE_PRICES").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .env("ASM_TEST_STORE_PRICES", "1")
                .args(["--exact", "store::tests::apply_prices_streams_changed_rows_then_full_usage_without_clearing"])
                .status().unwrap();
            assert!(status.success());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let claude = fixture_copy(dir.path());
        let target = claude.root().join("projects/-Users-me-Code-alpha").join(format!("{S1}.jsonl"));
        std::fs::write(target, include_str!("../../core/tests/fixtures/cache_store.jsonl")
            .replace("claude-sonnet-5", "claude-new")).unwrap();
        let path = dir.path().join("index.sqlite");
        crate::keyboard_tests::copy_codex_usage(dir.path());
        agy_usage_root(dir.path());
        let (store, events) = spawn(claude.clone(), path.clone());
        let start = until_settled(&events);
        assert!(start.iter().any(|e| matches!(e, StoreEvent::Unpriced { .. })));
        assert!(matches!(events.recv_blocking().unwrap(), StoreEvent::Unpriced { models } if models.contains("claude-new")));
        let file: agent_session_core::prices::PriceFile = serde_json::from_str(r#"{
            "version":1,"providers":{"anthropic":{"pi":{"fetched_at_ms":1,"models":{
              "claude-new":{"input":4,"output":20,"cache_read":0.2},
              "claude-unused":{"input":4,"output":20,"cache_read":0.2}
            }}}}}"#).unwrap();
        let apply = || {
            assert!(store.request(StoreRequest::ApplyPrices(file.overlay())));
            let mut seen = Vec::new();
            loop {
                match events.recv_blocking().unwrap() {
                    StoreEvent::PricesApplied(result) => return (seen, result.unwrap()),
                    StoreEvent::Failed(e) => panic!("{e}"),
                    e => seen.push(e),
                }
            }
        };
        let (seen, outcome) = apply();
        // Main calls cost $0.7506. The fixture's Sonnet subagent keeps its $0.0076.
        assert!(matches!(seen.as_slice(), [StoreEvent::Session(s), StoreEvent::Usage { full: true,
            codex: Some(CodexUsageUpdate { full: true, .. }), agy: Some(AgyUsageUpdate { full: true, .. }), .. }]
            if s.id.native() == S1 && (s.cost_usd.unwrap() - (0.7506 + 0.0076)).abs() < 1e-9), "{seen:?}");
        assert!(matches!(outcome, agent_session_core::prices::Outcome::Changed { added, .. } if added == ["claude-new"]));
        assert!(apply().0.is_empty());
        drop(store);
        while events.recv_blocking().is_ok() {}

        // An offline launch must apply a price change made by asm before the very first Loaded.
        let mut updated = file;
        updated.providers.get_mut("anthropic").unwrap().pi.as_mut().unwrap()
            .models.get_mut("claude-new").unwrap().output = 30.;
        prices::save(&path, &updated).unwrap();
        let (_store, events) = spawn(claude, path);
        let start = until_settled(&events);
        let StoreEvent::Loaded { sessions, .. } = &start[0] else { panic!("missing initial table") };
        let s = sessions.iter().find(|s| s.id.native() == S1).unwrap();
        assert!((s.cost_usd.unwrap() - 0.7585).abs() < 1e-9);
    }

    fn usage_events(events: &[StoreEvent]) -> Vec<(bool, Vec<&str>)> {
        events
            .iter()
            .filter_map(|e| match e {
                StoreEvent::Usage { sessions, full, .. } => Some((*full, sessions.iter().map(|s| s.session.id.as_str()).collect())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn usage_follows_the_first_load_and_later_scans_send_only_changed_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let claude = fixture_copy(dir.path());
        let (store, events) = spawn(claude.clone(), dir.path().join("index.sqlite"));
        let seen = until_settled(&events);
        assert!(matches!(&seen[..2], [StoreEvent::Loaded { .. }, StoreEvent::Usage { full: true, .. }]), "the ledger right after the index: {seen:?}");
        let scanned = usage_events(&seen);
        assert_eq!(scanned.len(), 2, "the full load, then what the scan wrote: {scanned:?}");
        assert!(!scanned[1].0 && scanned[1].1.contains(&S1), "the cold scan wrote S1's calls: {scanned:?}");
        let responses = |events: &[StoreEvent]| -> u64 {
            let Some(StoreEvent::Usage { sessions, .. }) = events.iter().rfind(|e| matches!(e, StoreEvent::Usage { .. })) else { panic!("no usage in {events:?}") };
            sessions.iter().filter(|s| s.session.id == S1).flat_map(|s| &s.hours).map(|h| h.responses).sum()
        };
        let before = responses(&seen);
        assert!(before > 0);
        let done = seen.iter().position(|e| matches!(e, StoreEvent::ScanDone { .. })).unwrap();
        let usage = seen.iter().rposition(|e| matches!(e, StoreEvent::Usage { .. })).unwrap();
        assert!(usage < done, "the usage of a scan arrives before its ScanDone");

        crate::keyboard_tests::append_response(claude.root(), S1, "msg_appended", "claude-opus-5", chrono::Utc::now().timestamp_millis());
        store.request(StoreRequest::Scan { quiet: false });
        let seen = until_settled(&events);
        assert_eq!(usage_events(&seen), [(false, vec![S1])], "only the session the scan changed");
        assert_eq!(responses(&seen), before + 1, "S1's calls and the appended one");

        store.request(StoreRequest::Scan { quiet: false });
        assert_eq!(usage_events(&until_settled(&events)), [], "a scan that changed nothing sends no usage");
    }

    #[test]
    fn a_rebuild_does_not_drop_usage_the_ui_already_has() {
        let dir = tempfile::tempdir().unwrap();
        let claude = fixture_copy(dir.path());
        let (store, events) = spawn(claude.clone(), dir.path().join("index.sqlite"));
        let mut usage = agent_session_core::usage::UsageData::default();
        let take = |seen: &[StoreEvent], usage: &mut agent_session_core::usage::UsageData| {
            for ev in seen {
                if let StoreEvent::Usage { sessions, full, .. } = ev {
                    if *full { usage.replace_all(sessions.clone()) } else { usage.apply(sessions.clone()) }
                }
            }
        };
        take(&until_settled(&events), &mut usage);
        let before = usage.sessions.get(S2).cloned().expect("S2 has calls");
        assert!(!before.hours.is_empty());

        // S2 is not in history.jsonl either: after the rebuild the index knows nothing of it
        std::fs::remove_file(claude.root().join("projects/-Users-me-Code-alpha").join(format!("{S2}.jsonl"))).unwrap();
        store.request(StoreRequest::Scan { quiet: false });
        take(&until_settled(&events), &mut usage);
        store.request(StoreRequest::Rebuild);
        let seen = until_settled(&events);
        assert!(!loaded_counts(&seen).is_empty() && !seen.iter().any(|e| matches!(e, StoreEvent::Session(s) if s.id.row_key() == S2)), "gone from the table");
        let sent = usage_events(&seen);
        assert!(!sent.is_empty() && sent.iter().all(|(full, ids)| !full && !ids.contains(&S2)), "a rebuild only sends what it read again: {sent:?}");
        take(&seen, &mut usage);
        assert_eq!(usage.sessions.get(S2), Some(&before), "the UI keeps S2's usage");
    }

    /// A worker on a fixture copy whose index holds the fixture already, without the start-up
    /// thread: the test sends its requests through `serve` and reads every event.
    fn scanned_worker(dir: &std::path::Path) -> (Worker, ClaudeDir, Receiver<StoreEvent>) {
        let (tx, events) = async_channel::unbounded();
        let favorites = FavoritesDir { root: dir.join("favorites"), trash: favorites::Trash::Dir(dir.join("trash")), from_env: false };
        let claude = fixture_copy(dir);
        let mut worker = Worker::open(claude.clone(), CodexDir::new(dir.join("codex")), AgyDir::new(dir.join("agy")), &dir.join("index.sqlite"), favorites, tx).unwrap();
        worker.serve(StoreRequest::Scan { quiet: false });
        let seen: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        assert!(seen.iter().any(|e| matches!(e, StoreEvent::ScanDone { .. })), "{seen:?}");
        (worker, claude, events)
    }

    fn drain(events: &Receiver<StoreEvent>) -> Vec<StoreEvent> {
        std::iter::from_fn(|| events.try_recv().ok()).collect()
    }

    /// An agy conversation is saved as a package under `favorites/agy/` and taken out to the
    /// trash (agy-p2-fav); once agy no longer has the log it was saved from, taking it out waits
    /// for a confirmation of the copy the user saw, and a copy that has changed since is refused.
    #[test]
    fn the_store_keeps_an_agy_favorite_and_confirms_trashing_the_last_copy() {
        let dir = tempfile::tempdir().unwrap();
        let agy_root = dir.path().join("agy");
        crate::keyboard_tests::copy_agy_to(dir.path(), &agy_root);
        let (mut worker, _claude, events) = scanned_worker(dir.path());
        let agy = worker.db.list_sessions(&ListFilter { provider: Some(Provider::Agy), ..Default::default() }).unwrap();
        let s = agy.iter().find(|s| s.file_path.is_some()).expect("an agy conversation with its log").clone();
        let (id, package) = (s.id.clone(), dir.path().join("favorites/agy").join(s.id.native()));
        let changed = |seen: &[StoreEvent], favorite: bool| seen.iter().any(|e| matches!(e, StoreEvent::FavoriteChanged { id: i, favorite: f } if i == id.native() && *f == favorite));
        let trashed = || std::fs::read_dir(dir.path().join("trash")).map(|d| d.count()).unwrap_or(0);

        worker.serve(StoreRequest::Favorite(id.clone()));
        assert!(changed(&drain(&events), true));
        assert!(package.join("manifest.json").is_file() && worker.db.session(&id).unwrap().unwrap().favorite);
        // agy still has the log: out at once
        worker.serve(StoreRequest::Unfavorite(id.clone()));
        assert!(changed(&drain(&events), false));
        assert!(!package.exists() && !worker.db.session(&id).unwrap().unwrap().favorite);
        assert_eq!(trashed(), 1);

        worker.serve(StoreRequest::Favorite(id.clone()));
        drain(&events);
        let generation = worker.db.session(&id).unwrap().unwrap().locator().snapshot().unwrap().generation.clone();
        let log = s.file_path.clone().unwrap();
        std::fs::rename(&log, dir.path().join("log-away")).unwrap();
        worker.serve(StoreRequest::Unfavorite(id.clone()));
        let seen = drain(&events);
        assert!(matches!(&seen[..], [StoreEvent::ConfirmUnfavorite { id: i, generation: g }] if *i == id && *g == generation), "{seen:?}");
        assert!(package.is_dir(), "kept until confirmed");
        worker.serve(StoreRequest::UnfavoriteConfirmed { id: id.clone(), generation: "another copy".into() });
        assert!(matches!(&drain(&events)[..], [StoreEvent::Failed(m)] if m.contains("changed")));
        assert!(package.is_dir());
        worker.serve(StoreRequest::UnfavoriteConfirmed { id: id.clone(), generation });
        assert!(changed(&drain(&events), false));
        assert!(!package.exists());
        assert_eq!(trashed(), 2);
    }

    #[test]
    fn a_quiet_scan_that_finds_the_index_busy_is_skipped_without_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let (mut worker, claude, events) = scanned_worker(dir.path());
        worker.db.set_busy_timeout(Duration::from_millis(100)).unwrap();
        // something to index, and asm scanning the same index
        crate::keyboard_tests::append_response(claude.root(), S1, "msg_busy", "claude-opus-5", chrono::Utc::now().timestamp_millis());
        let writer = Db::open(&dir.path().join("index.sqlite")).unwrap();
        writer.conn().execute_batch("BEGIN IMMEDIATE").unwrap();

        worker.serve(StoreRequest::Scan { quiet: true });
        let seen = drain(&events);
        assert!(matches!(&seen[..], [StoreEvent::ScanSkipped]), "no progress, no failure, nothing at all: {seen:?}");

        worker.serve(StoreRequest::Scan { quiet: false });
        let seen = drain(&events);
        assert!(seen.iter().any(|e| matches!(e, StoreEvent::Progress(_))), "a scan the user asked for shows its progress: {seen:?}");
        assert!(matches!(seen.last(), Some(StoreEvent::Failed(m)) if m.contains("locked")), "and says why it failed: {seen:?}");

        writer.conn().execute_batch("COMMIT").unwrap();
        worker.serve(StoreRequest::Scan { quiet: true });
        let seen = drain(&events);
        assert!(!seen.iter().any(|e| matches!(e, StoreEvent::Progress(_))), "a quiet scan shows no progress: {seen:?}");
        let session = seen.iter().position(|e| matches!(e, StoreEvent::Session(s) if s.id.row_key() == S1));
        let usage = seen.iter().position(|e| matches!(e, StoreEvent::Usage { full: false, .. }));
        let done = seen.iter().position(|e| matches!(e, StoreEvent::ScanDone { quiet: true, .. }));
        assert!(session.is_some() && session < usage && usage < done, "what it wrote, its usage, then ScanDone: {seen:?}");
    }

    #[test]
    fn a_quiet_scan_that_finds_the_ledger_busy_changes_nothing_on_screen() {
        let dir = tempfile::tempdir().unwrap();
        let (mut worker, claude, events) = scanned_worker(dir.path());
        crate::keyboard_tests::append_response(claude.root(), S1, "msg_ledger_busy", "claude-opus-5", chrono::Utc::now().timestamp_millis());
        // another process writing the ledger: the scan parses and writes the index, then cannot
        // write the ledger before its commit and rolls back
        let other = tempfile::tempdir().unwrap();
        let writer = Db::open(&other.path().join("index.sqlite")).unwrap();
        let ledger = agent_session_core::claude::paths::ledger_path(&dir.path().join("index.sqlite"));
        writer.conn().execute_batch(&format!("ATTACH '{}' AS l; BEGIN; INSERT INTO l.meta (key, value) VALUES ('test-lock', '1');", ledger.display())).unwrap();

        worker.serve(StoreRequest::Scan { quiet: true });
        let seen = drain(&events);
        assert!(matches!(&seen[..], [StoreEvent::ScanSkipped]), "rows of a scan that rolled back never reach the table: {seen:?}");

        writer.conn().execute_batch("ROLLBACK").unwrap();
        worker.serve(StoreRequest::Scan { quiet: true });
        let seen = drain(&events);
        assert!(seen.iter().any(|e| matches!(e, StoreEvent::Session(s) if s.id.row_key() == S1)), "the next one writes it: {seen:?}");
        assert!(seen.iter().any(|e| matches!(e, StoreEvent::ScanDone { quiet: true, .. })), "{seen:?}");
    }

    #[test]
    fn an_unusable_index_path_is_reported_instead_of_crashing() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        let (_store, events) = spawn(fixture_claude(), blocker.join("index.sqlite"));
        assert!(matches!(events.recv_blocking().unwrap(), StoreEvent::Failed(_)));
    }

    #[test]
    fn requests_after_the_index_failed_to_open_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        let (store, events) = spawn(fixture_claude(), blocker.join("index.sqlite"));
        assert!(matches!(events.recv_blocking().unwrap(), StoreEvent::Failed(m) if m.starts_with("open index")));
        // the thread is gone by the time its failure arrives: nothing would ever answer a scan
        assert!(!store.request(StoreRequest::Scan { quiet: true }), "the app must hear that the scan never started");
        assert!(!store.request(StoreRequest::Scan { quiet: false }));
    }
}

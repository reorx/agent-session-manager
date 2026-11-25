//! Incremental indexer: stat every transcript, parse only what changed (in parallel), write in
//! one transaction, then fill gaps from `history.jsonl`. See `kb/docs/data-layer-design.md` §4.
//!
//! Subagent transcripts go through the same incremental bookkeeping, but only their API usage is
//! read: it counts towards the cost of the session they belong to.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use rayon::prelude::*;

use super::agy::AgyScanReport;
use super::codex::CodexScanReport;
use super::db::{Db, IndexState};
use crate::agy::AgyDir;
use crate::codex::CodexDir;
use crate::claude::discover::{TranscriptFile, discover_all, subagent_count};
use crate::claude::history::{history_sessions, load_history};
use crate::claude::parse::{SessionDelta, TranscriptParser, map_file};
use crate::claude::paths::ClaudeDir;
use crate::model::{MessageRow, Origin, Provider, SessionId, SessionSummary, UsageRow};

pub struct Indexer {
    claude: ClaudeDir,
    favorites: Option<ClaudeDir>,
    /// Codex's home, when this indexer reads Codex threads too (`index::codex`).
    codex: Option<CodexDir>,
    favorite_packages: Option<PathBuf>,
    /// Antigravity CLI's data directory, when this indexer reads agy conversations too (`index::agy`).
    agy: Option<AgyDir>,
    /// Test-only synchronization hook invoked right after `agy::prepare` and before entering the
    /// write transaction, to test interleaved scans deterministically without sleeping.
    agy_after_prepare: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Scan progress, reported after every file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub phase: &'static str,
}

/// What a scan reports while it runs: progress ticks, plus every session row it writes (read
/// back from the index, so it equals `Db::session`). The UI fills its table from these.
#[derive(Clone, Debug, PartialEq)]
pub enum ScanEvent {
    Progress(Progress),
    Session(SessionSummary),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    /// Session transcripts; the `files_*` counters below are about these only.
    pub files_seen: usize,
    /// New files parsed from the start.
    pub files_parsed: usize,
    pub files_appended: usize,
    pub files_rebuilt: usize,
    pub files_unchanged: usize,
    pub files_missing: usize,
    pub files_superseded: usize,
    /// Parsed but not written: another connection indexed the file after this scan planned it.
    pub files_stale: usize,
    pub bytes_parsed: u64,
    /// Sessions written from history.jsonl (new or refreshed).
    pub history_sessions: usize,
    /// Subagent transcripts seen, and parsed for their usage (new, appended or rewritten).
    pub subagents_seen: usize,
    pub subagents_parsed: usize,
    pub elapsed: Duration,
    pub elapsed_parse: Duration,
    pub elapsed_write: Duration,
    pub elapsed_history: Duration,
    /// The Codex part; `None` for an indexer without Codex.
    pub codex: Option<CodexScanReport>,
    /// The Antigravity CLI part; `None` for an indexer without agy.
    pub agy: Option<AgyScanReport>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    Unchanged,
    /// Parse from the given offset.
    Append(u64),
    /// Parse from 0, replacing whatever was indexed.
    Full,
    /// File shrank or was rewritten: drop the old rows first.
    Rebuild,
}

struct Parsed {
    cache_calls: Vec<crate::model::IndexedCacheCall>,
    cache_breaks: Vec<crate::model::IndexedCacheBreak>,
    file: TranscriptFile,
    plan: Plan,
    delta: SessionDelta,
    messages: Vec<MessageRow>,
    usage: Vec<UsageRow>,
    /// Absolute offset up to which the file has been parsed.
    indexed_offset: u64,
    bytes_parsed: u64,
    subagent_count: u32,
    /// The file's index state this scan planned from (`None`: not indexed yet).
    planned_from: Option<IndexState>,
}

impl Indexer {
    pub fn new(claude: ClaudeDir, favorites: Option<ClaudeDir>) -> Self {
        Indexer { claude, favorites, codex: None, favorite_packages: None, agy: None, agy_after_prepare: None }
    }

    /// The same indexer, reading the Codex threads of `codex` too. The index records the Codex
    /// home it was built from like Claude's; a scan without Codex leaves the Codex rows alone.
    pub fn with_codex(mut self, codex: CodexDir) -> Self {
        self.codex = Some(codex);
        self
    }

    /// Read the favorite packages under `root` (`root/codex`, `root/agy`) alongside the Codex home
    /// and the agy root, including when those are absent.
    pub fn with_favorite_packages(mut self, root: PathBuf) -> Self {
        self.favorite_packages = Some(root);
        self
    }

    /// The same indexer, reading Antigravity CLI conversations of `agy` too. The index records
    /// the agy root like Claude's and Codex's; a scan without agy leaves the agy rows alone.
    pub fn with_agy(mut self, agy: AgyDir) -> Self {
        self.agy = Some(agy);
        self
    }

    #[doc(hidden)]
    pub fn with_agy_after_prepare(mut self, hook: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.agy_after_prepare = Some(hook);
        self
    }

    /// Bring the index up to date with the files on disk.
    pub fn scan(&self, db: &mut Db, progress: &mut dyn FnMut(&Progress)) -> Result<ScanReport> {
        self.scan_streaming(db, &mut |ev| {
            if let ScanEvent::Progress(p) = ev {
                progress(&p);
            }
        })
    }

    /// Like `scan`, but also hands out each session row as soon as it is written.
    pub fn scan_streaming(&self, db: &mut Db, emit: &mut dyn FnMut(ScanEvent)) -> Result<ScanReport> {
        self.scan_inner(db, emit, self.roots()?, false)
    }

    /// Refresh the CLI index after a shared favorites-directory change. Recheck the data roots
    /// under the write lock and publish the rebuild in one transaction.
    pub fn scan_after_favorites_change(&self, db: &mut Db, progress: &mut dyn FnMut(&Progress)) -> Result<ScanReport> {
        let mut emit = |ev| {
            if let ScanEvent::Progress(p) = ev {
                progress(&p);
            }
        };
        match self.scan_inner(db, &mut emit, self.roots()?, false) {
            Err(e) if e.downcast_ref::<RootsChanged>().is_some_and(|roots| roots.favorites_only) => {
                db.transaction(|db| {
                    let roots = self.roots()?;
                    match check_roots(db, &roots.entries) {
                        Ok(()) => {} // A concurrent scan already rebuilt this index.
                        Err(e) if e.downcast_ref::<RootsChanged>().is_some_and(|roots| roots.favorites_only)
                            && !matches!(roots.codex, Some(Err(_)))
                            && !matches!(roots.agy, Some(Err(_))) => db.clear_index()?,
                        Err(e) => return Err(e),
                    }
                    self.scan_inner(db, &mut emit, roots, true)
                })
            }
            result => result,
        }
    }

    fn scan_inner(&self, db: &Db, emit: &mut dyn FnMut(ScanEvent), roots: ScanRoots, in_write_transaction: bool) -> Result<ScanReport> {
        let started = Instant::now();
        let mut report = ScanReport::default();
        let ScanRoots { entries: roots, codex: codex_root, agy: agy_root } = roots;
        check_roots(db, &roots)?;
        let discovered = discover_all(&self.claude, self.favorites.as_ref())?;
        let files = discovered.sessions; let subagents = discovered.subagents;
        let live_ids: HashSet<SessionId> = files.iter().map(TranscriptFile::id).collect();
        let on_disk: HashSet<PathBuf> = files.iter().chain(&subagents).map(|f| f.path.clone()).collect();
        report.files_seen = files.len();
        report.subagents_seen = subagents.len();
        let states = db.index_states(Provider::Claude)?;
        let gone = Gone::find(&states, &on_disk);
        let superseded: HashSet<_> = gone.sessions.iter().filter(|(_, s)| live_ids.contains(&s.session_id)).map(|(_, s)| s.session_id.clone()).collect();
        let planned: Vec<(TranscriptFile, Plan)> = files
            .into_iter()
            .chain(subagents)
            .map(|f| {
                let plan = if superseded.contains(&f.id()) { Plan::Full } else { plan_for(&f, states.get(&f.path)) };
                (f, plan)
            })
            .collect();
        report.files_unchanged = planned.iter().filter(|(f, p)| f.agent.is_empty() && *p == Plan::Unchanged).count();

        let to_parse: Vec<(TranscriptFile, Plan)> = planned.into_iter().filter(|(_, p)| *p != Plan::Unchanged).collect();
        // An appending parser has to know the user rows already indexed (see TranscriptParser).
        // They belong to the plan, read right after the index states: the write transaction
        // drops a file whose state moved since (`stale_files`), and with it the uuids read here.
        // Re-planning inside the transaction instead would mean re-reading both.
        let mut seen_user: HashMap<PathBuf, HashSet<String>> = HashMap::new();
        for (f, _) in to_parse.iter().filter(|(f, p)| f.agent.is_empty() && matches!(p, Plan::Append(_))) {
            seen_user.insert(f.path.clone(), db.user_uuids(&f.id())?);
        }
        emit(ScanEvent::Progress(Progress { done: report.files_unchanged, total: report.files_seen, phase: "scanning" }));
        let t = Instant::now();
        let parsed: Vec<Parsed> = to_parse
            .into_par_iter()
            .map(|(f, plan)| {
                let seen = seen_user.get(&f.path).cloned().unwrap_or_default();
                let planned_from = states.get(&f.path).cloned();
                Ok(Parsed { planned_from, ..parse_file(f, plan, seen)? })
            })
            .collect::<Result<Vec<_>>>()?;
        report.elapsed_parse = t.elapsed();
        let (sessions, subagents): (Vec<&Parsed>, Vec<&Parsed>) = parsed.iter().partition(|p| p.file.agent.is_empty());
        let codex = match (&self.codex, codex_root) {
            (Some(dir), Some(root)) => Some(super::codex::prepare(dir, db, root, self.favorite_packages.as_deref())?),
            _ => None,
        };
        let agy = match (&self.agy, agy_root) {
            (Some(dir), Some(root)) => Some(super::agy::prepare(dir, db, root, self.favorite_packages.as_deref())?),
            _ => None,
        };
        if let Some(hook) = &self.agy_after_prepare {
            hook();
        }

        let mut done = report.files_unchanged;
        let t = Instant::now();
        let write = |db: &Db| {
            // another process may have built the index from other roots while this one waited
            check_roots(db, &roots)?;
            for (key, root) in &roots {
                db.set_meta(key, root)?;
            }
            for (path, state) in &gone.sessions {
                if live_ids.contains(&state.session_id) { db.delete_index_state(path)?; report.files_superseded += 1; }
            }
            // Subagent usage first, so every session row written below already counts it.
            // Sessions whose subagents changed but whose own transcript did not are sent at the end.
            let mut touched: BTreeSet<SessionId> = forget_subagents(db, &gone.subagents, &live_ids)?;
            let stale = stale_files(db, &parsed)?;
            for p in subagents.iter().filter(|p| !stale.contains(&p.file.path)) {
                write_subagent(db, p)?;
                touched.insert(p.file.id());
                report.subagents_parsed += 1;
                report.bytes_parsed += p.bytes_parsed;
            }
            for p in &sessions {
                if stale.contains(&p.file.path) {
                    report.files_stale += 1;
                    done += 1;
                    continue;
                }
                write_parsed(db, p)?;
                emit_session(db, &p.file.id(), emit)?;
                touched.remove(&p.file.id());
                match p.plan {
                    Plan::Full => report.files_parsed += 1,
                    Plan::Append(_) => report.files_appended += 1,
                    Plan::Rebuild => report.files_rebuilt += 1,
                    Plan::Unchanged => {}
                }
                report.bytes_parsed += p.bytes_parsed;
                done += 1;
                emit(ScanEvent::Progress(Progress { done, total: report.files_seen, phase: "indexing" }));
            }
            let missing = mark_missing(db, &gone.sessions.iter().copied().filter(|(_, s)| !live_ids.contains(&s.session_id)).collect::<Vec<_>>())?;
            report.files_missing = missing.len();
            for id in &missing {
                if touched.remove(id) {
                    db.refresh_session_usage(id)?;
                }
                emit_session(db, id, emit)?;
            }
            for id in &touched {
                db.refresh_session_usage(id)?;
                emit_session(db, id, emit)?;
            }
            report.elapsed_write = t.elapsed();
            let t = Instant::now();
            report.history_sessions = self.import_history(db, emit)?;
            report.elapsed_history = t.elapsed();
            report.codex = codex.map(|prepared| super::codex::write(db, prepared, emit)).transpose()?;
            report.agy = agy.map(|prepared| super::agy::write(db, prepared, emit)).transpose()?;
            Ok(())
        };
        if in_write_transaction {
            write(db)?;
        } else {
            db.transaction(write)?;
        }
        emit(ScanEvent::Progress(Progress { done: report.files_seen, total: report.files_seen, phase: "done" }));
        report.elapsed = started.elapsed();
        Ok(report)
    }

    /// Whether a scan has gone through on this index since it was built or emptied: the scan
    /// writes `claude_root` in its transaction, and neither a new schema nor `clear_all` has it.
    /// Until then the index has nothing to answer from.
    pub fn has_scanned(db: &Db) -> Result<bool> {
        Ok(db.meta("claude_root")?.is_some())
    }

    /// Drop the whole index and scan again; the Codex rows stay until a scan that reads Codex
    /// settles them (`Db::clear_all`).
    pub fn rebuild(&self, db: &mut Db, progress: &mut dyn FnMut(&Progress)) -> Result<ScanReport> {
        db.clear_all()?;
        self.scan(db, progress)
    }

    /// The directories a scan reads, with the `meta` key each is recorded under: a provider's
    /// data directory under `<provider>_root`, Claude's favorites under `favorites_root`. Codex's
    /// is apart: `None` when this indexer does not read it, an error (why) when it cannot be
    /// resolved (a directory above it nobody may enter). Only Codex is left out of the scan then,
    /// and its recorded home stays as it was: there is nothing to compare it with.
    fn roots(&self) -> Result<ScanRoots> {
        let canonical = |root: &std::path::Path| -> Result<String> { Ok(crate::config::canonical_root(root)?.to_string_lossy().into_owned()) };
        let favorites = self.favorites.as_ref().map(|f| canonical(f.root())).transpose()?.unwrap_or_default();
        let mut roots = vec![(root_key(Provider::Claude), canonical(self.claude.root())?), ("favorites_root".into(), favorites)];
        let codex = self.codex.as_ref().map(|codex| canonical(codex.root()).map_err(|e| format!("{}: {e:#}", codex.root().display())));
        if let Some(Ok(root)) = &codex {
            roots.push((root_key(Provider::Codex), root.clone()));
        }
        let agy = self.agy.as_ref().map(|agy| canonical(agy.root()).map_err(|e| format!("{}: {e:#}", agy.root().display())));
        if let Some(Ok(root)) = &agy {
            roots.push((root_key(Provider::Agy), root.clone()));
        }
        Ok(ScanRoots { entries: roots, codex, agy })
    }

    /// Sessions that exist only in history.jsonl (transcript gone or never indexed). Rows that
    /// are already indexed unchanged are left alone, so rescans stay quiet. Each goes to the
    /// project of the path it was typed in.
    fn import_history(&self, db: &Db, emit: &mut dyn FnMut(ScanEvent)) -> Result<usize> {
        let by_project = load_history(&self.claude.history_file())?;
        let cache = self.claude.paste_cache_dir();
        let sources = db.session_sources()?;
        let mut written = 0;
        for (key, rows) in &by_project {
            let first_path = rows.first().map(|r| r.project.as_str());
            let group_project = db.upsert_project(Some(key), first_path)?;
            for s in history_sessions(key, rows, &cache) {
                if sources.get(&s.id) == Some(&Origin::Transcript) {
                    continue;
                }
                if sources.contains_key(&s.id) && db.session(&s.id)?.as_ref() == Some(&s) {
                    continue;
                }
                let project_id = match s.project_path.as_deref() {
                    path if path == first_path => group_project,
                    path => db.upsert_project(Some(key), path)?,
                };
                db.upsert_session(&s, project_id)?;
                emit_session(db, &s.id, emit)?;
                written += 1;
            }
        }
        Ok(written)
    }
}

struct ScanRoots {
    entries: Vec<(String, String)>,
    codex: Option<std::result::Result<String, String>>,
    agy: Option<std::result::Result<String, String>>,
}

/// The `meta` key of a provider's data directory: `claude_root`.
pub(super) fn root_key(provider: Provider) -> String {
    format!("{}_root", provider.as_str())
}

fn plan_for(f: &TranscriptFile, state: Option<&IndexState>) -> Plan {
    let Some(state) = state else { return Plan::Full };
    if f.size == state.size && f.mtime_ns == state.mtime_ns {
        return Plan::Unchanged;
    }
    if f.size < state.indexed_offset || (state.inode.is_some() && state.inode != Some(f.inode)) {
        return Plan::Rebuild;
    }
    Plan::Append(state.indexed_offset)
}

/// `seen_user`: uuids of the user rows indexed from this file, used only when appending.
fn parse_file(file: TranscriptFile, plan: Plan, seen_user: HashSet<String>) -> Result<Parsed> {
    let handle = File::open(&file.path)?;
    let len = handle.metadata()?.len().min(file.size);
    let bytes = map_file(&handle, len)?;
    let bytes = &bytes[..len as usize];
    let (plan, from) = match plan {
        Plan::Append(off) if off == 0 || bytes.get(off as usize - 1) == Some(&b'\n') => (Plan::Append(off), off),
        Plan::Append(_) => (Plan::Rebuild, 0),
        other => (other, 0),
    };
    let is_session = file.agent.is_empty();
    let mut parser = match (is_session, plan) {
        (false, _) => TranscriptParser::usage_only(),
        (true, Plan::Append(_)) => TranscriptParser::new(&file.session_id).seen_user_uuids(seen_user),
        (true, _) => TranscriptParser::new(&file.session_id),
    };
    let mut feed = parser.feed(&bytes[from as usize..], from);
    if is_session && from > 0 {
        // Same mapped handle and frozen length as the incremental feed. The old prefix ends
        // on a newline; the feed already projected the new complete lines, ignoring its tail.
        feed.prepend_cache_prefix(&bytes[..from as usize]);
    }
    let (cache_calls, cache_breaks) = feed.cache_results();
    let subagents = if is_session { subagent_count(&file.path) } else { 0 };
    Ok(Parsed {
        plan,
        delta: parser.into_delta(),
        cache_calls,
        cache_breaks,
        messages: feed.messages,
        usage: feed.usage,
        indexed_offset: from + feed.consumed,
        bytes_parsed: len - from,
        subagent_count: subagents,
        file: file.clone(),
        planned_from: None,
    })
}

/// Files another connection indexed after this scan read the index states (the app and `asm`,
/// or two `asm`, refreshing at once): their state is not the one this scan planned from, and
/// writing them would add the same lines twice. That writer left them up to date, or the next
/// scan carries on from where it stopped. Read inside the write transaction, so it is current.
fn stale_files(db: &Db, parsed: &[Parsed]) -> Result<HashSet<PathBuf>> {
    let mut stale = HashSet::new();
    for p in parsed {
        if db.index_state(&p.file.path)? != p.planned_from {
            stale.insert(p.file.path.clone());
        }
    }
    Ok(stale)
}

fn write_parsed(db: &Db, p: &Parsed) -> Result<()> {
    let f = &p.file;
    let id = f.id();
    let existing = match p.plan {
        Plan::Append(_) => db.session(&id)?.filter(|s| s.origin == Origin::Transcript),
        _ => None,
    };
    let mut s = existing.unwrap_or_else(|| SessionSummary::transcript(&f.session_id, &f.encoded_dir, &f.path));
    if !matches!(p.plan, Plan::Append(_)) {
        db.delete_messages(&id)?;
        db.delete_usage(&id, Some(""))?;
    }
    p.delta.apply(&mut s);
    s.encoded_dir = Some(f.encoded_dir.clone());
    s.file_path = Some(f.path.clone());
    s.favorite = f.favorite;
    s.origin = Origin::Transcript;
    s.transcript_missing = false;
    s.updated_at = f.mtime_ms;
    s.file_size = Some(f.size);
    s.subagent_count = p.subagent_count;
    // the project of the session's first working directory, else whatever its directory is in
    let project_id = db.upsert_project(Some(&f.encoded_dir), s.cwd.as_deref())?;
    db.upsert_session(&s, project_id)?;
    db.insert_messages(&id, &p.messages)?;
    db.insert_usage(&id, "", &p.usage)?;
    db.replace_cache_results(&id, &p.cache_calls, &p.cache_breaks)?;
    db.refresh_session_usage(&id)?;
    db.set_index_state(&f.path, &index_state(p))?;
    Ok(())
}

/// A subagent transcript only adds its usage to the session it belongs to. That row may not
/// exist yet; its totals are refreshed once it is written.
fn write_subagent(db: &Db, p: &Parsed) -> Result<()> {
    let f = &p.file;
    let id = f.id();
    if !matches!(p.plan, Plan::Append(_)) {
        db.delete_usage(&id, Some(&f.agent))?;
    }
    db.insert_usage(&id, &f.agent, &p.usage)?;
    db.set_index_state(&f.path, &index_state(p))?;
    Ok(())
}

fn index_state(p: &Parsed) -> IndexState {
    IndexState {
        session_id: p.file.id(),
        agent: p.file.agent.clone(),
        size: p.file.size,
        mtime_ns: p.file.mtime_ns,
        inode: Some(p.file.inode),
        indexed_offset: p.indexed_offset,
    }
}

pub(super) fn emit_session(db: &Db, id: &SessionId, emit: &mut dyn FnMut(ScanEvent)) -> Result<()> {
    if let Some(s) = db.session(id)? {
        emit(ScanEvent::Session(s));
    }
    Ok(())
}

/// Files that were indexed before and are gone now, split by kind.
struct Gone<'a> {
    sessions: Vec<(&'a PathBuf, &'a IndexState)>,
    subagents: Vec<(&'a PathBuf, &'a IndexState)>,
}

impl<'a> Gone<'a> {
    fn find(states: &'a HashMap<PathBuf, IndexState>, parsed_now: &HashSet<PathBuf>) -> Gone<'a> {
        let (subagents, sessions) = states
            .iter()
            .filter(|(path, _)| !parsed_now.contains(*path))
            .partition(|(_, state)| !state.agent.is_empty());
        Gone { sessions, subagents }
    }
}

/// Session transcripts that are gone: keep the session row (and what it cost), flag it, drop
/// the messages. Returns the session ids that were newly marked.
fn mark_missing(db: &Db, gone: &[(&PathBuf, &IndexState)]) -> Result<Vec<SessionId>> {
    let mut missing = Vec::new();
    for (path, state) in gone {
        db.mark_transcript_missing(&state.session_id)?;
        db.delete_messages(&state.session_id)?;
        db.delete_index_state(path)?;
        missing.push(state.session_id.clone());
    }
    Ok(missing)
}

/// Subagent transcripts that are gone. While their session's own transcript is still there the
/// subagent was deleted on its own and its usage goes too; when the whole session was cleaned up
/// its usage stays, like the session's own. Returns the sessions whose totals changed.
fn forget_subagents(db: &Db, gone: &[(&PathBuf, &IndexState)], live_ids: &HashSet<SessionId>) -> Result<BTreeSet<SessionId>> {
    let mut touched = BTreeSet::new();
    for (path, state) in gone {
        if live_ids.contains(&state.session_id) {
            db.delete_usage(&state.session_id, Some(&state.agent))?;
            touched.insert(state.session_id.clone());
        }
        db.delete_index_state(path)?;
    }
    Ok(touched)
}

/// The index must hold the sessions of one directory per provider and one favorites directory:
/// the ones it was built from (`Indexer::roots`).
fn check_roots(db: &Db, roots: &[(String, String)]) -> Result<()> {
    let mut favorites_only = false;
    for (key, value) in roots {
        if db.meta(key)?.is_some_and(|previous| previous != *value) {
            if key != "favorites_root" {
                return Err(RootsChanged { favorites_only: false }.into());
            }
            favorites_only = true;
        }
    }
    if favorites_only {
        return Err(RootsChanged { favorites_only }.into());
    }
    Ok(())
}

#[derive(Debug)]
pub struct RootsChanged {
    favorites_only: bool,
}
impl std::fmt::Display for RootsChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "RootsChanged: index roots differ; use --db or index --rebuild") }
}
impl std::error::Error for RootsChanged {}

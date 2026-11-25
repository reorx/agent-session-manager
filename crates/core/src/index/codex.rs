//! Codex threads in the index (plan `2026-11-23-codex-integration`, `sessions.md`). A scan reads
//! Codex's state database and side files before the write transaction (`prepare`), then writes
//! inside it (`write`):
//!
//! - every thread of the state database is a row, and so is every thread only `history.jsonl`
//!   still has (Codex deleted it; ASM's Codex ledger gives back what it knew of it);
//! - a row is rewritten only when what it was built from changed (`codex_threads.fingerprint`):
//!   a rename, new activity, the rollout compressed or archived (same row, new location);
//! - what a scan could not read leaves the rows as they are, and Claude's part of the scan goes
//!   on. A state database or ASM's Codex ledger held locked, or a Codex home out of reach, changes
//!   no row (with no Codex home the ledger is not even opened); a ledger held locked only when the
//!   scan comes to record in it leaves the record to the next scan; a state database missing or
//!   unreadable adds the
//!   threads the index lacks from their rollouts' first lines and changes nothing else; a names
//!   file or a `history.jsonl` that could not be read, or is gone from a home the index has names
//!   or prompts from, leaves each row the name or the prompts it had. Only a scan that read both
//!   the state database and `history.jsonl` removes the rows of the threads gone from both. A
//!   rebuild keeps the Codex rows to this end (`Db::clear_all`). Only what was read goes into the
//!   Codex ledger: a name kept for want of the names file is not written over the ledger's;
//! - two scans that read Codex at once do not write over each other, by counts rather than by
//!   clocks: a scan reads how often the index's Codex rows were written (`CODEX_VERSION`) and how
//!   often the Codex ledger was recorded in before it reads Codex's files, and writes the rows,
//!   or records in the ledger (which the app's index and `asm`'s share), only if that count has
//!   not moved by then. Every scan that records moves the ledger's, rows changed or not. So the
//!   first to commit stands and the other writes nothing of Codex; when that was the earlier
//!   read, the next scan puts the later facts in;
//! - the conversations of the rows the thread history database has go into `messages`
//!   (`index::codex_history`), read in `prepare` and written with the rows; a row's prompt count,
//!   first and last prompt and changed files are its conversation's once it was read. A fork's
//!   view (its ancestors' parts, `history_prefix`) is worked out here with the other relations.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use rayon::prelude::*;

use super::codex_history::{self, HistoryMark, HistoryPlan, HistoryScan, HistoryUpdate};
use super::codex_usage::{self, Relative, UsagePlan, UsageScan};
use super::db::{CODEX_ROOT_BEFORE_REBUILD, CODEX_VERSION, CodexStored, Db, ListFilter, is_busy};
use super::indexer::{ScanEvent, root_key};
use crate::codex::{CodexDir, snapshot};
use crate::codex::history::HistoryDb;
use crate::codex::ledger::LedgerThread;
use crate::codex::paths::RolloutFiles;
use crate::codex::rollout::{SessionMeta, read_session_meta, structured_parent};
use crate::codex::side::{Prompt, read_history, read_session_index};
use crate::codex::store::{self, StateRead, StateThread};
use crate::model::{
    CodexSource, CodexThread, HistoryGap, HistorySegment, Origin, Provider, ResumeBlocker, RolloutForm, SessionId, SessionSummary,
    UNKNOWN_PROJECT,
};

/// What a scan could make of Codex's state database.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CodexState {
    /// Read: the Codex rows are what Codex has.
    #[default]
    Read,
    /// No Codex home: nothing read, no row changed.
    NoRoot,
    /// The Codex home could not be reached (why: a directory above it nobody may enter): nothing
    /// read, no row changed. Claude's part of the scan goes on as usual, and the index still
    /// refuses another Codex home once this one can be reached again.
    Unreachable(String),
    /// Codex held its state database locked past the wait, or another process (an `asm`, the
    /// app, a reader of the file) held ASM's Codex ledger: no row changed; Claude's part of the
    /// scan goes on, and the next scan catches up.
    Locked,
    /// Missing or unreadable (why): the threads the index lacked were added from their rollouts'
    /// first lines; no other row changed.
    Degraded(String),
}

/// The Codex part of a scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodexScanReport {
    pub state: CodexState,
    /// Threads of the state database; the rollouts found when degraded.
    pub threads: usize,
    /// Threads only `history.jsonl` has (Codex deleted them).
    pub history_only: usize,
    /// Rows written: new, or changed since the last scan.
    pub written: usize,
    /// Rows removed: their thread is gone from the state database and from `history.jsonl`.
    pub removed: usize,
    /// Another scan wrote this index's Codex rows (or a rebuild emptied it) after this one began
    /// reading: this one wrote no Codex row, and recorded nothing in the Codex ledger.
    pub superseded: bool,
    /// Another scan, of this index or another one beside it, recorded in the Codex ledger after
    /// this one began reading: this one recorded nothing there (its rows were written).
    pub ledger_superseded: bool,
    /// Another process held the Codex ledger locked past the wait when this scan came to record
    /// in it: nothing recorded there (its rows were written); the next scan records what it reads.
    pub ledger_locked: bool,
    /// The threads' conversations: what was read of the history database and written.
    pub conversations: HistoryScan,
    /// The threads' usage: what was read of their rollouts and written.
    pub usage: UsageScan,
    /// Codex's own time: `read` (its files, before the write transaction) + `write` (its rows,
    /// in it); Claude's parsing and writing between them is not in it.
    pub elapsed: Duration,
    pub read: Duration,
    pub write: Duration,
}

impl CodexScanReport {
    /// The scan changed the index's Codex rows: a thread's row, or the message rows of its
    /// conversation (read in full, appended to, cleared). What Codex added to a conversation
    /// changes no thread row, but a search of the index finds it.
    pub fn changed(&self) -> bool {
        let c = &self.conversations;
        self.written + self.removed > 0 || (!self.superseded && (c.full + c.appended + c.cleared > 0 || self.usage.changed()))
    }
}

/// How often the index's Codex rows were written, and the Codex ledger recorded in, before a
/// scan read Codex's files.
#[derive(Clone, Copy)]
struct Counts {
    index: i64,
    /// `None` without a Codex ledger.
    ledger: Option<i64>,
}

enum FavoritesScan {
    Unconfigured,
    Listed,
    Unread {
        retained: HashSet<String>,
        has_stale: bool,
    },
}

impl FavoritesScan {
    fn retains(&self, id: &str) -> bool {
        matches!(self, Self::Unread { retained, .. } if retained.contains(id))
    }
}

/// What `prepare` read, for `write`.
pub(super) struct Prepared {
    report: CodexScanReport,
    /// How long reading took.
    read: Duration,
    /// `None` when there is nothing to write or remove for Codex.
    counts: Option<Counts>,
    /// The Codex home as the index records it; `None` when it could not be resolved.
    root: Option<String>,
    rows: Vec<SessionSummary>,
    /// The rollout each row's first-line facts came from.
    meta_paths: HashMap<String, PathBuf>,
    /// The rows whose title is not what this scan read (the names file could not be read): the
    /// Codex ledger keeps the title it has for them.
    titles_unread: HashSet<String>,
    /// The originals absent from `rows` are confirmed gone.
    authoritative: bool,
    /// Only the rows the index lacks are written (a degraded read).
    only_new: bool,
    /// ASM's Codex ledger as it was read.
    ledger: HashMap<String, LedgerThread>,
    /// What to write of the rows' conversations.
    history: HistoryPlan,
    /// How far the index had read each thread's conversation.
    marks: HashMap<String, HistoryMark>,
    /// What was read of the rows' usage.
    usage: UsagePlan,
    /// Favorite rows use frozen metadata. Ledger observations still come from their live rows.
    favorite_originals: HashMap<String, SessionSummary>,
    favorites_scan: FavoritesScan,
}

impl Prepared {
    fn nothing_read(root: Option<String>, state: CodexState, started: Instant) -> Prepared {
        Prepared {
            report: CodexScanReport { state, ..Default::default() },
            read: started.elapsed(),
            counts: None,
            root,
            rows: Vec::new(),
            meta_paths: HashMap::new(),
            titles_unread: HashSet::new(),
            authoritative: false,
            only_new: false,
            ledger: HashMap::new(),
            history: HistoryPlan::default(),
            marks: HashMap::new(),
            usage: UsagePlan::default(),
            favorite_originals: HashMap::new(),
            favorites_scan: FavoritesScan::Unconfigured,
        }
    }
}

/// Codex's files and ASM's records of them, read once per scan.
struct Inputs<'a> {
    dir: &'a CodexDir,
    /// The prompts of `history.jsonl` by thread; `None` when it could not be read, or is gone
    /// from a home whose prompts the index has (each row keeps the prompts it had).
    prompts: Option<HashMap<String, Vec<Prompt>>>,
    /// The names of `session_index.jsonl`; `None` when it could not be read, or is gone from a
    /// home whose names the index or the Codex ledger has (each row keeps the name it had).
    names: Option<HashMap<String, String>>,
    /// The rows the index has, for what could not be read; empty when everything was.
    known: HashMap<String, SessionSummary>,
    /// The threads the history database has; `None` when it could not be read (the rows keep
    /// what they had).
    history_db: Option<HashSet<String>>,
    files: RolloutFiles,
    stored: &'a HashMap<String, CodexStored>,
    ledger: &'a HashMap<String, LedgerThread>,
}

/// What `history.jsonl` says of a thread.
#[derive(Default)]
struct PromptFacts {
    first: Option<String>,
    last: Option<String>,
    /// Unix ms of the last prompt of a known time.
    last_at: Option<i64>,
    count: u32,
    /// Whether it has any prompt of the thread.
    any: bool,
}

impl Inputs<'_> {
    fn in_history_db(&self, id: &str) -> bool {
        match &self.history_db {
            Some(ids) => ids.contains(id),
            None => self.stored.get(id).is_some_and(|s| s.thread.in_history_db),
        }
    }

    /// The name thread `id` has in `session_index.jsonl`. When that could not be read: the name
    /// from it the Codex ledger keeps (the latest any index recorded), else the one its row had.
    fn indexed_name(&self, id: &str) -> Option<String> {
        if let Some(names) = &self.names {
            return names.get(id).cloned();
        }
        match self.ledger.get(id) {
            Some(l) => l.title.clone().filter(|_| l.facts.named_in_index),
            None => self.known.get(id).filter(|s| s.codex.as_ref().is_some_and(|t| t.named_in_index)).and_then(|s| s.title.clone()),
        }
    }

    /// Thread `id`'s prompts. When `history.jsonl` could not be read: what its row had.
    fn prompt_facts(&self, id: &str) -> PromptFacts {
        let Some(all) = &self.prompts else {
            let Some(s) = self.known.get(id) else { return PromptFacts::default() };
            return PromptFacts {
                first: Some(s.first_prompt.clone()).filter(|p| !p.is_empty()),
                last: s.last_prompt.clone(),
                last_at: None,
                count: s.user_msg_count,
                any: s.codex.as_ref().is_some_and(|t| t.input_history),
            };
        };
        let prompts = all.get(id).map(Vec::as_slice).unwrap_or_default();
        PromptFacts {
            first: prompts.first().map(|p| p.text.clone()),
            last: prompts.last().map(|p| p.text.clone()),
            last_at: prompts.iter().rev().find_map(|p| p.ts),
            count: prompts.len() as u32,
            any: all.contains_key(id),
        }
    }
}

/// Read Codex's data (outside the write transaction). `root`: the Codex home as the index
/// records it.
pub(super) fn prepare(dir: &CodexDir, db: &Db, root: std::result::Result<String, String>, favorites_root: Option<&Path>) -> Result<Prepared> {
    let started = Instant::now();
    let index_version = codex_version(db)?;
    let other_home = match &root {
        Ok(root) => db.meta(CODEX_ROOT_BEFORE_REBUILD)?.is_some_and(|before| before != *root),
        Err(_) => false,
    };
    let marks = if other_home { HashMap::new() } else { codex_history::marks(db)? };
    let (favorites_scan, mut favorites, favorite_history) = match favorites_root {
        Some(path) => {
            let resolved = crate::config::canonical_root(path).unwrap_or_else(|_| path.to_path_buf());
            match prepare_favorites(&resolved, &marks) {
                Ok((favorites, history)) => (FavoritesScan::Listed, favorites, history),
                Err(error) => (unread_favorites(db, path, &resolved)?, HashMap::new(), HistoryPlan {
                    report: HistoryScan { unread: Some(format!("{error:#}")), ..Default::default() },
                    ..Default::default()
                }),
            }
        }
        None => (FavoritesScan::Unconfigured, HashMap::new(), HistoryPlan::default()),
    };
    let listed_ids = favorites.keys().cloned().collect();
    let favorite_ids = match &favorites_scan {
        FavoritesScan::Unread { retained, .. } => retained,
        _ => &listed_ids,
    };
    let mut p = match root {
        Ok(root) => prepare_live(dir, db, root, index_version, other_home, &marks, favorite_ids)?,
        Err(why) => Prepared::nothing_read(None, CodexState::Unreachable(why), started),
    };
    let mut stored = HashMap::new();
    if p.counts.is_none() {
        let needs_write = match &favorites_scan {
            FavoritesScan::Listed => {
                stored = db.codex_rows()?;
                !favorites.is_empty() || stored.values().any(|row| row.thread.snapshot.is_some())
            }
            FavoritesScan::Unread { has_stale, .. } => *has_stale,
            FavoritesScan::Unconfigured => false,
        };
        if needs_write {
            p.counts = Some(Counts { index: index_version, ledger: None });
        }
    }
    p.only_new |= p.report.state != CodexState::Read;
    p.favorites_scan = favorites_scan;
    for row in &mut p.rows {
        if let Some(favorite) = favorites.remove(row.id.native()) {
            let favorite = favorite_with_original(favorite, row.codex.as_ref());
            let original = std::mem::replace(row, favorite);
            p.favorite_originals.insert(original.id.native().to_string(), original);
        }
    }
    // A locked or unreachable home is not evidence that its originals were deleted.
    if !other_home && !favorites.is_empty() && matches!(p.report.state, CodexState::Locked | CodexState::Unreachable(_) | CodexState::Degraded(_)) {
        if stored.is_empty() { stored = db.codex_rows()?; }
    } else {
        stored.clear();
    }
    p.rows.extend(favorites.into_iter().map(|(id, row)| favorite_with_original(row, stored.get(&id).map(|entry| &entry.thread))));
    p.history.updates.extend(favorite_history.updates);
    p.report.conversations.full += favorite_history.report.full;
    p.report.conversations.rows += favorite_history.report.rows;
    if let Some(unread) = favorite_history.report.unread {
        match &mut p.report.conversations.unread {
            Some(previous) => previous.push_str(&format!("; {unread}")),
            None => p.report.conversations.unread = Some(unread),
        }
    }
    p.marks = marks;
    p.read = started.elapsed();
    Ok(p)
}

fn unread_favorites(db: &Db, configured: &Path, resolved: &Path) -> Result<FavoritesScan> {
    let mut retained = HashSet::new();
    let mut has_stale = false;
    for (id, row) in db.codex_rows()? {
        let Some(snapshot) = row.thread.snapshot else { continue };
        let saved_root = snapshot.path.parent().and_then(Path::parent);
        // Older rows may still store the configured spelling instead of the resolved root.
        if saved_root == Some(resolved) || saved_root == Some(configured) {
            retained.insert(id);
        } else {
            has_stale = true;
        }
    }
    Ok(FavoritesScan::Unread { retained, has_stale })
}

fn prepare_favorites(path: &Path, marks: &HashMap<String, HistoryMark>) -> Result<(HashMap<String, SessionSummary>, HistoryPlan)> {
    let mut favorites = HashMap::new();
    let mut plan = HistoryPlan::default();
    for (id, path) in snapshot::discover(path)? {
        match index_favorite(&id, path.clone(), marks) {
            Ok((row, update)) => {
                if let Some(update) = update {
                    if let HistoryUpdate::Replace { rows, .. } = &update {
                        plan.report.full += 1;
                        plan.report.rows += rows.len();
                    }
                    plan.updates.insert(id.clone(), update);
                }
                favorites.insert(id, row);
            }
            Err(error) => {
                let reason = plan.report.unread.get_or_insert_with(String::new);
                if !reason.is_empty() { reason.push_str("; "); }
                reason.push_str(&format!("{}: {error:#}", path.display()));
            }
        }
    }
    Ok((favorites, plan))
}

fn index_favorite(id: &str, path: PathBuf, marks: &HashMap<String, HistoryMark>) -> Result<(SessionSummary, Option<HistoryUpdate>)> {
    let manifest = snapshot::manifest(&path, id)?;
    let row = manifest.into_row(path);
    let view = row.history_view().expect("a favorite has a view");
    let update = if marks.get(id).is_some_and(|mark| mark.view == view) && snapshot::conversation_exists(&view) {
        None
    } else {
        let read = snapshot::read(&view)?;
        Some(codex_history::replace(&view, &read))
    };
    Ok((row, update))
}

fn favorite_with_original(mut favorite: SessionSummary, original: Option<&CodexThread>) -> SessionSummary {
    let thread = favorite.codex.as_mut().expect("a Codex favorite has metadata");
    thread.rollout = original.and_then(|t| t.rollout.clone());
    thread.rollout_form = original.and_then(|t| t.rollout_form);
    thread.in_history_db = original.is_some_and(|t| t.in_history_db);
    thread.input_history = original.is_some_and(|t| t.input_history);
    thread.archived = original.is_some_and(|t| t.archived);
    thread.resume_blocker = match original {
        Some(t) => t.resume_blocker.clone(),
        None => Some(ResumeBlocker::Deleted),
    };
    favorite
}

fn prepare_live(
    dir: &CodexDir, db: &Db, root: String, index_version: i64, other_home: bool,
    marks: &HashMap<String, HistoryMark>, favorites: &HashSet<String>,
) -> Result<Prepared> {
    let started = Instant::now();
    // nothing of Codex to read, so nothing of the Codex ledger to read either: another process
    // holding the ledger locked has no say in a Claude-only scan
    if !dir.root().is_dir() {
        return Ok(Prepared::nothing_read(Some(root), CodexState::NoRoot, started));
    }
    // before any of Codex's files is read (`write` compares them)
    let ledger_count = match db.codex_ledger_observed() {
        Err(e) if is_busy(&e) => return Ok(Prepared::nothing_read(Some(root), CodexState::Locked, started)),
        result => result?,
    };
    // what the Codex ledger lacks of the index's calls, once per open
    match db.reconcile_codex_ledger_once() {
        Err(e) if is_busy(&e) => return Ok(Prepared::nothing_read(Some(root), CodexState::Locked, started)),
        result => result?,
    }
    let counts = Counts { index: index_version, ledger: ledger_count };
    // the rows a rebuild kept are of another home: this scan starts from none (`settle_rebuild`)
    let stored = match other_home {
        true => HashMap::new(),
        false => db.codex_rows()?,
    };
    let (db_dir, _) = dir.db_dir();
    let state = match read_state_db(&db_dir) {
        Err(e) if is_busy(&e) => return Ok(Prepared::nothing_read(Some(root), CodexState::Locked, started)),
        result => result,
    };
    let ledger = match db.codex_ledger_threads() {
        Err(e) if is_busy(&e) => return Ok(Prepared::nothing_read(Some(root), CodexState::Locked, started)),
        result => result?,
    };
    let had_prompts = stored.values().any(|s| s.thread.input_history);
    let prompts = match read_history(&dir.history_file()) {
        Ok(Some(prompts)) => Some(prompts),
        // none typed yet; unless the index has prompts from it, and it is only away for now
        Ok(None) if !had_prompts => Some(HashMap::new()),
        _ => None,
    };
    let had_names = stored.values().any(|s| s.thread.named_in_index) || ledger.values().any(|l| l.facts.named_in_index);
    let names = match read_session_index(&dir.session_index_file()) {
        Ok(Some(names)) => Some(names),
        // no thread renamed yet; unless names from it are known, and it is only away for now
        Ok(None) if !had_names => Some(HashMap::new()),
        _ => None,
    };
    let known = match (prompts.is_none() || names.is_none()) && !other_home {
        true => {
            let rows = db.list_sessions(&ListFilter { provider: Some(Provider::Codex), ..Default::default() })?;
            rows.into_iter().map(|s| (s.id.native().to_string(), s)).collect()
        }
        false => HashMap::new(),
    };
    let (history, unopened) = match HistoryDb::open(dir) {
        Ok(history) => (history, None),
        // it cannot be opened now (locked, not a database): every thread keeps its rows and
        // the report says why
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    let inputs = Inputs {
        dir,
        prompts,
        names,
        known,
        history_db: codex_history::threads(history.as_ref()),
        files: RolloutFiles::find(dir),
        stored: &stored,
        ledger: &ledger,
    };
    let (built, state) = match state {
        Ok(state) => (rows_from_state(state, &inputs), CodexState::Read),
        Err(e) => (rows_from_rollouts(&inputs), CodexState::Degraded(format!("{e:#}"))),
    };
    let authoritative = state == CodexState::Read && inputs.prompts.is_some();
    drop(inputs);
    // the conversations of the rows only a full read of the state database lists
    let (history, unread) = match state {
        CodexState::Read => match codex_history::prepare(history.as_ref(), &built.rows, marks, favorites) {
            Ok(plan) => (plan, None),
            // it could not be read now: every thread keeps its rows
            Err(e) => (HistoryPlan::default(), Some(format!("{e:#}"))),
        },
        _ => (HistoryPlan::default(), None),
    };
    let unread = unopened.or(unread).or_else(|| history.report.unread.clone());
    let conversations = HistoryScan { unread, ..history.report.clone() };
    // the usage of the rows this scan writes: all of them, or the new ones of a degraded read
    let usage = codex_usage::prepare(db, dir.root(), &built.rows, |id| state == CodexState::Read || !stored.contains_key(id))?;
    Ok(Prepared {
        only_new: state != CodexState::Read,
        report: CodexScanReport { state, threads: built.threads, history_only: built.history_only, conversations, ..Default::default() },
        read: started.elapsed(),
        counts: Some(counts),
        root: Some(root),
        rows: built.rows,
        meta_paths: built.meta_paths,
        titles_unread: built.titles_unread,
        authoritative,
        ledger,
        history,
        marks: HashMap::new(),
        usage,
        favorite_originals: HashMap::new(),
        favorites_scan: FavoritesScan::Unconfigured,
    })
}

/// How often the index's Codex rows were written (`CODEX_VERSION`).
fn codex_version(db: &Db) -> Result<i64> {
    Ok(db.meta(CODEX_VERSION)?.and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// The rows a read built.
struct Built {
    rows: Vec<SessionSummary>,
    meta_paths: HashMap<String, PathBuf>,
    /// The rows whose title is not what this read found (`Prepared::titles_unread`).
    titles_unread: HashSet<String>,
    /// Threads of the state database; the rollouts found when degraded.
    threads: usize,
    history_only: usize,
}

/// The state database's threads, or why there are none to read.
fn read_state_db(db_dir: &Path) -> Result<StateRead> {
    let path = store::find_db(db_dir, "state").ok_or_else(|| anyhow!("no state database in {}", db_dir.display()))?;
    let conn = store::open(&path)?;
    store::read_state(&conn)?.ok_or_else(|| anyhow!("{} has no threads table", path.display()))
}

/// Resolve a native ID/prefix using the Codex home and published favorites, without an ASM
/// index or ledger. Also report whether any Codex identity exists, even off-prefix.
/// An explicitly supplied rollout can live outside that home.
pub fn codex_transcript_candidates(
    dir: &CodexDir, favorites: &Path, prefix: &str, rollout: Option<(&Path, RolloutForm, SessionMeta)>,
) -> Result<(bool, Vec<SessionSummary>)> {
    let mut matches = HashMap::new();
    let snapshots = snapshot::discover_legacy_compatible(favorites)?;
    let has_snapshots = !snapshots.is_empty();
    for (id, path) in snapshots {
        if id.starts_with(prefix) {
            let row = match snapshot::manifest(&path, &id) {
                Ok(manifest) => manifest.into_row(path),
                // Keep the identity for ambiguity checks. The reader will report the
                // damaged package if this candidate is selected.
                Err(_) => SessionSummary::codex(&id, None, CodexThread {
                    snapshot: Some(crate::model::SnapshotRef { path, generation: String::new() }),
                    ..Default::default()
                }),
            };
            matches.insert(id, row);
        }
    }
    if matches.contains_key(prefix) {
        return Ok((true, matches.into_values().collect()));
    }
    if !dir.root().is_dir() && !dir.db_dir().0.is_dir() && rollout.is_none() {
        return Ok((has_snapshots, matches.into_values().collect()));
    }
    let history = HistoryDb::open(dir).ok().flatten();
    let inputs = Inputs {
        dir,
        prompts: read_history(&dir.history_file()).ok().flatten(),
        names: read_session_index(&dir.session_index_file()).ok().flatten(),
        known: HashMap::new(),
        history_db: codex_history::threads(history.as_ref()),
        files: RolloutFiles::find(dir),
        stored: &HashMap::new(),
        ledger: &HashMap::new(),
    };
    let db_dir = dir.db_dir().0;
    let state = read_state_db(&db_dir).unwrap_or_default();
    let by_id: HashMap<&str, &StateThread> = state.threads.iter().map(|t| (t.id.as_str(), t)).collect();
    let parents: HashMap<&str, &str> = state.edges.iter().map(|(parent, child)| (child.as_str(), parent.as_str())).collect();
    let mut known_ids = by_id.keys().copied()
        .chain(inputs.files.ids())
        .chain(inputs.prompts.iter().flat_map(|p| p.keys().map(String::as_str)))
        .chain(inputs.history_db.iter().flat_map(|p| p.iter().map(String::as_str)))
        .chain(rollout.is_some().then_some(prefix)).peekable();
    let has_codex = has_snapshots || known_ids.peek().is_some();
    let ids: BTreeSet<&str> = known_ids.filter(|id| id.starts_with(prefix)).collect();
    let exact = ids.contains(prefix);
    let mut pending: Vec<String> = ids.into_iter()
        .filter(|id| !exact || *id == prefix).map(str::to_string).collect();
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut rollout = rollout;
    while let Some(id) = pending.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let direct = if id == prefix { rollout.take() } else { None };
        let t = by_id.get(id.as_str());
        let row = if let Some((path, form, meta)) = direct {
            rollout_row(&id, path.to_path_buf(), form, meta, &inputs)
        } else if let Some(t) = t {
            let found = inputs.files.locate(&id, t.rollout_path.as_deref().map(Path::new));
            let meta = meta_for(t, found.as_ref(), inputs.stored).map(|(meta, _)| meta).unwrap_or_default();
            state_row(t, found, meta, &state, &parents, &inputs)
        } else if let Some((path, form)) = inputs.files.get(&id) {
            let meta = read_session_meta(&path, form).ok().flatten().unwrap_or_default();
            rollout_row(&id, path, form, meta, &inputs)
        } else {
            let prompts = inputs.prompts.as_ref().and_then(|p| p.get(&id));
            let in_history = inputs.in_history_db(&id);
            if prompts.is_none() && !in_history {
                continue;
            }
            history_row(&id, prompts.map(Vec::as_slice).unwrap_or_default(), None, in_history)
        };
        if let Some(parent) = row.codex.as_ref().and_then(|thread| thread.forked_from.as_ref()) {
            pending.push(parent.clone());
        }
        rows.push(row);
    }
    relate(&mut rows, &inputs);
    for row in rows.into_iter().filter(|s| s.id.native().starts_with(prefix)) {
        matches.entry(row.id.native().to_string()).or_insert(row);
    }
    Ok((has_codex, matches.into_values().collect()))
}

/// The rows of the state database's threads, then of the threads only `history.jsonl` has.
fn rows_from_state(state: StateRead, inputs: &Inputs) -> Built {
    let located: Vec<Option<(PathBuf, RolloutForm)>> =
        state.threads.iter().map(|t| inputs.files.locate(&t.id, t.rollout_path.as_deref().map(Path::new))).collect();
    let metas: Vec<Option<(SessionMeta, PathBuf)>> =
        state.threads.par_iter().zip(located.par_iter()).map(|(t, found)| meta_for(t, found.as_ref(), inputs.stored)).collect();
    let parents: HashMap<&str, &str> = state.edges.iter().map(|(parent, child)| (child.as_str(), parent.as_str())).collect();
    let mut meta_paths = HashMap::new();
    let mut rows = Vec::with_capacity(state.threads.len());
    for ((t, found), meta) in state.threads.iter().zip(located).zip(metas) {
        let meta = meta.map(|(meta, path)| {
            meta_paths.insert(t.id.clone(), path);
            meta
        });
        rows.push(state_row(t, found, meta.unwrap_or_default(), &state, &parents, inputs));
    }
    // the state database's own name needs no names file
    let titles_unread = match inputs.names {
        Some(_) => HashSet::new(),
        None => state.threads.iter().filter(|t| non_empty(&t.name).is_none()).map(|t| t.id.clone()).collect(),
    };
    let in_state: HashSet<&str> = state.threads.iter().map(|t| t.id.as_str()).collect();
    let history_only = add_history_rows(&mut rows, inputs, |id| !in_state.contains(id));
    relate(&mut rows, inputs);
    Built { rows, meta_paths, titles_unread, threads: state.threads.len(), history_only }
}

/// A row for each thread `history.jsonl` has that `wanted`; none when it could not be read.
/// Returns how many.
fn add_history_rows(rows: &mut Vec<SessionSummary>, inputs: &Inputs, wanted: impl Fn(&str) -> bool) -> usize {
    let Some(prompts) = &inputs.prompts else { return 0 };
    let mut ids: Vec<&String> = prompts.keys().filter(|id| wanted(id)).collect();
    ids.sort();
    let count = ids.len();
    rows.extend(ids.into_iter().map(|id| history_row(id, &prompts[id], inputs.ledger.get(id), inputs.in_history_db(id))));
    count
}

/// The facts of a rollout's first line a state row uses (what it was forked from, and the raw
/// fields of a column an older Codex lacks), with the rollout they came from: read again until
/// that rollout's first line has been read (Codex may have only created the file, or it is
/// damaged), else taken from the stored row.
fn meta_for(state: &StateThread, found: Option<&(PathBuf, RolloutForm)>, stored: &HashMap<String, CodexStored>) -> Option<(SessionMeta, PathBuf)> {
    let (path, form) = found?;
    match stored.get(&state.id) {
        Some(s) if s.meta_path.as_deref() == Some(path.as_path()) => {
            let t = &s.thread;
            // The stored provider may have come from state. When state has no provider now,
            // read the first line for independent evidence.
            let model_provider = if state.model_provider.as_deref().is_none_or(|provider| provider.trim().is_empty()) {
                read_session_meta(path, *form).ok().flatten().and_then(|meta| meta.model_provider)
            } else {
                None
            };
            let meta = SessionMeta {
                source: t.source.clone(),
                originator: t.originator.clone(),
                thread_source: t.thread_source.clone(),
                parent_thread_id: t.parent_id.clone(),
                agent_nickname: t.agent_nickname.clone(),
                agent_role: t.agent_role.clone(),
                agent_path: t.agent_path.clone(),
                forked_from: t.forked_from.clone(),
                fork_base: t.fork_base,
                model_provider,
                ..Default::default()
            };
            Some((meta, path.clone()))
        }
        // a rollout being written, or damaged, tells nothing yet
        _ => read_session_meta(path, *form).ok().flatten().map(|meta| (meta, path.clone())),
    }
}

fn state_row(
    t: &StateThread,
    found: Option<(PathBuf, RolloutForm)>,
    meta: SessionMeta,
    state: &StateRead,
    parents: &HashMap<&str, &str>,
    inputs: &Inputs,
) -> SessionSummary {
    // a column an older Codex lacks: what the rollout's first line says
    let pick = |column: &str, value: &Option<String>, fallback: Option<String>| match state.missing.contains(column) {
        true => fallback,
        false => value.clone(),
    };
    let source = t.source.clone();
    let parent = parents
        .get(t.id.as_str())
        .map(|p| p.to_string())
        .or_else(|| source.as_deref().and_then(structured_parent))
        .or(meta.parent_thread_id.clone());
    let nickname = pick("agent_nickname", &t.agent_nickname, meta.agent_nickname.clone());
    let prompts = inputs.prompt_facts(&t.id);
    let thread = CodexThread {
        snapshot: None,
        source,
        originator: pick("originator", &t.originator, meta.originator.clone()),
        thread_source: pick("thread_source", &t.thread_source, meta.thread_source.clone()),
        archived: t.archived,
        parent_id: parent,
        forked_from: meta.forked_from.clone(),
        fork_base: meta.fork_base,
        history_prefix: Vec::new(),
        history_gap: None,
        rollout: found.as_ref().map(|(p, _)| p.clone()),
        rollout_form: found.as_ref().map(|(_, f)| *f),
        in_history_db: inputs.in_history_db(&t.id),
        input_history: prompts.any,
        named_in_index: false,
        resume_blocker: None,
        facts_from: CodexSource::State,
        model_provider: non_empty(&t.model_provider)
            .or_else(|| non_empty(&meta.model_provider))
            .or_else(|| inputs.ledger.get(&t.id).and_then(|row| non_empty(&row.facts.model_provider)))
            .or_else(|| inputs.stored.get(&t.id).and_then(|row| non_empty(&row.thread.model_provider))),
        reasoning_effort: t.reasoning_effort.clone(),
        agent_nickname: nickname.clone(),
        agent_role: pick("agent_role", &t.agent_role, meta.agent_role.clone()),
        agent_path: pick("agent_path", &t.agent_path, meta.agent_path.clone()),
        git_sha: non_empty(&t.git_sha),
        git_origin_url: non_empty(&t.git_origin_url),
        tokens_used: t.tokens_used,
        state_updated_at: t.state_updated_ms,
    };
    let mut s = SessionSummary::codex(&t.id, non_empty(&t.cwd).as_deref(), thread);
    let first_message = non_empty(&t.first_user_message);
    // the client's own title, when it set one other than the first message
    let client_title = non_empty(&t.title).filter(|title| Some(title) != first_message.as_ref());
    let indexed = match non_empty(&t.name) {
        Some(_) => None,
        None => inputs.indexed_name(&t.id),
    };
    if let Some(facts) = s.codex.as_mut() {
        facts.named_in_index = indexed.is_some();
    }
    s.title = non_empty(&t.name).or(indexed).or(client_title);
    s.first_prompt = first_message.or(prompts.first).unwrap_or_default();
    if s.title.is_none() && s.first_prompt.is_empty() {
        s.title = nickname;
    }
    s.last_prompt = prompts.last;
    s.user_msg_count = prompts.count;
    s.started_at = t.created_ms;
    s.updated_at = t.recency_ms.or(s.started_at).unwrap_or(0);
    s.cwd = non_empty(&t.cwd);
    s.git_branch = non_empty(&t.git_branch);
    s.cc_version = non_empty(&t.cli_version);
    s.models = non_empty(&t.model).into_iter().collect();
    s.file_size = found.as_ref().and_then(|(p, _)| std::fs::metadata(p).ok()).map(|m| m.len());
    s.file_path = found.map(|(p, _)| p);
    s
}

/// A thread Codex deleted: its prompts in `history.jsonl`, and what ASM's Codex ledger kept of it
/// (nothing when ASM never saw it: its project is not known).
fn history_row(id: &str, prompts: &[Prompt], ledger: Option<&LedgerThread>, in_history_db: bool) -> SessionSummary {
    let mut thread = ledger.map(|l| l.facts.clone()).unwrap_or_default();
    thread.facts_from = match ledger {
        Some(_) => CodexSource::Ledger,
        None => CodexSource::History,
    };
    thread.rollout = None;
    thread.rollout_form = None;
    thread.archived = false;
    thread.in_history_db = in_history_db;
    thread.input_history = true;
    thread.resume_blocker = Some(ResumeBlocker::Deleted);
    let mut s = SessionSummary::codex(id, ledger.and_then(|l| l.project_path.as_deref()), thread);
    s.origin = Origin::History;
    s.title = ledger.and_then(|l| l.title.clone());
    s.first_prompt = ledger.map(|l| l.first_prompt.clone()).filter(|p| !p.is_empty()).or_else(|| prompts.first().map(|p| p.text.clone())).unwrap_or_default();
    s.last_prompt = prompts.last().map(|p| p.text.clone());
    s.user_msg_count = prompts.len() as u32;
    // the prompts of a known time: a time out of range tells nothing
    s.started_at = ledger.and_then(|l| l.started_at).or_else(|| prompts.iter().find_map(|p| p.ts));
    s.updated_at = ledger.map(|l| l.updated_at).into_iter().chain(prompts.iter().rev().find_map(|p| p.ts)).max().unwrap_or(0);
    if let Some(l) = ledger {
        s.cwd = l.cwd.clone();
        s.cc_version = l.cli_version.clone();
        s.git_branch = l.git_branch.clone();
        s.models = l.model.iter().cloned().collect();
    }
    s
}

/// When the state database cannot be read: a row for each rollout the index lacks, from its
/// first line, and for each thread only `history.jsonl` has that the index lacks.
fn rows_from_rollouts(inputs: &Inputs) -> Built {
    let mut ids: Vec<&str> = inputs.files.ids().collect();
    ids.sort_unstable();
    let found = ids.len();
    let new: Vec<(&str, PathBuf, RolloutForm)> = ids
        .iter()
        .filter(|id| inputs.stored.get(**id).is_none_or(|row| row.thread.snapshot.is_some()))
        .filter_map(|id| inputs.files.get(id).map(|(path, form)| (*id, path, form)))
        .collect();
    let metas: Vec<Option<SessionMeta>> = new.par_iter().map(|(_, path, form)| read_session_meta(path, *form).ok().flatten()).collect();
    let mut meta_paths = HashMap::new();
    let mut rows = Vec::with_capacity(new.len());
    for ((id, path, form), meta) in new.into_iter().zip(metas) {
        if meta.is_some() {
            meta_paths.insert(id.to_string(), path.clone());
        }
        rows.push(rollout_row(id, path, form, meta.unwrap_or_default(), inputs));
    }
    // a rollout row's title is all from the names file
    let titles_unread = match inputs.names {
        Some(_) => HashSet::new(),
        None => rows.iter().map(|s| s.id.native().to_string()).collect(),
    };
    let on_disk: HashSet<&str> = ids.into_iter().collect();
    let history_only = add_history_rows(&mut rows, inputs, |id| !on_disk.contains(id) && inputs.stored.get(id).is_none_or(|row| row.thread.snapshot.is_some()));
    relate(&mut rows, inputs);
    Built { rows, meta_paths, titles_unread, threads: found, history_only }
}

fn rollout_row(id: &str, path: PathBuf, form: RolloutForm, meta: SessionMeta, inputs: &Inputs) -> SessionSummary {
    let prompts = inputs.prompt_facts(id);
    let thread = CodexThread {
        snapshot: None,
        source: meta.source,
        originator: meta.originator,
        thread_source: meta.thread_source,
        archived: RolloutFiles::archived(inputs.dir, &path),
        parent_id: meta.parent_thread_id,
        forked_from: meta.forked_from,
        fork_base: meta.fork_base,
        history_prefix: Vec::new(),
        history_gap: None,
        rollout: Some(path.clone()),
        rollout_form: Some(form),
        in_history_db: inputs.in_history_db(id),
        input_history: prompts.any,
        named_in_index: false,
        resume_blocker: None,
        facts_from: CodexSource::Rollout,
        model_provider: meta.model_provider,
        reasoning_effort: None,
        agent_nickname: meta.agent_nickname.clone(),
        agent_role: meta.agent_role,
        agent_path: meta.agent_path,
        git_sha: meta.git_sha,
        git_origin_url: meta.git_origin_url,
        tokens_used: None,
        state_updated_at: None,
    };
    let mut s = SessionSummary::codex(id, non_empty(&meta.cwd).as_deref(), thread);
    s.title = inputs.indexed_name(id);
    if let Some(facts) = s.codex.as_mut() {
        facts.named_in_index = s.title.is_some();
    }
    s.first_prompt = prompts.first.unwrap_or_default();
    if s.title.is_none() && s.first_prompt.is_empty() {
        s.title = meta.agent_nickname;
    }
    s.last_prompt = prompts.last;
    s.user_msg_count = prompts.count;
    s.started_at = meta.created_ms;
    // what the thread did, not the file's time: compressing, copying or moving a rollout sets it
    s.updated_at = prompts.last_at.into_iter().chain(meta.created_ms).max().unwrap_or(0);
    s.cwd = non_empty(&meta.cwd);
    s.git_branch = meta.git_branch;
    s.cc_version = meta.cli_version;
    s.file_size = std::fs::metadata(&path).ok().map(|m| m.len());
    s.file_path = Some(path);
    s
}

/// What the rows say about each other: how many subagents each spawned, and which can be
/// resumed (a fork needs the rollout of every thread up its chain).
fn relate(rows: &mut [SessionSummary], inputs: &Inputs) {
    let thread = |s: &SessionSummary| s.codex.clone().unwrap_or_default();
    let by_id: HashMap<String, CodexThread> = rows.iter().map(|s| (s.id.native().to_string(), thread(s))).collect();
    let mut children: HashMap<&str, u32> = HashMap::new();
    for t in by_id.values() {
        if let Some(parent) = &t.parent_id {
            *children.entry(parent.as_str()).or_default() += 1;
        }
    }
    let has_record = |id: &str| match by_id.get(id) {
        Some(t) => t.rollout.is_some(),
        None => inputs.files.get(id).is_some(),
    };
    let forked_from = |id: &str| match by_id.get(id) {
        Some(t) => t.forked_from.clone(),
        None => inputs.stored.get(id).and_then(|s| s.thread.forked_from.clone()),
    };
    let blockers: Vec<Option<ResumeBlocker>> = rows
        .iter()
        .map(|s| {
            let t = &by_id[s.id.native()];
            if s.origin == Origin::History {
                return Some(ResumeBlocker::Deleted);
            }
            if t.rollout.is_none() {
                return Some(ResumeBlocker::NoRecord);
            }
            let mut seen = HashSet::new();
            let mut up = t.forked_from.clone();
            while let Some(ancestor) = up {
                if !seen.insert(ancestor.clone()) {
                    break;
                }
                if !has_record(&ancestor) {
                    return Some(ResumeBlocker::ForkAncestorMissing { ancestor });
                }
                up = forked_from(&ancestor);
            }
            None
        })
        .collect();
    let views: Vec<(Vec<HistorySegment>, Option<HistoryGap>)> = rows
        .iter()
        .map(|s| history_prefix(s.id.native(), |id: &str| by_id.get(id).or_else(|| inputs.stored.get(id).map(|s| &s.thread))))
        .collect();
    for ((s, blocker), (prefix, gap)) in rows.iter_mut().zip(blockers).zip(views) {
        s.subagent_count = children.get(s.id.native()).copied().unwrap_or(0);
        if let Some(t) = s.codex.as_mut() {
            t.resume_blocker = blocker;
            t.history_prefix = prefix;
            t.history_gap = gap;
        }
    }
}

/// The parts of its ancestors a fork's conversation starts with, oldest first (each below the
/// ordinal the chain was forked at, the lowest base on the way down), and where the chain breaks:
/// at an ancestor the history database lacks (or nothing has a row of), or one it passed already.
/// A fork without a base, such as a subagent given its parent's context, starts with none: what
/// it was given is only in its rollout.
fn history_prefix<'a>(id: &str, thread: impl Fn(&str) -> Option<&'a CodexThread>) -> (Vec<HistorySegment>, Option<HistoryGap>) {
    let mut prefix = Vec::new();
    let mut gap = None;
    let mut seen = HashSet::from([id.to_string()]);
    let mut below = i64::MAX;
    let mut at = thread(id);
    while let Some(t) = at {
        let (Some(parent), Some(base)) = (t.forked_from.as_deref(), t.fork_base) else { break };
        below = below.min(base);
        if !seen.insert(parent.to_string()) {
            gap = Some(HistoryGap::Cycle { thread: parent.to_string() });
            break;
        }
        at = thread(parent).filter(|p| p.in_history_db);
        match at {
            Some(_) => prefix.push(HistorySegment { thread: parent.to_string(), below }),
            None => gap = Some(HistoryGap::Missing { thread: parent.to_string() }),
        }
    }
    prefix.reverse();
    (prefix, gap)
}

/// Write what `prepare` read (inside the scan's write transaction); hands out every row written.
/// Nothing of Codex when another scan wrote this index's Codex rows since `prepare` began
/// (`superseded`); the rows but no Codex ledger record when another scan recorded there
/// (`ledger_superseded`), or another process held the ledger locked past the wait
/// (`ledger_locked`). Rows are compared with the index as it is now.
pub(super) fn write(db: &Db, p: Prepared, emit: &mut dyn FnMut(ScanEvent)) -> Result<CodexScanReport> {
    let started = Instant::now();
    let read = p.read;
    let mut report = write_rows(db, p, emit)?;
    report.read = read;
    report.write = started.elapsed();
    report.elapsed = report.read + report.write;
    Ok(report)
}

fn write_rows(db: &Db, p: Prepared, emit: &mut dyn FnMut(ScanEvent)) -> Result<CodexScanReport> {
    let mut report = p.report;
    let favorites_unread = matches!(p.favorites_scan, FavoritesScan::Unread { .. });
    let Some(counts) = p.counts else {
        if settle_rebuild(db, p.root.as_deref(), favorites_unread)? {
            db.drop_empty_projects()?;
        }
        return Ok(report);
    };
    if codex_version(db)? != counts.index {
        report.superseded = true;
        report.conversations = HistoryScan::default();
        return Ok(report);
    }
    let reset = settle_rebuild(db, p.root.as_deref(), favorites_unread)?;
    let current = db.codex_rows()?;
    let mut projects = ProjectResolver::default();
    let mut ledger_rows = Vec::new();
    let mut listed: HashSet<String> = HashSet::new();
    let mut changed_usage = std::collections::BTreeSet::new();
    let mut relatives = Vec::new();
    for mut s in p.rows {
        let id = s.id.native().to_string();
        listed.insert(id.clone());
        let now = current.get(&id);
        let had_snapshot = now.is_some_and(|c| c.thread.snapshot.is_some());
        if p.only_new && now.is_some() && !had_snapshot && !s.favorite {
            continue;
        }
        relatives.push(Relative { id: id.clone(), parent: s.codex.as_ref().and_then(|t| t.parent_id.clone()) });
        let project = match s.project_path.take() {
            Some(path) => Some(projects.resolve(db, &path)?),
            None => None,
        };
        s.project_key = project.clone().unwrap_or_else(|| UNKNOWN_PROJECT.to_string());
        s.project_path = project;
        if !(had_snapshot && p.favorites_scan.retains(&id)) {
            // its prompts and changed files are its conversation's, when the index has read it
            if let Some(mark) = p.history.mark(&id, &p.marks).filter(|mark| mark.view.snapshot.is_some() == s.favorite) {
                mark.apply_to(&mut s);
            }
            let fingerprint = fingerprint(&s)?;
            let meta_path = p.meta_paths.get(&id).filter(|_| !s.favorite);
            let update = p.history.updates.get(&id).or_else(|| (had_snapshot && !s.favorite).then_some(&HistoryUpdate::Clear));
            let changed = now.is_none_or(|c| c.fingerprint != fingerprint || c.meta_path.as_ref() != meta_path);
            if changed {
                let project_id = db.codex_project(s.project_path.as_deref())?;
                db.upsert_codex_session(&s, project_id, &fingerprint, meta_path.map(PathBuf::as_path))?;
                // Recompute after the calls and their owners are written, with current metadata.
                changed_usage.insert(id.clone());
            }
            if let Some(update) = update {
                codex_history::apply(db, &s.id, update)?;
            }
            if changed {
                report.written += 1;
            }
        }
        let original = if s.favorite { p.favorite_originals.get(&id) } else { Some(&s) };
        let Some(original) = original.filter(|row| row.codex.as_ref().is_some_and(|t| matches!(t.facts_from, CodexSource::State | CodexSource::Rollout))) else { continue };
        let mut kept = ledger_row(original);
        kept.project_path = if s.favorite {
            kept.project_path.as_deref().map(|path| projects.resolve(db, path)).transpose()?
        } else {
            s.project_path.clone()
        };
        // a name kept for want of the names file is no observation: the ledger keeps its own
        if let Some(had) = p.ledger.get(&id).filter(|_| p.titles_unread.contains(&id)) {
            kept.title = had.title.clone();
            kept.facts.named_in_index = had.facts.named_in_index;
        }
        if p.ledger.get(&id) != Some(&kept) {
            ledger_rows.push(kept);
        }
    }
    let scanned_favorites = !matches!(p.favorites_scan, FavoritesScan::Unconfigured);
    if p.authoritative || scanned_favorites {
        let mut gone: Vec<&String> = current.iter()
            .filter(|(id, row)| !listed.contains(*id) && if row.thread.snapshot.is_some() {
                !p.favorites_scan.retains(id)
            } else {
                p.authoritative
            })
            .map(|(id, _)| id).collect();
        gone.sort();
        for id in gone {
            db.delete_session(&SessionId::codex(id.as_str()))?;
            report.removed += 1;
        }
    }
    if report.written + report.removed > 0 || reset {
        db.drop_empty_projects()?;
    }
    let ledger = counts.ledger.map(|_| &p.ledger);
    report.usage = codex_usage::write(db, p.usage, changed_usage, &relatives, ledger, emit)?;
    db.set_meta(CODEX_VERSION, &(counts.index + 1).to_string())?;
    if let Some(read_before) = counts.ledger {
        match db.record_codex_threads(&ledger_rows, read_before) {
            Ok(recorded) => report.ledger_superseded = !recorded,
            // another process held it past the wait: the next scan records what it reads
            Err(e) if is_busy(&e) => report.ledger_locked = true,
            Err(e) => return Err(e),
        }
    }
    Ok(report)
}

/// After `Db::clear_all` the index has kept its Codex rows and the home they came from. A scan of
/// that home goes on from them; one that cannot reach its home keeps them, and puts the home back
/// on record so another one is still refused. A scan of another home drops the previous home's
/// rows, keeping cached favorites when their shared directory is unreadable.
fn settle_rebuild(db: &Db, root: Option<&str>, keep_snapshots: bool) -> Result<bool> {
    let Some(before) = db.meta(CODEX_ROOT_BEFORE_REBUILD)? else { return Ok(false) };
    db.delete_meta(CODEX_ROOT_BEFORE_REBUILD)?;
    match root {
        Some(root) if root != before && keep_snapshots => Ok(db.delete_codex_original_rows()? > 0),
        Some(root) if root != before => Ok(db.delete_codex_rows()? > 0),
        Some(_) => Ok(false),
        None => {
            db.set_meta(&root_key(Provider::Codex), &before)?;
            Ok(false)
        }
    }
}

fn ledger_row(s: &SessionSummary) -> LedgerThread {
    LedgerThread {
        id: s.id.native().to_string(),
        project_path: s.project_path.clone(),
        cwd: s.cwd.clone(),
        title: s.title.clone(),
        first_prompt: s.first_prompt.clone(),
        started_at: s.started_at,
        updated_at: s.updated_at,
        model: s.models.iter().next().cloned(),
        cli_version: s.cc_version.clone(),
        git_branch: s.git_branch.clone(),
        facts: s.codex.clone().unwrap_or_default(),
    }
}

/// What a row was built from, in one string: FNV-1a over its JSON.
fn fingerprint(s: &SessionSummary) -> Result<String> {
    let json = serde_json::to_vec(s)?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in json {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Ok(format!("{hash:016x}"))
}

/// The project of a working directory: the project of that path, else of the real directory it
/// leads to (through symlinks), else of a project path leading to the same real directory, else a
/// new one keyed by the real directory. Claude's projects keep their recorded path, so a Codex
/// thread in a symlinked directory joins them either way.
#[derive(Default)]
struct ProjectResolver {
    cache: HashMap<String, String>,
    /// Real directory → project key, of the projects with a path; built when first needed.
    by_real: Option<HashMap<String, String>>,
}

impl ProjectResolver {
    fn resolve(&mut self, db: &Db, path: &str) -> Result<String> {
        if let Some(key) = self.cache.get(path) {
            return Ok(key.clone());
        }
        let key = self.find(db, path)?;
        self.cache.insert(path.to_string(), key.clone());
        Ok(key)
    }

    fn find(&mut self, db: &Db, path: &str) -> Result<String> {
        if db.has_project(path)? || !Path::new(path).is_absolute() {
            return Ok(path.to_string());
        }
        let Some(real) = std::fs::canonicalize(path).ok().map(|p| p.to_string_lossy().into_owned()) else { return Ok(path.to_string()) };
        if real != path && db.has_project(&real)? {
            return Ok(real);
        }
        if self.by_real.is_none() {
            let mut map = HashMap::new();
            for (key, project_path) in db.project_paths()? {
                if let Ok(r) = std::fs::canonicalize(&project_path) {
                    map.entry(r.to_string_lossy().into_owned()).or_insert(key);
                }
            }
            self.by_real = Some(map);
        }
        let map = self.by_real.as_mut().unwrap();
        Ok(map.entry(real.clone()).or_insert(real).clone())
    }
}

fn non_empty(value: &Option<String>) -> Option<String> {
    value.as_ref().filter(|v| !v.trim().is_empty()).cloned()
}

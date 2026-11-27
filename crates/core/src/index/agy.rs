//! Antigravity CLI (`agy`) conversations in the index (plan `2026-11-24-agy-integration`, P1
//! `sessions.md`). Symmetric to `index::codex`:
//!
//! - `prepare` reads `conversation_summaries.db` (read-only), `history.jsonl`, `annotations/*.pbtxt`,
//!   probes `conversations/<id>.db` and `brain/<id>/.system_generated/logs/transcript[_full].jsonl`,
//!   and consults `usage-ledger-agy.sqlite` outside the write transaction.
//! - `write` runs inside the scan's write transaction, checks `AGY_VERSION`, settles any rebuild
//!   (`AGY_ROOT_BEFORE_REBUILD`), resolves project paths (merging symlinks with Claude/Codex),
//!   writes only changed rows (by FNV-1a fingerprint), removes gone rows when authoritative, bumps
//!   `AGY_VERSION`, and records live observations into `usage-ledger-agy.sqlite` under `observed`.
//! - Decision 14: conversations seen by ASM (in `usage-ledger-agy.sqlite`) that disappear from
//!   `conversation_summaries.db` remain as deleted History rows with their original project, title,
//!   and timestamps, supplemented by `history.jsonl` if present; never-seen conversations absent
//!   from `history.jsonl` do not get rows. A deleted conversation whose log is still there keeps
//!   pointing at it (C8).
//! - P2: a row with a log gets its turns, prompts, last reply, tools, files and models from it
//!   (`index::agy_transcript`, read before the row's fingerprint), and its message rows; without
//!   one, the counts and prompts come from agy's summary, `history.jsonl` and the ledger (C11).
//! - Favorites (`agy::snapshot`, packages under `<favorites>/agy/`): a favorite's row is the
//!   saved metadata, read from the package's log (its `transcript_path`), with what only the
//!   original can tell (whether agy can resume it, its status) from the original as this scan
//!   finds it, or from the index's row when agy could not be read; no original at all is a
//!   conversation agy deleted. Favorites are listed apart from agy's root, so they are there
//!   without it. The ledger keeps recording a favorite's original as this scan reads it
//!   (`favorite_originals`, as Codex's), never the copy; its log is read on from a mark of its own.
//! - P3: the calls read from the logs (the rows' and the favorites' originals') and what the agy
//!   ledger has of rows the index has fewer of are written after the rows (`index::agy_usage`).
//!   A folder that cannot be listed keeps the favorite rows under it as they are; a package gone
//!   from a listed folder takes its row back to the original, or out of the index. While agy
//!   cannot be read (degraded, locked, unreachable) a package gone takes the row back to the
//!   original as the index knows it, never out of the index; only without agy's root does it go.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Result, anyhow};

use super::agy_transcript::{self, LogMark, LogUpdate};
use super::agy_usage::{self, AgyUsageScan, LedgerPlan, UsageInput};
use super::db::{AGY_ROOT_BEFORE_REBUILD, AGY_VERSION, AgyStored, Db, ListFilter, is_busy};
use super::indexer::{ScanEvent, root_key};
use crate::agy::{AgyDir, snapshot};
use crate::agy::ledger::{AgyLedger, LedgerConversation};
use crate::agy::side::{Prompt, read_annotations, read_history};
use crate::agy::store::{self, SummaryRead, SummaryRow};
use crate::model::{
    AgySession, AgySource, Origin, Provider, ResumeBlocker, SessionId, SessionSummary, UNKNOWN_PROJECT,
    agy_resume_blocker_of,
};

/// What a scan could make of agy's summary database.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AgyState {
    /// Read: the agy rows reflect `conversation_summaries.db` + ledger + `history.jsonl`.
    #[default]
    Read,
    /// No agy root directory, or one that holds none of agy's records (`holds_no_records`,
    /// decision 40: an empty folder is as good as none): nothing read, ledger not opened, no row
    /// changed.
    NoRoot,
    /// The agy root could not be resolved (e.g. parent directory permission denied): nothing read,
    /// no row changed; Claude and Codex continue as usual.
    Unreachable(String),
    /// `conversation_summaries.db` or ASM's agy ledger was held locked past the wait: no agy row
    /// changed; Claude and Codex continue as usual.
    Locked,
    /// `conversation_summaries.db` missing or unreadable (why): new conversations discovered from
    /// `brain/` transcripts were added; existing rows are kept untouched.
    Degraded(String),
}

impl AgyState {
    /// Why this scan could not read all of agy's records, in the words both the app's status bar
    /// and `asm index` use; `None` when it read them, or there is no agy root to read.
    pub fn unread_reason(&self) -> Option<String> {
        match self {
            AgyState::Read | AgyState::NoRoot => None,
            // a lock on either: `prepare_live` gives up on both the same way
            AgyState::Locked => Some("its database or the agy ledger is locked".into()),
            AgyState::Degraded(why) => Some(format!("read from transcript logs only: {why}")),
            AgyState::Unreachable(why) => Some(format!("its folder cannot be read: {why}")),
        }
    }
}

/// The agy part of a scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgyScanReport {
    pub state: AgyState,
    /// Conversations read from `conversation_summaries.db` (or `brain/` transcripts when degraded).
    pub conversations: usize,
    /// Deleted / history-only conversations (from ledger and/or `history.jsonl`).
    pub history_only: usize,
    /// Rows written: new or changed since the last scan.
    pub written: usize,
    /// Rows removed.
    pub removed: usize,
    /// Individual fields in `conversation_summaries.db` degraded due to invalid UTF-8 or type mismatch.
    pub degraded_fields: usize,
    /// Conversation logs opened and read (`transcripts_full + transcripts_appended`); a log whose
    /// size and modification time did not change is not opened.
    pub transcripts_counted: usize,
    /// Logs read from the start: new, cut short, rewritten or replaced since the last scan.
    pub transcripts_full: usize,
    /// Logs read on from where the last scan stopped.
    pub transcripts_appended: usize,
    /// Message rows written from the logs read.
    pub transcript_rows: usize,
    /// Logs of favorites' originals read from the start for agy's ledger and the favorite's usage
    /// (new, or cut short, rewritten or replaced since the last scan).
    pub originals_read: usize,
    /// Logs of favorites' originals read on from where the last scan stopped
    /// (`agy_original_marks`).
    pub originals_appended: usize,
    /// What the scan did with agy's usage (`index::agy_usage`).
    pub usage: AgyUsageScan,
    /// Favorite packages read (`<favorites>/agy/`).
    pub favorites: usize,
    /// Why the favorites folder, or some of its packages, could not be read (the rows the index
    /// has of an unlisted folder are kept as they are).
    pub favorites_unread: Option<String>,
    /// Another scan wrote this index's agy rows (or a rebuild emptied it) after `prepare` began.
    pub superseded: bool,
    /// Another scan recorded in `usage-ledger-agy.sqlite` after `prepare` began.
    pub ledger_superseded: bool,
    /// Another process held `usage-ledger-agy.sqlite` locked when recording at write time.
    pub ledger_locked: bool,
    pub elapsed: Duration,
    pub read: Duration,
    pub write: Duration,
}

impl AgyScanReport {
    pub fn changed(&self) -> bool {
        self.written + self.removed > 0 || self.usage.changed()
    }
}

#[derive(Clone, Copy)]
struct Counts {
    index: i64,
    /// `None`: nothing of agy's root to record (only favorites are written).
    ledger: Option<i64>,
}

/// What a scan made of the favorites folder.
enum FavoritesScan {
    /// The indexer reads no favorites folder (`Indexer::with_favorite_packages`).
    Unconfigured,
    Listed,
    /// It could not be listed: the index's favorite rows under it stay as they are.
    Unread { retained: HashSet<String>, has_stale: bool },
}

impl FavoritesScan {
    fn retains(&self, id: &str) -> bool {
        matches!(self, Self::Unread { retained, .. } if retained.contains(id))
    }
}

pub(super) struct Prepared {
    report: AgyScanReport,
    read: Duration,
    counts: Option<Counts>,
    root: Option<String>,
    rows: Vec<SessionSummary>,
    /// What to write of each row's log, by native id.
    logs: HashMap<String, LogUpdate>,
    /// Rows whose title was preserved because `annotations/` could not be read: ledger keeps its own.
    titles_unread: HashSet<String>,
    authoritative: bool,
    only_new: bool,
    ledger: HashMap<String, LedgerConversation>,
    /// The originals of the favorites among `rows`, by native id, as this scan read them, their
    /// logs too: what agy's ledger records while the row is the favorite's copy (as Codex's
    /// `favorite_originals`). P3 reads a favorite's usage here, from its original's log while agy
    /// has it (as Codex's favorite rows keep their original's rollout), else from the package's.
    favorite_originals: HashMap<String, SessionSummary>,
    /// What to write of each favorite original's log (its mark; its calls), by native id.
    original_logs: HashMap<String, LogUpdate>,
    /// What the agy ledger has of the rows: calls the index lacks, owners (`agy_usage::ledger_plan`).
    usage_ledger: LedgerPlan,
    favorites_scan: FavoritesScan,
}

impl Prepared {
    fn nothing_read(root: Option<String>, state: AgyState, started: Instant) -> Prepared {
        Prepared {
            report: AgyScanReport { state, ..Default::default() },
            read: started.elapsed(),
            counts: None,
            root,
            rows: Vec::new(),
            logs: HashMap::new(),
            titles_unread: HashSet::new(),
            authoritative: false,
            only_new: false,
            ledger: HashMap::new(),
            favorite_originals: HashMap::new(),
            original_logs: HashMap::new(),
            usage_ledger: LedgerPlan::default(),
            favorites_scan: FavoritesScan::Unconfigured,
        }
    }
}

struct Inputs<'a> {
    dir: &'a AgyDir,
    /// Follow-up prompts from `history.jsonl`; `None` if unreadable or unexpectedly absent.
    prompts: Option<HashMap<String, Vec<Prompt>>>,
    /// Titles from `annotations/*.pbtxt`; `None` if unreadable or unexpectedly absent.
    annotations: Option<HashMap<String, String>>,
    /// Existing agy rows from the index, loaded only when side files could not be read.
    known: HashMap<String, SessionSummary>,
    stored: &'a HashMap<String, AgyStored>,
    /// Conversations from `usage-ledger-agy.sqlite` already scoped to the current canonical root.
    ledger: &'a HashMap<String, LedgerConversation>,
}

#[derive(Default)]
struct PromptFacts {
    first: Option<String>,
    last: Option<String>,
    last_at: Option<i64>,
    first_at: Option<i64>,
    workspace: Option<String>,
    count: u32,
    any: bool,
}

impl Inputs<'_> {
    fn annotation_title(&self, id: &str) -> Option<String> {
        if let Some(ann) = &self.annotations {
            return ann.get(id).cloned();
        }
        match self.ledger.get(id) {
            Some(l) => l.title.clone().filter(|_| l.facts.annotated_title),
            None => self.known.get(id).filter(|s| s.agy.as_ref().is_some_and(|a| a.annotated_title)).and_then(|s| s.title.clone()),
        }
    }

    fn prompt_facts(&self, id: &str) -> PromptFacts {
        let Some(all) = &self.prompts else {
            let Some(s) = self.known.get(id) else { return PromptFacts::default() };
            return PromptFacts {
                first: Some(s.first_prompt.clone()).filter(|p| !p.is_empty()),
                last: s.last_prompt.clone(),
                last_at: None,
                first_at: None,
                workspace: s.cwd.clone(),
                count: s.user_msg_count,
                any: s.agy.as_ref().is_some_and(|a| a.input_history),
            };
        };
        let prompts = all.get(id).map(Vec::as_slice).unwrap_or_default();
        PromptFacts {
            first: prompts.first().map(|p| p.text.clone()),
            last: prompts.last().map(|p| p.text.clone()),
            first_at: prompts.iter().find_map(|p| p.ts),
            last_at: prompts.iter().rev().find_map(|p| p.ts),
            workspace: prompts.iter().find_map(|p| p.workspace.clone()),
            count: prompts.len() as u32,
            any: all.contains_key(id),
        }
    }
}

/// Read agy's local data and the favorite packages under `favorites_root` (outside the write
/// transaction).
pub(super) fn prepare(dir: &AgyDir, db: &Db, root: std::result::Result<String, String>, favorites_root: Option<&Path>) -> Result<Prepared> {
    let started = Instant::now();
    let other_home = match &root {
        Ok(root) => db.meta(AGY_ROOT_BEFORE_REBUILD)?.is_some_and(|before| before != *root),
        Err(_) => false,
    };
    let (favorites_scan, favorites, unread) = list_favorites(db, favorites_root)?;
    let mut p = prepare_live(dir, db, root, other_home, started)?;
    if p.counts.is_none() {
        let needs_write = match &favorites_scan {
            FavoritesScan::Listed => !favorites.is_empty() || db.agy_rows()?.values().any(|row| row.session.snapshot.is_some()),
            FavoritesScan::Unread { has_stale, .. } => *has_stale,
            FavoritesScan::Unconfigured => false,
        };
        if needs_write {
            p.counts = Some(Counts { index: agy_version(db)?, ledger: None });
        }
    }
    p.report.favorites = favorites.len();
    p.report.favorites_unread = unread;
    p.favorites_scan = favorites_scan;
    merge_favorites(dir, db, &mut p, favorites, other_home)?;
    if !p.rows.is_empty() {
        let marks = match other_home {
            true => HashMap::new(),
            false => agy_transcript::marks(db)?,
        };
        let logs = read_logs(&mut p.rows, &marks);
        p.report.transcripts_counted = logs.full + logs.appended;
        p.report.transcripts_full = logs.full;
        p.report.transcripts_appended = logs.appended;
        p.report.transcript_rows = logs.rows;
        p.logs = logs.updates;
    }
    if !p.favorite_originals.is_empty() {
        // the row's mark is of the favorite's copy: the original's log is read on from its own
        let marks = match other_home {
            true => HashMap::new(),
            false => agy_transcript::original_marks(db)?,
        };
        let mut originals: Vec<SessionSummary> = p.favorite_originals.drain().map(|(_, s)| s).collect();
        let logs = read_logs(&mut originals, &marks);
        p.report.originals_read = logs.full;
        p.report.originals_appended = logs.appended;
        p.original_logs = logs.updates;
        p.favorite_originals = originals.into_iter().map(|s| (s.id.native().to_string(), s)).collect();
    }
    // what the agy ledger keeps of the rows: read with agy's root, or without it (agy uninstalled,
    // favorites only) when ASM has a ledger already, which a scan without agy's root never makes
    if p.counts.is_some_and(|c| c.ledger.is_some() || db.has_agy_ledger()) {
        let rows: HashSet<String> = p.rows.iter().map(|s| s.id.native().to_string()).chain(db.agy_rows()?.into_keys()).collect();
        p.usage_ledger = agy_usage::ledger_plan(db, &rows)?;
    }
    p.read = started.elapsed();
    Ok(p)
}

/// The favorite packages under `favorites_root` as rows, by native id, and why any could not be
/// read.
fn list_favorites(db: &Db, favorites_root: Option<&Path>) -> Result<(FavoritesScan, HashMap<String, SessionSummary>, Option<String>)> {
    let Some(configured) = favorites_root else { return Ok((FavoritesScan::Unconfigured, HashMap::new(), None)) };
    let resolved = crate::config::canonical_root(configured).unwrap_or_else(|_| configured.to_path_buf());
    let packages = match snapshot::discover_legacy_compatible(&resolved) {
        Ok(packages) => packages,
        Err(error) => return Ok((unread_favorites(db, configured, &resolved)?, HashMap::new(), Some(format!("{error:#}")))),
    };
    let mut rows = HashMap::new();
    let mut unread: Option<String> = None;
    for (id, path) in packages {
        match snapshot::row_at(&path, &id) {
            Ok(row) => {
                rows.insert(id, row);
            }
            Err(error) => {
                let reason = unread.get_or_insert_with(String::new);
                if !reason.is_empty() {
                    reason.push_str("; ");
                }
                reason.push_str(&format!("{}: {error:#}", path.display()));
            }
        }
    }
    Ok((FavoritesScan::Listed, rows, unread))
}

/// The favorites folder could not be listed: keep the index's favorite rows of it (by the path
/// their package was found at); those of another folder are stale.
fn unread_favorites(db: &Db, configured: &Path, resolved: &Path) -> Result<FavoritesScan> {
    let mut retained = HashSet::new();
    let mut has_stale = false;
    for (id, row) in db.agy_rows()? {
        let Some(saved) = row.session.snapshot else { continue };
        let saved_root = saved.path.parent().and_then(Path::parent);
        if saved_root == Some(resolved) || saved_root == Some(configured) {
            retained.insert(id);
        } else {
            has_stale = true;
        }
    }
    Ok(FavoritesScan::Unread { retained, has_stale })
}

/// Put each favorite in place of its original's row (kept in `favorite_originals`), or beside the
/// rows when agy has none of it. While agy cannot be read, what only the original can tell is as
/// the index last knew it, and a favorite taken out leaves its original in the index (F1).
fn merge_favorites(dir: &AgyDir, db: &Db, p: &mut Prepared, mut favorites: HashMap<String, SessionSummary>, other_home: bool) -> Result<()> {
    // agy could not be read: the originals are as the index had them; agy read without one of
    // them (or no root at all): agy deleted it
    let unread = matches!(p.report.state, AgyState::Locked | AgyState::Unreachable(_) | AgyState::Degraded(_));
    let stored = match unread && !other_home {
        true => db.agy_rows()?,
        false => HashMap::new(),
    };
    for row in &mut p.rows {
        let native = row.id.native().to_string();
        if let Some(favorite) = favorites.remove(&native) {
            let original = stored.get(&native).map(|s| &s.session).or(row.agy.as_ref());
            let favorite = with_original(favorite, original);
            p.favorite_originals.insert(native, std::mem::replace(row, favorite));
        }
    }
    let mut rest: Vec<(String, SessionSummary)> = favorites.into_iter().collect();
    rest.sort_by(|a, b| a.0.cmp(&b.0));
    let listed: HashSet<String> = p.rows.iter().map(|s| s.id.native().to_string()).chain(rest.iter().map(|(id, _)| id.clone())).collect();
    for (id, favorite) in rest {
        p.rows.push(with_original(favorite, stored.get(&id).map(|s| &s.session)));
    }
    // a favorite taken out while agy's root was not read at all (a degraded read finds its
    // original from its log, `rows_from_transcripts`): its row is its original again, as the index
    // knows it, with agy's log when it can be found
    if matches!(p.report.state, AgyState::Locked | AgyState::Unreachable(_)) && matches!(p.favorites_scan, FavoritesScan::Listed) {
        let mut gone: Vec<&String> = stored.iter().filter(|(id, s)| s.session.snapshot.is_some() && !listed.contains(*id)).map(|(id, _)| id).collect();
        gone.sort();
        for id in gone {
            if let Some(favorite) = db.session(&SessionId::agy(id.as_str()))? {
                p.rows.push(without_package(favorite, dir));
            }
        }
    }
    Ok(())
}

/// The index's row of a favorite as its original's: no package, agy's log if the scan can find it.
fn without_package(mut row: SessionSummary, dir: &AgyDir) -> SessionSummary {
    let log = dir.locate_transcript(row.id.native());
    row.favorite = false;
    row.file_path = log.clone();
    if let Some(agy) = row.agy.as_mut() {
        agy.snapshot = None;
        agy.transcript_path = log;
    }
    row
}

/// A favorite's row with what only its original can tell: whether agy can resume it and how it
/// runs, as `original` (this scan's row of it, or the index's) has it; without one, agy deleted it.
fn with_original(mut favorite: SessionSummary, original: Option<&AgySession>) -> SessionSummary {
    let agy = favorite.agy.get_or_insert_with(Default::default);
    agy.has_conv_db = original.is_some_and(|o| o.has_conv_db);
    agy.input_history = original.is_some_and(|o| o.input_history);
    agy.status = original.and_then(|o| o.status.clone());
    agy.not_fully_idle = original.is_some_and(|o| o.not_fully_idle);
    agy.resume_blocker = match original {
        Some(o) => o.resume_blocker.clone(),
        None => Some(ResumeBlocker::Deleted),
    };
    favorite
}

/// What agy's root has (`prepare` reads the rows' logs after the favorites are put in).
fn prepare_live(dir: &AgyDir, db: &Db, root: std::result::Result<String, String>, other_home: bool, started: Instant) -> Result<Prepared> {
    let root = match root {
        Ok(root) => root,
        Err(why) => return Ok(Prepared::nothing_read(None, AgyState::Unreachable(why), started)),
    };
    if !dir.root().is_dir() || holds_no_records(dir) {
        return Ok(Prepared::nothing_read(Some(root), AgyState::NoRoot, started));
    }
    let index_version = agy_version(db)?;
    let ledger_count = match db.agy_ledger_observed() {
        Err(e) if is_busy(&e) => return Ok(Prepared::nothing_read(Some(root), AgyState::Locked, started)),
        result => result?,
    };
    // what the agy ledger lacks of the index's calls, once per open
    match db.reconcile_agy_ledger_once() {
        Err(e) if is_busy(&e) => return Ok(Prepared::nothing_read(Some(root), AgyState::Locked, started)),
        result => result?,
    }
    let counts = Counts { index: index_version, ledger: ledger_count };
    let stored = match other_home {
        true => HashMap::new(),
        false => db.agy_rows()?,
    };
    let state = match read_summary_db(&dir.summary_db()) {
        Err(e) if is_busy(&e) => return Ok(Prepared::nothing_read(Some(root), AgyState::Locked, started)),
        result => result,
    };
    let ledger = match db.agy_ledger_conversations(&root) {
        Err(e) if is_busy(&e) => return Ok(Prepared::nothing_read(Some(root), AgyState::Locked, started)),
        result => result?,
    };
    let had_prompts = stored.values().any(|s| s.session.input_history);
    let prompts = match read_history(&dir.history_file()) {
        Ok(Some(prompts)) => Some(prompts),
        Ok(None) if !had_prompts => Some(HashMap::new()),
        _ => None,
    };
    let had_annotations = stored.values().any(|s| s.session.annotated_title)
        || ledger.values().any(|l| l.facts.annotated_title);
    let annotations = match read_annotations(&dir.annotations_dir()) {
        Ok(Some(ann)) => Some(ann),
        Ok(None) if !had_annotations => Some(HashMap::new()),
        _ => None,
    };
    let known = match (prompts.is_none() || annotations.is_none()) && !other_home {
        true => {
            let rows = db.list_sessions(&ListFilter { provider: Some(Provider::Agy), ..Default::default() })?;
            rows.into_iter().map(|s| (s.id.native().to_string(), s)).collect()
        }
        false => HashMap::new(),
    };
    let inputs = Inputs { dir, prompts, annotations, known, stored: &stored, ledger: &ledger };
    let (built, state, degraded_fields) = match state {
        Ok(read) => {
            let degraded = read.degraded_fields;
            (rows_from_summaries(read, &inputs), AgyState::Read, degraded)
        }
        Err(e) => (rows_from_transcripts(&inputs), AgyState::Degraded(format!("{e:#}")), 0),
    };
    let authoritative = state == AgyState::Read && inputs.prompts.is_some();
    let only_new = state != AgyState::Read;
    drop(inputs);
    Ok(Prepared {
        report: AgyScanReport {
            state,
            conversations: built.conversations,
            history_only: built.history_only,
            degraded_fields,
            ..Default::default()
        },
        read: started.elapsed(),
        counts: Some(counts),
        root: Some(root),
        rows: built.rows,
        logs: HashMap::new(),
        titles_unread: built.titles_unread,
        authoritative,
        only_new,
        ledger,
        favorite_originals: HashMap::new(),
        original_logs: HashMap::new(),
        usage_ledger: LedgerPlan::default(),
        favorites_scan: FavoritesScan::Unconfigured,
    })
}

fn agy_version(db: &Db) -> Result<i64> {
    Ok(db.meta(AGY_VERSION)?.and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// Resolve a native agy conversation ID or prefix using the agy data directory, published
/// favorites and what an existing agy ledger at `ledger` keeps of this root's conversations
/// (decision 14: one agy deleted stays a History row, also with agy's root gone), without an ASM
/// index and without creating or changing the ledger (`AgyLedger::read_existing`). Also reports
/// whether any agy identity exists (even off-prefix) so `asm transcript` keeps Claude-only
/// diagnostics when no agy data exists.
pub fn agy_transcript_candidates(dir: &AgyDir, favorites: &Path, ledger: &Path, prefix: &str) -> Result<(bool, Vec<SessionSummary>)> {
    let mut matches: HashMap<String, SessionSummary> = HashMap::new();
    let snapshots = snapshot::discover_legacy_compatible(favorites)?;
    let has_snapshots = !snapshots.is_empty();
    for (id, path) in snapshots {
        if id.starts_with(prefix) {
            let row = match snapshot::row_at(&path, &id) {
                Ok(row) => row,
                // Keep the identity for ambiguity checks; selecting it reports the damaged snapshot.
                Err(_) => SessionSummary::agy(
                    &id,
                    None,
                    AgySession {
                        snapshot: Some(crate::model::SnapshotRef { path, generation: String::new() }),
                        ..Default::default()
                    },
                ),
            };
            matches.insert(id, row);
        }
    }
    if matches.contains_key(prefix) {
        return Ok((true, matches.into_values().collect()));
    }
    // the same root string a scan records the ledger's rows under (`Indexer::roots`)
    let seen = match crate::config::canonical_root(dir.root()) {
        Ok(root) => AgyLedger::read_existing(ledger, &root.to_string_lossy())?.unwrap_or_default(),
        Err(_) => HashMap::new(),
    };
    // with agy's root gone each of these reads finds nothing
    let summary = read_summary_db(&dir.summary_db()).ok();
    let brain: HashMap<String, PathBuf> = dir.brain_transcripts().into_iter().collect();
    let prompts = read_history(&dir.history_file()).ok().flatten();
    let annotations = read_annotations(&dir.annotations_dir()).ok().flatten();
    let empty_stored = HashMap::new();
    let inputs = Inputs {
        dir,
        prompts,
        annotations,
        known: HashMap::new(),
        stored: &empty_stored,
        ledger: &seen,
    };
    let by_summary: HashMap<&str, &SummaryRow> = summary
        .as_ref()
        .map(|s| s.conversations.iter().map(|c| (c.id.as_str(), c)).collect())
        .unwrap_or_default();
    let empty_parents = HashMap::new();
    let parents = summary.as_ref().map(|s| &s.parents).unwrap_or(&empty_parents);
    let mut known_ids = by_summary
        .keys()
        .copied()
        .chain(brain.keys().map(String::as_str))
        .chain(inputs.prompts.iter().flat_map(|p| p.keys().map(String::as_str)))
        .chain(seen.keys().map(String::as_str))
        .peekable();
    let has_agy = has_snapshots || known_ids.peek().is_some();
    let ids: BTreeSet<&str> = known_ids.filter(|id| id.starts_with(prefix)).collect();
    let exact = ids.contains(prefix);
    for id in ids.into_iter().filter(|id| !exact || *id == prefix) {
        if matches.contains_key(id) {
            continue;
        }
        let row = if let Some(c) = by_summary.get(id) {
            summary_row(c, parents, &inputs)
        } else if let Some(path) = brain.get(id) {
            transcript_row(id, path.clone(), &inputs)
        } else {
            deleted_row(id, inputs.prompt_facts(id), seen.get(id), dir.locate_transcript(id))
        };
        matches.insert(id.to_string(), row);
    }
    Ok((has_agy, matches.into_values().collect()))
}

/// Decision 40: an agy root with none of the places agy keeps a conversation in — no summary
/// database (nor its `-wal`), no `history.jsonl`, no folder under `brain/`, nothing in
/// `conversations/` or `annotations/` — is no root, whatever else it has (`presence/`, `cache/`
/// and the like hold nothing of a conversation). A place that cannot be looked at counts as one
/// that has something: reading it is what says what is wrong.
fn holds_no_records(dir: &AgyDir) -> bool {
    let absent = |path: &Path| path.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let empty = |path: &Path, folders_only: bool| match std::fs::read_dir(path) {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(entries) => !entries.into_iter().any(|entry| {
            let Ok(entry) = entry else { return true };
            !entry.file_name().to_string_lossy().starts_with('.') && (!folders_only || entry.file_type().is_ok_and(|t| t.is_dir()))
        }),
    };
    let summary = dir.summary_db();
    let mut wal = summary.clone().into_os_string();
    wal.push("-wal");
    absent(&summary)
        && absent(Path::new(&wal))
        && absent(&dir.history_file())
        && empty(&dir.brain_dir(), true)
        && empty(&dir.conversations_dir(), false)
        && empty(&dir.annotations_dir(), false)
}

fn read_summary_db(path: &Path) -> Result<SummaryRead> {
    if !path.is_file() {
        return Err(anyhow!("no summary database at {}", path.display()));
    }
    let conn = store::open(path)?;
    store::read_summaries(&conn)?.ok_or_else(|| anyhow!("{} has no conversation_summaries table", path.display()))
}

struct Built {
    rows: Vec<SessionSummary>,
    titles_unread: HashSet<String>,
    conversations: usize,
    history_only: usize,
}

fn rows_from_summaries(read: SummaryRead, inputs: &Inputs) -> Built {
    let mut rows = Vec::with_capacity(read.conversations.len());
    for c in &read.conversations {
        rows.push(summary_row(c, &read.parents, inputs));
    }
    let titles_unread = match inputs.annotations {
        Some(_) => HashSet::new(),
        None => read.conversations.iter().filter(|c| non_empty(&c.title).is_none()).map(|c| c.id.clone()).collect(),
    };
    let in_db: HashSet<&str> = read.conversations.iter().map(|c| c.id.as_str()).collect();
    let history_only = add_deleted_rows(&mut rows, inputs, |id| !in_db.contains(id));
    relate(&mut rows, inputs.dir);
    Built { rows, titles_unread, conversations: read.conversations.len(), history_only }
}

/// A conversation of the summary database as far as it and the side files tell (its log is read
/// after, `read_logs`).
fn summary_row(c: &SummaryRow, parents: &HashMap<String, String>, inputs: &Inputs) -> SessionSummary {
    let prompts = inputs.prompt_facts(&c.id);
    let transcript_path = inputs.dir.locate_transcript(&c.id);
    let has_conv_db = inputs.dir.has_conv_db(&c.id);
    let parent_id = non_empty(&c.parent_conversation_id)
        .or_else(|| parents.get(&c.id).cloned())
        .or_else(|| c.raw.parent_id.clone());

    let db_title = non_empty(&c.title);
    let ann_title = match db_title {
        Some(_) => None,
        None => inputs.annotation_title(&c.id),
    };
    let annotated_title = ann_title.is_some();
    let title = db_title.or(ann_title);

    // without a log: history.jsonl's lines with this id are the follow-ups only (agy writes the
    // first prompt without one), so a known first prompt (`preview`) is counted on top (C11)
    let first_known = u32::from(non_empty(&c.preview).is_some());
    let user_msg_count = inputs.ledger.get(&c.id).map(|l| l.user_msg_count).unwrap_or(0).max(prompts.count + first_known);

    let first_prompt = non_empty(&c.preview).or(prompts.first).unwrap_or_default();
    let started_at = c.raw.created_ms.or(c.last_user_input_ms).or(c.last_modified_ms).or(prompts.first_at);
    let updated_at = c
        .last_modified_ms
        .or(c.last_user_input_ms)
        .or(c.raw.created_ms)
        .or_else(|| transcript_path.as_deref().and_then(file_mtime_ms))
        .or_else(|| file_mtime_ms(&inputs.dir.brain_session_dir(&c.id)))
        .unwrap_or(0);

    let primary_ws = c.workspaces.first().cloned();
    let session = AgySession {
        snapshot: None,
        status: non_empty(&c.status),
        agent_name: non_empty(&c.agent_name),
        agent_role: c.raw.agent_role.clone(),
        project_id: non_empty(&c.project_id),
        parent_id,
        nesting_depth: c.nesting_depth,
        group_id: non_empty(&c.group_id),
        killed: c.killed,
        not_fully_idle: c.not_fully_idle,
        step_count: c.step_count,
        has_conv_db,
        transcript_path: transcript_path.clone(),
        workspaces: c.workspaces.clone(),
        input_history: prompts.any,
        annotated_title,
        facts_from: AgySource::SummaryDb,
        resume_blocker: None,
    };
    let mut s = SessionSummary::agy(&c.id, primary_ws.as_deref(), session);
    s.title = title;
    s.first_prompt = first_prompt;
    s.last_prompt = prompts.last;
    s.user_msg_count = user_msg_count;
    s.started_at = started_at;
    s.updated_at = updated_at;
    s.cwd = primary_ws;
    s.git_branch = c.raw.git_branch.clone();
    s.file_path = transcript_path;
    s
}

/// Add deleted / history-only rows for every ID in `ledger` (already scoped to the current root)
/// OR `history.jsonl` passing `wanted`.
/// Decision 14: conversations seen by ASM (in `usage-ledger-agy.sqlite`) stay visible after disappearing
/// from `conversation_summaries.db`, even when `history.jsonl` has no follow-up lines for them.
fn add_deleted_rows(rows: &mut Vec<SessionSummary>, inputs: &Inputs, wanted: impl Fn(&str) -> bool) -> usize {
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for id in inputs.ledger.keys() {
        if wanted(id) {
            ids.insert(id.as_str());
        }
    }
    if let Some(prompts) = &inputs.prompts {
        for id in prompts.keys() {
            if wanted(id) {
                ids.insert(id.as_str());
            }
        }
    }
    let count = ids.len();
    for id in ids {
        rows.push(deleted_row(id, inputs.prompt_facts(id), inputs.ledger.get(id), inputs.dir.locate_transcript(id)));
    }
    count
}

/// A conversation agy no longer lists: what ASM's ledger and `history.jsonl` keep of it, and its
/// log when agy left that behind (C8).
fn deleted_row(id: &str, prompts: PromptFacts, ledger: Option<&LedgerConversation>, transcript: Option<PathBuf>) -> SessionSummary {
    let mut session = ledger.map(|l| l.facts.clone()).unwrap_or_default();
    session.facts_from = match ledger {
        Some(_) => AgySource::Ledger,
        None => AgySource::History,
    };
    session.status = None;
    session.not_fully_idle = false;
    session.has_conv_db = false;
    session.transcript_path = transcript.clone();
    session.input_history = prompts.any;
    session.resume_blocker = Some(ResumeBlocker::Deleted);

    let project_path = ledger.and_then(|l| l.project_path.as_deref()).or(prompts.workspace.as_deref());
    let mut s = SessionSummary::agy(id, project_path, session);
    s.origin = Origin::History;
    s.title = ledger.and_then(|l| l.title.clone());
    s.first_prompt = ledger
        .map(|l| l.first_prompt.clone())
        .filter(|p| !p.is_empty())
        .or(prompts.first)
        .unwrap_or_default();
    s.last_prompt = prompts.last;
    s.user_msg_count = ledger.map(|l| l.user_msg_count).unwrap_or(0).max(prompts.count);
    s.started_at = ledger.and_then(|l| l.started_at).or(prompts.first_at);
    s.updated_at = ledger
        .map(|l| l.updated_at)
        .into_iter()
        .chain(prompts.last_at)
        .max()
        .unwrap_or(0);
    s.cwd = ledger.and_then(|l| l.cwd.clone()).or(prompts.workspace);
    if let Some(l) = ledger {
        s.git_branch = l.git_branch.clone();
        s.models = l.model.iter().cloned().collect();
    }
    s.file_path = transcript;
    s
}

/// Degraded mode when `conversation_summaries.db` is missing or unreadable: discover new
/// conversations from `brain/<id>/.system_generated/logs/transcript[_full].jsonl`, and add any
/// unseen ledger/history entries, without touching existing indexed rows. The originals of the
/// index's favorites are read too (as Codex's degraded read does): a favorite taken out in this
/// scan is its original again, not gone (F1).
fn rows_from_transcripts(inputs: &Inputs) -> Built {
    let found = inputs.dir.brain_transcripts();
    let total = found.len();
    let mut rows = Vec::new();
    let mut on_disk: HashSet<String> = HashSet::new();
    let unseen = |id: &str| inputs.stored.get(id).is_none_or(|row| row.session.snapshot.is_some());
    for (id, path) in found {
        on_disk.insert(id.clone());
        if !unseen(&id) {
            continue;
        }
        rows.push(transcript_row(&id, path, inputs));
    }
    let titles_unread = match inputs.annotations {
        Some(_) => HashSet::new(),
        None => rows.iter().map(|s| s.id.native().to_string()).collect(),
    };
    let history_only = add_deleted_rows(&mut rows, inputs, |id| !on_disk.contains(id) && unseen(id));
    relate(&mut rows, inputs.dir);
    Built { rows, titles_unread, conversations: total, history_only }
}

fn transcript_row(id: &str, path: PathBuf, inputs: &Inputs) -> SessionSummary {
    let prompts = inputs.prompt_facts(id);
    let ledger = inputs.ledger.get(id);
    let ann = inputs.annotation_title(id);
    let annotated_title = ann.is_some();
    let title = ann.or_else(|| ledger.and_then(|l| l.title.clone()));
    let project_path = ledger.and_then(|l| l.project_path.clone()).or_else(|| prompts.workspace.clone());
    let cwd = ledger.and_then(|l| l.cwd.clone()).or(prompts.workspace);
    let workspaces = ledger.map(|l| l.facts.workspaces.clone()).filter(|w| !w.is_empty()).unwrap_or_else(|| cwd.iter().cloned().collect());
    let user_msg_count = ledger.map(|l| l.user_msg_count).unwrap_or(0).max(prompts.count);
    let session = AgySession {
        snapshot: None,
        status: None,
        agent_name: ledger.and_then(|l| l.facts.agent_name.clone()),
        agent_role: ledger.and_then(|l| l.facts.agent_role.clone()),
        project_id: ledger.and_then(|l| l.facts.project_id.clone()),
        parent_id: ledger.and_then(|l| l.facts.parent_id.clone()),
        nesting_depth: ledger.map(|l| l.facts.nesting_depth).unwrap_or(0),
        group_id: ledger.and_then(|l| l.facts.group_id.clone()),
        killed: false,
        not_fully_idle: false,
        step_count: ledger.map(|l| l.facts.step_count).unwrap_or(0),
        has_conv_db: inputs.dir.has_conv_db(id),
        transcript_path: Some(path.clone()),
        workspaces,
        input_history: prompts.any,
        annotated_title,
        facts_from: AgySource::Transcript,
        resume_blocker: None,
    };
    let mut s = SessionSummary::agy(id, project_path.as_deref(), session);
    s.title = title;
    s.first_prompt = ledger
        .map(|l| l.first_prompt.clone())
        .filter(|p| !p.is_empty())
        .or(prompts.first)
        .unwrap_or_default();
    s.last_prompt = prompts.last;
    s.user_msg_count = user_msg_count;
    s.started_at = ledger.and_then(|l| l.started_at).or(prompts.first_at);
    s.updated_at = prompts
        .last_at
        .into_iter()
        .chain(ledger.map(|l| l.updated_at))
        .chain(file_mtime_ms(&path))
        .max()
        .unwrap_or(0);
    s.cwd = cwd;
    s.git_branch = ledger.and_then(|l| l.git_branch.clone());
    s.file_path = Some(path);
    s
}

/// What `read_logs` read.
#[derive(Default)]
struct LogPass {
    updates: HashMap<String, LogUpdate>,
    full: usize,
    appended: usize,
    rows: usize,
}

/// Read each row's log as far as it changed since the index's mark, and set the row's facts that
/// come from it (before its fingerprint is taken). A row without a log any more loses its rows.
/// A log that cannot be read now keeps the facts and rows the index has of it.
fn read_logs(rows: &mut [SessionSummary], marks: &HashMap<String, LogMark>) -> LogPass {
    let mut pass = LogPass::default();
    for s in rows.iter_mut() {
        let id = s.id.native().to_string();
        let stored = marks.get(&id);
        let Some(path) = s.agy.as_ref().and_then(|a| a.transcript_path.clone()) else {
            if stored.is_some() {
                pass.updates.insert(id, LogUpdate::Clear);
            }
            continue;
        };
        match agy_transcript::read(&path, stored, &id) {
            Ok(read) => {
                read.facts.apply_to(s);
                s.file_size = Some(read.size);
                pass.full += usize::from(read.full());
                pass.appended += usize::from(read.appended());
                pass.rows += read.rows();
                if let Some(update) = read.update {
                    pass.updates.insert(id, update);
                }
            }
            Err(_) => match stored {
                Some(mark) => {
                    mark.carry.facts.apply_to(s);
                    s.file_size = Some(mark.size);
                }
                None => s.file_size = std::fs::metadata(&path).ok().map(|m| m.len()),
            },
        }
    }
    pass
}

/// Compute subagent counts and scan-time `resume_blocker` across rows using the same check as
/// `Locator::resumable` and `session::agy_resume_command`.
fn relate(rows: &mut [SessionSummary], dir: &AgyDir) {
    let mut children: HashMap<String, u32> = HashMap::new();
    for s in rows.iter() {
        if let Some(parent) = s.agy.as_ref().and_then(|a| a.parent_id.as_ref()) {
            *children.entry(parent.clone()).or_default() += 1;
        }
    }
    for s in rows.iter_mut() {
        s.subagent_count = children.get(s.id.native()).copied().unwrap_or(0);
        let carrier = s.locator().carrier;
        if let Some(agy) = s.agy.as_mut() {
            agy.resume_blocker = None;
            agy.resume_blocker = agy_resume_blocker_of(carrier, &s.id, agy, Some(dir));
        }
    }
}

/// Write what `prepare` read inside the scan's write transaction.
pub(super) fn write(db: &Db, p: Prepared, emit: &mut dyn FnMut(ScanEvent)) -> Result<AgyScanReport> {
    let started = Instant::now();
    let read = p.read;
    let mut report = write_rows(db, p, emit)?;
    report.read = read;
    report.write = started.elapsed();
    report.elapsed = report.read + report.write;
    Ok(report)
}

fn write_rows(db: &Db, p: Prepared, emit: &mut dyn FnMut(ScanEvent)) -> Result<AgyScanReport> {
    let mut report = p.report;
    let favorites_unread = matches!(p.favorites_scan, FavoritesScan::Unread { .. });
    let Some(counts) = p.counts else {
        if settle_rebuild(db, p.root.as_deref(), favorites_unread)? {
            db.drop_empty_projects()?;
        }
        return Ok(report);
    };
    if agy_version(db)? != counts.index {
        report.superseded = true;
        return Ok(report);
    }
    let reset = settle_rebuild(db, p.root.as_deref(), favorites_unread)?;
    let current = db.agy_rows()?;
    let mut projects = ProjectResolver::default();
    let mut ledger_rows = Vec::new();
    let mut listed: HashSet<String> = HashSet::new();
    let source_root = p.root.clone().unwrap_or_default();
    let mut usage = UsageInput {
        ledger: p.usage_ledger,
        ledger_parents: p.ledger.iter().map(|(id, l)| (id.clone(), l.facts.parent_id.clone())).collect(),
        ..Default::default()
    };
    for mut s in p.rows {
        let id = s.id.native().to_string();
        listed.insert(id.clone());
        let now = current.get(&id);
        let had_snapshot = now.is_some_and(|c| c.session.snapshot.is_some());
        if p.only_new && now.is_some() && !had_snapshot && !s.favorite {
            continue;
        }
        let project = match s.project_path.take() {
            Some(path) => Some(projects.resolve(db, &path)?),
            None => None,
        };
        s.project_key = project.clone().unwrap_or_else(|| UNKNOWN_PROJECT.to_string());
        s.project_path = project;
        // a favorite whose folder could not be listed stays as the index has it
        if !(had_snapshot && p.favorites_scan.retains(&id)) {
            let fp = fingerprint(&s)?;
            if now.is_none_or(|c| c.fingerprint != fp) {
                let project_id = db.codex_project(s.project_path.as_deref())?;
                db.upsert_agy_session(&s, project_id, &fp)?;
                report.written += 1;
                // its usage columns are summed again (`upsert_session` writes its context), and
                // the row is sent then, once (`agy_usage::write`)
                usage.written.insert(id.clone());
            }
            if let Some(update) = p.logs.get(&id) {
                agy_transcript::apply(db, &s.id, update)?;
                usage.reads.extend_from_slice(update.calls());
            }
            // a favorite's original is read on from its own mark while agy has it
            if s.favorite {
                match (p.favorite_originals.contains_key(&id), p.original_logs.get(&id)) {
                    (true, None) => {}
                    (true, Some(update)) => {
                        agy_transcript::set_original_mark(db, &s.id, update.mark())?;
                        usage.reads.extend_from_slice(update.calls());
                    }
                    (false, _) => agy_transcript::set_original_mark(db, &s.id, None)?,
                }
            }
        }
        // the ledger records what agy has: a favorite's original, as this scan read it (the row is
        // the copy's), unless agy was read in part and the index has the conversation already (as
        // its other rows then). Only a full read of agy's root records anything (`counts.ledger`).
        let observed = match s.favorite {
            true => p.favorite_originals.get(&id),
            false => Some(&s),
        };
        let observed = observed.filter(|_| !(p.only_new && now.is_some()));
        let Some(observed) = observed.filter(|o| o.agy.as_ref().is_some_and(|a| matches!(a.facts_from, AgySource::SummaryDb | AgySource::Transcript))) else { continue };
        let mut kept = ledger_row(observed, source_root.clone());
        if s.favorite {
            kept.project_path = kept.project_path.as_deref().map(|path| projects.resolve(db, path)).transpose()?;
        }
        if let Some(had) = p.ledger.get(&id).filter(|_| p.titles_unread.contains(&id)) {
            kept.title = had.title.clone();
            kept.facts.annotated_title = had.facts.annotated_title;
        }
        if p.ledger.get(&id) != Some(&kept) {
            ledger_rows.push(kept);
        }
    }
    let scanned_favorites = !matches!(p.favorites_scan, FavoritesScan::Unconfigured);
    if p.authoritative || scanned_favorites {
        let mut gone: Vec<&String> = current.iter()
            .filter(|(id, row)| !listed.contains(*id) && match row.session.snapshot.is_some() {
                true => scanned_favorites && !p.favorites_scan.retains(id),
                false => p.authoritative,
            })
            .map(|(id, _)| id).collect();
        gone.sort();
        for id in gone {
            // the conversation its calls counted under is summed again without them
            usage.written.extend(db.agy_usage_owner_of(id)?);
            db.delete_session(&SessionId::agy(id.as_str()))?;
            report.removed += 1;
        }
    }
    db.drop_agy_original_marks_of_non_favorites()?;
    report.usage = agy_usage::write(db, usage, emit)?;
    if report.written + report.removed > 0 || reset {
        db.drop_empty_projects()?;
    }
    db.set_meta(AGY_VERSION, &(counts.index + 1).to_string())?;
    if let Some(read_before) = counts.ledger {
        match db.record_agy_conversations(&ledger_rows, read_before) {
            Ok(recorded) => report.ledger_superseded = !recorded,
            Err(e) if is_busy(&e) => report.ledger_locked = true,
            Err(e) => return Err(e),
        }
    }
    Ok(report)
}

/// After `Db::clear_all` the index has kept its agy rows and the root they came from. A scan of
/// that root goes on from them; one that cannot reach a root keeps them; a scan of another root
/// drops them, except the favorites when their folder cannot be listed.
fn settle_rebuild(db: &Db, root: Option<&str>, keep_snapshots: bool) -> Result<bool> {
    let Some(before) = db.meta(AGY_ROOT_BEFORE_REBUILD)? else { return Ok(false) };
    db.delete_meta(AGY_ROOT_BEFORE_REBUILD)?;
    match root {
        Some(root) if root != before && keep_snapshots => Ok(db.delete_agy_original_rows()? > 0),
        Some(root) if root != before => Ok(db.delete_agy_rows()? > 0),
        Some(_) => Ok(false),
        None => {
            db.set_meta(&root_key(Provider::Agy), &before)?;
            Ok(false)
        }
    }
}

fn ledger_row(s: &SessionSummary, source_root: String) -> LedgerConversation {
    LedgerConversation {
        source_root,
        id: s.id.native().to_string(),
        project_path: s.project_path.clone(),
        cwd: s.cwd.clone(),
        title: s.title.clone(),
        first_prompt: s.first_prompt.clone(),
        started_at: s.started_at,
        updated_at: s.updated_at,
        model: s.models.iter().next().cloned(),
        git_branch: s.git_branch.clone(),
        user_msg_count: s.user_msg_count,
        facts: s.agy.clone().unwrap_or_default(),
    }
}

fn fingerprint(s: &SessionSummary) -> Result<String> {
    let json = serde_json::to_vec(s)?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in json {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Ok(format!("{hash:016x}"))
}

#[derive(Default)]
struct ProjectResolver {
    cache: HashMap<String, String>,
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
        let Some(real) = std::fs::canonicalize(path).ok().map(|p| p.to_string_lossy().into_owned()) else {
            return Ok(path.to_string());
        };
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

fn file_mtime_ms(path: &Path) -> Option<i64> {
    let mtime = std::fs::metadata(path).ok()?.modified().ok()?;
    let ms = i64::try_from(mtime.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()?;
    crate::agy::date_ms(ms)
}

fn non_empty(value: &Option<String>) -> Option<String> {
    value.as_ref().filter(|v| !v.trim().is_empty()).cloned()
}

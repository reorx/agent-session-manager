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
//!   from `history.jsonl` do not get rows.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Result, anyhow};

use super::db::{AGY_ROOT_BEFORE_REBUILD, AGY_VERSION, AgyStored, AgyTranscriptCache, Db, ListFilter, is_busy};
use super::indexer::{ScanEvent, emit_session, root_key};
use crate::agy::AgyDir;
use crate::agy::ledger::LedgerConversation;
use crate::agy::side::{Prompt, count_user_inputs, read_annotations, read_history};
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
    /// No agy root directory: nothing read, ledger not opened, no row changed.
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
    /// Transcript files actually opened and scanned for `USER_INPUT` prompt counts (unchanged files are skipped).
    pub transcripts_counted: usize,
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
        self.written + self.removed > 0
    }
}

#[derive(Clone, Copy)]
struct Counts {
    index: i64,
    ledger: Option<i64>,
}

pub(super) struct Prepared {
    report: AgyScanReport,
    read: Duration,
    counts: Option<Counts>,
    root: Option<String>,
    rows: Vec<SessionSummary>,
    transcript_caches: HashMap<String, AgyTranscriptCache>,
    /// Rows whose title was preserved because `annotations/` could not be read: ledger keeps its own.
    titles_unread: HashSet<String>,
    authoritative: bool,
    only_new: bool,
    ledger: HashMap<String, LedgerConversation>,
}

impl Prepared {
    fn nothing_read(root: Option<String>, state: AgyState, started: Instant) -> Prepared {
        Prepared {
            report: AgyScanReport { state, ..Default::default() },
            read: started.elapsed(),
            counts: None,
            root,
            rows: Vec::new(),
            transcript_caches: HashMap::new(),
            titles_unread: HashSet::new(),
            authoritative: false,
            only_new: false,
            ledger: HashMap::new(),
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

/// Read agy's local data (outside the write transaction).
pub(super) fn prepare(dir: &AgyDir, db: &Db, root: std::result::Result<String, String>) -> Result<Prepared> {
    let started = Instant::now();
    let root = match root {
        Ok(root) => root,
        Err(why) => return Ok(Prepared::nothing_read(None, AgyState::Unreachable(why), started)),
    };
    if !dir.root().is_dir() {
        return Ok(Prepared::nothing_read(Some(root), AgyState::NoRoot, started));
    }
    let index_version = agy_version(db)?;
    let other_home = db.meta(AGY_ROOT_BEFORE_REBUILD)?.is_some_and(|before| before != root);
    let ledger_count = match db.agy_ledger_observed() {
        Err(e) if is_busy(&e) => return Ok(Prepared::nothing_read(Some(root), AgyState::Locked, started)),
        result => result?,
    };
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
            transcripts_counted: built.transcripts_counted,
            ..Default::default()
        },
        read: started.elapsed(),
        counts: Some(counts),
        root: Some(root),
        rows: built.rows,
        transcript_caches: built.transcript_caches,
        titles_unread: built.titles_unread,
        authoritative,
        only_new,
        ledger,
    })
}

fn agy_version(db: &Db) -> Result<i64> {
    Ok(db.meta(AGY_VERSION)?.and_then(|v| v.parse().ok()).unwrap_or(0))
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
    transcript_caches: HashMap<String, AgyTranscriptCache>,
    titles_unread: HashSet<String>,
    conversations: usize,
    history_only: usize,
    transcripts_counted: usize,
}

fn rows_from_summaries(read: SummaryRead, inputs: &Inputs) -> Built {
    let mut rows = Vec::with_capacity(read.conversations.len());
    let mut transcript_caches = HashMap::new();
    let mut transcripts_counted = 0usize;
    for c in &read.conversations {
        let (row, cache) = summary_row(c, &read.parents, inputs, &mut transcripts_counted);
        if let Some(cache) = cache {
            transcript_caches.insert(c.id.clone(), cache);
        }
        rows.push(row);
    }
    let titles_unread = match inputs.annotations {
        Some(_) => HashSet::new(),
        None => read.conversations.iter().filter(|c| non_empty(&c.title).is_none()).map(|c| c.id.clone()).collect(),
    };
    let in_db: HashSet<&str> = read.conversations.iter().map(|c| c.id.as_str()).collect();
    let history_only = add_deleted_rows(&mut rows, inputs, |id| !in_db.contains(id));
    relate(&mut rows, inputs.dir);
    Built {
        rows,
        transcript_caches,
        titles_unread,
        conversations: read.conversations.len(),
        history_only,
        transcripts_counted,
    }
}

fn resolve_transcript_prompts(
    id: &str,
    path: &Path,
    stored: &HashMap<String, AgyStored>,
    counted: &mut usize,
) -> (Option<u32>, Option<AgyTranscriptCache>, Option<u64>) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (None, None, None);
    };
    let size = meta.len();
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok());
    if let Some(mtime_ns) = mtime_ns {
        if let Some(cached) = stored.get(id).and_then(|s| s.transcript.as_ref()) {
            if cached.path == path && cached.size == size && cached.mtime_ns == mtime_ns {
                return (Some(cached.prompts), Some(cached.clone()), Some(size));
            }
        }
    }
    match count_user_inputs(path) {
        Ok(prompts) => {
            *counted += 1;
            let cache = mtime_ns.map(|mtime_ns| AgyTranscriptCache {
                path: path.to_path_buf(),
                size,
                mtime_ns,
                prompts,
            });
            (Some(prompts), cache, Some(size))
        }
        Err(_) => (None, None, Some(size)),
    }
}

fn summary_row(
    c: &SummaryRow,
    parents: &HashMap<String, String>,
    inputs: &Inputs,
    transcripts_counted: &mut usize,
) -> (SessionSummary, Option<AgyTranscriptCache>) {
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

    let (transcript_prompts, transcript_cache, file_size) = match transcript_path.as_deref() {
        Some(path) => resolve_transcript_prompts(&c.id, path, inputs.stored, transcripts_counted),
        None => (None, None, None),
    };
    // without a log: history.jsonl's lines with this id are the follow-ups only (agy writes the
    // first prompt without one), so a known first prompt (`preview`) is counted on top (C11)
    let first_known = u32::from(non_empty(&c.preview).is_some());
    let user_msg_count = transcript_prompts.unwrap_or_else(|| {
        inputs
            .ledger
            .get(&c.id)
            .map(|l| l.user_msg_count)
            .unwrap_or(0)
            .max(prompts.count + first_known)
    });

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
    s.file_size = file_size;
    s.file_path = transcript_path;
    (s, transcript_cache)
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
        rows.push(deleted_row(id, inputs.prompt_facts(id), inputs.ledger.get(id)));
    }
    count
}

fn deleted_row(id: &str, prompts: PromptFacts, ledger: Option<&LedgerConversation>) -> SessionSummary {
    let mut session = ledger.map(|l| l.facts.clone()).unwrap_or_default();
    session.facts_from = match ledger {
        Some(_) => AgySource::Ledger,
        None => AgySource::History,
    };
    session.status = None;
    session.not_fully_idle = false;
    session.has_conv_db = false;
    session.transcript_path = None;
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
    s
}

/// Degraded mode when `conversation_summaries.db` is missing or unreadable: discover new
/// conversations from `brain/<id>/.system_generated/logs/transcript[_full].jsonl`, and add any
/// unseen ledger/history entries, without touching existing indexed rows.
fn rows_from_transcripts(inputs: &Inputs) -> Built {
    let found = inputs.dir.brain_transcripts();
    let total = found.len();
    let mut rows = Vec::new();
    let mut transcript_caches = HashMap::new();
    let mut transcripts_counted = 0usize;
    let mut on_disk: HashSet<String> = HashSet::new();
    for (id, path) in found {
        on_disk.insert(id.clone());
        if inputs.stored.contains_key(&id) {
            continue;
        }
        let (row, cache) = transcript_row(&id, path, inputs, &mut transcripts_counted);
        if let Some(cache) = cache {
            transcript_caches.insert(id.clone(), cache);
        }
        rows.push(row);
    }
    let titles_unread = match inputs.annotations {
        Some(_) => HashSet::new(),
        None => rows.iter().map(|s| s.id.native().to_string()).collect(),
    };
    let history_only = add_deleted_rows(&mut rows, inputs, |id| !on_disk.contains(id) && !inputs.stored.contains_key(id));
    relate(&mut rows, inputs.dir);
    Built {
        rows,
        transcript_caches,
        titles_unread,
        conversations: total,
        history_only,
        transcripts_counted,
    }
}

fn transcript_row(
    id: &str,
    path: PathBuf,
    inputs: &Inputs,
    transcripts_counted: &mut usize,
) -> (SessionSummary, Option<AgyTranscriptCache>) {
    let prompts = inputs.prompt_facts(id);
    let ledger = inputs.ledger.get(id);
    let ann = inputs.annotation_title(id);
    let annotated_title = ann.is_some();
    let title = ann.or_else(|| ledger.and_then(|l| l.title.clone()));
    let project_path = ledger.and_then(|l| l.project_path.clone()).or_else(|| prompts.workspace.clone());
    let cwd = ledger.and_then(|l| l.cwd.clone()).or(prompts.workspace);
    let workspaces = ledger.map(|l| l.facts.workspaces.clone()).filter(|w| !w.is_empty()).unwrap_or_else(|| cwd.iter().cloned().collect());
    let (transcript_prompts, transcript_cache, file_size) =
        resolve_transcript_prompts(id, &path, inputs.stored, transcripts_counted);
    let user_msg_count = transcript_prompts.unwrap_or_else(|| ledger.map(|l| l.user_msg_count).unwrap_or(0).max(prompts.count));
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
    s.file_size = file_size;
    s.file_path = Some(path);
    (s, transcript_cache)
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
    let Some(counts) = p.counts else {
        if settle_rebuild(db, p.root.as_deref())? {
            db.drop_empty_projects()?;
        }
        return Ok(report);
    };
    if agy_version(db)? != counts.index {
        report.superseded = true;
        return Ok(report);
    }
    let reset = settle_rebuild(db, p.root.as_deref())?;
    let current = db.agy_rows()?;
    let mut projects = ProjectResolver::default();
    let mut ledger_rows = Vec::new();
    let mut listed: HashSet<String> = HashSet::new();
    let source_root = p.root.clone().unwrap_or_default();
    for mut s in p.rows {
        let id = s.id.native().to_string();
        listed.insert(id.clone());
        let now = current.get(&id);
        if p.only_new && now.is_some() {
            continue;
        }
        let project = match s.project_path.take() {
            Some(path) => Some(projects.resolve(db, &path)?),
            None => None,
        };
        s.project_key = project.clone().unwrap_or_else(|| UNKNOWN_PROJECT.to_string());
        s.project_path = project;
        let fp = fingerprint(&s)?;
        let cache = p.transcript_caches.get(&id);
        if now.is_none_or(|c| c.fingerprint != fp) {
            let project_id = db.codex_project(s.project_path.as_deref())?;
            db.upsert_agy_session(&s, project_id, &fp, cache)?;
            emit_session(db, &s.id, emit)?;
            report.written += 1;
        } else if now.is_some_and(|c| c.transcript.as_ref() != cache) {
            db.update_agy_transcript_cache(&s.id, cache)?;
        }
        if s.agy.as_ref().is_some_and(|a| matches!(a.facts_from, AgySource::SummaryDb | AgySource::Transcript)) {
            let mut kept = ledger_row(&s, source_root.clone());
            if let Some(had) = p.ledger.get(&id).filter(|_| p.titles_unread.contains(&id)) {
                kept.title = had.title.clone();
                kept.facts.annotated_title = had.facts.annotated_title;
            }
            if p.ledger.get(&id) != Some(&kept) {
                ledger_rows.push(kept);
            }
        }
    }
    if p.authoritative {
        let mut gone: Vec<&String> = current.keys().filter(|id| !listed.contains(*id)).collect();
        gone.sort();
        for id in gone {
            db.delete_session(&SessionId::agy(id.as_str()))?;
            report.removed += 1;
        }
    }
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

fn settle_rebuild(db: &Db, root: Option<&str>) -> Result<bool> {
    let Some(before) = db.meta(AGY_ROOT_BEFORE_REBUILD)? else { return Ok(false) };
    db.delete_meta(AGY_ROOT_BEFORE_REBUILD)?;
    match root {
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

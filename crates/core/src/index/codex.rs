//! Codex threads in the index (plan `2026-11-23-codex-integration`, `sessions.md`). A scan reads
//! Codex's state database and side files before the write transaction (`prepare`), then writes
//! inside it (`write`):
//!
//! - every thread of the state database is a row, and so is every thread only `history.jsonl`
//!   still has (Codex deleted it; ASM's Codex ledger gives back what it knew of it);
//! - a row is rewritten only when what it was built from changed (`codex_threads.fingerprint`):
//!   a rename, new activity, the rollout compressed or archived (same row, new location);
//! - when the state database is locked, the scan leaves every Codex row as it is; when it is
//!   missing or unreadable, it adds the threads the index lacks from their rollouts' first lines
//!   and changes nothing else; only a scan that read it, and read `history.jsonl`, removes the
//!   rows of threads gone from both.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use rayon::prelude::*;

use super::db::{Db, is_busy};
use super::indexer::{ScanEvent, emit_session};
use crate::codex::CodexDir;
use crate::codex::ledger::LedgerThread;
use crate::codex::paths::RolloutFiles;
use crate::codex::rollout::{SessionMeta, read_session_meta, structured_parent};
use crate::codex::side::{Prompt, read_history, read_session_index};
use crate::codex::store::{self, StateRead, StateThread};
use crate::model::{CodexSource, CodexThread, Origin, ResumeBlocker, RolloutForm, SessionId, SessionSummary, UNKNOWN_PROJECT};

/// What a scan could make of Codex's state database.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CodexState {
    /// Read: the Codex rows are what Codex has.
    #[default]
    Read,
    /// No Codex home: nothing read, no row changed.
    NoRoot,
    /// Codex held it locked past the wait: no row changed; the next scan catches up.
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
    pub elapsed: Duration,
}

/// What `prepare` read, for `write`.
pub(super) struct Prepared {
    report: CodexScanReport,
    started: Instant,
    rows: Vec<SessionSummary>,
    /// Every Codex row of the index not among `rows` is removed.
    authoritative: bool,
    /// Only the rows the index lacks are written (a degraded read).
    only_new: bool,
    stored: HashMap<String, (String, CodexThread)>,
    ledger_ids: HashSet<String>,
}

/// Codex's files and ASM's records of them, read once per scan.
struct Inputs<'a> {
    dir: &'a CodexDir,
    prompts: HashMap<String, Vec<Prompt>>,
    names: HashMap<String, String>,
    /// The threads the history database has; `None` when it could not be read (the rows keep
    /// what they had).
    history_db: Option<HashSet<String>>,
    files: RolloutFiles,
    stored: &'a HashMap<String, (String, CodexThread)>,
    ledger: HashMap<String, LedgerThread>,
}

impl Inputs<'_> {
    fn in_history_db(&self, id: &str) -> bool {
        match &self.history_db {
            Some(ids) => ids.contains(id),
            None => self.stored.get(id).is_some_and(|(_, t)| t.in_history_db),
        }
    }
}

/// Read Codex's data (outside the write transaction).
pub(super) fn prepare(dir: &CodexDir, db: &Db) -> Result<Prepared> {
    let started = Instant::now();
    let stored = db.codex_rows()?;
    let mut p = Prepared {
        report: CodexScanReport::default(),
        started,
        rows: Vec::new(),
        authoritative: false,
        only_new: false,
        stored,
        ledger_ids: HashSet::new(),
    };
    if !dir.root().is_dir() {
        p.report.state = CodexState::NoRoot;
        return Ok(p);
    }
    let (db_dir, _) = dir.db_dir();
    let state = match read_state_db(&db_dir) {
        Err(e) if is_busy(&e) => {
            p.report.state = CodexState::Locked;
            return Ok(p);
        }
        result => result,
    };
    let ledger = db.codex_ledger_threads()?;
    p.ledger_ids = ledger.keys().cloned().collect();
    let history = read_history(&dir.history_file());
    let history_read = history.is_ok();
    let inputs = Inputs {
        dir,
        prompts: history.unwrap_or_default(),
        names: read_session_index(&dir.session_index_file()).unwrap_or_default(),
        history_db: store::find_db(&db_dir, "thread_history").and_then(|path| store::open(&path).and_then(|c| store::history_threads(&c)).ok().flatten()),
        files: RolloutFiles::find(dir),
        stored: &p.stored,
        ledger,
    };
    let (rows, state, threads, history_only) = match state {
        Ok(state) => {
            let threads = state.threads.len();
            let (rows, history_only) = rows_from_state(state, &inputs);
            (rows, CodexState::Read, threads, history_only)
        }
        Err(e) => {
            let (rows, found, history_only) = rows_from_rollouts(&inputs);
            (rows, CodexState::Degraded(format!("{e:#}")), found, history_only)
        }
    };
    p.authoritative = state == CodexState::Read && history_read;
    p.only_new = state != CodexState::Read;
    p.report = CodexScanReport { state, threads, history_only, ..Default::default() };
    p.rows = rows;
    Ok(p)
}

/// The state database's threads, or why there are none to read.
fn read_state_db(db_dir: &Path) -> Result<StateRead> {
    let path = store::find_db(db_dir, "state").ok_or_else(|| anyhow!("no state database in {}", db_dir.display()))?;
    let conn = store::open(&path)?;
    store::read_state(&conn)?.ok_or_else(|| anyhow!("{} has no threads table", path.display()))
}

/// The rows of the state database's threads, then of the threads only `history.jsonl` has.
fn rows_from_state(state: StateRead, inputs: &Inputs) -> (Vec<SessionSummary>, usize) {
    let located: Vec<Option<(PathBuf, RolloutForm)>> =
        state.threads.iter().map(|t| inputs.files.locate(&t.id, t.rollout_path.as_deref().map(Path::new))).collect();
    let metas: Vec<Option<SessionMeta>> =
        state.threads.par_iter().zip(located.par_iter()).map(|(t, found)| meta_for(&t.id, found.as_ref(), inputs.stored)).collect();
    let parents: HashMap<&str, &str> = state.edges.iter().map(|(parent, child)| (child.as_str(), parent.as_str())).collect();
    let mut rows: Vec<SessionSummary> = state
        .threads
        .iter()
        .zip(located)
        .zip(metas)
        .map(|((t, found), meta)| state_row(t, found, meta.unwrap_or_default(), &state, &parents, inputs))
        .collect();
    let in_state: HashSet<String> = state.threads.iter().map(|t| t.id.clone()).collect();
    let mut history_only: Vec<&String> = inputs.prompts.keys().filter(|id| !in_state.contains(*id)).collect();
    history_only.sort();
    let count = history_only.len();
    rows.extend(history_only.into_iter().map(|id| history_row(id, &inputs.prompts[id], inputs.ledger.get(id), inputs.in_history_db(id))));
    relate(&mut rows, inputs);
    (rows, count)
}

/// The facts of a rollout's first line a state row uses (what it was forked from, and the raw
/// fields of a column an older Codex lacks): read again only when the rollout is not where the
/// last scan found it, else taken from the stored row.
fn meta_for(id: &str, found: Option<&(PathBuf, RolloutForm)>, stored: &HashMap<String, (String, CodexThread)>) -> Option<SessionMeta> {
    let (path, form) = found?;
    match stored.get(id) {
        Some((_, t)) if t.rollout.as_deref() == Some(path.as_path()) => Some(SessionMeta {
            source: t.source.clone(),
            originator: t.originator.clone(),
            thread_source: t.thread_source.clone(),
            parent_thread_id: t.parent_id.clone(),
            agent_nickname: t.agent_nickname.clone(),
            agent_role: t.agent_role.clone(),
            agent_path: t.agent_path.clone(),
            forked_from: t.forked_from.clone(),
            ..Default::default()
        }),
        // a rollout being written, or damaged, tells nothing
        _ => read_session_meta(path, *form).ok().flatten(),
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
    let thread = CodexThread {
        source,
        originator: pick("originator", &t.originator, meta.originator.clone()),
        thread_source: pick("thread_source", &t.thread_source, meta.thread_source.clone()),
        archived: t.archived,
        parent_id: parent,
        forked_from: meta.forked_from.clone(),
        rollout: found.as_ref().map(|(p, _)| p.clone()),
        rollout_form: found.as_ref().map(|(_, f)| *f),
        in_history_db: inputs.in_history_db(&t.id),
        input_history: inputs.prompts.contains_key(&t.id),
        resume_blocker: None,
        facts_from: CodexSource::State,
        model_provider: t.model_provider.clone(),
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
    let prompts = inputs.prompts.get(&t.id).map(Vec::as_slice).unwrap_or_default();
    let first_message = non_empty(&t.first_user_message);
    // the client's own title, when it set one other than the first message
    let client_title = non_empty(&t.title).filter(|title| Some(title) != first_message.as_ref());
    s.title = non_empty(&t.name).or_else(|| inputs.names.get(&t.id).cloned()).or(client_title);
    s.first_prompt = first_message.or_else(|| prompts.first().map(|p| p.text.clone())).unwrap_or_default();
    if s.title.is_none() && s.first_prompt.is_empty() {
        s.title = nickname;
    }
    s.last_prompt = prompts.last().map(|p| p.text.clone());
    s.user_msg_count = prompts.len() as u32;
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
    s.started_at = ledger.and_then(|l| l.started_at).or_else(|| prompts.first().map(|p| p.ts));
    s.updated_at = ledger.map(|l| l.updated_at).into_iter().chain(prompts.last().map(|p| p.ts)).max().unwrap_or(0);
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
fn rows_from_rollouts(inputs: &Inputs) -> (Vec<SessionSummary>, usize, usize) {
    let mut ids: Vec<&str> = inputs.files.ids().collect();
    ids.sort_unstable();
    let found = ids.len();
    let new: Vec<(&str, PathBuf, RolloutForm)> = ids
        .iter()
        .filter(|id| !inputs.stored.contains_key(**id))
        .filter_map(|id| inputs.files.get(id).map(|(path, form)| (*id, path, form)))
        .collect();
    let metas: Vec<Option<SessionMeta>> = new.par_iter().map(|(_, path, form)| read_session_meta(path, *form).ok().flatten()).collect();
    let mut rows: Vec<SessionSummary> =
        new.into_iter().zip(metas).map(|((id, path, form), meta)| rollout_row(id, path, form, meta.unwrap_or_default(), inputs)).collect();
    let on_disk: HashSet<&str> = ids.into_iter().collect();
    let mut history_only: Vec<&String> =
        inputs.prompts.keys().filter(|id| !on_disk.contains(id.as_str()) && !inputs.stored.contains_key(*id)).collect();
    history_only.sort();
    let count = history_only.len();
    rows.extend(history_only.into_iter().map(|id| history_row(id, &inputs.prompts[id], inputs.ledger.get(id), inputs.in_history_db(id))));
    relate(&mut rows, inputs);
    (rows, found, count)
}

fn rollout_row(id: &str, path: PathBuf, form: RolloutForm, meta: SessionMeta, inputs: &Inputs) -> SessionSummary {
    let file = std::fs::metadata(&path).ok();
    let thread = CodexThread {
        source: meta.source,
        originator: meta.originator,
        thread_source: meta.thread_source,
        archived: RolloutFiles::archived(inputs.dir, &path),
        parent_id: meta.parent_thread_id,
        forked_from: meta.forked_from,
        rollout: Some(path.clone()),
        rollout_form: Some(form),
        in_history_db: inputs.in_history_db(id),
        input_history: inputs.prompts.contains_key(id),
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
    let prompts = inputs.prompts.get(id).map(Vec::as_slice).unwrap_or_default();
    s.title = inputs.names.get(id).cloned();
    s.first_prompt = prompts.first().map(|p| p.text.clone()).unwrap_or_default();
    if s.title.is_none() && s.first_prompt.is_empty() {
        s.title = meta.agent_nickname;
    }
    s.last_prompt = prompts.last().map(|p| p.text.clone());
    s.user_msg_count = prompts.len() as u32;
    s.started_at = meta.created_ms;
    s.updated_at = file.as_ref().and_then(|m| m.modified().ok()).map(unix_ms).or(meta.created_ms).unwrap_or(0);
    s.cwd = non_empty(&meta.cwd);
    s.git_branch = meta.git_branch;
    s.cc_version = meta.cli_version;
    s.file_size = file.map(|m| m.len());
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
        None => inputs.stored.get(id).and_then(|(_, t)| t.forked_from.clone()),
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
    for (s, blocker) in rows.iter_mut().zip(blockers) {
        s.subagent_count = children.get(s.id.native()).copied().unwrap_or(0);
        if let Some(t) = s.codex.as_mut() {
            t.resume_blocker = blocker;
        }
    }
}

/// Write what `prepare` read (inside the scan's write transaction); hands out every row written.
pub(super) fn write(db: &Db, p: Prepared, emit: &mut dyn FnMut(ScanEvent)) -> Result<CodexScanReport> {
    let mut report = p.report;
    let mut projects = ProjectResolver::default();
    let mut ledger_rows = Vec::new();
    let mut listed: HashSet<String> = HashSet::new();
    for mut s in p.rows {
        let id = s.id.native().to_string();
        listed.insert(id.clone());
        if p.only_new && p.stored.contains_key(&id) {
            continue;
        }
        let project = match s.project_path.take() {
            Some(path) => Some(projects.resolve(db, &path)?),
            None => None,
        };
        s.project_key = project.clone().unwrap_or_else(|| UNKNOWN_PROJECT.to_string());
        s.project_path = project;
        let fingerprint = fingerprint(&s)?;
        let changed = p.stored.get(&id).is_none_or(|(stored, _)| *stored != fingerprint);
        if changed {
            let project_id = db.codex_project(s.project_path.as_deref())?;
            db.upsert_codex_session(&s, project_id, &fingerprint)?;
            emit_session(db, &s.id, emit)?;
            report.written += 1;
        }
        let seen = s.codex.as_ref().is_some_and(|t| matches!(t.facts_from, CodexSource::State | CodexSource::Rollout));
        if seen && (changed || !p.ledger_ids.contains(&id)) {
            ledger_rows.push(ledger_row(&s));
        }
    }
    if p.authoritative {
        let mut gone: Vec<&String> = p.stored.keys().filter(|id| !listed.contains(*id)).collect();
        gone.sort();
        for id in gone {
            db.delete_session(&SessionId::codex(id.as_str()))?;
            report.removed += 1;
        }
    }
    if report.written + report.removed > 0 {
        db.drop_empty_projects()?;
    }
    db.record_codex_threads(&ledger_rows)?;
    report.elapsed = p.started.elapsed();
    Ok(report)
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

fn unix_ms(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

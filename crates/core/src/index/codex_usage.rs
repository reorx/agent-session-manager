//! Codex usage in the index (plan `2026-11-23-codex-integration`, P3 `usage-cache.md`). A scan
//! reads each Codex row's rollout for its calls before the write transaction (`prepare`), from
//! where the last scan stopped when the file still starts with what was read, and writes them in
//! it (`write`), with the session each thread's usage counts under:
//!
//! - the calls go into `codex_calls` and, through `Db::transaction`, into ASM's Codex ledger after
//!   Claude's ledger and before the index commits; a ledger held locked fails the scan as busy (the
//!   index stays as it was and the next scan reads the same calls again), a damaged one is moved
//!   aside and filled again from the index;
//! - a rollout is read again from the start when it is new to the index, replaced by another file
//!   of the same form (a new inode), cut short, or rewritten in place (the same length, another
//!   time); it is read on when it grew, or when it was compressed or decompressed since (then all
//!   that was read is checked); one moved (archived) keeps its place; one that cannot be read now
//!   keeps what it had;
//! - a row with no rollout and no calls gets the calls the Codex ledger keeps of it (a thread
//!   Codex deleted, after a rebuild of the index);
//! - a subagent's usage counts under the session its records name (their `session_id`), else the
//!   one its thread's facts name, once ASM knows that session (it is a row, or the Codex ledger
//!   has it): `sessions.usage_owner`. Its row keeps its own totals; the owner's hold its calls too.
//!   When the subagent row disappears, the owner still counts its responses from the ledger.
//!   Every Codex row's token columns are summed by `Db::refresh_codex_usage` alone.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use rayon::prelude::*;
use rusqlite::{OptionalExtension, params};

use super::db::{Db, is_busy};
use super::indexer::{ScanEvent, emit_session};
use crate::codex::cache::{self, CacheCall};
use crate::codex::ledger::{self, LedgerThread, OwnerEdge, Record, Relation, UsageBatch, call_at};
use crate::codex::model_catalog::ModelCatalog;
use crate::codex::usage::{Carry, Check, ReadOut, Resume, UsageCheck, WindowUpdate, read_calls};
use crate::cost::codex_session_cost;
use crate::model::CodexTotals;
use crate::model::{CodexCall, Provider, RolloutForm, SessionId, SessionSummary};
use crate::usage::CodexSessionUsage;

/// What a scan did with Codex's usage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageScan {
    /// Rollouts read from the start, and read on from where the last scan stopped.
    pub full: usize,
    pub appended: usize,
    /// Calls those reads found.
    pub calls: usize,
    /// Rows whose calls came back from the Codex ledger (no rollout to read).
    pub restored: usize,
    /// Rows whose usage now counts under another session, or under itself again.
    pub regrouped: usize,
    /// Children without a row whose retained calls or owner changed in the index.
    pub retained_updated: usize,
    /// Effective context windows changed by the client's model catalog.
    pub context_updated: usize,
    /// Rollouts that could not be read now, and why: each keeps what it had.
    pub unread: Vec<(String, String)>,
}

impl UsageScan {
    pub fn changed(&self) -> bool {
        self.full + self.appended + self.restored + self.regrouped + self.retained_updated + self.context_updated > 0
    }
}

/// The file a rollout read read: its size, modification time and inode then.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Stamp {
    size: u64,
    mtime_ns: i64,
    inode: Option<u64>,
}

impl Stamp {
    fn of(path: &Path) -> std::io::Result<Stamp> {
        let m = std::fs::metadata(path)?;
        Ok(Stamp { size: m.len(), mtime_ns: m.mtime() * 1_000_000_000 + m.mtime_nsec(), inode: Some(m.ino()) })
    }
}

/// The index's record of how far a thread's rollout was read (`codex_rollouts`), less what only
/// reading on needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct RolloutMark {
    /// `None`: no rollout was read, the calls came from the Codex ledger.
    path: Option<PathBuf>,
    form: Option<RolloutForm>,
    stamp: Stamp,
    read_to: u64,
    claimed: Option<String>,
}

/// What a scan read of a thread's rollout.
pub(super) enum Outcome {
    /// As it was read; at `path` now (it may have been moved).
    Same { path: PathBuf, form: RolloutForm },
    Read { path: PathBuf, form: RolloutForm, stamp: Stamp, out: ReadOut },
    Unread(String),
}

/// What `prepare` read of Codex's usage, for `write`.
#[derive(Default)]
pub(super) struct UsagePlan {
    reads: Vec<(String, Outcome)>,
    /// The calls the Codex ledger keeps of rows with no rollout and none in the index.
    restore: Vec<(String, Vec<CodexCall>)>,
    catalog: ModelCatalog,
}

/// How to read a rollout, from the file as it is and as the last read found it.
fn plan(mark: Option<&RolloutMark>, form: RolloutForm, now: Stamp) -> Option<Option<Check>> {
    // `None`: nothing to read; `Some(None)`: from the start; `Some(Some(check))`: read on
    let Some(mark) = mark.filter(|m| m.path.is_some()) else { return Some(None) };
    let same_form = mark.form == Some(form);
    if same_form && mark.stamp == now {
        return None;
    }
    if same_form && mark.stamp.inode != now.inode {
        return Some(None);
    }
    match (mark.form, form) {
        (Some(RolloutForm::Plain), RolloutForm::Plain) if now.size < mark.read_to || now.size == mark.stamp.size => Some(None),
        (Some(RolloutForm::Plain), RolloutForm::Plain) => Some(Some(Check::Tail)),
        _ => Some(Some(Check::Prefix)),
    }
}

struct Target<'a> {
    id: &'a str,
    path: &'a Path,
    form: RolloutForm,
    state_model: Option<&'a str>,
}

/// Read the rollouts of `rows` (those `wanted`) as far as they need reading, and what the Codex
/// ledger keeps of the rows with neither a rollout nor calls (outside the write transaction).
pub(super) fn prepare(db: &Db, root: &Path, rows: &[SessionSummary], wanted: impl Fn(&str) -> bool) -> Result<UsagePlan> {
    let marks = db.codex_rollout_marks()?;
    let targets: Vec<Target> = rows
        .iter()
        .filter(|s| wanted(s.id.native()))
        .filter_map(|s| {
            let t = s.codex.as_ref()?;
            Some(Target { id: s.id.native(), path: t.rollout.as_deref()?, form: t.rollout_form?, state_model: s.models.iter().next().map(String::as_str) })
        })
        .collect();
    let stamps: Vec<std::io::Result<Stamp>> = targets.par_iter().map(|t| Stamp::of(t.path)).collect();
    let mut jobs = Vec::new();
    let mut reads = Vec::new();
    for (t, stamp) in targets.iter().zip(stamps) {
        let stamp = match stamp {
            Ok(stamp) => stamp,
            Err(e) => {
                reads.push((t.id.to_string(), Outcome::Unread(format!("{}: {e}", t.path.display()))));
                continue;
            }
        };
        let mark = marks.get(t.id);
        match plan(mark, t.form, stamp) {
            None => reads.push((t.id.to_string(), Outcome::Same { path: t.path.to_path_buf(), form: t.form })),
            Some(None) => jobs.push((t, stamp, None)),
            Some(Some(check)) => {
                let from = match db.codex_resume(t.id)? {
                    Some(resume) => Some((resume, check, db.codex_response_ids(t.id)?)),
                    None => None,
                };
                jobs.push((t, stamp, from));
            }
        }
    }
    let done: Vec<(String, Outcome)> = jobs
        .into_par_iter()
        .map(|(t, stamp, from)| {
            let none = HashSet::new();
            let (resume, known) = match &from {
                Some((resume, check, known)) => (Some((resume, *check)), known),
                None => (None, &none),
            };
            let outcome = match read_calls(t.path, t.form, t.id, t.state_model, resume, known) {
                Ok(out) => Outcome::Read { path: t.path.to_path_buf(), form: t.form, stamp, out },
                Err(e) => Outcome::Unread(format!("{}: {e:#}", t.path.display())),
            };
            (t.id.to_string(), outcome)
        })
        .collect();
    reads.extend(done);
    // the rows with nothing to read: what the Codex ledger keeps of them, unless the index has some
    let lacking: Vec<String> = rows
        .iter()
        .filter(|s| wanted(s.id.native()) && s.codex.as_ref().is_some_and(|t| t.rollout.is_none()) && !marks.contains_key(s.id.native()))
        .map(|s| s.id.native().to_string())
        .filter(|id| db.codex_call_count(id).is_ok_and(|n| n == 0))
        .collect();
    let restore = match lacking.is_empty() {
        true => Vec::new(),
        false => match db.with_codex_ledger(|l| l.calls(&lacking)) {
            // held by another process: the next scan gives them back
            Err(e) if is_busy(&e) => Vec::new(),
            result => {
                let mut calls: HashMap<String, Vec<CodexCall>> = HashMap::new();
                for call in result?.unwrap_or_default() {
                    calls.entry(call.thread_id.clone()).or_default().push(call);
                }
                lacking.into_iter().map(|id| (id.clone(), calls.remove(&id).unwrap_or_default())).collect()
            }
        },
    };
    Ok(UsagePlan { reads, restore, catalog: ModelCatalog::load(root) })
}

/// Who a row's thread is a subagent of, and what says so.
pub(super) struct Relative {
    pub id: String,
    pub parent: Option<String>,
}

/// Write what `prepare` read (inside the scan's write transaction): the calls, how far each
/// rollout was read, the owners, and every changed row's totals; queues the Codex ledger's batch.
/// `relatives`: the rows of this scan with their thread's parent; `ledger`: the threads the Codex
/// ledger had.
pub(super) fn write(
    db: &Db,
    plan: UsagePlan,
    mut changed: BTreeSet<String>,
    relatives: &[Relative],
    ledger: Option<&HashMap<String, LedgerThread>>,
    emit: &mut dyn FnMut(ScanEvent),
) -> Result<UsageScan> {
    let mut report = UsageScan::default();
    let mut batch = UsageBatch::default();
    let facts = db.codex_owner_facts()?;
    for (id, outcome) in plan.reads {
        if !facts.contains_key(&id) {
            continue;
        }
        match outcome {
            Outcome::Same { path, form } => db.move_codex_rollout(&id, &path, form)?,
            Outcome::Read { path, form, stamp, out } => {
                match out.continued {
                    true => report.appended += 1,
                    false => {
                        report.full += 1;
                        db.retain_codex_calls(&id, &out.calls)?;
                    }
                }
                report.calls += out.calls.len();
                db.add_codex_calls(&id, &out.calls)?;
                db.update_codex_windows(&id, &out.updates)?;
                db.set_codex_rollout(&id, Some((&path, form, stamp)), &out.end)?;
                if !out.calls.is_empty() || !out.updates.is_empty() || !out.continued {
                    changed.insert(id.clone());
                }
                batch.calls.extend(out.calls);
                batch.updates.extend(out.updates.into_iter().map(|u| (id.clone(), u)));
            }
            Outcome::Unread(why) => report.unread.push((id, why)),
        }
    }
    for (id, calls) in plan.restore {
        if !facts.contains_key(&id) {
            continue;
        }
        let mut end = Resume::default();
        end.carry.claimed = calls.iter().rev().find_map(|c| c.session_id.clone().filter(|s| *s != id));
        db.add_codex_calls(&id, &calls)?;
        db.set_codex_rollout(&id, None, &end)?;
        if !calls.is_empty() {
            report.restored += 1;
            changed.insert(id);
        }
    }
    // the owners, from the claims as they are now
    let facts = db.codex_owner_facts()?;
    let relation: HashMap<&str, (Option<&str>, Option<Relation>)> = relatives
        .iter()
        .map(|r| {
            let claimed = facts.get(&r.id).and_then(|f| f.claimed.as_deref());
            let found = match (claimed, r.parent.as_deref()) {
                (Some(c), _) => (Some(c), Some(Relation::Record)),
                (None, Some(p)) => (Some(p), Some(Relation::Thread)),
                (None, None) => (None, None),
            };
            (r.id.as_str(), found)
        })
        .collect();
    let known = |id: &str| facts.contains_key(id) || ledger.is_some_and(|ledger| ledger.contains_key(id));
    for r in relatives {
        let Some(f) = facts.get(&r.id) else { continue };
        let owner = owner_of(&r.id, &relation, &facts, &known);
        let stored = f.owner.clone().unwrap_or_else(|| r.id.clone());
        if owner == stored {
            if changed.contains(&r.id) {
                changed.insert(owner);
            }
            continue;
        }
        db.set_usage_owner(&r.id, (owner != r.id).then_some(owner.as_str()))?;
        let (parent, from) = relation.get(r.id.as_str()).copied().unwrap_or((None, None));
        batch.owners.push(OwnerEdge { thread_id: r.id.clone(), owner_id: owner.clone(), parent_id: parent.map(str::to_string), relation_from: from });
        report.regrouped += 1;
        changed.extend([r.id.clone(), owner, stored]);
    }
    if let Some(threads) = ledger {
        report.retained_updated = db.refresh_retained_children(&facts, threads, &mut changed)?;
    }
    for id in &changed {
        if facts.contains_key(id) {
            let id = SessionId::codex(id.as_str());
            db.refresh_codex_usage(&id, Some(&plan.catalog))?;
            emit_session(db, &id, emit)?;
        }
    }
    for id in db.refresh_codex_catalog_windows(&plan.catalog)? {
        report.context_updated += 1;
        emit_session(db, &id, emit)?;
    }
    db.queue_codex_usage(batch);
    Ok(report)
}

/// The session `id`'s usage counts under: up the relations while the one named is known.
fn owner_of(
    id: &str,
    relation: &HashMap<&str, (Option<&str>, Option<Relation>)>,
    facts: &HashMap<String, OwnerFacts>,
    known: &impl Fn(&str) -> bool,
) -> String {
    let mut seen = HashSet::from([id.to_string()]);
    let mut at = id.to_string();
    loop {
        let up = match relation.get(at.as_str()) {
            Some((parent, _)) => parent.map(str::to_string),
            // not of this scan: where the index counts it
            None => facts.get(&at).and_then(|f| f.owner.clone()),
        };
        match up {
            Some(p) if known(&p) && seen.insert(p.clone()) => at = p,
            _ => return at,
        }
    }
}

/// A Codex row's owner as the index has it, and the session its latest record names.
pub(super) struct OwnerFacts {
    owner: Option<String>,
    claimed: Option<String>,
}

fn form_str(form: RolloutForm) -> &'static str {
    match form {
        RolloutForm::Plain => "plain",
        RolloutForm::Compressed => "compressed",
    }
}

fn form_of(s: &str) -> Option<RolloutForm> {
    match s {
        "plain" => Some(RolloutForm::Plain),
        "compressed" => Some(RolloutForm::Compressed),
        _ => None,
    }
}

/// The columns of `codex_calls` in `ledger::CALL_COLUMNS`' order, the thread being the row key.
const CALLS_SELECT: &str = "SELECT c.session_id, response_id, record_session, turn_id, root_turn_id, seq, turn_seq, ordinal,
     ts, model, model_from, input, cached, cache_write, output, reasoning, total, window, matched,
     json_extract(t.data, '$.model_provider') FROM codex_calls c LEFT JOIN codex_threads t ON t.session_id = c.session_id";

fn indexed_call(row: &rusqlite::Row) -> rusqlite::Result<CodexCall> {
    let key: String = row.get(0)?;
    let mut call = call_at(row, 0, Some(SessionId::from_row_key(&key).native().to_string()))?;
    call.model_provider = row.get(19)?;
    Ok(call)
}

impl Db {
    /// Mirror only ledger children without an index row. The changes and their owners' totals
    /// become visible together at index commit.
    fn refresh_retained_children(
        &self,
        facts: &HashMap<String, OwnerFacts>,
        threads: &HashMap<String, LedgerThread>,
        changed: &mut BTreeSet<String>,
    ) -> Result<usize> {
        let read = |threads: &HashMap<String, LedgerThread>| self.with_codex_ledger(|ledger| {
            // If this read had to reopen a damaged ledger, recover before using it to replace
            // the index's remaining evidence.
            if !self.codex_reconciled.get() {
                return Ok(None);
            }
            let owners = ledger.owners()?;
            let children = owners.iter()
                .filter(|(child, owner)| !facts.contains_key(*child) && facts.contains_key(*owner))
                .map(|(child, _)| child.clone())
                .collect::<Vec<_>>();
            let mut retained: HashMap<String, (String, Vec<CodexCall>)> = HashMap::new();
            for mut call in ledger.calls(&children)? {
                let child = &call.thread_id;
                call.model_provider = threads.get(child).and_then(|row| row.facts.model_provider.clone());
                retained.entry(child.clone()).or_insert_with(|| (owners[child].clone(), Vec::new())).1.push(call);
            }
            Ok(Some(retained))
        });
        let mut snapshot = read(threads)?;
        if matches!(snapshot, Some(None)) {
            self.reconcile_codex_ledger()?;
            snapshot = read(&self.codex_ledger_threads()?)?;
        }
        let Some(Some(retained)) = snapshot else { return Ok(0) };
        let mut stmt = self.conn.prepare_cached("SELECT thread_id, owner_id, calls FROM codex_retained_children")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, String>(1)?, r.get::<_, String>(2)?))))?;
        let mut previous = rows.collect::<rusqlite::Result<HashMap<_, _>>>()?;
        let mut updated = 0;
        for (thread, (owner, calls)) in retained {
            let owner_key = SessionId::codex(&owner).row_key().to_owned();
            let data = serde_json::to_string(&calls)?;
            if let Some((old_key, old_data)) = previous.remove(&thread) {
                if old_key == owner_key && old_data == data {
                    continue;
                }
                changed.insert(SessionId::from_row_key(&old_key).native().to_owned());
            }
            self.conn.prepare_cached(
                "INSERT INTO codex_retained_children (thread_id, owner_id, calls) VALUES (?1, ?2, ?3)
                 ON CONFLICT (thread_id) DO UPDATE SET owner_id = excluded.owner_id, calls = excluded.calls",
            )?.execute(params![thread, owner_key, data])?;
            changed.insert(owner);
            updated += 1;
        }
        for (thread, (owner, _)) in previous {
            self.conn.prepare_cached("DELETE FROM codex_retained_children WHERE thread_id = ?1")?.execute([thread])?;
            changed.insert(SessionId::from_row_key(&owner).native().to_owned());
            updated += 1;
        }
        Ok(updated)
    }

    /// Every Codex row's record of its rollout read, by thread.
    fn codex_rollout_marks(&self) -> Result<HashMap<String, RolloutMark>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT s.native_id, r.path, r.form, r.size, r.mtime_ns, r.inode, r.read_to, r.claimed
             FROM codex_rollouts r JOIN sessions s ON s.id = r.session_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                RolloutMark {
                    path: r.get::<_, Option<String>>(1)?.map(PathBuf::from),
                    form: r.get::<_, Option<String>>(2)?.as_deref().and_then(form_of),
                    stamp: Stamp { size: r.get::<_, i64>(3)? as u64, mtime_ns: r.get(4)?, inode: r.get::<_, Option<i64>>(5)?.map(|n| n as u64) },
                    read_to: r.get::<_, i64>(6)? as u64,
                    claimed: r.get(7)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Where the last read of thread `native`'s rollout stopped.
    fn codex_resume(&self, native: &str) -> Result<Option<Resume>> {
        let row = self
            .conn
            .prepare_cached("SELECT read_to, tail_start, prefix_hash, tail_hash, carry FROM codex_rollouts WHERE session_id = ?1 AND path IS NOT NULL")?
            .query_row([SessionId::codex(native).row_key()], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?))
            })
            .optional()?;
        // a carry that does not read back is none: the read then starts over
        Ok(row.and_then(|(offset, tail_start, prefix, tail, carry)| {
            Some(Resume {
                offset: offset as u64,
                tail_start: tail_start as u64,
                prefix_hash: prefix as u64,
                tail_hash: tail as u64,
                carry: serde_json::from_str(&carry).ok()?,
            })
        }))
    }

    fn codex_response_ids(&self, native: &str) -> Result<HashSet<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT response_id FROM codex_calls WHERE session_id = ?1")?;
        let rows = stmt.query_map([SessionId::codex(native).row_key()], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn codex_call_count(&self, native: &str) -> Result<u64> {
        Ok(self
            .conn
            .prepare_cached("SELECT count(*) FROM codex_calls WHERE session_id = ?1")?
            .query_row([SessionId::codex(native).row_key()], |r| r.get::<_, i64>(0))? as u64)
    }

    /// After a full read, discard calls no longer in this rollout. Matching keys stay until the
    /// upsert so a weaker observation can use the evidence already in the index.
    fn retain_codex_calls(&self, native: &str, calls: &[CodexCall]) -> Result<()> {
        let ids: Vec<_> = calls.iter().map(|c| c.response_id.as_str()).collect();
        self.conn
            .prepare_cached("DELETE FROM codex_calls WHERE session_id = ?1 AND response_id NOT IN (SELECT value FROM json_each(?2))")?
            .execute(params![SessionId::codex(native).row_key(), serde_json::to_string(&ids)?])?;
        Ok(())
    }

    fn add_codex_calls(&self, native: &str, calls: &[CodexCall]) -> Result<()> {
        let key = SessionId::codex(native).row_key().to_string();
        let mut stmt = self.conn.prepare_cached(&UPSERT_CALL)?;
        for c in calls {
            let t = &c.tokens;
            let n = |v: Option<u64>| v.map(|n| n as i64);
            stmt.execute(params![
                key,
                c.response_id,
                c.session_id,
                c.turn_id,
                c.root_turn_id,
                c.seq,
                c.turn_seq,
                c.ordinal,
                c.ts,
                c.model,
                c.model_from.as_str(),
                n(t.input),
                n(t.cached),
                n(t.cache_write),
                n(t.output),
                n(t.reasoning),
                n(t.total),
                n(c.window),
                c.matched
            ])?;
        }
        Ok(())
    }

    fn update_codex_windows(&self, native: &str, updates: &[WindowUpdate]) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE codex_calls SET window = coalesce(?3, window), matched = coalesce(?4, matched) WHERE session_id = ?1 AND response_id = ?2",
        )?;
        for u in updates {
            stmt.execute(params![SessionId::codex(native).row_key(), u.response_id, u.window.map(|n| n as i64), u.matched])?;
        }
        Ok(())
    }

    /// Record how far thread `native`'s rollout (`file`, `None`: none, its calls came from the
    /// Codex ledger) was read.
    fn set_codex_rollout(&self, native: &str, file: Option<(&Path, RolloutForm, Stamp)>, end: &Resume) -> Result<()> {
        let (path, form, stamp) = match file {
            Some((path, form, stamp)) => (Some(path.to_string_lossy().into_owned()), Some(form_str(form)), stamp),
            None => (None, None, Stamp::default()),
        };
        self.conn
            .prepare_cached(
                "INSERT OR REPLACE INTO codex_rollouts (session_id, path, form, size, mtime_ns, inode, read_to, tail_start, prefix_hash,
                    tail_hash, claimed, carry) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?
            .execute(params![
                SessionId::codex(native).row_key(),
                path,
                form,
                stamp.size as i64,
                stamp.mtime_ns,
                stamp.inode.map(|n| n as i64),
                end.offset as i64,
                end.tail_start as i64,
                end.prefix_hash as i64,
                end.tail_hash as i64,
                end.carry.claimed,
                serde_json::to_string(&end.carry)?
            ])?;
        Ok(())
    }

    /// The rollout read is at `path` now (moved, as Codex archives it).
    fn move_codex_rollout(&self, native: &str, path: &Path, form: RolloutForm) -> Result<()> {
        self.conn
            .prepare_cached("UPDATE codex_rollouts SET path = ?2, form = ?3 WHERE session_id = ?1 AND (path IS NOT ?2 OR form IS NOT ?3)")?
            .execute(params![SessionId::codex(native).row_key(), path.to_string_lossy(), form_str(form)])?;
        Ok(())
    }

    /// Every Codex row's owner and its latest record's claim, by thread.
    fn codex_owner_facts(&self) -> Result<HashMap<String, OwnerFacts>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT s.native_id, s.usage_owner, r.claimed FROM sessions s LEFT JOIN codex_rollouts r ON r.session_id = s.id
             WHERE s.provider = 'codex'",
        )?;
        let rows = stmt.query_map([], |r| {
            let owner: Option<String> = r.get(1)?;
            Ok((r.get::<_, String>(0)?, OwnerFacts { owner: owner.map(|o| SessionId::from_row_key(&o).native().to_string()), claimed: r.get(2)? }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn set_usage_owner(&self, native: &str, owner: Option<&str>) -> Result<()> {
        let owner = owner.map(|o| SessionId::codex(o).row_key().to_string());
        self.conn.prepare_cached("UPDATE sessions SET usage_owner = ?2 WHERE id = ?1")?.execute(params![SessionId::codex(native).row_key(), owner])?;
        Ok(())
    }

    /// Sum the calls under this row. Only the row's own calls determine its context.
    pub(super) fn refresh_codex_usage(&self, id: &SessionId, catalog: Option<&ModelCatalog>) -> Result<()> {
        let calls = self.codex_counted_calls(id)?;
        let cost = codex_session_cost(&calls);
        let mut usage = CodexTotals::default();
        let mut unpriced = BTreeSet::new();
        for model in &cost.models {
            usage.add(model.totals);
            if model.totals.cost.complete_usd().is_none() {
                unpriced.extend(model.model.as_deref());
            }
        }
        let own = || calls.iter().filter(|c| c.thread_id == id.native());
        let last = own().max_by_key(|c| c.seq);
        let peak = own().filter_map(|c| c.tokens.input).max();
        let model = last.and_then(|c| c.model.as_deref());
        let window = last.and_then(|c| c.window.filter(|&n| n > 0 && c.matched.is_some())).or_else(|| catalog.and_then(|c|c.window(model)));
        let grouped = (!calls.is_empty()).then(|| serde_json::to_string(&cost)).transpose()?;
        let count = |n: Option<u64>| n.map(|n| n as i64);
        self.conn
            .prepare_cached(
                "UPDATE sessions SET cost_usd = ?2, tokens_in = ?3, tokens_out = ?4, tokens_cache_read = ?5,
                    tokens_cache_write = ?6, unpriced_models = ?7, context_tokens = ?8, context_peak = ?9,
                    context_model = ?10, codex_context_window = CASE WHEN ?13 THEN ?11 ELSE codex_context_window END, codex_usage = ?12
                 WHERE id = ?1",
            )?
            .execute(params![
                id.row_key(), cost.cost.estimated_usd, usage.input as i64, usage.output as i64, usage.cache_read as i64,
                usage.cache_write as i64, serde_json::to_string(&unpriced)?, count(last.and_then(|c| c.tokens.input)),
                count(peak), model, count(window), grouped, catalog.is_some(),
            ])?;
        Ok(())
    }

    /// A catalog edit can change a fallback even when the rollout did not change.
    fn refresh_codex_catalog_windows(&self, catalog: &ModelCatalog) -> Result<Vec<SessionId>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT s.id, s.context_model, s.codex_context_window
             FROM sessions s
             JOIN codex_calls c ON c.session_id = s.id AND c.response_id = (
                 SELECT response_id FROM codex_calls WHERE session_id = s.id ORDER BY seq DESC LIMIT 1
             )
             WHERE s.provider = 'codex' AND (c.window IS NULL OR c.window <= 0 OR c.matched IS NULL)",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?)))?;
        let mut update = self.conn.prepare_cached("UPDATE sessions SET codex_context_window = ?2 WHERE id = ?1")?;
        let mut changed = Vec::new();
        for row in rows {
            let (key, model, stored) = row?;
            let window = catalog.window(model.as_deref()).map(|n| n as i64);
            if window != stored {
                update.execute(params![key, window])?;
                changed.push(SessionId::from_row_key(&key));
            }
        }
        Ok(changed)
    }

    /// Hand the Codex ledger `batch` when the transaction commits (`Db::transaction`).
    fn queue_codex_usage(&self, batch: UsageBatch) {
        let mut pending = self.codex_usage.borrow_mut();
        pending.calls.extend(batch.calls);
        pending.updates.extend(batch.updates);
        pending.owners.extend(batch.owners);
    }

    /// Record what the transaction queued in the Codex ledger: before the index commits, after
    /// Claude's ledger. A ledger held locked fails as busy; one found damaged is moved aside, made
    /// again and filled from the index (whose uncommitted rows this connection sees).
    pub(super) fn flush_codex_usage(&self) -> Result<()> {
        let batch = self.codex_usage.take();
        if batch.is_empty() {
            return Ok(());
        }
        self.with_codex_ledger(|l| l.record_usage(&batch, Record::Read))?;
        if !self.codex_reconciled.get() {
            self.reconcile_codex_ledger()?;
        }
        Ok(())
    }

    /// Once per open (and after a damaged Codex ledger was made again): copy what the ledger
    /// lacks of the index's Codex calls (it was deleted, damaged, or another index wrote them).
    pub(super) fn reconcile_codex_ledger_once(&self) -> Result<()> {
        if self.codex_reconciled.get() {
            return Ok(());
        }
        self.reconcile_codex_ledger()
    }

    fn reconcile_codex_ledger(&self) -> Result<()> {
        let read = self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        // The ledger helper can replay this on a replacement file. Count and build the batch
        // against that file too. Index errors travel separately so they cannot quarantine a ledger.
        let reconciled = self.with_codex_ledger(|ledger| {
            let counts = ledger.response_counts()?;
            let batch = match self.codex_recovery_batch(&counts) {
                Ok(batch) => batch,
                Err(error) => return Ok(Err(error)),
            };
            if !batch.is_empty() {
                ledger.record_usage(&batch, Record::Missing)?;
            }
            Ok(Ok(()))
        })?;
        let Some(reconciled) = reconciled else { return Ok(()) };
        reconciled?;
        if let Some(read) = read {
            read.commit()?;
        }
        self.codex_reconciled.set(true);
        Ok(())
    }

    fn codex_recovery_batch(&self, counts: &HashMap<String, u64>) -> Result<UsageBatch> {
        let mut stmt = self.conn.prepare("SELECT session_id, count(*) FROM codex_calls GROUP BY session_id")?;
        let mut missing = BTreeSet::new();
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)))? {
            let (key, count) = row?;
            let id = SessionId::from_row_key(&key);
            if counts.get(id.native()).copied().unwrap_or(0) < count {
                missing.insert(id.native().to_string());
            }
        }
        ledger::index_recovery_batch(&self.conn, Some(&missing))
    }

    /// Before any rebuild: give the Codex ledger the response evidence it lacks. The caller holds
    /// the index write lock until the ledger commits and the old index is cleared.
    pub(super) fn salvage_codex_usage(&self, source: &rusqlite::Connection) -> Result<()> {
        // an index with no Codex call leaves the Codex ledger unopened (a Claude-only index
        // never touches it, even held locked by another process)
        let batch = ledger::index_recovery_batch(source, None)?;
        if !batch.is_empty() {
            self.with_codex_ledger(|l| l.record_usage(&batch, Record::Missing))?
                .context("Codex ledger unavailable for rebuild")
                .context(crate::ledger::LedgerFailure)?;
        }
        Ok(())
    }

    /// A Codex thread's own calls in its order; none for other rows.
    pub fn codex_calls(&self, id: &SessionId) -> Result<Vec<CodexCall>> {
        let mut stmt = self.conn.prepare_cached(&format!("{CALLS_SELECT} WHERE c.session_id = ?1 ORDER BY seq, response_id"))?;
        let rows = stmt.query_map([id.row_key()], indexed_call)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Indexed usage for this execution thread. Drops and neighboring observations are diagnosed
    /// only for main threads with recorded context boundaries, from the same index snapshot.
    pub fn codex_cache(&self, id: &SessionId) -> Result<Vec<CacheCall>> {
        use crate::session::{SessionKind, codex_kind};

        if id.provider() != Provider::Codex {
            return Ok(Vec::new());
        }
        let read = self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let calls = self.codex_calls(id)?;
        let trace = if calls.is_empty() {
            None
        } else {
            let mut stmt = self.conn.prepare_cached(
                "SELECT s.usage_owner IS NOT NULL, json_extract(t.data, '$.source'),
                    json_extract(t.data, '$.thread_source'), json_extract(r.carry, '$.cache_context')
                 FROM sessions s JOIN codex_rollouts r ON r.session_id = s.id
                 LEFT JOIN codex_threads t ON t.session_id = s.id
                 WHERE s.id = ?1 AND r.path IS NOT NULL",
            )?;
            let context = stmt.query_row([id.row_key()], |row| {
                let owned: bool = row.get(0)?;
                let source: Option<String> = row.get(1)?;
                let kind: Option<String> = row.get(2)?;
                if owned || codex_kind(source.as_deref(), None, kind.as_deref()) == SessionKind::Subagent {
                    return Ok(None);
                }
                row.get::<_, Option<String>>(3)
            }).optional()?.flatten();
            context.map(|context| serde_json::from_str(&context)).transpose()?
        };
        if let Some(read) = read {
            read.commit()?;
        }
        Ok(cache::diagnose(calls, trace.as_ref()))
    }

    /// The calls a Codex row counts (its own and its subagents', including deleted children), by time.
    pub fn codex_counted_calls(&self, id: &SessionId) -> Result<Vec<CodexCall>> {
        // The live and retained sides must be read from the same snapshot if a scan commits.
        let read = self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let mut stmt = self.conn.prepare_cached(&format!(
            "{CALLS_SELECT} WHERE c.session_id = ?1 OR c.session_id IN (SELECT id FROM sessions WHERE usage_owner = ?1)"
        ))?;
        let rows = stmt.query_map([id.row_key()], indexed_call)?;
        let mut calls = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        calls.extend(self.codex_retained_child_calls(id)?);
        if let Some(read) = read {
            read.commit()?;
        }
        calls.sort_unstable_by(|a, b| (a.ts, &a.thread_id, a.seq, &a.response_id).cmp(&(b.ts, &b.thread_id, b.seq, &b.response_id)));
        Ok(calls)
    }

    /// Previously attributed calls whose executing thread no longer has an indexed row.
    pub fn codex_retained_child_calls(&self, id: &SessionId) -> Result<Vec<CodexCall>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT calls FROM codex_retained_children c WHERE owner_id = ?1 AND NOT EXISTS (
                SELECT 1 FROM sessions s WHERE s.native_id = c.thread_id AND s.provider = 'codex'
             )",
        )?;
        let mut calls = Vec::new();
        for row in stmt.query_map([id.row_key()], |r| r.get::<_, String>(0))? {
            calls.extend(serde_json::from_str::<Vec<CodexCall>>(&row?)?);
        }
        Ok(calls)
    }

    /// What each Codex thread's rollout says of the calls read from it (its own totals, the
    /// `token_count`s after the calls), by thread.
    pub fn codex_usage_checks(&self) -> Result<Vec<(String, UsageCheck)>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.native_id, r.carry FROM codex_rollouts r JOIN sessions s ON s.id = r.session_id WHERE r.path IS NOT NULL ORDER BY 1",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, carry) = row?;
            out.push((id, serde_json::from_str::<Carry>(&carry).unwrap_or_default().check));
        }
        Ok(out)
    }

    /// The Codex ledger's usage of the sessions `ids` count under (`None`: of every one), Codex
    /// ids only; `None` without a Codex ledger. A filtered query includes empty entries for
    /// requested owners that have no hours or scalar, so an incremental consumer can remove them.
    pub fn codex_ledger_usage(&self, ids: Option<&[SessionId]>) -> Result<Option<Vec<CodexSessionUsage>>> {
        let native: Option<Vec<String>> =
            ids.map(|ids| ids.iter().filter(|id| id.provider() == Provider::Codex).map(|id| id.native().to_owned()).collect());
        self.with_codex_ledger(|l| l.usage(native.as_deref()))
    }
}

static UPSERT_CALL: LazyLock<String> = LazyLock::new(|| {
    format!(
        "INSERT INTO codex_calls (session_id, response_id, record_session, turn_id, root_turn_id, seq, turn_seq, ordinal,
            ts, model, model_from, input, cached, cache_write, output, reasoning, total, window, matched)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
         ON CONFLICT (session_id, response_id) DO UPDATE SET record_session = excluded.record_session,
            turn_id = excluded.turn_id, root_turn_id = excluded.root_turn_id, seq = excluded.seq, turn_seq = excluded.turn_seq,
            ordinal = excluded.ordinal, ts = coalesce(nullif(excluded.ts, 0), ts), {}",
        ledger::response_evidence_updates(Record::Read)
    )
});

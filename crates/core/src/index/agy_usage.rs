//! agy usage in the index (plan `2026-11-24-agy-integration`, P3 `usage-cache.md`;
//! `kb/docs/agy-session-data-format.md` §7). A scan reads each agy row's calls in the same pass
//! over its log as its message rows (`index::agy_transcript`, before the write transaction), and
//! writes them in it (`write`), with the conversation each conversation's usage counts under:
//!
//! - the calls go into `agy_calls` and, through `Db::transaction`, into ASM's agy ledger after
//!   Claude's and Codex's ledgers and before the index commits; a ledger held locked fails the scan
//!   as busy (the index stays as it was and the next scan reads the same calls again), a damaged
//!   one is moved aside and filled again from the index;
//! - calls are added or replaced by `(conversation, step_index)`, never taken out while the row is
//!   there: a log cut short or rewritten keeps the calls read before (they were made, and the ledger
//!   keeps them), and a row with fewer calls than the ledger has of it gets the ledger's back (agy
//!   cleaned the conversation up, the index was rebuilt, another index read more of it);
//! - a favorite's calls are its original log's while agy has it (read on from a mark of its own),
//!   and its package's copy's (a prefix of the original's, the same calls) after;
//! - a conversation's usage counts under the root of the parents agy names (`AgySession::parent_id`)
//!   as far as ASM knows them (an index row, the agy ledger has it, or usage counts under it), as
//!   Codex's (decision 25: the walk up stops at a parent not known or one already passed, so two
//!   conversations naming each other count under each other, each call still once):
//!   `sessions.usage_owner`. A conversation agy no longer has goes up from the owner the ledger
//!   recorded (else the index's) before the parent its row names, so it keeps its owner after the
//!   ledger lost the conversations' metadata. Its row keeps its own totals; the owner's hold its
//!   calls too. Every agy row's usage columns are written by `Db::refresh_agy_usage` alone.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, params};

use super::db::{Db, is_busy};
use super::indexer::{ScanEvent, emit_session};
use crate::agy::cache::{self, AgyCache};
use crate::agy::ledger::{self, INDEX_CALL_COLUMNS, OwnerEdge, Record, UsageBatch, call_at};
use crate::cost::agy_call_cost;
use crate::model::{AgyCall, Provider, SessionId, SessionUsage};
use crate::pricing::agy_long_prompt;

/// What a scan did with agy's usage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgyUsageScan {
    /// Calls read from logs (the rows' and the favorites' originals').
    pub calls: usize,
    /// Calls given back from the agy ledger to rows the index had fewer of.
    pub restored: usize,
    /// Rows whose usage now counts under another conversation, or under itself again.
    pub regrouped: usize,
    /// Rows whose usage columns were summed again.
    pub refreshed: usize,
}

impl AgyUsageScan {
    pub fn changed(&self) -> bool {
        self.refreshed > 0
    }
}

/// What `write` needs besides what the index has.
#[derive(Default)]
pub(super) struct UsageInput {
    /// The calls this scan read of its rows' logs and its favorites' originals.
    pub reads: Vec<AgyCall>,
    /// What the agy ledger has that the index may lack (`ledger_plan`).
    pub ledger: LedgerPlan,
    /// The conversations the agy ledger has, with the parent each named: known parents besides
    /// the index's rows.
    pub ledger_parents: HashMap<String, Option<String>>,
    /// Rows written this scan (whose usage columns `upsert_session` overwrote), and owners of rows
    /// taken out: summed again.
    pub written: BTreeSet<String>,
}

/// What a scan reads of the agy ledger before its write transaction.
#[derive(Default)]
pub(super) struct LedgerPlan {
    /// The calls the ledger has of rows the index has fewer of.
    pub restore: Vec<AgyCall>,
    /// The conversation each conversation's usage counts under, as the ledger recorded it: what a
    /// conversation agy no longer has counts under even when the ledger lost its metadata.
    pub owners: HashMap<String, String>,
}

/// What the agy ledger has of `rows` (native ids): the calls of those the index has fewer of, and
/// the owners. Nothing when the ledger is held by another process: the next scan gives the calls
/// back, and a row agy no longer has keeps the owner the index has.
pub(super) fn ledger_plan(db: &Db, rows: &HashSet<String>) -> Result<LedgerPlan> {
    if rows.is_empty() {
        return Ok(LedgerPlan::default());
    }
    let (counts, owners) = match db.with_agy_ledger(|l| Ok((l.response_counts()?, l.owners()?))) {
        Err(e) if is_busy(&e) => return Ok(LedgerPlan::default()),
        result => result?.unwrap_or_default(),
    };
    let indexed = db.agy_call_counts()?;
    let short: Vec<String> = counts
        .iter()
        .filter(|(id, n)| rows.contains(*id) && indexed.get(*id).copied().unwrap_or(0) < **n)
        .map(|(id, _)| id.clone())
        .collect();
    let restore = match short.is_empty() {
        true => Vec::new(),
        false => match db.with_agy_ledger(|l| l.calls(&short)) {
            Err(e) if is_busy(&e) => Vec::new(),
            result => result?.unwrap_or_default(),
        },
    };
    Ok(LedgerPlan { restore, owners })
}

/// Write what the scan read (inside its write transaction, after the rows): the calls, the owners,
/// and the totals of every row they changed; queues the agy ledger's batch.
pub(super) fn write(db: &Db, input: UsageInput, emit: &mut dyn FnMut(ScanEvent)) -> Result<AgyUsageScan> {
    let mut report = AgyUsageScan::default();
    let rows = db.agy_owner_facts()?;
    let mut changed: BTreeSet<String> = input.written;
    let mut batch = UsageBatch::default();
    // the ledger's first: a log read now replaces what it kept
    for call in input.ledger.restore.iter().filter(|c| rows.contains_key(&c.conversation_id)) {
        db.put_agy_call(call)?;
        report.restored += 1;
        changed.insert(call.conversation_id.clone());
    }
    for call in input.reads.into_iter().filter(|c| rows.contains_key(&c.conversation_id)) {
        db.put_agy_call(&call)?;
        report.calls += 1;
        changed.insert(call.conversation_id.clone());
        batch.calls.push(call);
    }
    // the owners, from the parents as they are now; a conversation agy no longer has names none any
    // more: the owner the ledger recorded while agy had it, else the index's, else the parent its
    // facts kept (the ledger's metadata, a favorite's package)
    let mut parents: HashMap<&str, Option<&str>> =
        input.ledger_parents.iter().map(|(id, p)| (id.as_str(), p.as_deref())).collect();
    for (id, f) in &rows {
        let parent = match f.gone {
            true => [input.ledger.owners.get(id), f.owner.as_ref()].into_iter().flatten().find(|o| *o != id).or(f.parent.as_ref()),
            false => f.parent.as_ref(),
        };
        let parent = parent.map(String::as_str);
        parents.insert(id.as_str(), parent);
    }
    // ASM knows a conversation it has a row of, one the ledger has, and one usage counts under
    let counted_under: HashSet<&str> =
        input.ledger.owners.iter().flat_map(|(c, o)| [c.as_str(), o.as_str()]).chain(rows.values().filter_map(|f| f.owner.as_deref())).collect();
    let known = |id: &str| rows.contains_key(id) || input.ledger_parents.contains_key(id) || counted_under.contains(id);
    let mut owners: HashMap<&str, String> = HashMap::new();
    for (id, facts) in &rows {
        let owner = owner_of(id, &parents, &known);
        let stored = facts.owner.clone().unwrap_or_else(|| id.clone());
        if owner != stored {
            db.set_agy_usage_owner(id, (owner != *id).then_some(owner.as_str()))?;
            batch.owners.push(OwnerEdge { conversation_id: id.clone(), owner_id: owner.clone(), parent_id: facts.parent.clone() });
            report.regrouped += 1;
            changed.extend([id.clone(), owner.clone(), stored]);
        }
        owners.insert(id, owner);
    }
    // a conversation's calls count in its owner's totals too
    let counted: Vec<String> = changed.iter().filter_map(|id| owners.get(id.as_str()).cloned()).collect();
    changed.extend(counted);
    for id in changed.iter().filter(|id| rows.contains_key(*id)) {
        let id = SessionId::agy(id.as_str());
        db.refresh_agy_usage(&id)?;
        emit_session(db, &id, emit)?;
        report.refreshed += 1;
    }
    db.queue_agy_usage(batch);
    Ok(report)
}

/// The conversation `id`'s usage counts under: up the parents while the one named is known and
/// not passed already (Codex's `owner_of`, decision 25).
fn owner_of(id: &str, parents: &HashMap<&str, Option<&str>>, known: &impl Fn(&str) -> bool) -> String {
    let mut seen = HashSet::from([id]);
    let mut at = id;
    loop {
        match parents.get(at).copied().flatten().filter(|p| !p.trim().is_empty()) {
            Some(p) if known(p) && seen.insert(p) => at = p,
            _ => return at.to_string(),
        }
    }
}

/// An agy row's owner as the index has it, the parent agy names, and whether agy no longer has the
/// conversation (a deleted row, a favorite whose original agy cleaned up).
pub(super) struct OwnerFacts {
    owner: Option<String>,
    parent: Option<String>,
    gone: bool,
}

impl Db {
    /// Every agy row's owner and parent, by native id.
    fn agy_owner_facts(&self) -> Result<BTreeMap<String, OwnerFacts>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT s.native_id, s.usage_owner, json_extract(a.data, '$.parent_id'),
                    coalesce(json_extract(a.data, '$.resume_blocker.why') = 'deleted', 0)
             FROM sessions s JOIN agy_sessions a ON a.session_id = s.id WHERE s.provider = 'agy'",
        )?;
        let rows = stmt.query_map([], |r| {
            let owner: Option<String> = r.get(1)?;
            Ok((
                r.get::<_, String>(0)?,
                OwnerFacts {
                    owner: owner.map(|o| SessionId::from_row_key(&o).native().to_string()),
                    parent: r.get(2)?,
                    gone: r.get(3)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The conversation agy row `native`'s usage counts under, when another one.
    pub(super) fn agy_usage_owner_of(&self, native: &str) -> Result<Option<String>> {
        let owner: Option<Option<String>> = self
            .conn
            .prepare_cached("SELECT usage_owner FROM sessions WHERE id = ?1")?
            .query_row([SessionId::agy(native).row_key()], |r| r.get(0))
            .optional()?;
        Ok(owner.flatten().map(|o| SessionId::from_row_key(&o).native().to_string()))
    }

    /// A row that is no favorite any more has no original to read on.
    pub(super) fn drop_agy_original_marks_of_non_favorites(&self) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM agy_original_marks WHERE session_id IN (SELECT id FROM sessions WHERE provider = 'agy' AND NOT favorite)")?
            .execute([])?;
        Ok(())
    }

    fn set_agy_usage_owner(&self, native: &str, owner: Option<&str>) -> Result<()> {
        let owner = owner.map(|o| SessionId::agy(o).row_key().to_string());
        self.conn.prepare_cached("UPDATE sessions SET usage_owner = ?2 WHERE id = ?1")?.execute(params![SessionId::agy(native).row_key(), owner])?;
        Ok(())
    }

    /// How many calls the index has of each agy conversation.
    fn agy_call_counts(&self) -> Result<HashMap<String, u64>> {
        let mut stmt = self.conn.prepare_cached("SELECT session_id, count(*) FROM agy_calls GROUP BY session_id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (key, n) = row?;
            out.insert(SessionId::from_row_key(&key).native().to_string(), n);
        }
        Ok(out)
    }

    /// Add `call` to its conversation's row, or replace the one of its step (a time it lacks
    /// keeps the one known).
    fn put_agy_call(&self, c: &AgyCall) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT INTO agy_calls (session_id, step_index, turn, ts, model, input, cache_read, output)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (session_id, step_index) DO UPDATE SET turn = excluded.turn,
                    ts = coalesce(nullif(excluded.ts, 0), ts), model = excluded.model, input = excluded.input,
                    cache_read = excluded.cache_read, output = excluded.output",
            )?
            .execute(params![
                SessionId::agy(c.conversation_id.as_str()).row_key(),
                c.step_index,
                c.turn,
                c.ts,
                c.model,
                c.input as i64,
                c.cache_read as i64,
                c.output as i64
            ])?;
        Ok(())
    }

    /// Sum the calls counted under an agy row (its own and its subagents') into its usage
    /// columns and its model groups (Claude's format: no cache write, never fast, a group per
    /// model as agy names it, `''` when not known, and whether the prompt is past the model's own
    /// long-prompt threshold, `pricing::agy_long_prompt`). Each call is priced by
    /// `cost::agy_call_cost`; a model without a price goes into `unpriced_models` by its raw
    /// name. Only the row's own calls give its context: the whole input of its last call (by
    /// step), and the largest.
    pub(super) fn refresh_agy_usage(&self, id: &SessionId) -> Result<()> {
        let calls = self.agy_counted_calls(id)?;
        let mut groups: BTreeMap<(String, bool), (u64, u64, u64, u64, Option<f64>)> = BTreeMap::new();
        let (mut input, mut cache_read, mut output, mut cost) = (0u64, 0u64, 0u64, None::<f64>);
        let mut unpriced: BTreeSet<String> = BTreeSet::new();
        for c in &calls {
            let model = c.model.clone().unwrap_or_default();
            let usd = agy_call_cost(c);
            let g = groups.entry((model.clone(), agy_long_prompt(&model, c.input_total()))).or_default();
            g.0 += 1;
            g.1 += c.input;
            g.2 += c.cache_read;
            g.3 += c.output;
            if let Some(usd) = usd {
                *g.4.get_or_insert(0.0) += usd;
                *cost.get_or_insert(0.0) += usd;
            } else {
                unpriced.insert(model);
            }
            input += c.input;
            cache_read += c.cache_read;
            output += c.output;
        }
        let own = || calls.iter().filter(|c| c.conversation_id == id.native());
        let last = own().max_by_key(|c| c.step_index);
        let peak = own().map(AgyCall::input_total).max();
        self.conn.prepare_cached("DELETE FROM session_model_usage WHERE session_id = ?1")?.execute([id.row_key()])?;
        let mut insert = self.conn.prepare_cached(
            "INSERT INTO session_model_usage (session_id, model, fast, long_prompt, responses, input, cache_write_5m, cache_write_1h,
                cache_read, output, web_search, cost_usd) VALUES (?1, ?2, 0, ?3, ?4, ?5, 0, 0, ?6, ?7, 0, ?8)",
        )?;
        for ((model, long), (n, i, r, o, usd)) in &groups {
            insert.execute(params![id.row_key(), model, long, *n as i64, *i as i64, *r as i64, *o as i64, usd])?;
        }
        self.conn
            .prepare_cached(
                "UPDATE sessions SET cost_usd = ?2, tokens_in = ?3, tokens_out = ?4, tokens_cache_read = ?5, tokens_cache_write = 0,
                    unpriced_models = ?6, context_tokens = ?7, context_peak = ?8, context_model = ?9
                 WHERE id = ?1",
            )?
            .execute(params![
                id.row_key(),
                cost,
                input as i64,
                output as i64,
                cache_read as i64,
                serde_json::to_string(&unpriced)?,
                last.map(|c| c.input_total() as i64),
                peak.map(|n| n as i64),
                last.and_then(|c| c.model.clone()),
            ])?;
        Ok(())
    }

    /// Hand the agy ledger `batch` when the transaction commits (`Db::transaction`).
    fn queue_agy_usage(&self, batch: UsageBatch) {
        let mut pending = self.agy_usage.borrow_mut();
        pending.calls.extend(batch.calls);
        pending.owners.extend(batch.owners);
    }

    /// Record what the transaction queued in the agy ledger: before the index commits, after the
    /// Codex ledger. A ledger held locked fails as busy; one found damaged is moved aside, made
    /// again and filled from the index (whose uncommitted rows this connection sees).
    pub(super) fn flush_agy_usage(&self) -> Result<()> {
        let batch = self.agy_usage.take();
        if batch.is_empty() {
            return Ok(());
        }
        self.with_agy_ledger(|l| l.record_usage(&batch, Record::Read))?;
        if !self.agy_reconciled.get() {
            self.reconcile_agy_ledger()?;
        }
        Ok(())
    }

    /// Once per open (and after a damaged agy ledger was made again): copy what the ledger lacks
    /// of the index's agy calls (it was deleted, damaged, or another index wrote them).
    pub(super) fn reconcile_agy_ledger_once(&self) -> Result<()> {
        if self.agy_reconciled.get() {
            return Ok(());
        }
        self.reconcile_agy_ledger()
    }

    fn reconcile_agy_ledger(&self) -> Result<()> {
        let read = self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        // The ledger helper can replay this on a replacement file: count and build the batch
        // against that file too. Index errors travel apart so they cannot quarantine a ledger.
        let reconciled = self.with_agy_ledger(|l| {
            let counts = l.response_counts()?;
            let batch = match self.agy_recovery_batch(&counts) {
                Ok(batch) => batch,
                Err(error) => return Ok(Err(error)),
            };
            l.record_usage(&batch, Record::Missing)?;
            Ok(Ok(()))
        })?;
        let Some(reconciled) = reconciled else { return Ok(()) };
        reconciled?;
        if let Some(read) = read {
            read.commit()?;
        }
        self.agy_reconciled.set(true);
        Ok(())
    }

    fn agy_recovery_batch(&self, counts: &HashMap<String, u64>) -> Result<UsageBatch> {
        let short: BTreeSet<String> = self
            .agy_call_counts()?
            .into_iter()
            .filter(|(id, n)| counts.get(id).copied().unwrap_or(0) < *n)
            .map(|(id, _)| id)
            .collect();
        ledger::index_recovery_batch(&self.conn, Some(&short))
    }

    /// Before any rebuild: give the agy ledger the calls it lacks. The caller holds the index
    /// write lock until the ledger commits and the old index is cleared.
    pub(super) fn salvage_agy_usage(&self, source: &rusqlite::Connection) -> Result<()> {
        // an index with no agy call leaves the agy ledger unopened
        let batch = ledger::index_recovery_batch(source, None)?;
        if !batch.is_empty() {
            self.with_agy_ledger(|l| l.record_usage(&batch, Record::Missing))?
                .context("agy ledger unavailable for rebuild")
                .context(crate::ledger::LedgerFailure)?;
        }
        Ok(())
    }

    /// An agy conversation's own calls, by step; none for other rows.
    pub fn agy_calls(&self, id: &SessionId) -> Result<Vec<AgyCall>> {
        if id.provider() != Provider::Agy {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare_cached(&format!("SELECT {INDEX_CALL_COLUMNS} FROM agy_calls WHERE session_id = ?1 ORDER BY step_index"))?;
        let rows = stmt.query_map([id.row_key()], |r| indexed_call(r))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// An agy conversation's own calls, diagnosed for cache read drops (`agy::cache::diagnose`):
    /// compared when it is a main conversation (no parent named, not nested, its usage counted
    /// under itself: decision 25), from one snapshot of the index. Nothing for other rows. What
    /// the detail panel's cards and the cache report show. The owner is no mere guard: it is all
    /// that marks a subagent agy cleaned up once the ledger lost its metadata (its row names no
    /// parent and is not nested, its usage still its parent's).
    pub fn agy_cache(&self, id: &SessionId) -> Result<AgyCache> {
        if id.provider() != Provider::Agy {
            return Ok(AgyCache::default());
        }
        let read = self.conn.is_autocommit().then(|| self.conn.unchecked_transaction()).transpose()?;
        let main: Option<bool> = self
            .conn
            .prepare_cached(
                "SELECT s.usage_owner IS NULL AND coalesce(json_extract(a.data, '$.parent_id'), '') = ''
                    AND coalesce(json_extract(a.data, '$.nesting_depth'), 0) = 0
                 FROM sessions s JOIN agy_sessions a ON a.session_id = s.id WHERE s.id = ?1",
            )?
            .query_row([id.row_key()], |r| r.get(0))
            .optional()?;
        let calls = self.agy_calls(id)?;
        if let Some(read) = read {
            read.commit()?;
        }
        Ok(cache::diagnose(calls, main.unwrap_or(false)))
    }

    /// The calls an agy row counts (its own and its subagents'), by time.
    pub fn agy_counted_calls(&self, id: &SessionId) -> Result<Vec<AgyCall>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {INDEX_CALL_COLUMNS} FROM agy_calls
             WHERE session_id = ?1 OR session_id IN (SELECT id FROM sessions WHERE usage_owner = ?1)"
        ))?;
        let rows = stmt.query_map([id.row_key()], |r| indexed_call(r))?;
        let mut calls = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        calls.sort_unstable_by(|a, b| (a.ts, &a.conversation_id, a.step_index).cmp(&(b.ts, &b.conversation_id, b.step_index)));
        Ok(calls)
    }

    /// The agy ledger's usage of the conversations `ids` count under (`None`: of every one), agy
    /// ids only, in Claude's format with row keys for ids (`AgyLedger::usage`); `None` without an
    /// agy ledger.
    pub fn agy_ledger_usage(&self, ids: Option<&[SessionId]>) -> Result<Option<Vec<SessionUsage>>> {
        let native: Option<Vec<String>> =
            ids.map(|ids| ids.iter().filter(|id| id.provider() == Provider::Agy).map(|id| id.native().to_owned()).collect());
        self.with_agy_ledger(|l| l.usage(native.as_deref()))
    }
}

fn indexed_call(r: &rusqlite::Row) -> rusqlite::Result<AgyCall> {
    let mut call = call_at(r, 0)?;
    call.conversation_id = SessionId::from_row_key(&call.conversation_id).native().to_string();
    Ok(call)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(edges: &[(&'static str, &'static str)], known: &[&str], id: &str) -> String {
        let parents: HashMap<&str, Option<&str>> = edges.iter().map(|(c, p)| (*c, Some(*p))).collect();
        owner_of(id, &parents, &|p: &str| known.contains(&p))
    }

    #[test]
    fn a_conversation_counts_under_the_root_of_its_known_parents() {
        let edges = [("grand", "child"), ("child", "parent"), ("orphan", "gone"), ("a", "b"), ("b", "a"), ("c", "a")];
        let known = ["grand", "child", "parent", "orphan", "a", "b", "c"];
        assert_eq!(walk(&edges, &known, "grand"), "parent");
        assert_eq!(walk(&edges, &known, "child"), "parent");
        assert_eq!(walk(&edges, &known, "parent"), "parent");
        assert_eq!(walk(&edges, &known, "orphan"), "orphan", "a parent ASM does not know");
        // two naming each other count under each other (decision 25); one below them under the last before the loop
        assert_eq!((walk(&edges, &known, "a"), walk(&edges, &known, "b"), walk(&edges, &known, "c")), ("b".into(), "a".into(), "b".into()));
    }
}

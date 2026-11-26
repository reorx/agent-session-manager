//! Cache read drops of an agy conversation (plan `2026-11-24-agy-integration`, P3 `usage-cache.md`
//! §3; documented in `kb/docs/agy-session-data-format.md` §8). The one place they are worked out:
//! the detail panel's turn cards and the cache report both read `Db::agy_cache`, which diagnoses
//! the index's calls here.
//!
//! - In step order, each call of a main conversation is compared with the call before it (calls
//!   only: a response without usage is none, decision 30). A drop is the call before reading
//!   `MIN_DROP` (10,000) or more tokens from the cache than this one, as Claude's and Codex's.
//! - The model changed when both calls name one and their base names differ
//!   (`pricing::agy_base_model`: another effort of the same model is no change). That is all agy's
//!   log can tell of a cause: it logs no cache writes, TTL or request settings, so a drop without
//!   a model change has an unknown cause, never one guessed from the time between the calls.
//! - A subagent's conversation (a parent, an orphan's too, or `nesting_depth > 0`) is not compared
//!   (decision 25, as Codex compares main threads only). Its calls are kept, to show its reads.
//!
//! Nothing is stored: the calls carry all it needs, so it is worked out when asked for (Codex too
//! combines its calls when asked), and calls the agy ledger gave back after agy cleaned a log up
//! are diagnosed as when they were read.

use serde::Serialize;

use crate::model::AgyCall;
use crate::pricing::agy_base_model;

/// Fewer cache-read tokens than the call before that make a drop.
pub const MIN_DROP: u64 = 10_000;

/// What can be said of a drop's cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DropCause {
    /// The call before ran on another model, which has a cache of its own.
    ModelSwitch,
    /// Nothing in the log tells.
    Unknown,
}

/// One call and what comparing it with the call before it found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CacheCall {
    pub call: AgyCall,
    /// Compared with the call before it: a main conversation's calls but its first.
    pub comparable: bool,
    /// The tokens fewer it read from the cache than the call before, when `MIN_DROP` or more.
    pub dropped: Option<u64>,
    /// The model of the call before, as agy named it, when this call's is another (`agy_base_model`
    /// differs, both known).
    pub model_changed_from: Option<String>,
}

impl CacheCall {
    /// The cause of its drop, if it is one.
    pub fn drop_cause(&self) -> Option<DropCause> {
        self.dropped?;
        Some(if self.model_changed_from.is_some() { DropCause::ModelSwitch } else { DropCause::Unknown })
    }
}

/// A conversation's calls, diagnosed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AgyCache {
    /// A main conversation: its calls were compared. A subagent's are not (decision 25).
    pub main: bool,
    /// In step order.
    pub calls: Vec<CacheCall>,
}

impl AgyCache {
    /// Pairs of adjacent calls compared.
    pub fn comparable_pairs(&self) -> usize {
        self.calls.iter().filter(|c| c.comparable).count()
    }

    pub fn drops(&self) -> usize {
        self.calls.iter().filter(|c| c.dropped.is_some()).count()
    }
}

/// Diagnose a conversation's `calls` (in any order); `main`: it is not a subagent's.
pub fn diagnose(mut calls: Vec<AgyCall>, main: bool) -> AgyCache {
    calls.sort_by_key(|c| c.step_index);
    let mut out: Vec<CacheCall> = Vec::with_capacity(calls.len());
    for call in calls {
        let prev = out.last().map(|c| &c.call).filter(|_| main);
        let dropped = prev.and_then(|p| (p.cache_read >= call.cache_read.saturating_add(MIN_DROP)).then(|| p.cache_read - call.cache_read));
        let model_changed_from = prev.and_then(|p| match (&p.model, &call.model) {
            (Some(before), Some(now)) if agy_base_model(before) != agy_base_model(now) => Some(before.clone()),
            _ => None,
        });
        out.push(CacheCall { comparable: prev.is_some(), dropped, model_changed_from, call });
    }
    AgyCache { main, calls: out }
}

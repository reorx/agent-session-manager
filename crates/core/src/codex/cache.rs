//! Cache-read diagnostics from one Codex thread's indexed calls and rollout observations.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::{CodexCall, ModelSource};

const MIN_DROP: u64 = 10_000;

/// Explicit observations between this response and the previous one in the rollout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheContext {
    pub compacted: bool,
    pub model_changed: bool,
    #[serde(default)]
    pub rolled_back: bool,
}

impl CacheContext {
    pub(crate) fn changed(self) -> bool {
        self.compacted || self.model_changed || self.rolled_back
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheCall {
    pub call: CodexCall,
    /// Whether this call and its immediate predecessor can be compared.
    pub comparable: bool,
    /// Decrease in cache-read tokens. Codex does not tell us the cause.
    pub dropped: Option<u64>,
    pub context: CacheContext,
}

/// A missing trace (e.g. calls restored from the ledger) leaves continuity unknown.
pub(crate) fn diagnose(calls: Vec<CodexCall>, trace: Option<&BTreeMap<u32, CacheContext>>) -> Vec<CacheCall> {
    let mut diagnosed: Vec<CacheCall> = Vec::with_capacity(calls.len());
    for call in calls {
        let context = trace.and_then(|trace| trace.get(&call.seq)).copied().unwrap_or_default();
        let change = diagnosed.last().and_then(|prev| {
            let prev = &prev.call;
            if trace.is_none() || context.changed() || prev.seq.checked_add(1) != Some(call.seq)
                || call.thread_id != prev.thread_id || observed_model(&call)? != observed_model(prev)?
                || !call.tokens.input_splits() || !prev.tokens.input_splits()
            {
                return None;
            }
            Some(prev.tokens.cached?.saturating_sub(call.tokens.cached?))
        });
        diagnosed.push(CacheCall {
            call,
            comparable: change.is_some(),
            dropped: change.filter(|&drop| drop >= MIN_DROP),
            context,
        });
    }
    diagnosed
}

fn observed_model(call: &CodexCall) -> Option<&str> {
    match call.model_from {
        ModelSource::Turn | ModelSource::Previous => call.model.as_deref(),
        ModelSource::State | ModelSource::Unknown => None,
    }
}

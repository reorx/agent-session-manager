//! Antigravity CLI (`agy`) local data, read-only (plan `2026-11-24-agy-integration`, `sessions.md`;
//! format documented in `kb/docs/agy-session-data-format.md`).
//!
//! - `paths`: the agy data directory (`~/.gemini/antigravity-cli`), transcript and conversation DB paths
//! - `store`: `conversation_summaries.db` (`conversation_summaries`, `conversation_parents`, `raw_summary`
//!   protobuf fields) through read-only connections
//! - `side`: `history.jsonl` (follow-up prompts by conversation) and `annotations/*.pbtxt` (titles)
//! - `ledger`: ASM's durable record of agy conversations it saw (`usage-ledger-agy.sqlite`), kept
//!   after conversations disappear from `conversation_summaries.db`, and (v2) every response's
//!   usage with the conversation it counts under
//! - `usage`: what a log's `PLANNER_RESPONSE` tells of its model call
//! - `cache`: the cache read drops between a conversation's calls
//! - `transcript`: one line of a conversation's log (`transcript_full.jsonl`) and the rules every
//!   reader of it shares (wrappers, pairing calls with results)
//! - `conversation`: a log's cards and its TXT export, and the cards of a conversation of which
//!   only `history.jsonl` is left
//! - `snapshot`: a favorite's self-contained copy (`favorites/agy/<id>/`): metadata, log, media
//!
//! What a scan makes of them is in `index::agy` (the log's rows: `index::agy_transcript`). Nothing
//! here writes to the agy data directory.

pub mod cache;
pub mod conversation;
pub mod ledger;
pub mod paths;
pub mod side;
pub mod snapshot;
pub mod store;
pub mod transcript;
pub mod usage;

pub use paths::AgyDir;

/// The last millisecond a time in agy's files can stand for (9999-12-31): past it, or at/before
/// the Unix epoch (including Go's `0001-01-01` zero time), a value is no date.
const LAST_MS: i64 = 253_402_300_799_999;

/// Unix ms `ms`, when it is a valid date.
pub(crate) fn date_ms(ms: i64) -> Option<i64> {
    (1..=LAST_MS).contains(&ms).then_some(ms)
}

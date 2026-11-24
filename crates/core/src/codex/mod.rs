//! Codex's local data, read-only (plan `2026-11-23-codex-integration`, `sessions.md`; the format
//! is in `kb/docs/codex-session-data-format.md`).
//!
//! - `paths`: the Codex home, its database directory, where each rollout file is now
//! - `store`: the state database (`threads`, `thread_spawn_edges`) and which threads the thread
//!   history database has, through read-only connections
//! - `rollout`: the first line of a rollout (`session_meta`), plain or zstd-compressed
//! - `side`: `history.jsonl` (prompts typed, by thread) and `session_index.jsonl` (names)
//! - `ledger`: ASM's own record of the threads it saw, kept after Codex deletes them
//! - `history`: the thread history database's turns and items, a thread (and a fork's
//!   ancestors' parts) read in one read transaction, or a page at a time
//! - `items`: what each item type holds, read field by field, and the index rows it gives
//! - `conversation`: a thread's cards and its compact export, from one assembly of its items
//! - `usage`: the per-response usage of a rollout (`token_usage_record`), read on from where the
//!   last read stopped
//! - `cache`: cache-read changes and their neighboring rollout observations
//!
//! What a scan makes of them is in `index::codex` (rows, and with `index::codex_usage` their
//! usage) and `index::codex_history` (messages). Nothing here writes to the Codex home.

pub mod cache;
pub mod conversation;
pub mod history;
pub mod items;
pub mod ledger;
pub(crate) mod model_catalog;
pub mod paths;
pub mod rollout;
pub mod side;
pub mod snapshot;
pub mod store;
pub mod usage;

pub use paths::CodexDir;

/// The last millisecond a time in Codex's files can stand for (9999-12-31): past it, or before
/// 1970, a value is no date. Seconds that large would also overflow as milliseconds.
const LAST_MS: i64 = 253_402_300_799_999;

/// Unix ms `ms`, when it is a date.
pub(crate) fn date_ms(ms: i64) -> Option<i64> {
    (1..=LAST_MS).contains(&ms).then_some(ms)
}

/// Unix seconds `secs` in ms, when they are a date.
pub(crate) fn date_ms_of_secs(secs: i64) -> Option<i64> {
    secs.checked_mul(1000).and_then(date_ms)
}

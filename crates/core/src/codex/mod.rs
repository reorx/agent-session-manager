//! Codex's local data, read-only (plan `2026-11-23-codex-integration`, `sessions.md`; the format
//! is in `kb/docs/codex-session-data-format.md`).
//!
//! - `paths`: the Codex home, its database directory, where each rollout file is now
//! - `store`: the state database (`threads`, `thread_spawn_edges`) and which threads the thread
//!   history database has, through read-only connections
//! - `rollout`: the first line of a rollout (`session_meta`), plain or zstd-compressed
//! - `side`: `history.jsonl` (prompts typed, by thread) and `session_index.jsonl` (names)
//! - `ledger`: ASM's own record of the threads it saw, kept after Codex deletes them
//!
//! What a scan makes of them is in `index::codex`. Nothing here writes to the Codex home.

pub mod ledger;
pub mod paths;
pub mod rollout;
pub mod side;
pub mod store;

pub use paths::CodexDir;

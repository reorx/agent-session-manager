//! SQLite index.
pub mod db;
pub mod indexer;
pub use codex::{CodexScanReport, CodexState};
pub use codex_history::HistoryScan;
pub use db::*;
pub use indexer::*;

mod cache;

mod cache_query;

mod codex;

pub(crate) mod codex_history;

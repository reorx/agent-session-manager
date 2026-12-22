//! Core logic for Agent Session Manager: transcript parsing, SQLite indexing and search.
//!
//! This crate must never depend on GPUI. The UI crate (`crates/app`) stays thin on top of it.
//! Behaviour follows `~/Code/scripts/claude_session_search.py`; see `kb/docs/data-layer-design.md`.

pub mod agy;
pub mod archive;
pub mod claude;
pub mod codex;
pub mod format;
pub mod index;
pub mod live;
pub mod model;
pub mod prices;
pub mod pricing;
pub mod report;
pub mod search;
pub mod session;
pub mod session_env;
pub mod transcript;

pub mod config;
pub mod cost;
pub mod favorites;
pub mod ledger;
pub mod usage;

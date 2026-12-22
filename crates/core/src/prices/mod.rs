//! Public model catalogs. Only explicit callers of update() perform I/O over the network.
mod catalog;
mod store;
mod fetch;
mod policy;
mod update;

pub use catalog::*;
pub use store::*;
pub use fetch::*;
pub use policy::should_fetch;
pub use update::*;

pub const PROVIDERS: [&str; 3] = ["openai", "anthropic", "google"];
const PI_LIMIT: u64 = 4 << 20;
const BACKUP_LIMIT: u64 = 32 << 20;

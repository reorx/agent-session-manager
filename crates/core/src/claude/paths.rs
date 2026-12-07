//! Locations under `~/.claude` and the project-path encoding Claude Code uses for directory names.

use std::path::{Path, PathBuf};

/// The Claude data directory (default `~/.claude`).
#[derive(Clone, Debug)]
pub struct ClaudeDir {
    root: PathBuf,
}

impl ClaudeDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        ClaudeDir { root: root.into() }
    }

    /// `$ASM_CLAUDE_DIR`, else `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
    pub fn from_env() -> Self {
        for var in ["ASM_CLAUDE_DIR", "CLAUDE_CONFIG_DIR"] {
            if let Some(dir) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                return ClaudeDir::new(dir);
            }
        }
        ClaudeDir::new(home_dir().join(".claude"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.root.join("projects")
    }

    pub fn history_file(&self) -> PathBuf {
        self.root.join("history.jsonl")
    }

    pub fn paste_cache_dir(&self) -> PathBuf {
        self.root.join("paste-cache")
    }

    pub fn model_catalog_dir(&self) -> PathBuf {
        self.root.join("cache/model-catalog")
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// Expand a leading `~` like the shell would.
pub fn expand_user(path: &str) -> PathBuf {
    if path == "~" {
        home_dir()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(path)
    }
}

/// `/Users/me/Code/campus_watch` → `-Users-me-Code-campus-watch`: every byte that is not a
/// letter, digit or `-` becomes `-` (irreversible, so real paths come from `cwd`).
pub fn encode_project_path(path: &str) -> String {
    path.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect()
}

/// File name of the app's index, holding the sessions of every provider. The released 1.0 keeps
/// its own `index.sqlite` beside it: two versions sharing one file would rebuild it each time the
/// other opens it (plan `2026-11-23-codex-integration`).
pub const INDEX_FILE: &str = "index-multi.sqlite";
/// File name of the `asm` CLI's index (see `default_cli_db_path`).
pub const CLI_INDEX_FILE: &str = "index-cli-multi.sqlite";
/// What the indexes were called before providers: `(new name, old name)`.
const LEGACY_INDEX_FILES: [(&str, &str); 2] = [(INDEX_FILE, "index.sqlite"), (CLI_INDEX_FILE, "index-cli.sqlite")];

/// Where the app's SQLite index lives by default: `$ASM_DB`, else `index-multi.sqlite` in the
/// data directory.
pub fn default_db_path() -> PathBuf {
    asm_db().unwrap_or_else(|| data_dir().join(INDEX_FILE))
}

/// Where the `asm` CLI's index lives by default: `$ASM_DB`, else `index-cli-multi.sqlite` next to
/// the app's index. While the CLI's index is a newer schema than the released app's, sharing one
/// file would rebuild it from scratch each time the other opens it; the two are merged again
/// when the app ships with the CLI (plan `2026-11-15-asm-skill-and-cli`, P4).
pub fn default_cli_db_path() -> PathBuf {
    asm_db().unwrap_or_else(|| data_dir().join(CLI_INDEX_FILE))
}

/// The index an older version keeps where `index` is now: `index.sqlite` for
/// `index-multi.sqlite`, `index-cli.sqlite` for `index-cli-multi.sqlite`. A new index salvages its
/// usage into the shared ledger before it is first built (`Db::open`). `None` for any other name.
pub fn legacy_index(index: &Path) -> Option<PathBuf> {
    let name = index.file_name()?.to_str()?;
    let (_, old) = LEGACY_INDEX_FILES.iter().find(|(new, _)| *new == name)?;
    Some(index.with_file_name(old))
}

fn asm_db() -> Option<PathBuf> {
    std::env::var_os("ASM_DB").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The app's data directory: the indexes, the favorites and their configuration.
fn data_dir() -> PathBuf {
    match directories::ProjectDirs::from("dev", "reorx", "AgentSessionManager") {
        Some(dirs) => dirs.data_dir().to_path_buf(),
        None => home_dir().join(".agent-session-manager"),
    }
}

/// The app and CLI indexes in one directory share a durable usage ledger.
pub fn ledger_path(index: &Path) -> PathBuf {
    index.with_file_name("usage-ledger.sqlite")
}

/// ASM's Codex ledger beside the index (`codex::ledger`), shared like `ledger_path`'s.
pub fn codex_ledger_path(index: &Path) -> PathBuf {
    index.with_file_name("usage-ledger-codex.sqlite")
}

/// ASM's Antigravity CLI ledger beside the index (`agy::ledger`), shared like `ledger_path`'s.
pub fn agy_ledger_path(index: &Path) -> PathBuf {
    index.with_file_name("usage-ledger-agy.sqlite")
}

/// Where the weekly reports are written (`report`): beside the index, so the installed app's and
/// a development build's stay apart.
pub fn reports_dir(index: &Path) -> PathBuf {
    index.with_file_name("reports")
}

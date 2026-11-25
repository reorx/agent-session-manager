//! Where Antigravity CLI (`agy`) keeps its data: `~/.gemini/antigravity-cli` (or `ASM_AGY_DIR` /
//! `ANTIGRAVITY_APP_DATA_DIR`), its summary database, per-conversation state DBs, brain logs,
//! annotations, and input history.

use std::path::{Component, Path, PathBuf};

/// An agy data directory (`~/.gemini/antigravity-cli`, or configured root) as ASM reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgyDir {
    root: PathBuf,
    /// The user's home: `<home>/.gemini/antigravity-cli` is agy's only default root.
    /// `ANTIGRAVITY_APP_DATA_DIR` is output-only (probe `kb/sessions/2026-11-25-agy-p1-probe.md`),
    /// so `agy --resume` only works against this default root.
    home: PathBuf,
}

impl AgyDir {
    /// The agy directory at `root`, nothing read from the environment.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        AgyDir { root: root.into(), home: crate::claude::paths::home_dir() }
    }

    /// The agy directory ASM reads by default: `ASM_AGY_DIR`, else `ANTIGRAVITY_APP_DATA_DIR`,
    /// else `~/.gemini/antigravity-cli`.
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = crate::claude::paths::home_dir();
        let root = var("ASM_AGY_DIR")
            .or_else(|| var("ANTIGRAVITY_APP_DATA_DIR"))
            .unwrap_or_else(|| home.join(".gemini/antigravity-cli"));
        AgyDir { root, home }
    }

    pub fn with_root(mut self, root: PathBuf) -> Self {
        self.root = root;
        self
    }

    pub fn with_home(mut self, home: &Path) -> Self {
        self.home = home.to_path_buf();
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether this root is agy's default `~/.gemini/antigravity-cli` (after normalization).
    /// `agy --resume` has no env var to select another root, so only the default root is resumable.
    pub fn is_default(&self) -> bool {
        let default = self.home.join(".gemini/antigravity-cli");
        normalized(&self.root) == normalized(&default)
    }

    pub fn summary_db(&self) -> PathBuf {
        self.root.join("conversation_summaries.db")
    }

    pub fn history_file(&self) -> PathBuf {
        self.root.join("history.jsonl")
    }

    pub fn annotations_dir(&self) -> PathBuf {
        self.root.join("annotations")
    }

    pub fn conversations_dir(&self) -> PathBuf {
        self.root.join("conversations")
    }

    pub fn conv_db(&self, id: &str) -> PathBuf {
        self.conversations_dir().join(format!("{id}.db"))
    }

    pub fn has_conv_db(&self, id: &str) -> bool {
        is_safe_id(id) && self.conv_db(id).is_file()
    }

    pub fn brain_dir(&self) -> PathBuf {
        self.root.join("brain")
    }

    pub fn brain_session_dir(&self, id: &str) -> PathBuf {
        self.brain_dir().join(id)
    }

    /// The per-conversation transcript log, preferring `transcript_full.jsonl` over `transcript.jsonl`.
    pub fn locate_transcript(&self, id: &str) -> Option<PathBuf> {
        if !is_safe_id(id) {
            return None;
        }
        let logs = self.brain_session_dir(id).join(".system_generated/logs");
        let full = logs.join("transcript_full.jsonl");
        if full.is_file() {
            return Some(full);
        }
        let short = logs.join("transcript.jsonl");
        if short.is_file() {
            return Some(short);
        }
        None
    }

    /// Fallback discovery when `conversation_summaries.db` cannot be read: every `<id>` under
    /// `brain/` that has a transcript log file.
    pub fn brain_transcripts(&self) -> Vec<(String, PathBuf)> {
        let Ok(entries) = std::fs::read_dir(self.brain_dir()) else { return Vec::new() };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(str::to_string) else { continue };
            if !is_safe_id(&id) {
                continue;
            }
            if let Some(path) = self.locate_transcript(&id) {
                out.push((id, path));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

/// True for a standard 8-4-4-4-12 ASCII hex UUID (`agy` conversation IDs).
pub fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.as_bytes().iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty() && id != "." && id != ".." && !id.contains(['/', '\\', '\0'])
}

fn normalized(path: &Path) -> PathBuf {
    if let Ok(canon) = crate::config::canonical_root(path) {
        return canon;
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_root_comparison_normalizes_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let default = home.join(".gemini/antigravity-cli");
        assert!(AgyDir::new(&default).with_home(home).is_default());
        assert!(AgyDir::new(home.join(".gemini/./antigravity-cli/")).with_home(home).is_default());
        assert!(!AgyDir::new(home.join("other-agy")).with_home(home).is_default());
    }

    #[test]
    fn uuid_validation_accepts_standard_uuids_only() {
        assert!(is_uuid("a1000001-a999-4000-8000-000000000001"));
        assert!(is_uuid("A1000001-A999-4000-8000-000000000001"));
        assert!(!is_uuid("not-a-uuid"));
        assert!(!is_uuid("a1000001-a999-4000-8000-00000000000g"));
        assert!(!is_uuid("a1000001-a999-4000-8000-000000000001; rm -rf /"));
    }
}
